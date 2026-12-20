mod atomic;
mod backup;
mod content;
mod disabled;
mod doctor;
mod download_source;
mod fs;
mod fs_error;
mod fs_probe;
mod java;
mod lifecycle;
mod mod_;
mod mod_cache;
mod mod_inspect;
mod modpack;
mod modpack_manifest;
mod origin;
mod platform_config;
mod platform_doctor;
mod plugin;
mod plugin_bindings;
mod props;
mod registry;
mod self_update;
mod settings;
mod trash;
mod workspace;

/// `workspace doctor` 的检查项标识清单（`--only` 校验与帮助文案共用）
pub const KNOWN_KINDS: &[&str] = CheckKind::KNOWN_KINDS;
pub use backup::{
    BackupError, BackupErrorKind, BackupService, CreateOptions, CreateOutcome,
    DEFAULT_FLUSH_WAIT_MS, DeleteOutcome, MAX_LABEL_LEN, PruneOutcome, RestoreOutcome,
    SnapshotPage, VerifyOutcome,
};
pub use content::{
    ContentError, ContentInstall, ContentService, InstallOptions, existing_matches, request_for,
};
pub use disabled::DISABLED_DIR;
pub use doctor::{CheckKind, DoctorError, DoctorService, Finding, Report, Severity};
use domain::server::download::DownloadStatus;
use domain::server::error::InvalidTransition;
use domain::server::version::VersionId;
/// 下载源路由：选源、复用、失败重选
pub use download_source::{Route, RoutingDownloader, SourceRouter};
pub use fs_error::FsError;
pub use java::{
    InstallOutcome, JavaError, JavaService, RemoteJavaPackage, ScanOutcome, UninstallOutcome,
};
pub use lifecycle::{
    BusyOp, DEFAULT_RAM_MIB, LifecycleError, LifecycleErrorKind, LogWatch, ServerLifecycleService,
    StartOptions, StatusReport,
};
pub use mod_::{
    ApplyOptions, FixInstall, FixJava, FixRefused, FixRemove, InstallPlan, InstallSpec,
    ListOptions, ModDisabled, ModEnabled, ModEntry, ModError, ModFixApplied, ModFixPlan,
    ModInstalled, ModList, ModRemoved, ModService, ModUninstalled, STAGING_DIR, TRASH_DIR,
    UpdateApplied, UpdateChange, UpdateItem, UpdatePlan, server_target,
};
pub use mod_cache::ModInspectionCache;
pub use mod_inspect::{
    ModAudit, ModBlocked, ModBlocker, ModInspectService, ModInspectServiceError, ModReport,
    collect_jars,
};
pub use modpack::{
    ModpackApplied, ModpackError, ModpackInstallOptions, ModpackInstalled, ModpackPrepared,
    ModpackService, WithdrawnRescue, is_modpack_variant, loader_pin, variant_for_loader,
};
pub use modpack_manifest::{
    MANIFEST_DIR, MANIFEST_FILE, MANIFEST_FORMAT, ModpackManifestSnapshot, SnapshotFile,
    SnapshotLoader, SnapshotSkipped,
};
pub use origin::{OriginFilter, ResolveError, Selector, resolve_index};
pub use platform_config::{
    Config, ConfigDocumentError, ConfigKey, ConfigValueError, ConfigValueErrorKind,
    DEFAULT_DOWNLOAD_CONCURRENCY, DEFAULT_DOWNLOAD_INFLIGHT, FEATURE_HEADER,
    MAX_DOWNLOAD_CONCURRENCY, MAX_DOWNLOAD_INFLIGHT, RemoteRecord, RemoteVia, lexical_normalize,
};
pub use platform_doctor::{PlatformCheck, PlatformDoctor, PlatformFinding, PlatformReport};
pub use plugin::{
    FetchedPluginArtifact, HostApiDeps, HostApiImpl, InstallOutcome as PluginInstallOutcome,
    PluginError, PluginService, RemoveData, StartOutcome, UnavailableBackup, UnavailableContent,
    UnavailableFiles, UnavailableJava, UnavailableLifecycle,
};
pub use plugin_bindings::{PluginBinding, PluginBindings};
/// Java 源聚合端口（定义在 `port`，此处转出便于既有调用方）
pub use port::JavaSourceRegistryPort;
use port::{
    ArtifactDownloader, CancellationToken, DownloadRequest, DownloadedArtifact, ProgressSink,
    ServerJarSource,
};
/// 来源类型定义在 `port`（组合仓库要用），此处转出便于既有调用方
pub use port::{LOCAL_NAME, MAX_NAME_LEN, Origin, OriginError, RESERVED_NAMES, RemoteName};
/// 任务观察者（阶段 / 进度 / 输出）定义在 `port`，本地与远端入口共用同一份
pub use port::{NoopTaskObserver, TaskEvent, TaskObserver, TaskStage};
pub use props::{PropsError, PropsReport, ServerPropsService};
/// 服务器注销的结果（与工作目录的 [`RemoveOutcome`] 同名，用别名区分）
pub use registry::RemoveOutcome as ServerRemoveOutcome;
pub use registry::{
    InstallJarError, InstallJarErrorKind, InstalledServerJar, RegisteredServer, ServerRegistry,
    ServerRegistryError, ServerRegistryErrorKind,
};
pub use self_update::{SelfUpdateError, SelfUpdateService, UpdateOutcome};
pub use settings::{ServerSettingsService, SettingChange, SettingsError, SettingsErrorKind};
use std::path::PathBuf;
use std::sync::Arc;
use thiserror::Error;
pub use workspace::{
    DetachOutcome, InitOutcome, MARKER_FILE, NOISE_ENTRIES, RemoveOutcome, WorkspaceError,
    WorkspaceErrorKind, WorkspaceService, absolute_path, resolve_selector,
};

/// 安装任务失败
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum InstallError {
    /// 来源解析或上游访问失败
    #[error(transparent)]
    Source(#[from] port::SourceError),
    /// 下载或校验失败
    #[error(transparent)]
    Download(#[from] port::DownloadError),
    /// 状态机流转出错
    #[error(transparent)]
    Status(#[from] InvalidTransition),
    /// 安装器执行失败（`Forge` / `NeoForge`）
    #[error(transparent)]
    Installer(#[from] port::InstallerError),
    /// 安装了新核心，但无法确定其启动方式或参数文件不全
    #[error("installed server layout is incomplete: {0}")]
    Layout(String),
    /// 该来源要先运行安装器，但本机没有可用的 Java 运行时
    #[error(
        "installing this server requires Java to run the installer, \
         but no Java runtime was found; install one with `mcsup java install`"
    )]
    NoJavaForInstaller,
}

impl InstallError {
    /// 失败等级
    ///
    /// 包装变体一律**委托**：`Source` / `Download` / `Installer` 各自知道自己是
    /// 未找到、取消还是后端失败，本层再判一次就必然出现两套口径。
    #[must_use]
    pub fn category(&self) -> port::ErrorCategory {
        match self {
            Self::Source(err) => err.category(),
            Self::Download(err) => err.category(),
            Self::Installer(err) => err.category(),
            // 状态机流转失败：目标状态与当前状态矛盾，处理状态后可重试
            Self::Status(_) => port::ErrorCategory::Conflict,
            // 本机没有可用 Java：与 `LifecycleError::NoJava` 同一种「资源不存在」，
            // 两处必须同码，否则「装不上」与「起不来」对脚本是两种结论
            Self::NoJavaForInstaller => port::ErrorCategory::NotFound,
            // 安装器产出的目录缺启动要素：既不是缺资源也不是后端不可用，
            // 是「装出来的东西不对」，归通用失败
            Self::Layout(_) => port::ErrorCategory::Failure,
        }
    }
}

/// 安装成功的结果
#[derive(Debug, Clone)]
pub struct InstalledDownload {
    /// 最终状态
    pub status: DownloadStatus,
    /// 最终信息
    pub artifact: DownloadedArtifact,
    /// 来源声明的校验和（下载时已按它校验）
    pub checksum: domain::server::artifact::Checksum,
    /// 该版本要求的 Java 大版本（版本详情 `javaVersion.majorVersion`）
    pub java_major: Option<domain::java::JavaMajor>,
    /// 下载物是否为安装器（决定下载后是否运行它、以及最终启动方式）
    pub install: port::InstallKind,
    /// 安装器产物的版本目录名（`Forge` 的完整 build 串）；非安装器来源恒为 `None`
    pub build: Option<String>,
}

/// 安装器执行所需的运行环境
///
/// 由调用方（持有 `JavaService` 的 service 层）解析好 `java_bin` 后传入；
/// `ServerInstaller` 自身不查 Java，保持「来源 + 下载 + 安装」的单一职责。
#[derive(Clone)]
pub struct InstallerContext {
    /// 运行安装器的 `java` 可执行文件
    pub java_bin: PathBuf,
    /// 安装器执行器
    pub runner: Arc<dyn port::InstallerRunner>,
}

impl std::fmt::Debug for InstallerContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InstallerContext")
            .field("java_bin", &self.java_bin)
            .finish_non_exhaustive()
    }
}

/// 服务端安装编排
pub struct ServerInstaller {
    source: Arc<dyn ServerJarSource>,
    downloader: Arc<dyn ArtifactDownloader>,
}

impl std::fmt::Debug for ServerInstaller {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerInstaller").finish_non_exhaustive()
    }
}

impl ServerInstaller {
    /// 组合来源与下载器
    #[must_use]
    pub fn new(source: Arc<dyn ServerJarSource>, downloader: Arc<dyn ArtifactDownloader>) -> Self {
        Self { source, downloader }
    }

    /// 解析选中版本并下载
    ///
    /// 直接可运行的服务端（原版 / Fabric / Paper）下到 `destination` 即结束；
    /// 安装器（Forge / NeoForge）先下到 `destination`，再由 `installer`
    /// 就地安装成服务端目录。`installer` 仅在需要时读取：来源声明为
    /// [`port::InstallKind::Direct`] 时传 `None` 即可。
    ///
    /// `observer` 是入口级唯一观察者：阶段、字节进度与安装器输出都从它出去。
    /// 安装器要联网拉 libraries（可达数分钟），没有输出透传时用户只看到冻结的
    /// 进度条。
    ///
    /// # Errors
    ///
    /// 版本不存在、来源不可达、下载/校验失败、安装器执行失败或任务被取消时
    /// 返回 [`InstallError`]
    pub async fn install(
        &self,
        version: &VersionId,
        destination: PathBuf,
        installer: Option<&InstallerContext>,
        observer: Option<&dyn TaskObserver>,
        cancel: &CancellationToken,
    ) -> Result<InstalledDownload, InstallError> {
        let mut status = DownloadStatus::Pending.transition(DownloadStatus::Downloading)?;
        let resolved = self.source.artifact(version).await?;
        let checksum = resolved.artifact.checksum.clone();
        let java_major = resolved.java_major;
        let install = resolved.install;
        // 安装器产出的启动参数文件在 `libraries/.../{build}/` 下，目录名是平台
        // 自己的版本串（Forge 为 `26.3-66.1.0`），与 `VersionId`（`26.3`）不同；
        // 由来源在解析时给出，这里只负责往下传。
        let build = resolved.installer_args_dir;
        let notify = |stage: TaskStage| {
            if let Some(observer) = observer {
                observer.on_stage(stage);
            }
        };
        let progress = observer.map(|observer| observer as &dyn ProgressSink);

        // 上游未提供哈希 / 大小时不传校验条件：Fabric 等服务端 JAR 走 chunked
        // 且无 Content-Length，占位值参与比对必然失败，只能以「无校验」下载。
        // 大小 `0` 表示来源未声明（如 Forge 只给了 SHA1 侧车）：0 字节不可能是
        // 真实文件，按「未知」处理，不当作期望值参与比对。
        let unverified = !checksum.is_verified();
        let known_size = resolved.artifact.size > 0;
        let request = DownloadRequest {
            location: resolved.location,
            destination: destination.clone(),
            expected: (!unverified).then(|| checksum.clone()),
            expected_size: (!unverified && known_size).then_some(resolved.artifact.size),
            mirrors: Vec::new(),
        };
        notify(if install.runs_installer() {
            TaskStage::DownloadingInstaller
        } else {
            TaskStage::Downloading
        });
        let artifact = self.downloader.download(&request, progress, cancel).await?;
        status = status.transition(DownloadStatus::Verifying)?;

        // 安装器：下载物是安装器本身，就地运行它产出服务端目录
        if install.runs_installer() {
            if cancel.is_cancelled() {
                return Err(port::DownloadError::Cancelled.into());
            }
            // 没拿到上下文几乎总是「本机没有可用 Java」——这句话要说人话，
            // 用户看到的是「为什么装不成」，而不是内部装配缺了什么
            let ctx = installer.ok_or(InstallError::NoJavaForInstaller)?;
            let dir = destination.parent().ok_or_else(|| {
                InstallError::Layout(format!(
                    "安装器下载路径没有父目录：{}",
                    destination.display()
                ))
            })?;
            // 安装器运行时会自行联网下载原版 server.jar（单连接、无重试），网络
            // 抖动让 TLS 握手超时后会失败。这里先用多段重试下载器把原版 jar 预置
            // 到安装器约定的路径，安装器发现文件已就位就不再下载。
            if let Some(vanilla) = &resolved.vanilla_jar {
                let target = dir.join(&vanilla.relative_path);
                let already_matches =
                    mod_inspect::sha1_of(&target).is_ok_and(|hex| vanilla.checksum.matches(&hex));
                if !already_matches {
                    let request = DownloadRequest {
                        location: vanilla.location.clone(),
                        destination: target,
                        // 原版 jar 的 sha1 与大小来自 Mojang 版本详情，可强校验
                        expected: Some(vanilla.checksum.clone()),
                        expected_size: Some(vanilla.size),
                        mirrors: Vec::new(),
                    };
                    notify(TaskStage::Downloading);
                    self.downloader.download(&request, progress, cancel).await?;
                }
            }
            // 从这里到返回之间是纯阻塞执行（几分钟量级），安装器的输出会逐行
            // 透传给用户，让他们看到正在联机下载 libraries 而不是卡死
            notify(TaskStage::Installing);
            ctx.runner.run_installer(
                &port::InstallerInvocation {
                    java_bin: &ctx.java_bin,
                    installer: &destination,
                    dir,
                    kind: install,
                    extra_args: &resolved.installer_args,
                },
                observer.map(|observer| observer as &dyn port::InstallerOutputSink),
                cancel,
            )?;
            notify(TaskStage::Finalizing);
        }

        status = status.transition(DownloadStatus::Ready)?;
        Ok(InstalledDownload {
            status,
            artifact,
            checksum,
            java_major,
            install,
            build,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::server::artifact::{Checksum, ChecksumAlgorithm, JarArtifact};
    use port::{DownloadError, DownloadedArtifact, ResolvedArtifact, SourceError};
    use std::error::Error;
    use std::sync::Mutex;

    struct FakeSource {
        resolved: ResolvedArtifact,
        not_found: bool,
    }

    #[derive(Clone)]
    struct FakeDownloader {
        downloaded: DownloadedArtifact,
        cancelled: bool,
        /// 记录收到的请求，供断言校验条件是否下发
        seen: Arc<Mutex<Option<DownloadRequest>>>,
        /// 按顺序记录全部请求，供断言「安装器 + 原版 jar」这类多次下载
        requests: Arc<Mutex<Vec<DownloadRequest>>>,
    }

    impl FakeDownloader {
        fn new(downloaded: DownloadedArtifact, cancelled: bool) -> Self {
            Self {
                downloaded,
                cancelled,
                seen: Arc::new(Mutex::new(None)),
                requests: Arc::new(Mutex::new(Vec::new())),
            }
        }
    }

    #[async_trait::async_trait]
    impl ServerJarSource for FakeSource {
        fn variant(&self) -> domain::server::version::ServerVariant {
            domain::server::version::ServerVariant::Vanilla
        }

        fn name(&self) -> &'static str {
            "fake"
        }

        async fn versions(
            &self,
        ) -> Result<Vec<domain::server::version::ServerVersion>, SourceError> {
            Ok(Vec::new())
        }

        async fn artifact(&self, version: &VersionId) -> Result<ResolvedArtifact, SourceError> {
            if self.not_found {
                Err(SourceError::NotFound(version.clone()))
            } else {
                Ok(self.resolved.clone())
            }
        }
    }

    #[async_trait::async_trait]
    impl ArtifactDownloader for FakeDownloader {
        async fn download(
            &self,
            request: &DownloadRequest,
            _progress: Option<&dyn ProgressSink>,
            _cancel: &CancellationToken,
        ) -> Result<DownloadedArtifact, DownloadError> {
            if let Ok(mut seen) = self.seen.lock() {
                *seen = Some(request.clone());
            }
            if let Ok(mut requests) = self.requests.lock() {
                requests.push(request.clone());
            }
            if self.cancelled {
                Err(DownloadError::Cancelled)
            } else {
                Ok(self.downloaded.clone())
            }
        }
    }

    fn resolved() -> Result<ResolvedArtifact, url::ParseError> {
        Ok(ResolvedArtifact {
            artifact: JarArtifact {
                version: VersionId::new("1.21.1"),
                size: 12,
                checksum: Checksum::new(ChecksumAlgorithm::Sha1, "0".repeat(40)),
            },
            location: "https://example.invalid/server.jar".parse()?,
            java_major: None,
            install: port::InstallKind::Direct,
            installer_args: Vec::new(),
            installer_args_dir: None,
            vanilla_jar: None,
        })
    }

    #[tokio::test]
    async fn happy_path_reaches_ready() -> Result<(), Box<dyn Error>> {
        let installer = ServerInstaller::new(
            Arc::new(FakeSource {
                resolved: resolved()?,
                not_found: false,
            }),
            Arc::new(FakeDownloader::new(
                DownloadedArtifact {
                    path: PathBuf::from("/tmp/server.jar"),
                    size: 12,
                },
                false,
            )),
        );

        let out = installer
            .install(
                &VersionId::new("1.21.1"),
                PathBuf::from("/tmp/server.jar"),
                None,
                None,
                &CancellationToken::new(),
            )
            .await?;

        assert_eq!(out.status, DownloadStatus::Ready);
        assert_eq!(out.artifact.path, PathBuf::from("/tmp/server.jar"));
        Ok(())
    }

    #[tokio::test]
    async fn propagates_download_cancellation() -> Result<(), Box<dyn Error>> {
        let installer = ServerInstaller::new(
            Arc::new(FakeSource {
                resolved: resolved()?,
                not_found: false,
            }),
            Arc::new(FakeDownloader::new(
                DownloadedArtifact {
                    path: PathBuf::from("/tmp/server.jar"),
                    size: 12,
                },
                true,
            )),
        );

        let result = installer
            .install(
                &VersionId::new("1.21.1"),
                PathBuf::from("/tmp/server.jar"),
                None,
                None,
                &CancellationToken::new(),
            )
            .await;

        assert!(matches!(
            result,
            Err(InstallError::Download(DownloadError::Cancelled))
        ));
        Ok(())
    }

    #[tokio::test]
    async fn propagates_not_found() -> Result<(), Box<dyn Error>> {
        let installer = ServerInstaller::new(
            Arc::new(FakeSource {
                not_found: true,
                resolved: ResolvedArtifact {
                    artifact: JarArtifact {
                        version: VersionId::new("placeholder"),
                        size: 0,
                        checksum: Checksum::new(ChecksumAlgorithm::Sha1, "0".repeat(40)),
                    },
                    location: "https://example.invalid/placeholder.jar".parse()?,
                    java_major: None,
                    install: port::InstallKind::Direct,
                    installer_args: Vec::new(),
                    installer_args_dir: None,
                    vanilla_jar: None,
                },
            }),
            Arc::new(FakeDownloader::new(
                DownloadedArtifact {
                    path: PathBuf::from("/tmp/server.jar"),
                    size: 12,
                },
                false,
            )),
        );

        let result = installer
            .install(
                &VersionId::new("1.21.1"),
                PathBuf::from("/tmp/server.jar"),
                None,
                None,
                &CancellationToken::new(),
            )
            .await;

        assert!(matches!(
            result,
            Err(InstallError::Source(SourceError::NotFound(_)))
        ));
        Ok(())
    }

    /// 有真实校验和时，校验条件必须下发给下载器
    #[tokio::test]
    async fn verified_artifact_passes_checksum_to_downloader() -> Result<(), Box<dyn Error>> {
        let downloader = Arc::new(FakeDownloader::new(
            DownloadedArtifact {
                path: PathBuf::from("/tmp/server.jar"),
                size: 12,
            },
            false,
        ));
        let installer = ServerInstaller::new(
            Arc::new(FakeSource {
                resolved: resolved()?,
                not_found: false,
            }),
            downloader.clone(),
        );
        installer
            .install(
                &VersionId::new("1.21.1"),
                PathBuf::from("/tmp/server.jar"),
                None,
                None,
                &CancellationToken::new(),
            )
            .await?;

        let seen = downloader.seen.lock().expect("lock").clone().expect("请求");
        assert!(seen.expected.is_some(), "应下发校验和");
        assert_eq!(seen.expected_size, Some(12));
        Ok(())
    }

    /// 上游未提供校验和（如 Fabric）时不下发任何校验条件：
    /// 否则占位值参与比对，下载必然以 `ChecksumMismatch` 失败
    #[tokio::test]
    async fn unverified_artifact_skips_checksum_verification() -> Result<(), Box<dyn Error>> {
        let downloader = Arc::new(FakeDownloader::new(
            DownloadedArtifact {
                path: PathBuf::from("/tmp/server.jar"),
                size: 293_000,
            },
            false,
        ));
        let installer = ServerInstaller::new(
            Arc::new(FakeSource {
                resolved: ResolvedArtifact {
                    artifact: JarArtifact {
                        version: VersionId::new("1.21.1"),
                        size: 0,
                        checksum: Checksum::unverified(),
                    },
                    location: "https://example.invalid/server.jar".parse()?,
                    java_major: None,
                    install: port::InstallKind::Direct,
                    installer_args: Vec::new(),
                    installer_args_dir: None,
                    vanilla_jar: None,
                },
                not_found: false,
            }),
            downloader.clone(),
        );

        let out = installer
            .install(
                &VersionId::new("1.21.1"),
                PathBuf::from("/tmp/server.jar"),
                None,
                None,
                &CancellationToken::new(),
            )
            .await?;

        let seen = downloader.seen.lock().expect("lock").clone().expect("请求");
        assert!(seen.expected.is_none(), "未校验时不得下发校验和");
        assert_eq!(seen.expected_size, None, "未校验时不得下发大小");
        // 落库的 checksum 仍是未校验占位值，真实大小以下载结果为准
        assert!(!out.checksum.is_verified());
        assert_eq!(out.artifact.size, 293_000);
        Ok(())
    }

    // ---- 安装器路径：extras 必须写进服务器目录 ----

    /// 假安装器执行器：模拟安装器把参数文件写进目录，再记录被调用次数
    struct FakeRunner {
        calls: Arc<Mutex<usize>>,
    }

    impl port::InstallerRunner for FakeRunner {
        fn run_installer(
            &self,
            invocation: &port::InstallerInvocation<'_>,
            _output: Option<&dyn port::InstallerOutputSink>,
            _cancel: &CancellationToken,
        ) -> Result<(), port::InstallerError> {
            *self.calls.lock().expect("lock") += 1;
            std::fs::write(invocation.dir.join("user_jvm_args.txt"), b"# args").expect("write");
            Ok(())
        }
    }

    /// 安装器跑完后，安装器产出的参数文件目录名随结果一起带出
    ///
    /// 该目录名由来源给出（`Forge` 为 `26.3-66.1.0`），与 `VersionId`
    /// （`26.3`）不同；service 据此拼参数文件路径。
    #[tokio::test]
    async fn installer_args_dir_is_returned() -> Result<(), Box<dyn Error>> {
        let dir = tempfile::tempdir()?;
        let mut artifact = resolved()?;
        artifact.install = port::InstallKind::Installer;
        artifact.installer_args_dir = Some("26.3-66.1.0".to_owned());
        let calls = Arc::new(Mutex::new(0));
        let installer = ServerInstaller::new(
            Arc::new(FakeSource {
                resolved: artifact,
                not_found: false,
            }),
            Arc::new(FakeDownloader::new(
                DownloadedArtifact {
                    path: dir.path().join(".forge-installer.jar"),
                    size: 12,
                },
                false,
            )),
        );
        let ctx = InstallerContext {
            java_bin: PathBuf::from("/jdk/bin/java"),
            runner: Arc::new(FakeRunner {
                calls: Arc::clone(&calls),
            }),
        };

        let out = installer
            .install(
                &VersionId::new("26.3"),
                dir.path().join(".forge-installer.jar"),
                Some(&ctx),
                None,
                &CancellationToken::new(),
            )
            .await?;

        assert_eq!(*calls.lock().expect("lock"), 1);
        assert_eq!(out.build.as_deref(), Some("26.3-66.1.0"));
        Ok(())
    }

    /// 安装器类来源声明原版 jar 时，service 会在跑安装器前用下载器预置它
    ///
    /// 这是修复 `Forge` / `NeoForge` 安装器自身下载原版 jar 失败的关键：安装器只有
    /// 单连接、无重试，这里的预置走 mcsup 的多段重试下载器。
    #[tokio::test]
    async fn installer_predownloads_vanilla_jar_before_running() -> Result<(), Box<dyn Error>> {
        let dir = tempfile::tempdir()?;
        let vanilla_checksum = Checksum::new(ChecksumAlgorithm::Sha1, "a".repeat(40));
        let mut artifact = resolved()?;
        artifact.install = port::InstallKind::Installer;
        artifact.installer_args_dir = Some("26.3-66.1.0".to_owned());
        artifact.vanilla_jar = Some(port::VanillaServerJar {
            location: "https://example.invalid/vanilla/server.jar".parse()?,
            checksum: vanilla_checksum.clone(),
            size: 47_791_053,
            relative_path: PathBuf::from("libraries/net/minecraft/server/26.3/server-26.3.jar"),
        });
        let downloader = Arc::new(FakeDownloader::new(
            DownloadedArtifact {
                path: dir.path().join(".forge-installer.jar"),
                size: 12,
            },
            false,
        ));
        let calls = Arc::new(Mutex::new(0));
        let installer = ServerInstaller::new(
            Arc::new(FakeSource {
                resolved: artifact,
                not_found: false,
            }),
            downloader.clone(),
        );
        let ctx = InstallerContext {
            java_bin: PathBuf::from("/jdk/bin/java"),
            runner: Arc::new(FakeRunner {
                calls: Arc::clone(&calls),
            }),
        };

        installer
            .install(
                &VersionId::new("26.3"),
                dir.path().join(".forge-installer.jar"),
                Some(&ctx),
                None,
                &CancellationToken::new(),
            )
            .await?;

        let requests = downloader.requests.lock().expect("lock").clone();
        // 两次下载：安装器本体 + 预置的原版 jar
        assert_eq!(requests.len(), 2, "应各下载安装器与原版 jar 一次");
        let vanilla_req = &requests[1];
        assert_eq!(
            vanilla_req.destination,
            dir.path()
                .join("libraries/net/minecraft/server/26.3/server-26.3.jar"),
        );
        assert_eq!(vanilla_req.expected.as_ref(), Some(&vanilla_checksum));
        assert_eq!(vanilla_req.expected_size, Some(47_791_053));
        assert_eq!(*calls.lock().expect("lock"), 1, "安装器仍被运行一次");
        Ok(())
    }

    /// 原版 jar 已就位且 sha1 匹配时跳过预置，不产生第二次下载
    #[tokio::test]
    async fn installer_skips_vanilla_predownload_when_present() -> Result<(), Box<dyn Error>> {
        let dir = tempfile::tempdir()?;
        let content = b"fake vanilla server jar";
        let relative = PathBuf::from("libraries/net/minecraft/server/26.3/server-26.3.jar");
        let target = dir.path().join(&relative);
        std::fs::create_dir_all(target.parent().expect("parent"))?;
        std::fs::write(&target, content)?;
        // 用文件真实 sha1 构造来源声明，命中「已就位」判定
        let checksum = Checksum::new(ChecksumAlgorithm::Sha1, mod_inspect::sha1_of(&target)?);

        let mut artifact = resolved()?;
        artifact.install = port::InstallKind::Installer;
        artifact.installer_args_dir = Some("26.3-66.1.0".to_owned());
        artifact.vanilla_jar = Some(port::VanillaServerJar {
            location: "https://example.invalid/vanilla/server.jar".parse()?,
            checksum,
            size: content.len() as u64,
            relative_path: relative,
        });
        let downloader = Arc::new(FakeDownloader::new(
            DownloadedArtifact {
                path: dir.path().join(".forge-installer.jar"),
                size: 12,
            },
            false,
        ));
        let calls = Arc::new(Mutex::new(0));
        let installer = ServerInstaller::new(
            Arc::new(FakeSource {
                resolved: artifact,
                not_found: false,
            }),
            downloader.clone(),
        );
        let ctx = InstallerContext {
            java_bin: PathBuf::from("/jdk/bin/java"),
            runner: Arc::new(FakeRunner {
                calls: Arc::clone(&calls),
            }),
        };

        installer
            .install(
                &VersionId::new("26.3"),
                dir.path().join(".forge-installer.jar"),
                Some(&ctx),
                None,
                &CancellationToken::new(),
            )
            .await?;

        let requests = downloader.requests.lock().expect("lock").clone();
        assert_eq!(requests.len(), 1, "已就位的原版 jar 不应再次下载");
        assert_eq!(*calls.lock().expect("lock"), 1);
        Ok(())
    }
}
