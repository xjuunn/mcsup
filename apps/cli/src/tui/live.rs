//! 真实数据源：把 TUI 接到 `Mcsup` 的 service
//!
//! 读走同步 service（TUI 事件循环是阻塞的，同步读最简单可靠）：服务器列表 +
//! 实时状态 + 控制台历史 + Java 列表。动作（启动 / 停止 / 重启 / 注入命令）也
//! 走同步 lifecycle。异步操作（Java 安装、mod fix、插件安装等）后续用后台运行时
//! 接，先不在本数据源暴露。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::Duration;

use mcsup::bootstrap::Mcsup;
use mcsup::domain::backup::{Page, RestoreTarget, RetentionInput, SnapshotStatus};
use mcsup::domain::java::{JavaMajor, JavaPackageType};
use mcsup::domain::plugin::PluginId;
use mcsup::domain::plugin::state::PluginState;
use mcsup::domain::server::content::ContentKind;
use mcsup::domain::server::settings::SettingKey;
use mcsup::domain::server::status::ServerStatus;
use mcsup::domain::server::version::{ServerVariant, ServerVersion, VersionId};
use mcsup::file::FileCoreInspector;
use mcsup::port::{CancellationToken, StopSpec};
use mcsup::service::{
    CreateOptions, InstallerContext, LifecycleError, ListOptions, ServerInstaller,
    ServerSettingsService, StartOptions,
};
use tokio::runtime::Handle;

use super::data::{DataSource, StartResult};
use super::form::Field;
use super::model::{ConsoleLine, LogLevel, RowItem, ServerView, WorkspaceView};
use super::msg::Msg;
use super::tab::Tab;
use super::theme::StatusKind;

/// 真实数据源
pub(crate) struct LiveSource {
    mc: Arc<Mcsup>,
    exe: PathBuf,
    /// 后台异步任务调度用
    handle: Handle,
    /// 后台结果回填到 UI
    tx: Sender<Msg>,
}

impl LiveSource {
    /// 用组合根、自身可执行文件、后台运行时句柄与消息发送端构造
    pub(crate) fn new(mc: Arc<Mcsup>, exe: PathBuf, handle: Handle, tx: Sender<Msg>) -> Self {
        Self {
            mc,
            exe,
            handle,
            tx,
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

impl DataSource for LiveSource {
    fn workspace(&self) -> WorkspaceView {
        let name = self
            .mc
            .workspaces
            .current_workspace()
            .map_or_else(|_| "main".to_owned(), |w| w.name.as_str().to_owned());
        let statuses = self.mc.lifecycle.statuses().ok();
        let servers = self
            .mc
            .registry
            .list()
            .unwrap_or_default()
            .into_iter()
            .map(|srv| {
                let key = srv.meta.name.as_str().to_owned();
                let live = statuses
                    .as_ref()
                    .and_then(|m| m.get(&key))
                    .and_then(|r| r.as_ref().ok())
                    .and_then(|o| o.as_ref());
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
                    origin: "local".to_owned(),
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
            .log_watch_tail(server, 300)
            .map(|(history, _watch)| history)
            .unwrap_or_default()
            .into_iter()
            .map(|line| ConsoleLine {
                time: String::new(),
                level: LogLevel::parse(&line),
                text: line,
            })
            .collect()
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
                        title: e.file,
                        detail: format!(
                            "风险 {:?}{}",
                            e.report.risk,
                            if e.report.missing_deps.is_empty() {
                                String::new()
                            } else {
                                format!(" · 缺依赖 {}", e.report.missing_deps.join("、"))
                            }
                        ),
                        id: None,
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
                    .filter(|v| !crate::bootstrap::is_modpack(v))
                    .map(|v| v.as_str().to_owned())
                    .collect()
            })
            .unwrap_or_default()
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
        self.handle.spawn(async move {
            let msg = match create_and_install(&mc, &name, &version, &variant).await {
                Ok(msg) => msg,
                Err(err) => format!("建服失败：{err}"),
            };
            let _ = tx.send(Msg::Created(msg));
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
        self.handle.spawn(async move {
            let cancel = CancellationToken::new();
            let msg = match java.install(major, package, None, None, &cancel).await {
                Ok(_) => format!("已安装 Java {major}"),
                Err(err) => format!("安装失败：{err}"),
            };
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

    // 2. 布置核心：来源 / 下载器 / 安装器与 CLI 同一份组合根
    let setup = async {
        let source = crate::bootstrap::source_for(&variant, crate::locale::Lang::En)
            .map_err(|err| err.to_string())?;
        let downloader = Arc::new(crate::bootstrap::build_downloader().map_err(|e| e.to_string())?);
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
                &version_id,
                &installer,
                &inspector,
                installer_ctx.as_ref(),
                None,
                &cancel,
            )
            .await
            .map_err(|err| err.to_string())
    }
    .await;

    match setup {
        Ok(_) => Ok(format!("已创建服务器 {name}（{variant} {version_id}）")),
        Err(err) => Err(format!(
            "已登记 {name}，但核心安装失败：{err}（可重试 `server install`）"
        )),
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
