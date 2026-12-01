//! Forge 官方 Maven 服务端来源
//!
//! 版本口径与 Fabric 一致：一个版本就是一个 Minecraft 版本（如 `1.21.1`），
//! 该 MC 版本下用哪个 Forge build 由本来源挑选（官方推荐优先）。这样 Forge
//! 与原版 / Fabric 在 [`ServerJarSource`] 上的语义完全一致——
//! `artifact(&VersionId)` 仍只吃一个版本号，`latest` / `latest-snapshot` 别名
//! 也照旧由来源解析。
//!
//! # 与 Fabric 的根本差异
//!
//! Forge 官方**不提供**「下载即可运行」的服务端 JAR：它发布的是
//! **安装器**（`forge-{ver}-installer.jar`，`Main-Class` 为
//! `net.minecraftforge.installer.SimpleInstaller`）。必须运行
//! `java -jar ... --installServer` 才会产出 `libraries/` 与参数文件，
//! 启动方式也变成 `java @user_jvm_args.txt @libraries/.../unix_args.txt`。
//!
//! 因此本来源只负责「解析 + 给出 installer 的下载地址与哈希」，下载后的
//! 安装与启动由 service / runtime 承担：
//!
//! - 下载地址：`{maven}/net/minecraftforge/forge/{ver}/forge-{ver}-installer.jar`
//! - 校验：同名 `.sha1` 侧车（实测哈希与文件一致，可强校验）
//! - 安装后：由 service 执行 installer，产出参数文件供 runtime 启动
//!
//! # 上游约束
//!
//! - 不存在的 MC 版本 / build 返回标准 `404`。
//! - `.sha1` 侧车是纯 40 位十六进制，无换行依赖，直接可用。
//! - `maven-metadata.json` 的 build 数组「旧在前」，**末项最新**。

use crate::calendar::{ReleaseCalendar, fetch_or_empty};
use crate::http::{build_client, get_json, get_text};
use async_trait::async_trait;
use domain::server::{
    artifact::Checksum,
    version::{ServerVariant, ServerVersion, VersionId, VersionKind},
};
use port::{ResolvedArtifact, ServerJarSource, SourceError};
use reqwest::Client;
use serde::de::DeserializeOwned;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use url::Url;

use super::manifest::{ForgeBuild, MavenMetadata, Promotions};

/// Forge 官方 Maven 仓库根地址（installer 与 `.sha1` 的下载源）
pub(crate) const OFFICIAL_MAVEN: &str = "https://maven.minecraftforge.net";

/// Forge 官方文件站根地址（`maven-metadata.json` / `promotions_slim.json`）
pub(crate) const OFFICIAL_FILES: &str = "https://files.minecraftforge.net";

/// 挑选具体 build 的口径
///
/// 这是给宿主的扩展点：[`Recommended`](Self::Recommended) 是默认口径，
/// [`Fixed`](Self::Fixed) 目前只能通过 [`ForgeSource::builder`] 注入，
/// 没有配置项驱动。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Picks {
    /// 官方推荐 build（`recommended` 优先，其次 `latest`），都没有时取该 MC
    /// 下最新 build
    #[default]
    Recommended,
    /// 指定完整 build 串（如 `1.21.1-52.0.1`）
    Fixed {
        /// 完整 `MC-Forge` 串
        build: String,
    },
}

/// Forge 服务端来源
///
/// 用 [`ForgeSource::new`] 得到对接官方的默认实例；第三方镜像通过
/// [`ForgeSource::builder`] 改 `maven_base` / `files_base`，自定义版本策略改
/// `picks`。
///
/// [`ForgeSource::new`] 是唯一的出厂路径，CLI 与库侧组合根都用它。
#[derive(Clone)]
pub struct ForgeSource {
    http: Client,
    /// Maven 根地址（installer 与 `.sha1`），官方或镜像，不带尾斜杠
    maven_base: String,
    /// 文件站根地址（元数据 JSON），官方或镜像，不带尾斜杠
    files_base: String,
    picks: Picks,
}

impl fmt::Debug for ForgeSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ForgeSource")
            .field("maven_base", &self.maven_base)
            .field("files_base", &self.files_base)
            .field("picks", &self.picks)
            .finish_non_exhaustive()
    }
}

impl ForgeSource {
    /// 对接官方的默认实例
    ///
    /// 构造不打网络，只准备 HTTP 客户端。
    ///
    /// # Errors
    ///
    /// HTTP 客户端构建失败时返回 [`SourceError::Init`]
    pub fn new() -> Result<Self, SourceError> {
        Self::builder().build()
    }

    /// 构造器：改镜像地址或版本策略
    #[must_use]
    pub fn builder() -> ForgeSourceBuilder {
        ForgeSourceBuilder::default()
    }

    /// 克隆本实例，只把版本策略换成「固定 build」
    ///
    /// 镜像地址与 HTTP 客户端原样带过来——固定版本只改「选哪个 build」，不改
    /// 「从哪里取」。`Client` 本身可克隆，因此这里不需要重建连接池，也就不存在
    /// 「重建失败」这种需要退回默认口径的分支。
    #[must_use]
    pub(crate) fn pinned_clone(&self, loader_version: &str) -> Self {
        Self {
            picks: Picks::Fixed {
                build: loader_version.to_owned(),
            },
            ..self.clone()
        }
    }

    async fn get<T>(&self, url: &str, not_found: Option<VersionId>) -> Result<T, SourceError>
    where
        T: DeserializeOwned,
    {
        get_json(&self.http, url, not_found).await
    }

    /// `maven-metadata.json` 地址
    fn metadata_url(&self) -> String {
        format!(
            "{}/net/minecraftforge/forge/maven-metadata.json",
            self.files_base
        )
    }

    /// `promotions_slim.json` 地址
    fn promotions_url(&self) -> String {
        format!(
            "{}/net/minecraftforge/forge/promotions_slim.json",
            self.files_base
        )
    }

    /// installer JAR 的下载地址
    fn installer_url(&self, build: &ForgeBuild<'_>) -> String {
        format!(
            "{}/{}/{}",
            self.maven_base,
            build.maven_dir(),
            build.installer_file()
        )
    }

    /// `.sha1` 侧车地址
    fn sha1_url(&self, build: &ForgeBuild<'_>) -> String {
        format!(
            "{}/{}/{}.sha1",
            self.maven_base,
            build.maven_dir(),
            build.installer_file()
        )
    }

    /// 拉取 `maven-metadata.json`
    async fn metadata(&self) -> Result<MavenMetadata, SourceError> {
        self.get(&self.metadata_url(), None).await
    }

    /// 在某个 MC 版本下选出 build 串
    ///
    /// `Picks::Fixed` 的取值来自调用方（整合包清单、第三方宿主），可能是**短版本**
    /// （`10.13.4.1614`，`promotions_slim.json` 的口径），也可能是完整 build 串。
    /// 无论哪种，都必须在**该 MC 的上游列表里解析出唯一一项**才可用：build 串会
    /// 拼进 URL 与文件名，直接透传调用方串等于跳过所有校验。
    async fn pick_build(&self, mc: &str, metadata: &MavenMetadata) -> Result<String, SourceError> {
        if let Picks::Fixed { build } = &self.picks {
            return match_build(mc, metadata, build).ok_or_else(|| SourceError::UnknownArtifact {
                message: fixed_build_message(mc, metadata, build),
            });
        }
        // 官方推荐优先；拿不到推荐时不额外请求 promotions，直接用末项
        let promoted = match self.get::<Promotions>(&self.promotions_url(), None).await {
            Ok(promotions) => promotions.preferred(mc).map(str::to_owned),
            // 推荐表是加速项而非必需项：拉不到就退回末项，不让安装失败
            Err(_) => None,
        };
        select_build(mc, metadata, promoted.as_deref())
            .ok_or_else(|| SourceError::NotFound(VersionId::new(mc)))
    }

    /// 原版 jar 的预置落点：按安装器自己的 profile 判定
    ///
    /// 读安装器需要多下一次约 9MB 的包，故只在「确实要跑安装器」的
    /// [`Self::artifact`] 里调用；读不到 profile 时退回惯用落点，不让预置本身
    /// 成为失败点（安装器会自己下载，只是慢且可能失败）。
    async fn installer_vanilla_jar_path(&self, mc: &str, installer: Url) -> PathBuf {
        match crate::shared::installer_vanilla_jar_relative_path(&self.http, installer, mc).await {
            Ok(path) => path,
            Err(err) => {
                tracing::debug!(
                    mc,
                    error = %err,
                    "cannot read installer profile; falling back to default vanilla jar path"
                );
                crate::shared::vanilla_jar_path_or_default(mc)
            }
        }
    }

    /// 读取某 build 的 SHA1 与大小
    ///
    /// 大小通过 `.sha1` 无法得到，改为 HEAD；失败时降级为「未知大小」，
    /// 校验仍然生效（哈希比对不依赖大小）。
    async fn fetch_checksum(&self, build: &ForgeBuild<'_>) -> Result<Checksum, SourceError> {
        let url = self.sha1_url(build);
        let text = get_text(&self.http, &url, None).await?;
        parse_sha1(&text).ok_or_else(|| {
            SourceError::Decode(Box::new(std::io::Error::other(format!(
                "invalid sha1 sidecar at {url}"
            ))))
        })
    }
}

#[async_trait]
impl ServerJarSource for ForgeSource {
    fn variant(&self) -> ServerVariant {
        ServerVariant::Forge
    }

    fn name(&self) -> &'static str {
        "forge"
    }

    /// 固定 build：沿用本实例的镜像与客户端，只换版本策略
    fn pinned(&self, loader_version: &str) -> Option<Arc<dyn ServerJarSource>> {
        Some(Arc::new(self.pinned_clone(loader_version)))
    }

    async fn versions(&self) -> Result<Vec<ServerVersion>, SourceError> {
        let metadata = self.metadata().await?;
        // Maven 元数据是 MC 版本 → build 串的映射，不含发布时间；时间统一取
        // Mojang 清单，让 Forge 的版本列表与其他变体同一口径
        let calendar = fetch_or_empty(&self.http).await;
        Ok(metadata
            .into_iter()
            .filter_map(|(mc, builds)| into_server_version(mc, &builds, &calendar))
            .collect())
    }

    async fn artifact(&self, version: &VersionId) -> Result<ResolvedArtifact, SourceError> {
        // MC 版本由请求标识解析：build 串本身不能再按「第一段是 MC」拆
        // （`1.7.10_pre4-…`、`1.9-…-1.9.0` 都拆不出请求的 MC 版本）。
        let metadata = self.metadata().await?;
        let mc = resolve_mc_id(version.as_str(), &metadata)
            .ok_or_else(|| SourceError::NotFound(version.clone()))?;
        let build = self.pick_build(&mc, &metadata).await?;
        let forge_build = ForgeBuild { full: &build };
        if !forge_build.is_valid() {
            return Err(SourceError::UnknownArtifact {
                message: format!("invalid forge build `{build}`: not a safe path segment"),
            });
        }
        let location = parse_https_url(&self.installer_url(&forge_build))?;
        let checksum = self.fetch_checksum(&forge_build).await?;
        // 大小：`.sha1` 侧车不含大小，单独发 HEAD 取。取不到就按「未声明」
        // 处理（`size = 0`），下载器会跳过长度校验而不是判定失败
        let size = crate::http::head_size(&self.http, location.as_str())
            .await
            .ok()
            .flatten()
            .unwrap_or(0);
        // Forge 的元数据不声明 Java 要求，按 MC 版本推算，避免启动时挑错 JVM
        let java_major = domain::server::version::required_java_major(&mc);
        // 安装器会自行联网下载同一份原版 server.jar（单连接、无重试，网络抖动
        // 让 TLS 握手超时后安装器失败）。这里把原版 jar 的下载信息一并解析，
        // 交给 service 用自己的多段重试下载器在跑安装器前预置。
        //
        // 落点由安装器自己的 `install_profile.json` 声明：各个年代的安装器读法
        // 不同（1.6.4/1.7.10 读根目录的 `minecraft_server.{mc}.jar`，1.12.2 起
        // 读 `libraries/...` 下带 sha1 的文件名），猜文件名必然踩空。
        let vanilla_jar = crate::mojang::vanilla_server_jar(
            &self.http,
            &mc,
            self.installer_vanilla_jar_path(&mc, location.clone()).await,
        )
        .await?;
        Ok(ResolvedArtifact {
            artifact: domain::server::artifact::JarArtifact {
                version: version.clone(),
                size,
                checksum,
            },
            location,
            java_major,
            install: port::InstallKind::Installer,
            installer_args: Vec::new(),
            installer_args_dir: Some(build),
            vanilla_jar: Some(vanilla_jar),
        })
    }
}

/// 把版本标识解析为列表里的具体 MC 版本
///
/// - `latest`：取 `BTreeMap` 排序最后的 MC 版本（最新正式版）
/// - 字面版本：必须出现在列表里，否则 `None`（上层报 `NotFound`）
/// - 字面版本带多余的 `.0`（`1.9.0` / `1.10.0`）：上游 key 是 `1.9` / `1.10`，
///   归一后命中同样算数。整合包清单与用户常用 `x.y.0` 写法，若因此报「没有这个
///   版本」会让人以为 Forge 不支持该 MC
///
/// `latest-snapshot` 刻意**不**等同于 `latest`：Forge 只为正式版发布 build，
/// 快照版没有对应产物。把两者混同会让用户以为在跑快照版，实际拿到正式版；
/// 这里返回 `None`，由上层如实报「该版本没有 Forge」。
fn resolve_mc_id(raw: &str, metadata: &MavenMetadata) -> Option<String> {
    match raw {
        "latest" => latest_mc(metadata),
        other => {
            if metadata.contains_key(other) {
                return Some(other.to_owned());
            }
            // `x.y.0` → `x.y`；只做这一种收敛，其余形状不猜
            let trimmed = other.strip_suffix(".0")?;
            metadata.contains_key(trimmed).then(|| trimmed.to_owned())
        }
    }
}

/// 最新的 MC 版本：按领域版本顺序取第一，不能按 `BTreeMap` 的字典序
///
/// 字典序会把 `1.9.4` 排在 `1.21.1` 之后（`'9' > '2'`），`latest` 会错选旧版本。
fn latest_mc(metadata: &MavenMetadata) -> Option<String> {
    let mut versions: Vec<ServerVersion> = metadata
        .keys()
        .map(|mc| ServerVersion {
            id: VersionId::new(mc.clone()),
            kind: VersionKind::Release,
            variant: ServerVariant::Forge,
            java_major: None,
            released: None,
        })
        .collect();
    ServerVersion::sort_display_order(&mut versions);
    versions
        .first()
        .map(|version| version.id.as_str().to_owned())
}

/// 在某 MC 版本下选 build：推荐值须能在该 MC 的列表里解析出唯一一项，否则退回末项
///
/// 末项是该 MC 下最新 build（`maven-metadata.json` 的「旧在前」顺序）。
fn select_build(mc: &str, metadata: &MavenMetadata, promoted: Option<&str>) -> Option<String> {
    let builds = metadata.get(mc)?;
    // 推荐值可能缺失或对不上（上游偶有串版本号）：解析不出就退回末项
    if let Some(promoted) = promoted
        && let Some(build) = match_build(mc, metadata, promoted)
    {
        return Some(build);
    }
    builds.last().cloned()
}

/// `Picks::Fixed` 解析失败时的说明：带上该 MC 最近的几项，用户能直接看出该填什么
///
/// 返回的串随 [`SourceError::UnknownArtifact`] 直接展示，因此要写清「谁不在、
/// 该去哪看」，而不是只丢一句 invalid。
fn fixed_build_message(mc: &str, metadata: &MavenMetadata, fixed: &str) -> String {
    let tail: Vec<&str> = metadata
        .get(mc)
        .map(|builds| builds.iter().rev().take(3).map(String::as_str).collect())
        .unwrap_or_default();
    if tail.is_empty() {
        format!("no forge build listed for Minecraft `{mc}`, cannot resolve `{fixed}`")
    } else {
        format!(
            "forge build `{fixed}` is not listed for Minecraft `{mc}` (recent: {})",
            tail.join(", ")
        )
    }
}

/// 把一个 forge 版本标识落到某 MC 上游列表里的**唯一一项**
///
/// 这是 Forge 版本口径的唯一定义。上游 `maven-metadata.json` 是判断「存在哪个
/// build」的唯一事实来源，本函数只做匹配，不自己拼标识：
///
/// - **精确命中**：标识本身就是完整 build 串（`1.7.10-10.13.4.1614-1.7.10`、
///   `1.21.1-52.0.1`）。
/// - **前缀命中**：标识是短版本（`52.0.1`，`promotions_slim.json` 与整合包清单
///   的口径），唯一命中 `{mc}-{短版本}` 或 `{mc}-{短版本}-{后缀}`。旧版 Forge 的
///   build 末尾带一段后缀（`1.7.10-10.13.4.1614-1.7.10`、`1.9-…-1.9.0`、
///   `1.7.2-…-mc172`），只靠前缀比较才不会漏。
///
/// 「唯一」是硬条件：同一个短版本若命中多项，说明无法确定该装哪个，宁可报错
/// 也不猜——猜错的结果是装出一个启动参数对不上的服务端。
///
/// 返回值直接取自上游列表，因此天生满足 [`ForgeBuild::is_valid`] 之外的所有
/// 路径安全要求；调用方仍可在拼 URL 前再校验一次。
fn match_build(mc: &str, metadata: &MavenMetadata, wanted: &str) -> Option<String> {
    let builds = metadata.get(mc)?;
    let wanted = wanted.trim();
    if wanted.is_empty() {
        return None;
    }
    // 1. 精确命中：调用方给的就是列表原文
    if builds.iter().any(|build| build == wanted) {
        return Some(wanted.to_owned());
    }
    // 2. 短版本 → `{mc}-{短版本}` 前缀，唯一才算命中
    let prefix = format!("{mc}-{wanted}-");
    let exact = format!("{mc}-{wanted}");
    let mut hit: Option<&String> = None;
    for build in builds {
        let matches = *build == exact || build.starts_with(&prefix);
        if !matches {
            continue;
        }
        if hit.is_some() {
            // 有歧义：不猜
            return None;
        }
        hit = Some(build);
    }
    hit.map(|build| {
        let build = build.clone();
        debug_assert!((ForgeBuild { full: &build }).is_valid());
        build
    })
}

/// 一条上游记录 → 领域版本
///
/// `Forge` 只覆盖正式 MC 版本，统一标为 `Release`；没有任何 build 的 MC 版本
/// 返回 `None`（下载必然失败，不该出现在版本列表里）。Java 大版本由原版元数据
/// 给出，这里不做猜测。发布时间取自 `Mojang` 清单（[`ReleaseCalendar`]）。
fn into_server_version(
    mc: String,
    builds: &[String],
    calendar: &ReleaseCalendar,
) -> Option<ServerVersion> {
    if builds.is_empty() {
        return None;
    }
    let released = calendar.released(&mc).map(str::to_owned);
    Some(ServerVersion {
        id: VersionId::new(mc),
        kind: VersionKind::Release,
        variant: ServerVariant::Forge,
        java_major: None,
        released,
    })
}

/// 解析 `.sha1` 侧车：纯 40 位十六进制
fn parse_sha1(raw: &str) -> Option<Checksum> {
    let trimmed = raw.trim();
    if trimmed.len() == 40 && trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(Checksum::new(
            domain::server::artifact::ChecksumAlgorithm::Sha1,
            trimmed,
        ))
    } else {
        None
    }
}

fn parse_https_url(raw: &str) -> Result<Url, SourceError> {
    let url = raw
        .parse::<Url>()
        .map_err(|e| SourceError::Decode(Box::new(UrlError::Parse(e))))?;
    if url.scheme() != "https" {
        return Err(SourceError::Decode(Box::new(UrlError::Insecure(
            url.scheme().to_owned(),
        ))));
    }
    Ok(url)
}

#[derive(Debug, thiserror::Error)]
enum UrlError {
    #[error("invalid URL: {0}")]
    Parse(#[source] url::ParseError),
    #[error("only https URLs are accepted, got schema {0:?}")]
    Insecure(String),
}

/// [`ForgeSource`] 的构造器
///
/// 第三方镜像只需换 [`Self::maven_base`] / [`Self::files_base`]；版本策略通过
/// [`Self::picks`] 接管。
///
/// 宿主扩展点：CLI 与库侧组合根都直接用 [`ForgeSource::new`]，没有配置项驱动
/// 这里的镜像 / 版本策略；需要时由宿主构造并注入 `McsupBuilder::jar_sources`。
#[derive(Debug, Default)]
pub struct ForgeSourceBuilder {
    maven_base: Option<String>,
    files_base: Option<String>,
    picks: Option<Picks>,
}

impl ForgeSourceBuilder {
    /// 换 Maven 根地址（installer 与 `.sha1` 的下载源）
    ///
    /// 地址需与官方 Maven 同构（`net/minecraftforge/forge/...`）。只接受
    /// `https`，尾斜杠会被去掉。仅改这一项时，元数据仍来自官方文件站。
    #[must_use]
    pub fn maven_base(mut self, base: impl Into<String>) -> Self {
        self.maven_base = Some(base.into());
        self
    }

    /// 换文件站根地址（`maven-metadata.json` / `promotions_slim.json` 的来源）
    ///
    /// 与 [`Self::maven_base`] 配合使用可完全切到第三方镜像。
    #[must_use]
    pub fn files_base(mut self, base: impl Into<String>) -> Self {
        self.files_base = Some(base.into());
        self
    }

    /// 接管 build 选择策略
    #[must_use]
    pub fn picks(mut self, picks: Picks) -> Self {
        self.picks = Some(picks);
        self
    }

    /// 装配来源
    ///
    /// # Errors
    ///
    /// HTTP 客户端构建失败，或任一 base 非 `https` 时返回 [`SourceError::Init`]
    pub fn build(self) -> Result<ForgeSource, SourceError> {
        let maven_base = normalize_base(self.maven_base, OFFICIAL_MAVEN)?;
        let files_base = normalize_base(self.files_base, OFFICIAL_FILES)?;
        Ok(ForgeSource {
            http: build_client()?,
            maven_base,
            files_base,
            picks: self.picks.unwrap_or_default(),
        })
    }
}

/// 归一化 base 地址：去尾斜杠并要求 `https`
fn normalize_base(base: Option<String>, fallback: &str) -> Result<String, SourceError> {
    let base = base.unwrap_or_else(|| fallback.to_owned());
    let trimmed = base.trim_end_matches('/').to_owned();
    let parsed = trimmed
        .parse::<Url>()
        .map_err(|e| SourceError::Init(Box::new(UrlError::Parse(e))))?;
    if parsed.scheme() != "https" {
        return Err(SourceError::Init(Box::new(UrlError::Insecure(
            parsed.scheme().to_owned(),
        ))));
    }
    Ok(trimmed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::manifest::{ForgeBuild, MavenMetadata, Promotions};
    use domain::server::artifact::ChecksumAlgorithm;

    const METADATA: &str = include_str!("../../tests/fixtures/forge_maven_metadata.json");
    const PROMOTIONS: &str = include_str!("../../tests/fixtures/forge_promotions_slim.json");

    fn metadata() -> MavenMetadata {
        serde_json::from_str(METADATA).expect("forge_maven_metadata fixture")
    }

    fn promotions() -> Promotions {
        serde_json::from_str(PROMOTIONS).expect("forge_promotions_slim fixture")
    }

    /// 固定 build 沿用原实例的镜像地址，不能退回官方
    ///
    /// 回归：曾在装配层按变体新造来源，宿主注入的镜像与自定义配置被丢弃，
    /// 固定版本安装就悄悄走了官方地址。
    #[test]
    fn pinned_clone_keeps_injected_mirrors() {
        let source = ForgeSource::builder()
            .maven_base("https://mirror.invalid/maven")
            .files_base("https://mirror.invalid/files")
            .build()
            .expect("forge source");
        let pinned = source.pinned_clone("1.7.10-10.13.4.1614-1.7.10");
        let debug = format!("{pinned:?}");
        assert!(debug.contains("https://mirror.invalid/maven"), "{debug}");
        assert!(debug.contains("https://mirror.invalid/files"), "{debug}");
        assert!(debug.contains("10.13.4.1614"), "{debug}");
        assert!(matches!(pinned.picks, Picks::Fixed { .. }));
    }

    /// 能力查询：Forge 来源声明 forge 变体
    #[test]
    fn declares_forge_variant() {
        let source = ForgeSource::new().expect("forge source");
        assert_eq!(source.variant(), ServerVariant::Forge);
        assert_eq!(source.name(), "forge");
    }

    /// 版本列表全部标为 forge 变体与正式版，不带 Java 要求
    #[test]
    fn version_list_marks_variant_release_and_no_java() {
        let calendar = ReleaseCalendar::default();
        let mapped: Vec<_> = metadata()
            .into_iter()
            .filter_map(|(mc, builds)| into_server_version(mc, &builds, &calendar))
            .collect();
        assert!(mapped.iter().all(|v| v.variant == ServerVariant::Forge));
        assert!(mapped.iter().all(|v| v.kind == VersionKind::Release));
        assert!(mapped.iter().all(|v| v.java_major.is_none()));
        assert!(mapped.iter().any(|v| v.id.as_str() == "1.21.1"));
    }

    /// 发布时间从 Mojang 清单补齐：Forge 的 Maven 元数据本身不含时间
    #[test]
    fn version_list_carries_release_time_from_calendar() {
        let manifest: crate::mojang::manifest::VersionManifest =
            serde_json::from_str(include_str!("../../tests/fixtures/version_manifest.json"))
                .expect("version_manifest fixture");
        let calendar = ReleaseCalendar::from_manifest(manifest);

        let mapped: Vec<_> = metadata()
            .into_iter()
            .filter_map(|(mc, builds)| into_server_version(mc, &builds, &calendar))
            .collect();
        let by_id = |id: &str| {
            mapped
                .iter()
                .find(|v| v.id.as_str() == id)
                .expect("fixture 里有该版本")
        };
        assert_eq!(
            by_id("1.21.1").released.as_deref(),
            Some("2024-08-08T00:00:00+00:00")
        );
        // fixture 里清单没有的版本保持 None
        assert_eq!(by_id("1.20.1").released, None);
    }

    /// 无 build 的 MC 版本不进入版本列表
    #[test]
    fn empty_build_list_is_skipped() {
        let calendar = ReleaseCalendar::default();
        assert!(into_server_version("1.21.1".to_owned(), &[], &calendar).is_none());
        assert!(
            into_server_version(
                "1.21.1".to_owned(),
                &["1.21.1-52.0.1".to_owned()],
                &calendar
            )
            .is_some()
        );
    }

    /// `latest` 取数值最新的 MC 版本（Forge 无快照档）
    #[test]
    fn resolve_latest_picks_highest_mc_version() {
        let meta = metadata();
        let latest = resolve_mc_id("latest", &meta).expect("latest");
        assert_eq!(latest, latest_mc(&meta).expect("非空"));
        // fixture 里最高版本应为 26.3
        assert_eq!(latest, "26.3");
    }

    /// `latest` 必须按版本数值比较：`1.9.4` 的字符串比 `1.21.1` 大
    #[test]
    fn resolve_latest_compares_versions_numerically() {
        let mut meta = MavenMetadata::new();
        for mc in ["1.9.4", "1.10.2", "1.12.2", "1.20.1", "1.21.1"] {
            meta.insert(mc.to_owned(), vec![format!("{mc}-47.2.0")]);
        }
        assert_eq!(resolve_mc_id("latest", &meta).as_deref(), Some("1.21.1"));
    }

    /// 字面版本必须在列表里：命中返回原值，未命中返回 `None`
    #[test]
    fn resolve_literal_mc_requires_presence() {
        let meta = metadata();
        assert_eq!(resolve_mc_id("1.21.1", &meta).as_deref(), Some("1.21.1"));
        assert_eq!(resolve_mc_id("1.99.999", &meta), None);
    }

    /// `latest-snapshot` 不映射到 `latest`：Forge 没有快照版产物
    #[test]
    fn latest_snapshot_is_not_aliased_to_latest() {
        let meta = metadata();
        assert_eq!(resolve_mc_id("latest-snapshot", &meta), None);
    }

    /// 清单 / 用户写 `x.y.0` 时归一到上游 key（`1.9.0` → `1.9`）
    ///
    /// 只归一「值恰好等于 0 的补位」，不猜其它形状：`1.9` 存在就直接命中，
    /// `1.99.0` 不存在则如实返回 `None`。
    #[test]
    fn trailing_zero_patch_maps_to_upstream_key() {
        let meta = metadata();
        assert_eq!(resolve_mc_id("1.9.0", &meta).as_deref(), Some("1.9"));
        assert_eq!(resolve_mc_id("1.10.0", &meta).as_deref(), Some("1.10"));
        assert_eq!(resolve_mc_id("1.9.4", &meta).as_deref(), Some("1.9.4"));
        assert_eq!(resolve_mc_id("1.99.0", &meta), None);
    }

    /// 选中推荐 build：推荐值是短版本，要在列表里落到完整串
    #[test]
    fn select_build_uses_promotion_when_present() {
        let meta = metadata();
        let promoted = promotions().preferred("1.21.1").map(str::to_owned);
        let picked = select_build("1.21.1", &meta, promoted.as_deref()).expect("build");
        // 推荐值不是列表原文（短版本），必须落到 `{mc}-{short}` 那一项
        assert!(meta.get("1.21.1").expect("有").contains(&picked));
        assert!(picked.starts_with("1.21.1-52.1.20"), "实际取到 {picked}");
    }

    /// 推荐值不在列表里时退回末项（末项是最新 build）
    #[test]
    fn select_build_falls_back_to_last_when_promotion_missing() {
        let meta = metadata();
        let picked = select_build("1.21.1", &meta, Some("0.0.0")).expect("build");
        let builds = meta.get("1.21.1").expect("有 1.21.1");
        assert_eq!(Some(&picked), builds.last());
    }

    /// 无推荐时取末项
    #[test]
    fn select_build_without_promotion_uses_last() {
        let meta = metadata();
        let picked = select_build("1.21.1", &meta, None).expect("build");
        assert_eq!(
            picked,
            *meta.get("1.21.1").expect("有").last().expect("非空")
        );
    }

    /// 不存在的 MC 版本不选 build
    #[test]
    fn select_build_unknown_mc_returns_none() {
        let meta = metadata();
        assert_eq!(select_build("1.99.999", &meta, None), None);
    }

    /// installer 下载地址拼装
    #[test]
    fn builds_installer_endpoint() {
        let source = ForgeSource::new().expect("forge source");
        let build = ForgeBuild {
            full: "1.21.1-52.0.1",
        };
        assert_eq!(
            source.installer_url(&build),
            "https://maven.minecraftforge.net/net/minecraftforge/forge/1.21.1-52.0.1/forge-1.21.1-52.0.1-installer.jar"
        );
        assert_eq!(
            source.sha1_url(&build),
            "https://maven.minecraftforge.net/net/minecraftforge/forge/1.21.1-52.0.1/forge-1.21.1-52.0.1-installer.jar.sha1"
        );
    }

    /// 元数据与推荐表地址拼装（走文件站）
    #[test]
    fn builds_metadata_and_promotions_endpoints() {
        let source = ForgeSource::new().expect("forge source");
        assert_eq!(
            source.metadata_url(),
            "https://files.minecraftforge.net/net/minecraftforge/forge/maven-metadata.json"
        );
        assert_eq!(
            source.promotions_url(),
            "https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json"
        );
    }

    /// 镜像地址去尾斜杠，拼接不出现双斜杠
    #[test]
    fn trims_trailing_slash_on_mirror_bases() {
        let source = ForgeSource::builder()
            .maven_base("https://mirror.example/maven/")
            .files_base("https://mirror.example/files/")
            .build()
            .expect("forge source");
        let build = ForgeBuild {
            full: "1.21.1-52.0.1",
        };
        assert_eq!(
            source.installer_url(&build),
            "https://mirror.example/maven/net/minecraftforge/forge/1.21.1-52.0.1/forge-1.21.1-52.0.1-installer.jar"
        );
        assert_eq!(
            source.metadata_url(),
            "https://mirror.example/files/net/minecraftforge/forge/maven-metadata.json"
        );
    }

    /// 非 https 的 base 在构造期被拒绝
    #[test]
    fn rejects_insecure_base() {
        let err = ForgeSource::builder()
            .maven_base("http://example.com/maven")
            .build();
        assert!(matches!(err, Err(SourceError::Init(_))));
        let err = ForgeSource::builder()
            .files_base("http://example.com/files")
            .build();
        assert!(matches!(err, Err(SourceError::Init(_))));
    }

    /// `.sha1` 解析：40 位十六进制才算有效
    #[test]
    fn parse_sha1_accepts_40_hex_chars() {
        let raw = "00ef73bf94cb8629aab115035868ff96b43af01c\n";
        let checksum = parse_sha1(raw).expect("sha1");
        assert_eq!(checksum.algorithm(), ChecksumAlgorithm::Sha1);
        assert_eq!(checksum.hex(), "00ef73bf94cb8629aab115035868ff96b43af01c");
        assert!(checksum.is_verified());
    }

    /// 非 40 位 / 非十六进制的侧车内容视为无效
    #[test]
    fn parse_sha1_rejects_invalid() {
        assert!(parse_sha1("").is_none());
        assert!(parse_sha1("abc").is_none());
        assert!(parse_sha1(&"z".repeat(40)).is_none());
    }

    /// 下载地址必须是 https
    #[test]
    fn rejects_non_https_download_location() {
        assert!(parse_https_url("http://example.com/x.jar").is_err());
        assert!(parse_https_url("https://example.com/x.jar").is_ok());
    }

    /// 固定 build：直接透传，不依赖元数据选版
    #[test]
    fn fixed_picks_expose_build_verbatim() {
        let source = ForgeSource::builder()
            .picks(Picks::Fixed {
                build: "1.21.1-52.0.1".to_owned(),
            })
            .build()
            .expect("forge source");
        assert_eq!(
            source.picks,
            Picks::Fixed {
                build: "1.21.1-52.0.1".to_owned()
            }
        );
    }

    /// 用真实上游 fixture 验证：每个 MC 的推荐短版本都能落到列表里的某一项
    ///
    /// 回归：旧实现在 `promotions_slim` 的短版本上拼 `{mc}-{forge}` 再精确相等
    /// 比较，10 个 legacy 推荐项全部落空；同时 7 个 build 过不了形状校验。
    #[test]
    fn every_promoted_short_version_resolves_against_fixture() {
        let meta = metadata();
        let promos = promotions();
        let mut checked = 0;
        for (mc, builds) in &meta {
            let Some(short) = promos.preferred(mc) else {
                continue;
            };
            let picked = match_build(mc, &meta, short)
                .unwrap_or_else(|| panic!("{mc} 的推荐 {short} 无法解析到上游列表"));
            assert!(builds.contains(&picked), "{mc}: {picked} 应来自列表");
            assert!(ForgeBuild { full: &picked }.is_valid(), "{picked}");
            checked += 1;
        }
        assert!(checked >= 10, "fixture 覆盖的推荐项太少：{checked}");
    }

    /// fixture 里 7 个「多一段后缀」的 legacy build 全部可精确命中
    #[test]
    fn fixture_legacy_suffixed_builds_are_all_reachable() {
        let meta = metadata();
        for build in [
            "1.7.2-10.12.2.1161-mc172",
            "1.7.10_pre4-10.12.2.1149-prerelease",
            "1.7.10-10.13.4.1614-1.7.10",
            "1.8.9-11.15.1.2318-1.8.9",
            "1.9-12.16.1.1938-1.9.0",
            "1.9.4-12.17.0.2317-1.9.4",
            "1.10-12.18.0.2000-1.10.0",
        ] {
            let mc = build.split('-').next().expect("有 MC 前缀");
            assert_eq!(
                match_build(mc, &meta, build).as_deref(),
                Some(build),
                "fixture 应能解析 {build}"
            );
        }
    }

    /// 非法 build 串不会被当成有效路径段
    #[test]
    fn invalid_build_strings_are_not_safe_segments() {
        for bad in ["../evil", "1.21.1-52 0.1", "1.21.1:52.0.1", "", "1.21.1/.."] {
            assert!(!ForgeBuild { full: bad }.is_valid(), "应拒绝 {bad:?}");
        }
    }

    // —— 回归：旧版 Forge build 的「多一段后缀」形态 ——
    //
    // 现象：`server install --variant forge --version 1.7.10`（以及任何
    // 1.7.2 / 1.8.9 / 1.9 / 1.9.4 / 1.10 / 1.7.10_pre4 的安装）报
    // `failed to decode upstream response: invalid forge build …`。
    // 根因是校验按「{mc}-{forge} 恰好两段 + 字符白名单」判定，而旧版 build
    // 末尾还带一段（`-1.7.10` / `-1.9.0` / `-mc172`）。以下用例钉住真实上游
    // 字符串，防止再次按臆想的版本语法收紧校验。

    /// 旧版 build 串本身就是上游列表原文，必须被视为合法
    #[test]
    fn legacy_build_strings_pass_validation() {
        // 受影响的最新 build（键来自 maven-metadata.json）
        for (mc, build) in [
            ("1.7.2", "1.7.2-10.12.2.1161-mc172"),
            ("1.7.10_pre4", "1.7.10_pre4-10.12.2.1149-prerelease"),
            ("1.7.10", "1.7.10-10.13.4.1614-1.7.10"),
            ("1.8.9", "1.8.9-11.15.1.2318-1.8.9"),
            ("1.9", "1.9-12.16.1.1938-1.9.0"),
            ("1.9.4", "1.9.4-12.17.0.2317-1.9.4"),
            ("1.10", "1.10-12.18.0.2000-1.10.0"),
        ] {
            let meta = MavenMetadata::from([(mc.to_owned(), vec![build.to_owned()])]);
            let picked = match_build(mc, &meta, build).expect("精确命中");
            assert_eq!(picked, build, "{mc} 应解析出 {build}");
            assert!(
                ForgeBuild { full: &picked }.is_valid(),
                "{build} 应是安全路径段"
            );
        }
    }

    /// 短版本（`promotions_slim` / 整合包清单口径）按前缀落到唯一 build
    ///
    /// 回归：清单写 `{"forge":"10.13.4.1614","minecraft":"1.7.10"}` 时，
    /// 自造的 `1.7.10-10.13.4.1614` 与上游 `1.7.10-10.13.4.1614-1.7.10`
    /// 永远对不上，只能靠前缀匹配。
    #[test]
    fn short_promotion_resolves_to_suffixed_build() {
        for (mc, short, full) in [
            ("1.7.2", "10.12.2.1161", "1.7.2-10.12.2.1161-mc172"),
            ("1.7.10", "10.13.4.1614", "1.7.10-10.13.4.1614-1.7.10"),
            ("1.8.9", "11.15.1.2318", "1.8.9-11.15.1.2318-1.8.9"),
            ("1.9", "12.16.1.1938", "1.9-12.16.1.1938-1.9.0"),
            ("1.9.4", "12.17.0.2317", "1.9.4-12.17.0.2317-1.9.4"),
            ("1.10", "12.18.0.2000", "1.10-12.18.0.2000-1.10.0"),
        ] {
            let meta = MavenMetadata::from([(
                mc.to_owned(),
                vec![format!("{mc}-0.0.0.1"), full.to_owned()],
            )]);
            assert_eq!(
                match_build(mc, &meta, short).as_deref(),
                Some(full),
                "{mc} 短版本 {short} 应解析出 {full}"
            );
        }
    }

    /// 短版本命中多项时不猜：宁可报错也不装错版本
    #[test]
    fn ambiguous_short_version_is_rejected() {
        let meta = MavenMetadata::from([(
            "1.21.1".to_owned(),
            vec!["1.21.1-52.0.1".to_owned(), "1.21.1-52.0.1-foo".to_owned()],
        )]);
        assert_eq!(match_build("1.21.1", &meta, "52.0.1"), None);
    }

    /// 前缀匹配不会跨 MC 版本：`1.7.10` 的短版本不能落到 `1.7.10_pre4` 的项
    #[test]
    fn prefix_match_is_scoped_to_the_requested_mc() {
        let meta = MavenMetadata::from([
            (
                "1.7.10".to_owned(),
                vec!["1.7.10-10.13.4.1614-1.7.10".to_owned()],
            ),
            (
                "1.7.10_pre4".to_owned(),
                vec!["1.7.10_pre4-10.12.2.1149-prerelease".to_owned()],
            ),
        ]);
        assert_eq!(
            match_build("1.7.10", &meta, "10.13.4.1614").as_deref(),
            Some("1.7.10-10.13.4.1614-1.7.10")
        );
        assert_eq!(
            match_build("1.7.10_pre4", &meta, "10.13.4.1614"),
            None,
            "跨 MC 不应命中"
        );
    }

    /// 完全对不上的固定 build 给出带候选的说明（不是 `Decode`）
    #[test]
    fn unknown_fixed_build_reports_available_candidates() {
        let meta = MavenMetadata::from([(
            "1.7.10".to_owned(),
            vec![
                "1.7.10-10.13.4.1566-1.7.10".to_owned(),
                "1.7.10-10.13.4.1614-1.7.10".to_owned(),
            ],
        )]);
        assert_eq!(match_build("1.7.10", &meta, "9.9.9"), None);
        let message = fixed_build_message("1.7.10", &meta, "9.9.9");
        assert!(message.contains("9.9.9"), "{message}");
        assert!(message.contains("1.7.10-10.13.4.1614-1.7.10"), "{message}");
        assert!(message.contains("1.7.10-10.13.4.1566-1.7.10"), "{message}");
    }
}
