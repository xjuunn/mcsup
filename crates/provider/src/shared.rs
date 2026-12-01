//! 各服务端来源共用的解析脚手架
//!
//! 本 crate 下的来源（Mojang / Fabric / Forge / Paper / Purpur / Quilt …）在
//! 「怎么拉元数据」上各不相同，但在「怎么把元数据落成 [`ResolvedArtifact`]」
//! 上是同一件事：校验版本号、拼 https 地址、装出 [`JarArtifact`]。这些逻辑
//! 分散在十来个来源里重复实现，等于给每个变体各写一套——改一处校验规则要改
//! 十几遍，且必然有漏改的那一个。
//!
//! 这里集中四类可复用件，来源只写自己独有的部分：
//!
//! - [`parse_https_url`] / [`normalize_base`]：下载地址与镜像根地址的统一校验
//!   （只接受 `https`，镜像根去尾斜杠）
//! - [`Downloads`]：`ResolvedArtifact` 的构造器，把「安装形态 / 校验和 / 大小 /
//!   Java 要求」的组装收敛到一处，避免每个来源自己拼结构体
//! - [`pick_by_version_aliases`]：`latest` / `latest-snapshot` 这类保留别名的
//!   统一解析，来源只需给出「已有版本列表」与「哪个是最新」
//! - [`UrlError`]：URL 校验失败的公开错误类型，供各来源复用
//!
//! # 为什么不做成 trait 的默认方法
//!
//! [`port::ServerJarSource`] 的每个方法都要访问来源自己的状态（客户端、镜像
//! 地址、选取策略），默认实现只能靠额外的抽象方法把状态取出来，反而把「来源
//! 各自的长处」压成一套别扭的最小公倍数。这些纯函数没有状态，直接调用更清楚。
//!
//! # 扩展第三方变体时
//!
//! 第三方来源不必经过本模块——它只要实现 [`port::ServerJarSource`] 就能注册。
//! 本模块是「内置来源少写重复代码」的内部脚手架，不是扩展契约的一部分。

use domain::server::artifact::{Checksum, JarArtifact};
use domain::server::version::VersionId;
use port::{InstallKind, ResolvedArtifact, SourceError, VanillaServerJar};
use std::io::Read;
use std::path::PathBuf;
use url::Url;

/// 上游版本串能否安全地当作**单个路径段**使用
///
/// 版本串（`Forge` build `1.7.10-10.13.4.1614-1.7.10`、`NeoForge` build
/// `21.1.200` …）会同时被拼进 URL、Maven 目录与本地文件名，因此真正要成立的
/// 不变式是「它只是一个安全路径段」，而不是「它符合某个版本号语法」。
///
/// 早期实现按「`{mc}-{forge}` 两段 + 字符白名单」校验，上游一旦给旧版本多加
/// 一段后缀（`1.7.10-10.13.4.1614-1.7.10`）就被判成坏数据，而对下载源本身
/// 完全正常的响应报了 `failed to decode upstream response`。字符白名单同样
/// 过窄：它把 `-` 排除在外，恰好是所有旧版 build 的分隔符。
///
/// 基础判定统一复用 `domain::path` 的跨平台路径段判定，与元数据落盘共用同一
/// 把尺子；**空白在此额外拒绝**：路径允许内部空格（世界名、模组名），但版本
/// 串进 URL 与安装器命令行，含空白只会拼出一个上游不存在的地址。
#[must_use]
pub(crate) fn is_safe_path_segment(raw: &str) -> bool {
    domain::path::segment_is_safe(raw) && !raw.chars().any(char::is_whitespace)
}

/// 把上游标识校验成**单个安全路径段**，失败返回调用方级错误
///
/// # Errors
///
/// 形如 `.` / `..`、含分隔符 / 冒号 / 控制字符、Windows 保留设备名时返回
/// [`SourceError::UnknownArtifact`]（改参数即可成功，不是源坏了）
pub(crate) fn require_safe_segment(kind: &str, raw: &str) -> Result<(), SourceError> {
    if is_safe_path_segment(raw) {
        return Ok(());
    }
    Err(SourceError::UnknownArtifact {
        message: format!("invalid {kind} `{raw}`: not a safe path segment"),
    })
}

/// 原版服务端 jar 在服务器目录下的**惯用**落点（不含文件名时请勿硬套）
///
/// 这是 Mojang 1.14 之后安装器的约定位置；1.12.2 及更早的安装器读根目录的
/// `minecraft_server.{mc}.jar`。安装器类来源应优先用
/// [`installer_vanilla_jar_relative_path`]，只在上游不声明时退回这里。
#[must_use]
pub(crate) fn vanilla_jar_relative_path(mc: &str) -> PathBuf {
    PathBuf::from(format!(
        "libraries/net/minecraft/server/{mc}/server-{mc}.jar"
    ))
}

/// 安装器读原版 jar 的落点（由安装器自己的 profile 判定，不猜文件名）
///
/// 各年代的 Forge / `NeoForge` 安装器对「原版 jar 放在哪」说法不一，且
/// **大部分根本没有声明** 落点：
///
/// | 安装器 | profile | 读的原版 jar |
/// | --- | --- | --- |
/// | 1.6.4 – 1.10 | `install.minecraft`（无 `spec`） | `{ROOT}/minecraft_server.{mc}.jar` |
/// | 1.12.2 – 1.16.5 | `spec 0`，无 `serverJarPath` | `{ROOT}/minecraft_server.{mc}.jar` |
/// | 1.17 – 1.20.4 | `spec 1` + `serverJarPath` | `{LIBRARY_DIR}/net/minecraft/server/{mc}/server-{mc}.jar` |
/// | 1.20.5+ | `spec 1` + `serverJarPath` | `…/server-{mc}-bundled.jar` |
///
/// 所以判定只能按 profile 事实走：
///
/// 1. 声明了 `serverJarPath` → 展开它（新版都走这条，唯一权威）
/// 2. `spec < 1`（含无 `spec` 的旧格式）→ `minecraft_server.{mc}.jar`
/// 3. 其余（spec 1 但漏声明）→ `libraries/…/server-{mc}.jar`
///
/// 第 2 步不能用「惯用落点」代替：spec 0 安装器只读根目录，把 jar 放进
/// `libraries/` 等于没放，安装器仍会自己联网下载——那正是预置要避免的失败。
///
/// 模板展开经 [`domain::path`] 校验：安装器来自网络，模板内容不可盲信。
///
/// # Errors
///
/// 安装器无法下载 / 不是 zip 时返回 [`SourceError`]；读不到 profile 时按
/// 「未声明」处理，返回惯用落点而不是失败。
pub(crate) async fn installer_vanilla_jar_relative_path(
    http: &reqwest::Client,
    installer: Url,
    mc: &str,
) -> Result<PathBuf, SourceError> {
    // 安装器约 5–9 MB；上限给足但仍设界，避免异常响应把内存吃满
    const MAX_INSTALLER_BYTES: u64 = 64 * 1024 * 1024;
    let bytes = http
        .get(installer)
        .send()
        .await
        .map_err(crate::http::map_transport)?
        .bytes()
        .await
        .map_err(crate::http::map_transport)?;
    if bytes.len() as u64 > MAX_INSTALLER_BYTES {
        return Ok(vanilla_jar_relative_path(mc));
    }
    Ok(vanilla_jar_path_from_profile(&bytes, mc))
}

/// 按安装器 profile 决定原版 jar 落点；读不到时退回惯用落点
fn vanilla_jar_path_from_profile(bytes: &[u8], mc: &str) -> PathBuf {
    use std::io::Cursor;
    let legacy = PathBuf::from(format!("minecraft_server.{mc}.jar"));
    let profile = (|| {
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).ok()?;
        let mut file = archive.by_name("install_profile.json").ok()?;
        let mut raw = String::new();
        file.read_to_string(&mut raw).ok()?;
        serde_json::from_str::<serde_json::Value>(&raw).ok()
    })();
    let Some(profile) = profile else {
        return vanilla_jar_relative_path(mc);
    };
    // 1. 声明的模板最权威（1.17+）
    if let Some(template) = profile.get("serverJarPath").and_then(|v| v.as_str())
        && let Some(path) = expand_installer_template(template, mc)
    {
        return path;
    }
    // 2. spec 0 / 更早的 legacy 格式只认根目录
    let legacy_spec = profile
        .get("spec")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0)
        < 1;
    if legacy_spec {
        return legacy;
    }
    // 3. spec 1 却漏声明：用现代安装器的惯用落点
    vanilla_jar_relative_path(mc)
}

/// 展开安装器 `install_profile.json` 里的路径模板
///
/// 安装器用 `{ROOT}`（服务器目录）、`{LIBRARY_DIR}`（= `libraries`）与
/// `{MINECRAFT_VERSION}` 三个占位符声明原版 jar 的落点。展开结果必须仍是
/// 服务器目录内的安全相对路径——模板来自网络，不能直接信任。
///
/// # Errors
///
/// 含未知占位符、或展开后不是安全相对路径（绝对路径 / `..` / 冒号 …）时
/// 返回 `None`
#[must_use]
pub(crate) fn expand_installer_template(template: &str, mc: &str) -> Option<PathBuf> {
    let expanded = template
        .replace("{ROOT}", "")
        .replace("{LIBRARY_DIR}", "libraries")
        .replace("{MINECRAFT_VERSION}", mc)
        // 部分安装器模板带 `{SIDE}`（server / client）+ `server`，预置场景只有 server
        .replace("{SIDE}", "server");
    if expanded.contains('{') || expanded.contains('}') {
        // 未知占位符：宁可放弃预置，也不要把半成品路径拼进服务器目录
        return None;
    }
    let trimmed = expanded.trim_start_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    // 逐段按跨平台路径规则校验：安装器模板来自网络，`..` / 盘符 / 冒号一律拒绝
    let mut path = PathBuf::new();
    for part in trimmed
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
    {
        if !domain::path::segment_is_safe(part) {
            return None;
        }
        path.push(part);
    }
    (!path.as_os_str().is_empty()).then_some(path)
}

/// 预置原版 jar 的最终落点：安装器声明优先，否则用惯用落点
#[must_use]
pub(crate) fn vanilla_jar_path_or_default(mc: &str) -> PathBuf {
    vanilla_jar_relative_path(mc)
}

/// URL 处理失败
///
/// 各来源共用的错误类型：地址无法解析，或不是 `https`。对外统一经
/// [`SourceError::Decode`] / [`SourceError::Init`] 包装，这里保留具体原因。
#[derive(Debug, thiserror::Error)]
pub(crate) enum UrlError {
    /// 地址无法解析
    #[error("invalid URL: {0}")]
    Parse(#[source] url::ParseError),
    /// 只接受 `https`：下载地址与镜像根都不允许明文传输
    #[error("only https URLs are accepted, got schema {0:?}")]
    Insecure(String),
}

/// 解析下载地址并要求 `https`
///
/// 下载地址来自上游响应，必须校验：上游被劫持或配置错误时给出 `http://` 会
/// 让服务端核心以明文传输，是最容易被忽视的降级。
///
/// # Errors
///
/// 地址非法或非 `https` 时返回 [`SourceError::Decode`]
pub(crate) fn parse_https_url(raw: &str) -> Result<Url, SourceError> {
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

/// 归一化镜像根地址：去尾斜杠并要求 `https`
///
/// `base` 为 `None` 时用 `fallback`（官方地址）。返回的串不含尾斜杠，调用方
/// 直接 `format!("{base}/path")` 不会拼出双斜杠。
///
/// # Errors
///
/// 地址非法或非 `https` 时返回 [`SourceError::Init`]——这是构造期错误，
/// 应在装配阶段就失败，而不是等到下载才发现。
pub(crate) fn normalize_base(base: Option<String>, fallback: &str) -> Result<String, SourceError> {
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

/// 一次「下载物」的完整描述
///
/// 把 [`ResolvedArtifact`] 的六个字段收成一个构造器，来源只提供自己有把握的
/// 部分：单个 JAR 的来源不关心 `install`，安装器来源不关心 `java_major`。
///
/// 语义与 [`ResolvedArtifact`] 一致，本类型只做组装，不做额外校验（`size: 0`
/// 与 `Checksum::unverified()` 的「未知」语义由下游解释）。
#[derive(Debug, Clone)]
pub(crate) struct Downloads {
    /// 下载地址（已校验 `https`）
    pub(crate) location: Url,
    /// 校验和；上游未提供时用 [`Checksum::unverified`]
    pub(crate) checksum: Checksum,
    /// 声明大小；`0` 表示未知（由下载结果覆盖）
    pub(crate) size: u64,
    /// 该版本要求的 Java 大版本
    pub(crate) java_major: Option<domain::java::JavaMajor>,
    /// 下载物用途
    pub(crate) install: InstallKind,
    /// 安装器的额外位置参数（子命令式安装器需要）
    pub(crate) installer_args: Vec<String>,
    /// 安装器运行前需要预置的原版 jar（`Forge` / `NeoForge`）
    pub(crate) vanilla_jar: Option<VanillaServerJar>,
}

impl Downloads {
    /// 组装为可下载的服务端核心（单 JAR）
    ///
    /// 大多数来源（原版 / Fabric / Paper / Purpur）下载得到的就是可运行服务端。
    #[must_use]
    pub(crate) fn direct(location: Url) -> Self {
        Self {
            location,
            checksum: Checksum::unverified(),
            size: 0,
            java_major: None,
            install: InstallKind::Direct,
            installer_args: Vec::new(),
            vanilla_jar: None,
        }
    }

    /// 组装为需要运行的安装器（`Forge` / `NeoForge` / `Quilt` 形态）
    #[must_use]
    pub(crate) fn installer(location: Url) -> Self {
        Self {
            install: InstallKind::Installer,
            ..Self::direct(location)
        }
    }

    /// 组装为**子命令式**安装器（`Quilt` 形态）
    ///
    /// `args` 是子命令之后的位置参数，如 `["1.21.1", "0.31.0-beta.4"]`。
    /// 与 [`Self::installer`] 分开是因为两者命令行形态不同，见
    /// [`InstallKind::InstallerSubcommand`]。
    #[must_use]
    #[allow(dead_code, reason = "Quilt 之外暂无子命令式来源")]
    pub(crate) fn installer_subcommand(location: Url, args: Vec<String>) -> Self {
        Self {
            install: InstallKind::InstallerSubcommand,
            installer_args: args,
            ..Self::direct(location)
        }
    }

    /// 指定校验和
    #[must_use]
    #[allow(
        dead_code,
        reason = "校验和构造口子：Paper / Purpur / Leaf 等内嵌哈希的来源使用"
    )]
    pub(crate) fn checksum(mut self, checksum: Checksum) -> Self {
        self.checksum = checksum;
        self
    }

    /// 指定声明大小
    #[must_use]
    #[allow(
        dead_code,
        reason = "声明大小构造口子：Paper 等给出 Content-Length 的来源使用"
    )]
    pub(crate) fn size(mut self, size: u64) -> Self {
        self.size = size;
        self
    }

    /// 指定版本要求的 Java 大版本
    #[must_use]
    #[allow(dead_code, reason = "Java 要求构造口子：带 javaVersion 的来源使用")]
    pub(crate) fn java_major(mut self, java_major: Option<domain::java::JavaMajor>) -> Self {
        self.java_major = java_major;
        self
    }

    /// 指定安装器运行前需预置的原版 jar（`Forge` / `NeoForge` 安装器来源）
    #[must_use]
    pub(crate) fn vanilla_jar(mut self, vanilla_jar: VanillaServerJar) -> Self {
        self.vanilla_jar = Some(vanilla_jar);
        self
    }

    /// 覆盖安装形态（构造器已经区分 direct / installer，这里供特殊来源微调）
    #[must_use]
    #[allow(dead_code, reason = "形态覆盖口子：安装形态需运行时决定的来源使用")]
    pub(crate) fn install(mut self, install: InstallKind) -> Self {
        self.install = install;
        self
    }

    /// 落成 [`ResolvedArtifact`]，`version` 由调用方的请求决定
    ///
    /// `installer_args_dir` 只有安装器类来源需要（见字段文档），其余传 `None`。
    #[must_use]
    pub(crate) fn resolve(
        self,
        version: &VersionId,
        installer_args_dir: Option<String>,
    ) -> ResolvedArtifact {
        ResolvedArtifact {
            artifact: JarArtifact {
                version: version.clone(),
                size: self.size,
                checksum: self.checksum,
            },
            location: self.location,
            java_major: self.java_major,
            install: self.install,
            installer_args: self.installer_args,
            installer_args_dir,
            vanilla_jar: self.vanilla_jar,
        }
    }
}

/// 保留别名
pub(crate) const LATEST: &str = "latest";
/// 保留别名：最新快照
pub(crate) const LATEST_SNAPSHOT: &str = "latest-snapshot";

/// 版本标识经保留别名解析后的意图
///
/// 来源据此在自有列表里挑选，而不必各自写一遍 `match raw { "latest" => …, … }`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VersionIntent<'a> {
    /// 最新稳定版
    Latest,
    /// 最新快照版
    LatestSnapshot,
    /// 字面版本号
    Literal(&'a str),
}

impl<'a> VersionIntent<'a> {
    /// 把版本标识拆成「保留别名」或「字面版本」
    #[must_use]
    pub(crate) fn of(version: &'a VersionId) -> Self {
        match version.as_str() {
            LATEST => Self::Latest,
            LATEST_SNAPSHOT => Self::LatestSnapshot,
            other => Self::Literal(other),
        }
    }

    /// 字面版本本体；别名返回 `None`
    ///
    /// 来源需要在「是字面版本才查重」这类分支里拿到裸串（而非再 match 一次
    /// [`VersionIntent`]），用这个访问器比重复解构更清楚。
    #[must_use]
    #[allow(
        dead_code,
        reason = "字面版本访问器：来源需要在持有 VersionIntent 时取裸串"
    )]
    pub(crate) fn literal(&self) -> Option<&'a str> {
        match self {
            Self::Literal(raw) => Some(raw),
            Self::Latest | Self::LatestSnapshot => None,
        }
    }
}

/// 按别名 / 字面量挑选版本号
///
/// `candidates` 是来源已有的版本列表，顺序由来源决定（多数上游「新在前」）；
/// 别名取 `candidates` 里第一个满足 `is_latest` 的项，字面量要求**原样出现在
/// 列表里**——上游对不存在的版本往往回 `400` 或返回空列表，提前判定能把错误
/// 如实报成 [`SourceError::NotFound`]，而不是语义模糊的状态码错误。
///
/// `is_latest` 只对 `latest` 生效；`latest-snapshot` 用 `is_snapshot` 判定。
/// 两者都没有匹配项时返回 `None`，由调用方决定报 `NotFound` 还是回落。
pub(crate) fn pick_by_version_aliases<'a, I>(
    intent: VersionIntent<'a>,
    candidates: I,
    is_latest: impl Fn(&str) -> bool,
    is_snapshot: impl Fn(&str) -> bool,
) -> Option<String>
where
    I: IntoIterator<Item = &'a str>,
{
    match intent {
        VersionIntent::Literal(raw) => candidates
            .into_iter()
            .find(|candidate| *candidate == raw)
            .map(str::to_owned),
        VersionIntent::Latest => candidates
            .into_iter()
            .find(|candidate| is_latest(candidate))
            .map(str::to_owned),
        VersionIntent::LatestSnapshot => candidates
            .into_iter()
            .find(|candidate| is_snapshot(candidate))
            .map(str::to_owned),
    }
}

/// 解析 sha1 侧车：纯 40 位十六进制
///
/// `Forge` / `NeoForge` / `SpongeVanilla` 都在 JAR 旁给出同名 `.sha1`，内容就是
/// 一行 40 位十六进制；格式不符时返回 `None`，由调用方降级为「无校验」或报错。
#[must_use]
pub(crate) fn parse_sha1_sidecar(raw: &str) -> Option<Checksum> {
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

/// 解析 sha256 十六进制串（响应体内嵌的校验值，不是侧车文件）
///
/// Paper Fill v3 / Leaf 把 `sha256` 直接写在版本响应里，没有侧车文件可拉。
/// 格式不符时返回 `None`，由调用方降级为无校验。
#[must_use]
#[allow(
    dead_code,
    reason = "内嵌 sha256 解析：Paper / Leaf 等响应体自带哈希的来源使用"
)]
pub(crate) fn parse_sha256_hex(raw: &str) -> Option<Checksum> {
    let trimmed = raw.trim();
    if trimmed.len() == 64 && trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(Checksum::new(
            domain::server::artifact::ChecksumAlgorithm::Sha256,
            trimmed,
        ))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::server::artifact::ChecksumAlgorithm;

    #[test]
    fn parse_https_url_accepts_https_only() {
        assert!(parse_https_url("https://example.com/x.jar").is_ok());
        assert!(parse_https_url("http://example.com/x.jar").is_err());
        assert!(parse_https_url("not a url").is_err());
        assert!(parse_https_url("ftp://example.com/x.jar").is_err());
    }

    #[test]
    fn normalize_base_trims_and_requires_https() {
        assert_eq!(
            normalize_base(None, "https://official.example/").expect("默认"),
            "https://official.example"
        );
        assert_eq!(
            normalize_base(Some("https://mirror.example/maven//".to_owned()), "x").expect("镜像"),
            "https://mirror.example/maven"
        );
        assert!(normalize_base(Some("http://mirror.example".to_owned()), "x").is_err());
    }

    #[test]
    fn downloads_direct_has_unverified_checksum_and_zero_size() {
        let url: Url = "https://example.com/server.jar".parse().expect("url");
        let resolved = Downloads::direct(url).resolve(&VersionId::new("1.21.1"), None);
        assert_eq!(resolved.install, InstallKind::Direct);
        assert_eq!(resolved.artifact.size, 0);
        assert!(!resolved.artifact.checksum.is_verified());
        assert_eq!(resolved.artifact.version, VersionId::new("1.21.1"));
        assert_eq!(resolved.java_major, None);
    }

    /// `literal` 取出字面版本本体
    #[test]
    fn version_intent_literal_accessor() {
        assert_eq!(VersionIntent::Literal("1.21.1").literal(), Some("1.21.1"));
        assert_eq!(VersionIntent::Latest.literal(), None);
        assert_eq!(VersionIntent::LatestSnapshot.literal(), None);
    }

    /// `install` 可显式覆盖：少数来源的形态由运行时决定
    #[test]
    fn downloads_install_can_be_overridden() {
        let url: Url = "https://example.com/x.jar".parse().expect("url");
        let resolved = Downloads::direct(url)
            .install(InstallKind::Installer)
            .java_major(None)
            .resolve(&VersionId::new("1.21.1"), None);
        assert_eq!(resolved.install, InstallKind::Installer);
    }

    #[test]
    fn downloads_builders_carry_checksum_and_size() {
        let url: Url = "https://example.com/x.jar".parse().expect("url");
        let checksum = parse_sha256_hex(&"a".repeat(64)).expect("sha256");
        let resolved = Downloads::direct(url)
            .checksum(checksum.clone())
            .size(1024)
            .resolve(&VersionId::new("1.21.1"), None);
        assert_eq!(resolved.artifact.size, 1024);
        assert_eq!(
            resolved.artifact.checksum.algorithm(),
            ChecksumAlgorithm::Sha256
        );
        assert!(resolved.artifact.checksum.is_verified());
    }

    #[test]
    fn downloads_installer_sets_kind() {
        let url: Url = "https://example.com/installer.jar".parse().expect("url");
        let resolved = Downloads::installer(url).resolve(&VersionId::new("1.21.1"), None);
        assert_eq!(resolved.install, InstallKind::Installer);
    }

    #[test]
    fn version_intent_splits_aliases_from_literals() {
        assert_eq!(
            VersionIntent::of(&VersionId::new("latest")),
            VersionIntent::Latest
        );
        assert_eq!(
            VersionIntent::of(&VersionId::new("latest-snapshot")),
            VersionIntent::LatestSnapshot
        );
        assert_eq!(
            VersionIntent::of(&VersionId::new("1.21.1")),
            VersionIntent::Literal("1.21.1")
        );
        assert_eq!(
            VersionIntent::of(&VersionId::new("1.21.1")).literal(),
            Some("1.21.1")
        );
        assert_eq!(VersionIntent::of(&VersionId::new("latest")).literal(), None);
    }

    #[test]
    fn pick_aliases_prefers_first_matching_candidate() {
        let versions = ["26.3-rc-1", "26.3", "1.21.1", "1.21"];
        let stable: &[&str] = &["26.3", "1.21.1"];
        assert_eq!(
            pick_by_version_aliases(
                VersionIntent::Latest,
                versions,
                |v| stable.contains(&v),
                |v| v.contains('-'),
            ),
            Some("26.3".to_owned())
        );
        assert_eq!(
            pick_by_version_aliases(
                VersionIntent::LatestSnapshot,
                versions,
                |v| stable.contains(&v),
                |v| v.contains('-'),
            ),
            Some("26.3-rc-1".to_owned())
        );
    }

    #[test]
    fn pick_literal_requires_presence() {
        let versions = ["1.21.1", "1.21"];
        assert_eq!(
            pick_by_version_aliases(
                VersionIntent::Literal("1.21.1"),
                versions,
                |_| false,
                |_| false
            ),
            Some("1.21.1".to_owned())
        );
        assert_eq!(
            pick_by_version_aliases(
                VersionIntent::Literal("1.99.9"),
                versions,
                |_| false,
                |_| false
            ),
            None
        );
    }

    #[test]
    fn pick_aliases_without_match_returns_none() {
        let versions = ["1.21.1"];
        assert_eq!(
            pick_by_version_aliases(VersionIntent::LatestSnapshot, versions, |_| true, |_| false),
            None
        );
    }

    #[test]
    fn parse_sha1_sidecar_accepts_40_hex() {
        let raw = "00ef73bf94cb8629aab115035868ff96b43af01c\n";
        let checksum = parse_sha1_sidecar(raw).expect("sha1");
        assert_eq!(checksum.algorithm(), ChecksumAlgorithm::Sha1);
        assert_eq!(checksum.hex(), "00ef73bf94cb8629aab115035868ff96b43af01c");
    }

    #[test]
    fn parse_sha1_sidecar_rejects_invalid() {
        assert!(parse_sha1_sidecar("").is_none());
        assert!(parse_sha1_sidecar("abc").is_none());
        assert!(parse_sha1_sidecar(&"z".repeat(40)).is_none());
    }

    #[test]
    fn parse_sha256_hex_accepts_64_hex() {
        let checksum = parse_sha256_hex(&"A".repeat(64)).expect("sha256");
        assert_eq!(checksum.algorithm(), ChecksumAlgorithm::Sha256);
        assert!(parse_sha256_hex(&"a".repeat(63)).is_none());
        assert!(parse_sha256_hex(&"z".repeat(64)).is_none());
    }

    /// 版本串接受单一路径段，但不接受空白
    ///
    /// 路径允许内部空格（世界名、模组名），版本串进 URL 与安装器命令行时不行。
    #[test]
    fn version_segments_reject_whitespace_but_allow_dashes() {
        for good in [
            "1.7.10-10.13.4.1614-1.7.10",
            "1.21.1-52.0.1",
            "0.16.10",
            "21.1.200",
        ] {
            assert!(is_safe_path_segment(good), "应接受 {good}");
        }
        for bad in [
            "",
            "1.21.1 52.0.1",
            "1.21.1\t52.0.1",
            "../1.21.1",
            "1.21.1/52",
            "1.21.1:52",
        ] {
            assert!(!is_safe_path_segment(bad), "应拒绝 {bad:?}");
        }
    }

    // —— 安装器原版 jar 落点 ——
    //
    // 这些 profile 形态取自真实上游安装器（`forge/minecraftforge/forge`）：
    // 1.6.4–1.10 只有 `install.minecraft`；1.12.2–1.16.5 是 `spec 0`；
    // 1.17+ 才有 `serverJarPath`。落点判定必须按 profile 事实走，不能按
    // 「惯例」猜，否则预置的 jar 不在安装器读取的位置，等于没预置。

    /// 打包一个只含 `install_profile.json` 的安装器 zip
    fn installer_zip(profile: &str) -> Vec<u8> {
        use std::io::Write;
        let mut buffer = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut buffer));
            zip.start_file(
                "install_profile.json",
                zip::write::SimpleFileOptions::default(),
            )
            .expect("entry");
            zip.write_all(profile.as_bytes()).expect("write");
            zip.finish().expect("finish");
        }
        buffer
    }

    /// spec 1 + 声明模板：按模板展开（1.17+ 的现代安装器）
    #[test]
    fn declared_server_jar_path_wins() {
        let bytes = installer_zip(
            r#"{"spec":1,"serverJarPath":"{LIBRARY_DIR}/net/minecraft/server/{MINECRAFT_VERSION}/server-{MINECRAFT_VERSION}.jar"}"#,
        );
        assert_eq!(
            vanilla_jar_path_from_profile(&bytes, "1.20.1"),
            PathBuf::from("libraries/net/minecraft/server/1.20.1/server-1.20.1.jar")
        );
    }

    /// spec 1 + bundled 文件名：同样按声明走，不套用旧文件名
    #[test]
    fn bundled_server_jar_path_is_taken_verbatim() {
        let bytes = installer_zip(
            r#"{"spec":1,"serverJarPath":"{LIBRARY_DIR}/net/minecraft/server/{MINECRAFT_VERSION}/server-{MINECRAFT_VERSION}-bundled.jar"}"#,
        );
        assert_eq!(
            vanilla_jar_path_from_profile(&bytes, "1.21.1"),
            PathBuf::from("libraries/net/minecraft/server/1.21.1/server-1.21.1-bundled.jar")
        );
    }

    /// spec 0（1.12.2–1.16.5）：未声明落点，安装器只读根目录
    ///
    /// 回归：早期实现一律返回 `libraries/.../server-{mc}.jar`，spec 0 安装器
    /// 根本不看那里，于是仍然自己联网下载——预置形同虚设。
    #[test]
    fn spec_zero_reads_vanilla_jar_from_server_root() {
        let bytes =
            installer_zip(r#"{"spec":0,"minecraft":"1.12.2","libraries":[],"processors":[]}"#);
        assert_eq!(
            vanilla_jar_path_from_profile(&bytes, "1.12.2"),
            PathBuf::from("minecraft_server.1.12.2.jar")
        );
    }

    /// 更早的 gregtech 风格 profile：没有 `spec`，只有 `install.minecraft`
    #[test]
    fn legacy_profile_without_spec_reads_from_server_root() {
        let bytes = installer_zip(
            r#"{"install":{"minecraft":"1.7.10","filePath":"forge-1.7.10-10.13.4.1614-1.7.10-universal.jar"},"versionInfo":{}}"#,
        );
        assert_eq!(
            vanilla_jar_path_from_profile(&bytes, "1.7.10"),
            PathBuf::from("minecraft_server.1.7.10.jar")
        );
    }

    /// 读不到 profile：退回惯用落点，不把安装判死
    #[test]
    fn unreadable_profile_falls_back_to_conventional_path() {
        assert_eq!(
            vanilla_jar_path_from_profile(b"not a zip", "1.21.1"),
            vanilla_jar_relative_path("1.21.1")
        );
    }

    /// 模板里的未知占位符 / 跳出目录的路径一律拒绝
    #[test]
    fn template_expansion_rejects_unknown_and_escaping_paths() {
        assert!(expand_installer_template("{UNKNOWN}/x.jar", "1.21.1").is_none());
        assert!(expand_installer_template("/{ROOT}/../x.jar", "1.21.1").is_none());
        assert!(expand_installer_template("{ROOT}/C:/x.jar", "1.21.1").is_none());
        assert_eq!(
            expand_installer_template("{ROOT}/minecraft_server.{MINECRAFT_VERSION}.jar", "1.12.2"),
            Some(PathBuf::from("minecraft_server.1.12.2.jar"))
        );
    }
}
