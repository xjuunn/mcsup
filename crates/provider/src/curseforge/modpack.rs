//! `CurseForge` 整合包来源与归档解析
//!
//! 两部分：
//!
//! - [`CurseForgeModpackSource`]：`port::ModpackSource` 的实现，搜索整合包、
//!   取详情、列版本、解析归档下载目标
//! - [`CurseForgeExtractor`]：`port::ModpackExtractor` 的实现，读归档里的
//!   `manifest.json` 并铺 `overrides/`
//!
//! # 与 Modrinth 的关键差异
//!
//! `.mrpack` 的清单直接给出每个成员的下载地址与哈希；`CurseForge` 的
//! `manifest.json` 只列 `projectID` / `fileID`。因此 `read_index` 先产出只带
//! 上游 ID 的成员，真正的下载地址、文件名与 sha1 由
//! [`ModpackSource::hydrate_members`] 回到上游换出。补全放在来源里（只有它
//! 知道怎么问上游），`read_index` 保持同步、只解析归档。
//!
//! # 服务端适用性
//!
//! 搜索返回全部命中，不按服务端可跑性过滤——这与 Modrinth 来源的口径一致：
//! `server_side` 误标严重，服务端适用性交给安装阶段的成员判定与装完的本地
//! 复核（读 jar）。`CurseForge` 本身也没有该字段，不做猜测性过滤。

use super::client::{CurseForgeSource, ModSearch, PAGE_SIZE_MAX, class_id, loader_id};
use super::manifest::{File as CfFile, Manifest, ManifestFile, ManifestLoader, Mod};
use super::source::{
    channel_of, content_file, download_location, loaders_of, project_of, version_number,
    versions_of,
};
use async_trait::async_trait;
use domain::server::content::ContentKind;
use domain::server::modpack::{
    ModpackDependencies, ModpackError, ModpackFile, ModpackHashes, ModpackIndex,
    validate_relative_path,
};
use port::SourceError;
use port::content::{ContentSourceInfo, safe_filename};
use port::modpack::{
    ModpackDetail, ModpackExtractError, ModpackExtractor, ModpackQuery, ModpackSearch,
    ModpackSource, ModpackSummary, ModpackVersion, ResolvedModpack,
};
use std::collections::BTreeMap;
use std::fs::File as FsFile;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use zip::ZipArchive;
use zip::result::ZipError;

/// 来源名（错误消息与 JSON 输出的 `source` 字段）
const SOURCE: &str = "curseforge";
/// 归档里的清单文件名
const MANIFEST_FILE: &str = "manifest.json";
/// 清单大小上限：正规清单是 KB 级，只兜损坏 / 恶意归档
const MANIFEST_LIMIT: u64 = 4 * 1024 * 1024;
/// 成员补全的并发上限
///
/// 一个整合包常有上百个成员，串行回源是分钟级等待；但上游有速率限制，
/// 并发不宜过高。8 路在实测里与更高取值持平。
const HYDRATE_CONCURRENCY: usize = 8;
/// 成员落点目录：`manifest.json` 的 `files` 只列 mod
const MODS_DIR: &str = "mods";
/// 项目页根地址（展示用）
const WEB_ROOT: &str = "https://www.curseforge.com/minecraft/modpacks";

impl ContentSourceInfo for CurseForgeModpackSource {
    fn name(&self) -> &'static str {
        SOURCE
    }
}

/// `CurseForge` 整合包来源
///
/// 内部复用 [`CurseForgeSource`] 的 HTTP 客户端与端点封装：两者是同一套 API，
/// 只是翻译成不同的契约。
pub struct CurseForgeModpackSource {
    inner: CurseForgeSource,
}

impl std::fmt::Debug for CurseForgeModpackSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CurseForgeModpackSource")
            .field("base_url", &self.inner.base_url())
            .finish_non_exhaustive()
    }
}

impl CurseForgeModpackSource {
    /// 默认实例：社区镜像、匿名（与内容来源同一套环境口径由装配层决定）
    ///
    /// # Errors
    ///
    /// HTTP 客户端构建失败时返回 [`SourceError::Init`]
    pub fn new() -> Result<Self, SourceError> {
        Ok(Self {
            inner: CurseForgeSource::new()?,
        })
    }

    /// 由已有客户端构造（复用装配层已按环境配好的镜像 / key）
    #[must_use]
    pub fn from_source(inner: CurseForgeSource) -> Self {
        Self { inner }
    }

    /// API 根地址
    #[must_use]
    pub fn base_url(&self) -> &str {
        self.inner.base_url()
    }
}

#[async_trait]
impl ModpackSource for CurseForgeModpackSource {
    async fn search(&self, query: &ModpackQuery) -> Result<ModpackSearch, SourceError> {
        let search = ModSearch {
            class_id: Some(class_id(ContentKind::Modpack)),
            keyword: query.keyword.clone(),
            slug: None,
            game_version: query.game_versions.first().cloned(),
            loader: query.loaders.first().and_then(|name| loader_id(name)),
            offset: query.offset,
            page_size: query.limit.clamp(1, PAGE_SIZE_MAX),
        };
        let page = self.inner.search(&search).await?;
        let total = page
            .pagination
            .as_ref()
            .map_or(page.data.len() as u64, |page| page.total_count);
        Ok(ModpackSearch {
            hits: page.data.iter().map(summary_of).collect(),
            offset: query.offset,
            total,
        })
    }

    async fn detail(&self, id_or_slug: &str) -> Result<ModpackDetail, SourceError> {
        let project = self
            .inner
            .resolve_project_id(id_or_slug, Some(ContentKind::Modpack))
            .await?;
        let found = self.inner.project(project).await?;
        let summary = summary_of(&found);
        let slug = summary.slug.clone().unwrap_or_else(|| summary.id.clone());
        Ok(ModpackDetail {
            body: summary.description.clone(),
            gallery: Vec::new(),
            page_url: format!("{WEB_ROOT}/{slug}"),
            source_name: "CurseForge",
            summary,
        })
    }

    async fn versions(&self, id_or_slug: &str) -> Result<Vec<ModpackVersion>, SourceError> {
        let project = self
            .inner
            .resolve_project_id(id_or_slug, Some(ContentKind::Modpack))
            .await?;
        let mut files = self.inner.files(project, None, None, PAGE_SIZE_MAX).await?;
        // 上游不保证顺序：按发布时间倒序，让「新在前」的契约由这里保证
        files.sort_by(|a, b| b.file_date.cmp(&a.file_date));
        Ok(files.iter().map(version_of).collect())
    }

    async fn resolve(
        &self,
        id_or_slug: &str,
        version_id: Option<&str>,
    ) -> Result<ResolvedModpack, SourceError> {
        let project = self
            .inner
            .resolve_project_id(id_or_slug, Some(ContentKind::Modpack))
            .await?;
        let file = if let Some(id) = version_id {
            let file_id = id.parse::<u64>().map_err(|err| {
                SourceError::Decode(Box::new(std::io::Error::other(err.to_string())))
            })?;
            self.inner.file(project, file_id).await?
        } else {
            let mut files = self.inner.files(project, None, None, PAGE_SIZE_MAX).await?;
            files.sort_by(|a, b| b.file_date.cmp(&a.file_date));
            files
                .iter()
                .find(|file| file.release_type == 1)
                .or_else(|| files.first())
                .cloned()
                .ok_or_else(|| SourceError::Upstream {
                    status: 404,
                    message: format!("modpack {id_or_slug} has no files"),
                })?
        };
        if file.mod_id != 0 && file.mod_id != project {
            return Err(SourceError::Upstream {
                status: 404,
                message: format!("file {} does not belong to project {id_or_slug}", file.id),
            });
        }
        Ok(ResolvedModpack {
            project_id: project.to_string(),
            version_id: file.id.to_string(),
            version_number: version_number(&file),
            file: content_file(&file)?,
        })
    }

    async fn hydrate_members(
        &self,
        index: &mut ModpackIndex,
        cancel: &port::CancellationToken,
    ) -> Result<(), SourceError> {
        // 只补「没有下载地址但带了上游 ID」的成员：Modrinth 的清单本身已带地址，
        // 走不到这里；CurseForge 的成员全部落在这条路径上。
        let targets: Vec<(usize, u64, u64)> = index
            .files
            .iter()
            .enumerate()
            .filter(|(_index, file)| file.downloads.is_empty())
            .filter_map(|(index, file)| {
                let project = file.project_id.as_deref()?.parse::<u64>().ok()?;
                let file_id = file.version_id.as_deref()?.parse::<u64>().ok()?;
                Some((index, project, file_id))
            })
            .collect();
        if targets.is_empty() {
            return Ok(());
        }

        let semaphore = Arc::new(Semaphore::new(HYDRATE_CONCURRENCY));
        let mut tasks = JoinSet::new();
        for (index, project, file_id) in targets {
            let inner = self.inner.clone();
            let semaphore = Arc::clone(&semaphore);
            let cancel = cancel.clone();
            tasks.spawn(async move {
                let _permit = semaphore.acquire_owned().await.map_err(|err| {
                    SourceError::Network(Box::new(std::io::Error::other(err.to_string())))
                })?;
                if cancel.is_cancelled() {
                    return Err(cancelled());
                }
                let file = inner.file(project, file_id).await?;
                if file.mod_id != 0 && file.mod_id != project {
                    return Err(SourceError::Upstream {
                        status: 404,
                        message: format!("file {file_id} does not belong to project {project}"),
                    });
                }
                let hydrated = hydrate_one(&file)?;
                Ok((index, hydrated))
            });
        }
        while let Some(joined) = tasks.join_next().await {
            let joined = joined.map_err(|err| {
                SourceError::Network(Box::new(std::io::Error::other(err.to_string())))
            })?;
            let (slot, hydrated) = joined?;
            let target = &mut index.files[slot];
            target.path = hydrated.path;
            target.downloads = hydrated.downloads;
            target.size = hydrated.size;
            target.hashes.sha1 = hydrated.sha1;
        }
        Ok(())
    }
}

/// 补全后的成员下载信息
struct Hydrated {
    path: String,
    downloads: Vec<String>,
    size: u64,
    sha1: Option<String>,
}

/// 单个成员：上游文件 → 可下载描述
fn hydrate_one(file: &CfFile) -> Result<Hydrated, SourceError> {
    // 上游给的是文件名，不是路径；取最后一段并拒绝空名 / 盘符 / 穿越
    let filename = safe_filename(&file.file_name)?;
    let path = format!("{MODS_DIR}/{filename}");
    validate_relative_path(&path)
        .map_err(|err| SourceError::Decode(Box::new(std::io::Error::other(err.to_string()))))?;
    let location = download_location(file)?;
    Ok(Hydrated {
        path,
        downloads: vec![location.to_string()],
        size: file.file_length,
        sha1: file.sha1().map(str::to_owned),
    })
}

/// 取消时的统一错误：归网络类，入口按可重试呈现
fn cancelled() -> SourceError {
    SourceError::Network(Box::new(std::io::Error::new(
        std::io::ErrorKind::Interrupted,
        "modpack member hydration cancelled",
    )))
}

/// 上游项目 → 整合包摘要
fn summary_of(item: &Mod) -> ModpackSummary {
    let project = project_of(item);
    ModpackSummary {
        id: project.id,
        slug: project.slug,
        title: project.title,
        description: project.description,
        author: project.author,
        loaders: project.loaders,
        game_versions: project.game_versions,
        downloads: project.downloads,
        // CurseForge 的项目详情没有关注数 / 许可证 / 更新时间的稳定口径，
        // 不拿别的字段冒充
        follows: 0,
        icon_url: project.icon_url,
        license: None,
        updated: None,
    }
}

/// 上游文件 → 整合包版本
fn version_of(file: &CfFile) -> ModpackVersion {
    ModpackVersion {
        id: file.id.to_string(),
        version_number: version_number(file),
        name: file
            .display_name
            .clone()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| file.file_name.clone()),
        channel: channel_of(file.release_type).to_owned(),
        loaders: loaders_of(&file.game_versions),
        game_versions: versions_of(&file.game_versions),
        published: file.file_date.clone(),
        // 文件端点不返回下载量；不用项目下载量冒充单个版本
        downloads: 0,
        changelog: None,
        // CurseForge 没有 Modrinth 的 `[server]` 标记，无法在这里可靠判断
        has_server_file: false,
    }
}

/// 解析整合包归档里的 `manifest.json` 并铺 overrides
#[derive(Debug, Default)]
pub struct CurseForgeExtractor;

impl CurseForgeExtractor {
    /// 新建
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

impl ModpackExtractor for CurseForgeExtractor {
    fn read_index(&self, archive: &Path) -> Result<ModpackIndex, ModpackExtractError> {
        index_from_manifest(read_manifest(archive)?)
    }

    fn extract_overrides(&self, archive: &Path, dest: &Path) -> Result<(), ModpackExtractError> {
        let manifest = read_manifest(archive)?;
        let prefix = overrides_prefix(&manifest.overrides);
        std::fs::create_dir_all(dest)
            .map_err(|err| ModpackExtractError::Extract(err.to_string()))?;
        let mut zip = crate::archive::open_archive(archive)?;
        let indices = entries_with_prefix(&mut zip, &prefix)?;
        let mut written_total = 0u64;
        for index in indices {
            crate::archive::extract_entry(
                &mut zip,
                index,
                dest,
                &prefix,
                false,
                &mut written_total,
            )?;
        }
        Ok(())
    }
}

/// 读取并解析归档根目录的 `manifest.json`
fn read_manifest(archive: &Path) -> Result<Manifest, ModpackExtractError> {
    let mut zip = crate::archive::open_archive(archive)?;
    let mut text = String::new();
    match zip.by_name(MANIFEST_FILE) {
        Ok(entry) => {
            if entry.size() > MANIFEST_LIMIT {
                return Err(ModpackExtractError::Extract(format!(
                    "{MANIFEST_FILE} is {} bytes, over the {MANIFEST_LIMIT}-byte limit",
                    entry.size()
                )));
            }
            entry
                .take(MANIFEST_LIMIT + 1)
                .read_to_string(&mut text)
                .map_err(|err| {
                    ModpackExtractError::Extract(format!("read {MANIFEST_FILE}: {err}"))
                })?;
            if text.len() as u64 > MANIFEST_LIMIT {
                return Err(ModpackExtractError::Extract(format!(
                    "{MANIFEST_FILE} is over the {MANIFEST_LIMIT}-byte limit"
                )));
            }
        }
        Err(ZipError::FileNotFound) => {
            return Err(ModpackExtractError::MissingIndex(MANIFEST_FILE));
        }
        Err(err) => {
            return Err(ModpackExtractError::Extract(format!(
                "read {MANIFEST_FILE}: {err}"
            )));
        }
    }
    serde_json::from_str(&text)
        .map_err(|err| ModpackExtractError::Index(ModpackError::Parse(err.to_string())))
}

/// `manifest.json` → 领域清单
fn index_from_manifest(manifest: Manifest) -> Result<ModpackIndex, ModpackExtractError> {
    if !manifest.manifest_type.is_empty() && manifest.manifest_type != "minecraftModpack" {
        return Err(ModpackExtractError::Index(ModpackError::Parse(format!(
            "unsupported manifest type: {}",
            manifest.manifest_type
        ))));
    }

    let mut dependencies = BTreeMap::new();
    if !manifest.minecraft.version.is_empty() {
        dependencies.insert("minecraft".to_owned(), manifest.minecraft.version.clone());
    }
    if let Some(loader) = manifest.minecraft.primary_loader()
        && let Some((key, version)) = loader_dependency(loader)
    {
        dependencies.insert(key, version);
    }

    let files: Vec<ModpackFile> = manifest.files.iter().map(file_from_manifest).collect();
    let name = if manifest.name.trim().is_empty() {
        "CurseForge Modpack".to_owned()
    } else {
        manifest.name
    };
    let version_id = if manifest.version.trim().is_empty() {
        "unknown".to_owned()
    } else {
        manifest.version
    };
    ModpackIndex::new(
        manifest.manifest_version,
        "minecraft",
        version_id,
        name,
        ModpackDependencies { raw: dependencies },
        files,
    )
    .map_err(ModpackExtractError::Index)
}

/// 成员条目 → 只带上游 ID 的清单文件
///
/// 路径先给一个安全的占位值；[`ModpackSource::hydrate_members`] 换出真实
/// 文件名后会覆盖它。
fn file_from_manifest(entry: &ManifestFile) -> ModpackFile {
    ModpackFile {
        path: format!("{MODS_DIR}/{}-{}.jar", entry.project_id, entry.file_id),
        downloads: Vec::new(),
        size: 0,
        hashes: ModpackHashes::default(),
        env: None,
        project_id: Some(entry.project_id.to_string()),
        version_id: Some(entry.file_id.to_string()),
    }
}

/// 上游加载器串 → 领域 `dependencies` 的键值
///
/// 领域层的加载器键是 `fabric-loader` / `quilt-loader` / `forge` / `neoforge`，
/// 与 `CurseForge` 的 `fabric` / `quilt` / `forge` / `neoforge` 不完全同名。
fn loader_dependency(loader: &ManifestLoader) -> Option<(String, String)> {
    let (name, version) = loader.split();
    let key = match name.as_str() {
        "forge" => "forge",
        "neoforge" => "neoforge",
        "fabric" => "fabric-loader",
        "quilt" => "quilt-loader",
        _ => return None,
    };
    Some((key.to_owned(), version.to_owned()))
}

/// overrides 目录名归一成带尾斜杠的前缀
fn overrides_prefix(raw: &str) -> String {
    let name = raw.trim();
    let name = if name.is_empty() { "overrides" } else { name };
    if name.ends_with('/') {
        name.to_owned()
    } else {
        format!("{name}/")
    }
}

/// 归档里以 `prefix` 开头的成员下标
fn entries_with_prefix(
    zip: &mut ZipArchive<FsFile>,
    prefix: &str,
) -> Result<Vec<usize>, ModpackExtractError> {
    let mut out = Vec::new();
    for index in 0..zip.len() {
        let name = zip
            .by_index_raw(index)
            .map_err(|err| ModpackExtractError::Extract(format!("read archive entry: {err}")))?
            .name()
            .map_err(|err| ModpackExtractError::Extract(format!("read archive entry name: {err}")))?
            .into_owned();
        if name.starts_with(prefix) {
            out.push(index);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn manifest_json() -> String {
        r#"{
            "minecraft": {
                "version": "1.20.1",
                "modLoaders": [{"id": "forge-47.2.0", "primary": true}]
            },
            "manifestType": "minecraftModpack",
            "manifestVersion": 1,
            "name": "Test Pack",
            "version": "1.2.3",
            "author": "Author",
            "files": [
                {"projectID": 227639, "fileID": 5468648, "required": true},
                {"projectID": 123, "fileID": 456, "required": false}
            ],
            "overrides": "overrides"
        }"#
        .to_owned()
    }

    fn archive_with(manifest: &str) -> tempfile::NamedTempFile {
        let mut file = tempfile::NamedTempFile::new().expect("temp file");
        let mut zip = zip::ZipWriter::new(file.reopen().expect("reopen"));
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file(MANIFEST_FILE, options).expect("manifest");
        zip.write_all(manifest.as_bytes()).expect("write");
        zip.start_file("overrides/config/x.toml", options)
            .expect("override");
        zip.write_all(b"value = 1").expect("write override");
        zip.finish().expect("finish");
        file.flush().expect("flush");
        file
    }

    #[test]
    fn manifest_maps_to_domain_index() {
        let file = archive_with(&manifest_json());
        let index = CurseForgeExtractor::new()
            .read_index(file.path())
            .expect("index");
        assert_eq!(index.name, "Test Pack");
        assert_eq!(index.version_id, "1.2.3");
        assert_eq!(index.minecraft_version().expect("mc"), "1.20.1");
        assert_eq!(index.loader(), Some(("forge", "47.2.0")));
        assert_eq!(index.files.len(), 2);
        assert_eq!(index.files[0].project_id.as_deref(), Some("227639"));
        assert_eq!(index.files[0].version_id.as_deref(), Some("5468648"));
        assert!(index.files[0].downloads.is_empty());
    }

    #[test]
    fn fabric_and_quilt_loader_keys_are_normalized() {
        let forge = ManifestLoader {
            id: "fabric-0.15.0".to_owned(),
            primary: true,
        };
        assert_eq!(
            loader_dependency(&forge),
            Some(("fabric-loader".to_owned(), "0.15.0".to_owned()))
        );
        let quilt = ManifestLoader {
            id: "quilt-0.20.0".to_owned(),
            primary: true,
        };
        assert_eq!(
            loader_dependency(&quilt),
            Some(("quilt-loader".to_owned(), "0.20.0".to_owned()))
        );
    }

    #[test]
    fn extract_overrides_writes_only_the_manifest_directory() {
        let file = archive_with(&manifest_json());
        let dest = tempfile::tempdir().expect("temp dir");
        CurseForgeExtractor::new()
            .extract_overrides(file.path(), dest.path())
            .expect("extract");
        assert_eq!(
            std::fs::read_to_string(dest.path().join("config/x.toml")).expect("read"),
            "value = 1"
        );
        assert!(!dest.path().join(MANIFEST_FILE).exists());
    }

    #[test]
    fn missing_manifest_is_reported() {
        let mut file = tempfile::NamedTempFile::new().expect("temp file");
        let zip = zip::ZipWriter::new(file.reopen().expect("reopen"));
        zip.finish().expect("finish");
        file.flush().expect("flush");
        let error = CurseForgeExtractor::new()
            .read_index(file.path())
            .expect_err("missing manifest");
        assert!(matches!(error, ModpackExtractError::MissingIndex(_)));
    }

    #[test]
    fn unsafe_member_filename_is_rejected_when_hydrating() {
        let file = CfFile {
            id: 1,
            mod_id: 2,
            file_name: "..".to_owned(),
            display_name: None,
            release_type: 1,
            file_date: String::new(),
            file_length: 0,
            download_url: None,
            hashes: Vec::new(),
            game_versions: Vec::new(),
        };
        assert!(hydrate_one(&file).is_err());
    }
}
