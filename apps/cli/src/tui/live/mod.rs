//! 真实数据源：把 TUI 接到 `Mcsup` 的 service
//!
//! 读走同步 service（TUI 事件循环是阻塞的，同步读最简单可靠）：服务器列表 +
//! 实时状态 + 控制台历史 + Java 列表。动作（启动 / 停止 / 重启 / 注入命令）也
//! 走同步 lifecycle；耗时操作经后台 tokio 任务与消息通道回填 UI。

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mcsup::bootstrap::Mcsup;
use mcsup::domain::backup::{
    BackupKind, Page, RestoreTarget, RetentionInput, SnapshotStatus, SnapshotSummary,
};
use mcsup::domain::java::{JavaMajor, JavaPackageType};
use mcsup::domain::mod_::{FitVerdict, Risk};
use mcsup::domain::plugin::PluginId;
use mcsup::domain::plugin::capability::Capability;
use mcsup::domain::plugin::source::PluginSource;
use mcsup::domain::plugin::state::PluginState;
use mcsup::domain::server::artifact::{Checksum, ChecksumAlgorithm};
use mcsup::domain::server::content::{ContentKind, UpdateDecision};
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
    ApplyOptions, ConfigKey, CreateOptions, DoctorService, FixJava, InitOutcome, InstallPlan,
    InstallSpec, InstallerContext, LifecycleError, ListOptions, ModEntry, ModFixPlan,
    ModpackInstallOptions, ServerInstaller, ServerSettingsService, Severity, StartOptions,
    UpdatePlan,
};
use tokio::runtime::Handle;

use super::data::{DataSource, StartResult};
use super::form::Field;
use super::model::{
    ChoiceItem, ConsoleLine, LogLevel, ModFit, ModRisk, ModRow, RowItem, ServerView,
    UninstalledMod, WorkspaceView, mod_homepage,
};
use super::msg::{Msg, PluginVerb, StatusUpdate};
use super::notice::{Level, Notice};
use super::tab::Tab;
use super::theme::StatusKind;
use crate::i18n::{pick, task_stage};
use crate::locale::Lang;
use mcsup::backend::remote::RemoteMembers;
use mcsup::service::LogWatch;

mod helpers;
mod lifecycle;
mod observer;

use helpers::{
    CreateLocation, apply_fix_java, create_and_install, create_modpack_and_install,
    create_remote_and_install, create_remote_modpack_and_install, err_row, finish_task,
    live_statuses, origin_from_input, origin_from_record, pending_capabilities, plugin_state_label,
    resolve_create_location, snapshot_status, summarize_fix_plan, summarize_update_plan,
    to_console_line,
};
use lifecycle::{run_restart, run_start, run_stop};
use observer::UiTaskObserver;

/// 真实数据源
pub(crate) struct LiveSource {
    mc: Arc<Mcsup>,
    /// 已配对远端成员（建服 / 安装按工作区来源路由到远端写接口）
    members: RemoteMembers,
    exe: PathBuf,
    /// 后台异步任务调度用
    handle: Handle,
    /// 后台结果回填到 UI
    tx: Sender<Msg>,
    /// 最近一次分析出的 mod 修复计划（服务器名 + 计划），确认后执行
    pending_fix: Arc<Mutex<Option<(String, ModFixPlan)>>>,
    /// 最近一次检查出的 mod 更新计划（服务器名 + 计划），确认后执行
    pending_update: Arc<Mutex<Option<(String, UpdatePlan)>>>,
    /// 最近一次解析出的 mod 添加计划（服务器名 + 计划），确认后执行
    pending_add: Arc<Mutex<Option<(String, InstallPlan)>>>,
    /// 界面语言（渲染面向用户的提示用）
    lang: Lang,
    /// 控制台增量读取器：当前跟随的服务器名 + `LogWatch`（本地日志才支持增量）
    console_watch: Arc<Mutex<Option<(String, LogWatch)>>>,
    /// 生命周期操作按服务器串行化：启动进行中收到的停止请求排在启动之后执行，
    /// 避免 supervisor 尚未拉起时停止直接返回「已停止」而启动继续完成。
    lifecycle_locks: Mutex<std::collections::HashMap<String, Arc<Mutex<()>>>>,
}

impl LiveSource {
    /// 用组合根、自身可执行文件、后台运行时句柄、消息发送端与界面语言构造
    pub(crate) fn new(
        mc: Arc<Mcsup>,
        members: RemoteMembers,
        exe: PathBuf,
        handle: Handle,
        tx: Sender<Msg>,
        lang: Lang,
    ) -> Self {
        Self {
            mc,
            members,
            exe,
            handle,
            tx,
            pending_fix: Arc::new(Mutex::new(None)),
            pending_update: Arc::new(Mutex::new(None)),
            pending_add: Arc::new(Mutex::new(None)),
            lang,
            console_watch: Arc::new(Mutex::new(None)),
            lifecycle_locks: Mutex::new(std::collections::HashMap::new()),
        }
    }

    /// 按当前语言取双语文本
    fn pick(&self, zh: impl Into<String>, en: impl Into<String>) -> String {
        pick(self.lang, zh, en)
    }

    /// 取某台服务器的生命周期互斥锁（同服务器的启动 / 停止 / 重启按请求顺序串行）
    fn lifecycle_lock(&self, name: &str) -> Arc<Mutex<()>> {
        let mut locks = self
            .lifecycle_locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Arc::clone(
            locks
                .entry(name.to_owned())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }

    /// 后台初始化远端工作区：立即返回「正在…」，完成后经消息通道回填结果并刷新
    fn start_remote_workspace_init(
        &self,
        remote: &mcsup::port::RemoteName,
        name: &str,
        dir: &str,
    ) -> Result<String, String> {
        let member = self.members.get(remote).cloned().ok_or_else(|| {
            self.pick(
                format!("远端 {remote} 未连接或未配对"),
                format!("remote {remote} is not connected or paired"),
            )
        })?;
        if dir.is_empty() {
            return Err(self.pick(
                "远端初始化工作区需要填写对端目录路径",
                "remote workspace init requires a directory path on the peer",
            ));
        }
        let remote_name = member.name.as_str().to_owned();
        let dir = dir.to_owned();
        let name = (!name.is_empty()).then(|| name.to_owned());
        let tx = self.tx.clone();
        let lang = self.lang;
        self.handle.spawn_blocking(move || {
            let msg = match member.workspaces.init(Path::new(&dir), name.as_deref()) {
                Ok(ws) => Msg::Refreshed(pick(
                    lang,
                    format!(
                        "已在远端 {} 创建工作区 {}（{}）",
                        member.name,
                        ws.name,
                        ws.path.display()
                    ),
                    format!(
                        "created workspace {} on remote {} ({})",
                        ws.name,
                        member.name,
                        ws.path.display()
                    ),
                )),
                Err(err) => Msg::Toast(pick(
                    lang,
                    format!("在远端 {} 创建工作区失败：{err}", member.name),
                    format!(
                        "failed to create workspace on remote {}: {err}",
                        member.name
                    ),
                )),
            };
            let _ = tx.send(msg);
        });
        Ok(self.pick(
            format!("正在远端 {remote_name} 创建工作区…"),
            format!("creating workspace on remote {remote_name}…"),
        ))
    }

    /// 本地初始化工作区
    fn workspace_init_local(&self, name: &str, dir: &str) -> Result<String, String> {
        let dir = if dir.is_empty() {
            if name.is_empty() {
                return Err(self.pick(
                    "使用数据目录时必须填写工作区名称",
                    "a workspace name is required when using the data directory",
                ));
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
            InitOutcome::Created(ws) => self.pick(
                format!("已创建并注册工作区 {}（{}）", ws.name, ws.path.display()),
                format!(
                    "created and registered workspace {} ({})",
                    ws.name,
                    ws.path.display()
                ),
            ),
            InitOutcome::Recovered(ws) => self.pick(
                format!("已恢复并注册工作区 {}（{}）", ws.name, ws.path.display()),
                format!(
                    "recovered and registered workspace {} ({})",
                    ws.name,
                    ws.path.display()
                ),
            ),
            InitOutcome::AlreadyRegistered(ws) => self.pick(
                format!("工作区 {} 已注册（{}）", ws.name, ws.path.display()),
                format!(
                    "workspace {} already registered ({})",
                    ws.name,
                    ws.path.display()
                ),
            ),
            InitOutcome::MarkerRestored(ws) => self.pick(
                format!(
                    "已恢复工作区 {} 的标记文件（{}）",
                    ws.name,
                    ws.path.display()
                ),
                format!(
                    "restored the marker file of workspace {} ({})",
                    ws.name,
                    ws.path.display()
                ),
            ),
        })
    }
}

#[allow(clippy::too_many_lines)]
fn mod_row_from_entry(entry: ModEntry) -> ModRow {
    let report = &entry.report;
    let capability = &report.capability;
    let local_name = capability.name.clone().filter(|name| {
        let trimmed = name.trim();
        !(trimmed.is_empty()
            || (trimmed.starts_with("${") && trimmed.ends_with('}') && trimmed.len() > 3))
    });
    let name = local_name
        .or_else(|| entry.identity.as_ref().and_then(|id| id.title.clone()))
        .unwrap_or_else(|| entry.file.clone());
    let loaders = if capability.loaders.is_empty() {
        "—".to_owned()
    } else {
        capability
            .loaders
            .iter()
            .map(|loader| loader.as_str())
            .collect::<Vec<_>>()
            .join("/")
    };
    let mc = if capability.mc_versions.raw.trim().is_empty() {
        "*".to_owned()
    } else {
        capability.mc_versions.raw.clone()
    };
    let risk = match report.risk {
        Risk::Ok => ModRisk::Ok,
        Risk::Review => ModRisk::Review,
        Risk::Blocking => ModRisk::Blocking,
    };
    let fit = report.fit.as_ref().map(|fit| match fit.verdict {
        FitVerdict::Installable => ModFit::Installable,
        FitVerdict::Unclear => ModFit::Unclear,
        FitVerdict::Rejected => ModFit::Rejected,
    });
    let fit_issues = report
        .fit
        .as_ref()
        .map(|fit| fit.issues.iter().map(|i| i.detail.clone()).collect())
        .unwrap_or_default();
    let dependencies = capability
        .depends
        .iter()
        .filter(|dep| dep.id != "minecraft" && dep.id != "java")
        .map(|dep| {
            let range = dep.version_range.trim();
            let mut text = dep.id.clone();
            if !range.is_empty() {
                text.push(' ');
                text.push_str(range);
            }
            if !dep.mandatory {
                text.push_str(" (?)");
            }
            text
        })
        .collect();
    let depends = capability
        .depends
        .iter()
        .filter(|dep| {
            dep.mandatory
                && dep.side.applies_to_server()
                && dep.id != "minecraft"
                && dep.id != "java"
        })
        .map(|dep| dep.id.clone())
        .collect();
    let provides = capability.provided_ids();
    let project = entry.identity.as_ref().and_then(|identity| {
        identity
            .title
            .clone()
            .or_else(|| identity.slug.clone())
            .or_else(|| Some(identity.project_id.clone()))
    });
    let homepage = entry.homepage.clone().or_else(|| {
        entry.identity.as_ref().and_then(|identity| {
            mod_homepage(
                identity.source.as_deref(),
                identity.slug.as_deref(),
                &identity.project_id,
            )
        })
    });
    let update = match &entry.update {
        Some(UpdateDecision::Available { version_number, .. }) => Some(version_number.clone()),
        _ => None,
    };
    ModRow {
        file: entry.file,
        name,
        mod_id: capability.id.clone(),
        version: capability
            .version
            .clone()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| "—".to_owned()),
        loaders,
        mc,
        java: capability.java_required.or(capability.java_compiled),
        risk,
        fit,
        fit_issues,
        missing_deps: report.missing_deps.clone(),
        dependencies,
        depends,
        provides,
        project,
        homepage,
        update,
    }
}

fn skipped_reason_label(reason: &str, lang: Lang) -> String {
    match reason {
        "client_only" => pick(
            lang,
            "仅客户端 Mod（服务端不需要）",
            "client-only mod (not needed on server)",
        ),
        "server_unsupported" => pick(
            lang,
            "清单声明服务端不支持",
            "manifest marks server unsupported",
        ),
        "withdrawn_rescue" => pick(
            lang,
            "依赖复核未通过，已跳过",
            "dependency re-check failed; skipped",
        ),
        _ => pick(lang, "服务端不需要", "not needed on server"),
    }
}

impl DataSource for LiveSource {
    fn lang(&self) -> Lang {
        self.lang
    }

    fn workspace(&self) -> WorkspaceView {
        let name = self
            .mc
            .workspaces
            .current_workspace()
            .map_or_else(|_| "main".to_owned(), |w| w.name.as_str().to_owned());
        let sourced = self.mc.registry.list_sourced().unwrap_or_default();
        let statuses = live_statuses(&self.mc);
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
                let (status, uptime) = statuses
                    .get(&key)
                    .cloned()
                    .unwrap_or((StatusKind::Stopped, String::new()));
                ServerView {
                    name: key,
                    status,
                    version: srv.meta.version.as_str().to_owned(),
                    variant: srv.meta.variant.as_str().to_owned(),
                    uptime,
                    memory: "—".to_owned(),
                    players: "—".to_owned(),
                    origin: origin_label,
                    path: if origin.is_local() {
                        srv.dir.display().to_string()
                    } else {
                        String::new()
                    },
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
        // 只把 status/uptime 回填到现有行，不重建列表——保留用户的排序、选中与行位置。
        let statuses = live_statuses(&self.mc);
        for srv in &mut view.servers {
            if let Some((status, uptime)) = statuses.get(&srv.name) {
                srv.status = *status;
                srv.uptime.clone_from(uptime);
            }
        }
    }

    fn request_statuses(&self) -> bool {
        // 采集状态要读注册表、探测本地进程、读远端缓存，全部放到后台线程，
        // 避免阻塞 TUI 事件循环（快速滚动时尤其明显）。
        let mc = Arc::clone(&self.mc);
        let tx = self.tx.clone();
        self.handle.spawn_blocking(move || {
            let updates = live_statuses(&mc)
                .into_iter()
                .map(|(name, (status, uptime))| StatusUpdate {
                    name,
                    status,
                    uptime,
                })
                .collect();
            let _ = tx.send(Msg::Statuses(updates));
        });
        true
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

    #[allow(clippy::too_many_lines)] // 各页签的行渲染集中在一处，便于对照数据结构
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
                Err(err) => err_row(&self.pick("读取 Java 失败", "failed to read Java"), &err),
            },
            Tab::Backups => match server {
                Some(name) => match self.mc.backup.list(name, Page::new(1, 50)) {
                    Ok(page) => page
                        .items
                        .into_iter()
                        .map(|s| RowItem {
                            title: s.id.to_string(),
                            detail: {
                                let label = s
                                    .label
                                    .as_deref()
                                    .map_or_else(String::new, |l| format!(" · {l}"));
                                self.pick(
                                    format!(
                                        "{} · {} 文件 · {} 字节{}",
                                        snapshot_status(s.status, self.lang),
                                        s.files,
                                        s.total_bytes,
                                        label
                                    ),
                                    format!(
                                        "{} · {} files · {} bytes{}",
                                        snapshot_status(s.status, self.lang),
                                        s.files,
                                        s.total_bytes,
                                        label
                                    ),
                                )
                            },
                            id: Some(s.id.to_string()),
                        })
                        .collect(),
                    Err(err) => err_row(&self.pick("读取备份失败", "failed to read backups"), &err),
                },
                None => vec![RowItem::new(
                    self.pick("未选择服务器", "no server selected"),
                    self.pick(
                        "先在「服务器」页选中一台",
                        "pick one on the Servers tab first",
                    ),
                )],
            },
            Tab::Plugins => match self.mc.plugins.list() {
                Ok(list) => list
                    .into_iter()
                    .map(|r| RowItem {
                        title: r.id.to_string(),
                        detail: format!(
                            "v{} · {}{}",
                            r.version,
                            if r.enabled {
                                self.pick("已启用", "enabled")
                            } else {
                                self.pick("已停用", "disabled")
                            },
                            if r.blocked {
                                self.pick(" · 已拉黑", " · blocked")
                            } else {
                                String::new()
                            }
                        ),
                        id: Some(r.id.to_string()),
                    })
                    .collect(),
                Err(err) => err_row(&self.pick("读取插件失败", "failed to read plugins"), &err),
            },
            Tab::Remotes => match crate::config::ConfigFile::locate(None).load() {
                Ok(cfg) => cfg
                    .remotes
                    .keys()
                    .map(|name| RowItem {
                        title: name.clone(),
                        detail: self.pick("已配对远端", "paired remote"),
                        id: Some(name.clone()),
                    })
                    .collect(),
                Err(err) => err_row(&self.pick("读取配置失败", "failed to read config"), &err),
            },
            Tab::Config => match crate::config::ConfigFile::locate(None).load() {
                Ok(cfg) => vec![
                    RowItem::new(
                        self.pick("数据目录", "data directory"),
                        cfg.data_dir.map_or_else(
                            || self.pick("（默认）", "(default)"),
                            |p| p.display().to_string(),
                        ),
                    ),
                    RowItem::new(
                        self.pick("下载并发", "download concurrency"),
                        cfg.download_concurrency
                            .map_or_else(|| self.pick("（默认）", "(default)"), |n| n.to_string()),
                    ),
                    RowItem::new(
                        self.pick("远端数量", "remote count"),
                        cfg.remotes.len().to_string(),
                    ),
                ],
                Err(err) => err_row(&self.pick("读取配置失败", "failed to read config"), &err),
            },
            Tab::Mods => vec![RowItem::new(
                self.pick("加载 Mod 列表…", "loading mod list…"),
                self.pick("后台读取中", "reading in background"),
            )],
        }
    }

    #[allow(clippy::too_many_lines)]
    fn request_mods(&self, server: Option<&str>) -> bool {
        let Some(server) = server.map(str::to_owned) else {
            return false;
        };
        match crate::commands::remote_target_in(
            &self.mc.registry,
            &self.members,
            &server,
            self.lang,
        ) {
            Ok(Some(_)) => {
                let error = pick(
                    self.lang,
                    "远端 Mod 管理暂不支持（协议未覆盖）；请在远端本机运行 mcsup server mod",
                    "remote mod management is not supported yet (protocol not covered); run `mcsup server mod` on the remote host",
                );
                let _ = self.tx.send(Msg::Mods {
                    server,
                    rows: Vec::new(),
                    disabled: Vec::new(),
                    uninstalled: Vec::new(),
                    error: Some(error),
                });
                return true;
            }
            Err(err) => {
                let _ = self.tx.send(Msg::Mods {
                    server,
                    rows: Vec::new(),
                    disabled: Vec::new(),
                    uninstalled: Vec::new(),
                    error: Some(err.to_string()),
                });
                return true;
            }
            Ok(None) => {}
        }
        let mc = Arc::clone(&self.mc);
        let tx = self.tx.clone();
        let lang = self.lang;
        self.handle.spawn(async move {
            let opts = ListOptions {
                kind: ContentKind::Mod,
                identify: true,
                source: None,
                updates: false,
            };
            let listed = match mc.mods.list(&server, opts).await {
                Ok(list) => Ok(list),
                Err(err) => match mc
                    .mods
                    .list(
                        &server,
                        ListOptions {
                            kind: ContentKind::Mod,
                            identify: false,
                            source: None,
                            updates: false,
                        },
                    )
                    .await
                {
                    Ok(list) => Ok(list),
                    Err(_) => Err(err),
                },
            };
            let (rows, disabled, uninstalled, error) = match listed {
                Ok(list) => {
                    let uninstalled = list
                        .uninstalled
                        .into_iter()
                        .map(|entry| UninstalledMod {
                            file: entry.file,
                            reason: skipped_reason_label(&entry.reason, lang),
                        })
                        .collect();
                    let disabled = list.disabled.into_iter().map(mod_row_from_entry).collect();
                    let rows = list.mods.into_iter().map(mod_row_from_entry).collect();
                    (rows, disabled, uninstalled, None)
                }
                Err(err) => (
                    Vec::new(),
                    Vec::new(),
                    Vec::new(),
                    Some(pick(
                        lang,
                        format!("读取 Mod 失败：{err}"),
                        format!("failed to read mods: {err}"),
                    )),
                ),
            };
            let _ = tx.send(Msg::Mods {
                server,
                rows,
                disabled,
                uninstalled,
                error,
            });
        });
        true
    }

    fn field_choices(&self, field_key: &str) -> Result<Vec<String>, String> {
        match field_key {
            "java-version" => {
                let runtimes = self
                    .mc
                    .java
                    .list_or_scan(&mut || {}, &mut |_| {})
                    .map_err(|err| err.to_string())?;
                let mut majors: Vec<i64> = runtimes.iter().map(|rt| rt.major.as_i64()).collect();
                majors.sort_unstable_by(|a, b| b.cmp(a));
                majors.dedup();
                Ok(majors.into_iter().map(|major| major.to_string()).collect())
            }
            "major" => Ok((JavaMajor::MIN..=JavaMajor::RELEASED_MAX)
                .rev()
                .map(|major| major.to_string())
                .collect()),
            _ => Ok(Vec::new()),
        }
    }

    fn settings_form(&self, name: &str) -> Result<Vec<Field>, String> {
        let srv = self.mc.registry.get(name).map_err(|err| err.to_string())?;
        let s = &srv.meta.settings;
        Ok(vec![
            Field::dynamic(
                "java-version",
                self.pick("Java 大版本", "Java major version"),
                s.java_major.map_or_else(String::new, |m| m.to_string()),
            )
            .optional(),
            Field::number(
                "ram",
                self.pick("内存上限 MiB", "memory limit MiB"),
                s.ram_mib.map_or_else(String::new, |n| n.to_string()),
                128,
                1_048_576,
            )
            .optional(),
            Field::choice(
                "autostart",
                self.pick("开机自启", "autostart"),
                s.autostart.to_string(),
                vec![
                    crate::tui::form::ChoiceOption::new("true", self.pick("开启", "on")),
                    crate::tui::form::ChoiceOption::new("false", self.pick("关闭", "off")),
                ],
            ),
        ])
    }

    fn apply_settings(&self, name: &str, pairs: &[(String, String)]) -> Result<String, String> {
        if let Some(remote) =
            crate::commands::remote_target_in(&self.mc.registry, &self.members, name, self.lang)
                .map_err(|err| err.to_string())?
        {
            let mut changed = 0usize;
            for (key, value) in pairs {
                let value = value.trim();
                let key = SettingKey::parse(key).map_err(|err| err.to_string())?;
                let current = remote.meta.settings.value_of(key);
                if value.is_empty() {
                    if current.is_none() {
                        continue;
                    }
                    return Err(self.pick(
                        "远端暂不支持清空服务设置；请填写具体值",
                        "clearing server settings on a remote is not supported yet; enter a value",
                    ));
                }
                if current.as_deref() == Some(value) {
                    continue;
                }
                remote
                    .member
                    .servers
                    .set_setting(&remote.server_id, key.as_str(), value)
                    .map_err(|err| {
                        self.pick(
                            format!("在远端 {} 保存设置失败：{err}", remote.member.name),
                            format!(
                                "failed to save settings on remote {}: {err}",
                                remote.member.name
                            ),
                        )
                    })?;
                changed += 1;
            }
            return Ok(self.pick(
                format!("已保存 {changed} 项设置"),
                format!("saved {changed} setting(s)"),
            ));
        }
        let svc = ServerSettingsService::new(Arc::clone(&self.mc.registry), self.mc.java.clone());
        let mut changed = 0usize;
        for (key, value) in pairs {
            let value = value.trim();
            let key = SettingKey::parse(key).map_err(|err| err.to_string())?;
            if value.is_empty() {
                svc.unset(name, key).map_err(|err| err.to_string())?;
            } else {
                svc.set(name, key, value, &mut || {}, &mut |_| {})
                    .map_err(|err| err.to_string())?;
            }
            changed += 1;
        }
        Ok(self.pick(
            format!("已保存 {changed} 项设置"),
            format!("saved {changed} setting(s)"),
        ))
    }

    fn start_server(&self, name: &str, accept_eula: bool) -> StartResult {
        let lock = self.lifecycle_lock(name);
        let _guard = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        run_start(&self.mc, &self.exe, name, accept_eula, self.lang)
    }

    fn stop_server(&self, name: &str) -> Result<String, String> {
        let lock = self.lifecycle_lock(name);
        let _guard = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        run_stop(&self.mc, name, self.lang)
    }

    fn restart_server(&self, name: &str) -> Result<String, String> {
        let lock = self.lifecycle_lock(name);
        let _guard = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match run_restart(&self.mc, &self.exe, name, self.lang) {
            StartResult::Ok(msg) => Ok(msg),
            StartResult::EulaRequired => {
                Err(self.pick("未同意 Mojang EULA", "Mojang EULA is not accepted"))
            }
            StartResult::ModsBlocked { name, issues } => Err(self.pick(
                format!("启动中止：{name} 的 Mod 预检未通过：{}", issues.join("；")),
                format!(
                    "start blocked: mod pre-check failed for {name}: {}",
                    issues.join("; ")
                ),
            )),
            StartResult::Err(err) => Err(err),
        }
    }

    fn request_start(&self, name: &str, accept_eula: bool) -> bool {
        let mc = Arc::clone(&self.mc);
        let exe = self.exe.clone();
        let tx = self.tx.clone();
        let lang = self.lang;
        let name = name.to_owned();
        let lock = self.lifecycle_lock(&name);
        self.handle.spawn_blocking(move || {
            let _guard = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let result = run_start(&mc, &exe, &name, accept_eula, lang);
            let _ = tx.send(Msg::StartDone {
                name,
                restarting: false,
                result,
            });
        });
        true
    }

    fn request_stop(&self, name: &str) -> bool {
        let mc = Arc::clone(&self.mc);
        let tx = self.tx.clone();
        let lang = self.lang;
        let name = name.to_owned();
        let lock = self.lifecycle_lock(&name);
        self.handle.spawn_blocking(move || {
            let _guard = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let result = run_stop(&mc, &name, lang);
            let _ = tx.send(Msg::StopDone { name, result });
        });
        true
    }

    fn request_restart(&self, name: &str) -> bool {
        let mc = Arc::clone(&self.mc);
        let exe = self.exe.clone();
        let tx = self.tx.clone();
        let lang = self.lang;
        let name = name.to_owned();
        let lock = self.lifecycle_lock(&name);
        self.handle.spawn_blocking(move || {
            let _guard = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let result = run_restart(&mc, &exe, &name, lang);
            let _ = tx.send(Msg::StartDone {
                name,
                restarting: true,
                result,
            });
        });
        true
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

    fn variant_choices_for(&self, workspace: Option<&str>) -> Vec<String> {
        match resolve_create_location(&self.mc, &self.members, workspace, self.lang) {
            Ok(CreateLocation::Remote { member, .. }) => {
                let mut variants = member.servers.variants().unwrap_or_default();
                if !variants.iter().any(|v| v == "modrinth") {
                    variants.push("modrinth".to_owned());
                }
                variants
            }
            _ => self.variant_choices(),
        }
    }

    fn modpack_source_of(&self, label: &str) -> Option<String> {
        let available = crate::bootstrap::available_variants().ok()?;
        let variant = crate::bootstrap::variant_from_label(label, &available)?;
        crate::bootstrap::modpack_source(&variant).map(str::to_owned)
    }

    fn modpack_source_of_for(&self, workspace: Option<&str>, variant: &str) -> Option<String> {
        match resolve_create_location(&self.mc, &self.members, workspace, self.lang) {
            Ok(CreateLocation::Remote { .. }) => {
                (variant == "modrinth").then(|| "modrinth".to_owned())
            }
            _ => self.modpack_source_of(variant),
        }
    }

    fn request_modpacks(&self, source: &str, keyword: Option<&str>, page: usize, page_size: usize) {
        let mc = Arc::clone(&self.mc);
        let tx = self.tx.clone();
        let source = source.to_owned();
        let keyword = keyword.map(str::to_owned);
        let page_size = page_size.max(1);
        let offset = page.saturating_mul(page_size);
        self.handle.spawn(async move {
            let result = async {
                let src = mc
                    .modpack
                    .select_source(Some(&source))
                    .map_err(|err| err.to_string())?;
                let mut query = ModpackQuery::new().page(
                    u32::try_from(offset).unwrap_or(u32::MAX),
                    u32::try_from(page_size).unwrap_or(u32::MAX),
                );
                if let Some(keyword) = keyword.as_deref() {
                    query = query.keyword(keyword);
                }
                let search = src.search(&query).await.map_err(|err| err.to_string())?;
                Ok::<_, String>((
                    search
                        .hits
                        .into_iter()
                        .map(|hit| ChoiceItem {
                            id: hit.id,
                            label: hit.title,
                        })
                        .collect::<Vec<_>>(),
                    search.total,
                ))
            }
            .await;
            let (items, total, error) = match result {
                Ok((items, total)) => (items, total, None),
                Err(error) => (Vec::new(), 0, Some(error)),
            };
            let _ = tx.send(Msg::Modpacks {
                source,
                keyword,
                page,
                page_size,
                total,
                items,
                error,
            });
        });
    }

    fn request_versions_for(&self, workspace: Option<&str>, variant: &str) {
        match resolve_create_location(&self.mc, &self.members, workspace, self.lang) {
            Ok(CreateLocation::Remote { member, .. }) => {
                let tx = self.tx.clone();
                let variant = variant.to_owned();
                self.handle.spawn_blocking(move || {
                    let result = member
                        .servers
                        .versions(&variant)
                        .map(|list| {
                            list.into_iter()
                                .map(|v| v.id.to_string())
                                .collect::<Vec<_>>()
                        })
                        .map_err(|err| err.to_string());
                    let (versions, error) = match result {
                        Ok(versions) => (versions, None),
                        Err(error) => (Vec::new(), Some(error)),
                    };
                    let _ = tx.send(Msg::Versions {
                        variant,
                        versions,
                        error,
                    });
                });
            }
            _ => self.request_versions(variant),
        }
    }

    fn request_modpack_versions(&self, source: &str, project: &str) {
        let mc = Arc::clone(&self.mc);
        let tx = self.tx.clone();
        let lang = self.lang;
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
                                    pick(lang, " · 服务端", " · server")
                                } else {
                                    String::new()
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
        let lang = self.lang;
        self.handle.spawn(async move {
            let result = async {
                let v = ServerVariant::parse(&variant).map_err(|err| err.to_string())?;
                let source =
                    crate::bootstrap::source_for(&v, lang).map_err(|err| err.to_string())?;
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
        self.server_create_in(None, name, version, variant);
    }

    fn server_create_in(&self, workspace: Option<&str>, name: &str, version: &str, variant: &str) {
        let mc = Arc::clone(&self.mc);
        let members = self.members.clone();
        let lang = self.lang;
        let workspace = workspace.map(str::to_owned);
        let name = name.to_owned();
        let version = version.to_owned();
        let variant = variant.to_owned();
        let tx = self.tx.clone();
        self.handle.spawn(async move {
            let result = match resolve_create_location(&mc, &members, workspace.as_deref(), lang) {
                Ok(CreateLocation::Local { workspace }) => {
                    let observer = UiTaskObserver::new(
                        format!("create:{name}"),
                        name.clone(),
                        tx.clone(),
                        lang,
                    )
                    .subject(name.clone());
                    create_and_install(
                        &mc,
                        workspace.as_deref(),
                        &name,
                        &version,
                        &variant,
                        Some(&observer),
                        &tx,
                        lang,
                    )
                    .await
                }
                Ok(CreateLocation::Remote { member, workspace }) => {
                    let observer = UiTaskObserver::new(
                        format!("create:{name}"),
                        name.clone(),
                        tx.clone(),
                        lang,
                    )
                    .subject(name.clone());
                    create_remote_and_install(
                        &member, &workspace, &name, &version, &variant, &observer, &tx, lang,
                    )
                }
                Err(err) => Err(err),
            };
            let (msg, ok) = match result {
                Ok(msg) => (msg, true),
                Err(err) => (
                    pick(
                        lang,
                        format!("建服失败：{err}"),
                        format!("server creation failed: {err}"),
                    ),
                    false,
                ),
            };
            finish_task(&tx, &format!("create:{name}"), &name, &msg, ok);
            let _ = tx.send(Msg::Created(msg));
        });
    }

    fn server_create_modpack(&self, name: &str, source: &str, project: &str, version: &str) {
        self.server_create_modpack_in(None, name, source, project, version);
    }

    fn server_create_modpack_in(
        &self,
        workspace: Option<&str>,
        name: &str,
        source: &str,
        project: &str,
        version: &str,
    ) {
        let mc = Arc::clone(&self.mc);
        let members = self.members.clone();
        let lang = self.lang;
        let workspace = workspace.map(str::to_owned);
        let name = name.to_owned();
        let source = source.to_owned();
        let project = project.to_owned();
        let version = version.to_owned();
        let tx = self.tx.clone();
        self.handle.spawn(async move {
            let result = match resolve_create_location(&mc, &members, workspace.as_deref(), lang) {
                Ok(CreateLocation::Local { workspace }) => {
                    let observer = UiTaskObserver::new(
                        format!("create:{name}"),
                        name.clone(),
                        tx.clone(),
                        lang,
                    )
                    .subject(name.clone());
                    create_modpack_and_install(
                        &mc,
                        workspace.as_deref(),
                        &name,
                        &source,
                        &project,
                        &version,
                        Some(&observer),
                        &tx,
                        lang,
                    )
                    .await
                }
                Ok(CreateLocation::Remote { member, workspace }) => {
                    let observer = UiTaskObserver::new(
                        format!("create:{name}"),
                        name.clone(),
                        tx.clone(),
                        lang,
                    )
                    .subject(name.clone());
                    create_remote_modpack_and_install(
                        &member, &workspace, &name, &source, &project, &version, &observer, &tx,
                        lang,
                    )
                }
                Err(err) => Err(err),
            };
            let (msg, ok) = match result {
                Ok(msg) => (msg, true),
                Err(err) => (
                    pick(
                        lang,
                        format!("建服失败：{err}"),
                        format!("server creation failed: {err}"),
                    ),
                    false,
                ),
            };
            finish_task(&tx, &format!("create:{name}"), &name, &msg, ok);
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
            self.pick(
                format!("已删除并注销 {}", srv.meta.name),
                format!("deleted and unregistered {}", srv.meta.name),
            )
        } else if srv.linked {
            self.pick(
                format!("已移除链接并注销 {}（目标目录保留）", srv.meta.name),
                format!(
                    "removed link and unregistered {} (target kept)",
                    srv.meta.name
                ),
            )
        } else if purge {
            self.pick(
                format!("已注销（磁盘数据本就不存在） {}", srv.meta.name),
                format!("unregistered (disk data did not exist) {}", srv.meta.name),
            )
        } else {
            self.pick(
                format!("已注销（磁盘数据保留） {}", srv.meta.name),
                format!("unregistered (disk data kept) {}", srv.meta.name),
            )
        })
    }

    fn send_command(&self, server: &str, command: &str) -> Result<String, String> {
        self.mc
            .lifecycle
            .send_line(server, command)
            .map(|()| self.pick(format!("已发送：{command}"), format!("sent: {command}")))
            .map_err(|err| err.to_string())
    }

    fn mod_fix_plan(&self, server: &str, from_log: bool) {
        let mc = Arc::clone(&self.mc);
        let slot = Arc::clone(&self.pending_fix);
        let tx = self.tx.clone();
        let lang = self.lang;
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
                                pick(
                                    lang,
                                    "控制台日志里没有崩溃栈，无法归因（先让服务器启动失败一次，或确认日志没被清空）",
                                    "the console log has no crash stack to attribute (let the server fail to start once, or check the log was not cleared)",
                                )
                            } else {
                                pick(
                                    lang,
                                    "崩溃栈没有指向 mods 目录里的任何文件",
                                    "the crash stack does not point at any file in mods/",
                                )
                            }
                        } else if plan.unresolved.is_empty() {
                            pick(lang, "没有需要修复的 mod", "no mods need fixing")
                        } else {
                            pick(
                                lang,
                                format!(
                                    "没有可自动修复的问题，但有依赖找不到提供方：{}",
                                    plan.unresolved.join("、")
                                ),
                                format!(
                                    "nothing can be auto-fixed, but some dependencies have no provider: {}",
                                    plan.unresolved.join(", ")
                                ),
                            )
                        };
                        Msg::Toast(text)
                    } else {
                        let summary = summarize_fix_plan(&plan, from_log, lang);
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
                            Msg::Toast(pick(
                                lang,
                                "保存修复计划失败，请重试",
                                "failed to save the fix plan; try again",
                            ))
                        }
                    }
                }
            };
            let _ = tx.send(msg);
        });
    }

    fn mod_fix_apply(&self, server: &str) {
        let lang = self.lang;
        let Ok(mut guard) = self.pending_fix.lock() else {
            let _ = self.tx.send(Msg::Toast(pick(
                lang,
                "修复计划状态异常，请重新分析",
                "the fix plan state is invalid; analyze again",
            )));
            return;
        };
        let plan = match guard.take() {
            Some((name, plan)) if name == server => plan,
            other => {
                if let Some(item) = other {
                    *guard = Some(item);
                }
                let _ = self.tx.send(Msg::Toast(pick(
                    lang,
                    "修复计划已失效，请重新分析",
                    "the fix plan is stale; analyze again",
                )));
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
                pick(
                    lang,
                    format!("修复失败（切换 Java）：{err}"),
                    format!("fix failed (switching Java): {err}"),
                )
            } else {
                let opts = ApplyOptions {
                    allow_blocking: false,
                    progress: None,
                    cancel: &cancel,
                };
                match mc.mods.apply_fix(&server, &plan, opts).await {
                    Ok(applied) => {
                        let mut msg = pick(
                            lang,
                            format!(
                                "修复完成：补装 {} 项，移除 {} 项",
                                applied.installed.len(),
                                applied.removed.len()
                            ),
                            format!(
                                "fix applied: {} installed, {} removed",
                                applied.installed.len(),
                                applied.removed.len()
                            ),
                        );
                        if !applied.refused.is_empty() {
                            let _ = write!(
                                msg,
                                "{}",
                                pick(
                                    lang,
                                    format!("，{} 项未完成", applied.refused.len()),
                                    format!(", {} not applied", applied.refused.len()),
                                )
                            );
                        }
                        if !applied.unresolved.is_empty() {
                            let _ = write!(
                                msg,
                                "{}",
                                pick(
                                    lang,
                                    format!("，{} 项依赖无提供方", applied.unresolved.len()),
                                    format!(
                                        ", {} dependencies have no provider",
                                        applied.unresolved.len()
                                    ),
                                )
                            );
                        }
                        msg
                    }
                    Err(err) => pick(
                        lang,
                        format!("修复失败：{err}"),
                        format!("fix failed: {err}"),
                    ),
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
        Ok(self.pick(
            format!(
                "已停用 {} 个文件，移到 {}：{}",
                done.moved.len(),
                mcsup::service::DISABLED_DIR,
                moved.join("、")
            ),
            format!(
                "disabled {} file(s), moved to {}: {}",
                done.moved.len(),
                mcsup::service::DISABLED_DIR,
                moved.join(", ")
            ),
        ))
    }

    fn mod_enable(&self, server: &str, file: &str) -> Result<String, String> {
        let done = self
            .mc
            .mods
            .enable(server, &[file.to_owned()])
            .map_err(|err| err.to_string())?;
        let moved: Vec<&str> = done.moved.iter().map(|(_, to)| to.as_str()).collect();
        Ok(self.pick(
            format!("已启用 {} 个文件：{}", done.moved.len(), moved.join("、")),
            format!("enabled {} file(s): {}", done.moved.len(), moved.join(", ")),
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
        Ok(self.pick(
            format!(
                "已移除 {} 个文件：{}（可在 {} 中取回）",
                files.len(),
                files.join("、"),
                mcsup::service::TRASH_DIR
            ),
            format!(
                "removed {} file(s): {} (recoverable from {})",
                files.len(),
                files.join(", "),
                mcsup::service::TRASH_DIR
            ),
        ))
    }

    fn mod_add_plan(&self, server: &str, project: &str, version: &str) {
        let project = project.trim().to_owned();
        if project.is_empty() {
            let _ = self.tx.send(Msg::Toast(
                self.pick("Mod 项目不能为空", "mod project cannot be empty"),
            ));
            return;
        }
        let version = version.trim().to_owned();
        let mc = Arc::clone(&self.mc);
        let slot = Arc::clone(&self.pending_add);
        let tx = self.tx.clone();
        let lang = self.lang;
        let server = server.to_owned();
        self.handle.spawn(async move {
            let spec = InstallSpec {
                version: (!version.is_empty()).then_some(version.as_str()),
                source: None,
                allow_prerelease: false,
            };
            let planned = mc
                .mods
                .plan_install(&server, &project, ContentKind::Mod, spec)
                .await;
            let msg = match planned {
                Err(err) => Msg::ModAddPlanned {
                    server,
                    summary: String::new(),
                    error: Some(err.to_string()),
                },
                Ok(plan) => {
                    let title = plan
                        .project_title
                        .clone()
                        .unwrap_or_else(|| plan.project_id.clone());
                    let summary = pick(
                        lang,
                        format!(
                            "安装 {title} {}（{}，{} 字节）",
                            plan.version_number, plan.file, plan.size
                        ),
                        format!(
                            "install {title} {} ({} · {} bytes)",
                            plan.version_number, plan.file, plan.size
                        ),
                    );
                    let stored = if let Ok(mut guard) = slot.lock() {
                        *guard = Some((server.clone(), plan));
                        true
                    } else {
                        false
                    };
                    if stored {
                        Msg::ModAddPlanned {
                            server,
                            summary,
                            error: None,
                        }
                    } else {
                        Msg::Toast(pick(
                            lang,
                            "保存安装计划失败，请重试",
                            "failed to save the install plan; try again",
                        ))
                    }
                }
            };
            let _ = tx.send(msg);
        });
    }

    fn mod_add_apply(&self, server: &str) {
        let lang = self.lang;
        let Ok(mut guard) = self.pending_add.lock() else {
            let _ = self.tx.send(Msg::Toast(pick(
                lang,
                "安装计划状态异常，请重试",
                "the install plan state is invalid; try again",
            )));
            return;
        };
        let plan = match guard.take() {
            Some((name, plan)) if name == server => plan,
            other => {
                if let Some(item) = other {
                    *guard = Some(item);
                }
                let _ = self.tx.send(Msg::Toast(pick(
                    lang,
                    "安装计划已失效，请重新添加",
                    "the install plan is stale; add the mod again",
                )));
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
            let msg = match mc.mods.install(&server, &plan, opts).await {
                Ok(installed) => pick(
                    lang,
                    format!("已安装 {}", installed.file),
                    format!("installed {}", installed.file),
                ),
                Err(err) => pick(
                    lang,
                    format!("安装失败：{err}"),
                    format!("install failed: {err}"),
                ),
            };
            let _ = tx.send(Msg::Toast(msg));
        });
    }

    fn mod_update_plan(&self, server: &str) {
        let mc = Arc::clone(&self.mc);
        let slot = Arc::clone(&self.pending_update);
        let tx = self.tx.clone();
        let lang = self.lang;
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
                Ok(plan) if plan.items.is_empty() => {
                    Msg::Toast(pick(lang, "没有可更新的 mod", "no mods to update"))
                }
                Ok(plan) => {
                    let summary = summarize_update_plan(&plan, lang, "更新", "update");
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
                        Msg::Toast(pick(
                            lang,
                            "保存更新计划失败，请重试",
                            "failed to save the update plan; try again",
                        ))
                    }
                }
            };
            let _ = tx.send(msg);
        });
    }

    fn mod_update_apply(&self, server: &str) {
        let lang = self.lang;
        let Ok(mut guard) = self.pending_update.lock() else {
            let _ = self.tx.send(Msg::Toast(pick(
                lang,
                "更新计划状态异常，请重新检查",
                "the update plan state is invalid; check again",
            )));
            return;
        };
        let plan = match guard.take() {
            Some((name, plan)) if name == server => plan,
            other => {
                if let Some(item) = other {
                    *guard = Some(item);
                }
                let _ = self.tx.send(Msg::Toast(pick(
                    lang,
                    "更新计划已失效，请重新检查",
                    "the update plan is stale; check again",
                )));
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
                    let mut msg = pick(
                        lang,
                        format!("已更新 {} 个 mod", applied.changes.len()),
                        format!("updated {} mod(s)", applied.changes.len()),
                    );
                    let removed = applied
                        .changes
                        .iter()
                        .filter(|change| change.removed.is_some())
                        .count();
                    if removed > 0 {
                        let _ = write!(
                            msg,
                            "{}",
                            pick(
                                lang,
                                format!("（删除 {removed} 个旧文件）"),
                                format!(" ({removed} old file(s) removed)"),
                            )
                        );
                    }
                    msg
                }
                Err(err) => pick(
                    lang,
                    format!("更新失败：{err}"),
                    format!("update failed: {err}"),
                ),
            };
            let _ = tx.send(Msg::Toast(msg));
        });
    }

    fn mod_outdated(&self, server: &str) {
        let mc = Arc::clone(&self.mc);
        let tx = self.tx.clone();
        let lang = self.lang;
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
                Err(err) => pick(
                    lang,
                    format!("检查更新失败：{err}"),
                    format!("update check failed: {err}"),
                ),
                Ok(plan) if plan.items.is_empty() => {
                    pick(lang, "没有可更新的 mod", "no mods to update")
                }
                Ok(plan) => summarize_update_plan(&plan, lang, "可更新", "updatable"),
            };
            let _ = tx.send(Msg::Toast(msg));
        });
    }

    fn server_link(&self, path: &str, name: &str) -> Result<String, String> {
        self.server_link_in(None, path, name)
    }

    fn server_link_in(
        &self,
        workspace: Option<&str>,
        path: &str,
        name: &str,
    ) -> Result<String, String> {
        let path = path.trim();
        if path.is_empty() {
            return Err(self.pick("目录路径不能为空", "directory path cannot be empty"));
        }
        let name = name.trim();
        let name = (!name.is_empty()).then_some(name);
        match resolve_create_location(&self.mc, &self.members, workspace, self.lang)? {
            CreateLocation::Remote { member, workspace } => {
                let remote_name = member.name.as_str().to_owned();
                let path = path.to_owned();
                let name = name.map(str::to_owned);
                let tx = self.tx.clone();
                let lang = self.lang;
                self.handle.spawn_blocking(move || {
                    let msg = match member.servers.link_directory(
                        &path,
                        name.as_deref(),
                        Some(&workspace),
                    ) {
                        Ok(out) if out.linked => Msg::Refreshed(pick(
                            lang,
                            format!(
                                "已在远端 {} 链接：{} → {}（目标 {}）",
                                member.name, out.meta.name, out.target, path
                            ),
                            format!(
                                "linked on remote {}: {} → {} (target {})",
                                member.name, out.meta.name, out.target, path
                            ),
                        )),
                        Ok(out) => Msg::Refreshed(pick(
                            lang,
                            format!(
                                "已在远端 {} 注册工作区内目录：{} → {}",
                                member.name, out.meta.name, out.target
                            ),
                            format!(
                                "registered workspace directory on remote {}: {} → {}",
                                member.name, out.meta.name, out.target
                            ),
                        )),
                        Err(err) => Msg::Toast(pick(
                            lang,
                            format!("在远端 {} 注册目录失败：{err}", member.name),
                            format!(
                                "failed to register directory on remote {}: {err}",
                                member.name
                            ),
                        )),
                    };
                    let _ = tx.send(msg);
                });
                Ok(self.pick(
                    format!("正在远端 {remote_name} 注册目录…"),
                    format!("registering directory on remote {remote_name}…"),
                ))
            }
            CreateLocation::Local { workspace } => {
                let out = self
                    .mc
                    .registry
                    .link(Path::new(path), name, workspace.as_deref())
                    .map_err(|err| err.to_string())?;
                Ok(if out.server.linked {
                    self.pick(
                        format!(
                            "已链接 {} → {}（目标 {}）",
                            out.server.meta.name,
                            out.server.dir.display(),
                            out.target.display()
                        ),
                        format!(
                            "linked {} → {} (target {})",
                            out.server.meta.name,
                            out.server.dir.display(),
                            out.target.display()
                        ),
                    )
                } else {
                    self.pick(
                        format!(
                            "已注册工作区内目录 {} → {}",
                            out.server.meta.name,
                            out.server.dir.display()
                        ),
                        format!(
                            "registered workspace directory {} → {}",
                            out.server.meta.name,
                            out.server.dir.display()
                        ),
                    )
                })
            }
        }
    }

    fn server_props_entries(&self, name: &str) -> Result<Vec<(String, String)>, String> {
        crate::commands::props::read_entries_for_tui(name, self.lang)
    }

    fn server_props_set(&self, name: &str, updates: &[(String, String)]) -> Result<String, String> {
        crate::commands::props::write_for_tui(name, updates, self.lang)
    }

    fn config_keys(&self) -> Vec<ChoiceItem> {
        ConfigKey::ALL
            .iter()
            .map(|key| ChoiceItem {
                id: key.as_str().to_owned(),
                label: format!(
                    "{} — {}",
                    key.as_str(),
                    crate::i18n::config_key_desc(*key, self.lang)
                ),
            })
            .collect()
    }

    fn config_value(&self, key: &str) -> Result<String, String> {
        let key = ConfigKey::parse(key).ok_or_else(|| {
            self.pick(
                format!("未知配置键：{key}"),
                format!("unknown config key: {key}"),
            )
        })?;
        let cfg = crate::config::ConfigFile::locate(None)
            .load()
            .map_err(|err| err.to_string())?;
        Ok(cfg.effective(key))
    }

    fn config_set(&self, key: &str, value: &str) -> Result<String, String> {
        let key = ConfigKey::parse(key).ok_or_else(|| {
            self.pick(
                format!("未知配置键：{key}"),
                format!("unknown config key: {key}"),
            )
        })?;
        let file = crate::config::ConfigFile::locate(None);
        let mut cfg = file.load().map_err(|err| err.to_string())?;
        cfg.set(key, value).map_err(|err| err.to_string())?;
        file.save(&cfg).map_err(|err| err.to_string())?;
        Ok(self.pick(
            format!("已设置 {} = {}", key.as_str(), cfg.effective(key)),
            format!("set {} = {}", key.as_str(), cfg.effective(key)),
        ))
    }

    fn config_unset(&self, key: &str) -> Result<String, String> {
        let key = ConfigKey::parse(key).ok_or_else(|| {
            self.pick(
                format!("未知配置键：{key}"),
                format!("unknown config key: {key}"),
            )
        })?;
        let file = crate::config::ConfigFile::locate(None);
        let mut cfg = file.load().map_err(|err| err.to_string())?;
        cfg.unset(key);
        file.save(&cfg).map_err(|err| err.to_string())?;
        Ok(self.pick(
            format!("已重置 {}（生效值 {}）", key.as_str(), cfg.effective(key)),
            format!(
                "reset {} (effective value {})",
                key.as_str(),
                cfg.effective(key)
            ),
        ))
    }

    fn workspace_choices(&self) -> Result<Vec<ChoiceItem>, String> {
        let mut list = self
            .mc
            .workspaces
            .list_sourced()
            .map_err(|err| err.to_string())?;
        // 当前工作区默认置顶，选择器默认第一项即当前工作区
        list.sort_by_key(|item| !item.value.is_current);
        Ok(list
            .into_iter()
            .map(|item| {
                let name = item.value.name.as_str().to_owned();
                let selector = item.origin.qualify(&name);
                let mut label = if item.origin.is_local() {
                    name
                } else {
                    selector.clone()
                };
                if item.offline {
                    label = self.pick(format!("{label}（离线）"), format!("{label} (offline)"));
                }
                ChoiceItem {
                    id: selector,
                    label,
                }
            })
            .collect())
    }

    fn workspace_use(&self, name: &str) -> Result<String, String> {
        let ws = self
            .mc
            .workspaces
            .set_current(name)
            .map_err(|err| err.to_string())?;
        Ok(self.pick(
            format!("当前工作区已切换为 {}（{}）", ws.name, ws.path.display()),
            format!(
                "current workspace switched to {} ({})",
                ws.name,
                ws.path.display()
            ),
        ))
    }

    fn workspace_origins(&self) -> Vec<ChoiceItem> {
        let mut origins = vec![ChoiceItem {
            id: "local".to_owned(),
            label: self.pick("本地", "local"),
        }];
        for member in self.members.all() {
            let name = member.name.as_str().to_owned();
            origins.push(ChoiceItem {
                label: self.pick(format!("{name}（远端）"), format!("{name} (remote)")),
                id: name,
            });
        }
        origins
    }

    fn workspace_init(&self, name: &str, dir: &str) -> Result<String, String> {
        self.workspace_init_in(None, name, dir)
    }

    fn workspace_init_in(
        &self,
        origin: Option<&str>,
        name: &str,
        dir: &str,
    ) -> Result<String, String> {
        let name = name.trim();
        let dir = dir.trim();
        if let Some(origin) = origin.filter(|origin| *origin != "local") {
            let remote = mcsup::port::RemoteName::parse(origin).map_err(|err| err.to_string())?;
            return self.start_remote_workspace_init(&remote, name, dir);
        }
        self.workspace_init_local(name, dir)
    }

    fn workspace_remove(&self, name: &str, purge: bool) -> Result<String, String> {
        let selector = mcsup::service::Selector::parse(name);
        if let Some(mcsup::port::Origin::Remote(remote)) = selector.origin() {
            let member = self.members.get(remote).cloned().ok_or_else(|| {
                self.pick(
                    format!("远端 {remote} 未连接或未配对"),
                    format!("remote {remote} is not connected or paired"),
                )
            })?;
            let selector_name = selector.name().to_owned();
            let remote_name = member.name.as_str().to_owned();
            let tx = self.tx.clone();
            let lang = self.lang;
            self.handle.spawn_blocking(move || {
                let msg = match member.workspaces.remove(&selector_name, purge) {
                    Ok(true) => Msg::Refreshed(pick(
                        lang,
                        format!(
                            "已删除远端 {} 的工作区 {} 及其磁盘数据",
                            member.name, selector_name
                        ),
                        format!(
                            "removed workspace {} and its disk data on remote {}",
                            selector_name, member.name
                        ),
                    )),
                    Ok(false) => Msg::Refreshed(pick(
                        lang,
                        format!("已注销远端 {} 的工作区 {}", member.name, selector_name),
                        format!(
                            "unregistered workspace {} on remote {}",
                            selector_name, member.name
                        ),
                    )),
                    Err(err) => Msg::Toast(pick(
                        lang,
                        format!("删除远端 {} 的工作区失败：{err}", member.name),
                        format!(
                            "failed to remove workspace on remote {}: {err}",
                            member.name
                        ),
                    )),
                };
                let _ = tx.send(msg);
            });
            return Ok(self.pick(
                format!("正在删除远端 {remote_name} 的工作区 {}…", selector.name()),
                format!(
                    "removing workspace {} on remote {remote_name}…",
                    selector.name()
                ),
            ));
        }
        let cwd = std::env::current_dir().map_err(|err| err.to_string())?;
        let out = self
            .mc
            .workspaces
            .remove(selector.name(), purge, &cwd)
            .map_err(|err| err.to_string())?;
        let ws = out.workspace;
        Ok(if out.disk_purged {
            self.pick(
                format!(
                    "已删除工作区 {} 及其磁盘数据（{}）",
                    ws.name,
                    ws.path.display()
                ),
                format!(
                    "removed workspace {} and its disk data ({})",
                    ws.name,
                    ws.path.display()
                ),
            )
        } else {
            self.pick(
                format!(
                    "已注销工作区 {}（磁盘数据保留：{}）",
                    ws.name,
                    ws.path.display()
                ),
                format!(
                    "unregistered workspace {} (disk data kept: {})",
                    ws.name,
                    ws.path.display()
                ),
            )
        })
    }

    fn workspace_doctor(&self) {
        let tx = self.tx.clone();
        let lang = self.lang;
        self.handle.spawn_blocking(move || {
            let result = (|| -> Result<String, String> {
                let store = crate::bootstrap::open_store().map_err(|err| err.to_string())?;
                let doctor = DoctorService::new(store.clone(), store);
                let report = doctor.run().map_err(|err| err.to_string())?;
                if report.is_empty() {
                    return Ok(pick(
                        lang,
                        "检查通过：工作区与注册表一致",
                        "check passed: workspace matches the registry",
                    ));
                }
                let mut lines = Vec::new();
                for finding in report.findings() {
                    let tag = match finding.severity() {
                        Severity::Error => "ERROR",
                        Severity::Warning => "WARN",
                    };
                    let scope = finding
                        .workspace
                        .clone()
                        .unwrap_or_else(|| pick(lang, "(全局)", "(global)"));
                    lines.push(format!(
                        "[{tag}] {scope}: {}",
                        crate::i18n::check(&finding.kind, lang)
                    ));
                    lines.push(pick(
                        lang,
                        format!(
                            "        位置：{}",
                            crate::i18n::check_location(&finding.kind, lang)
                        ),
                        format!(
                            "        at: {}",
                            crate::i18n::check_location(&finding.kind, lang)
                        ),
                    ));
                    lines.push(pick(
                        lang,
                        format!(
                            "        修复：{}",
                            crate::i18n::check_fix(&finding.kind, lang)
                        ),
                        format!(
                            "        fix: {}",
                            crate::i18n::check_fix(&finding.kind, lang)
                        ),
                    ));
                }
                Ok(lines.join("\n"))
            })();
            let title = pick(lang, "工作区体检", "Workspace doctor");
            let msg = match result {
                Ok(body) => Msg::Info {
                    title,
                    body,
                    error: None,
                },
                Err(err) => Msg::Info {
                    title,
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
        let lang = self.lang;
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
                    Ok(pick(lang, "（暂无日志）", "(no logs yet)"))
                } else {
                    Ok(lines.join("\n"))
                }
            })();
            let title = pick(
                lang,
                format!("插件日志 · {id}"),
                format!("Plugin logs · {id}"),
            );
            let msg = match result {
                Ok(body) => Msg::Info {
                    title,
                    body,
                    error: None,
                },
                Err(err) => Msg::Info {
                    title,
                    body: String::new(),
                    error: Some(err),
                },
            };
            let _ = tx.send(msg);
        });
    }

    fn plugin_call(&self, id: &str, op: &str, input: &str) {
        let mc = Arc::clone(&self.mc);
        let tx = self.tx.clone();
        let lang = self.lang;
        let id = id.to_owned();
        let op = op.trim().to_owned();
        let input = input.trim().to_owned();
        self.handle.spawn_blocking(move || {
            let title = pick(
                lang,
                format!("插件调用 · {id}"),
                format!("Plugin call · {id}"),
            );
            let result = (|| -> Result<String, String> {
                let pid = PluginId::parse(&id).map_err(|err| err.to_string())?;
                if op.is_empty() {
                    return Err(pick(
                        lang,
                        "操作名不能为空",
                        "operation name cannot be empty",
                    ));
                }
                let payload = if input.is_empty() {
                    serde_json::json!({})
                } else {
                    serde_json::from_str(&input).map_err(|err| {
                        pick(
                            lang,
                            format!("输入 JSON 非法：{err}"),
                            format!("invalid input JSON: {err}"),
                        )
                    })?
                };
                let value = mc
                    .plugins
                    .call(&pid, &op, payload)
                    .map_err(|err| err.to_string())?;
                serde_json::to_string_pretty(&value).map_err(|err| err.to_string())
            })();
            let msg = match result {
                Ok(body) => Msg::Info {
                    title,
                    body,
                    error: None,
                },
                Err(err) => Msg::Info {
                    title,
                    body: String::new(),
                    error: Some(err),
                },
            };
            let _ = tx.send(msg);
        });
    }

    fn remote_reconnect(&self, name: &str) {
        let tx = self.tx.clone();
        let lang = self.lang;
        let name = name.to_owned();
        self.handle.spawn_blocking(move || {
            let msg = match crate::commands::remote::reconnect_for_tui(&name, lang) {
                Ok(msg) => msg,
                Err(err) => pick(
                    lang,
                    format!("重连失败：{err}"),
                    format!("reconnect failed: {err}"),
                ),
            };
            let _ = tx.send(Msg::Toast(msg));
        });
    }

    fn remote_status(&self, name: &str) -> Result<String, String> {
        let file = crate::config::ConfigFile::locate(None);
        let cfg = file.load().map_err(|err| err.to_string())?;
        let record = cfg.remotes.get(name).ok_or_else(|| {
            self.pick(
                format!("远端 {name} 未配对"),
                format!("remote {name} is not paired"),
            )
        })?;
        let lines = [
            self.pick(format!("远端：{name}"), format!("remote: {name}")),
            self.pick(
                format!("目标：{}", record.target),
                format!("target: {}", record.target),
            ),
            self.pick(
                format!("接入：{}", record.via),
                format!("via: {}", record.via),
            ),
            self.pick(
                format!("只读：{}", if record.read_only { "是" } else { "否" }),
                format!("read-only: {}", if record.read_only { "yes" } else { "no" }),
            ),
            self.pick(
                format!("指纹：{}", record.fingerprint.as_deref().unwrap_or("—")),
                format!(
                    "fingerprint: {}",
                    record.fingerprint.as_deref().unwrap_or("—")
                ),
            ),
            self.pick(
                format!("凭证：{}", record.credential.as_deref().unwrap_or("—")),
                format!(
                    "credential: {}",
                    record.credential.as_deref().unwrap_or("—")
                ),
            ),
        ];
        Ok(lines.join("\n"))
    }

    fn remote_disconnect(&self, name: &str) {
        let tx = self.tx.clone();
        let lang = self.lang;
        let name = name.to_owned();
        self.handle.spawn_blocking(move || {
            let msg = match crate::commands::remote::disconnect_for_tui(&name, lang) {
                Ok(msg) => msg,
                Err(err) => pick(
                    lang,
                    format!("断开失败：{err}"),
                    format!("disconnect failed: {err}"),
                ),
            };
            let _ = tx.send(Msg::Refreshed(msg));
        });
    }

    fn remote_revoke(&self, client: &str) {
        let tx = self.tx.clone();
        let lang = self.lang;
        let client = client.to_owned();
        self.handle.spawn_blocking(move || {
            let msg = match crate::commands::remote::revoke_for_tui(&client, lang) {
                Ok(msg) => msg,
                Err(err) => pick(
                    lang,
                    format!("撤销失败：{err}"),
                    format!("revoke failed: {err}"),
                ),
            };
            let _ = tx.send(Msg::Toast(msg));
        });
    }

    fn plugin_verify(&self, id: &str) {
        let mc = Arc::clone(&self.mc);
        let tx = self.tx.clone();
        let lang = self.lang;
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
                Ok(pick(
                    lang,
                    format!(
                        "校验通过：{} {}（sha256 {}）",
                        record.id, record.version, artifact.sha256
                    ),
                    format!(
                        "verified: {} {} (sha256 {})",
                        record.id, record.version, artifact.sha256
                    ),
                ))
            })();
            let msg = match result {
                Ok(msg) => msg,
                Err(err) => pick(
                    lang,
                    format!("校验失败：{err}"),
                    format!("verification failed: {err}"),
                ),
            };
            let _ = tx.send(Msg::Toast(msg));
        });
    }

    fn remote_ping(&self, name: &str) {
        let tx = self.tx.clone();
        let lang = self.lang;
        let name = name.to_owned();
        self.handle.spawn_blocking(move || {
            let msg = match crate::commands::remote::ping_for_tui(&name, lang) {
                Ok(msg) => msg,
                Err(err) => pick(
                    lang,
                    format!("ping 失败：{err}"),
                    format!("ping failed: {err}"),
                ),
            };
            let _ = tx.send(Msg::Toast(msg));
        });
    }

    fn remote_probe(&self, target: &str, name: &str, code: &str, read_only: bool) {
        let target = target.to_owned();
        let name = name.to_owned();
        let code = code.to_owned();
        let tx = self.tx.clone();
        let lang = self.lang;
        self.handle.spawn_blocking(move || {
            let msg = match crate::commands::remote::probe_for_tui(&target, &name, lang) {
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
        let lang = self.lang;
        self.handle.spawn_blocking(move || {
            let msg = match crate::commands::remote::enroll_for_tui(
                &target,
                &name,
                &fingerprint,
                &code,
                read_only,
                lang,
            ) {
                Ok(msg) => msg,
                Err(err) => pick(
                    lang,
                    format!("连接失败：{err}"),
                    format!("connection failed: {err}"),
                ),
            };
            let _ = tx.send(Msg::Toast(msg));
        });
    }

    fn backup_default_kind(&self, server: &str) -> BackupKind {
        self.mc
            .backup
            .suggest_create_kind(server)
            .unwrap_or(BackupKind::Full)
    }

    fn backup_snapshots(&self, server: &str) -> Result<Vec<SnapshotSummary>, String> {
        self.mc
            .backup
            .list(server, Page::new(1, 500))
            .map(|page| page.items)
            .map_err(|err| {
                self.pick(
                    format!("读取备份失败：{err}"),
                    format!("failed to read backups: {err}"),
                )
            })
    }

    fn request_backups(&self, server: &str) -> bool {
        let svc = self.mc.backup.clone();
        let server = server.to_owned();
        let tx = self.tx.clone();
        let lang = self.lang;
        self.handle.spawn_blocking(move || {
            let result = svc
                .list(&server, Page::new(1, 500))
                .map(|page| page.items)
                .map_err(|err| {
                    pick(
                        lang,
                        format!("读取备份失败：{err}"),
                        format!("failed to read backups: {err}"),
                    )
                });
            let (snapshots, error) = match result {
                Ok(items) => (items, None),
                Err(err) => (Vec::new(), Some(err)),
            };
            let _ = tx.send(Msg::Backups {
                server,
                snapshots,
                error,
            });
        });
        true
    }

    fn backup_create(&self, server: &str, label: Option<&str>, kind: BackupKind) {
        let svc = self.mc.backup.clone();
        let lang = self.lang;
        let server = server.to_owned();
        let label = label.map(str::to_owned);
        let tx = self.tx.clone();
        self.handle.spawn_blocking(move || {
            let options = CreateOptions {
                label,
                scope: None,
                kind: Some(kind),
                no_reuse: false,
                flush_wait_ms: None,
            };
            let cancel = CancellationToken::new();
            let msg = match svc.create(&server, &options, &cancel) {
                Ok(out) => pick(
                    lang,
                    format!(
                        "备份完成 {}（{} 文件 · {} 字节）",
                        out.snapshot.id, out.snapshot.files, out.snapshot.total_bytes
                    ),
                    format!(
                        "backup complete {} ({} files · {} bytes)",
                        out.snapshot.id, out.snapshot.files, out.snapshot.total_bytes
                    ),
                ),
                Err(err) => pick(
                    lang,
                    format!("备份失败：{err}"),
                    format!("backup failed: {err}"),
                ),
            };
            let _ = tx.send(Msg::Toast(msg));
        });
    }

    fn backup_update_label(
        &self,
        server: &str,
        snapshot: &str,
        label: Option<&str>,
    ) -> Result<String, String> {
        let svc = self.mc.backup.clone();
        let lang = self.lang;
        let server = server.to_owned();
        let snapshot = snapshot.to_owned();
        let label = label.map(str::to_owned);
        let tx = self.tx.clone();
        self.handle.spawn_blocking(move || {
            let msg = match svc.update_label(&server, &snapshot, label.as_deref()) {
                Ok(updated) => match updated.label {
                    Some(label) => pick(
                        lang,
                        format!("已更新 {} 备注：{label}", updated.id),
                        format!("updated label for {}: {label}", updated.id),
                    ),
                    None => pick(
                        lang,
                        format!("已清除 {} 备注", updated.id),
                        format!("cleared label for {}", updated.id),
                    ),
                },
                Err(err) => pick(
                    lang,
                    format!("修改备注失败：{err}"),
                    format!("failed to update label: {err}"),
                ),
            };
            let _ = tx.send(Msg::Toast(msg));
        });
        Ok(pick(self.lang, "正在保存备注…", "saving label…"))
    }

    fn backup_delete(&self, server: &str, snapshot: &str) {
        let svc = self.mc.backup.clone();
        let lang = self.lang;
        let server = server.to_owned();
        let snapshot = snapshot.to_owned();
        let tx = self.tx.clone();
        self.handle.spawn_blocking(move || {
            let msg = match svc.delete(&server, &snapshot) {
                Ok(out) => pick(
                    lang,
                    format!("已删除快照 {}", out.snapshot.id),
                    format!("deleted snapshot {}", out.snapshot.id),
                ),
                Err(err) => pick(
                    lang,
                    format!("删除失败：{err}"),
                    format!("delete failed: {err}"),
                ),
            };
            let _ = tx.send(Msg::Toast(msg));
        });
    }

    fn backup_delete_many(&self, server: &str, snapshots: &[String]) {
        let svc = self.mc.backup.clone();
        let lang = self.lang;
        let server = server.to_owned();
        let snapshots = snapshots.to_vec();
        let tx = self.tx.clone();
        self.handle.spawn_blocking(move || {
            let total = snapshots.len();
            let mut deleted = 0usize;
            let mut first_err: Option<String> = None;
            for snapshot in &snapshots {
                match svc.delete(&server, snapshot) {
                    Ok(_) => deleted += 1,
                    Err(err) => {
                        if first_err.is_none() {
                            first_err = Some(err.to_string());
                        }
                    }
                }
            }
            let mut msg = if let Some(err) = &first_err {
                if deleted == 0 {
                    pick(
                        lang,
                        format!("删除失败：{err}"),
                        format!("delete failed: {err}"),
                    )
                } else {
                    pick(
                        lang,
                        format!("已删除 {deleted}/{total} 份快照，部分失败：{err}"),
                        format!("deleted {deleted}/{total} snapshot(s), some failed: {err}"),
                    )
                }
            } else if total == 1 {
                pick(
                    lang,
                    format!("已删除快照 {}", snapshots[0]),
                    format!("deleted snapshot {}", snapshots[0]),
                )
            } else {
                pick(
                    lang,
                    format!("已删除 {total} 份快照"),
                    format!("deleted {total} snapshot(s)"),
                )
            };
            let listed = svc.list(&server, Page::new(1, 500));
            if let Err(err) = &listed {
                msg = pick(
                    lang,
                    format!("{msg}；刷新快照失败：{err}"),
                    format!("{msg}; failed to refresh snapshots: {err}"),
                );
            }
            let _ = tx.send(Msg::Toast(msg));
            if let Ok(page) = listed {
                let _ = tx.send(Msg::Backups {
                    server,
                    snapshots: page.items,
                    error: None,
                });
            }
        });
    }

    fn backup_verify(&self, server: &str, snapshot: &str) {
        let svc = self.mc.backup.clone();
        let lang = self.lang;
        let server = server.to_owned();
        let snapshot = snapshot.to_owned();
        let tx = self.tx.clone();
        self.handle.spawn_blocking(move || {
            let msg = match svc.verify(&server, &snapshot, &mut |_, _| {}) {
                Ok(out) if out.is_healthy() => pick(
                    lang,
                    format!("校验通过 {}", out.snapshot.id),
                    format!("verified {}", out.snapshot.id),
                ),
                Ok(out) => pick(
                    lang,
                    format!("校验发现 {} 个损坏对象", out.broken.len()),
                    format!("verify found {} corrupt object(s)", out.broken.len()),
                ),
                Err(err) => pick(
                    lang,
                    format!("校验失败：{err}"),
                    format!("verify failed: {err}"),
                ),
            };
            let _ = tx.send(Msg::Toast(msg));
        });
    }

    fn backup_prune(&self, server: &str, retention: RetentionInput) {
        let svc = self.mc.backup.clone();
        let lang = self.lang;
        let server = server.to_owned();
        let tx = self.tx.clone();
        self.handle.spawn_blocking(move || {
            let msg = match svc.prune(&server, retention, false) {
                Ok(out) => pick(
                    lang,
                    format!(
                        "已清理：删除 {} 快照 · 回收 {} 字节",
                        out.removed.len(),
                        out.bytes_reclaimed
                    ),
                    format!(
                        "pruned: {} snapshot(s) deleted · {} bytes reclaimed",
                        out.removed.len(),
                        out.bytes_reclaimed
                    ),
                ),
                Err(err) => pick(
                    lang,
                    format!("清理失败：{err}"),
                    format!("prune failed: {err}"),
                ),
            };
            let _ = tx.send(Msg::Toast(msg));
        });
    }

    fn backup_prune_preview(
        &self,
        server: &str,
        retention: RetentionInput,
    ) -> Result<mcsup::service::PruneOutcome, String> {
        self.mc
            .backup
            .prune(server, retention, true)
            .map_err(|err| {
                self.pick(
                    format!("生成清理预览失败：{err}"),
                    format!("failed to preview prune: {err}"),
                )
            })
    }

    fn request_backup_prune_preview(&self, server: &str, retention: RetentionInput) -> bool {
        let svc = self.mc.backup.clone();
        let server = server.to_owned();
        let tx = self.tx.clone();
        let lang = self.lang;
        self.handle.spawn_blocking(move || {
            let result = svc.prune(&server, retention, true).map_err(|err| {
                pick(
                    lang,
                    format!("生成清理预览失败：{err}"),
                    format!("failed to preview prune: {err}"),
                )
            });
            let _ = tx.send(Msg::BackupPrunePreview {
                server,
                retention,
                result,
            });
        });
        true
    }

    fn backup_restore(&self, server: &str, snapshot: &str, target: RestoreTarget) {
        let svc = self.mc.backup.clone();
        let lang = self.lang;
        let server = server.to_owned();
        let snapshot = snapshot.to_owned();
        let tx = self.tx.clone();
        self.handle.spawn_blocking(move || {
            let cancel = CancellationToken::new();
            let msg = match svc.restore(&server, &snapshot, &target, &cancel) {
                Ok(out) => pick(
                    lang,
                    format!("已恢复 {} 文件到 {}", out.files, out.destination.display()),
                    format!(
                        "restored {} file(s) to {}",
                        out.files,
                        out.destination.display()
                    ),
                ),
                Err(err) => pick(
                    lang,
                    format!("恢复失败：{err}"),
                    format!("restore failed: {err}"),
                ),
            };
            let _ = tx.send(Msg::Toast(msg));
        });
    }

    fn java_scan(&self) {
        let java = self.mc.java.clone();
        let tx = self.tx.clone();
        let lang = self.lang;
        self.handle.spawn_blocking(move || {
            let msg = match java.scan(true, &mut |_| {}) {
                Ok(out) => pick(
                    lang,
                    format!("已扫描：登记 {} 个 Java", out.registered),
                    format!("scanned: {} Java runtime(s) registered", out.registered),
                ),
                Err(err) => pick(
                    lang,
                    format!("扫描失败：{err}"),
                    format!("scan failed: {err}"),
                ),
            };
            let _ = tx.send(Msg::Toast(msg));
        });
    }

    fn java_install(&self, major: &str, package: &str) {
        let lang = self.lang;
        let major = match JavaMajor::parse_str(major) {
            Ok(m) => m,
            Err(err) => {
                let _ = self.tx.send(Msg::Toast(pick(
                    lang,
                    format!("Java 版本非法：{err}"),
                    format!("invalid Java version: {err}"),
                )));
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
        let observer = UiTaskObserver::new("java:install", title.clone(), self.tx.clone(), lang);
        self.handle.spawn(async move {
            let cancel = CancellationToken::new();
            let (msg, ok) = match java
                .install(major, package, None, Some(&observer), &cancel)
                .await
            {
                Ok(_) => (
                    pick(
                        lang,
                        format!("已安装 Java {major}"),
                        format!("installed Java {major}"),
                    ),
                    true,
                ),
                Err(err) => (
                    pick(
                        lang,
                        format!("安装失败：{err}"),
                        format!("install failed: {err}"),
                    ),
                    false,
                ),
            };
            finish_task(&tx, "java:install", &title, &msg, ok);
            let _ = tx.send(Msg::Toast(msg));
        });
    }

    fn java_uninstall(&self, path: &str) -> Result<String, String> {
        self.mc
            .java
            .uninstall(Path::new(path))
            .map(|_| {
                self.pick(
                    format!("已卸载 Java：{path}"),
                    format!("uninstalled Java: {path}"),
                )
            })
            .map_err(|err| err.to_string())
    }

    fn plugin_enable(&self, id: &str) -> Result<String, String> {
        let id = PluginId::parse(id).map_err(|err| err.to_string())?;
        self.mc
            .plugins
            .enable(&id)
            .map(|_| {
                self.pick(
                    format!("已启用插件 {}", id.as_str()),
                    format!("enabled plugin {}", id.as_str()),
                )
            })
            .map_err(|err| err.to_string())
    }

    fn plugin_disable(&self, id: &str) -> Result<String, String> {
        let id = PluginId::parse(id).map_err(|err| err.to_string())?;
        self.mc
            .plugins
            .disable(&id)
            .map(|_| {
                self.pick(
                    format!("已停用插件 {}", id.as_str()),
                    format!("disabled plugin {}", id.as_str()),
                )
            })
            .map_err(|err| err.to_string())
    }

    fn plugin_start(&self, id: &str) -> Result<String, String> {
        let id = PluginId::parse(id).map_err(|err| err.to_string())?;
        self.mc
            .plugins
            .start(&id)
            .map(|_| {
                self.pick(
                    format!("已启动插件 {}", id.as_str()),
                    format!("started plugin {}", id.as_str()),
                )
            })
            .map_err(|err| err.to_string())
    }

    fn plugin_stop(&self, id: &str) -> Result<String, String> {
        let id = PluginId::parse(id).map_err(|err| err.to_string())?;
        self.mc
            .plugins
            .stop(&id, Duration::from_secs(10))
            .map(|()| {
                self.pick(
                    format!("已停止插件 {}", id.as_str()),
                    format!("stopped plugin {}", id.as_str()),
                )
            })
            .map_err(|err| err.to_string())
    }

    fn plugin_status(&self, id: &str) -> Result<String, String> {
        let id = PluginId::parse(id).map_err(|err| err.to_string())?;
        self.mc
            .plugins
            .status(&id)
            .map(|st| {
                self.pick(
                    format!(
                        "{}：{}",
                        id.as_str(),
                        plugin_state_label(st.state, self.lang)
                    ),
                    format!(
                        "{}: {}",
                        id.as_str(),
                        plugin_state_label(st.state, self.lang)
                    ),
                )
            })
            .map_err(|err| err.to_string())
    }

    fn plugin_install(&self, source: &str) {
        let mc = Arc::clone(&self.mc);
        let lang = self.lang;
        let source = source.to_owned();
        let tx = self.tx.clone();
        // 安装无字节进度：角落看板显示加载态（脉冲条），完成后转终态
        let _ = tx.send(Msg::Notice(Notice::progress(
            "plugin:install",
            pick(lang, "安装插件", "Install plugin"),
            pick(lang, "拉取并安装…", "fetching and installing…"),
        )));
        self.handle.spawn_blocking(move || {
            let result = (|| -> Result<(String, String, Vec<ChoiceItem>, bool), String> {
                let origin = origin_from_input(&source, lang)?;
                let outcome = mc
                    .plugins
                    .install(&origin, None, false)
                    .map_err(|err| err.to_string())?;
                let record = outcome.record;
                let pending = pending_capabilities(&record, lang);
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
                    verb: PluginVerb::Install,
                    setup,
                    error: None,
                },
                Err(err) => Msg::PluginInstalled {
                    id: String::new(),
                    version: String::new(),
                    pending: Vec::new(),
                    verb: PluginVerb::Install,
                    setup: false,
                    error: Some(pick(
                        lang,
                        format!("安装失败：{err}"),
                        format!("install failed: {err}"),
                    )),
                },
            };
            let level = if matches!(&msg, Msg::PluginInstalled { error: Some(_), .. }) {
                Level::Error
            } else {
                Level::Success
            };
            let _ = tx.send(Msg::NoticeFinish {
                key: "plugin:install".to_owned(),
                title: pick(lang, "安装插件", "Install plugin"),
                level,
                detail: String::new(),
            });
            let _ = tx.send(msg);
        });
    }

    fn plugin_update(&self, id: &str) {
        let mc = Arc::clone(&self.mc);
        let lang = self.lang;
        let id = id.to_owned();
        let tx = self.tx.clone();
        let _ = tx.send(Msg::Notice(Notice::progress(
            "plugin:update",
            pick(lang, "更新插件", "Update plugin"),
            pick(lang, "拉取并升级…", "fetching and upgrading…"),
        )));
        self.handle.spawn_blocking(move || {
            let result = (|| -> Result<(String, String, Vec<ChoiceItem>, bool), String> {
                let pid = PluginId::parse(&id).map_err(|err| err.to_string())?;
                let record = mc.plugins.record(&pid).map_err(|err| err.to_string())?;
                let origin = origin_from_record(record.source.as_deref(), lang)?;
                let outcome = mc
                    .plugins
                    .install_as(&pid, &origin, false)
                    .map_err(|err| err.to_string())?;
                let record = outcome.record;
                let pending = pending_capabilities(&record, lang);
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
                    verb: PluginVerb::Update,
                    setup,
                    error: None,
                },
                Err(err) => Msg::PluginInstalled {
                    id: String::new(),
                    version: String::new(),
                    pending: Vec::new(),
                    verb: PluginVerb::Update,
                    setup: false,
                    error: Some(pick(
                        lang,
                        format!("更新失败：{err}"),
                        format!("update failed: {err}"),
                    )),
                },
            };
            let level = if matches!(&msg, Msg::PluginInstalled { error: Some(_), .. }) {
                Level::Error
            } else {
                Level::Success
            };
            let _ = tx.send(Msg::NoticeFinish {
                key: "plugin:update".to_owned(),
                title: pick(lang, "更新插件", "Update plugin"),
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
        Ok(self.pick(
            format!("已回滚插件 {} 到 {}", record.id, record.version),
            format!("rolled back plugin {} to {}", record.id, record.version),
        ))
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
            Ok(self.pick(
                format!("插件 {} 无需授权", id.as_str()),
                format!("plugin {} needs no grants", id.as_str()),
            ))
        } else {
            Ok(self.pick(
                format!("已授权插件 {}：{}", id.as_str(), granted.join("、")),
                format!("granted plugin {}: {}", id.as_str(), granted.join(", ")),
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
        Ok(self.pick(
            format!("已撤销插件 {} 的能力 {}", id.as_str(), cap),
            format!("revoked capability {} from plugin {}", cap, id.as_str()),
        ))
    }

    fn plugin_remove(&self, id: &str) -> Result<String, String> {
        let id = PluginId::parse(id).map_err(|err| err.to_string())?;
        self.mc.plugins.remove(&id).map_err(|err| err.to_string())?;
        Ok(self.pick(
            format!("已卸载插件 {}", id.as_str()),
            format!("uninstalled plugin {}", id.as_str()),
        ))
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
                let (zh, en) = crate::commands::plugin::capability_summary(cap);
                let summary = pick(self.lang, zh, en);
                ChoiceItem {
                    id: cap.as_str().to_owned(),
                    label: self.pick(
                        format!("{}（{summary}）", cap.as_str()),
                        format!("{} ({summary})", cap.as_str()),
                    ),
                }
            })
            .collect())
    }
}
