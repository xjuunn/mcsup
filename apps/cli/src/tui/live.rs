//! 真实数据源：把 TUI 接到 `Mcsup` 的 service
//!
//! 读走同步 service（TUI 事件循环是阻塞的，同步读最简单可靠）：服务器列表 +
//! 实时状态 + 控制台历史 + Java 列表。动作（启动 / 停止 / 重启 / 注入命令）也
//! 走同步 lifecycle。异步操作（Java 安装、mod fix、插件安装等）后续用后台运行时
//! 接，先不在本数据源暴露。

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mcsup::bootstrap::Mcsup;
use mcsup::domain::backup::{Page, RestoreTarget, RetentionInput, SnapshotStatus};
use mcsup::domain::java::{JavaMajor, JavaPackageType};
use mcsup::domain::plugin::PluginId;
use mcsup::domain::plugin::capability::Capability;
use mcsup::domain::plugin::source::PluginSource;
use mcsup::domain::plugin::state::PluginState;
use mcsup::domain::server::artifact::{Checksum, ChecksumAlgorithm};
use mcsup::domain::server::content::ContentKind;
use mcsup::domain::server::settings::SettingKey;
use mcsup::domain::server::status::ServerStatus;
use mcsup::domain::server::version::{ServerVariant, ServerVersion, VersionId};
use mcsup::file::FileCoreInspector;
use mcsup::port::modpack::ModpackQuery;
use mcsup::port::plugin::{ArtifactOrigin, ArtifactVerifier as _, PluginRecord};
use mcsup::port::{
    CancellationToken, ProgressSink, ServerJarSource, StopSpec, TaskObserver, TaskStage,
};
use mcsup::service::{
    ApplyOptions, ConfigKey, CreateOptions, DoctorService, FixJava, InitOutcome, InstallerContext,
    LifecycleError, ListOptions, ModFixPlan, ModpackInstallOptions, ServerInstaller,
    ServerPropsService, ServerSettingsService, Severity, StartOptions, UpdatePlan,
};
use tokio::runtime::Handle;

use super::data::{DataSource, StartResult};
use super::form::Field;
use super::model::{ChoiceItem, ConsoleLine, LogLevel, RowItem, ServerView, WorkspaceView};
use super::msg::Msg;
use super::notice::{Level, Notice};
use super::tab::Tab;
use super::theme::StatusKind;
use mcsup::service::LogWatch;

/// 真实数据源
pub(crate) struct LiveSource {
    mc: Arc<Mcsup>,
    exe: PathBuf,
    /// 后台异步任务调度用
    handle: Handle,
    /// 后台结果回填到 UI
    tx: Sender<Msg>,
    /// 最近一次分析出的 mod 修复计划（服务器名 + 计划），确认后执行
    pending_fix: Arc<Mutex<Option<(String, ModFixPlan)>>>,
    /// 最近一次检查出的 mod 更新计划（服务器名 + 计划），确认后执行
    pending_update: Arc<Mutex<Option<(String, UpdatePlan)>>>,
    /// 控制台增量读取器：当前跟随的服务器名 + `LogWatch`（本地日志才支持增量）
    console_watch: Arc<Mutex<Option<(String, LogWatch)>>>,
}

impl LiveSource {
    /// 用组合根、自身可执行文件、后台运行时句柄与消息发送端构造
    pub(crate) fn new(mc: Arc<Mcsup>, exe: PathBuf, handle: Handle, tx: Sender<Msg>) -> Self {
        Self {
            mc,
            exe,
            handle,
            tx,
            pending_fix: Arc::new(Mutex::new(None)),
            pending_update: Arc::new(Mutex::new(None)),
            console_watch: Arc::new(Mutex::new(None)),
        }
    }

    fn start_options(&self) -> StartOptions {
        StartOptions {
            // TUI 不替用户同意 EULA：缺失时由 service 返回错误，界面据此弹窗确认
            accept_eula: false,
            skip_mod_check: false,
            ram_mib: None,
            supervisor_exe: self.exe.clone(),
            supervisor_args: vec![std::ffi::OsString::from("__supervise")],
        }
    }

    /// 启动并返回结构化结果（区分 EULA）
    fn run_start(&self, name: &str, accept_eula: bool) -> StartResult {
        let mut opts = self.start_options();
        opts.accept_eula = accept_eula;
        match self
            .mc
            .lifecycle
            .start(name, &opts, &mut || {}, &mut |_| {})
        {
            Ok(out) => StartResult::Ok(format!("已启动 {name}（PID {}）", out.supervisor_pid)),
            Err(LifecycleError::EulaRequired) => StartResult::EulaRequired,
            Err(err) => StartResult::Err(err.to_string()),
        }
    }
}

/// 把 service 的阶段 / 进度事件汇聚成角落看板的通知快照，经 `Msg::Notice` 送回主线程
///
/// - 事件是旁路：回调绝不 panic / 阻塞业务，`send` 失败（界面已关）直接忽略
/// - 阶段切换：更新 `stage` 文案并把字节计数归零（换阶段即换进度口径）
/// - 字节进度：写入 `done` / `total`；总量未知的阶段（安装器）保持 `None`，
///   渲染层自动降级为脉冲条
/// - 高频进度做时间节流：同一条任务约每 100ms 发一次快照（约 10 次/秒），
///   让角落进度条动画流畅；具体重绘由看板每帧的平滑过渡再做插值
struct UiTaskObserver {
    /// 任务标识（`server:<name>` / `create:<name>` …）
    key: String,
    /// 关联主体（服务器名等）；列表项据此显示加载态
    subject: Option<String>,
    /// 任务展示名（服务器名 / 插件 id 等）
    title: String,
    tx: Sender<Msg>,
    state: Mutex<ObserverState>,
}

#[derive(Default)]
struct ObserverState {
    stage: String,
    done: u64,
    total: Option<u64>,
    last_sent: Option<std::time::Instant>,
}

impl UiTaskObserver {
    fn new(key: impl Into<String>, title: impl Into<String>, tx: Sender<Msg>) -> Self {
        let this = Self {
            key: key.into(),
            subject: None,
            title: title.into(),
            tx,
            state: Mutex::new(ObserverState {
                stage: "准备中…".to_owned(),
                ..ObserverState::default()
            }),
        };
        // 立刻登记一次：让列表项 / 看板在首个阶段事件到来前就显示「进行中」，
        // 避免任务已经开始但界面还没反应的空白窗口
        this.emit(true);
        this
    }

    /// 设置关联主体（消费型，构建时链式调用）
    #[must_use]
    fn subject(mut self, subject: impl Into<String>) -> Self {
        self.subject = Some(subject.into());
        self
    }

    /// 构造当前快照并发送；`force` 为假时做约 100ms 节流
    fn emit(&self, force: bool) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        let now = std::time::Instant::now();
        if !force
            && state
                .last_sent
                .is_some_and(|last| now.duration_since(last) < Duration::from_millis(100))
        {
            return;
        }
        let mut notice =
            Notice::progress(self.key.clone(), self.title.clone(), state.stage.clone())
                .with_bytes(state.done, state.total);
        if let Some(subject) = &self.subject {
            notice = notice.with_subject(subject.clone());
        }
        state.last_sent = Some(now);
        // mpsc::Sender 的 send 不阻塞；界面已关（接收端 drop）时忽略失败
        let _ = self.tx.send(Msg::Notice(notice));
    }
}

impl ProgressSink for UiTaskObserver {
    fn on_progress(&self, transferred: u64, total: Option<u64>) {
        if let Ok(mut state) = self.state.lock() {
            state.done = transferred;
            state.total = total;
        }
        self.emit(false);
    }
}

// 安装器（Forge/NeoForge）会刷大量日志行；看板只关心阶段与字节，不逐行
// 透传到 TUI（否则会把角落刷屏）。这里保持空实现即可满足 super trait 约束。
impl mcsup::port::InstallerOutputSink for UiTaskObserver {}

impl TaskObserver for UiTaskObserver {
    fn on_stage(&self, stage: TaskStage) {
        if let Ok(mut state) = self.state.lock() {
            stage.message().clone_into(&mut state.stage);
            // 换阶段即换进度口径：字节计数归零，避免沿用上一段的 done/total
            state.done = 0;
            state.total = None;
        }
        self.emit(true);
    }
}

impl DataSource for LiveSource {
    fn workspace(&self) -> WorkspaceView {
        let name = self
            .mc
            .workspaces
            .current_workspace()
            .map_or_else(|_| "main".to_owned(), |w| w.name.as_str().to_owned());
        let sourced = self.mc.registry.list_sourced().unwrap_or_default();
        // 本地实时探测；远端状态读本地缓存，避免打开 TUI 时为远端建连/读钥匙串
        let local_names: std::collections::HashSet<String> = sourced
            .iter()
            .filter(|item| item.origin.is_local())
            .map(|item| item.value.meta.name.as_str().to_owned())
            .collect();
        let local_statuses = self.mc.lifecycle.statuses_for(&local_names).ok();
        let mut remote_statuses: std::collections::HashMap<
            String,
            Option<mcsup::port::SupervisorStatus>,
        > = std::collections::HashMap::new();
        for item in &sourced {
            if let mcsup::port::Origin::Remote(name) = &item.origin {
                for (bare, status) in crate::remote_cache::cache_for(name).decoded_statuses() {
                    remote_statuses.entry(bare).or_insert(status);
                }
            }
        }
        let servers = sourced
            .into_iter()
            .map(|sourced| {
                let origin = sourced.origin;
                let srv = sourced.value;
                let bare = srv.meta.name.as_str().to_owned();
                let origin_label = origin.as_str().to_owned();
                // 远端条目用限定名（origin/name），后续控制台 / 操作才能消歧并路由到对端
                let key = if origin.is_local() {
                    bare.clone()
                } else {
                    origin.qualify(&bare)
                };
                let live = if origin.is_local() {
                    local_statuses
                        .as_ref()
                        .and_then(|m| m.get(&bare))
                        .and_then(|r| r.as_ref().ok())
                        .and_then(|o| o.as_ref())
                } else {
                    remote_statuses
                        .get(&bare)
                        .and_then(|status| status.as_ref())
                };
                let (status, uptime) = match live {
                    Some(st) => (
                        map_status(st.status),
                        st.uptime.map(fmt_dur).unwrap_or_default(),
                    ),
                    None => (StatusKind::Stopped, String::new()),
                };
                ServerView {
                    name: key,
                    status,
                    version: srv.meta.version.as_str().to_owned(),
                    variant: srv.meta.variant.as_str().to_owned(),
                    uptime,
                    memory: "—".to_owned(),
                    players: "—".to_owned(),
                    origin: origin_label,
                }
            })
            .collect();
        WorkspaceView {
            name,
            servers,
            selected: 0,
        }
    }

    fn console(&self, server: &str) -> Vec<ConsoleLine> {
        self.mc
            .lifecycle
            .log_tail(server, 300)
            .unwrap_or_default()
            .into_iter()
            .map(to_console_line)
            .collect()
    }

    fn reset_console_watch(&self) {
        if let Ok(mut guard) = self.console_watch.lock() {
            *guard = None;
        }
    }

    fn refresh_statuses(&self, view: &mut WorkspaceView) {
        // 复用 workspace() 的实时状态采集，只把 status/uptime 回填到现有行，
        // 不重建列表——保留用户的排序、选中与行位置。
        let fresh = self.workspace();
        for srv in &mut view.servers {
            if let Some(updated) = fresh.servers.iter().find(|s| s.name == srv.name) {
                srv.status = updated.status;
                srv.uptime.clone_from(&updated.uptime);
            }
        }
    }

    fn request_console(&self, server: Option<&str>) {
        let Some(server) = server.map(str::to_owned) else {
            return;
        };
        let mc = Arc::clone(&self.mc);
        let tx = self.tx.clone();
        let watch = Arc::clone(&self.console_watch);
        self.handle.spawn_blocking(move || {
            let mut guard = watch
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            // 同一服务器的本地日志：只读增量（避免每次重读整段、也避免整表替换的闪烁）
            if let Some((name, w)) = guard.as_mut()
                && *name == server
            {
                match w.read_new() {
                    Ok(lines) => {
                        let lines = lines.into_iter().map(to_console_line).collect();
                        // 即使为空也回一条：主循环据此清除「刷新中」标记
                        let _ = tx.send(Msg::ConsoleAppend { server, lines });
                        return;
                    }
                    Err(_) => {
                        // 读取失败：丢弃增量器，回退到整段读取
                        *guard = None;
                    }
                }
            }
            // 首次或切换服务器：本地走 log_watch_tail（拿历史 + 打开增量器）；
            // 远端没有增量能力（log_watch_tail 会拒绝），回退到一次性 log_tail。
            if let Ok((history, w)) = mc.lifecycle.log_watch_tail(&server, 300) {
                *guard = Some((server.clone(), w));
                let lines = history.into_iter().map(to_console_line).collect();
                let _ = tx.send(Msg::Console {
                    server,
                    lines: Some(lines),
                });
            } else {
                *guard = None;
                let lines = mc
                    .lifecycle
                    .log_tail(&server, 300)
                    .ok()
                    .map(|ls| ls.into_iter().map(to_console_line).collect());
                let _ = tx.send(Msg::Console { server, lines });
            }
        });
    }

    fn tab_rows(&self, tab: Tab, server: Option<&str>) -> Vec<RowItem> {
        match tab {
            Tab::Servers | Tab::Help => Vec::new(),
            Tab::Java => match self.mc.java.list() {
                Ok(list) => list
                    .into_iter()
                    .map(|r| RowItem {
                        title: format!("Java {}", r.major),
                        detail: format!(
                            "{} · {} · {}",
                            r.version,
                            r.vendor.as_str(),
                            r.path.display()
                        ),
                        id: Some(r.path.display().to_string()),
                    })
                    .collect(),
                Err(err) => err_row("读取 Java 失败", &err),
            },
            Tab::Backups => match server {
                Some(name) => match self.mc.backup.list(name, Page::new(1, 50)) {
                    Ok(page) => page
                        .items
                        .into_iter()
                        .map(|s| RowItem {
                            title: s.id.to_string(),
                            detail: format!(
                                "{} · {} 文件 · {} 字节{}",
                                snapshot_status(s.status),
                                s.files,
                                s.total_bytes,
                                s.label.map_or_else(String::new, |l| format!(" · {l}"))
                            ),
                            id: Some(s.id.to_string()),
                        })
                        .collect(),
                    Err(err) => err_row("读取备份失败", &err),
                },
                None => vec![RowItem::new("未选择服务器", "先在「服务器」页选中一台")],
            },
            Tab::Plugins => match self.mc.plugins.list() {
                Ok(list) => list
                    .into_iter()
                    .map(|r| RowItem {
                        title: r.id.to_string(),
                        detail: format!(
                            "v{} · {}{}",
                            r.version,
                            if r.enabled { "已启用" } else { "已停用" },
                            if r.blocked { " · 已拉黑" } else { "" }
                        ),
                        id: Some(r.id.to_string()),
                    })
                    .collect(),
                Err(err) => err_row("读取插件失败", &err),
            },
            Tab::Remotes => match crate::config::ConfigFile::locate(None).load() {
                Ok(cfg) => cfg
                    .remotes
                    .keys()
                    .map(|name| RowItem {
                        title: name.clone(),
                        detail: "已配对远端".to_owned(),
                        id: Some(name.clone()),
                    })
                    .collect(),
                Err(err) => err_row("读取配置失败", &err),
            },
            Tab::Config => match crate::config::ConfigFile::locate(None).load() {
                Ok(cfg) => vec![
                    RowItem::new(
                        "数据目录",
                        cfg.data_dir
                            .map_or_else(|| "（默认）".to_owned(), |p| p.display().to_string()),
                    ),
                    RowItem::new(
                        "下载并发",
                        cfg.download_concurrency
                            .map_or_else(|| "（默认）".to_owned(), |n| n.to_string()),
                    ),
                    RowItem::new("远端数量", cfg.remotes.len().to_string()),
                ],
                Err(err) => err_row("读取配置失败", &err),
            },
            Tab::Mods => vec![RowItem::new("加载 Mod 列表…", "后台读取中")],
        }
    }

    fn request_mods(&self, server: Option<&str>) {
        let Some(server) = server.map(str::to_owned) else {
            return;
        };
        let mc = Arc::clone(&self.mc);
        let tx = self.tx.clone();
        self.handle.spawn(async move {
            let opts = ListOptions {
                kind: ContentKind::Mod,
                identify: false,
                source: None,
                updates: false,
            };
            let rows = match mc.mods.list(&server, opts).await {
                Ok(list) => list
                    .mods
                    .into_iter()
                    .map(|e| RowItem {
                        title: e.file.clone(),
                        detail: format!(
                            "风险 {:?}{}",
                            e.report.risk,
                            if e.report.missing_deps.is_empty() {
                                String::new()
                            } else {
                                format!(" · 缺依赖 {}", e.report.missing_deps.join("、"))
                            }
                        ),
                        id: Some(e.file),
                    })
                    .collect(),
                Err(err) => vec![RowItem::new("读取 Mod 失败", err.to_string())],
            };
            let _ = tx.send(Msg::Rows {
                tab: Tab::Mods,
                rows,
            });
        });
    }

    fn settings_form(&self, name: &str) -> Result<Vec<Field>, String> {
        let srv = self.mc.registry.get(name).map_err(|err| err.to_string())?;
        let s = &srv.meta.settings;
        Ok(vec![
            Field::text(
                "java-version",
                "Java 大版本",
                s.java_major.map_or_else(String::new, |m| m.to_string()),
            ),
            Field::text(
                "ram",
                "内存上限(MiB)",
                s.ram_mib.map_or_else(String::new, |n| n.to_string()),
            ),
            Field::choice(
                "autostart",
                "开机自启",
                s.autostart.to_string(),
                vec!["true".to_owned(), "false".to_owned()],
            ),
        ])
    }

    fn apply_settings(&self, name: &str, pairs: &[(String, String)]) -> Result<String, String> {
        let svc = ServerSettingsService::new(Arc::clone(&self.mc.registry), self.mc.java.clone());
        let mut changed = 0usize;
        for (key, value) in pairs {
            let value = value.trim();
            if value.is_empty() {
                continue;
            }
            let key = SettingKey::parse(key).map_err(|err| err.to_string())?;
            svc.set(name, key, value, &mut || {}, &mut |_| {})
                .map_err(|err| err.to_string())?;
            changed += 1;
        }
        Ok(format!("已保存 {changed} 项设置"))
    }

    fn start_server(&self, name: &str, accept_eula: bool) -> StartResult {
        self.run_start(name, accept_eula)
    }

    fn stop_server(&self, name: &str) -> Result<String, String> {
        let spec = StopSpec {
            grace: Duration::from_secs(30),
            force: false,
        };
        self.mc
            .lifecycle
            .stop(name, spec)
            .map(|_| format!("已停止 {name}"))
            .map_err(|err| err.to_string())
    }

    fn restart_server(&self, name: &str) -> Result<String, String> {
        self.stop_server(name)?;
        match self.run_start(name, false) {
            StartResult::Ok(msg) => Ok(msg),
            StartResult::EulaRequired => Err("Mojang EULA is not accepted".to_owned()),
            StartResult::Err(err) => Err(err),
        }
    }

    fn variant_choices(&self) -> Vec<String> {
        crate::bootstrap::available_variants()
            .map(|list| {
                list.into_iter()
                    .map(|v| crate::bootstrap::variant_label(&v))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn modpack_source_of(&self, label: &str) -> Option<String> {
        let available = crate::bootstrap::available_variants().ok()?;
        let variant = crate::bootstrap::variant_from_label(label, &available)?;
        crate::bootstrap::modpack_source(&variant).map(str::to_owned)
    }

    fn request_modpacks(&self, source: &str, keyword: Option<&str>) {
        let mc = Arc::clone(&self.mc);
        let tx = self.tx.clone();
        let source = source.to_owned();
        let keyword = keyword.map(str::to_owned);
        self.handle.spawn(async move {
            let result = async {
                let src = mc
                    .modpack
                    .select_source(Some(&source))
                    .map_err(|err| err.to_string())?;
                let mut query = ModpackQuery::new().page(0, 20);
                if let Some(keyword) = keyword.as_deref() {
                    query = query.keyword(keyword);
                }
                let search = src.search(&query).await.map_err(|err| err.to_string())?;
                Ok::<_, String>(
                    search
                        .hits
                        .into_iter()
                        .map(|hit| ChoiceItem {
                            id: hit.id,
                            label: hit.title,
                        })
                        .collect::<Vec<_>>(),
                )
            }
            .await;
            let (items, error) = match result {
                Ok(items) => (items, None),
                Err(error) => (Vec::new(), Some(error)),
            };
            let _ = tx.send(Msg::Modpacks {
                source,
                keyword,
                items,
                error,
            });
        });
    }

    fn request_modpack_versions(&self, source: &str, project: &str) {
        let mc = Arc::clone(&self.mc);
        let tx = self.tx.clone();
        let source = source.to_owned();
        let project = project.to_owned();
        self.handle.spawn(async move {
            let result = async {
                let src = mc
                    .modpack
                    .select_source(Some(&source))
                    .map_err(|err| err.to_string())?;
                let versions = src
                    .versions(&project)
                    .await
                    .map_err(|err| err.to_string())?;
                // 正式版优先；同一优先级里带服务端归档的排前面（与 CLI 同口径）
                let releases: Vec<_> = versions
                    .iter()
                    .filter(|v| v.is_release())
                    .cloned()
                    .collect();
                let mut pool = if releases.is_empty() {
                    versions
                } else {
                    releases
                };
                pool.sort_by_key(|v| !v.has_server_file);
                Ok::<_, String>(
                    pool.into_iter()
                        .map(|version| ChoiceItem {
                            id: version.id,
                            label: format!(
                                "{} · {}{}",
                                version.version_number,
                                version.channel,
                                if version.has_server_file {
                                    " · 服务端"
                                } else {
                                    ""
                                }
                            ),
                        })
                        .collect::<Vec<_>>(),
                )
            }
            .await;
            let (items, error) = match result {
                Ok(items) => (items, None),
                Err(error) => (Vec::new(), Some(error)),
            };
            let _ = tx.send(Msg::ModpackVersions {
                source,
                project,
                items,
                error,
            });
        });
    }

    fn request_versions(&self, variant: &str) {
        let variant = variant.to_owned();
        let tx = self.tx.clone();
        self.handle.spawn(async move {
            let result = async {
                let v = ServerVariant::parse(&variant).map_err(|err| err.to_string())?;
                let source = crate::bootstrap::source_for(&v, crate::locale::Lang::En)
                    .map_err(|err| err.to_string())?;
                let mut versions = source.versions().await.map_err(|err| err.to_string())?;
                ServerVersion::sort_display_order(&mut versions);
                Ok::<_, String>(versions.into_iter().map(|sv| sv.id.to_string()).collect())
            }
            .await;
            let msg = match result {
                Ok(versions) => Msg::Versions {
                    variant,
                    versions,
                    error: None,
                },
                Err(error) => Msg::Versions {
                    variant,
                    versions: Vec::new(),
                    error: Some(error),
                },
            };
            let _ = tx.send(msg);
        });
    }

    fn server_create(&self, name: &str, version: &str, variant: &str) {
        let mc = Arc::clone(&self.mc);
        let name = name.to_owned();
        let version = version.to_owned();
        let variant = variant.to_owned();
        let tx = self.tx.clone();
        let observer = UiTaskObserver::new(format!("create:{name}"), name.clone(), self.tx.clone())
            .subject(name.clone());
        self.handle.spawn(async move {
            let msg = match create_and_install(&mc, &name, &version, &variant, Some(&observer), &tx)
                .await
            {
                Ok(msg) => msg,
                Err(err) => format!("建服失败：{err}"),
            };
            finish_task(&tx, &format!("create:{name}"), &name, &msg);
            let _ = tx.send(Msg::Created(msg));
        });
    }

    fn server_create_modpack(&self, name: &str, source: &str, project: &str, version: &str) {
        let mc = Arc::clone(&self.mc);
        let name = name.to_owned();
        let source = source.to_owned();
        let project = project.to_owned();
        let version = version.to_owned();
        let tx = self.tx.clone();
        let observer = UiTaskObserver::new(format!("create:{name}"), name.clone(), self.tx.clone())
            .subject(name.clone());
        self.handle.spawn(async move {
            let msg = match create_modpack_and_install(
                &mc,
                &name,
                &source,
                &project,
                &version,
                Some(&observer),
                &tx,
            )
            .await
            {
                Ok(msg) => msg,
                Err(err) => format!("建服失败：{err}"),
            };
            finish_task(&tx, &format!("create:{name}"), &name, &msg);
            let _ = tx.send(Msg::Created(msg));
        });
    }

    fn remove_server(&self, name: &str, purge: bool) -> Result<String, String> {
        let cwd = std::env::current_dir().map_err(|err| err.to_string())?;
        let out = self
            .mc
            .lifecycle
            .remove_server(name, purge, &cwd)
            .map_err(|err| err.to_string())?;
        let srv = &out.server;
        Ok(if out.disk_purged() {
            format!("已删除并注销 {}", srv.meta.name)
        } else if srv.linked {
            format!("已移除链接并注销 {}（目标目录保留）", srv.meta.name)
        } else if purge {
            format!("已注销（磁盘数据本就不存在） {}", srv.meta.name)
        } else {
            format!("已注销（磁盘数据保留） {}", srv.meta.name)
        })
    }

    fn send_command(&self, server: &str, command: &str) -> Result<String, String> {
        self.mc
            .lifecycle
            .send_line(server, command)
            .map(|()| format!("已发送：{command}"))
            .map_err(|err| err.to_string())
    }

    fn mod_fix_plan(&self, server: &str, from_log: bool) {
        let mc = Arc::clone(&self.mc);
        let slot = Arc::clone(&self.pending_fix);
        let tx = self.tx.clone();
        let server = server.to_owned();
        self.handle.spawn(async move {
            let planned = if from_log {
                mc.mods
                    .plan_fix_from_log(
                        &server,
                        ContentKind::Mod,
                        crate::commands::server_mod::LOG_TAIL_LINES,
                    )
                    .await
            } else {
                mc.mods.plan_fix(&server, ContentKind::Mod).await
            };
            let msg = match planned {
                Err(err) => Msg::ModFixPlanned {
                    server,
                    summary: String::new(),
                    error: Some(err.to_string()),
                },
                Ok(plan) => {
                    let no_fix = plan.installs.is_empty()
                        && plan.removals.is_empty()
                        && plan.java.is_none();
                    if no_fix {
                        let text = if from_log {
                            if plan
                                .crash
                                .as_ref()
                                .is_some_and(mcsup::domain::mod_::CrashAttribution::is_empty)
                            {
                                "控制台日志里没有崩溃栈，无法归因（先让服务器启动失败一次，或确认日志没被清空）"
                                    .to_owned()
                            } else {
                                "崩溃栈没有指向 mods 目录里的任何文件".to_owned()
                            }
                        } else if plan.unresolved.is_empty() {
                            "没有需要修复的 mod".to_owned()
                        } else {
                            format!(
                                "没有可自动修复的问题，但有依赖找不到提供方：{}",
                                plan.unresolved.join("、")
                            )
                        };
                        Msg::Toast(text)
                    } else {
                        let summary = summarize_fix_plan(&plan, from_log);
                        let stored = if let Ok(mut guard) = slot.lock() {
                            *guard = Some((server.clone(), plan));
                            true
                        } else {
                            false
                        };
                        if stored {
                            Msg::ModFixPlanned {
                                server,
                                summary,
                                error: None,
                            }
                        } else {
                            Msg::Toast("保存修复计划失败，请重试".to_owned())
                        }
                    }
                }
            };
            let _ = tx.send(msg);
        });
    }

    fn mod_fix_apply(&self, server: &str) {
        let Ok(mut guard) = self.pending_fix.lock() else {
            let _ = self
                .tx
                .send(Msg::Toast("修复计划状态异常，请重新分析".to_owned()));
            return;
        };
        let plan = match guard.take() {
            Some((name, plan)) if name == server => plan,
            other => {
                if let Some(item) = other {
                    *guard = Some(item);
                }
                let _ = self
                    .tx
                    .send(Msg::Toast("修复计划已失效，请重新分析".to_owned()));
                return;
            }
        };
        drop(guard);
        let mc = Arc::clone(&self.mc);
        let tx = self.tx.clone();
        let server = server.to_owned();
        self.handle.spawn(async move {
            let cancel = CancellationToken::new();
            let java = apply_fix_java(&mc, &server, plan.java.as_ref(), &cancel).await;
            let msg = if let Err(err) = java {
                format!("修复失败（切换 Java）：{err}")
            } else {
                let opts = ApplyOptions {
                    allow_blocking: false,
                    progress: None,
                    cancel: &cancel,
                };
                match mc.mods.apply_fix(&server, &plan, opts).await {
                    Ok(applied) => {
                        let mut msg = format!(
                            "修复完成：补装 {} 项，移除 {} 项",
                            applied.installed.len(),
                            applied.removed.len()
                        );
                        if !applied.refused.is_empty() {
                            let _ = write!(msg, "，{} 项未完成", applied.refused.len());
                        }
                        if !applied.unresolved.is_empty() {
                            let _ = write!(msg, "，{} 项依赖无提供方", applied.unresolved.len());
                        }
                        msg
                    }
                    Err(err) => format!("修复失败：{err}"),
                }
            };
            let _ = tx.send(Msg::Toast(msg));
        });
    }

    fn mod_disable(&self, server: &str, file: &str) -> Result<String, String> {
        let relative = format!("mods/{file}");
        let done = self
            .mc
            .mods
            .disable(server, &[relative])
            .map_err(|err| err.to_string())?;
        let moved: Vec<&str> = done.moved.iter().map(|(_, to)| to.as_str()).collect();
        Ok(format!(
            "已停用 {} 个文件，移到 {}：{}",
            done.moved.len(),
            mcsup::service::DISABLED_DIR,
            moved.join("、")
        ))
    }

    fn mod_remove(&self, server: &str, file: &str) -> Result<String, String> {
        let removed = self
            .mc
            .mods
            .remove(server, file, ContentKind::Mod, false)
            .map_err(|err| err.to_string())?;
        let files: Vec<String> = removed
            .files
            .iter()
            .map(|path| path.display().to_string())
            .collect();
        Ok(format!(
            "已移除 {} 个文件：{}（可在 {} 中取回）",
            files.len(),
            files.join("、"),
            mcsup::service::TRASH_DIR
        ))
    }

    fn mod_update_plan(&self, server: &str) {
        let mc = Arc::clone(&self.mc);
        let slot = Arc::clone(&self.pending_update);
        let tx = self.tx.clone();
        let server = server.to_owned();
        self.handle.spawn(async move {
            let planned = mc
                .mods
                .plan_update(
                    &server,
                    None,
                    ListOptions {
                        kind: ContentKind::Mod,
                        identify: true,
                        source: None,
                        updates: true,
                    },
                )
                .await;
            let msg = match planned {
                Err(err) => Msg::ModUpdatePlanned {
                    server,
                    summary: String::new(),
                    error: Some(err.to_string()),
                },
                Ok(plan) if plan.items.is_empty() => Msg::Toast("没有可更新的 mod".to_owned()),
                Ok(plan) => {
                    let summary = summarize_update_plan(&plan, "更新");
                    let stored = if let Ok(mut guard) = slot.lock() {
                        *guard = Some((server.clone(), plan));
                        true
                    } else {
                        false
                    };
                    if stored {
                        Msg::ModUpdatePlanned {
                            server,
                            summary,
                            error: None,
                        }
                    } else {
                        Msg::Toast("保存更新计划失败，请重试".to_owned())
                    }
                }
            };
            let _ = tx.send(msg);
        });
    }

    fn mod_update_apply(&self, server: &str) {
        let Ok(mut guard) = self.pending_update.lock() else {
            let _ = self
                .tx
                .send(Msg::Toast("更新计划状态异常，请重新检查".to_owned()));
            return;
        };
        let plan = match guard.take() {
            Some((name, plan)) if name == server => plan,
            other => {
                if let Some(item) = other {
                    *guard = Some(item);
                }
                let _ = self
                    .tx
                    .send(Msg::Toast("更新计划已失效，请重新检查".to_owned()));
                return;
            }
        };
        drop(guard);
        let mc = Arc::clone(&self.mc);
        let tx = self.tx.clone();
        let server = server.to_owned();
        self.handle.spawn(async move {
            let cancel = CancellationToken::new();
            let opts = ApplyOptions {
                allow_blocking: false,
                progress: None,
                cancel: &cancel,
            };
            let msg = match mc.mods.apply_update(&server, &plan, opts).await {
                Ok(applied) => {
                    let mut msg = format!("已更新 {} 个 mod", applied.changes.len());
                    let removed = applied
                        .changes
                        .iter()
                        .filter(|change| change.removed.is_some())
                        .count();
                    if removed > 0 {
                        let _ = write!(msg, "（删除 {removed} 个旧文件）");
                    }
                    msg
                }
                Err(err) => format!("更新失败：{err}"),
            };
            let _ = tx.send(Msg::Toast(msg));
        });
    }

    fn mod_outdated(&self, server: &str) {
        let mc = Arc::clone(&self.mc);
        let tx = self.tx.clone();
        let server = server.to_owned();
        self.handle.spawn(async move {
            let planned = mc
                .mods
                .plan_update(
                    &server,
                    None,
                    ListOptions {
                        kind: ContentKind::Mod,
                        identify: true,
                        source: None,
                        updates: true,
                    },
                )
                .await;
            let msg = match planned {
                Err(err) => format!("检查更新失败：{err}"),
                Ok(plan) if plan.items.is_empty() => "没有可更新的 mod".to_owned(),
                Ok(plan) => summarize_update_plan(&plan, "可更新"),
            };
            let _ = tx.send(Msg::Toast(msg));
        });
    }

    fn server_version(&self, name: &str) -> Result<String, String> {
        let srv = self.mc.registry.get(name).map_err(|err| err.to_string())?;
        let core = if srv.meta.jar.is_some() {
            "核心已安装"
        } else {
            "核心未安装"
        };
        Ok(format!(
            "{name}：{} {} · {core}",
            srv.meta.variant.as_str(),
            srv.meta.version.as_str()
        ))
    }

    fn server_install(&self, name: &str) {
        let mc = Arc::clone(&self.mc);
        let tx = self.tx.clone();
        let name = name.to_owned();
        let observer = UiTaskObserver::new(format!("server:{name}"), name.clone(), self.tx.clone())
            .subject(name.clone());
        self.handle.spawn(async move {
            let msg = match reinstall_core(&mc, &name, Some(&observer)).await {
                Ok(()) => format!("已重新安装 {name} 的核心"),
                Err(err) => format!("安装核心失败：{err}"),
            };
            finish_task(&tx, &format!("server:{name}"), &name, &msg);
            let _ = tx.send(Msg::Toast(msg));
        });
    }

    fn server_link(&self, path: &str, name: &str) -> Result<String, String> {
        let path = path.trim();
        if path.is_empty() {
            return Err("目录路径不能为空".to_owned());
        }
        let name = name.trim();
        let name = (!name.is_empty()).then_some(name);
        let out = self
            .mc
            .registry
            .link(Path::new(path), name, None)
            .map_err(|err| err.to_string())?;
        Ok(if out.server.linked {
            format!(
                "已链接 {} → {}（目标 {}）",
                out.server.meta.name,
                out.server.dir.display(),
                out.target.display()
            )
        } else {
            format!(
                "已注册工作区内目录 {} → {}",
                out.server.meta.name,
                out.server.dir.display()
            )
        })
    }

    fn server_props(&self, name: &str) -> Result<String, String> {
        let svc = ServerPropsService::new(Arc::clone(&self.mc.registry));
        let report = svc.read(name).map_err(|err| err.to_string())?;
        if report.text.is_empty() {
            Ok(format!("（{} 不存在或为空）", report.path.display()))
        } else {
            Ok(report.text)
        }
    }

    fn config_keys(&self) -> Vec<ChoiceItem> {
        ConfigKey::ALL
            .iter()
            .map(|key| ChoiceItem {
                id: key.as_str().to_owned(),
                label: format!("{} — {}", key.as_str(), key.describe()),
            })
            .collect()
    }

    fn config_value(&self, key: &str) -> Result<String, String> {
        let key = ConfigKey::parse(key).ok_or_else(|| format!("未知配置键：{key}"))?;
        let cfg = crate::config::ConfigFile::locate(None)
            .load()
            .map_err(|err| err.to_string())?;
        Ok(cfg.effective(key))
    }

    fn config_set(&self, key: &str, value: &str) -> Result<String, String> {
        let key = ConfigKey::parse(key).ok_or_else(|| format!("未知配置键：{key}"))?;
        let file = crate::config::ConfigFile::locate(None);
        let mut cfg = file.load().map_err(|err| err.to_string())?;
        cfg.set(key, value).map_err(|err| err.to_string())?;
        file.save(&cfg).map_err(|err| err.to_string())?;
        Ok(format!("已设置 {} = {}", key.as_str(), cfg.effective(key)))
    }

    fn config_unset(&self, key: &str) -> Result<String, String> {
        let key = ConfigKey::parse(key).ok_or_else(|| format!("未知配置键：{key}"))?;
        let file = crate::config::ConfigFile::locate(None);
        let mut cfg = file.load().map_err(|err| err.to_string())?;
        cfg.unset(key);
        file.save(&cfg).map_err(|err| err.to_string())?;
        Ok(format!(
            "已重置 {}（生效值 {}）",
            key.as_str(),
            cfg.effective(key)
        ))
    }

    fn workspace_choices(&self) -> Result<Vec<ChoiceItem>, String> {
        let list = self.mc.workspaces.list().map_err(|err| err.to_string())?;
        Ok(list
            .into_iter()
            .map(|ws| {
                let name = ws.name.as_str().to_owned();
                let label = if ws.is_current {
                    format!("{name}（当前）")
                } else {
                    name.clone()
                };
                ChoiceItem { id: name, label }
            })
            .collect())
    }

    fn workspace_use(&self, name: &str) -> Result<String, String> {
        let ws = self
            .mc
            .workspaces
            .set_current(name)
            .map_err(|err| err.to_string())?;
        Ok(format!(
            "当前工作区已切换为 {}（{}）",
            ws.name,
            ws.path.display()
        ))
    }

    fn workspace_init(&self, name: &str, dir: &str) -> Result<String, String> {
        let name = name.trim();
        let dir = dir.trim();
        let dir = if dir.is_empty() {
            if name.is_empty() {
                return Err("使用数据目录时必须填写工作区名称".to_owned());
            }
            crate::config::platform_data_dir()
                .join("workspaces")
                .join(name)
        } else {
            PathBuf::from(dir)
        };
        let name = (!name.is_empty()).then_some(name);
        let out = self
            .mc
            .workspaces
            .init(&dir, name)
            .map_err(|err| err.to_string())?;
        Ok(match out {
            InitOutcome::Created(ws) => {
                format!("已创建并注册工作区 {}（{}）", ws.name, ws.path.display())
            }
            InitOutcome::Recovered(ws) => {
                format!("已恢复并注册工作区 {}（{}）", ws.name, ws.path.display())
            }
            InitOutcome::AlreadyRegistered(ws) => {
                format!("工作区 {} 已注册（{}）", ws.name, ws.path.display())
            }
            InitOutcome::MarkerRestored(ws) => {
                format!(
                    "已恢复工作区 {} 的标记文件（{}）",
                    ws.name,
                    ws.path.display()
                )
            }
        })
    }

    fn workspace_doctor(&self) {
        let tx = self.tx.clone();
        self.handle.spawn_blocking(move || {
            let result = (|| -> Result<String, String> {
                let store = crate::bootstrap::open_store().map_err(|err| err.to_string())?;
                let doctor = DoctorService::new(store.clone(), store);
                let report = doctor.run().map_err(|err| err.to_string())?;
                if report.is_empty() {
                    return Ok("检查通过：工作区与注册表一致".to_owned());
                }
                let mut lines = Vec::new();
                for finding in report.findings() {
                    let tag = match finding.severity() {
                        Severity::Error => "ERROR",
                        Severity::Warning => "WARN",
                    };
                    let scope = finding.workspace.as_deref().unwrap_or("(全局)");
                    lines.push(format!(
                        "[{tag}] {scope}: {}",
                        crate::i18n::check(&finding.kind, crate::locale::Lang::En)
                    ));
                    lines.push(format!(
                        "        位置：{}",
                        crate::i18n::check_location(&finding.kind, crate::locale::Lang::En)
                    ));
                    lines.push(format!(
                        "        修复：{}",
                        crate::i18n::check_fix(&finding.kind, crate::locale::Lang::En)
                    ));
                }
                Ok(lines.join("\n"))
            })();
            let msg = match result {
                Ok(body) => Msg::Info {
                    title: "工作区体检".to_owned(),
                    body,
                    error: None,
                },
                Err(err) => Msg::Info {
                    title: "工作区体检".to_owned(),
                    body: String::new(),
                    error: Some(err),
                },
            };
            let _ = tx.send(msg);
        });
    }

    fn plugin_logs(&self, id: &str) {
        let mc = Arc::clone(&self.mc);
        let tx = self.tx.clone();
        let id = id.to_owned();
        self.handle.spawn_blocking(move || {
            let result = (|| -> Result<String, String> {
                let pid = PluginId::parse(&id).map_err(|err| err.to_string())?;
                let payload = mc
                    .plugins
                    .logs(&pid, None, 500)
                    .map_err(|err| err.to_string())?;
                let lines: Vec<String> = payload
                    .get("lines")
                    .and_then(serde_json::Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .map(|line| match line {
                                serde_json::Value::String(text) => text.clone(),
                                other => other.to_string(),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if lines.is_empty() {
                    Ok("（暂无日志）".to_owned())
                } else {
                    Ok(lines.join("\n"))
                }
            })();
            let msg = match result {
                Ok(body) => Msg::Info {
                    title: format!("插件日志 · {id}"),
                    body,
                    error: None,
                },
                Err(err) => Msg::Info {
                    title: format!("插件日志 · {id}"),
                    body: String::new(),
                    error: Some(err),
                },
            };
            let _ = tx.send(msg);
        });
    }

    fn remote_reconnect(&self, name: &str) {
        let tx = self.tx.clone();
        let name = name.to_owned();
        self.handle.spawn_blocking(move || {
            let msg = match crate::commands::remote::reconnect_for_tui(&name) {
                Ok(msg) => msg,
                Err(err) => format!("重连失败：{err}"),
            };
            let _ = tx.send(Msg::Toast(msg));
        });
    }

    fn plugin_verify(&self, id: &str) {
        let mc = Arc::clone(&self.mc);
        let tx = self.tx.clone();
        let id = id.to_owned();
        self.handle.spawn_blocking(move || {
            let result = (|| -> Result<String, String> {
                let pid = PluginId::parse(&id).map_err(|err| err.to_string())?;
                let record = mc.plugins.record(&pid).map_err(|err| err.to_string())?;
                let expected = record
                    .sha256
                    .as_deref()
                    .map(|hex| Checksum::new(ChecksumAlgorithm::Sha256, hex));
                let verifier = mcsup::provider::plugin::PluginArtifactVerifier::new();
                let artifact = verifier
                    .verify_installed(&record.artifact_dir, expected.as_ref())
                    .map_err(|err| err.to_string())?;
                Ok(format!(
                    "校验通过：{} {}（sha256 {}）",
                    record.id, record.version, artifact.sha256
                ))
            })();
            let msg = match result {
                Ok(msg) => msg,
                Err(err) => format!("校验失败：{err}"),
            };
            let _ = tx.send(Msg::Toast(msg));
        });
    }

    fn remote_ping(&self, name: &str) {
        let tx = self.tx.clone();
        let name = name.to_owned();
        self.handle.spawn_blocking(move || {
            let msg = match crate::commands::remote::ping_for_tui(&name) {
                Ok(msg) => msg,
                Err(err) => format!("ping 失败：{err}"),
            };
            let _ = tx.send(Msg::Toast(msg));
        });
    }

    fn remote_probe(&self, target: &str, name: &str, code: &str, read_only: bool) {
        let target = target.to_owned();
        let name = name.to_owned();
        let code = code.to_owned();
        let tx = self.tx.clone();
        self.handle.spawn_blocking(move || {
            let msg = match crate::commands::remote::probe_for_tui(&target, &name) {
                Ok(probe) => Msg::RemoteProbed {
                    target: probe.target,
                    name: probe.name,
                    code,
                    read_only,
                    fingerprint: probe.fingerprint,
                    server_name: probe.server_name,
                    agent_version: probe.agent_version,
                    error: None,
                },
                Err(err) => Msg::RemoteProbed {
                    target,
                    name,
                    code,
                    read_only,
                    fingerprint: String::new(),
                    server_name: String::new(),
                    agent_version: String::new(),
                    error: Some(err),
                },
            };
            let _ = tx.send(msg);
        });
    }

    fn remote_enroll(
        &self,
        target: &str,
        name: &str,
        fingerprint: &str,
        code: &str,
        read_only: bool,
    ) {
        let target = target.to_owned();
        let name = name.to_owned();
        let fingerprint = fingerprint.to_owned();
        let code = code.to_owned();
        let tx = self.tx.clone();
        self.handle.spawn_blocking(move || {
            let msg = match crate::commands::remote::enroll_for_tui(
                &target,
                &name,
                &fingerprint,
                &code,
                read_only,
            ) {
                Ok(msg) => msg,
                Err(err) => format!("连接失败：{err}"),
            };
            let _ = tx.send(Msg::Toast(msg));
        });
    }

    fn backup_create(&self, server: &str) {
        let svc = self.mc.backup.clone();
        let server = server.to_owned();
        let tx = self.tx.clone();
        self.handle.spawn_blocking(move || {
            let options = CreateOptions {
                label: None,
                scope: None,
                no_reuse: false,
                flush_wait_ms: None,
            };
            let cancel = CancellationToken::new();
            let msg = match svc.create(&server, &options, &cancel) {
                Ok(out) => format!(
                    "备份完成 {}（{} 文件 · {} 字节）",
                    out.snapshot.id, out.snapshot.files, out.snapshot.total_bytes
                ),
                Err(err) => format!("备份失败：{err}"),
            };
            let _ = tx.send(Msg::Toast(msg));
        });
    }

    fn backup_delete(&self, server: &str, snapshot: &str) {
        let svc = self.mc.backup.clone();
        let server = server.to_owned();
        let snapshot = snapshot.to_owned();
        let tx = self.tx.clone();
        self.handle.spawn_blocking(move || {
            let msg = match svc.delete(&server, &snapshot) {
                Ok(out) => format!("已删除快照 {}", out.snapshot.id),
                Err(err) => format!("删除失败：{err}"),
            };
            let _ = tx.send(Msg::Toast(msg));
        });
    }

    fn backup_verify(&self, server: &str, snapshot: &str) {
        let svc = self.mc.backup.clone();
        let server = server.to_owned();
        let snapshot = snapshot.to_owned();
        let tx = self.tx.clone();
        self.handle.spawn_blocking(move || {
            let msg = match svc.verify(&server, &snapshot, &mut |_, _| {}) {
                Ok(out) if out.is_healthy() => format!("校验通过 {}", out.snapshot.id),
                Ok(out) => format!("校验发现 {} 个损坏对象", out.broken.len()),
                Err(err) => format!("校验失败：{err}"),
            };
            let _ = tx.send(Msg::Toast(msg));
        });
    }

    fn backup_prune(&self, server: &str) {
        let svc = self.mc.backup.clone();
        let server = server.to_owned();
        let tx = self.tx.clone();
        self.handle.spawn_blocking(move || {
            let msg = match svc.prune(&server, RetentionInput::default(), false) {
                Ok(out) => format!(
                    "已清理：删除 {} 快照 · 回收 {} 字节",
                    out.removed.len(),
                    out.bytes_reclaimed
                ),
                Err(err) => format!("清理失败：{err}"),
            };
            let _ = tx.send(Msg::Toast(msg));
        });
    }

    fn backup_restore(&self, server: &str, snapshot: &str) {
        let svc = self.mc.backup.clone();
        let server = server.to_owned();
        let snapshot = snapshot.to_owned();
        let tx = self.tx.clone();
        self.handle.spawn_blocking(move || {
            let cancel = CancellationToken::new();
            let msg = match svc.restore(&server, &snapshot, &RestoreTarget::InPlace, &cancel) {
                Ok(out) => format!("已恢复 {} 文件到 {}", out.files, out.destination.display()),
                Err(err) => format!("恢复失败：{err}"),
            };
            let _ = tx.send(Msg::Toast(msg));
        });
    }

    fn java_scan(&self) {
        let java = self.mc.java.clone();
        let tx = self.tx.clone();
        self.handle.spawn_blocking(move || {
            let msg = match java.scan(true, &mut |_| {}) {
                Ok(out) => format!("已扫描：登记 {} 个 Java", out.registered),
                Err(err) => format!("扫描失败：{err}"),
            };
            let _ = tx.send(Msg::Toast(msg));
        });
    }

    fn java_install(&self, major: &str, package: &str) {
        let major = match JavaMajor::parse_str(major) {
            Ok(m) => m,
            Err(err) => {
                let _ = self.tx.send(Msg::Toast(format!("Java 版本非法：{err}")));
                return;
            }
        };
        let package = if package.eq_ignore_ascii_case("jre") {
            JavaPackageType::Jre
        } else {
            JavaPackageType::Jdk
        };
        let java = self.mc.java.clone();
        let tx = self.tx.clone();
        let title = format!("Java {major} {package:?}");
        let observer = UiTaskObserver::new("java:install", title.clone(), self.tx.clone());
        self.handle.spawn(async move {
            let cancel = CancellationToken::new();
            let msg = match java
                .install(major, package, None, Some(&observer), &cancel)
                .await
            {
                Ok(_) => format!("已安装 Java {major}"),
                Err(err) => format!("安装失败：{err}"),
            };
            finish_task(&tx, "java:install", &title, &msg);
            let _ = tx.send(Msg::Toast(msg));
        });
    }

    fn java_uninstall(&self, path: &str) -> Result<String, String> {
        self.mc
            .java
            .uninstall(Path::new(path))
            .map(|_| format!("已卸载 Java：{path}"))
            .map_err(|err| err.to_string())
    }

    fn plugin_enable(&self, id: &str) -> Result<String, String> {
        let id = PluginId::parse(id).map_err(|err| err.to_string())?;
        self.mc
            .plugins
            .enable(&id)
            .map(|_| format!("已启用插件 {}", id.as_str()))
            .map_err(|err| err.to_string())
    }

    fn plugin_disable(&self, id: &str) -> Result<String, String> {
        let id = PluginId::parse(id).map_err(|err| err.to_string())?;
        self.mc
            .plugins
            .disable(&id)
            .map(|_| format!("已停用插件 {}", id.as_str()))
            .map_err(|err| err.to_string())
    }

    fn plugin_start(&self, id: &str) -> Result<String, String> {
        let id = PluginId::parse(id).map_err(|err| err.to_string())?;
        self.mc
            .plugins
            .start(&id)
            .map(|_| format!("已启动插件 {}", id.as_str()))
            .map_err(|err| err.to_string())
    }

    fn plugin_stop(&self, id: &str) -> Result<String, String> {
        let id = PluginId::parse(id).map_err(|err| err.to_string())?;
        self.mc
            .plugins
            .stop(&id, Duration::from_secs(10))
            .map(|()| format!("已停止插件 {}", id.as_str()))
            .map_err(|err| err.to_string())
    }

    fn plugin_status(&self, id: &str) -> Result<String, String> {
        let id = PluginId::parse(id).map_err(|err| err.to_string())?;
        self.mc
            .plugins
            .status(&id)
            .map(|st| format!("{}：{}", id.as_str(), plugin_state_label(st.state)))
            .map_err(|err| err.to_string())
    }

    fn plugin_install(&self, source: &str) {
        let mc = Arc::clone(&self.mc);
        let source = source.to_owned();
        let tx = self.tx.clone();
        // 安装无字节进度：角落看板显示加载态（脉冲条），完成后转终态
        let _ = tx.send(Msg::Notice(Notice::progress(
            "plugin:install",
            "安装插件",
            "拉取并安装…",
        )));
        self.handle.spawn_blocking(move || {
            let result = (|| -> Result<(String, String, Vec<ChoiceItem>, bool), String> {
                let origin = origin_from_input(&source)?;
                let outcome = mc
                    .plugins
                    .install(&origin, None, false)
                    .map_err(|err| err.to_string())?;
                let record = outcome.record;
                let pending = pending_capabilities(&record);
                let setup = mc
                    .plugins
                    .descriptor(&record.id)
                    .is_ok_and(|descriptor| descriptor.setup.is_some());
                Ok((record.id.to_string(), record.version, pending, setup))
            })();
            let msg = match result {
                Ok((id, version, pending, setup)) => Msg::PluginInstalled {
                    id,
                    version,
                    pending,
                    verb: "安装",
                    setup,
                    error: None,
                },
                Err(err) => Msg::PluginInstalled {
                    id: String::new(),
                    version: String::new(),
                    pending: Vec::new(),
                    verb: "安装",
                    setup: false,
                    error: Some(format!("安装失败：{err}")),
                },
            };
            let level = if matches!(&msg, Msg::PluginInstalled { error: Some(_), .. }) {
                Level::Error
            } else {
                Level::Success
            };
            let _ = tx.send(Msg::NoticeFinish {
                key: "plugin:install".to_owned(),
                title: "安装插件".to_owned(),
                level,
                detail: String::new(),
            });
            let _ = tx.send(msg);
        });
    }

    fn plugin_update(&self, id: &str) {
        let mc = Arc::clone(&self.mc);
        let id = id.to_owned();
        let tx = self.tx.clone();
        let _ = tx.send(Msg::Notice(Notice::progress(
            "plugin:update",
            "更新插件",
            "拉取并升级…",
        )));
        self.handle.spawn_blocking(move || {
            let result = (|| -> Result<(String, String, Vec<ChoiceItem>, bool), String> {
                let pid = PluginId::parse(&id).map_err(|err| err.to_string())?;
                let record = mc.plugins.record(&pid).map_err(|err| err.to_string())?;
                let origin = origin_from_record(record.source.as_deref())?;
                let outcome = mc
                    .plugins
                    .install_as(&pid, &origin, false)
                    .map_err(|err| err.to_string())?;
                let record = outcome.record;
                let pending = pending_capabilities(&record);
                let setup = mc
                    .plugins
                    .descriptor(&record.id)
                    .is_ok_and(|descriptor| descriptor.setup.is_some());
                Ok((record.id.to_string(), record.version, pending, setup))
            })();
            let msg = match result {
                Ok((id, version, pending, setup)) => Msg::PluginInstalled {
                    id,
                    version,
                    pending,
                    verb: "更新",
                    setup,
                    error: None,
                },
                Err(err) => Msg::PluginInstalled {
                    id: String::new(),
                    version: String::new(),
                    pending: Vec::new(),
                    verb: "更新",
                    setup: false,
                    error: Some(format!("更新失败：{err}")),
                },
            };
            let level = if matches!(&msg, Msg::PluginInstalled { error: Some(_), .. }) {
                Level::Error
            } else {
                Level::Success
            };
            let _ = tx.send(Msg::NoticeFinish {
                key: "plugin:update".to_owned(),
                title: "更新插件".to_owned(),
                level,
                detail: String::new(),
            });
            let _ = tx.send(msg);
        });
    }

    fn plugin_rollback(&self, id: &str) -> Result<String, String> {
        let id = PluginId::parse(id).map_err(|err| err.to_string())?;
        let record = self
            .mc
            .plugins
            .rollback(&id)
            .map_err(|err| err.to_string())?;
        Ok(format!("已回滚插件 {} 到 {}", record.id, record.version))
    }

    fn plugin_grant_all(&self, id: &str, caps: &[String]) -> Result<String, String> {
        let id = PluginId::parse(id).map_err(|err| err.to_string())?;
        let mut granted = Vec::with_capacity(caps.len());
        for raw in caps {
            let cap = Capability::parse(raw).map_err(|err| err.to_string())?;
            self.mc
                .plugins
                .grant(&id, cap)
                .map_err(|err| err.to_string())?;
            granted.push(cap.to_string());
        }
        if granted.is_empty() {
            Ok(format!("插件 {} 无需授权", id.as_str()))
        } else {
            Ok(format!(
                "已授权插件 {}：{}",
                id.as_str(),
                granted.join("、")
            ))
        }
    }

    fn plugin_revoke(&self, id: &str, cap: &str) -> Result<String, String> {
        let id = PluginId::parse(id).map_err(|err| err.to_string())?;
        let cap = Capability::parse(cap).map_err(|err| err.to_string())?;
        self.mc
            .plugins
            .revoke(&id, cap)
            .map_err(|err| err.to_string())?;
        Ok(format!("已撤销插件 {} 的能力 {}", id.as_str(), cap))
    }

    fn plugin_remove(&self, id: &str) -> Result<String, String> {
        let id = PluginId::parse(id).map_err(|err| err.to_string())?;
        self.mc.plugins.remove(&id).map_err(|err| err.to_string())?;
        Ok(format!("已卸载插件 {}", id.as_str()))
    }

    fn plugin_capability_choices(
        &self,
        id: &str,
        granted: bool,
    ) -> Result<Vec<ChoiceItem>, String> {
        let id = PluginId::parse(id).map_err(|err| err.to_string())?;
        let record = self.mc.plugins.record(&id).map_err(|err| err.to_string())?;
        let caps: Vec<Capability> = if granted {
            record.approved.iter().copied().collect()
        } else {
            record
                .declared_capabilities()
                .into_iter()
                .filter(|cap| !record.approved.contains(cap))
                .collect()
        };
        Ok(caps
            .into_iter()
            .map(|cap| {
                let (zh, _en) = crate::commands::plugin::capability_summary(cap);
                ChoiceItem {
                    id: cap.as_str().to_owned(),
                    label: format!("{}（{zh}）", cap.as_str()),
                }
            })
            .collect())
    }
}

/// 插件安装来源：用户输入（GitHub 链接 / URL / 本地路径）→ 产物来源
fn origin_from_input(raw: &str) -> Result<ArtifactOrigin, String> {
    let parsed = PluginSource::parse_input(raw).map_err(|err| err.to_string())?;
    origin_from_parsed(parsed, true)
}

/// 插件安装来源：记录里的来源文本 → 产物来源
fn origin_from_record(raw: Option<&str>) -> Result<ArtifactOrigin, String> {
    let raw = raw.ok_or_else(|| "该插件没有记录安装来源，请重新安装".to_owned())?;
    let parsed = PluginSource::parse_record(raw).map_err(|err| err.to_string())?;
    origin_from_parsed(parsed, false)
}

/// 领域来源转端口来源；新输入的相对本地路径按当前目录补成绝对路径
fn origin_from_parsed(parsed: PluginSource, absolutize: bool) -> Result<ArtifactOrigin, String> {
    Ok(match parsed {
        PluginSource::Local(path) => {
            let path = PathBuf::from(path);
            let path = if absolutize && !path.is_absolute() {
                std::env::current_dir()
                    .map_err(|err| format!("无法确定当前工作目录：{err}"))?
                    .join(path)
            } else {
                path
            };
            ArtifactOrigin::Local(path)
        }
        PluginSource::Url(url) => ArtifactOrigin::Url(url),
        PluginSource::Github { owner, repo, rev } => ArtifactOrigin::Github { owner, repo, rev },
    })
}

/// 安装 / 升级后仍需确认的能力（带展示说明）
fn pending_capabilities(record: &PluginRecord) -> Vec<ChoiceItem> {
    record
        .declared_capabilities()
        .into_iter()
        .filter(|cap| cap.risk().needs_approval() && !record.approved.contains(cap))
        .map(|cap| {
            let (zh, _en) = crate::commands::plugin::capability_summary(cap);
            ChoiceItem {
                id: cap.as_str().to_owned(),
                label: format!("{}（{zh}）", cap.as_str()),
            }
        })
        .collect()
}

/// 修复计划摘要（确认浮层展示）
fn summarize_fix_plan(plan: &ModFixPlan, from_log: bool) -> String {
    let mut lines = Vec::new();
    if from_log {
        lines.push("来源：启动日志归因".to_owned());
    }
    if !plan.installs.is_empty() {
        let titles: Vec<String> = plan
            .installs
            .iter()
            .map(|item| item.title.clone())
            .collect();
        lines.push(format!(
            "补装 {} 项：{}",
            plan.installs.len(),
            preview_list(&titles)
        ));
    }
    if !plan.removals.is_empty() {
        let files: Vec<String> = plan
            .removals
            .iter()
            .map(|item| item.file.display().to_string())
            .collect();
        lines.push(format!(
            "移除 {} 项：{}",
            plan.removals.len(),
            preview_list(&files)
        ));
    }
    if let Some(java) = &plan.java {
        lines.push(format!(
            "切换 Java 到 {}（未安装时会先安装）",
            java.required
        ));
    }
    if !plan.unresolved.is_empty() {
        lines.push(format!(
            "无法自动修复的依赖：{}",
            preview_list(&plan.unresolved)
        ));
    }
    lines.join("\n")
}

/// 列表预览：最多展示前 5 项，其余折叠成「等 N 项」
fn preview_list(items: &[String]) -> String {
    const LIMIT: usize = 5;
    if items.len() <= LIMIT {
        items.join("、")
    } else {
        format!("{} 等 {} 项", items[..LIMIT].join("、"), items.len())
    }
}

/// 更新计划摘要（确认浮层 / 过时列表展示）
fn summarize_update_plan(plan: &UpdatePlan, label: &str) -> String {
    let items: Vec<String> = plan
        .items
        .iter()
        .map(|item| {
            format!(
                "{}（{} → {}）",
                item.file, item.from_version, item.to_version
            )
        })
        .collect();
    let mut lines = vec![format!(
        "{label} {} 项：{}",
        plan.items.len(),
        preview_list(&items)
    )];
    if !plan.skipped.is_empty() {
        lines.push(format!(
            "跳过 {} 项（无法判断是否有更新）",
            plan.skipped.len()
        ));
    }
    lines.join("\n")
}

/// 按已注册的变体与版本重新安装核心
async fn reinstall_core(
    mc: &Mcsup,
    name: &str,
    observer: Option<&dyn TaskObserver>,
) -> Result<(), String> {
    let srv = mc.registry.get(name).map_err(|err| err.to_string())?;
    let variant = srv.meta.variant.clone();
    let version_id = VersionId::new(srv.meta.version.as_str().to_owned());
    let source = crate::bootstrap::source_for(&variant, crate::locale::Lang::En)
        .map_err(|err| err.to_string())?;
    install_core(mc, name, &version_id, source, variant, observer).await
}

/// 执行修复计划里的 Java 切换：缺运行时先安装，再绑定服务端属性
async fn apply_fix_java(
    mc: &Mcsup,
    server: &str,
    java: Option<&FixJava>,
    cancel: &CancellationToken,
) -> Result<(), String> {
    let Some(java) = java else {
        return Ok(());
    };
    let java_svc = mc.java.clone();
    let runtimes =
        tokio::task::spawn_blocking(move || java_svc.list_or_scan(&mut || {}, &mut |_| {}))
            .await
            .map_err(|err| err.to_string())?
            .map_err(|err| err.to_string())?;
    let majors: Vec<JavaMajor> = runtimes.iter().map(|runtime| runtime.major).collect();
    let choice = mcsup::domain::java::select_java_major(java.required, &majors);
    if !choice.installed {
        mc.java
            .install(choice.major, JavaPackageType::Jdk, None, None, cancel)
            .await
            .map_err(|err| err.to_string())?;
    }
    let settings = ServerSettingsService::new(Arc::clone(&mc.registry), mc.java.clone());
    settings
        .set(
            server,
            SettingKey::JavaVersion,
            &choice.major.to_string(),
            &mut || {},
            &mut |_| {},
        )
        .map_err(|err| err.to_string())?;
    Ok(())
}

/// 登记服务器并下载 / 布置核心（后台任务）
///
/// 复用 CLI 同一套组合根（`bootstrap`）与 service：登记走 `registry.create`，
/// 核心走 `lifecycle.install_jar_checked`。失败时服务器可能已登记（与 CLI 口径
/// 一致：不回滚，可用 `server install` 重试），提示里如实说明。
async fn create_and_install(
    mc: &Mcsup,
    name: &str,
    version: &str,
    variant: &str,
    observer: Option<&dyn TaskObserver>,
    tx: &Sender<Msg>,
) -> Result<String, String> {
    let variant = ServerVariant::parse(variant).map_err(|err| err.to_string())?;
    let version = if version.eq_ignore_ascii_case("lts") {
        "latest".to_owned()
    } else {
        version.trim().to_owned()
    };
    let version_id = VersionId::new(version);

    // 1. 登记（当前工作区）
    mc.registry
        .create(None, name, &version_id, variant.clone(), None)
        .map_err(|err| err.to_string())?;
    // 登记完成即刻通知界面重读列表：新行在安装期间就出现，列表项可显示加载态
    let _ = tx.send(Msg::WorkspaceReload);

    // 2. 布置核心：来源 / 下载器 / 安装器与 CLI 同一份组合根
    let source = crate::bootstrap::source_for(&variant, crate::locale::Lang::En)
        .map_err(|err| err.to_string())?;
    match install_core(mc, name, &version_id, source, variant.clone(), observer).await {
        Ok(()) => Ok(format!("已创建服务器 {name}（{variant} {version_id}）")),
        Err(err) => Err(format!(
            "已登记 {name}，但核心安装失败：{err}（可重试 `server install`）"
        )),
    }
}

/// 整合包暂存目录序号：同进程多次创建之间互不覆盖
static MODPACK_STAGE_SEQ: AtomicU64 = AtomicU64::new(0);

/// 用整合包新建服务器（后台任务）
///
/// 与 CLI `server create --modpack` 同序：先取回清单拿 MC 版本与加载器（此时
/// 只为元数据、不补全成员），登记服务器，再装固定版本的加载器核心、铺
/// overrides、按清单下载文件。暂存目录用本次任务私有的临时目录，结束后清理，
/// 不复用全局 `modpack-staging`，避免与同时在跑的 CLI 互相删除。
async fn create_modpack_and_install(
    mc: &Mcsup,
    name: &str,
    source: &str,
    project: &str,
    version: &str,
    observer: Option<&dyn TaskObserver>,
    tx: &Sender<Msg>,
) -> Result<String, String> {
    // 同进程可能先后 / 并发创建多个整合包，暂存目录按序号区分，避免互相清理
    let seq = MODPACK_STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
    let staged =
        std::env::temp_dir().join(format!("mcsup-tui-modpack-{}-{seq}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staged);
    let cancel = CancellationToken::new();

    let setup = async {
        let prepared = mc
            .modpack
            .prepare(
                project,
                ModpackInstallOptions::new(&staged)
                    .source(source)
                    .version(version)
                    .metadata_only(),
                &cancel,
            )
            .await
            .map_err(|err| err.to_string())?;
        let minecraft = prepared
            .minecraft_version()
            .map_err(|err| err.to_string())?
            .to_owned();
        let variant = prepared.require_loader().map_err(|err| err.to_string())?;
        let version_id = VersionId::new(minecraft);
        let srv = mc
            .registry
            .create(None, name, &version_id, variant.clone(), None)
            .map_err(|err| err.to_string())?;
        // 登记完成即刻通知界面重读列表：新行在安装期间出现，可显示加载态
        let _ = tx.send(Msg::WorkspaceReload);
        Ok::<_, String>((prepared, version_id, variant, srv))
    }
    .await;
    let (prepared, version_id, variant, srv) = match setup {
        Ok(setup) => setup,
        Err(err) => {
            let _ = std::fs::remove_dir_all(&staged);
            return Err(err);
        }
    };

    let install = async {
        // 清单写明了加载器版本就固定它，否则退回默认来源
        let core = match prepared.index.loader() {
            Some((_loader, pinned)) => {
                crate::bootstrap::source_for_pinned(&variant, pinned, crate::locale::Lang::En)
            }
            None => crate::bootstrap::source_for(&variant, crate::locale::Lang::En),
        }
        .map_err(|err| err.to_string())?;
        stage(observer, TaskStage::Extracting);
        install_core(mc, name, &version_id, core, variant.clone(), observer).await?;

        // 复用第一步取回的归档，整包只下一次
        stage(observer, TaskStage::Applying);
        let prepared = mc
            .modpack
            .prepare(
                project,
                ModpackInstallOptions::new(&srv.dir)
                    .source(source)
                    .version(version)
                    .archive(&prepared.archive_path),
                &cancel,
            )
            .await
            .map_err(|err| err.to_string())?;
        // 进度接到右下角看板：整合包按清单批量下载，进度按整包口径收敛
        let progress = observer.map(|o| o as &dyn ProgressSink);
        let applied = mc
            .modpack
            .apply(&prepared, &srv.dir, progress, &cancel)
            .await
            .map_err(|err| err.to_string())?;
        Ok::<_, String>(applied.file_count)
    }
    .await;

    let _ = std::fs::remove_dir_all(&staged);
    let _ = std::fs::remove_dir_all(srv.dir.join("modpack-staging"));

    match install {
        Ok(files) => Ok(format!("已创建整合包服务器 {name}（{files} 个文件）")),
        Err(err) => Err(format!(
            "已登记 {name}，但整合包布置失败：{err}（可重试 `server install`）"
        )),
    }
}

/// 安装服务端核心（来源 + 下载器 + 安装器）
///
/// 普通变体与整合包共用：整合包把清单声明的加载器版本固定成来源后走同一条
/// 安装路径，安装器运行与 Java 选择因此只有一份实现。
async fn install_core(
    mc: &Mcsup,
    name: &str,
    version_id: &VersionId,
    source: Arc<dyn ServerJarSource>,
    variant: ServerVariant,
    observer: Option<&dyn TaskObserver>,
) -> Result<(), String> {
    let downloader = Arc::new(crate::bootstrap::build_downloader().map_err(|err| err.to_string())?);
    let installer = ServerInstaller::new(source, downloader);
    let inspector = FileCoreInspector::new();
    let installer_ctx = if variant.needs_installer() {
        let java_bin = mc
            .lifecycle
            .installer_java_bin(name, &mut || {}, &mut |_| {})
            .map_err(|err| err.to_string())?;
        Some(InstallerContext {
            java_bin,
            runner: Arc::new(mcsup::runtime::LocalInstallerRunner::new()),
        })
    } else {
        None
    };
    let cancel = CancellationToken::new();
    mc.lifecycle
        .install_jar_checked(
            name,
            version_id,
            &installer,
            &inspector,
            installer_ctx.as_ref(),
            observer,
            &cancel,
        )
        .await
        .map_err(|err| err.to_string())?;
    Ok(())
}

/// 向观察者发一个阶段标记（整合包编排里 `install_core` / `apply` 不自带阶段）
fn stage(observer: Option<&dyn TaskObserver>, stage: TaskStage) {
    if let Some(observer) = observer {
        observer.on_stage(stage);
    }
}

/// 任务收尾：按结果向角落看板发终态（成功 / 失败），让角落给出结论再消失
///
/// 若任务从未登记（极少见：在首个阶段事件前就失败）也补一条终态消息，保证失败
/// 不会因为「看板里没有这条」而被静默吞掉。
fn finish_task(tx: &Sender<Msg>, key: &str, title: &str, message: &str) {
    let level = if message.contains("失败") {
        Level::Error
    } else {
        Level::Success
    };
    let _ = tx.send(Msg::NoticeFinish {
        key: key.to_owned(),
        title: title.to_owned(),
        level,
        detail: message.to_owned(),
    });
}

/// 一行原始日志 → TUI 控制台行（级别按关键字粗识别）
fn to_console_line(line: String) -> ConsoleLine {
    ConsoleLine {
        time: String::new(),
        level: LogLevel::parse(&line),
        text: line,
    }
}

fn map_status(status: ServerStatus) -> StatusKind {
    match status {
        ServerStatus::Running => StatusKind::Running,
        ServerStatus::Starting => StatusKind::Starting,
        ServerStatus::Stopping => StatusKind::Stopping,
        ServerStatus::Crashed => StatusKind::Crashed,
        _ => StatusKind::Stopped,
    }
}

fn fmt_dur(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 86_400 {
        format!("{}d {}h", s / 86_400, (s % 86_400) / 3_600)
    } else if s >= 3_600 {
        format!("{}h {}m", s / 3_600, (s % 3_600) / 60)
    } else if s >= 60 {
        format!("{}m", s / 60)
    } else {
        format!("{s}s")
    }
}

fn err_row(title: &str, err: &dyn std::fmt::Display) -> Vec<RowItem> {
    vec![RowItem::new(title, err.to_string())]
}

fn snapshot_status(status: SnapshotStatus) -> &'static str {
    match status {
        SnapshotStatus::Complete => "完成",
        SnapshotStatus::InProgress => "写入中",
        SnapshotStatus::Failed => "失败",
        _ => "未知",
    }
}

fn plugin_state_label(state: PluginState) -> &'static str {
    match state {
        PluginState::PendingApproval => "待确认能力",
        PluginState::Disabled => "已停用",
        PluginState::Starting => "启动中",
        PluginState::Running => "运行中",
        PluginState::Degraded => "降级",
        PluginState::Stopping => "停止中",
        PluginState::Stopped => "已停止",
        PluginState::Failed => "失败",
        PluginState::Updating => "更新中",
        _ => "未知",
    }
}
