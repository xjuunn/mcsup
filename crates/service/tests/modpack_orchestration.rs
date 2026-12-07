//! 整合包开服编排：清单 → 落盘 → 幂等 → 故障收场
//!
//! 用假来源与假读取器驱动 [`ModpackService`]，断言
//!
//! - 清单里的服务端文件落到服务端目录对应子目录（`mods/` / `config/`）
//! - `server: unsupported` 的文件不落盘
//! - 上游标注 `server_side=unsupported` 的模组即使清单写 `server: required`
//!   也不落盘，旧文件被清掉；只反查 `mods/` 下的 `.jar`
//! - overrides 先铺、清单文件后下（同名文件以清单为准）
//! - 已存在的同大小文件不重复下载
//! - 清单缺 MC 版本、归档非法、下载失败、元数据查询失败都以对应错误收场
//!
//! 真正的 zip 解包由 provider 的 `MrpackExtractor` 承担，另在
//! `crates/provider/tests/modrinth_mrpack.rs` 用真实 `.mrpack` 覆盖。

#![allow(clippy::expect_used)]

use async_trait::async_trait;
use domain::mod_::{ModLoader, SideSupport};
use domain::server::modpack::{ModpackDependencies, ModpackFile, ModpackHashes, ModpackIndex};
use port::content::{ContentFile, ContentSourceInfo};
use port::modpack::{
    ModpackDetail, ModpackExtractError, ModpackExtractor, ModpackQuery, ModpackSearch,
    ModpackSource, ModpackVersion, PackMemberVerdicts, ResolvedModpack,
};
use port::{
    ArtifactDownloader, CancellationToken, DownloadError, DownloadRequest, DownloadedArtifact,
    ProgressSink, SourceError,
};
use service::{
    ModBlocked, ModBlocker, ModpackError, ModpackInstallOptions, ModpackPrepared, ModpackService,
};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// 假整合包来源：固定返回一份解析结果，可注入「仅客户端」元数据
struct FakeModpackSource {
    resolved: ResolvedModpack,
    /// 上游判定为仅客户端的文件哈希
    client_only: Vec<String>,
    /// 成员依赖关系：`(文件哈希, 项目 ID, 必需依赖的项目 ID)`
    members: Vec<(String, String, Vec<String>)>,
    /// 会加入合成依赖关系、由「持有者成员」硬依赖的哈希
    depended_on: Vec<String>,
    /// 模拟上游元数据查询失败
    metadata_fails: bool,
    /// 收到过的哈希批次（按调用顺序）
    queried: Arc<Mutex<Vec<Vec<String>>>>,
    /// 「文件名 → 当前权威 sha1」，供 `authoritative_hashes` 返回
    authoritative: Vec<(String, String)>,
    /// `authoritative_hashes` 被调用过的次数
    authoritative_calls: Arc<Mutex<usize>>,
    /// 是否在 `hydrate_members` 里给成员补一个下载地址
    hydrate: bool,
    /// `hydrate_members` 被调用过的次数
    hydrate_calls: Arc<Mutex<usize>>,
}

impl FakeModpackSource {
    fn new() -> Self {
        Self {
            resolved: resolved(),
            client_only: Vec::new(),
            members: Vec::new(),
            depended_on: Vec::new(),
            metadata_fails: false,
            queried: Arc::new(Mutex::new(Vec::new())),
            authoritative: Vec::new(),
            authoritative_calls: Arc::new(Mutex::new(0)),
            hydrate: false,
            hydrate_calls: Arc::new(Mutex::new(0)),
        }
    }

    /// 让 `hydrate_members` 补全第一个成员的下载地址
    fn hydrating(mut self) -> Self {
        self.hydrate = true;
        self
    }

    /// 共享的 `hydrate_members` 调用计数
    fn hydrate_calls(&self) -> Arc<Mutex<usize>> {
        self.hydrate_calls.clone()
    }

    /// 让 `authoritative_hashes` 对 `filename` 返回 `sha1`
    fn authoritative(mut self, filename: &str, sha1_hex: &str) -> Self {
        self.authoritative
            .push((filename.to_owned(), sha1_hex.to_owned()));
        self
    }

    /// 共享的 authoritative 调用计数
    fn authoritative_calls(&self) -> Arc<Mutex<usize>> {
        self.authoritative_calls.clone()
    }

    /// 指定上游判成仅客户端的哈希
    fn client_only(mut self, hashes: &[&str]) -> Self {
        self.client_only = hashes.iter().map(|hash| (*hash).to_owned()).collect();
        self
    }

    /// 声明成员归属：`(文件哈希, 项目 ID, 它必需依赖的项目 ID)`
    fn member(mut self, hash: &str, project: &str, requires: &[&str]) -> Self {
        self.members.push((
            hash.to_owned(),
            project.to_owned(),
            requires.iter().map(|id| (*id).to_owned()).collect(),
        ));
        self
    }

    /// 指定「被整合包内其他会装成员硬依赖」的哈希
    ///
    /// 只关心「有没有人需要它」，因此合成一个必需的持有者成员即可，不必
    /// 写出完整的项目图。
    fn depended_on(mut self, hashes: &[&str]) -> Self {
        self.depended_on = hashes.iter().map(|hash| (*hash).to_owned()).collect();
        self
    }

    /// 让元数据查询失败
    fn failing(mut self) -> Self {
        self.metadata_fails = true;
        self
    }

    /// 共享的「收到的哈希批次」句柄
    fn queried(&self) -> Arc<Mutex<Vec<Vec<String>>>> {
        self.queried.clone()
    }
}

#[async_trait]
impl ContentSourceInfo for FakeModpackSource {
    fn name(&self) -> &'static str {
        "fake"
    }
}

#[async_trait]
impl ModpackSource for FakeModpackSource {
    async fn search(&self, _query: &ModpackQuery) -> Result<ModpackSearch, SourceError> {
        Ok(ModpackSearch {
            hits: Vec::new(),
            offset: 0,
            total: 0,
        })
    }

    async fn detail(&self, _id: &str) -> Result<ModpackDetail, SourceError> {
        Err(SourceError::Status { status: 404 })
    }

    async fn versions(&self, _id: &str) -> Result<Vec<ModpackVersion>, SourceError> {
        Ok(Vec::new())
    }

    async fn resolve(
        &self,
        _id: &str,
        _version: Option<&str>,
    ) -> Result<ResolvedModpack, SourceError> {
        Ok(self.resolved.clone())
    }

    async fn hydrate_members(
        &self,
        index: &mut ModpackIndex,
        _cancel: &CancellationToken,
    ) -> Result<(), SourceError> {
        *self.hydrate_calls.lock().expect("hydrate calls") += 1;
        if self.hydrate
            && let Some(file) = index.files.first_mut()
        {
            file.downloads = vec!["https://cdn.example.invalid/hydrated.jar".to_owned()];
        }
        Ok(())
    }

    async fn client_only_hashes(&self, hashes: &[String]) -> Result<HashSet<String>, SourceError> {
        self.queried.lock().expect("queried").push(hashes.to_vec());
        if self.metadata_fails {
            return Err(SourceError::Status { status: 503 });
        }
        Ok(hashes
            .iter()
            .filter(|hash| self.client_only.contains(hash))
            .cloned()
            .collect())
    }

    async fn pack_member_verdicts(
        &self,
        hashes: &[String],
    ) -> Result<PackMemberVerdicts, SourceError> {
        self.queried.lock().expect("queried").push(hashes.to_vec());
        if self.metadata_fails {
            return Err(SourceError::Status { status: 503 });
        }
        let wanted: HashSet<&str> = hashes.iter().map(String::as_str).collect();
        let mut graph = domain::server::modpack::PackMemberGraph::default();
        for hash in hashes {
            if self.client_only.contains(hash) {
                graph.client_only.insert(hash.clone());
            }
        }
        // 请求里没有的哈希不参与：真实来源只返回能反查到的那些
        for (hash, project, requires) in &self.members {
            if !wanted.contains(hash.as_str()) {
                continue;
            }
            graph.project_of.insert(hash.clone(), project.clone());
            graph.requires.insert(hash.clone(), requires.clone());
        }
        // 「有人依赖」用合成的持有者成员表达：持有者不在清单里，但它的
        // 必需依赖会被不动点看到
        for hash in &self.depended_on {
            if !wanted.contains(hash.as_str()) {
                continue;
            }
            let holder = format!("holder-of-{hash}");
            graph.project_of.insert(holder.clone(), holder.clone());
            graph.requires.insert(holder.clone(), vec![hash.clone()]);
            // 被依赖者必须能提供对应项目，否则不动点无法把哈希与项目对上
            graph
                .project_of
                .entry(hash.clone())
                .or_insert_with(|| hash.clone());
        }
        Ok(PackMemberVerdicts { graph })
    }

    async fn authoritative_hashes(
        &self,
        hints: &[(String, String)],
    ) -> Result<std::collections::HashMap<String, String>, SourceError> {
        *self.authoritative_calls.lock().expect("calls") += 1;
        let wanted: HashSet<&str> = hints.iter().map(|(_, name)| name.as_str()).collect();
        Ok(self
            .authoritative
            .iter()
            .filter(|(name, _)| wanted.contains(name.as_str()))
            .map(|(name, sha1)| (name.clone(), sha1.clone()))
            .collect())
    }
}

/// 不提供元数据能力的来源：走 trait 默认实现，必须保持「按清单 env 装」的旧行为
struct LegacyModpackSource(FakeModpackSource);

#[async_trait]
impl ContentSourceInfo for LegacyModpackSource {
    fn name(&self) -> &'static str {
        "fake"
    }
}

#[async_trait]
impl ModpackSource for LegacyModpackSource {
    async fn search(&self, query: &ModpackQuery) -> Result<ModpackSearch, SourceError> {
        self.0.search(query).await
    }

    async fn detail(&self, id: &str) -> Result<ModpackDetail, SourceError> {
        self.0.detail(id).await
    }

    async fn versions(&self, id: &str) -> Result<Vec<ModpackVersion>, SourceError> {
        self.0.versions(id).await
    }

    async fn resolve(
        &self,
        id: &str,
        version: Option<&str>,
    ) -> Result<ResolvedModpack, SourceError> {
        self.0.resolve(id, version).await
    }
}

/// 假读取器：清单与 overrides 由用例给定
struct FakeExtractor {
    index: ModpackIndex,
    /// overrides 里的相对路径与内容
    overrides: Vec<(String, Vec<u8>)>,
}

impl ModpackExtractor for FakeExtractor {
    fn read_index(&self, _archive: &Path) -> Result<ModpackIndex, ModpackExtractError> {
        Ok(self.index.clone())
    }

    fn extract_overrides(&self, _archive: &Path, dest: &Path) -> Result<(), ModpackExtractError> {
        for (path, bytes) in &self.overrides {
            let target = dest.join(path);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|err| ModpackExtractError::Extract(err.to_string()))?;
            }
            std::fs::write(&target, bytes)
                .map_err(|err| ModpackExtractError::Extract(err.to_string()))?;
        }
        Ok(())
    }
}

/// 假读取器：按文件名给固定结论，其余按「读不出来」处理
///
/// 装完复核只关心「这个 jar 服务端能不能装载」，因此这里只需要能返回
/// 服务端侧结论与加载器归属。
struct FakeInspector {
    /// 文件名 → 结论
    specs: Vec<FakeSpec>,
    /// 是否为库（影响 `risk()` 的降级）
    library: bool,
}

/// 单个文件的固定结论
struct FakeSpec {
    name: String,
    server: SideSupport,
    /// 声明的加载器；空表示「没有加载器元数据」，不参与匹配判定
    loaders: Vec<ModLoader>,
    /// 该 jar 能提供的 modid（自身 id + `provides` 别名）
    provides: Vec<String>,
    /// 该 jar 声明为必需的依赖 modid
    requires: Vec<String>,
}

impl FakeInspector {
    fn new(server: &[(&str, SideSupport)]) -> Self {
        Self {
            specs: server
                .iter()
                .map(|(name, support)| FakeSpec {
                    name: (*name).to_owned(),
                    server: *support,
                    loaders: Vec::new(),
                    provides: Vec::new(),
                    requires: Vec::new(),
                })
                .collect(),
            library: false,
        }
    }

    fn library(mut self) -> Self {
        self.library = true;
        self
    }

    /// 指定某个文件声明的加载器（用于构造加载器不匹配）
    fn with_loaders(mut self, name: &str, loaders: &[ModLoader]) -> Self {
        if let Some(spec) = self.specs.iter_mut().find(|spec| spec.name == name) {
            spec.loaders = loaders.to_vec();
        }
        self
    }

    /// 指定某个 jar 能提供的 modid（自身 id + 别名）
    fn with_provides(mut self, name: &str, provides: &[&str]) -> Self {
        if let Some(spec) = self.specs.iter_mut().find(|spec| spec.name == name) {
            spec.provides = provides.iter().map(|id| (*id).to_owned()).collect();
        }
        self
    }

    /// 指定某个 jar 声明为必需的依赖 modid
    fn with_requires(mut self, name: &str, requires: &[&str]) -> Self {
        if let Some(spec) = self.specs.iter_mut().find(|spec| spec.name == name) {
            spec.requires = requires.iter().map(|id| (*id).to_owned()).collect();
        }
        self
    }
}

impl port::mod_::ModInspector for FakeInspector {
    fn inspect(
        &self,
        path: &Path,
    ) -> Result<domain::mod_::ModCapability, port::mod_::ModInspectError> {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let Some(spec) = self.specs.iter().find(|spec| spec.name == name) else {
            return Err(port::mod_::ModInspectError::NotAnArchive {
                path: path.to_path_buf(),
            });
        };
        let mut cap = domain::mod_::ModCapability::empty(path.display().to_string());
        cap.side = domain::mod_::SideVerdict::declared(SideSupport::Required, spec.server);
        cap.loaders.clone_from(&spec.loaders);
        cap.is_library = self.library;
        cap.provides.clone_from(&spec.provides);
        cap.depends = spec
            .requires
            .iter()
            .map(|id| domain::mod_::ModDependency::new(id.clone(), "", true))
            .collect();
        Ok(cap)
    }
}

/// 假下载器：记录请求、按预期大小写盘、可注入失败或清单哈希过期
struct FakeDownloader {
    requests: Arc<Mutex<Vec<DownloadRequest>>>,
    fail: bool,
    /// 批量阶段停在总量之前（模拟最后一个 chunk 的回调没发出来）
    short_progress: bool,
    /// 「文件名 → 实际字节的 sha1」：配置后，若请求的 expected 与之不符则返回
    /// `ChecksumMismatch { expected: 清单值, actual: 实际值 }`，模拟上游重新上传
    actual_hashes: Vec<(String, String)>,
}

impl FakeDownloader {
    fn ok() -> Self {
        Self {
            requests: Arc::new(Mutex::new(Vec::new())),
            fail: false,
            short_progress: false,
            actual_hashes: Vec::new(),
        }
    }

    fn failing() -> Self {
        Self {
            requests: Arc::new(Mutex::new(Vec::new())),
            fail: true,
            short_progress: false,
            actual_hashes: Vec::new(),
        }
    }

    /// 批量进度停在总量前一个字节，模拟真实下载器的尾部采样
    fn stopping_short(mut self) -> Self {
        self.short_progress = true;
        self
    }

    /// 指定某文件的实际字节 sha1（与清单不符时首轮报 mismatch）
    fn with_actual(mut self, filename: &str, sha1_hex: &str) -> Self {
        self.actual_hashes
            .push((filename.to_owned(), sha1_hex.to_owned()));
        self
    }

    fn actual_for(&self, request: &DownloadRequest) -> Option<&str> {
        let name = request.destination.file_name()?.to_str()?;
        self.actual_hashes
            .iter()
            .find(|(file, _)| file == name)
            .map(|(_, sha1)| sha1.as_str())
    }
}

#[async_trait]
impl ArtifactDownloader for FakeDownloader {
    async fn download(
        &self,
        request: &DownloadRequest,
        _progress: Option<&dyn ProgressSink>,
        _cancel: &CancellationToken,
    ) -> Result<DownloadedArtifact, DownloadError> {
        self.requests.lock().expect("seen").push(request.clone());
        if self.fail {
            return Err(DownloadError::Io(std::io::Error::other("injected")));
        }
        // 模拟上游重新上传：实际 sha1 与请求的 expected 不符时报 mismatch
        if let Some(actual) = self.actual_for(request).map(str::to_owned)
            && let Some(expected) = request.expected.as_ref()
            && expected.hex() != actual
        {
            return Err(DownloadError::ChecksumMismatch {
                expected: expected.hex().to_owned(),
                actual,
            });
        }
        let parent = request.destination.parent().expect("parent");
        std::fs::create_dir_all(parent).expect("mkdir");
        let len = request.expected_size.unwrap_or(1).max(1);
        let len = usize::try_from(len).expect("size fits usize");
        std::fs::write(&request.destination, vec![b'x'; len]).expect("write");
        Ok(DownloadedArtifact {
            path: request.destination.clone(),
            size: len as u64,
        })
    }

    /// 批量下载：按真实下载器的口径上报整批累计进度
    ///
    /// `short_progress` 时只报到 `total - 1`，模拟最后一个 chunk 的回调在收尾
    /// 之前没有发出来的情形（真实下载器按 chunk 回调，校验 / 重命名阶段不再
    /// 产生进度事件）。
    async fn download_many(
        &self,
        requests: &[DownloadRequest],
        _concurrency: usize,
        progress: Option<&dyn ProgressSink>,
        cancel: &CancellationToken,
    ) -> Vec<Result<DownloadedArtifact, DownloadError>> {
        let total: u64 = requests.iter().filter_map(|r| r.expected_size).sum();
        let all_known = requests.iter().all(|r| r.expected_size.is_some());
        let total = all_known.then_some(total);
        let mut done = 0_u64;
        let mut results = Vec::with_capacity(requests.len());
        for request in requests {
            let outcome = self.download(request, None, cancel).await;
            if let Ok(artifact) = &outcome {
                done += artifact.size;
                if let Some(sink) = progress
                    && !self.short_progress
                {
                    sink.on_progress(done, total);
                }
            }
            results.push(outcome);
        }
        if self.short_progress
            && let Some(sink) = progress
        {
            sink.on_progress(done.saturating_sub(1), total);
        }
        results
    }
}

/// 本文件的临时目录统一带 `modpack` 前缀（实现见 `testkit::temp_dir`）
fn scratch(name: &str) -> PathBuf {
    testkit::temp_dir(&format!("modpack-{name}"))
}

fn deps(pairs: &[(&str, &str)]) -> ModpackDependencies {
    ModpackDependencies {
        raw: pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect::<BTreeMap<_, _>>(),
    }
}

fn file(path: &str, size: u64, server: EnvTag) -> ModpackFile {
    ModpackFile::new(
        path.to_owned(),
        vec![format!("https://cdn.example.invalid/{path}")],
        size,
        ModpackHashes::default(),
        match server {
            EnvTag::None => None,
            EnvTag::Required => Some(domain::server::modpack::FileEnv {
                client: domain::server::modpack::EnvSupport::Required,
                server: domain::server::modpack::EnvSupport::Required,
            }),
            EnvTag::Unsupported => Some(domain::server::modpack::FileEnv {
                client: domain::server::modpack::EnvSupport::Required,
                server: domain::server::modpack::EnvSupport::Unsupported,
            }),
        },
    )
}

/// 带 sha1 的清单文件（仅客户端判定按 sha1 反查上游）
fn file_with_sha1(path: &str, size: u64, server: EnvTag, sha1: &str) -> ModpackFile {
    let mut file = file(path, size, server);
    file.hashes.sha1 = Some(sha1.to_owned());
    file
}

/// 40 位十六进制的假 sha1，内容不重要，只要可区分
fn sha1(tag: u8) -> String {
    format!("{tag:040x}")
}

#[derive(Clone, Copy)]
enum EnvTag {
    None,
    Required,
    Unsupported,
}

fn resolved() -> ResolvedModpack {
    ResolvedModpack {
        project_id: "P".to_owned(),
        version_id: "V".to_owned(),
        version_number: "1.0.0".to_owned(),
        file: ContentFile {
            location: "https://cdn.example.invalid/pack.mrpack"
                .parse()
                .expect("url"),
            filename: "pack.mrpack".to_owned(),
            size: 4,
            checksum: None,
        },
    }
}

fn service(
    index: ModpackIndex,
    overrides: Vec<(&str, &[u8])>,
    downloader: FakeDownloader,
) -> ModpackService {
    service_with_source(
        index,
        overrides,
        downloader,
        Arc::new(FakeModpackSource::new()),
    )
}

fn service_with_source(
    index: ModpackIndex,
    overrides: Vec<(&str, &[u8])>,
    downloader: FakeDownloader,
    source: Arc<dyn ModpackSource>,
) -> ModpackService {
    ModpackService::new(
        Arc::new(port::modpack::ModpackSourceRegistry::new(vec![source])),
        Arc::new(FakeExtractor {
            index,
            overrides: overrides
                .into_iter()
                .map(|(path, bytes)| (path.to_owned(), bytes.to_vec()))
                .collect(),
        }),
        Arc::new(downloader),
    )
}

/// 同上，但装上装完判定用的读取器
fn service_with_inspector(
    index: ModpackIndex,
    downloader: FakeDownloader,
    inspector: FakeInspector,
) -> ModpackService {
    service(index, Vec::new(), downloader).with_inspector(Arc::new(inspector))
}

/// 清单文件落到服务端对应子目录，且 overrides 也在
#[tokio::test]
async fn applies_files_and_overrides() {
    let index = ModpackIndex::new(
        1,
        "minecraft",
        "1.0.0",
        "Pack",
        deps(&[("minecraft", "1.21.1"), ("fabric-loader", "0.16.0")]),
        vec![
            file("mods/a.jar", 4, EnvTag::Required),
            file("config/x.toml", 2, EnvTag::None),
        ],
    )
    .expect("index");
    let service = service(index, vec![("pack.meta", b"meta")], FakeDownloader::ok());
    let dir = scratch("apply");

    let prepared = service
        .prepare(
            "P",
            ModpackInstallOptions::new(&dir),
            &CancellationToken::new(),
        )
        .await
        .expect("prepare");
    let applied = service
        .apply(&prepared, &dir, None, &CancellationToken::new())
        .await
        .expect("apply");

    assert_eq!(applied.file_count, 2);
    assert_eq!(applied.downloaded_bytes, 6);
    assert!(dir.join("mods/a.jar").is_file());
    assert!(dir.join("config/x.toml").is_file());
    // overrides 内容
    assert_eq!(std::fs::read(dir.join("pack.meta")).expect("meta"), b"meta");
    // 暂存的 .mrpack 在服务端目录下的 staging 里
    assert!(
        prepared
            .archive_path
            .starts_with(dir.join("modpack-staging"))
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// `prepare` 默认补全成员：CurseForge 清单只有上游 ID，不补全就没有下载地址
#[tokio::test]
async fn prepare_hydrates_members_by_default() {
    let index = ModpackIndex::new(
        1,
        "minecraft",
        "1.0.0",
        "Pack",
        deps(&[("minecraft", "1.20.1")]),
        vec![ModpackFile {
            path: "mods/1-2.jar".to_owned(),
            downloads: Vec::new(),
            size: 0,
            hashes: ModpackHashes::default(),
            env: None,
            project_id: Some("1".to_owned()),
            version_id: Some("2".to_owned()),
        }],
    )
    .expect("index");
    let source = Arc::new(FakeModpackSource::new().hydrating());
    let calls = source.hydrate_calls();
    let service = service_with_source(index, Vec::new(), FakeDownloader::ok(), source);
    let dir = scratch("hydrate-default");

    let prepared = service
        .prepare(
            "P",
            ModpackInstallOptions::new(&dir),
            &CancellationToken::new(),
        )
        .await
        .expect("prepare");

    assert_eq!(*calls.lock().expect("calls"), 1);
    assert_eq!(
        prepared.index.files[0].downloads,
        vec!["https://cdn.example.invalid/hydrated.jar".to_owned()]
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// 只为拿 MC 版本的 `metadata_only` 不触发成员补全
#[tokio::test]
async fn metadata_only_skips_hydration() {
    let index = ModpackIndex::new(
        1,
        "minecraft",
        "1.0.0",
        "Pack",
        deps(&[("minecraft", "1.20.1")]),
        vec![ModpackFile {
            path: "mods/1-2.jar".to_owned(),
            downloads: Vec::new(),
            size: 0,
            hashes: ModpackHashes::default(),
            env: None,
            project_id: Some("1".to_owned()),
            version_id: Some("2".to_owned()),
        }],
    )
    .expect("index");
    let source = Arc::new(FakeModpackSource::new().hydrating());
    let calls = source.hydrate_calls();
    let service = service_with_source(index, Vec::new(), FakeDownloader::ok(), source);
    let dir = scratch("hydrate-skip");

    let prepared = service
        .prepare(
            "P",
            ModpackInstallOptions::new(&dir).metadata_only(),
            &CancellationToken::new(),
        )
        .await
        .expect("prepare");

    assert_eq!(*calls.lock().expect("calls"), 0);
    assert!(prepared.index.files[0].downloads.is_empty());
    std::fs::remove_dir_all(&dir).ok();
}

/// 已取回的归档直接复用：不再下载 `.mrpack`
///
/// 现场：`server create` 在选包阶段已经把 `.mrpack` 下到本地，`prepare`
/// 若仍按清单重新下载，国际链路上等于把同一个包下两遍。
#[tokio::test]
async fn reuses_a_provided_archive_without_downloading() {
    let index = ModpackIndex::new(
        1,
        "minecraft",
        "1.0.0",
        "Pack",
        deps(&[("minecraft", "1.21.1")]),
        vec![file("mods/a.jar", 4, EnvTag::Required)],
    )
    .expect("index");
    let downloader = FakeDownloader::ok();
    let seen = downloader.requests.clone();
    let service = service(index, Vec::new(), downloader);
    let dir = scratch("reuse-archive");
    std::fs::create_dir_all(&dir).expect("mkdir");
    // 调用方已取回的归档
    let archive = dir.join("cached.mrpack");
    std::fs::write(&archive, b"mrpack").expect("write");

    let prepared = service
        .prepare(
            "P",
            ModpackInstallOptions::new(&dir).archive(&archive),
            &CancellationToken::new(),
        )
        .await
        .expect("prepare");

    assert_eq!(prepared.archive_path, archive);
    assert!(
        seen.lock().expect("seen").is_empty(),
        "复用归档时不该再下载: {:?}",
        seen.lock().expect("seen")
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// `server: unsupported` 的文件不落盘
#[tokio::test]
async fn skips_server_unsupported_files() {
    let index = ModpackIndex::new(
        1,
        "minecraft",
        "1.0.0",
        "Pack",
        deps(&[("minecraft", "1.21.1")]),
        vec![
            file("mods/server.jar", 4, EnvTag::Required),
            file("mods/client-only.jar", 4, EnvTag::Unsupported),
        ],
    )
    .expect("index");
    let service = service(index, Vec::new(), FakeDownloader::ok());
    let dir = scratch("skip");

    let prepared = service
        .prepare(
            "P",
            ModpackInstallOptions::new(&dir),
            &CancellationToken::new(),
        )
        .await
        .expect("prepare");
    service
        .apply(&prepared, &dir, None, &CancellationToken::new())
        .await
        .expect("apply");

    assert!(dir.join("mods/server.jar").is_file());
    assert!(
        !dir.join("mods/client-only.jar").exists(),
        "客户端专属文件不该落盘"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// 头文件被上游标成仅客户端、但被包内其他成员依赖时仍然要装
///
/// 现场：Aged 的 `satin-2.0.0.jar` 上游 `server_side: unsupported`，而
/// `environmentz` 硬依赖 modid `satin`。按「仅客户端」跳过它，服务端启动
/// 直接 `HARD_DEP_NO_CANDIDATE` 起不来。
#[tokio::test]
async fn keeps_client_only_file_that_pack_members_depend_on() {
    let satin = sha1(1);
    let index = ModpackIndex::new(
        1,
        "minecraft",
        "1.0.0",
        "Pack",
        deps(&[("minecraft", "1.21.1")]),
        vec![
            file_with_sha1("mods/environmentz.jar", 4, EnvTag::Required, &sha1(2)),
            file_with_sha1("mods/satin.jar", 4, EnvTag::Required, &satin),
            file_with_sha1("mods/sodium-extra.jar", 4, EnvTag::Required, &sha1(3)),
        ],
    )
    .expect("index");
    let source = Arc::new(
        FakeModpackSource::new()
            // 两者上游都标仅客户端，但只有 satin 被 environmentz 依赖
            .client_only(&[satin.as_str(), sha1(3).as_str()])
            .depended_on(&[satin.as_str()]),
    );
    let service = service_with_source(index, Vec::new(), FakeDownloader::ok(), source);
    let dir = scratch("dep-keep");

    let prepared = service
        .prepare(
            "P",
            ModpackInstallOptions::new(&dir),
            &CancellationToken::new(),
        )
        .await
        .expect("prepare");
    let applied = service
        .apply(&prepared, &dir, None, &CancellationToken::new())
        .await
        .expect("apply");

    assert!(
        dir.join("mods/satin.jar").is_file(),
        "被依赖的库必须装上，否则服务端起不来"
    );
    assert!(
        !dir.join("mods/sodium-extra.jar").exists(),
        "没人依赖的仅客户端 mod 仍然跳过"
    );
    assert_eq!(applied.skipped_client_only, 1);
    assert_eq!(
        applied.skipped_client_only_files,
        vec!["mods/sodium-extra.jar".to_owned()],
        "跳过的文件要能列出，供入口回显具体是哪一个"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// 装完读 jar：服务端装载不了的 mod 报出来，但**不动**文件
///
/// 清单与上游声明都写 `server: required` 也可能装错——整合包作者常把
/// Sodium / ETF 一类纯客户端模组标成必需。装完这次读文件是唯一的兜底，
/// 结论交给用户处置：工具单方面移走文件，用户只能从结果反推发生了什么。
#[tokio::test]
async fn reports_mods_that_cannot_load_on_a_server() {
    let index = ModpackIndex::new(
        1,
        "minecraft",
        "1.0.0",
        "Pack",
        deps(&[("minecraft", "1.21.1"), ("fabric-loader", "0.16.0")]),
        vec![
            file("mods/good.jar", 4, EnvTag::Required),
            file("mods/client-only.jar", 4, EnvTag::Required),
        ],
    )
    .expect("index");
    let service = service_with_inspector(
        index,
        FakeDownloader::ok(),
        FakeInspector::new(&[
            ("good.jar", SideSupport::Required),
            ("client-only.jar", SideSupport::Unsupported),
        ]),
    );
    let dir = scratch("report-client-only");

    let prepared = service
        .prepare(
            "P",
            ModpackInstallOptions::new(&dir),
            &CancellationToken::new(),
        )
        .await
        .expect("prepare");
    let applied = service
        .apply(&prepared, &dir, None, &CancellationToken::new())
        .await
        .expect("apply");

    assert_eq!(
        applied.blocked,
        vec![ModBlocked {
            file: "mods/client-only.jar".to_owned(),
            blocker: ModBlocker::ClientOnly,
        }],
        "只有装载不了的那一个被报出来"
    );
    assert!(
        dir.join("mods/client-only.jar").is_file(),
        "安装不替用户做处置决定，文件留在原地"
    );
    assert_eq!(applied.file_count, 2, "文件数按清单实际落地算");
    std::fs::remove_dir_all(&dir).ok();
}

/// 上游声明「a 必需 b」而 b 的 jar 也确实声明了 b → 救援成立，两个都留
///
/// 现场：`b` 被上游标成仅客户端（`server_side: unsupported`），本会被丢弃；
/// 但会装的 `a` 声明硬依赖 `b`，不动点把它救回来。下载后用 `a` 的 jar
/// `depends` 复核，声明属实，不该撤回。
#[tokio::test]
async fn keeps_a_rescue_the_jar_depends_backs() {
    let (hash_a, hash_b) = (sha1(0xa1), sha1(0xb2));
    let index = ModpackIndex::new(
        1,
        "minecraft",
        "1.0.0",
        "Pack",
        deps(&[("minecraft", "1.21.1"), ("fabric-loader", "0.16.0")]),
        vec![
            file_with_sha1("mods/a.jar", 4, EnvTag::Required, &hash_a),
            file_with_sha1("mods/b.jar", 4, EnvTag::Required, &hash_b),
        ],
    )
    .expect("index");
    let source: Arc<dyn ModpackSource> = Arc::new(
        FakeModpackSource::new()
            .member(&hash_a, "a", &["b"])
            .member(&hash_b, "b", &[])
            .client_only(&[hash_b.as_str()]),
    );
    let inspector = FakeInspector::new(&[
        ("a.jar", SideSupport::Required),
        ("b.jar", SideSupport::Required),
    ])
    .with_provides("a.jar", &["a"])
    .with_provides("b.jar", &["b"])
    .with_requires("a.jar", &["b"]);
    let service = service_with_source(index, Vec::new(), FakeDownloader::ok(), source)
        .with_inspector(Arc::new(inspector));
    let dir = scratch("rescue-kept");

    let prepared = service
        .prepare(
            "P",
            ModpackInstallOptions::new(&dir),
            &CancellationToken::new(),
        )
        .await
        .expect("prepare");
    let applied = service
        .apply(&prepared, &dir, None, &CancellationToken::new())
        .await
        .expect("apply");

    assert!(dir.join("mods/a.jar").is_file());
    assert!(
        dir.join("mods/b.jar").is_file(),
        "jar 的 depends 证实了救援，不该撤回"
    );
    assert_eq!(applied.file_count, 2);
    assert_eq!(applied.skipped_client_only, 0);
    assert!(applied.skipped_client_only_files.is_empty());
    std::fs::remove_dir_all(&dir).ok();
}

/// 上游声明「a 必需 b」而 a 的 jar 根本没声明 → 假救援，落盘后撤回删除
///
/// 现场：Aged 的 `modmenu` / `mcqoy`，上游称被别的成员必需，jar 里却没有
/// 对应 `depends`。加载器解析只读 jar 的 `depends`，删掉不会触发解析期缺失。
#[tokio::test]
async fn withdraws_a_false_dependency_rescue() {
    let (hash_a, hash_b) = (sha1(0xc3), sha1(0xd4));
    let index = ModpackIndex::new(
        1,
        "minecraft",
        "1.0.0",
        "Pack",
        deps(&[("minecraft", "1.21.1"), ("fabric-loader", "0.16.0")]),
        vec![
            file_with_sha1("mods/a.jar", 4, EnvTag::Required, &hash_a),
            file_with_sha1("mods/b.jar", 4, EnvTag::Required, &hash_b),
        ],
    )
    .expect("index");
    let source: Arc<dyn ModpackSource> = Arc::new(
        FakeModpackSource::new()
            .member(&hash_a, "a", &["b"])
            .member(&hash_b, "b", &[])
            .client_only(&[hash_b.as_str()]),
    );
    let inspector = FakeInspector::new(&[
        ("a.jar", SideSupport::Required),
        ("b.jar", SideSupport::Required),
    ])
    .with_provides("a.jar", &["a"])
    .with_provides("b.jar", &["b"]);
    // a 的 jar 没有声明 b（假救援）
    let service = service_with_source(index, Vec::new(), FakeDownloader::ok(), source)
        .with_inspector(Arc::new(inspector));
    let dir = scratch("rescue-withdrawn");

    let prepared = service
        .prepare(
            "P",
            ModpackInstallOptions::new(&dir),
            &CancellationToken::new(),
        )
        .await
        .expect("prepare");
    let applied = service
        .apply(&prepared, &dir, None, &CancellationToken::new())
        .await
        .expect("apply");

    assert!(dir.join("mods/a.jar").is_file());
    assert!(
        !dir.join("mods/b.jar").exists(),
        "jar 的 depends 没有证实救援，应撤回删除"
    );
    assert_eq!(applied.file_count, 1);
    assert_eq!(applied.skipped_client_only, 1);
    assert_eq!(applied.skipped_client_only_files, vec!["mods/b.jar"]);
    std::fs::remove_dir_all(&dir).ok();
}

/// 加载器对不上要报出来——这是 forge 整合包里混进 fabric jar 的现场
///
/// 这类文件在 `mods/` 里加载器根本不会尝试装载，但会以「找不到入口点」的
/// 形式让整次启动失败，报错里只有类名。Forge 系服务端上的 Fabric 专用 jar
/// 差的是一个 Sinytra Connector 桥，因此按目录聚合成一条「缺桥」，补桥即可
/// 跑起来；只有真的无法靠桥解决时（MC 版本不符等）才落到 `Mismatch`。
#[tokio::test]
async fn reports_mods_from_another_loader() {
    let index = ModpackIndex::new(
        1,
        "minecraft",
        "1.20.1",
        "Pack",
        deps(&[("minecraft", "1.20.1"), ("forge", "47.2.0")]),
        vec![
            file("mods/forge-mod.jar", 4, EnvTag::Required),
            file("mods/fabric-mod.jar", 4, EnvTag::Required),
        ],
    )
    .expect("index");
    let service = service_with_inspector(
        index,
        FakeDownloader::ok(),
        FakeInspector::new(&[
            ("forge-mod.jar", SideSupport::Required),
            ("fabric-mod.jar", SideSupport::Required),
        ])
        .with_loaders("forge-mod.jar", &[ModLoader::Forge])
        .with_loaders("fabric-mod.jar", &[ModLoader::Fabric]),
    );
    let dir = scratch("report-loader");

    let prepared = service
        .prepare(
            "P",
            ModpackInstallOptions::new(&dir),
            &CancellationToken::new(),
        )
        .await
        .expect("prepare");
    let applied = service
        .apply(&prepared, &dir, None, &CancellationToken::new())
        .await
        .expect("apply");

    // Fabric 专用 mod 落在 Forge 整合包里：补 Sinytra Connector 就能跑，因此
    // 按目录聚合成一条「缺桥」，而不是逐个文件报不匹配（逐个报会把控制台刷满
    // 同一句说明，处置却是同一条）
    assert_eq!(applied.blocked.len(), 1, "{:?}", applied.blocked);
    assert_eq!(applied.blocked[0].file, "mods");
    match &applied.blocked[0].blocker {
        ModBlocker::MissingBridge { loader, files } => {
            assert_eq!(loader, "fabric");
            assert_eq!(files, &["mods/fabric-mod.jar".to_owned()]);
        }
        other => panic!("原因要落在缺桥维度上: {other:?}"),
    }
    std::fs::remove_dir_all(&dir).ok();
}

/// 库的 `environment: client` 是误标高发区：判成不可装载会把别人的硬依赖删掉
#[tokio::test]
async fn library_marked_client_is_not_reported_as_blocking() {
    let index = ModpackIndex::new(
        1,
        "minecraft",
        "1.0.0",
        "Pack",
        deps(&[("minecraft", "1.21.1"), ("fabric-loader", "0.16.0")]),
        vec![file("mods/lib.jar", 4, EnvTag::Required)],
    )
    .expect("index");
    let service = service_with_inspector(
        index,
        FakeDownloader::ok(),
        FakeInspector::new(&[("lib.jar", SideSupport::Unsupported)]).library(),
    );
    let dir = scratch("report-library");

    let prepared = service
        .prepare(
            "P",
            ModpackInstallOptions::new(&dir),
            &CancellationToken::new(),
        )
        .await
        .expect("prepare");
    let applied = service
        .apply(&prepared, &dir, None, &CancellationToken::new())
        .await
        .expect("apply");

    assert!(
        applied.blocked.is_empty(),
        "库类项目标 client 多半是误标，不该报成阻断: {:?}",
        applied.blocked
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// 非 `mods/` 的文件不参与装完复核：服务端根本不加载它们
#[tokio::test]
async fn audit_ignores_files_outside_mods() {
    let index = ModpackIndex::new(
        1,
        "minecraft",
        "1.0.0",
        "Pack",
        deps(&[("minecraft", "1.21.1")]),
        vec![file("config/x.toml", 2, EnvTag::None)],
    )
    .expect("index");
    let service = service_with_inspector(
        index,
        FakeDownloader::ok(),
        FakeInspector::new(&[("x.toml", SideSupport::Unsupported)]),
    );
    let dir = scratch("audit-nonmod");

    let prepared = service
        .prepare(
            "P",
            ModpackInstallOptions::new(&dir),
            &CancellationToken::new(),
        )
        .await
        .expect("prepare");
    let applied = service
        .apply(&prepared, &dir, None, &CancellationToken::new())
        .await
        .expect("apply");

    assert!(dir.join("config/x.toml").is_file(), "配置文件不该被动");
    assert!(applied.blocked.is_empty());
    std::fs::remove_dir_all(&dir).ok();
}

/// 装完把清单快照落到 `.mcsup-modpack/manifest.json`
#[tokio::test]
async fn apply_writes_manifest_snapshot() {
    let index = ModpackIndex::new(
        1,
        "minecraft",
        "4.0.1",
        "Aged",
        deps(&[("minecraft", "1.21.1"), ("fabric-loader", "0.20.1")]),
        vec![file("mods/satin-2.0.0.jar", 4, EnvTag::Required)],
    )
    .expect("index");
    let service = service(index, Vec::new(), FakeDownloader::ok());
    let dir = scratch("snapshot");

    let prepared = service
        .prepare(
            "P",
            ModpackInstallOptions::new(&dir),
            &CancellationToken::new(),
        )
        .await
        .expect("prepare");
    service
        .apply(&prepared, &dir, None, &CancellationToken::new())
        .await
        .expect("apply");

    let snapshot = service::ModpackManifestSnapshot::load(&dir)
        .await
        .expect("快照应已写入");
    assert_eq!(snapshot.minecraft, "1.21.1");
    let loader = snapshot.loader.expect("记下加载器");
    assert_eq!(loader.name, "fabric");
    assert_eq!(loader.version, "0.20.1");
    assert_eq!(snapshot.project_id, "P");
    assert_eq!(snapshot.version_id, "V");
    assert_eq!(snapshot.files.len(), 1);
    assert_eq!(snapshot.files[0].path, "mods/satin-2.0.0.jar");
    std::fs::remove_dir_all(&dir).ok();
}

/// 已存在同大小文件时不重复下载
#[tokio::test]
async fn reuses_existing_same_size_file() {
    let index = ModpackIndex::new(
        1,
        "minecraft",
        "1.0.0",
        "Pack",
        deps(&[("minecraft", "1.21.1")]),
        vec![file("mods/a.jar", 4, EnvTag::Required)],
    )
    .expect("index");
    let downloader = FakeDownloader::ok();
    let seen = downloader.requests.clone();
    let service = service(index, Vec::new(), downloader);
    let dir = scratch("reuse");
    std::fs::create_dir_all(dir.join("mods")).expect("mkdir");
    std::fs::write(dir.join("mods/a.jar"), b"xxxx").expect("seed");

    let prepared = service
        .prepare(
            "P",
            ModpackInstallOptions::new(&dir),
            &CancellationToken::new(),
        )
        .await
        .expect("prepare");
    let applied = service
        .apply(&prepared, &dir, None, &CancellationToken::new())
        .await
        .expect("apply");

    assert_eq!(applied.reused, 1);
    assert_eq!(applied.downloaded_bytes, 0);
    // 只有 .mrpack 那一次下载，没有任何 mod 下载
    assert_eq!(seen.lock().expect("seen").len(), 1);
    std::fs::remove_dir_all(&dir).ok();
}

/// 清单里没有 MC 版本：prepare 能读到清单，但调用方取版本时报错
#[tokio::test]
async fn missing_minecraft_is_reported() {
    let index = ModpackIndex::new(
        1,
        "minecraft",
        "1.0.0",
        "Pack",
        deps(&[("fabric-loader", "0.16.0")]),
        Vec::new(),
    )
    .expect("index");
    let service = service(index, Vec::new(), FakeDownloader::ok());
    let dir = scratch("nomc");

    let prepared = service
        .prepare(
            "P",
            ModpackInstallOptions::new(&dir),
            &CancellationToken::new(),
        )
        .await
        .expect("prepare");
    assert!(matches!(
        prepared.minecraft_version(),
        Err(ModpackError::MissingMinecraft(_))
    ));
    std::fs::remove_dir_all(&dir).ok();
}

/// 下载 .mrpack 失败 → prepare 报 Download 错误
#[tokio::test]
async fn mrpack_download_failure_propagates() {
    let index = ModpackIndex::new(
        1,
        "minecraft",
        "1.0.0",
        "Pack",
        deps(&[("minecraft", "1.21.1")]),
        Vec::new(),
    )
    .expect("index");
    let service = service(index, Vec::new(), FakeDownloader::failing());
    let dir = scratch("dlfail");

    let err = service
        .prepare(
            "P",
            ModpackInstallOptions::new(&dir),
            &CancellationToken::new(),
        )
        .await
        .expect_err("应失败");
    assert!(matches!(err, ModpackError::Download(_)), "{err:?}");
    std::fs::remove_dir_all(&dir).ok();
}

/// 清单文件下载失败 → apply 报 Download 错误，overrides 已铺（可重试）
#[tokio::test]
async fn file_download_failure_propagates() {
    let index = ModpackIndex::new(
        1,
        "minecraft",
        "1.0.0",
        "Pack",
        deps(&[("minecraft", "1.21.1")]),
        vec![file("mods/a.jar", 4, EnvTag::Required)],
    )
    .expect("index");
    let service = service(
        index,
        vec![("pack.meta", b"meta")],
        FakeDownloader::failing(),
    );
    let dir = scratch("filefail");

    let prepared = service
        .prepare(
            "P",
            ModpackInstallOptions::new(&dir),
            &CancellationToken::new(),
        )
        .await
        .expect_err("prepare 也要下载 .mrpack");
    assert!(
        matches!(prepared, ModpackError::Download(_)),
        "{prepared:?}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// 未知来源与无来源
#[tokio::test]
async fn unknown_source_is_reported() {
    let index =
        ModpackIndex::new(1, "minecraft", "1.0.0", "Pack", deps(&[]), Vec::new()).expect("index");
    let service = service(index, Vec::new(), FakeDownloader::ok());
    let err = service
        .prepare(
            "P",
            ModpackInstallOptions::new(Path::new("/tmp")).source("absent"),
            &CancellationToken::new(),
        )
        .await
        .expect_err("应失败");
    assert!(matches!(err, ModpackError::UnknownSource(_)), "{err:?}");
}

/// 上游标注 `server_side=unsupported` 的模组，即使清单写 `server: required`
/// 也不装到服务端；下载列表里不应出现它
#[tokio::test]
async fn skips_upstream_client_only_mods() {
    let client_hash = sha1(1);
    let server_hash = sha1(2);
    let index = ModpackIndex::new(
        1,
        "minecraft",
        "1.0.0",
        "Pack",
        deps(&[("minecraft", "1.21.1")]),
        vec![
            file_with_sha1("mods/server.jar", 4, EnvTag::Required, &server_hash),
            file_with_sha1("mods/sodium.jar", 6, EnvTag::Required, &client_hash),
        ],
    )
    .expect("index");
    let source = FakeModpackSource::new().client_only(&[client_hash.as_str()]);
    let queried = source.queried();
    let downloader = FakeDownloader::ok();
    let seen = downloader.requests.clone();
    let service = service_with_source(index, Vec::new(), downloader, Arc::new(source));
    let dir = scratch("clientonly");

    let prepared = service
        .prepare(
            "P",
            ModpackInstallOptions::new(&dir),
            &CancellationToken::new(),
        )
        .await
        .expect("prepare");
    let applied = service
        .apply(&prepared, &dir, None, &CancellationToken::new())
        .await
        .expect("apply");

    assert!(
        dir.join("mods/server.jar").is_file(),
        "服务端模组应落盘: {}",
        dir.display()
    );
    assert!(
        !dir.join("mods/sodium.jar").exists(),
        "上游标注仅客户端的模组不该落盘: {}",
        dir.display()
    );
    assert_eq!(
        applied.skipped_client_only, 1,
        "应报告跳过了 1 个仅客户端模组: {applied:?}"
    );
    assert_eq!(
        applied.file_count, 1,
        "file_count 只算实际安装的文件: {applied:?}"
    );
    let downloads: Vec<String> = seen
        .lock()
        .expect("seen")
        .iter()
        .map(|request| request.location.to_string())
        .collect();
    assert!(
        downloads.iter().all(|url| !url.contains("sodium.jar")),
        "不该下载仅客户端模组，实际请求: {downloads:?}"
    );
    // 查询只发一次，且带上清单里两个 mod 的 sha1
    let batches = queried.lock().expect("queried").clone();
    assert_eq!(batches.len(), 1, "一次 apply 只应查一次元数据: {batches:?}");
    assert_eq!(
        batches[0].iter().cloned().collect::<HashSet<_>>(),
        HashSet::from([client_hash, server_hash]),
        "应把清单里 mods 的 sha1 全部交给来源: {batches:?}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// 上一次安装留下的仅客户端模组要被清掉，否则重装后服务端仍然起不来
#[tokio::test]
async fn removes_previously_installed_client_only_mod() {
    let client_hash = sha1(3);
    let index = ModpackIndex::new(
        1,
        "minecraft",
        "1.0.0",
        "Pack",
        deps(&[("minecraft", "1.21.1")]),
        vec![file_with_sha1(
            "mods/embeddium.jar",
            5,
            EnvTag::Required,
            &client_hash,
        )],
    )
    .expect("index");
    let source = FakeModpackSource::new().client_only(&[client_hash.as_str()]);
    let downloader = FakeDownloader::ok();
    let service = service_with_source(index, Vec::new(), downloader, Arc::new(source));
    let dir = scratch("clientonly-stale");
    std::fs::create_dir_all(dir.join("mods")).expect("mkdir");
    std::fs::write(dir.join("mods/embeddium.jar"), b"stale").expect("seed");

    let prepared = service
        .prepare(
            "P",
            ModpackInstallOptions::new(&dir),
            &CancellationToken::new(),
        )
        .await
        .expect("prepare");
    let applied = service
        .apply(&prepared, &dir, None, &CancellationToken::new())
        .await
        .expect("apply");

    assert!(
        !dir.join("mods/embeddium.jar").exists(),
        "旧的仅客户端模组应被删除: {}",
        dir.display()
    );
    assert_eq!(applied.skipped_client_only, 1, "{applied:?}");
    assert_eq!(applied.reused, 0, "被删掉的文件不算复用: {applied:?}");
    assert_eq!(applied.downloaded_bytes, 0, "{applied:?}");
    std::fs::remove_dir_all(&dir).ok();
}

/// 只有 `mods/` 下的 `.jar` 才需要查上游：配置、资源包、以及由 overrides
/// 提供的文件都不该占用请求预算
///
/// 清单声明 `server: unsupported` 的 jar **仍要反查**：它可能就是别人硬依赖
/// 的库，跳过它之前得先知道依赖关系。反查回来没人依赖，才真的跳过。
#[tokio::test]
async fn only_mod_jars_are_queried() {
    // 没有下载地址：内容由 overrides/ 提供，不该反查也不能下载
    let mut override_mod = file_with_sha1("mods/from-override.jar", 4, EnvTag::Required, &sha1(15));
    override_mod.downloads.clear();
    let index = ModpackIndex::new(
        1,
        "minecraft",
        "1.0.0",
        "Pack",
        deps(&[("minecraft", "1.21.1")]),
        vec![
            file_with_sha1("mods/a.jar", 4, EnvTag::Required, &sha1(10)),
            file_with_sha1("mods/sub/b.JAR", 4, EnvTag::None, &sha1(11)),
            file_with_sha1("config/x.toml", 2, EnvTag::None, &sha1(12)),
            file_with_sha1("resourcepacks/rp.zip", 2, EnvTag::None, &sha1(13)),
            // 清单判定服务端不支持，但它可能被别的成员硬依赖：要反查
            file_with_sha1("mods/client-env.jar", 4, EnvTag::Unsupported, &sha1(14)),
            // 清单没给 sha1：无法反查，仍按清单安装
            file("mods/no-hash.jar", 4, EnvTag::Required),
            override_mod,
        ],
    )
    .expect("index");
    let source = FakeModpackSource::new();
    let queried = source.queried();
    let service = service_with_source(index, Vec::new(), FakeDownloader::ok(), Arc::new(source));
    let dir = scratch("onlymods");

    let prepared = service
        .prepare(
            "P",
            ModpackInstallOptions::new(&dir),
            &CancellationToken::new(),
        )
        .await
        .expect("prepare");
    let applied = service
        .apply(&prepared, &dir, None, &CancellationToken::new())
        .await
        .expect("apply");

    let batches = queried.lock().expect("queried").clone();
    assert_eq!(batches.len(), 1, "{batches:?}");
    assert_eq!(
        batches[0].iter().cloned().collect::<HashSet<_>>(),
        HashSet::from([sha1(10), sha1(11), sha1(14)]),
        "只应反查 mods/ 下的 jar（扩展名大小写不敏感），含 env 丢弃项: {batches:?}"
    );
    assert!(dir.join("mods/no-hash.jar").is_file(), "没有 sha1 也要装");
    assert!(
        !dir.join("mods/from-override.jar").exists(),
        "没有下载地址的文件只由 overrides 提供，apply 不该下载它"
    );
    assert!(
        !dir.join("mods/client-env.jar").exists(),
        "没人依赖的 env 丢弃项仍然跳过"
    );
    assert_eq!(
        applied.skipped_client_only, 1,
        "跳过的要报出来: {applied:?}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// 清单把库标成 `server: unsupported`、而成员硬依赖它时，库要装回来
///
/// 现场：cobbleverse 的 `athena` / `fusion` 在 `modrinth.index.json` 里是
/// `env.server: unsupported`，而 `CobbleFurnies` / `rechiseled` 的
/// `fabric.mod.json` 硬依赖它们。只按 env 过滤会让服务端以
/// `HARD_DEP_NO_CANDIDATE` 起不来。
#[tokio::test]
async fn keeps_env_unsupported_member_that_pack_members_depend_on() {
    let athena = sha1(31);
    let index = ModpackIndex::new(
        1,
        "minecraft",
        "1.0.0",
        "Pack",
        deps(&[("minecraft", "1.21.1"), ("fabric-loader", "0.16.0")]),
        vec![
            file_with_sha1("mods/cobblefurnies.jar", 4, EnvTag::Required, &sha1(30)),
            // env 声明服务端不支持，但 cobblefurnies 硬依赖它
            file_with_sha1("mods/athena.jar", 4, EnvTag::Unsupported, &athena),
            // 同样被 env 丢掉、没人依赖的纯客户端优化 mod
            file_with_sha1("mods/sodium-extra.jar", 4, EnvTag::Unsupported, &sha1(32)),
        ],
    )
    .expect("index");
    let source = Arc::new(
        FakeModpackSource::new()
            .member(&sha1(30), "cobblefurnies", &["athena"])
            .member(&athena, "athena", &[])
            .member(&sha1(32), "sodium-extra", &[]),
    );
    let service = service_with_source(index, Vec::new(), FakeDownloader::ok(), source);
    let dir = scratch("env-dep-keep");

    let prepared = service
        .prepare(
            "P",
            ModpackInstallOptions::new(&dir),
            &CancellationToken::new(),
        )
        .await
        .expect("prepare");
    let applied = service
        .apply(&prepared, &dir, None, &CancellationToken::new())
        .await
        .expect("apply");

    assert!(
        dir.join("mods/athena.jar").is_file(),
        "被硬依赖的库必须装回来，否则服务端起不来: {}",
        dir.display()
    );
    assert!(
        !dir.join("mods/sodium-extra.jar").exists(),
        "没人依赖的 env 丢弃项仍然跳过"
    );
    assert_eq!(
        applied.skipped_client_only_files,
        vec!["mods/sodium-extra.jar".to_owned()],
        "只报真正跳过的那一个"
    );
    assert_eq!(applied.file_count, 2, "{applied:?}");
    std::fs::remove_dir_all(&dir).ok();
}

/// 元数据查询失败时中止安装：带着未知的仅客户端状态继续落盘，会让服务端
/// 在启动阶段崩掉，且错误现场远离真正原因
#[tokio::test]
async fn metadata_failure_aborts_apply() {
    let index = ModpackIndex::new(
        1,
        "minecraft",
        "1.0.0",
        "Pack",
        deps(&[("minecraft", "1.21.1")]),
        vec![file_with_sha1("mods/a.jar", 4, EnvTag::Required, &sha1(20))],
    )
    .expect("index");
    let source = FakeModpackSource::new().failing();
    let downloader = FakeDownloader::ok();
    let seen = downloader.requests.clone();
    let service = service_with_source(index, Vec::new(), downloader, Arc::new(source));
    let dir = scratch("metadatafail");

    let prepared = service
        .prepare(
            "P",
            ModpackInstallOptions::new(&dir),
            &CancellationToken::new(),
        )
        .await
        .expect("prepare");
    let err = service
        .apply(&prepared, &dir, None, &CancellationToken::new())
        .await
        .expect_err("元数据失败应中止");

    assert!(matches!(err, ModpackError::Source(_)), "{err:?}");
    assert!(
        !dir.join("mods/a.jar").exists(),
        "中止后不该落任何清单文件: {}",
        dir.display()
    );
    // 只有 .mrpack 那一次下载
    assert_eq!(
        seen.lock().expect("seen").len(),
        1,
        "元数据失败前不该下载 mod"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// 来源不支持元数据查询时保持旧行为：清单写什么就装什么
#[tokio::test]
async fn source_without_metadata_keeps_manifest_files() {
    let index = ModpackIndex::new(
        1,
        "minecraft",
        "1.0.0",
        "Pack",
        deps(&[("minecraft", "1.21.1")]),
        vec![file_with_sha1("mods/a.jar", 4, EnvTag::Required, &sha1(30))],
    )
    .expect("index");
    let legacy = LegacyModpackSource(FakeModpackSource::new());
    let service = service_with_source(index, Vec::new(), FakeDownloader::ok(), Arc::new(legacy));
    let dir = scratch("legacy");

    let prepared = service
        .prepare(
            "P",
            ModpackInstallOptions::new(&dir),
            &CancellationToken::new(),
        )
        .await
        .expect("prepare");
    let applied = service
        .apply(&prepared, &dir, None, &CancellationToken::new())
        .await
        .expect("apply");

    assert!(dir.join("mods/a.jar").is_file(), "旧行为应照常安装");
    assert_eq!(applied.skipped_client_only, 0, "{applied:?}");
    assert_eq!(applied.file_count, 1, "{applied:?}");
    std::fs::remove_dir_all(&dir).ok();
}

/// 清单里没有模组时不发元数据请求
#[tokio::test]
async fn no_mods_means_no_metadata_query() {
    let index = ModpackIndex::new(
        1,
        "minecraft",
        "1.0.0",
        "Pack",
        deps(&[("minecraft", "1.21.1")]),
        vec![file_with_sha1(
            "config/x.toml",
            2,
            EnvTag::Required,
            &sha1(40),
        )],
    )
    .expect("index");
    let source = FakeModpackSource::new();
    let queried = source.queried();
    let service = service_with_source(index, Vec::new(), FakeDownloader::ok(), Arc::new(source));
    let dir = scratch("nomods");

    let prepared = service
        .prepare(
            "P",
            ModpackInstallOptions::new(&dir),
            &CancellationToken::new(),
        )
        .await
        .expect("prepare");
    service
        .apply(&prepared, &dir, None, &CancellationToken::new())
        .await
        .expect("apply");

    assert!(
        queried.lock().expect("queried").is_empty(),
        "没有 mod 时不该查上游",
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// `prepare` 记下的来源名在 `apply` 时找不到 → 报未知来源，而不是默默用默认来源
#[tokio::test]
async fn unknown_source_in_prepared_is_reported() {
    let index = ModpackIndex::new(
        1,
        "minecraft",
        "1.0.0",
        "Pack",
        deps(&[("minecraft", "1.21.1")]),
        vec![file_with_sha1("mods/a.jar", 4, EnvTag::Required, &sha1(50))],
    )
    .expect("index");
    let dir = scratch("ghost");
    let prepared = ModpackPrepared {
        source: "ghost",
        resolved: resolved(),
        index,
        archive_path: PathBuf::from("/tmp/ghost.mrpack"),
    };
    let service = service(prepared.index.clone(), Vec::new(), FakeDownloader::ok());

    let err = service
        .apply(&prepared, &dir, None, &CancellationToken::new())
        .await
        .expect_err("来源不在注册表里应报错");
    assert!(
        matches!(&err, ModpackError::UnknownSource(name) if name == "ghost"),
        "{err:?}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

// ---------------------------------------------------------------------------
// 清单哈希过期（上游文件被重新上传）的回退
// ---------------------------------------------------------------------------

/// 清单 sha1 与下载字节不符，但上游权威 sha1 与字节一致：接受并记入 `stale_hashes`
#[tokio::test]
async fn stale_manifest_hash_accepted_when_upstream_agrees() {
    let stale = sha1(0xaa); // 清单里打包时的旧哈希
    let current = sha1(0xbb); // 上游当前文件的真实哈希
    let index = ModpackIndex::new(
        1,
        "minecraft",
        "1.0.0",
        "Pack",
        deps(&[("minecraft", "1.20.1"), ("forge", "47.3.12")]),
        vec![file_with_sha1(
            "mods/caelus.jar",
            4,
            EnvTag::Required,
            &stale,
        )],
    )
    .expect("index");
    let source = FakeModpackSource::new().authoritative("caelus.jar", &current);
    let calls = source.authoritative_calls();
    let downloader = FakeDownloader::ok().with_actual("caelus.jar", &current);
    let requests = downloader.requests.clone();
    let service = service_with_source(index, Vec::new(), downloader, Arc::new(source));
    let dir = scratch("stale-ok");

    let prepared = service
        .prepare(
            "P",
            ModpackInstallOptions::new(&dir),
            &CancellationToken::new(),
        )
        .await
        .expect("prepare");
    let applied = service
        .apply(&prepared, &dir, None, &CancellationToken::new())
        .await
        .expect("应接受上游权威哈希并完成安装");

    assert_eq!(applied.stale_hashes, vec!["mods/caelus.jar".to_owned()]);
    assert_eq!(applied.downloaded_bytes, 4);
    assert!(dir.join("mods/caelus.jar").is_file());
    // 首个请求是 .mrpack，其后两次是该文件：首轮用清单哈希、次轮用权威哈希
    let reqs = requests.lock().expect("reqs");
    let file_reqs: Vec<_> = reqs
        .iter()
        .filter(|r| r.destination.ends_with("mods/caelus.jar"))
        .collect();
    assert_eq!(file_reqs.len(), 2, "应在回源后按权威哈希重下一次");
    assert_eq!(
        file_reqs[0]
            .expected
            .as_ref()
            .map(domain::server::artifact::Checksum::hex),
        Some(stale.as_str())
    );
    assert_eq!(
        file_reqs[1]
            .expected
            .as_ref()
            .map(domain::server::artifact::Checksum::hex),
        Some(current.as_str())
    );
    assert_eq!(*calls.lock().expect("calls"), 1);
    std::fs::remove_dir_all(&dir).ok();
}

/// 清单 sha1 不符，且上游权威 sha1 也不符：如实报 ChecksumMismatch，不放宽
#[tokio::test]
async fn stale_manifest_hash_still_fails_when_upstream_also_disagrees() {
    let stale = sha1(0xaa);
    let current = sha1(0xbb);
    let some_other = sha1(0xcc); // 下载字节的真实哈希，权威表里也没有
    let index = ModpackIndex::new(
        1,
        "minecraft",
        "1.0.0",
        "Pack",
        deps(&[("minecraft", "1.20.1"), ("forge", "47.3.12")]),
        vec![file_with_sha1(
            "mods/broken.jar",
            4,
            EnvTag::Required,
            &stale,
        )],
    )
    .expect("index");
    // 上游权威表给的是 current，但实际下载到的字节是 some_other
    let source = FakeModpackSource::new().authoritative("broken.jar", &current);
    let downloader = FakeDownloader::ok().with_actual("broken.jar", &some_other);
    let service = service_with_source(index, Vec::new(), downloader, Arc::new(source));
    let dir = scratch("stale-fail");

    let prepared = service
        .prepare(
            "P",
            ModpackInstallOptions::new(&dir),
            &CancellationToken::new(),
        )
        .await
        .expect("prepare");
    let err = service
        .apply(&prepared, &dir, None, &CancellationToken::new())
        .await
        .expect_err("权威哈希也不符时必须报错");
    assert!(
        matches!(
            err,
            ModpackError::Download(DownloadError::ChecksumMismatch { .. })
        ),
        "{err:?}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// 来源不支持回源（默认实现返回空 map）：清单哈希过期时保持原样报错
#[tokio::test]
async fn stale_manifest_hash_fails_without_authoritative_support() {
    let stale = sha1(0xaa);
    let current = sha1(0xbb);
    let index = ModpackIndex::new(
        1,
        "minecraft",
        "1.0.0",
        "Pack",
        deps(&[("minecraft", "1.20.1"), ("forge", "47.3.12")]),
        vec![file_with_sha1("mods/m.jar", 4, EnvTag::Required, &stale)],
    )
    .expect("index");
    // LegacyModpackSource 不实现 authoritative_hashes
    let source = LegacyModpackSource(FakeModpackSource::new());
    let downloader = FakeDownloader::ok().with_actual("m.jar", &current);
    let service = service_with_source(index, Vec::new(), downloader, Arc::new(source));
    let dir = scratch("stale-legacy");

    let prepared = service
        .prepare(
            "P",
            ModpackInstallOptions::new(&dir),
            &CancellationToken::new(),
        )
        .await
        .expect("prepare");
    let err = service
        .apply(&prepared, &dir, None, &CancellationToken::new())
        .await
        .expect_err("没有权威哈希能力时应报原始 mismatch");
    assert!(
        matches!(
            err,
            ModpackError::Download(DownloadError::ChecksumMismatch { .. })
        ),
        "{err:?}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// 进度是整包口径：总长 = 清单字节总和，且单调不回退
///
/// 旧实现把单文件下载器的回调直接透传，进度条跟着单个文件走，
/// 文件下完就归零——并行下载后更是多个文件互相踩。聚合层的契约：
/// 每个 `on_progress` 都是整包绝对值，total 恒为清单字节总和。
struct RecordingSink {
    samples: Mutex<Vec<(u64, u64)>>,
}

impl ProgressSink for RecordingSink {
    fn on_progress(&self, transferred: u64, total: Option<u64>) {
        self.samples
            .lock()
            .expect("samples")
            .push((transferred, total.unwrap_or(0)));
    }
}

#[tokio::test]
async fn apply_reports_pack_level_monotonic_progress() {
    let index = ModpackIndex::new(
        1,
        "minecraft",
        "1.0.0",
        "Pack",
        deps(&[("minecraft", "1.21.1"), ("fabric-loader", "0.16.0")]),
        vec![
            file("mods/a.jar", 4, EnvTag::Required),
            file("mods/b.jar", 8, EnvTag::Required),
            file("mods/c.jar", 16, EnvTag::Required),
            file("config/x.toml", 2, EnvTag::None),
        ],
    )
    .expect("index");
    let service = service(index, Vec::new(), FakeDownloader::ok());
    let dir = scratch("progress-aggregate");

    let prepared = service
        .prepare(
            "P",
            ModpackInstallOptions::new(&dir),
            &CancellationToken::new(),
        )
        .await
        .expect("prepare");
    let sink = RecordingSink {
        samples: Mutex::new(Vec::new()),
    };
    let applied = service
        .apply(&prepared, &dir, Some(&sink), &CancellationToken::new())
        .await
        .expect("apply");
    assert_eq!(applied.downloaded_bytes, 30);

    let samples = sink.samples.lock().expect("samples").clone();
    // 每个样本的 total 都是清单字节总和（30），不是单个文件的大小
    assert!(
        samples.iter().all(|(_, total)| *total == 30),
        "total 必须是整包字节：{samples:?}"
    );
    // 进度单调不回退，且最终到达总量
    let mut last = 0;
    for (done, _) in &samples {
        assert!(*done >= last, "进度回退：{samples:?}");
        last = *done;
    }
    assert_eq!(
        samples.last().map(|(done, _)| *done),
        Some(30),
        "最终样本必须到达总量：{samples:?}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// 批量阶段停在最后一个 chunk 之前时，整批结束必须把进度补到总量
///
/// 真实下载器按 chunk 回调，最后一次采样可能差最后几个字节；此后的校验、
/// 重命名与模组判定都不再产生进度事件。不补这一下，进度条会长期停在
/// `934.90 MB/934.91 MB`，看起来像卡死。
#[tokio::test]
async fn apply_tops_up_progress_when_batch_stops_short() {
    let index = ModpackIndex::new(
        1,
        "minecraft",
        "1.0.0",
        "Pack",
        deps(&[("minecraft", "1.21.1"), ("fabric-loader", "0.16.0")]),
        vec![
            file("mods/a.jar", 4, EnvTag::Required),
            file("mods/b.jar", 8, EnvTag::Required),
            file("mods/c.jar", 16, EnvTag::Required),
        ],
    )
    .expect("index");
    let service = service(index, Vec::new(), FakeDownloader::ok().stopping_short());
    let dir = scratch("progress-topup");

    let prepared = service
        .prepare(
            "P",
            ModpackInstallOptions::new(&dir),
            &CancellationToken::new(),
        )
        .await
        .expect("prepare");
    let sink = RecordingSink {
        samples: Mutex::new(Vec::new()),
    };
    service
        .apply(&prepared, &dir, Some(&sink), &CancellationToken::new())
        .await
        .expect("apply");

    let samples = sink.samples.lock().expect("samples").clone();
    // 批量阶段停在 27/28，收尾补到 28/28
    assert_eq!(
        samples.first().map(|(done, _)| *done),
        Some(27),
        "批量阶段应停在总量之前：{samples:?}"
    );
    assert_eq!(
        samples.last(),
        Some(&(28, 28)),
        "整批结束必须补满进度：{samples:?}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// 并行下载：全部文件落盘，结果与串行一致
///
/// `FakeDownloader` 无真并发压力，此测试验证并发路径的正确性
/// （缓冲乱序收集后逐个汇总），大整合包的性能收益由真实网络承担。
#[tokio::test]
async fn apply_downloads_all_files_via_concurrency() {
    let files: Vec<ModpackFile> = (0..20)
        .map(|i| file(&format!("mods/m{i}.jar"), 4, EnvTag::Required))
        .collect();
    let index = ModpackIndex::new(
        1,
        "minecraft",
        "1.0.0",
        "Pack",
        deps(&[("minecraft", "1.21.1"), ("fabric-loader", "0.16.0")]),
        files,
    )
    .expect("index");
    let service = service(index, Vec::new(), FakeDownloader::ok());
    let dir = scratch("parallel");

    let prepared = service
        .prepare(
            "P",
            ModpackInstallOptions::new(&dir),
            &CancellationToken::new(),
        )
        .await
        .expect("prepare");
    let applied = service
        .apply(&prepared, &dir, None, &CancellationToken::new())
        .await
        .expect("apply");
    assert_eq!(applied.file_count, 20);
    assert_eq!(applied.downloaded_bytes, 80);
    for i in 0..20 {
        assert!(dir.join(format!("mods/m{i}.jar")).is_file(), "m{i} 缺失");
    }
    std::fs::remove_dir_all(&dir).ok();
}

/// 批量下载按体积降序下发（LPT 调度）：大文件先进队占满并发，小文件补尾部，
/// 进度条不因大文件拖尾而「越下越慢」。这不是网络优化，而是调度顺序本身。
#[tokio::test]
async fn apply_orders_downloads_largest_first() {
    // 故意把体积打乱、且不按路径排序，证明排序依据是 size 而非清单顺序
    let files = vec![
        file("mods/small.jar", 3, EnvTag::Required),
        file("mods/largest.jar", 40, EnvTag::Required),
        file("mods/mid.jar", 11, EnvTag::Required),
        file("mods/tiny.jar", 1, EnvTag::Required),
    ];
    let index = ModpackIndex::new(
        1,
        "minecraft",
        "1.0.0",
        "Pack",
        deps(&[("minecraft", "1.21.1")]),
        files,
    )
    .expect("index");
    let downloader = FakeDownloader::ok();
    let seen = downloader.requests.clone();
    let service = service(index, Vec::new(), downloader);
    let dir = scratch("largest-first");
    // 预先放一份归档让 `prepare` 复用，避免 mrpack 那一次下载混进 `seen`
    std::fs::create_dir_all(&dir).expect("mkdir");
    let archive = dir.join("cached.mrpack");
    std::fs::write(&archive, b"mrpack").expect("write");

    let prepared = service
        .prepare(
            "P",
            ModpackInstallOptions::new(&dir).archive(&archive),
            &CancellationToken::new(),
        )
        .await
        .expect("prepare");
    service
        .apply(&prepared, &dir, None, &CancellationToken::new())
        .await
        .expect("apply");

    let sizes: Vec<u64> = seen
        .lock()
        .expect("requests")
        .iter()
        .map(|request| request.expected_size.expect("size"))
        .collect();
    assert_eq!(sizes, vec![40, 11, 3, 1], "下载应按体积降序: {sizes:?}");
    std::fs::remove_dir_all(&dir).ok();
}
