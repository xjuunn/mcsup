//! 默认组合根：把「开箱即用」的装配从 `apps/cli` 下沉到库侧
//!
//! 第三方 Rust 宿主不必自己拼 `JsonStore` + 各实现——这里给出与 CLI
//! 完全相同的一套默认装配；要接管某项能力时，用 `McsupBuilder` 注入
//! 自己的实现覆盖对应字段（port trait 全部公开、不 sealed）。
//!
//! 契约（与 `docs/embedding.md` 公开 API 约束一致）：
//! - 无全局状态、无 lazy_static / once_cell 单例；实例由调用方持有
//! - 库不读配置文件、不读环境变量；路径等参数由调用方传入
//! - 构造不打网络：provider 只准备客户端，探测 / 排序延迟到安装阶段

use file::{CommandExtractor, FileDownloader};
use java::HostJavaScanner;
use port::ServerJarSource;
use port::content::{ContentSource, ContentSourceRegistry};
use port::modpack::{ModpackExtractor, ModpackSource, ModpackSourceRegistry};
use provider::curseforge::{CurseForgeModpackSource, CurseForgeSource};
use provider::fabric::FabricSource;
use provider::forge::ForgeSource;
use provider::http::HttpByteSource;
use provider::java::JavaSourceRegistry;
use provider::leaf::LeafSource;
use provider::mirror::{self as download_mirror, HttpSourceProbe};
use provider::modpack::ArchiveExtractor;
use provider::modrinth::{ModrinthModpackSource, ModrinthSource};
use provider::mojang::MojangSource;
use provider::neoforge::NeoForgeSource;
use provider::papermc::{PaperProject, PaperSource};
use provider::purpur::PurpurSource;
use provider::quilt::QuiltSource;
use provider::sponge::SpongeSource;
use service::{
    ContentService, JavaService, ModpackService, RoutingDownloader, ServerLifecycleService,
    ServerRegistry, SourceRouter, WorkspaceService,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use storage::JsonStore;
use storage::plugin::{
    JsonlAuditSink, KvFileStore, PluginConfigFileStore, PluginFileStore, SecretFileStore,
};
use thiserror::Error;

/// 组合根装配失败
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum BootstrapError {
    /// 元数据仓库打开失败
    #[error("open store at {path}: {source}")]
    Store {
        /// 仓库根目录
        path: PathBuf,
        /// 底层错误
        #[source]
        source: port::RepositoryError,
    },
    /// HTTP 传输初始化失败
    #[error("init http transport: {0}")]
    Transport(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// 服务端来源初始化失败
    #[error("init server jar source: {0}")]
    Source(#[source] Box<dyn std::error::Error + Send + Sync>),
    /// 目录创建失败
    #[error("create directory {path}: {source}")]
    Dir {
        /// 目录路径
        path: PathBuf,
        /// 底层错误
        #[source]
        source: std::io::Error,
    },
    /// 定位当前可执行文件失败（插件 `server:lifecycle` 需要它拉起 supervisor）
    #[error("locate current executable: {0}")]
    Exe(#[source] std::io::Error),
}

/// 默认组合根：一次装配全部服务
///
/// 持有它即持有整套 MCSUP；各字段按需取用。注入自定义能力见
/// [`McsupBuilder`]。
///
/// 注意：默认 supervisor（`LocalSupervisor`）通过拉起 `supervisor_exe`
/// 子进程工作，`server start` 时必须传入带 `__supervise` 隐藏子命令的
/// mcsup CLI 路径；宿主启动器通常应注入自己的
/// [`port::SupervisorPort`] 接管进程生命周期，而不是复用默认实现。
pub struct Mcsup {
    /// 工作区服务
    pub workspaces: WorkspaceService,
    /// 服务器注册表
    pub registry: Arc<ServerRegistry>,
    /// Java 检测与安装
    pub java: JavaService,
    /// 生命周期编排（start / stop / status / send / logs）
    pub lifecycle: ServerLifecycleService,
    /// 备份编排（create / list / restore / delete / verify / prune）
    pub backup: service::BackupService,
    /// 已注册的服务端 JAR 来源（能力查询数据源）
    pub jar_sources: Vec<Arc<dyn ServerJarSource>>,
    /// 内容资源安装（Mod / 资源包 / 数据包 …）
    pub content: ContentService,
    /// 整合包开服编排（取回清单 → 装加载器 → 铺 overrides → 装文件）
    pub modpack: ModpackService,
    /// 服务端 mod 编排（列表 / 安装 / 卸载 / 检查更新 / 更新）
    pub mods: service::ModService,
    /// 插件编排（安装记录、授权、启停、调用）
    pub plugins: service::PluginService,
    /// 宿主能力实现（`server:read` / `console:*` / 键值 / 密钥）
    pub plugin_api: Arc<service::HostApiImpl>,
    /// 插件事件总线（宿主订阅者与领域事件共用）
    pub plugin_events: plugin::EventBus,
    /// 插件安装记录存储（`__plugin-host` 与安装编排共用）
    pub plugin_store: Arc<dyn port::plugin::PluginStore>,
    /// 插件配置存储（CLI 与宿主共用同一份落盘）
    pub plugin_config_store: Arc<dyn port::plugin::PluginConfigStore>,
    /// 插件审计出口
    pub plugin_audit: Arc<dyn port::plugin::AuditSink>,
    /// 插件撤销列表：安装判定与 `__plugin-host` 启动判定共用同一份数据
    pub plugin_revocations: Arc<dyn port::plugin::PluginRevocations>,
    /// 下载器（HTTP 传输 + 断点续传）：远端安装核心时由 agent 侧复用
    ///
    /// 与各 service 内部持有的是同一个实例；单独暴露是因为远端安装（
    /// `ServerInstall` 帧）的编排需要「来源 + 下载器」重新组一个
    /// [`service::ServerInstaller`]，而 service 不向外传实现细节。
    pub downloader: Arc<dyn port::ArtifactDownloader>,
    /// 元数据仓库句柄（Workspace / Server / Java 三个仓库共用）
    ///
    /// 具体存储类型是实现细节，对外只经 [`McsupBuilder::server_repository`]
    /// / [`McsupBuilder::workspace_repository`] 的 trait 注入口替换。
    store: Arc<JsonStore>,
    /// 宿主是否注入了自己的 supervisor / backend
    ///
    /// 默认 supervisor 靠拉起 `supervisor_exe` 子进程工作；注入过的一方自己
    /// 解释这个路径，任务级接口（[`crate::kit`]）据此区分「必须配 exe」与
    /// 「不用配」。
    external_supervisor: bool,
}

impl std::fmt::Debug for Mcsup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Mcsup").finish_non_exhaustive()
    }
}

impl Mcsup {
    /// 按平台数据目录装配：仓库根目录在 `<data_dir>/db`，其中 `workspaces/`、`servers/`、`java/` 各自一条记录一个文件
    ///
    /// `data_dir` 由调用方决定（库不读环境变量）。
    ///
    /// # Errors
    ///
    /// 仓库打开、目录创建或来源初始化失败时返回 [`BootstrapError`]
    pub fn open(data_dir: &Path) -> Result<Self, BootstrapError> {
        McsupBuilder::new().build(data_dir)
    }

    /// 元数据仓库句柄（仅测试与诊断用；业务访问经各 service）
    #[must_use]
    pub fn store(&self) -> &Arc<JsonStore> {
        &self.store
    }

    /// Java 安装根目录约定：`<data_dir>/java`
    ///
    /// # Errors
    ///
    /// 目录创建失败时返回 [`BootstrapError`]
    pub fn java_root(data_dir: &Path) -> Result<PathBuf, BootstrapError> {
        let root = data_dir.join("java");
        std::fs::create_dir_all(&root).map_err(|source| BootstrapError::Dir {
            path: root.clone(),
            source,
        })?;
        Ok(root)
    }

    /// 宿主是否接管了 supervisor / backend
    ///
    /// 返回 `true` 时，启动服务器的 `supervisor_exe` 不再是必填项——路径由
    /// 宿主实现解释，默认 `LocalSupervisor` 的 `__supervise` 约定不适用。
    #[must_use]
    pub fn has_external_supervisor(&self) -> bool {
        self.external_supervisor
    }

    /// 构造插件宿主运行时
    ///
    /// 只有 `__plugin-host` 进程调用它：其他入口经 [`service::PluginService`]
    /// 的 [`port::plugin::PluginSupervisor`] 与控制通道访问宿主。宿主不在
    /// 构造时启动任何后台线程或绑定端点，由调用方决定何时 `serve`。
    #[must_use]
    pub fn plugin_host(self: &Arc<Self>, data_dir: &Path) -> Arc<plugin::PluginHost> {
        let services = Arc::new(plugin::HostServices {
            server_read: Some(self.plugin_api.clone()),
            console: Some(self.plugin_api.clone()),
            lifecycle: Some(self.plugin_api.clone()),
            backup: Some(self.plugin_api.clone()),
            content: Some(self.plugin_api.clone()),
            java: Some(self.plugin_api.clone()),
            files: Some(self.plugin_api.clone()),
            kv: Some(self.plugin_api.kv()),
            secrets: Some(self.plugin_api.secrets()),
            net: Some(Arc::new(provider::plugin_net::HttpNetProxy::new(
                Arc::clone(&self.plugin_api) as Arc<dyn port::plugin::NetPolicy>,
            ))),
            ..plugin::HostServices::default()
        });
        plugin::PluginHost::new(
            data_dir.to_path_buf(),
            Arc::clone(&self.plugin_store),
            Arc::clone(&self.plugin_config_store),
            &services,
            self.plugin_events.clone(),
            Arc::clone(&self.plugin_audit),
            env!("CARGO_PKG_VERSION"),
        )
        .with_revocations(Arc::clone(&self.plugin_revocations))
    }
}

/// 领域事件同时送到调用方注入的出口与插件总线
struct TeeEventSink {
    primary: Arc<dyn port::EventSink>,
    bus: plugin::EventBus,
}

impl port::EventSink for TeeEventSink {
    fn publish(&self, event: domain::server::event::DomainEvent) {
        self.bus.publish(event.clone());
        self.primary.publish(event);
    }
}

/// 组合根构造器：每个字段都是 `Option`，不注入就用内置默认实现
///
/// ```no_run
/// use std::path::Path;
/// use mcsup::bootstrap::McsupBuilder;
///
/// let mcsup = McsupBuilder::new()
///     // .supervisor(my_supervisor)   // 启动器通常注入此项接管进程
///     .build(Path::new("/data/mcsup"))
///     .expect("bootstrap");
/// ```
#[derive(Default)]
pub struct McsupBuilder {
    store: Option<Arc<JsonStore>>,
    servers_repo: Option<Arc<dyn port::ServerRepository>>,
    workspaces_repo: Option<Arc<dyn port::WorkspaceRepository>>,
    java_repo: Option<Arc<dyn port::JavaRuntimeRepository>>,
    downloader: Option<Arc<dyn port::ArtifactDownloader>>,
    scanner: Option<Arc<dyn port::JavaScanner>>,
    java_registry: Option<Arc<dyn port::JavaSourceRegistryPort>>,
    extractor: Option<Arc<dyn port::ArchiveExtractor>>,
    supervisor: Option<Arc<dyn port::SupervisorPort>>,
    backend: Option<Arc<dyn port::Backend>>,
    backup_store: Option<Arc<dyn port::BackupStore>>,
    remote_backups: Option<Arc<dyn port::RemoteBackupPort>>,
    events: Option<Arc<dyn port::EventSink>>,
    jar_sources: Option<Vec<Arc<dyn ServerJarSource>>>,
    content_sources: Option<Vec<Arc<dyn ContentSource>>>,
    modpack_sources: Option<Vec<Arc<dyn ModpackSource>>>,
    modpack_extractor: Option<Arc<dyn ModpackExtractor>>,
    mod_inspector: Option<Arc<dyn port::mod_::ModInspector>>,
    /// 下载源目录表；`None` 用 [`provider::mirror::builtin_catalog`] 加
    /// `download-sources` 里配置的镜像前缀
    mirror_catalog: Option<Arc<domain::mirror::Catalog>>,
    /// 选源探测器；`None` 用真实 HTTP 探测
    source_probe: Option<Arc<dyn port::SourceProbe>>,
    /// 选源记录仓库；`None` 用元数据仓库
    route_store: Option<Arc<dyn port::SourceRouteStore>>,
    /// 平台配置：决定下载并发与镜像前缀；`None` 全用缺省
    config: Option<service::Config>,
}

impl std::fmt::Debug for McsupBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McsupBuilder")
            .field("store", &self.store.is_some())
            .field("servers_repo", &self.servers_repo.is_some())
            .field("workspaces_repo", &self.workspaces_repo.is_some())
            .field("java_repo", &self.java_repo.is_some())
            .field("downloader", &"Option<dyn …>")
            .field("scanner", &"Option<dyn …>")
            .field("java_registry", &"Option<dyn …>")
            .field("extractor", &"Option<dyn …>")
            .field("supervisor", &"Option<dyn …>")
            .field("backend", &"Option<dyn …>")
            .field("backup_store", &"Option<dyn …>")
            .field("remote_backups", &"Option<dyn …>")
            .field("events", &"Option<dyn …>")
            .field(
                "jar_sources",
                &self.jar_sources.as_ref().map_or(0, Vec::len),
            )
            .field(
                "content_sources",
                &self.content_sources.as_ref().map_or(0, Vec::len),
            )
            .field(
                "modpack_sources",
                &self.modpack_sources.as_ref().map_or(0, Vec::len),
            )
            .field("modpack_extractor", &self.modpack_extractor.is_some())
            .field("mod_inspector", &self.mod_inspector.is_some())
            .field("mirror_catalog", &self.mirror_catalog.is_some())
            .field("source_probe", &self.source_probe.is_some())
            .field("route_store", &self.route_store.is_some())
            .field("config", &self.config.is_some())
            .finish()
    }
}

impl McsupBuilder {
    /// 空构造器：全部走默认实现
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 注入自定义仓库（如内存实现、未来网络实现）
    ///
    /// 只换连接实现；Workspace / Server 两个仓库仍由该库派生。要换掉
    /// 仓库实现本身（自定义持久化），用 [`Self::server_repository`] /
    /// [`Self::workspace_repository`]。
    #[must_use]
    pub fn store(mut self, store: Arc<JsonStore>) -> Self {
        self.store = Some(store);
        self
    }

    /// 注入自定义服务器仓库（按 trait，覆盖默认 JSON 实现）
    ///
    /// 传入后 [`Mcsup::registry`] 的工作区关联检查仍用默认实现，
    /// 因此通常与 [`Self::workspace_repository`] 成对注入。
    #[must_use]
    pub fn server_repository(mut self, repo: Arc<dyn port::ServerRepository>) -> Self {
        self.servers_repo = Some(repo);
        self
    }

    /// 注入自定义工作区仓库（按 trait，覆盖默认 JSON 实现）
    #[must_use]
    pub fn workspace_repository(mut self, repo: Arc<dyn port::WorkspaceRepository>) -> Self {
        self.workspaces_repo = Some(repo);
        self
    }

    /// 注入自定义 Java 运行时仓库（按 trait，覆盖默认 JSON 实现）
    #[must_use]
    pub fn java_repository(mut self, repo: Arc<dyn port::JavaRuntimeRepository>) -> Self {
        self.java_repo = Some(repo);
        self
    }

    /// 注入自定义下载器（接管传输 / 断点续传 / 校验策略）
    #[must_use]
    pub fn downloader(mut self, downloader: Arc<dyn port::ArtifactDownloader>) -> Self {
        self.downloader = Some(downloader);
        self
    }

    /// 注入平台配置（对应 `config.toml`）
    ///
    /// 只影响与下载相关的键：`download-concurrency` 决定批量下载的并发文件数，
    /// `download-sources` 决定 mod 文件的镜像前缀。其余键由调用方自行取用——
    /// 组合根不替入口决定数据目录落在哪里。
    #[must_use]
    pub fn config(mut self, config: service::Config) -> Self {
        self.config = Some(config);
        self
    }

    /// 注入下载源目录表（覆盖内置目录表与 `download-sources` 配置）
    ///
    /// 目录表是纯数据：加一条源只需要往表里 `insert` 一个
    /// [`domain::mirror::Source`]，不必改任何代码路径。给定它之后
    /// `config` 里的 `download-sources` 不再参与装配，避免两处定义打架。
    #[must_use]
    pub fn mirror_catalog(mut self, catalog: Arc<domain::mirror::Catalog>) -> Self {
        self.mirror_catalog = Some(catalog);
        self
    }

    /// 注入选源探测器（接管「哪个源最快」的判定方式）
    #[must_use]
    pub fn source_probe(mut self, probe: Arc<dyn port::SourceProbe>) -> Self {
        self.source_probe = Some(probe);
        self
    }

    /// 注入选源记录仓库（接管「选择落在哪里」）
    ///
    /// 默认与元数据仓库共用同一个 `JsonStore`，落在
    /// `<data>/db/download/state.json`。
    #[must_use]
    pub fn route_store(mut self, store: Arc<dyn port::SourceRouteStore>) -> Self {
        self.route_store = Some(store);
        self
    }

    /// 注入自定义 Java 扫描器（接管宿主已有 JVM 的发现）
    #[must_use]
    pub fn scanner(mut self, scanner: Arc<dyn port::JavaScanner>) -> Self {
        self.scanner = Some(scanner);
        self
    }

    /// 注入自定义 Java 源聚合（接管发行包来源）
    #[must_use]
    pub fn java_registry(mut self, registry: Arc<dyn port::JavaSourceRegistryPort>) -> Self {
        self.java_registry = Some(registry);
        self
    }

    /// 注入自定义归档解压器
    #[must_use]
    pub fn extractor(mut self, extractor: Arc<dyn port::ArchiveExtractor>) -> Self {
        self.extractor = Some(extractor);
        self
    }

    /// 注入自定义 supervisor（接管进程生命周期，宿主启动器常见诉求）
    ///
    /// 与 [`Self::backend`] 二选一：给定 `backend` 时优先级更高，`supervisor`
    /// 只影响默认装配出的 `LocalBackend`。
    #[must_use]
    pub fn supervisor(mut self, supervisor: Arc<dyn port::SupervisorPort>) -> Self {
        self.supervisor = Some(supervisor);
        self
    }

    /// 注入远端备份执行器（远端服务器的备份整段转发到对端）
    #[must_use]
    pub fn remote_backups(mut self, remote: Arc<dyn port::RemoteBackupPort>) -> Self {
        self.remote_backups = Some(remote);
        self
    }

    /// 注入自定义执行位置（Local / Remote），整体接管进程、存储与备份
    ///
    /// 给定后不再按默认 `LocalBackend` 装配；`supervisor` 忽略。
    #[must_use]
    pub fn backend(mut self, backend: Arc<dyn port::Backend>) -> Self {
        self.backend = Some(backend);
        self
    }

    /// 注入自定义备份数据能力（扫描 / CAS / 快照；默认本地文件系统）
    #[must_use]
    pub fn backup_store(mut self, store: Arc<dyn port::BackupStore>) -> Self {
        self.backup_store = Some(store);
        self
    }

    /// 注入领域事件出口（默认丢弃）
    ///
    /// CLI / API / MCP / Audit / Notification 通过它订阅 `ServerStarted`、
    /// `BackupCompleted` 等事实；事件是旁路，发不出去不影响业务。
    #[must_use]
    pub fn events(mut self, events: Arc<dyn port::EventSink>) -> Self {
        self.events = Some(events);
        self
    }

    /// 注入自定义服务端来源集合（默认 Mojang vanilla + Fabric）
    #[must_use]
    pub fn jar_sources(mut self, sources: Vec<Arc<dyn ServerJarSource>>) -> Self {
        self.jar_sources = Some(sources);
        self
    }

    /// 注入自定义内容来源集合（默认 Modrinth 官方）
    ///
    /// 换源（自建 Labrinth / 镜像 / 其他站点）在这里替换，不改 Service。顺序
    /// 有意义：不指定来源名时用第一个。
    #[must_use]
    pub fn content_sources(mut self, sources: Vec<Arc<dyn ContentSource>>) -> Self {
        self.content_sources = Some(sources);
        self
    }

    /// 注入整合包来源集合（默认 Modrinth）
    ///
    /// 换源与内容来源同理：Service 只依赖 trait，装配层决定用哪个实现。
    #[must_use]
    pub fn modpack_sources(mut self, sources: Vec<Arc<dyn ModpackSource>>) -> Self {
        self.modpack_sources = Some(sources);
        self
    }

    /// 注入整合包归档读取实现（默认 zip 解析版）
    #[must_use]
    pub fn modpack_extractor(mut self, extractor: Arc<dyn ModpackExtractor>) -> Self {
        self.modpack_extractor = Some(extractor);
        self
    }

    /// 注入 mod 包读取实现（默认 zip 解析版 [`modkit::ZipModInspector`]）
    ///
    /// 宿主若已有自己的元数据读取器（例如带缓存的实现），从这里替换；
    /// 判定口径（客/服归属、依赖闭包）仍在 `domain`，换实现不改结论。
    #[must_use]
    pub fn mod_inspector(mut self, inspector: Arc<dyn port::mod_::ModInspector>) -> Self {
        self.mod_inspector = Some(inspector);
        self
    }

    /// 装配；`data_dir` 为平台数据目录
    ///
    /// # Errors
    ///
    /// 见 [`BootstrapError`]
    #[allow(clippy::too_many_lines)] // 装配序列本身长；拆出小函数只会增加跳转
    pub fn build(self, data_dir: &Path) -> Result<Mcsup, BootstrapError> {
        // 组合根是各入口装配的必经点：在建立任何网络客户端之前把 fd 软上限抬高。
        // 下载峰值远超登录会话默认的 256，配额不足会报成 `Too many open files` 或
        // 伪造的 DNS 错误（见 `provider::sys`）。
        provider::sys::raise_fd_limit();
        let db_root = data_dir.join("db");
        // 借 `self.store` 而不是 move：后面算路由组件还要用 `&self`
        let store = match &self.store {
            Some(store) => Arc::clone(store),
            None => {
                Arc::new(
                    JsonStore::open(&db_root).map_err(|source| BootstrapError::Store {
                        path: db_root.clone(),
                        source,
                    })?,
                )
            }
        };

        // 流式下载的在途上限先于任何客户端生效：服务器安装、Java 运行时、
        // Modrinth CDN 各自构造客户端，但套接字都算在本进程头上
        if let Some(config) = &self.config {
            provider::http::set_inflight_connections(config.resolved_download_inflight());
        }
        let bytes = Arc::new(
            HttpByteSource::new().map_err(|err| BootstrapError::Transport(Box::new(err)))?,
        );
        // 路由组件先算好：`self.downloader` 被 move 之后就不能再借 `self`
        let router = self.router(&store)?;
        let transport = self.downloader.unwrap_or_else(|| {
            let mut downloader =
                FileDownloader::new(bytes.clone()).with_range_source(bytes.clone());
            if let Some(config) = &self.config {
                downloader = downloader.with_inflight_limit(config.resolved_download_inflight());
            }
            Arc::new(downloader)
        });
        let downloader: Arc<dyn port::ArtifactDownloader> = match router {
            Some(router) => Arc::new(RoutingDownloader::new(transport, Arc::new(router))),
            None => transport,
        };

        let java_root = Mcsup::java_root(data_dir)?;
        let java_repo: Arc<dyn port::JavaRuntimeRepository> =
            self.java_repo.unwrap_or_else(|| store.clone());
        let java = JavaService::new(
            java_repo,
            self.scanner
                .unwrap_or_else(|| Arc::new(HostJavaScanner::new())),
            self.java_registry
                .unwrap_or_else(|| Arc::new(JavaSourceRegistry::all_sources())),
            downloader.clone(),
            self.extractor
                .unwrap_or_else(|| Arc::new(CommandExtractor::new())),
            java_root,
        );

        let servers_repo: Arc<dyn port::ServerRepository> =
            self.servers_repo.unwrap_or_else(|| store.clone());
        let workspaces_repo: Arc<dyn port::WorkspaceRepository> =
            self.workspaces_repo.unwrap_or_else(|| store.clone());
        let registry = Arc::new(ServerRegistry::new(
            Arc::clone(&servers_repo),
            Arc::clone(&workspaces_repo),
        ));
        // 注入过 supervisor 或整个 backend 都算「宿主接管进程生命周期」，
        // 任务级接口据此不再要求 supervisor_exe
        let external_supervisor = self.supervisor.is_some() || self.backend.is_some();
        let supervisor: Arc<dyn port::SupervisorPort> = self
            .supervisor
            .unwrap_or_else(|| Arc::new(runtime::LocalSupervisor));
        // 执行位置：只聚合进程生命周期与安装器；存储/备份是另一个能力轴
        let backend: Arc<dyn port::Backend> = match self.backend {
            Some(backend) => backend,
            None => Arc::new(backend::LocalBackend::new(
                Arc::clone(&supervisor),
                Arc::new(runtime::LocalInstallerRunner::new()),
            )),
        };
        let backup_store: Arc<dyn port::BackupStore> = match self.backup_store {
            Some(store) => store,
            None => Arc::new(backend::LocalBackupStore),
        };
        let workspaces =
            WorkspaceService::new(Arc::clone(&workspaces_repo), Arc::clone(&servers_repo));
        let plugin_events = plugin::EventBus::default();
        let events: Arc<dyn port::EventSink> = Arc::new(TeeEventSink {
            primary: self.events.unwrap_or_else(|| Arc::new(port::NoopEventSink)),
            bus: plugin_events.clone(),
        });
        // 列表、启动预检、安装复核共用同一份 Mod 检测缓存；缓存可随时删除，
        // 权威状态始终是磁盘上的 mods/ 目录。
        let mod_cache = Arc::new(service::ModInspectionCache::new(
            data_dir.join("cache").join("mod-inspect"),
        ));
        let lifecycle = ServerLifecycleService::with_events(
            Arc::clone(&registry),
            java.clone(),
            Arc::clone(&backend),
            Arc::clone(&events),
        )
        // 启动前的 mod 预检与 `server mod list` 用同一套读取与判定
        .with_mod_inspector(Arc::new(modkit::ZipModInspector::new()))
        .with_cache(Arc::clone(&mod_cache));
        let backup =
            service::BackupService::new(Arc::clone(&registry), Arc::clone(&backend), backup_store)
                .with_events(events);
        let backup = match self.remote_backups {
            Some(remote) => backup.with_remote_backups(remote),
            None => backup,
        };

        let jar_sources: Vec<Arc<dyn ServerJarSource>> = match self.jar_sources {
            Some(sources) => sources,
            None => default_jar_sources()?,
        };
        let content_sources = match self.content_sources {
            Some(sources) => sources,
            None => default_content_sources()?,
        };
        let content = ContentService::new(
            Arc::new(ContentSourceRegistry::new(content_sources)),
            Arc::clone(&downloader),
        );

        let modpack_sources = match self.modpack_sources {
            Some(sources) => sources,
            None => default_modpack_sources()?,
        };
        // 整合包布置与 mod 编排共用同一个读取器：装完判定与 `mod fix` /
        // 启动预检必须对「这个 jar 服务端能不能装」给出一致结论，各建一个
        // 实例就等于各有一套判定
        let inspector = self
            .mod_inspector
            .unwrap_or_else(|| Arc::new(modkit::ZipModInspector::new()));

        let mut modpack = ModpackService::new(
            Arc::new(ModpackSourceRegistry::new(modpack_sources)),
            self.modpack_extractor
                .unwrap_or_else(|| Arc::new(ArchiveExtractor::new())),
            Arc::clone(&downloader),
        )
        .with_inspector(Arc::clone(&inspector))
        .with_cache(Arc::clone(&mod_cache));
        if let Some(config) = &self.config {
            modpack = modpack.with_file_concurrency(config.resolved_download_concurrency());
        }

        // mod 编排与服务端生命周期共用同一个 backend：运行中拒绝改动 mod 的
        // 判定必须问同一个 supervisor，另起一个实例会各自看到不同的运行态
        let mods = service::ModService::new(
            Arc::clone(&registry),
            Arc::clone(&backend),
            content.clone(),
            inspector,
        )
        .with_cache(Arc::clone(&mod_cache));

        // 插件：记录 / 键值 / 密钥 / 审计全部落 `{data_dir}` 下的固定布局。
        let plugin_db = db_root.join("plugins");
        let plugin_store: Arc<dyn port::plugin::PluginStore> =
            Arc::new(PluginFileStore::open(&plugin_db).map_err(|source| {
                BootstrapError::Store {
                    path: plugin_db.clone(),
                    source,
                }
            })?);
        let plugin_data = data_dir.join("plugin-data");
        let plugin_logs = data_dir.join("logs").join("plugins");
        let plugin_audit: Arc<dyn port::plugin::AuditSink> =
            Arc::new(JsonlAuditSink::new(db_root.join("audit").join("plugins")));
        let kv: Arc<dyn port::plugin::KvStore> = Arc::new(KvFileStore::new(plugin_data.clone()));
        // 机器密钥只存系统钥匙串：把它和密文放在同一个目录，等于拿到目录副本
        // 的人同时拿到密钥。钥匙串不可用时存储退化为 0600 明文，`plugin
        // doctor` 会如实报告。
        let secrets: Arc<dyn port::plugin::SecretStore> =
            Arc::new(SecretFileStore::with_system_keyring(plugin_data.clone()));
        let plugin_config_store: Arc<dyn port::plugin::PluginConfigStore> =
            Arc::new(PluginConfigFileStore::new(plugin_data.clone()));
        let plugins_root = data_dir.join("plugins");
        // 撤销列表由 service（安装判定）与 `__plugin-host`（启动判定）共用：
        // 两处必须查同一份文件，各建一个实例会让判定与展示出现分歧。
        let plugin_revocations: Arc<dyn port::plugin::PluginRevocations> =
            Arc::new(provider::plugin_revoke_file::FileRevocations::new(
                plugins_root.join(provider::plugin_revoke::REVOCATION_FILE),
            ));
        let plugin_api = Arc::new(service::HostApiImpl::new(service::HostApiDeps {
            registry: Arc::clone(&registry),
            lifecycle: Arc::new(lifecycle.clone()),
            backup: backup.clone(),
            mods: mods.clone(),
            java: java.clone(),
            supervisor_exe: std::env::current_exe().map_err(BootstrapError::Exe)?,
            kv,
            secrets,
            store: Arc::clone(&plugin_store),
        }));
        let plugins = service::PluginService::new(
            Arc::clone(&plugin_store),
            Arc::clone(&plugin_config_store),
            Some(Arc::new(plugin::ControlClient::new(data_dir))),
            Some(Arc::new(provider::plugin::PluginArtifactSource::new())),
            Some(Arc::new(provider::plugin::PluginArtifactVerifier::new())),
            Arc::clone(&plugin_audit),
            plugins_root.clone(),
            plugin_data,
            plugin_logs,
        )
        .with_revocations(Arc::clone(&plugin_revocations));

        let mcsup = Mcsup {
            workspaces,
            registry,
            java,
            lifecycle,
            backup,
            jar_sources,
            content,
            modpack,
            mods,
            plugins,
            plugin_api,
            plugin_events,
            plugin_store,
            plugin_config_store,
            plugin_audit,
            plugin_revocations,
            downloader,
            store,
            external_supervisor,
        };
        Ok(mcsup)
    }

    /// 组装选源组件；没有可用镜像时返回 `None`
    ///
    /// 「没有可用镜像」是指目录表里只剩官方源：此时装饰下载器只会给每次下载
    /// 多加一层无用转发和一行日志，直接返回传输实现更诚实。
    ///
    /// 三个注入点各自独立：目录表决定「有哪些源」，探测器决定「选哪个」，
    /// 记录仓库决定「记在哪」。默认值只用本 crate 已有的构件，宿主可逐个替换。
    fn router(&self, store: &Arc<JsonStore>) -> Result<Option<SourceRouter>, BootstrapError> {
        let catalog = self.catalog()?;
        let mirrors = catalog
            .sources()
            .iter()
            .filter(|source| !source.id().is_official())
            .count();
        if mirrors == 0 {
            tracing::debug!("目录表里没有镜像源，跳过下载源路由");
            return Ok(None);
        }
        let probe: Arc<dyn port::SourceProbe> = match &self.source_probe {
            Some(probe) => Arc::clone(probe),
            None => Arc::new(
                HttpSourceProbe::new().map_err(|err| BootstrapError::Transport(Box::new(err)))?,
            ),
        };
        let routes: Arc<dyn port::SourceRouteStore> = match &self.route_store {
            Some(routes) => Arc::clone(routes),
            None => Arc::clone(store) as Arc<dyn port::SourceRouteStore>,
        };
        Ok(Some(SourceRouter::new(Arc::new(catalog), probe, routes)))
    }

    /// 本次装配使用的目录表
    ///
    /// 显式注入优先；否则内置表 + `download-sources` 里配置的镜像前缀。
    /// 配置里的非法前缀只报警告而不失败：一个手滑的地址不该让整个平台起不来，
    /// 而它被忽略这件事必须留痕，否则用户会以为镜像生效了。
    fn catalog(&self) -> Result<domain::mirror::Catalog, BootstrapError> {
        if let Some(catalog) = &self.mirror_catalog {
            return Ok((**catalog).clone());
        }
        let mut catalog = download_mirror::builtin_catalog()
            .map_err(|err| BootstrapError::Source(Box::new(err)))?;
        if let Some(config) = &self.config {
            // 直接取原始条目：领域层按字符串做前缀匹配，不经 `Url` 往返
            // （`Url` 会把路径规范化，和用户手写的形态未必一致）
            let rejected =
                download_mirror::with_configured_mirrors(&mut catalog, &config.download_sources);
            for prefix in rejected {
                tracing::warn!(
                    prefix = %prefix,
                    "download-sources 里的地址无法作为镜像，已忽略"
                );
            }
        }
        Ok(catalog)
    }
}

/// 默认的内容来源集合：`Modrinth` 官方 + `CurseForge`
///
/// 只准备 HTTP 客户端，不打网络。换源由 [`McsupBuilder::content_sources`]
/// 覆盖；自建 / 镜像用 `ModrinthSource::builder().base_url(..)` 构造。
///
/// # 顺序
///
/// `Modrinth` 排第一，因此 `--source` 缺省时仍然在 `Modrinth` 检索与安装——
/// 项目 ID 只在同一来源内唯一，默认来源不能随注册数量漂移。`CurseForge` 只在
/// 前面没有命中时补位（`mod fix` 补装依赖时按注册顺序逐个来源查）。
///
/// # `CurseForge` 鉴权
///
/// 没有配置 `CURSEFORGE_API_KEY` 时走社区镜像（匿名可用，与官方 v1 同构）；
/// 配了就走官方地址，避免把 key 交给第三方。镜像的可用性由镜像自己负责，
/// 不在这里预探（探测失败会让整个平台起不来）。
///
/// # Errors
///
/// 来源构造失败时返回 [`BootstrapError::Source`]
pub fn default_content_sources() -> Result<Vec<Arc<dyn ContentSource>>, BootstrapError> {
    let modrinth = ModrinthSource::new()
        .map(|source| Arc::new(source) as Arc<dyn ContentSource>)
        .map_err(|err| BootstrapError::Source(Box::new(err)))?;
    let curseforge =
        curseforge_source().map(|source| Arc::new(source) as Arc<dyn ContentSource>)?;
    Ok(vec![modrinth, curseforge])
}

/// 按环境装配 `CurseForge` 来源
///
/// 内容来源与整合包来源共用同一套地址 / 鉴权口径：没配 `CURSEFORGE_API_KEY`
/// 时走匿名社区镜像，配了才切官方地址，避免把 key 交给第三方。
fn curseforge_source() -> Result<CurseForgeSource, BootstrapError> {
    let mut builder = CurseForgeSource::builder();
    if let Some(key) = std::env::var("CURSEFORGE_API_KEY")
        .ok()
        .filter(|key| !key.trim().is_empty())
    {
        builder = builder
            .base_url(provider::curseforge::OFFICIAL_API)
            .api_key(key);
    }
    builder
        .build()
        .map_err(|err| BootstrapError::Source(Box::new(err)))
}

/// 默认的整合包来源集合：`Modrinth` 官方 + `CurseForge`
///
/// 顺序即默认来源：`Modrinth` 排第一，`--source` 缺省时行为不变；
/// `CurseForge` 由 `--source curseforge` 显式选择。两者共用 `curseforge_source`
/// 的镜像 / 鉴权口径，避免同一环境变量在两处各解析一遍。
///
/// # Errors
///
/// 来源构造失败时返回 [`BootstrapError::Source`]
pub fn default_modpack_sources() -> Result<Vec<Arc<dyn ModpackSource>>, BootstrapError> {
    let modrinth = ModrinthModpackSource::new()
        .map(|source| Arc::new(source) as Arc<dyn ModpackSource>)
        .map_err(|err| BootstrapError::Source(Box::new(err)))?;
    let curseforge = curseforge_source()
        .map(CurseForgeModpackSource::from_source)
        .map(|source| Arc::new(source) as Arc<dyn ModpackSource>)?;
    Ok(vec![modrinth, curseforge])
}

/// 默认的来源集合（与 CLI 完全一致）
///
/// 这是「开箱即用能装哪些变体」的唯一口径。顺序有意义：同一变体若被注册多次，
/// [`port::ServerJarSource`] 的查找按列表顺序取第一个，因此这里每种变体只出现
/// 一次。Paper 系四个变体共用一次 [`PaperSource`] 实现，按 [`PaperProject`]
/// 参数化——这就是「不同启动方式复用、不每变体各写一套」的落地形态。
///
/// 构造只准备 HTTP 客户端，不打网络；任一来源构造失败（如 rustls provider
/// 装不上）即整体失败，不静默降级成「少几个变体」。
///
/// # Errors
///
/// 任一来源构造失败时返回 [`BootstrapError::Source`]
pub fn default_jar_sources() -> Result<Vec<Arc<dyn ServerJarSource>>, BootstrapError> {
    fn wrap<E>(
        result: Result<E, port::SourceError>,
    ) -> Result<Arc<dyn ServerJarSource>, BootstrapError>
    where
        E: ServerJarSource + 'static,
    {
        result
            .map(|source| Arc::new(source) as Arc<dyn ServerJarSource>)
            .map_err(|err| BootstrapError::Source(Box::new(err)))
    }

    let mut sources: Vec<Arc<dyn ServerJarSource>> = vec![
        wrap(MojangSource::new())?,
        wrap(FabricSource::new())?,
        wrap(ForgeSource::new())?,
        wrap(NeoForgeSource::new())?,
        wrap(PurpurSource::new())?,
        wrap(LeafSource::new())?,
        wrap(QuiltSource::new())?,
        wrap(SpongeSource::new())?,
    ];
    // Paper 系：一个实现，按项目参数化
    for project in [
        PaperProject::Paper,
        PaperProject::Folia,
        PaperProject::Velocity,
        PaperProject::Waterfall,
    ] {
        sources.push(wrap(PaperSource::new(project))?);
    }
    Ok(sources)
}

#[cfg(test)]
mod tests {
    use super::*;
    /// 内存库 + 全默认装配必须能跑通：第三方「零拼装」的验收线
    #[test]
    fn builds_with_in_memory_store() {
        let store = Arc::new(JsonStore::open_in_memory().expect("memory store"));
        let dir = std::env::temp_dir().join(format!("mcsup-bootstrap-{}", std::process::id()));
        let mcsup = McsupBuilder::new()
            .store(store)
            .build(&dir)
            .expect("bootstrap");
        // 三个仓库共用同一 store：装配后立即可查询
        assert!(mcsup.workspaces.list().expect("list").is_empty());
        assert!(mcsup.registry.list().expect("list").is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 变体能力来自注入的 `jar_sources`，默认覆盖 vanilla 与 fabric
    #[test]
    fn default_jar_sources_cover_vanilla_and_fabric() {
        let store = Arc::new(JsonStore::open_in_memory().expect("memory store"));
        let dir = std::env::temp_dir().join(format!("mcsup-bootstrap-cap-{}", std::process::id()));
        let mcsup = McsupBuilder::new()
            .store(store)
            .build(&dir)
            .expect("bootstrap");
        let variants: Vec<_> = mcsup.jar_sources.iter().map(|s| s.variant()).collect();
        assert!(
            variants.contains(&domain::server::version::ServerVariant::Vanilla),
            "{variants:?}"
        );
        assert!(
            variants.contains(&domain::server::version::ServerVariant::Fabric),
            "{variants:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 默认来源覆盖**全部**内置变体（除 `Unknown`）
    ///
    /// 这是「注册表不漏项」的断言：新增内置变体却忘了在
    /// [`default_jar_sources`] 里装配来源时，这里会直接失败。
    #[test]
    fn default_jar_sources_cover_every_builtin_variant() {
        use domain::server::variant::ServerVariant;

        let sources = default_jar_sources().expect("默认来源");
        let registered: Vec<ServerVariant> = sources.iter().map(|s| s.variant()).collect();

        // 有意的例外：
        // - `Unknown` 是历史数据兜底项，不是可安装变体
        // - 整合包变体由整合包来源承载（`default_modpack_sources`），没有
        //   `ServerJarSource`——加载器由清单决定，不由变体决定
        let non_jar = [
            ServerVariant::Unknown,
            ServerVariant::ModrinthModpack,
            ServerVariant::CurseForgeModpack,
        ];
        let mut missing: Vec<&str> = Vec::new();
        for variant in ServerVariant::builtin() {
            if !non_jar.contains(variant) && !registered.contains(variant) {
                missing.push(variant.as_str());
            }
        }
        assert!(missing.is_empty(), "缺少来源的变体：{missing:?}");

        // 整合包变体必须恰好由整合包来源覆盖
        let modpacks = default_modpack_sources().expect("默认整合包来源");
        assert!(
            !modpacks.is_empty(),
            "整合包变体没有对应来源，server create 会给出一个无法安装的选项"
        );
        assert!(
            sources.iter().all(|source| !matches!(
                source.variant(),
                ServerVariant::ModrinthModpack | ServerVariant::CurseForgeModpack
            )),
            "整合包变体不应注册 JAR 来源"
        );

        // 每种变体只注册一次：重复注册时 `pick_source` 只认第一个，
        // 第二个会变成永远走不到的死代码
        let mut seen: Vec<ServerVariant> = Vec::new();
        for variant in &registered {
            assert!(
                !seen.contains(variant),
                "变体 {} 被重复注册",
                variant.as_str()
            );
            seen.push(variant.clone());
        }
    }

    /// 来源名与变体标识的关系是**有意**分层的
    ///
    /// `name()` 是「数据来源」，`variant().as_str()` 是「服务端软件」。多数来源
    /// 二者同名（paper 来自 PaperMC），但原版的来源是 Mojang 的官网，因此
    /// `name()` 为 `mojang` 而变体为 `vanilla`。这里把这个例外钉死：不要为了让
    /// 两者一致去改任何一方，它们本来就是两个概念。
    #[test]
    fn source_names_follow_the_upstream_not_the_variant() {
        let sources = default_jar_sources().expect("默认来源");
        for source in &sources {
            let variant = source.variant();
            let name = source.name();
            if name == "mojang" {
                assert_eq!(variant, domain::server::variant::ServerVariant::Vanilla);
                continue;
            }
            assert_eq!(name, variant.as_str(), "来源名与变体标识不一致");
        }
    }
}
