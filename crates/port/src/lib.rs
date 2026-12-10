pub mod backend;
pub mod backup;
pub mod content;
pub mod error;
pub mod mirror;
pub mod mod_;
pub mod modpack;
pub mod origin;
pub mod plugin;
pub mod release;
pub mod task;

pub use backend::Backend;
pub use backup::{
    BackupStore, CasError, ContentStore, RUNTIME_ENTRIES, RemoteBackupCreate, RemoteBackupError,
    RemoteBackupPort, RemoteCreateOutcome, RemoteDeleteOutcome, RemotePruneOutcome,
    RemoteRestoreOutcome, RemoteSnapshotPage, RemoteVerifyOutcome, ScanError, ScanOutcome,
    ScanRules, Scanner, SkipReason, Skipped, SnapshotRepository, SnapshotStoreError,
    workspace_backups_root,
};
use domain::java::{JavaMajor, JavaPackageType, JavaRuntime, JavaVendor};
use domain::server::artifact::{Checksum, JarArtifact};
use domain::server::meta::{InstalledJar, ServerId, ServerMeta, ServerName};
use domain::server::settings::ServerSettings;
pub use domain::server::status::ServerStatus;
use domain::server::version::{ServerVariant, ServerVersion, VersionId};
use domain::server::world::{DataVersion, WorldInfo};
use domain::workspace::{Workspace, WorkspaceId, WorkspaceName};
pub use error::{ErrorCategory, StorageFailure};
pub use mirror::{MemoryRouteStore, SourceProbe, SourceRouteStore};
pub use origin::{
    LOCAL_NAME, MAX_NAME_LEN, Origin, OriginError, RESERVED_NAMES, RemoteName, Sourced,
    WorkspaceSelection,
};
pub use release::{ReleaseAsset, ReleaseManifest, ReleaseSource};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
pub use task::{NoopTaskObserver, TaskEvent, TaskObserver, TaskStage};
use thiserror::Error;
use url::Url;

/// 获取服务端资源时的错误
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum SourceError {
    /// 目标版本不存在
    #[error("version not found: {0}")]
    NotFound(VersionId),
    /// 上游返回非成功状态码
    #[error("unexpected HTTP status: {status}")]
    Status { status: u16 },
    /// 上游明确拒绝了请求并说明了原因（如 Fabric 的
    /// `Unable to find valid version for loader_version`）
    ///
    /// 与 [`Self::Status`] 的区别：这里保留了上游响应体，错误信息可直接展示给
    /// 用户，不必再猜哪里配错了。
    #[error("upstream rejected the request ({status}): {message}")]
    Upstream { status: u16, message: String },
    /// 传输层失败，连接、超时、状态码，通常可重试
    #[error("network error: {0}")]
    Network(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// 响应无法解析，通常不可重试
    #[error("failed to decode upstream response: {0}")]
    Decode(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// 初始化失败
    #[error("failed to initialize source: {0}")]
    Init(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// 调用方给的参数在上游对应不到任何产物
    ///
    /// 与 [`Self::Decode`] 的区别：上游响应是好的，是请求侧选到了一个
    /// **上游不存在的版本串**（例如整合包清单写死了某个 build，而该 build
    /// 不在 Maven 列表里）。改参数即可成功，因此归 [`ErrorCategory::Usage`]；
    /// 报成 `Decode` 会让用户以为下载源坏了，去重试一个永远不会成功的请求。
    ///
    /// 与 [`Self::NotFound`] 的区别：`NotFound` 带的是**请求的**版本标识，
    /// 本变体带的是「请求里那一项在上游查无此物」的说明，通常来自固定版本 /
    /// 固定 build 这类二级选择。
    #[error("no such upstream artifact: {message}")]
    UnknownArtifact {
        /// 说明哪一项在上游不存在，含可选范围
        message: String,
    },
}

impl SourceError {
    #[must_use]
    pub fn retryable(&self) -> bool {
        match self {
            // 400 是请求本身不对（版本号配错），重试同样不会成功
            Self::Status { status } | Self::Upstream { status, .. } => {
                *status == 429 || *status >= 500
            }
            Self::Network(_) => true,
            Self::NotFound(_) | Self::Decode(_) | Self::Init(_) | Self::UnknownArtifact { .. } => {
                false
            }
        }
    }

    /// 失败等级
    ///
    /// 「请求的资源不存在」全归 [`ErrorCategory::NotFound`]，与 [`Self::NotFound`]
    /// 同义：调用方给的是错的 id / 版本，重试同一个请求不会变成成功。
    /// 这里按状态码判而不是按构造点判，是因为上游用哪个码表达「不存在」并不统一
    /// （Modrinth 走 404 且带说明体，Mojang 走 400 且带说明体），漏一个就让
    /// `--modpack <不存在的 id>` 报成后端挂了。
    ///
    /// 其余（5xx、429、传输失败、解码失败）是后端失败：可重试或需运维介入。
    /// 401 / 403 也留在后端失败——下载源不携带用户凭据，它们只能表示源侧配置
    /// 问题，不是调用方的身份问题。
    #[must_use]
    pub fn category(&self) -> ErrorCategory {
        match self {
            Self::NotFound(_) => ErrorCategory::NotFound,
            Self::Status { status } | Self::Upstream { status, .. } => {
                if is_missing_resource(*status) {
                    ErrorCategory::NotFound
                } else {
                    ErrorCategory::Backend
                }
            }
            Self::Network(_) | Self::Decode(_) | Self::Init(_) => ErrorCategory::Backend,
            // 固定版本 / 固定 build 在上游查无此项：改参数即可成功，不是源坏了
            Self::UnknownArtifact { .. } => ErrorCategory::Usage,
        }
    }
}

/// 状态码是否表示「请求的资源不存在」
///
/// 400 单独列出：Mojang 用它表达「这个版本组合不存在」，与 404 同义。
/// 后续新增来源若用别的码表达同一件事，只改这里一处。
const fn is_missing_resource(status: u16) -> bool {
    matches!(status, 400 | 404 | 410)
}

/// 待下载的内容和URL
#[derive(Debug, Clone)]
pub struct ResolvedArtifact {
    pub artifact: JarArtifact,
    pub location: Url,
    /// 版本要求的 Java 大版本（来源自版本详情）
    pub java_major: Option<JavaMajor>,
    /// 下载物的用途：直接就是服务端，还是需要进一步安装
    ///
    /// 大多数来源（原版 / Fabric / Paper）下载得到的就是可运行服务端；
    /// `Forge` / `NeoForge` 下载得到的是**安装器**，必须运行它才会产出服务端。
    /// 由来源声明，service 据此决定下载后是否继续安装。
    pub install: InstallKind,
    /// 安装器的额外位置参数（仅安装器类形态有意义）
    ///
    /// 命令行形态因平台而异：Forge 系是「一个开关 + 目录」，Quilt 是
    /// 「子命令 + MC 版本 + loader 版本」。前者由执行器内置拼装，后者只能由
    /// 来源在解析时给出——只有来源知道自己选中的 loader 版本。空表示没有额外
    /// 位置参数（Forge 系）。
    pub installer_args: Vec<String>,
    /// 安装器产出的启动参数文件所在目录名（仅 [`InstallKind::Installer`] 有意义）
    ///
    /// 平台把启动参数文件放在 `libraries/<group>/<artifact>/{目录名}/` 下，而
    /// `VersionId` 只有 MC 版本（`1.21.1`），目录名却是完整 build 串
    /// （`1.21.1-52.0.1`）。目录名怎么定是平台知识，只有来源知道，因此由来源
    /// 在解析时一并给出，service 直接用它拼路径，不重建平台的版本选择口径。
    pub installer_args_dir: Option<String>,
    /// 安装器运行前需要预置的原版 server.jar（仅安装器类来源有意义）
    ///
    /// `Forge` / `NeoForge` 的安装器运行时会联网下载同一份原版 `server.jar`，而它
    /// 自己只有单连接、无重试，网络抖动会让 TLS 握手超时，把安装器失败报告成
    /// `invalid checksum`。来源在解析安装器时一并解析出原版 jar 的地址、sha1、
    /// 大小与落盘相对路径，service 用自己的多段重试下载器在跑安装器前先预置，
    /// 安装器发现文件已就位就不会再下载。直接可运行的服务端（原版 / `Fabric` /
    /// `Paper`）将它留空。
    pub vanilla_jar: Option<VanillaServerJar>,
}

/// 安装器运行前需要预置的原版 server.jar
///
/// 只有安装器类来源（`Forge` / `NeoForge`）会产出这一项：它们的安装器需要原版 jar
/// 才能装配服务端，但安装器自带的下载路径缺乏重试，是安装失败的高发点（见
/// [`ResolvedArtifact::vanilla_jar`]）。
#[derive(Debug, Clone)]
pub struct VanillaServerJar {
    /// 原版 jar 的下载地址（`Mojang` `piston-data`）
    pub location: Url,
    /// 原版 jar 的 sha1（`Mojang` 版本详情提供，可强校验）
    pub checksum: Checksum,
    /// 原版 jar 的字节数（由下载结果覆盖时仍用于断点续传的期望值）
    pub size: u64,
    /// 相对服务器目录的落盘路径，如
    /// `libraries/net/minecraft/server/1.20.1/server-1.20.1.jar`
    ///
    /// 该路径是安装器查找原版 jar 的固定约定，由来源在解析时给出，service 只
    /// 负责在跑安装器前把文件放到这里。
    pub relative_path: PathBuf,
}

/// 下载物的用途
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum InstallKind {
    /// 下载即可运行的服务端 JAR（原版 / Fabric / Paper）
    #[default]
    Direct,
    /// 下载的是安装器，需运行 `java -jar <installer> --installServer <dir>`
    /// 才能产出服务端目录（`Forge` / `NeoForge`）
    Installer,
    /// 下载的是安装器，但它的命令行是**子命令式**的：
    /// `java -jar <installer> install server <mc> [<loader>] --install-dir=<dir>`
    /// （`Quilt`）
    ///
    /// 与 [`Self::Installer`] 分开是因为两者参数形态不同：Forge 系用单个
    /// `--installServer` 开关，Quilt 用子命令位置参数。共用一种拼法会让
    /// 安装器只打印 help 就退出——产不出服务端，而错误信息又指向别处。
    InstallerSubcommand,
}

impl InstallKind {
    /// 下载物是否需要**先运行安装器**才能得到服务端
    ///
    /// 判定收敛在这里而不是各调用点写 `== InstallKind::Installer`：新增形态时
    /// 漏掉一处相等比较，安装器就会被当成服务端直接保留下来——服务「创建成功」，
    /// 启动时却只打印安装器 help。
    #[must_use]
    pub fn runs_installer(self) -> bool {
        !matches!(self, Self::Direct)
    }
}

/// 服务端 JAR 来源
#[async_trait::async_trait]
pub trait ServerJarSource: Send + Sync {
    /// 该来源服务的变体
    ///
    /// 能力查询的唯一口径：可创建 / 可安装的变体集合 = 已注册来源
    /// `variant()` 的去重结果。未注册的变体入口必须隐藏，显式指定时报错
    /// 并列出可用项，禁止各入口写死变体清单。
    fn variant(&self) -> ServerVariant;
    /// 列出可用版本
    ///
    /// #Errors
    ///
    /// 上游不可达、返回异常状态码或响应无法解析时返回 [`SourceError`]
    async fn versions(&self) -> Result<Vec<ServerVersion>, SourceError>;
    /// 解析某版本的服务器 JAR 下载信息
    ///
    /// 字面量 `latest` / `latest-snapshot` 是保留别名，由来源解析为其声明的
    /// 最新稳定版 / 最新快照。
    ///
    /// # Errors
    ///
    /// 版本不存在返回 [`SourceError::NotFound`]; 其余同上
    async fn artifact(&self, version: &VersionId) -> Result<ResolvedArtifact, SourceError>;
    /// 来源标识（如 `mojang`）；`server version` 的「来源」展示口径
    fn name(&self) -> &'static str;
    /// 同一来源、但把加载器版本固定到 `loader_version` 的实例
    ///
    /// 整合包清单会写死加载器版本（`{"forge":"10.13.4.1614"}`），装出来的核心
    /// 必须是那个版本，否则模组与之不匹配、启动即崩。默认 `None` 表示该变体
    /// 没有「固定加载器版本」的概念（原版 / Paper …）。
    ///
    /// 为什么是来源自己的方法：镜像地址、HTTP 客户端、其它配置都由来源持有，
    /// 由装配层另起一个来源会把注入过的镜像与自定义配置丢掉。固定版本只改
    /// 「选哪个版本」，不该改变「从哪里取」。
    ///
    /// 默认 `None`：没有加载器版本的来源不需要实现。
    fn pinned(&self, loader_version: &str) -> Option<Arc<dyn ServerJarSource>> {
        let _ = loader_version;
        None
    }
}

/// 一次下载请求
#[derive(Debug, Clone)]
pub struct DownloadRequest {
    /// 字节来源地址
    pub location: Url,
    /// 最终保存路径
    pub destination: PathBuf,
    /// 期望的校验和；为 `None` 时跳过校验
    pub expected: Option<Checksum>,
    /// 期望的字节数；`None` 跳过大小检验
    ///
    /// 有可用校验和（[`Self::expected`] 为 `Some`）且匹配时，字节数只作进度与
    /// 分片的参考，不参与正确性判定——校验和是比字节数更强的证明，清单字节数
    /// 过期（写错）不应致命。仅在没有可用校验和时才以字节数兜底对照。
    pub expected_size: Option<u64>,
    /// 同一份字节的其它来源（镜像），按顺序在主地址失败后尝试
    ///
    /// 语义是**同一内容的不同入口**，不是「不同的东西」：校验和与大小对全部
    /// 地址成立，因此切换不会放宽正确性判定。留空即只有主地址。
    ///
    /// 为什么值得带着走：跨境链路上单主机的错误与限速都不是个别现象（实测
    /// 同一 CDN 单连接 0.04–0.11 MiB/s 且波动极大），同一文件换个入口常常
    /// 立刻可用；而镜像与官方分属不同主机时吞吐还能叠加。校验仍是最后一道
    /// 闸门，镜像给出坏字节只会换来 `ChecksumMismatch`，不会污染落盘文件。
    pub mirrors: Vec<Url>,
}

impl DownloadRequest {
    /// 全部候选地址：主地址在前，镜像按序在后
    pub fn candidates(&self) -> impl Iterator<Item = &Url> {
        std::iter::once(&self.location).chain(self.mirrors.iter())
    }
}

/// 下载进度观察者
///
/// 窄接口：下载器只需要字节数。入口级观察者见 [`task::TaskObserver`]，
/// 它把这一层包含为超 trait，可以直接上转后传下来。
pub trait ProgressSink: Send + Sync {
    /// 已传输字节与总量；总量未知时为 `None`
    fn on_progress(&self, _transferred: u64, _total: Option<u64>) {}
}

/// 安装器输出观察者
///
/// 安装器联网拉取 libraries 可达数分钟，期间整段都是在「下载」——只有把它的
/// 输出实时透传出来，用户才知道它在干活而不是卡死。
///
/// 窄接口：执行器只需要一行文本。入口级观察者见 [`task::TaskObserver`]。
pub trait InstallerOutputSink: Send + Sync {
    /// 收到一行安装器输出（已去掉行尾换行）
    fn on_output(&self, _line: &str) {}
}

/// 协作式取消令牌
#[derive(Debug, Clone, Default)]
pub struct CancellationToken {
    flag: Arc<AtomicBool>,
}

impl CancellationToken {
    /// 新建未取消的令牌
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 请求取消
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
    }

    /// 是否已请求取消
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }
}

/// 下载成功的结果
#[derive(Debug, Clone)]
pub struct DownloadedArtifact {
    /// 路径
    pub path: PathBuf,
    /// 实际写入的字节数
    pub size: u64,
}

/// 下载过程中的错误
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum DownloadError {
    /// 来源传输失败
    #[error(transparent)]
    Source(#[from] SourceError),
    /// 本地 IO 失败
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    /// 校验和不匹配
    #[error("checksum mismatch: expected {expected}, got {actual}")]
    ChecksumMismatch { expected: String, actual: String },
    /// 字节数与期望不符
    #[error("size mismatch: expected {expected} bytes, got {actual}")]
    SizeMismatch { expected: u64, actual: u64 },
    /// 不支持的检验算法
    #[error("unsupported checksum algorithm")]
    UnsupportedAlgorithm,
    /// 调用方法请求取消
    #[error("download cancelled")]
    Cancelled,
    /// 超时
    #[error("download timed out")]
    Timeout,
}

impl DownloadError {
    /// 是否可重试
    #[must_use]
    pub fn retryable(&self) -> bool {
        match self {
            Self::Source(err) => err.retryable(),
            Self::Io(_) | Self::Timeout => true,
            Self::ChecksumMismatch { .. }
            | Self::SizeMismatch { .. }
            | Self::UnsupportedAlgorithm
            | Self::Cancelled => false,
        }
    }

    /// 失败等级
    ///
    /// 用户取消单列 [`ErrorCategory::Cancelled`]：入口据此静默退出，脚本据此
    /// 区分「用户放弃」与「下载失败」。
    #[must_use]
    pub fn category(&self) -> ErrorCategory {
        match self {
            Self::Source(err) => err.category(),
            Self::Cancelled => ErrorCategory::Cancelled,
            Self::Io(_)
            | Self::ChecksumMismatch { .. }
            | Self::SizeMismatch { .. }
            | Self::UnsupportedAlgorithm
            | Self::Timeout => ErrorCategory::Backend,
        }
    }
}

/// 按 URL 打开一个可增量读取的响应体
#[async_trait::async_trait]
pub trait ByteSource: Send + Sync {
    /// 打开响应体
    ///
    /// # Errors
    ///
    /// 上游不可达或返回异常状态码时返回 [`SourceError`]
    async fn open(&self, location: &Url) -> Result<Box<dyn ByteReader>, SourceError>;
}

/// 可增量读取的响应体
#[async_trait::async_trait]
pub trait ByteReader: Send {
    /// 读取下一块数据，读到结尾时返回 `Ok(None)`
    ///
    /// # Errors
    ///
    /// 读取过程中传输中断时返回 [`SourceError`]
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, SourceError>;
}

/// 远端对象的元信息
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemoteStat {
    /// 对象总字节数
    pub size: u64,
    /// 是否声明支持按字节范围读取
    pub supports_range: bool,
}

/// 可按字节范围读取的来源
#[async_trait::async_trait]
pub trait RangeSource: Send + Sync {
    /// 读取远端元信息
    ///
    /// # Errors
    ///
    /// 上游不可达、返回异常状态码或缺少必要的响应头时返回 [`SourceError`]
    async fn stat(&self, location: &Url) -> Result<RemoteStat, SourceError>;

    /// 打开闭区间 `start..=end` 的响应体
    ///
    /// 实现要求上游以部分响应返回该区间；上游忽略范围时按 [`SourceError::Status`] 报告，由调用方判定回退
    ///
    /// # Errors
    ///
    /// 上游不可达、未按范围返回或状态码异常时返回 [`SourceError`]
    async fn open_range(
        &self,
        location: &Url,
        range: std::ops::RangeInclusive<u64>,
    ) -> Result<Box<dyn ByteReader>, SourceError>;
}

/// 下载器
#[async_trait::async_trait]
pub trait ArtifactDownloader: Send + Sync {
    /// 执行一次下载
    ///
    /// # Errors
    ///
    /// 传输、IO、校验失败或取消/超时时返回 [`DownloadError`]
    async fn download(
        &self,
        request: &DownloadRequest,
        progress: Option<&dyn ProgressSink>,
        cancel: &CancellationToken,
    ) -> Result<DownloadedArtifact, DownloadError>;

    /// 批量下载：并发执行多个独立文件，进度收敛为整批口径
    ///
    /// 默认实现串行逐个调用 [`Self::download`]（正确但慢）；实现层可以
    /// 覆盖为并发——清单类批量下载（整合包上百个文件）是主要受益方。
    ///
    /// 进度契约（对**所有**实现成立）：
    ///
    /// - `total` 恒为整批声明字节总和（`expected_size` 未知按 0 计；
    ///   全部未知时为 `None`，进度退化为「已传字节」口径）
    /// - `transferred` 严格单调不回退：实现按增量累加，而非透传单文件
    ///   的从零进度
    /// - 结果顺序与入参一致，失败项原地报错、不拖垮整批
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
                if let Some(sink) = progress {
                    sink.on_progress(done, total);
                }
            }
            results.push(outcome);
            if cancel.is_cancelled() {
                break;
            }
        }
        results
    }
}

/// 归档解压失败（工具缺失 / 执行失败），消息自带工具与路径上下文
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{0}")]
pub struct ExtractError(pub String);

/// 运行服务端安装器失败
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum InstallerError {
    /// 无法启动 java（路径不存在、权限不足）
    ///
    /// 带上要启动的 `java`：只说「系统找不到指定的路径」时用户不知道缺的是
    /// Java 还是服务器目录，也无法区分「没装 Java」与「登记的路径已失效」。
    /// 启动原因由 source 链给出，这里不重复拼进消息，避免 `{err:#}` 打印两遍。
    #[error("failed to launch installer: {java}")]
    Spawn {
        /// 尝试启动的 `java` 可执行文件
        java: PathBuf,
        /// 启动失败原因
        #[source]
        source: std::io::Error,
    },
    /// 安装器非零退出（附带上游输出的尾部）
    #[error("installer exited with {code}: {tail}")]
    Failed {
        /// 退出码
        code: i32,
        /// 安装器输出的末尾若干行，供排查
        tail: String,
    },
    /// 安装器报告成功，但预期的产物缺失（如参数文件没生成）
    #[error("installer finished but produced no server in {dir}")]
    NoOutput {
        /// 安装目录
        dir: PathBuf,
    },
    /// 任务被取消，安装器进程已被终止
    #[error("installer was cancelled")]
    Cancelled,
    /// 安装器运行超过允许时长，进程已被终止
    #[error("installer timed out after {secs}s")]
    TimedOut {
        /// 超时秒数
        secs: u64,
    },
}

impl InstallerError {
    /// 失败等级
    ///
    /// 被取消单列 [`ErrorCategory::Cancelled`]：安装器最长跑几分钟，用户按
    /// Ctrl+C 后入口静默退出，脚本凭退出码区分「放弃」与「失败」。
    #[must_use]
    pub fn category(&self) -> ErrorCategory {
        match self {
            Self::Cancelled => ErrorCategory::Cancelled,
            Self::Spawn { .. }
            | Self::Failed { .. }
            | Self::NoOutput { .. }
            | Self::TimedOut { .. } => ErrorCategory::Backend,
        }
    }
}

/// 一次安装器调用的全部输入
///
/// 打包成一个结构体而不是继续加参数：形态（[`InstallKind`]）与位置参数
/// （`extra_args`）是同一件事的两半，分开传容易在某个实现里漏掉一半。
#[derive(Debug)]
pub struct InstallerInvocation<'a> {
    /// 运行安装器的 `java` 可执行文件
    pub java_bin: &'a Path,
    /// 安装器 JAR
    pub installer: &'a Path,
    /// 服务端目录（安装器的工作目录，产物落在这里）
    pub dir: &'a Path,
    /// 安装器命令行形态
    pub kind: InstallKind,
    /// 追加在形态之后的额外位置参数（如 `<mc-version> <loader-version>`）
    pub extra_args: &'a [String],
}

/// 执行服务端安装器
///
/// `Forge` / `NeoForge` 的下载物是安装器而非服务端：必须运行
/// `java -jar <installer> --installServer <dir>` 才会产出可启动的目录。
/// 这是一次外部进程调用，抽象成 port 让 service 保持可测试，远端执行也能接。
///
/// 实现要求：
/// - 在 `dir` 内以它为工作目录运行，产出（`libraries/`、参数文件）落在 `dir`
/// - 返回前确认预期的启动参数文件已生成，否则报 [`InstallerError::NoOutput`]
/// - 运行期间逐行把输出交给 [`InstallerOutputSink`]，让用户在漫长的联网下载
///   阶段看到实时进展，而不是盯着冻结的进度条
/// - **必须响应取消**：安装器联网拉取 libraries 可达数分钟，用户按 Ctrl+C
///   不能只等它跑完。取消时终止子进程并返回 [`InstallerError::Cancelled`]
/// - 必须有上限：超过实现自定的超时同样终止子进程并返回
///   [`InstallerError::TimedOut`]，否则网络卡住会让安装永久挂起
pub trait InstallerRunner: Send + Sync {
    /// 运行安装器，产出服务端目录
    ///
    /// `output` 为 `None` 时丢弃输出（仅保留失败排查用的尾部）
    ///
    /// # Errors
    ///
    /// 启动失败、非零退出、产物缺失、被取消或超时返回 [`InstallerError`]
    fn run_installer(
        &self,
        invocation: &InstallerInvocation<'_>,
        output: Option<&dyn InstallerOutputSink>,
        cancel: &CancellationToken,
    ) -> Result<(), InstallerError>;
}

/// 归档解压能力
///
/// 解压是重活（外部工具链，将来的远端执行同样在此之后），不在 service 内
/// 做；service 只保留编排：临时目录 → 解压 → 校验 → 原子换入。
pub trait ArchiveExtractor: Send + Sync {
    /// 归档是否属于可解压格式
    ///
    /// dmg / msi 等安装包不解压，调用方按目录内容继续处理。
    fn is_extractable(&self, archive: &Path) -> bool;

    /// 把归档内容解到 `dest`；调用方负责临时目录与原子换入
    ///
    /// # Errors
    ///
    /// 工具缺失或解压失败时返回 [`ExtractError`]
    fn extract(&self, archive: &Path, dest: &Path) -> Result<(), ExtractError>;
}

/// 读取世界 / 核心元数据失败
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum InspectError {
    /// 文件无法读取
    #[error("failed to read {path}")]
    Io {
        /// 出错路径
        path: PathBuf,
        /// 底层 IO 错误
        #[source]
        source: std::io::Error,
    },
    /// 文件内容无法解析
    #[error("failed to parse {path}: {message}")]
    Parse {
        /// 出错路径
        path: PathBuf,
        /// 解析失败原因
        message: String,
    },
}

impl InspectError {
    /// 失败等级：读写 / 解析本机文件失败都是后端问题
    #[must_use]
    pub fn category(&self) -> ErrorCategory {
        match self {
            Self::Io { .. } | Self::Parse { .. } => ErrorCategory::Backend,
        }
    }

    /// 构造 IO 失败
    #[must_use]
    pub fn io(path: &Path, source: std::io::Error) -> Self {
        Self::Io {
            path: path.to_path_buf(),
            source,
        }
    }

    /// 构造解析失败
    #[must_use]
    pub fn parse(path: &Path, message: impl Into<String>) -> Self {
        Self::Parse {
            path: path.to_path_buf(),
            message: message.into(),
        }
    }
}

/// 读取世界数据版本与核心数据版本
///
/// 安装核心前用它确认目标版本不会把既有世界降级；读取失败由调用方决定
/// 是否中止，本 trait 只报告「有没有 / 是多少」。
pub trait CoreInspector: Send + Sync {
    /// 读取服务器目录下既有世界的信息；没有世界时返回 `None`
    ///
    /// # Errors
    ///
    /// 世界存在但 `level.dat` 无法读取 / 解析时返回 [`InspectError`]
    fn world_info(&self, server_dir: &Path) -> Result<Option<WorldInfo>, InspectError>;

    /// 读取核心 `version.json` 的 `world_version`；核心没有该字段时返回 `None`
    ///
    /// # Errors
    ///
    /// 文件无法读取或归档 / JSON 无法解析时返回 [`InspectError`]
    fn jar_data_version(&self, jar: &Path) -> Result<Option<DataVersion>, InspectError>;
}

/// 元数据存储错误
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum RepositoryError {
    /// 同名服务或工作目录已存在
    #[error("already exists: {0}")]
    AlreadyExists(String),
    /// 服务或工作目录不存在
    #[error("not found: {0}")]
    NotFound(String),
    /// 记录内容损坏，无法还原为领域对象
    #[error("corrupt repository record: {0}")]
    Corrupt(String),
    /// `rel_dir` 不是单层目录名（绝对路径、`..` 或含分隔符）
    #[error("invalid server directory {rel_dir:?}: must be a single path segment")]
    InvalidRelDir {
        /// 被拒的原始值
        rel_dir: PathBuf,
    },
    /// 底层存储失败
    ///
    /// 原因只走 `#[source]`，不写进 `Display`：两者都写会让整链渲染把它
    /// 打印两遍（`storage error: io: ...: io: ...`）。thiserror 的约定是
    /// `Display` 描述本层、`source` 描述下一层，渲染方按链拼接。
    #[error("storage error")]
    Storage(#[source] Box<dyn StorageFailure>),
}

impl RepositoryError {
    /// 失败等级
    ///
    /// [`Self::Storage`] **委托**给内层：远端仓库把对端的传输失败原样装进
    /// 这一层，未授权（6）与对端不可达（5）的区别只有内层知道。返回 `None`
    /// 或固定 `Backend` 都会让同一种失败在不同子命令下拿到不同退出码。
    #[must_use]
    pub fn category(&self) -> ErrorCategory {
        match self {
            Self::NotFound(_) => ErrorCategory::NotFound,
            Self::AlreadyExists(_) => ErrorCategory::Conflict,
            Self::InvalidRelDir { .. } => ErrorCategory::Usage,
            Self::Corrupt(_) => ErrorCategory::Failure,
            Self::Storage(inner) => inner.category(),
        }
    }
}

/// 服务元数据存储
pub trait ServerRepository: Send + Sync {
    /// 写入新服务
    ///
    /// # Errors
    ///
    /// 名称冲突或同工作目录下 `rel_dir` 冲突返回 [`RepositoryError::AlreadyExists`]；
    /// 底层失败返回 [`RepositoryError::Storage`]
    fn create(&self, meta: &ServerMeta) -> Result<(), RepositoryError>;

    /// 按名称读取
    ///
    /// # Errors
    ///
    /// 不存在返回 [`RepositoryError::NotFound`]
    fn get(&self, name: &ServerName) -> Result<ServerMeta, RepositoryError>;

    /// 列出全部服务，按名称升序
    ///
    /// # Errors
    ///
    /// 底层失败返回 [`RepositoryError::Storage`]
    fn list(&self) -> Result<Vec<ServerMeta>, RepositoryError>;

    /// 回写核心元数据（版本 + jar + 该版本要求的 Java 大版本）并刷新
    /// `updated_at`，返回最新记录
    ///
    /// 安装核心可能换版本，版本、jar 与版本的 Java 要求必须在同一次写入里
    /// 落库，否则会出现「jar 已是新版本、记录仍是旧版本」的不一致。
    ///
    /// # Errors
    ///
    /// 不存在返回 [`RepositoryError::NotFound`]
    fn update_core(
        &self,
        name: &ServerName,
        version: &VersionId,
        jar: &InstalledJar,
        launch: Option<&domain::server::launch::LaunchSpec>,
        required_java_major: Option<JavaMajor>,
        updated_at: i64,
    ) -> Result<ServerMeta, RepositoryError>;

    /// 回写服务属性并刷新 `updated_at`，返回最新记录
    ///
    /// # Errors
    ///
    /// 不存在返回 [`RepositoryError::NotFound`]
    fn update_settings(
        &self,
        name: &ServerName,
        settings: &ServerSettings,
        updated_at: i64,
    ) -> Result<ServerMeta, RepositoryError>;

    /// 按名称注销单个服务器登记（不删磁盘）
    ///
    /// # Errors
    ///
    /// 不存在返回 [`RepositoryError::NotFound`]
    fn remove(&self, name: &ServerName) -> Result<(), RepositoryError>;

    /// 按工作目录删除全部服务器登记（注销工作目录时用）
    ///
    /// # Errors
    ///
    /// 底层失败返回 [`RepositoryError::Storage`]
    fn remove_by_workspace(&self, workspace_id: &WorkspaceId) -> Result<(), RepositoryError>;

    /// 按名称改挂到另一工作目录并更新 `rel_dir`（移动单服）
    ///
    /// # Errors
    ///
    /// 不存在返回 [`RepositoryError::NotFound`]，
    /// 目标冲突返回 [`RepositoryError::AlreadyExists`]
    fn relink(
        &self,
        name: &ServerName,
        workspace_id: &WorkspaceId,
        rel_dir: &Path,
        updated_at: i64,
    ) -> Result<ServerMeta, RepositoryError>;

    /// 列出全部服务并标注来源
    ///
    /// 组合仓库（本地 + 多台远端合成一个列表）覆写本方法给每条打上真实来源；
    /// 单来源实现不必覆写，默认全部标 [`Origin::Local`]。
    ///
    /// # Errors
    ///
    /// 底层失败返回 [`RepositoryError::Storage`]
    fn list_sourced(&self) -> Result<Vec<Sourced<ServerMeta>>, RepositoryError> {
        Ok(self.list()?.into_iter().map(Sourced::local).collect())
    }
}

/// 工作目录注册表存储
pub trait WorkspaceRepository: Send + Sync {
    /// 写入新工作目录
    ///
    /// # Errors
    ///
    /// 名称或路径冲突返回 [`RepositoryError::AlreadyExists`]；
    /// 底层失败返回 [`RepositoryError::Storage`]
    fn create(&self, ws: &Workspace) -> Result<(), RepositoryError>;

    /// 按身份读取
    ///
    /// # Errors
    ///
    /// 不存在返回 [`RepositoryError::NotFound`]
    fn get(&self, id: &WorkspaceId) -> Result<Workspace, RepositoryError>;

    /// 按名称读取
    ///
    /// # Errors
    ///
    /// 不存在返回 [`RepositoryError::NotFound`]
    fn get_by_name(&self, name: &WorkspaceName) -> Result<Workspace, RepositoryError>;

    /// 全部工作目录，按名称升序
    ///
    /// # Errors
    ///
    /// 底层失败返回 [`RepositoryError::Storage`]
    fn list(&self) -> Result<Vec<Workspace>, RepositoryError>;

    /// 本机视角的当前工作区（本地或某个远端）
    ///
    /// 与 [`Self::current`] 的区别：`current` 是单来源仓库里的本地指针；
    /// 本方法允许指向远端，供客户端 `use` 远端工作区后决定缺省落点。
    /// 默认实现把本地 current 当作选择。
    ///
    /// # Errors
    ///
    /// 底层失败返回 [`RepositoryError::Storage`]
    fn current_selection(&self) -> Result<Option<WorkspaceSelection>, RepositoryError> {
        Ok(self.current()?.map(|ws| WorkspaceSelection {
            origin: Origin::Local,
            workspace: ws.id,
        }))
    }

    /// 设置本机视角的当前工作区（本地或某个远端）
    ///
    /// 默认实现只接受本地选择；组合仓库与本地存储覆写它。
    ///
    /// # Errors
    ///
    /// 选择指向本仓库不拥有的来源，或本地记录不存在时返回
    /// [`RepositoryError::NotFound`] / [`RepositoryError::Storage`]
    fn set_current_selection(&self, selection: &WorkspaceSelection) -> Result<(), RepositoryError> {
        if selection.origin.is_local() {
            self.set_current(&selection.workspace)
        } else {
            Err(RepositoryError::Storage(Box::new(std::io::Error::other(
                "this repository cannot persist a remote workspace selection",
            ))))
        }
    }

    /// 本地最近一次被设为当前的工作区
    ///
    /// 当前选择可以指向远端，本方法保留「切到远端之前用的是哪个本地工作区」，
    /// 供远端配对被移除时撤回到本地。单来源仓库没有远端选择，默认返回 `None`。
    ///
    /// # Errors
    ///
    /// 底层失败返回 [`RepositoryError::Storage`]
    fn last_local_selection(&self) -> Result<Option<WorkspaceId>, RepositoryError> {
        Ok(None)
    }

    /// 清空当前选择
    ///
    /// 远端配对被移除、本地又没有可回退的工作区时用它：让后续命令明确报
    /// 「无当前」，而不是留一个指向已消失来源的悬空指针。默认实现是空操作——
    /// 单来源仓库的指针只可能指向本地，不存在指向远端后再悬空的中间态。
    ///
    /// # Errors
    ///
    /// 底层失败返回 [`RepositoryError::Storage`]
    fn clear_current_selection(&self) -> Result<(), RepositoryError> {
        Ok(())
    }

    /// 当前工作区；尚无注册时为 `None`
    ///
    /// # Errors
    ///
    /// 底层失败返回 [`RepositoryError::Storage`]
    fn current(&self) -> Result<Option<Workspace>, RepositoryError>;

    /// 设为当前并清除其他当前标记（原子）
    ///
    /// # Errors
    ///
    /// 不存在返回 [`RepositoryError::NotFound`]
    fn set_current(&self, id: &WorkspaceId) -> Result<(), RepositoryError>;

    /// 注销（不删磁盘）
    ///
    /// # Errors
    ///
    /// 不存在返回 [`RepositoryError::NotFound`]
    fn remove(&self, id: &WorkspaceId) -> Result<(), RepositoryError>;

    /// 移动后改写路径并刷新 `updated_at`
    ///
    /// # Errors
    ///
    /// 不存在返回 [`RepositoryError::NotFound`]
    fn relink_path(
        &self,
        id: &WorkspaceId,
        path: &Path,
        updated_at: i64,
    ) -> Result<(), RepositoryError>;

    /// 列出全部工作目录并标注来源
    ///
    /// 组合仓库覆写本方法标注真实来源；单来源实现默认全部标 [`Origin::Local`]。
    ///
    /// # Errors
    ///
    /// 底层失败返回 [`RepositoryError::Storage`]
    fn list_sourced(&self) -> Result<Vec<Sourced<Workspace>>, RepositoryError> {
        Ok(self.list()?.into_iter().map(Sourced::local).collect())
    }
}

/// Java 发行包查询条件
#[derive(Debug, Clone)]
pub struct JavaPackageRequest {
    /// 目标大版本
    pub major: JavaMajor,
    /// 包类型
    pub package_type: JavaPackageType,
    /// 目标操作系统标识（如 `mac`、`linux`、`windows`）
    pub os: String,
    /// 目标架构标识（如 `aarch64`、`x64`）
    pub arch: String,
}

impl JavaPackageRequest {
    /// 当前平台（OS / 架构）的查询条件
    #[must_use]
    pub fn for_current_platform(major: JavaMajor, package_type: JavaPackageType) -> Self {
        Self {
            major,
            package_type,
            os: current_os().to_owned(),
            arch: current_arch().to_owned(),
        }
    }
}

/// 当前平台的 API 操作系统标识
const fn current_os() -> &'static str {
    if cfg!(target_os = "macos") {
        "mac"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    }
}

/// 当前平台的 API 架构标识
///
/// 取值与上游 API 的写法对齐（`x64` / `aarch64` / `x86` / `arm` …）；provider 侧
/// 还会归一别名再比对，所以这里只需选一个通用写法。
const fn current_arch() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "aarch64"
    } else if cfg!(target_arch = "x86_64") {
        "x64"
    } else if cfg!(target_arch = "x86") {
        "x86"
    } else if cfg!(target_arch = "arm") {
        "arm"
    } else if cfg!(target_arch = "riscv64") {
        "riscv64"
    } else if cfg!(target_arch = "powerpc64") {
        "ppc64le"
    } else if cfg!(target_arch = "s390x") {
        "s390x"
    } else {
        "unknown"
    }
}

/// 远端一个可下载的 Java 发行包
#[derive(Debug, Clone)]
pub struct JavaPackage {
    /// 源内唯一标识
    pub id: String,
    pub vendor: JavaVendor,
    pub major: JavaMajor,
    /// 完整版本串
    pub version: String,
    pub package_type: JavaPackageType,
    /// 上游在列表阶段声明的归档校验和；`None` 表示源未提供
    ///
    /// 放在包里而不是只在 [`ResolvedJava`] 上：Adoptium / Azul 的下载地址就是
    /// `id`，解析阶段不再回查，只有列表响应带哈希。丢了它就只能无校验下载。
    pub expected_checksum: Option<Checksum>,
}

/// 解析后的可下载二进制
#[derive(Debug, Clone)]
pub struct ResolvedJava {
    pub package: JavaPackage,
    pub location: Url,
    /// 期望字节数；`None` 跳过校验
    pub expected_size: Option<u64>,
    /// 期望归档校验和；`None` 跳过校验
    pub expected_checksum: Option<Checksum>,
}

/// Java 发行包来源
#[async_trait::async_trait]
pub trait JavaReleaseSource: Send + Sync {
    /// 来源名（用于日志与错误聚合）
    fn name(&self) -> &'static str;

    /// 列出符合条件的发行包，按版本降序
    ///
    /// # Errors
    ///
    /// 上游不可达、状态码异常或响应无法解析时返回 [`SourceError`]
    async fn list_packages(
        &self,
        request: &JavaPackageRequest,
    ) -> Result<Vec<JavaPackage>, SourceError>;

    /// 解析某包的下载地址
    ///
    /// # Errors
    ///
    /// 包不存在返回 [`SourceError::NotFound`]；其余同上
    async fn resolve_binary(&self, package: &JavaPackage) -> Result<ResolvedJava, SourceError>;
}

/// Java 发行包聚合注册表：多源按优先级故障切换（service 只依赖这个聚合端口）
#[async_trait::async_trait]
pub trait JavaSourceRegistryPort: Send + Sync {
    /// 源名列表（当前优先级）
    fn source_names(&self) -> Vec<&'static str>;

    /// 并发探测各源元数据端点，返回按延迟升序重排后的注册表
    ///
    /// 探测失败的源被剔除；幂等，未探测到任何源时返回空注册表
    async fn ranked(&self) -> Arc<dyn JavaSourceRegistryPort>;

    /// 按优先级列出可用包；单源失败切换下一个，全部失败聚合错误
    ///
    /// # Errors
    ///
    /// 所有源均失败时返回最后一个 [`SourceError`]
    async fn list_packages(
        &self,
        request: &JavaPackageRequest,
    ) -> Result<Vec<JavaPackage>, SourceError>;

    /// 解析下载地址；单源失败切换下一个
    ///
    /// # Errors
    ///
    /// 所有源均失败时返回最后一个 [`SourceError`]
    async fn resolve_binary(&self, package: &JavaPackage) -> Result<ResolvedJava, SourceError>;
}

/// 本机 Java 扫描结果
#[derive(Debug, Clone)]
pub struct ScannedJava {
    pub path: PathBuf,
    pub major: JavaMajor,
    pub version: String,
    pub vendor: JavaVendor,
}

/// 本机 Java 扫描器
pub trait JavaScanner: Send + Sync {
    /// 扫描本机已安装的 Java，每个候选项通过 `on_found` 回调逐个上报
    ///
    /// 契约：同一 JVM home 只上报一次（unix 上实现须先把候选路径归一到真实
    /// 路径再去重）；service 侧不再重复去重。
    ///
    /// 语义是 best-effort：单项候选探测失败只跳过该候选（`java -version`
    /// 退出非零的损坏安装不登记），不中断整体扫描，因此正常情况下总是 `Ok(())`。
    ///
    /// # Errors
    ///
    /// 实现自身的致命错误（平台命令整体不可用等）
    fn scan(
        &self,
        on_found: &mut dyn FnMut(ScannedJava),
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>>;
}

/// Java 运行时注册表
pub trait JavaRuntimeRepository: Send + Sync {
    /// 写入或覆盖一条运行时记录（按 path 去重）
    ///
    /// # Errors
    ///
    /// 底层失败返回 [`RepositoryError::Storage`]
    fn upsert(&self, runtime: &JavaRuntime) -> Result<(), RepositoryError>;

    /// 全部运行时，按 major 降序、path 升序
    ///
    /// # Errors
    ///
    /// 底层失败返回 [`RepositoryError::Storage`]
    fn list(&self) -> Result<Vec<JavaRuntime>, RepositoryError>;

    /// 按路径读取
    ///
    /// # Errors
    ///
    /// 不存在返回 [`RepositoryError::NotFound`]
    fn get_by_path(&self, path: &Path) -> Result<JavaRuntime, RepositoryError>;

    /// 删除一条记录
    ///
    /// # Errors
    ///
    /// 不存在返回 [`RepositoryError::NotFound`]
    fn remove(&self, path: &Path) -> Result<(), RepositoryError>;

    /// 扫描状态：已扫描过则返回 `Some(unix秒)`
    ///
    /// # Errors
    ///
    /// 底层失败返回 [`RepositoryError::Storage`]
    fn scan_state(&self) -> Result<Option<i64>, RepositoryError>;

    /// 标记已扫描（幂等覆盖时间戳）
    ///
    /// # Errors
    ///
    /// 底层失败返回 [`RepositoryError::Storage`]
    fn mark_scanned(&self, at: i64) -> Result<(), RepositoryError>;

    /// 列出全部运行时并标注来源
    ///
    /// 组合仓库覆写本方法标注真实来源；单来源实现默认全部标 [`Origin::Local`]。
    ///
    /// # Errors
    ///
    /// 底层失败返回 [`RepositoryError::Storage`]
    fn list_sourced(&self) -> Result<Vec<Sourced<JavaRuntime>>, RepositoryError> {
        Ok(self.list()?.into_iter().map(Sourced::local).collect())
    }
}

/// 定位一台服务器：身份键 + 可选本地目录
///
/// 远端实现只认 [`id`](Self::id)——路径是客户端概念，跨机器无意义；本地实现
/// 需要 [`dir`](Self::dir) 省去再查一次注册表。把两者收进同一个结构，避免
/// 「本地用路径、远端用 id」把 trait 签名撕成两套。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerRef<'a> {
    /// 服务器稳定身份（跨机器唯一）
    pub id: &'a ServerId,
    /// 服务器目录；远端实现忽略
    pub dir: Option<&'a Path>,
}

impl<'a> ServerRef<'a> {
    /// 本地实现用：身份 + 已解析的目录
    #[must_use]
    pub fn local(id: &'a ServerId, dir: &'a Path) -> Self {
        Self { id, dir: Some(dir) }
    }

    /// 远端实现用：只有身份，目录由对端自行解析
    #[must_use]
    pub fn remote(id: &'a ServerId) -> Self {
        Self { id, dir: None }
    }

    /// 取目录；只有本地实现该调用它
    ///
    /// # Errors
    ///
    /// 构造时未带目录（远端场景）返回 [`SupervisorError::Unreachable`]
    pub fn dir(&self) -> Result<&'a Path, SupervisorError> {
        self.dir.ok_or_else(|| {
            SupervisorError::Unreachable(
                "server dir is required by the local supervisor".to_owned(),
            )
        })
    }
}

/// supervisor 启动请求
///
/// 字段分两类，实现层按自己那一类取值：
///
/// - **可移植的意图**：`server_id` / `launch` / `ram_mib`。远端实现只认这三个，
///   路径一律由对端按自身规则解析——客户端给的路径不跨机器传递，避免「客户端
///   指定远端路径」变成任意路径执行。
/// - **本地执行细节**：`server_dir` / `java_bin` / `supervisor_exe` /
///   `supervisor_args`。只有本地实现用；远端实现忽略它们。
#[derive(Debug, Clone)]
pub struct SupervisorStartRequest {
    /// 目标服务器身份（远端实现据此定位；本地实现用 `server_dir`）
    pub server_id: ServerId,
    /// 服务器目录：运行期文件（`run/` / `console.log`）都落在其下
    pub server_dir: PathBuf,
    /// `java` 可执行文件
    pub java_bin: PathBuf,
    /// 服务端启动方式（相对服务器目录）：单 JAR 或参数文件串
    pub launch: domain::server::launch::LaunchSpec,
    /// 堆内存上限；`None` 用 JVM 默认
    pub ram_mib: Option<u32>,
    /// 用于再拉起 supervisor 的可执行文件（`mcsup` 本体）
    pub supervisor_exe: PathBuf,
    /// 传给 supervisor 可执行文件的**前置子命令**（如 `["__supervise"]`）
    ///
    /// 由入口决定：`runtime` 只负责「用什么可执行文件 + 前置参数」，不假设
    /// 它内部有哪些子命令，从而不反向感知 CLI 的入口约定。
    pub supervisor_args: Vec<std::ffi::OsString>,
    /// 同意 EULA（缺失 / `false` 时由执行位置写入）
    ///
    /// 本地 supervisor 不用它（EULA 在 `service::start` 里就已写入）；
    /// 远端实现要把它带上——远端没有本机的 `service::start` 前置流程，
    /// EULA 确认必须随请求过线。
    pub accept_eula: bool,
}

impl SupervisorStartRequest {
    /// 服务器目录
    #[must_use]
    pub fn server_dir(&self) -> &Path {
        &self.server_dir
    }
}

/// 一次运行的实时视图
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupervisorStatus {
    /// 领域状态机口径
    pub status: ServerStatus,
    /// 服务端进程 PID（`Starting` 起即存在）
    pub pid: Option<u32>,
    /// 从拉起到现在的运行时长
    pub uptime: Option<std::time::Duration>,
    /// 退出码（进程已退出时）
    pub exit_code: Option<i32>,
}

/// supervisor 拉起结果
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupervisorStartOutcome {
    /// supervisor 进程 PID
    pub supervisor_pid: u32,
}

/// 停机规格
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopSpec {
    /// 优雅停机宽限时长
    pub grace: std::time::Duration,
    /// 宽限到期后是否强杀
    pub force: bool,
}

impl StopSpec {
    /// 默认宽限 30 秒，不强杀
    #[must_use]
    pub fn default_grace() -> Self {
        Self {
            grace: std::time::Duration::from_secs(30),
            force: false,
        }
    }
}

/// 停机结果
///
/// 刻意不加 `#[non_exhaustive]`：每个变体都在线上词表、停机等待循环与入口
/// 退出码各有一处映射，新增变体必须让这些位置重新审视。静默兜底会把「未知
/// 结果」报成成功或超时，用户据此判断服务器是否已停。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopOutcome {
    /// 宽限内正常退出
    Stopped {
        /// 请求停机到退出的耗时
        elapsed: std::time::Duration,
    },
    /// 本来就没在跑（幂等）
    AlreadyStopped,
    /// 宽限到期仍在运行（未加 `force` 时不会强杀）
    TimedOut {
        /// 已等待的时长
        waited: std::time::Duration,
    },
}

/// 远端失败种类：协议 `Response::Error` 的 `kind` 的类型化视图
///
/// 线上仍然是字符串——种类词表属于协议，对端可能是更新的版本。因此未知
/// 种类进 [`Self::Other`] 原样保留，不降级成「未知错误」后丢掉排障信息。
/// 判定方（`service`）按变体匹配，词表拼错不再是运行时问题。
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum RemoteFailureKind {
    /// 服务器没在运行（幂等停机 / 附加已退出）
    NotRunning,
    /// 目标不存在
    NotFound,
    /// 名称冲突
    AlreadyExists,
    /// 状态冲突（如服务器在运行）
    Busy,
    /// 参数非法
    Invalid,
    /// 未认证 / token 失效 / 权限不足
    Unauthorized,
    /// 协议 / 版本不匹配
    Protocol,
    /// 连接不可达（装配错误：有远端条目却没有连接）
    Unreachable,
    /// 对端 IO / 存储失败
    Io,
    /// 通用失败：确实出错，但没有更具体的分类
    Failure,
    /// 用户取消
    Cancelled,
    /// 未登记的种类（保留原文，只用于排障）
    Other(String),
}

impl RemoteFailureKind {
    /// 线上字符串 → 种类
    ///
    /// 词表与 `protocol::remote::ErrorKind` 的常量一一对应。映射只能写在这一侧：
    /// `protocol` 依赖本 crate，反向引用会成环。
    #[must_use]
    pub fn from_wire(raw: &str) -> Self {
        match raw {
            "not_running" => Self::NotRunning,
            "not_found" => Self::NotFound,
            "already_exists" => Self::AlreadyExists,
            "busy" => Self::Busy,
            "invalid" => Self::Invalid,
            "unauthorized" => Self::Unauthorized,
            "protocol" => Self::Protocol,
            "unreachable" => Self::Unreachable,
            "io" => Self::Io,
            "failure" => Self::Failure,
            "cancelled" => Self::Cancelled,
            other => Self::Other(other.to_owned()),
        }
    }

    /// 种类 → 线上字符串（未知种类原样回写，保证往返无损）
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::NotRunning => "not_running",
            Self::NotFound => "not_found",
            Self::AlreadyExists => "already_exists",
            Self::Busy => "busy",
            Self::Invalid => "invalid",
            Self::Unauthorized => "unauthorized",
            Self::Protocol => "protocol",
            Self::Unreachable => "unreachable",
            Self::Io => "io",
            Self::Failure => "failure",
            Self::Cancelled => "cancelled",
            Self::Other(raw) => raw,
        }
    }

    /// 失败等级
    ///
    /// 线上错误种类是**跨机器的**词汇表，判定必须落在这里一次，让本地与远端
    /// 两条路径对同一种拒绝给出同一个等级。
    #[must_use]
    pub fn category(&self) -> ErrorCategory {
        match self {
            Self::NotFound => ErrorCategory::NotFound,
            Self::AlreadyExists | Self::Busy => ErrorCategory::Conflict,
            Self::Invalid => ErrorCategory::Usage,
            Self::Unauthorized => ErrorCategory::Unauthorized,
            Self::Failure => ErrorCategory::Failure,
            Self::Cancelled => ErrorCategory::Cancelled,
            Self::NotRunning | Self::Protocol | Self::Unreachable | Self::Io | Self::Other(_) => {
                ErrorCategory::Backend
            }
        }
    }
}

impl std::fmt::Display for RemoteFailureKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// supervisor 交互失败
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum SupervisorError {
    /// 服务器已在运行（状态冲突）
    #[error("server is already running")]
    AlreadyRunning,
    /// 拉起 supervisor 进程失败
    #[error("failed to spawn supervisor: {0}")]
    Spawn(#[source] std::io::Error),
    /// 连接 / 读写失败（调用方预期 supervisor 存在的场景）
    #[error("supervisor unreachable: {0}")]
    Unreachable(String),
    /// 协议帧错误或版本不匹配
    #[error("supervisor protocol error: {0}")]
    Protocol(String),
    /// 远端（supervisor 侧）返回的业务错误
    #[error("{kind}: {message}")]
    Remote {
        /// 类型化的失败种类
        kind: RemoteFailureKind,
        /// 人类可读消息（只用于日志与调试）
        message: String,
    },
    /// 本地 IO 失败
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl SupervisorError {
    /// 失败等级
    ///
    /// 对端业务拒绝按 [`RemoteFailureKind`] 判级：同一个 `Remote` 变体里，
    /// 「token 失效」和「对端崩了」对脚本的含义完全不同，不能压成同一类。
    #[must_use]
    pub fn category(&self) -> ErrorCategory {
        match self {
            Self::AlreadyRunning => ErrorCategory::Conflict,
            Self::Remote { kind, .. } => kind.category(),
            Self::Spawn(_) | Self::Unreachable(_) | Self::Protocol(_) | Self::Io(_) => {
                ErrorCategory::Backend
            }
        }
    }
}

/// 服务器 supervisor：拉起 / 停机 / 查询 / 控制台注入
///
/// 回答「这个服务器现在跑没跑、怎么让它停下来」。Local 由 `runtime` 实现
/// （本地进程 + IPC），Remote 经 transport 代理同一 trait——业务判定仍在
/// `domain` / `service`，实现层只回答「在哪里执行」。
///
/// 方法一律按 [`ServerRef`]（身份键）寻址，不按路径：路径是本地概念，远端
/// 实现拿不到、也不该采信客户端给的路径。本地实现用 `ServerRef::dir()` 取
/// 已解析的目录，远端实现用 `ServerRef::id` 拼请求。
pub trait SupervisorPort: Send + Sync {
    /// 拉起 supervisor（已运行时拒绝重复启动）
    ///
    /// # Errors
    ///
    /// 已在运行返回 [`SupervisorError::AlreadyRunning`]；拉起或握手失败返回
    /// 其余错误
    fn start(
        &self,
        request: SupervisorStartRequest,
    ) -> Result<SupervisorStartOutcome, SupervisorError>;

    /// 请求停机：先优雅停机，宽限到期且 `force` 时强杀
    ///
    /// # Errors
    ///
    /// supervisor 无响应或协议失败时返回错误
    fn stop(&self, server: &ServerRef<'_>, spec: StopSpec) -> Result<StopOutcome, SupervisorError>;

    /// 实时状态；`Ok(None)` 表示没有 supervisor（未运行）
    ///
    /// # Errors
    ///
    /// 协议失败时返回错误（连接失败按「不在」处理）
    fn status(&self, server: &ServerRef<'_>) -> Result<Option<SupervisorStatus>, SupervisorError>;

    /// 批量实时状态：一次往返取多台
    ///
    /// 默认实现逐台调用 [`Self::status`]，对本地实现是零成本；远端实现应覆写
    /// 成**一次** RPC，避免列表页 N+1 串行往返。返回顺序与入参一致。
    ///
    /// # Errors
    ///
    /// 仅当整批都无法完成时返回错误；单台失败记在该位置的 `Err` 里，
    /// 不拖死整批——列表页要把失败的那台渲染成 `unknown` 而不是整体报错。
    fn status_many(
        &self,
        servers: &[ServerRef<'_>],
    ) -> Vec<Result<Option<SupervisorStatus>, SupervisorError>> {
        servers.iter().map(|server| self.status(server)).collect()
    }

    /// 向服务端 stdin 注入一行
    ///
    /// # Errors
    ///
    /// 未运行返回 [`SupervisorError::Unreachable`]；其余同上
    fn send_line(&self, server: &ServerRef<'_>, line: &str) -> Result<(), SupervisorError>;

    /// 通知空载（进程已退出）的 supervisor 尽快退出
    ///
    /// # Errors
    ///
    /// 协议失败时返回错误
    fn shutdown(&self, server: &ServerRef<'_>) -> Result<(), SupervisorError>;

    /// 读服务端控制台日志末尾若干行
    ///
    /// 本地 supervisor 不经手日志（`service` 直接读 `console.log`），默认
    /// 实现拒绝；远端实现覆盖它，把请求转成一次 `LogsTail` RPC。
    ///
    /// # Errors
    ///
    /// 远端不可达或对端读取失败时返回 [`SupervisorError::Remote`]
    fn logs_tail(
        &self,
        _server: &ServerRef<'_>,
        _lines: usize,
    ) -> Result<Vec<String>, SupervisorError> {
        Err(SupervisorError::Unreachable(
            "logs tail is not supported by this supervisor".to_owned(),
        ))
    }
}

/// 领域事件出口：`service` 在关键节点发布事实，消费者（CLI / API / MCP /
/// Audit / Notification / Scheduler）订阅
///
/// 实现约定：`emit` 必须**不阻塞、不失败**到影响调用方业务——事件是旁路，
/// 不能让「通知发不出去」导致备份或启动失败。默认实现丢弃全部事件。
pub trait EventSink: Send + Sync {
    /// 发布一条领域事件
    fn publish(&self, event: domain::server::event::DomainEvent);
}

/// 丢弃全部事件的默认出口
///
/// 没有订阅者时用它占位，避免 `Option<Arc<dyn EventSink>>` 到处判断。
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopEventSink;

impl EventSink for NoopEventSink {
    fn publish(&self, _event: domain::server::event::DomainEvent) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Storage` 的 `Display` 不内嵌内层文本
    ///
    /// 回归：写成 `storage error: {0}` 又标 `#[source]` 时，任何按错误链
    /// 渲染的地方（CLI 的 `{err:#}`、远端的失败帧）都会把原因打印两遍，
    /// 得到 `storage error: io: ...: io: ...`。
    #[test]
    fn storage_display_does_not_embed_source() {
        let inner = std::io::Error::other("disk on fire");
        let err = RepositoryError::Storage(Box::new(inner));
        assert_eq!(err.to_string(), "storage error");
        assert_eq!(
            std::error::Error::source(&err)
                .map(ToString::to_string)
                .as_deref(),
            Some("disk on fire")
        );
    }

    #[test]
    fn retry_classification_is_by_error_kind() {
        let net: Box<dyn std::error::Error + Send + Sync> = Box::new(std::io::Error::other("boom"));
        assert!(SourceError::Network(net).retryable());
        assert!(SourceError::Status { status: 503 }.retryable());
        assert!(SourceError::Status { status: 429 }.retryable());
        assert!(!SourceError::Status { status: 404 }.retryable());
        assert!(!SourceError::NotFound(VersionId::new("1.21.1")).retryable());
    }

    /// 上游拒绝时按状态码判定：400 是参数错（重试无用），5xx / 429 可重试
    #[test]
    fn upstream_rejection_retryability_follows_status() {
        let bad_request = SourceError::Upstream {
            status: 400,
            message: "Unable to find valid version for loader_version".to_owned(),
        };
        assert!(!bad_request.retryable());
        assert!(bad_request.to_string().contains("400"), "{bad_request}");
        assert!(
            bad_request
                .to_string()
                .contains("Unable to find valid version"),
            "上游原文必须保留: {bad_request}"
        );
        assert!(
            SourceError::Upstream {
                status: 503,
                message: String::new()
            }
            .retryable()
        );
        assert!(
            SourceError::Upstream {
                status: 429,
                message: String::new()
            }
            .retryable()
        );
    }
}
