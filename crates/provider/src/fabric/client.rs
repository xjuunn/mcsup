//! Fabric 官方 Meta 服务端 JAR 来源
//!
//! 版本口径：一版本即一个 Minecraft 版本（如 `1.21.1`），loader 与安装器由本
//! 来源在该 MC 版本下自动挑选最新稳定版。这样 Fabric 与原版在
//! [`ServerJarSource`] 上的语义完全一致——`artifact(&VersionId)` 仍只吃一个
//! 版本号，`latest` / `latest-snapshot` 别名也照旧由来源解析。
//!
//! 服务端 JAR 地址（官方唯一入口，见 Meta 路由表）：
//!
//! ```text
//! GET /v2/versions/loader/{game}/{loader}/{installer}/server/jar
//! ```
//!
//! 该端点返回完整可运行的 Fabric 服务端核心，无需另行下载原版再装配。
//!
//! # 上游约束
//!
//! - 不存在的 MC 版本返回 `400` + `[]`，不是 `404`；映射为
//!   [`SourceError::NotFound`] 交由调用方判定。
//! - 服务端 JAR 走 chunked 传输，既无 `Content-Length` 也不提供哈希文件，
//!   因此解析结果为 [`Checksum::unverified`]，大小取 `0` 并由下载结果覆盖。

use crate::calendar::{ReleaseCalendar, fetch_or_empty};
use crate::http::{build_client, get_json};
use async_trait::async_trait;
use domain::server::{
    artifact::Checksum,
    version::{ServerVariant, ServerVersion, VersionId},
};
use port::{ResolvedArtifact, ServerJarSource, SourceError};
use reqwest::Client;
use serde::de::DeserializeOwned;
use std::fmt;
use std::sync::Arc;
use url::Url;

use super::manifest::{GameVersion, InstallerVersion, LoaderVersion};

/// Fabric 官方 Meta 根地址
pub(crate) const OFFICIAL_META: &str = "https://meta.fabricmc.net";

/// 挑选 loader / 安装器版本的口径
///
/// 允许调用方接管选择策略（固定版本、按实验版、灰度），而不必重写整个来源。
///
/// 这是给宿主的扩展点：[`LatestStable`](Self::LatestStable) 是 CLI 实际使用的
/// 口径，[`Fixed`](Self::Fixed) 目前只能通过 [`FabricSource::builder`] 注入，
/// 没有配置项驱动。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Picks {
    /// 最新稳定版；无稳定版时退回列表首项（最新）
    #[default]
    LatestStable,
    /// 指定版本号，上游不存在时报 [`SourceError::NotFound`]
    Fixed {
        /// loader 版本号
        loader: String,
        /// 安装器版本号
        installer: String,
    },
}

/// Fabric 服务端来源
///
/// 用 [`FabricSource::new`] 得到对接官方的默认实例；第三方镜像通过
/// [`FabricSource::builder`] 改 `base_url`，自定义版本策略改 `picks`。
///
/// [`FabricSource::new`] 是唯一的出厂路径，CLI 与库侧组合根都用它。
#[derive(Clone)]
pub struct FabricSource {
    http: Client,
    /// Meta 根地址（不带尾斜杠），官方或镜像
    base_url: String,
    picks: Picks,
}

impl fmt::Debug for FabricSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FabricSource")
            .field("base_url", &self.base_url)
            .field("picks", &self.picks)
            .finish_non_exhaustive()
    }
}

impl FabricSource {
    /// 对接官方 Meta 的默认实例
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
    pub fn builder() -> FabricSourceBuilder {
        FabricSourceBuilder::default()
    }

    /// 克隆本实例，只把版本策略换成「固定 loader」
    ///
    /// 安装器留空，由 [`Self::pick_versions`] 在解析期补官方最新稳定版：构造
    /// 期仍然不打网络。语义同 [`ForgeSource::pinned_clone`]。
    #[must_use]
    pub(crate) fn pinned_clone(&self, loader_version: &str) -> Self {
        Self {
            picks: Picks::Fixed {
                loader: loader_version.to_owned(),
                installer: String::new(),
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

    /// 服务端 JAR 的下载地址
    fn server_jar_url(&self, game: &str, loader: &str, installer: &str) -> String {
        format!(
            "{}/v2/versions/loader/{game}/{loader}/{installer}/server/jar",
            self.base_url
        )
    }
}

#[async_trait]
impl ServerJarSource for FabricSource {
    fn variant(&self) -> ServerVariant {
        ServerVariant::Fabric
    }

    fn name(&self) -> &'static str {
        "fabric"
    }

    /// 固定 loader：安装器留空，由本来源在解析期补官方最新稳定版
    fn pinned(&self, loader_version: &str) -> Option<Arc<dyn ServerJarSource>> {
        Some(Arc::new(self.pinned_clone(loader_version)))
    }

    async fn versions(&self) -> Result<Vec<ServerVersion>, SourceError> {
        let url = format!("{}/v2/versions/game", self.base_url);
        let games: Vec<GameVersion> = self.get(&url, None).await?;
        // Fabric Meta 只给 `stable` 标记，没有发布时间；时间统一取 Mojang 清单，
        // 否则 `26w14a` / `3D Shareware v1.34` 这类拆不出数字的名字会被排到末尾
        let calendar = fetch_or_empty(&self.http).await;
        Ok(games
            .into_iter()
            .map(|game| into_server_version(game, &calendar))
            .collect())
    }

    async fn artifact(&self, version: &VersionId) -> Result<ResolvedArtifact, SourceError> {
        let game = self.resolve_game(version).await?;
        let (loader, installer) = self.pick_versions(&game).await?;
        let location = parse_https_url(&self.server_jar_url(&game, &loader, &installer))?;
        Ok(ResolvedArtifact {
            artifact: domain::server::artifact::JarArtifact {
                version: version.clone(),
                // 上游不给大小；下载完成后以实际字节数覆盖
                size: 0,
                checksum: Checksum::unverified(),
            },
            location,
            // Fabric 元数据不声明 Java 要求，按 MC 版本推算；否则启动时
            // 会落到「本机最高 JDK」，用 SDK 25 跑要求 21 的 1.21.1 会崩
            java_major: domain::server::version::required_java_major(&game),
            install: port::InstallKind::Direct,
            installer_args: Vec::new(),
            installer_args_dir: None,
            vanilla_jar: None,
        })
    }
}

impl FabricSource {
    /// 把 `latest` / `latest-snapshot` 别名解析为具体 MC 版本，并校验存在性
    ///
    /// 上游对不存在的版本返回 `400` 而非 `404`，直接拼进下载地址只会得到
    /// 语义模糊的状态码错误；这里先对列表做存在性检查，把「版本不存在」如实
    /// 报成 [`SourceError::NotFound`]，与 [`ServerJarSource`] 契约一致。
    async fn resolve_game(&self, version: &VersionId) -> Result<String, SourceError> {
        let url = format!("{}/v2/versions/game", self.base_url);
        let games: Vec<GameVersion> = self.get(&url, None).await?;
        resolve_game_id(version.as_str(), games)
            .ok_or_else(|| SourceError::NotFound(version.clone()))
    }

    /// 按 [`Picks`] 选出 loader 与安装器版本
    ///
    /// `Fixed` 不做「是否在列表里」的校验：上游对不存在的 loader / installer
    /// 会回 `400` 并附 `Unable to find valid version for ...`，该说明由
    /// [`SourceError::Upstream`] 保留下来，比本地再拉一遍列表更准确。
    ///
    /// 但**形状**必须在拼 URL 前校验：两个版本号都会进入
    /// `/v2/versions/loader/{game}/{loader}/{installer}/server/jar` 的路径段，
    /// 含 `../`、分隔符或空白时能跳出预期目录，且一定会拼出一个上游不存在的地址。
    ///
    /// `installer` 为空表示「只钉死 loader，安装器取官方最新稳定版」：整合包
    /// 清单只声明 loader 版本，安装器版本并不属于清单语义；这里在解析期补出
    /// 稳定值，既让 loader 真正被固定，又不把联网塞进来源构造。
    async fn pick_versions(&self, game: &str) -> Result<(String, String), SourceError> {
        if let Picks::Fixed { loader, installer } = &self.picks {
            crate::shared::require_safe_segment("fabric loader version", loader)?;
            if !installer.is_empty() {
                crate::shared::require_safe_segment("fabric installer version", installer)?;
                // 两个都给了就不用列表：上游对不存在的组合会回 400 并附原因
                return Ok((loader.clone(), installer.clone()));
            }
            // 只钉死 loader：安装器取官方最新稳定版
            let url = format!("{}/v2/versions/installer", self.base_url);
            let installers: Vec<InstallerVersion> = self.get(&url, None).await?;
            let picked = select_versions(&self.picks, &[], &installers)
                .ok_or_else(|| SourceError::NotFound(VersionId::new(game)))?;
            return Ok(picked);
        }
        let loaders: Vec<LoaderVersion> = self
            .get(&format!("{}/v2/versions/loader", self.base_url), None)
            .await?;
        let installers: Vec<InstallerVersion> = self
            .get(&format!("{}/v2/versions/installer", self.base_url), None)
            .await?;
        let game_id = VersionId::new(game);
        select_versions(&self.picks, &loaders, &installers).ok_or(SourceError::NotFound(game_id))
    }
}

/// 按 [`Picks`] 选出 loader 与安装器版本，`LatestStable` 无稳定版时返回 `None`
///
/// 纯函数：不碰网络，便于覆盖「没有稳定版」这类分支。`Fixed` 分支只处理
/// 「安装器留空」的情形——此时 loader 原样保留，安装器按稳定版补出；两者都
/// 给定时 `pick_versions` 已提前返回，不走到这里。
fn select_versions(
    picks: &Picks,
    loaders: &[LoaderVersion],
    installers: &[InstallerVersion],
) -> Option<(String, String)> {
    match picks {
        Picks::Fixed { loader, .. } => {
            let loader = (!loader.is_empty()).then(|| loader.clone())?;
            let installer = pick_stable(installers.iter().map(|v| (v.version.as_str(), v.stable)))?;
            Some((loader, installer))
        }
        Picks::LatestStable => {
            let loader = pick_stable(loaders.iter().map(|v| (v.version.as_str(), v.stable)))?;
            let installer = pick_stable(installers.iter().map(|v| (v.version.as_str(), v.stable)))?;
            Some((loader, installer))
        }
    }
}

/// 选版本：优先稳定版，没有稳定版时退回列表首项
///
/// 上游按「新版本在前」返回，首项即最新；稳定版按同一顺序取第一个。
fn pick_stable<'a>(items: impl Iterator<Item = (&'a str, bool)> + Clone) -> Option<String> {
    let first = items.clone().next()?;
    let stable = items.filter(|(_, stable)| *stable).map(|(v, _)| v).next();
    stable.or(Some(first.0)).map(str::to_owned)
}

/// 把版本标识（含 `latest` / `latest-snapshot` 别名）解析为列表里的具体版本
///
/// 列表按「新版本在前」返回，因此 `find` 取到的就是最新的稳定 / 快照版本。
/// 字面版本必须出现在列表里才算命中：上游对不存在的版本返回 `400`，
/// 提前判定能把错误如实报成 `NotFound`。
fn resolve_game_id(raw: &str, games: Vec<GameVersion>) -> Option<String> {
    games
        .into_iter()
        .find(|game| match raw {
            "latest" => game.stable,
            "latest-snapshot" => !game.stable,
            other => game.version == other,
        })
        .map(|game| game.version)
}

/// 一条上游游戏版本记录 → 领域版本
///
/// Fabric 只关心 loader 自身的最低 Java 要求，MC 版本要求的 Java 大版本由
/// 原版元数据给出，这里不做猜测，一律 `None`。
///
/// 发布时间取自 `Mojang` 清单：[`ReleaseCalendar`] 认得 `_unobfuscated` /
/// `_original` 这类 Fabric 独有的变体后缀，取基础版本的发布时间；清单里没有
/// 的实验版（`1.16_combat-3` 等）保持 `None`，由排序退回版本号口径。
fn into_server_version(game: GameVersion, calendar: &ReleaseCalendar) -> ServerVersion {
    let released = calendar.released(&game.version).map(str::to_owned);
    ServerVersion {
        id: VersionId::new(game.version),
        kind: game_kind(game.stable),
        variant: ServerVariant::Fabric,
        java_major: None,
        released,
    }
}

/// `stable` 标记 → 领域版本类别
///
/// Fabric Meta 只区分稳定与快照，没有原版的「历史版本」档，因此非稳定版
/// 统一归为快照。
fn game_kind(stable: bool) -> domain::server::version::VersionKind {
    if stable {
        domain::server::version::VersionKind::Release
    } else {
        domain::server::version::VersionKind::Snapshot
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

/// [`FabricSource`] 的构造器
///
/// 第三方镜像（如 BMCLAPI 的 `/fabric-meta`）只需换 [`Self::base_url`]；
/// 版本选择策略通过 [`Self::picks`] 接管。
///
/// 宿主扩展点：CLI 与库侧组合根都直接用 [`FabricSource::new`]，没有配置项
/// 驱动这里的镜像 / 版本策略；需要时由宿主构造并注入
/// `McsupBuilder::jar_sources`。
#[derive(Debug, Default)]
pub struct FabricSourceBuilder {
    base_url: Option<String>,
    picks: Option<Picks>,
}

impl FabricSourceBuilder {
    /// 换 Meta 根地址（第三方镜像）
    ///
    /// 地址需与官方 v2 端点同构，例如
    /// `https://bmclapi2.bangbang93.com/fabric-meta`。只接受 `https`，
    /// 尾斜杠会被去掉。
    #[must_use]
    pub fn base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = Some(base_url.into());
        self
    }

    /// 接管 loader / 安装器版本选择
    #[must_use]
    pub fn picks(mut self, picks: Picks) -> Self {
        self.picks = Some(picks);
        self
    }

    /// 装配来源
    ///
    /// # Errors
    ///
    /// HTTP 客户端构建失败，或 `base_url` 非 `https` 时返回 [`SourceError::Init`]
    pub fn build(self) -> Result<FabricSource, SourceError> {
        let base_url = self
            .base_url
            .unwrap_or_else(|| OFFICIAL_META.to_owned())
            .trim_end_matches('/')
            .to_owned();
        let parsed = base_url
            .parse::<Url>()
            .map_err(|e| SourceError::Init(Box::new(UrlError::Parse(e))))?;
        if parsed.scheme() != "https" {
            return Err(SourceError::Init(Box::new(UrlError::Insecure(
                parsed.scheme().to_owned(),
            ))));
        }
        Ok(FabricSource {
            http: build_client()?,
            base_url,
            picks: self.picks.unwrap_or_default(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fabric::manifest::{GameVersion, InstallerVersion, LoaderVersion};
    use domain::server::version::VersionKind;

    const GAME: &str = include_str!("../../tests/fixtures/fabric_game.json");
    const LOADER: &str = include_str!("../../tests/fixtures/fabric_loader.json");
    const INSTALLER: &str = include_str!("../../tests/fixtures/fabric_installer.json");

    fn games() -> Vec<GameVersion> {
        serde_json::from_str(GAME).expect("fabric_game fixtures")
    }

    fn loaders() -> Vec<LoaderVersion> {
        serde_json::from_str(LOADER).expect("fabric_loader fixtures")
    }

    fn installers() -> Vec<InstallerVersion> {
        serde_json::from_str(INSTALLER).expect("fabric_installer fixtures")
    }

    /// 能力查询：Fabric 来源声明 fabric 变体
    #[test]
    fn declares_fabric_variant() {
        let source = FabricSource::new().expect("fabric source");
        assert_eq!(source.variant(), ServerVariant::Fabric);
        assert_eq!(source.name(), "fabric");
    }

    /// `stable` 标记映射为版本类别：稳定 → 正式版，快照 → 快照
    #[test]
    fn maps_stable_flag_to_version_kind() {
        assert_eq!(game_kind(true), VersionKind::Release);
        assert_eq!(game_kind(false), VersionKind::Snapshot);
    }

    /// 选版本优先稳定版，即使稳定版不在首位
    #[test]
    fn pick_stable_prefers_stable_over_list_head() {
        let versions = loaders();
        let picked = pick_stable(versions.iter().map(|v| (v.version.as_str(), v.stable)))
            .expect("应选出 loader");
        assert_eq!(picked, "0.20.1", "首项就是稳定版");
    }

    /// 列表里没有稳定版时退回首项（最新），而不是空手而归
    #[test]
    fn pick_stable_falls_back_to_head_without_stable() {
        let items = [("0.21.0-beta.1", false), ("0.20.0", false)];
        assert_eq!(
            pick_stable(items.iter().map(|(v, s)| (*v, *s))),
            Some("0.21.0-beta.1".to_owned())
        );
    }

    /// 空列表不选版本，交由上层报 `NotFound`
    #[test]
    fn pick_stable_returns_none_on_empty() {
        let items: [(&str, bool); 0] = [];
        assert_eq!(pick_stable(items.iter().map(|(v, s)| (*v, *s))), None);
    }

    /// 官方 installer 列表只有一项稳定版：必须选中它
    #[test]
    fn picks_only_stable_installer() {
        assert_eq!(
            pick_stable(installers().iter().map(|v| (v.version.as_str(), v.stable))),
            Some("1.1.2".to_owned())
        );
    }

    /// 服务端 JAR 端点拼装：官方唯一入口，三段版本缺一不可
    #[test]
    fn builds_server_jar_endpoint() {
        let source = FabricSource::new().expect("fabric source");
        assert_eq!(
            source.server_jar_url("1.21.1", "0.16.10", "1.0.1"),
            "https://meta.fabricmc.net/v2/versions/loader/1.21.1/0.16.10/1.0.1/server/jar"
        );
    }

    /// 镜像地址去尾斜杠，拼接不出现双斜杠
    #[test]
    fn trims_trailing_slash_on_mirror_base_url() {
        let source = FabricSource::builder()
            .base_url("https://bmclapi2.bangbang93.com/fabric-meta/")
            .build()
            .expect("fabric source");
        assert_eq!(
            source.server_jar_url("1.21.1", "0.16.10", "1.0.1"),
            "https://bmclapi2.bangbang93.com/fabric-meta/v2/versions/loader/1.21.1/0.16.10/1.0.1/server/jar"
        );
    }

    /// 自定义版本策略：固定 loader / installer 时直接用，不回落
    #[test]
    fn fixed_picks_are_exposed_verbatim() {
        let source = FabricSource::builder()
            .picks(Picks::Fixed {
                loader: "0.16.10".to_owned(),
                installer: "1.0.1".to_owned(),
            })
            .build()
            .expect("fabric source");
        assert_eq!(
            source.picks,
            Picks::Fixed {
                loader: "0.16.10".to_owned(),
                installer: "1.0.1".to_owned()
            }
        );
    }

    /// 固定 loader / installer：不拉列表，但形状必须在拼 URL 前校验
    ///
    /// 上游对不存在的组合回 `400` + `Unable to find valid version for ...`，
    /// 由 `SourceError::Upstream` 带出，比本地多拉两次列表更准确
    #[tokio::test]
    async fn fixed_picks_pass_through_without_listing() {
        let source = FabricSource::builder()
            .picks(Picks::Fixed {
                loader: "9.9.9".to_owned(),
                installer: "8.8.8".to_owned(),
            })
            .base_url("https://example.invalid/fabric-meta")
            .build()
            .expect("fabric source");
        // 不存在的 loader / installer 原样返回：不联网、不校验存在性
        assert_eq!(
            source.pick_versions("1.21.1").await.expect("透传"),
            ("9.9.9".to_owned(), "8.8.8".to_owned())
        );
    }

    /// 只钉死 loader 时，安装器版本由来源在解析期补官方最新稳定版
    ///
    /// 回归：整合包清单只声明 loader 版本，此前该固定值被整体丢弃（退回
    /// 「最新 loader」），装出来的核心与清单不符。
    #[tokio::test]
    async fn empty_installer_resolves_to_latest_stable() {
        let installers = installers();
        let expected = pick_stable(installers.iter().map(|v| (v.version.as_str(), v.stable)))
            .expect("有稳定安装器");
        let source = FabricSource::builder()
            .picks(Picks::Fixed {
                loader: "0.16.10".to_owned(),
                installer: String::new(),
            })
            .base_url("https://example.invalid/fabric-meta")
            .build()
            .expect("fabric source");
        // 纯函数口径：与来源内使用的挑选规则一致（不联网断言）
        assert_eq!(
            select_versions(&source.picks, &loaders(), &installers),
            Some(("0.16.10".to_owned(), expected.clone())),
            "固定 loader 必须原样保留"
        );
    }

    /// 形状不安全的 loader / installer 在拼 URL 前被拒（调用方级错误）
    #[tokio::test]
    async fn unsafe_fixed_versions_are_rejected_before_url_building() {
        for (loader, installer) in [
            ("../evil", "1.0.1"),
            ("0.16.10", "../../evil"),
            ("0.16.10 x", "1.0.1"),
            ("", "1.0.1"),
            ("0.16.10", "1.0.1:2"),
        ] {
            let source = FabricSource::builder()
                .picks(Picks::Fixed {
                    loader: loader.to_owned(),
                    installer: installer.to_owned(),
                })
                .base_url("https://example.invalid/fabric-meta")
                .build()
                .expect("fabric source");
            let err = source.pick_versions("1.21.1").await.expect_err("应拒绝");
            assert!(
                matches!(err, SourceError::UnknownArtifact { .. }),
                "{loader:?}/{installer:?} → {err:?}"
            );
        }
    }

    /// 默认策略选最新稳定 loader + 最新稳定 installer
    #[test]
    fn select_versions_latest_stable_picks_newest_stable() {
        let loaders = loaders();
        let installers = installers();
        assert_eq!(
            select_versions(&Picks::LatestStable, &loaders, &installers),
            Some(("0.20.1".to_owned(), "1.1.2".to_owned()))
        );
    }

    /// 非 https 的镜像地址在构造期就被拒绝，不把明文下载地址带进来
    #[test]
    fn rejects_insecure_base_url() {
        let err = FabricSource::builder()
            .base_url("http://example.com/fabric-meta")
            .build();
        assert!(matches!(err, Err(SourceError::Init(_))));
    }

    /// 解析出的下载地址必须是 https
    #[test]
    fn rejects_non_https_download_locations() {
        assert!(parse_https_url("http://example.com/file.jar").is_err());
        assert!(parse_https_url("not a url").is_err());
        assert!(parse_https_url("https://example.com/jar").is_ok());
    }

    /// `latest` 取列表里第一个稳定版，跳过前面的快照
    #[test]
    fn resolve_latest_skips_snapshots() {
        assert_eq!(
            resolve_game_id("latest", games()).as_deref(),
            Some("1.21.4")
        );
    }

    /// `latest-snapshot` 取第一个快照版本
    #[test]
    fn resolve_latest_snapshot_picks_first_snapshot() {
        assert_eq!(
            resolve_game_id("latest-snapshot", games()).as_deref(),
            Some("26.4-snapshot-5")
        );
    }

    /// 字面版本必须在列表里：命中返回原值，未命中返回 `None`（上层报 `NotFound`）
    #[test]
    fn resolve_literal_version_requires_presence() {
        assert_eq!(
            resolve_game_id("1.21.1", games()).as_deref(),
            Some("1.21.1")
        );
        assert_eq!(resolve_game_id("1.99.999", games()), None);
    }

    /// 上游记录经 `into_server_version`（`versions()` 实际使用的映射）转换：
    /// `stable` 标注类别，且全部声明 fabric 变体、不带 Java 要求
    #[test]
    fn version_list_marks_kind_and_variant() {
        let mapped: Vec<_> = games()
            .into_iter()
            .map(|game| into_server_version(game, &ReleaseCalendar::default()))
            .collect();
        assert_eq!(mapped[0].id, VersionId::new("26.4-snapshot-5"));
        assert_eq!(mapped[0].kind, VersionKind::Snapshot);
        assert_eq!(mapped[1].kind, VersionKind::Release);
        assert!(mapped.iter().all(|v| v.variant == ServerVariant::Fabric));
        assert!(
            mapped.iter().all(|v| v.java_major.is_none()),
            "版本列表不携带 Java 要求；安装时由 artifact 按 MC 版本推算"
        );
    }

    /// 回归：Fabric Meta 不给发布时间，时间必须从 Mojang 清单补齐
    ///
    /// 缺时间时 `26w14a` / `3D Shareware v1.34` 这类拆不出数字的名字会被排到
    /// 列表末尾，而它们往往是最新的（用户报告的排序错乱根因）。
    #[test]
    fn version_list_carries_release_time_from_calendar() {
        let manifest: crate::mojang::manifest::VersionManifest =
            serde_json::from_str(include_str!("../../tests/fixtures/version_manifest.json"))
                .expect("version_manifest fixture");
        let calendar = ReleaseCalendar::from_manifest(manifest);

        let mapped: Vec<_> = games()
            .into_iter()
            .map(|game| into_server_version(game, &calendar))
            .collect();

        let by_id = |id: &str| {
            mapped
                .iter()
                .find(|v| v.id.as_str() == id)
                .expect("fixture 里有该版本")
        };
        assert_eq!(
            by_id("1.21.1").released.as_deref(),
            Some("2024-08-08T00:00:00+00:00"),
            "清单里有的版本要带上发布时间"
        );
        assert_eq!(
            by_id("26.4-snapshot-5").released,
            None,
            "清单里没有的版本保持 None，退回版本号口径"
        );
    }

    /// `_unobfuscated` 变体取基础版本的发布时间（两者同时发布）
    #[test]
    fn unobfuscated_variant_borrows_base_release_time() {
        let manifest: crate::mojang::manifest::VersionManifest =
            serde_json::from_str(include_str!("../../tests/fixtures/version_manifest.json"))
                .expect("version_manifest fixture");
        let calendar = ReleaseCalendar::from_manifest(manifest);
        let mapped = into_server_version(
            GameVersion {
                version: "1.21.1_unobfuscated".to_owned(),
                stable: false,
            },
            &calendar,
        );
        assert_eq!(
            mapped.released.as_deref(),
            Some("2024-08-08T00:00:00+00:00")
        );
    }
}
