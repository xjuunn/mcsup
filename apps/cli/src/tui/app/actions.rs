//! 服务动作分派与生命周期操作

use super::{
    ActionId, App, BackupPane, Confirm, DependencyIntent, ExternalAction, Form, FormPurpose, Level,
    Modal, Mode, Notice, Pending, Picker, PickerPurpose, StartResult, Tab, pick,
};
use crate::tui::form::{Checklist, ChecklistItem};
use crate::tui::model::{ModRow, ModView};

impl App {
    /// 执行一个服务动作
    ///
    /// 生命周期动作（启动/停止/重启）走真实 service 并刷新视图；备份 / Java /
    /// 插件等动作在 [`Self::dispatch_action`] 里分派；其余动作暂提示「功能接线中」。
    pub(super) fn run_id(&mut self, id: ActionId) {
        if self.dispatch_action(id) {
            return;
        }
        let name = self.view.current().map(|s| s.name.clone());
        match id {
            // 启动单独处理：EULA 未同意时弹窗确认
            ActionId::ServerStart => {
                let Some(n) = name else {
                    self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
                    return;
                };
                self.handle_start(n, false);
            }
            ActionId::ServerRestart => {
                let Some(n) = name else {
                    self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
                    return;
                };
                if self.source.request_restart(&n) {
                    self.set_toast(pick(
                        self.lang,
                        format!("正在重启 {n}…"),
                        format!("restarting {n}…"),
                    ));
                    return;
                }
                match self.source.restart_server(&n) {
                    Ok(_) => self.begin_start(&n, true),
                    Err(err) => self.set_toast(err),
                }
            }
            ActionId::ServerStop => {
                let Some(n) = name else {
                    self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
                    return;
                };
                if self.source.request_stop(&n) {
                    self.pending_stop.insert(n.clone());
                    self.set_toast(pick(
                        self.lang,
                        format!("正在停止 {n}…"),
                        format!("stopping {n}…"),
                    ));
                    return;
                }
                match self.source.stop_server(&n) {
                    Ok(msg) => self.finish_stop(&n, msg),
                    Err(err) => self.set_toast(err),
                }
            }
            _ => {
                let desc = id.desc(self.lang);
                self.set_toast(pick(
                    self.lang,
                    format!("{desc}：功能接线中"),
                    format!("{desc}: not wired yet"),
                ));
            }
        }
    }

    /// 处理启动结果：需要 EULA 时弹窗，成功则进入「等待就绪」流程
    pub(super) fn handle_start(&mut self, name: String, accept_eula: bool) {
        if self.source.request_start(&name, accept_eula) {
            self.set_toast(pick(
                self.lang,
                format!("正在启动 {name}…"),
                format!("starting {name}…"),
            ));
            return;
        }
        match self.source.start_server(&name, accept_eula) {
            StartResult::Ok(_msg) => self.begin_start(&name, false),
            StartResult::EulaRequired => self.prompt_eula(name),
            StartResult::ModsBlocked { name, issues } => self.show_start_blocked(&name, &issues),
            StartResult::Err(err) => self.set_toast(err),
        }
    }

    /// 弹出接受 Mojang EULA 确认框
    pub(super) fn prompt_eula(&mut self, name: String) {
        self.open_confirm(
            Confirm::new(
                pick(self.lang, "同意 Mojang EULA", "Accept Mojang EULA"),
                pick(
                    self.lang,
                    format!("{name} 尚未同意 Mojang EULA，接受后才能启动。\n是否接受并启动？"),
                    format!("{name} has not accepted the Mojang EULA yet; it must be accepted to start.\nAccept and start?"),
                ),
            ),
            Pending::AcceptEula(name),
        );
    }

    /// 后台启动 / 重启完成
    pub(super) fn on_start_done(&mut self, name: &str, restarting: bool, result: StartResult) {
        match result {
            StartResult::Ok(_msg) => self.begin_start(name, restarting),
            StartResult::EulaRequired => self.prompt_eula(name.to_owned()),
            StartResult::ModsBlocked { name, issues } => self.show_start_blocked(&name, &issues),
            StartResult::Err(err) => self.set_toast(err),
        }
    }

    /// 启动前 Mod 预检拦截：用可滚动信息浮层展示逐条原因，避免只闪一下 toast
    pub(super) fn show_start_blocked(&mut self, name: &str, issues: &[String]) {
        let title = pick(
            self.lang,
            format!("启动中止 · {name}"),
            format!("Start blocked · {name}"),
        );
        let mut body = pick(
            self.lang,
            format!(
                "服务器 {name} 在启动前检查阶段被拦截，尚未真正启动。\n以下 Mod 会让加载器无法解析，请在 Mod 页停用或补全依赖后重试：\n"
            ),
            format!(
                "Server {name} was stopped during the pre-start check and has not actually started.\nThe following mods would make the loader fail; disable them or resolve their dependencies on the Mods page and retry:\n"
            ),
        );
        for issue in issues {
            body.push_str("\n • ");
            body.push_str(issue);
        }
        body.push_str(&pick(
            self.lang,
            format!("\n\n也可执行 `mcsup server mod fix {name}` 自动修复。"),
            format!("\n\nYou can also run `mcsup server mod fix {name}` to auto-fix."),
        ));
        self.set_toast(pick(
            self.lang,
            format!("启动中止：{name} 的 Mod 预检未通过"),
            format!("start blocked: mod pre-check failed for {name}"),
        ));
        self.open_info(title, body);
    }

    /// 后台停止完成
    pub(super) fn on_stop_done(&mut self, name: &str, result: Result<String, String>) {
        self.pending_stop.remove(name);
        match result {
            Ok(msg) => self.finish_stop(name, msg),
            Err(err) => self.set_toast(err),
        }
    }

    /// 停止成功：提示并刷新视图；若之前正在等待启动就绪，取消等待并收尾通知
    pub(super) fn finish_stop(&mut self, name: &str, msg: String) {
        if self.pending_start.remove(name).is_some() {
            self.notice.finish(
                &format!("start:{name}"),
                name,
                Level::Info,
                &pick(self.lang, "已停止", "stopped"),
            );
        }
        self.set_toast(msg);
        self.reload_workspace();
        self.reload_console();
        self.refresh_tab();
    }

    /// 记录一次启动请求：展示「正在启动」进度，等状态真正到 `Running` 再报成功
    ///
    /// `start_server` 返回 `Ok` 只代表进程已拉起（尚未就绪）。成功提示要等
    /// 状态刷新看到 `Running` 才发，避免「启动瞬间就报成功」的误导。
    pub(super) fn begin_start(&mut self, name: &str, restarting: bool) {
        self.pending_start.insert(name.to_owned(), false);
        let detail = if restarting {
            "正在重启…"
        } else {
            "正在启动…"
        };
        self.notice.upsert(Notice::progress(
            format!("start:{name}"),
            name.to_owned(),
            detail,
        ));
        self.set_toast(if restarting {
            format!("正在重启 {name}…")
        } else {
            format!("正在启动 {name}…")
        });
        self.reload_workspace();
        self.reload_console();
        self.refresh_tab();
    }

    /// 分派备份 / Java / 插件动作；命中返回 `true`（已处理并设置提示 / 浮层）
    #[allow(clippy::too_many_lines)] // 动作到处理的集中分派表，拆开反而难查
    pub(super) fn dispatch_action(&mut self, id: ActionId) -> bool {
        if self.server_tools_action(id) {
            return true;
        }
        match id {
            ActionId::ServerCreate => self.open_server_create(),
            ActionId::ServerRemove => self.open_remove_selected(),
            ActionId::RemoteConnect => self.open_remote_connect(),
            ActionId::ConfigShow => self.show_config(),
            ActionId::ConfigSet | ActionId::ConfigUnset => {
                self.open_config_key_picker(id == ActionId::ConfigUnset);
            }
            ActionId::WorkspaceUse => self.open_workspace_picker(),
            ActionId::WorkspaceInit => self.open_workspace_init(),
            ActionId::WorkspaceDoctor => {
                self.set_toast(pick(self.lang, "正在体检工作区…", "checking workspace…"));
                self.source.workspace_doctor();
            }
            ActionId::ServerBackupCreate => {
                let Some(server) = self.action_server_name() else {
                    self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
                    return true;
                };
                self.open_backup_create_form(&server);
            }
            ActionId::ServerBackupLabel => {
                let Some(server) = self.action_server_name() else {
                    self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
                    return true;
                };
                let Some(snap) = self.selected_snapshot_summary() else {
                    self.set_toast(pick(
                        self.lang,
                        "请先在「备份」页选择快照",
                        "select a snapshot on the Backups tab first",
                    ));
                    return true;
                };
                let snapshot = snap.id.to_string();
                let label = snap.label.clone().unwrap_or_default();
                self.open_backup_label_form(&server, &snapshot, &label);
            }
            ActionId::ServerBackupCopyId => {
                let Some(snap) = self.selected_snapshot_summary() else {
                    self.set_toast(pick(
                        self.lang,
                        "请先在「备份」页选择快照",
                        "select a snapshot on the Backups tab first",
                    ));
                    return true;
                };
                let id = snap.id.to_string();
                self.copy_snapshot_id(&id);
            }
            ActionId::ServerBackupVerify => {
                let Some(server) = self.action_server_name() else {
                    self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
                    return true;
                };
                let snapshots: Vec<String> = if self.tab == Tab::Backups
                    && self.backup_pane == BackupPane::Snapshots
                    && !self.backup_selection.is_empty()
                {
                    self.backup_rows
                        .iter()
                        .filter(|snap| self.backup_selection.contains(snap.id.as_str()))
                        .map(|snap| snap.id.as_str().to_owned())
                        .collect()
                } else {
                    self.selected_snapshot_summary()
                        .map(|snap| vec![snap.id.as_str().to_owned()])
                        .unwrap_or_default()
                };
                if snapshots.is_empty() {
                    self.set_toast(pick(
                        self.lang,
                        "请先在「备份」页选择快照",
                        "select a snapshot on the Backups tab first",
                    ));
                    return true;
                }
                if snapshots.len() == 1 {
                    self.set_toast(pick(
                        self.lang,
                        format!("校验 {}…", snapshots[0]),
                        format!("verifying {}…", snapshots[0]),
                    ));
                } else {
                    self.set_toast(pick(
                        self.lang,
                        format!("校验 {} 份快照…", snapshots.len()),
                        format!("verifying {} snapshot(s)…", snapshots.len()),
                    ));
                }
                for snapshot in snapshots {
                    self.source.backup_verify(&server, &snapshot);
                }
            }
            ActionId::ServerBackupDelete => {
                let Some(server) = self.action_server_name() else {
                    self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
                    return true;
                };
                let snapshots: Vec<String> = if self.tab == Tab::Backups
                    && self.backup_pane == BackupPane::Snapshots
                    && !self.backup_selection.is_empty()
                {
                    self.backup_rows
                        .iter()
                        .filter(|snap| self.backup_selection.contains(snap.id.as_str()))
                        .map(|snap| snap.id.as_str().to_owned())
                        .collect()
                } else {
                    self.selected_snapshot_summary()
                        .map(|snap| vec![snap.id.as_str().to_owned()])
                        .unwrap_or_default()
                };
                if snapshots.is_empty() {
                    self.set_toast(pick(
                        self.lang,
                        "请先在「备份」页选择快照",
                        "select a snapshot on the Backups tab first",
                    ));
                    return true;
                }
                let title = if snapshots.len() == 1 {
                    pick(
                        self.lang,
                        format!("删除快照 {}", snapshots[0]),
                        format!("Delete snapshot {}", snapshots[0]),
                    )
                } else {
                    pick(
                        self.lang,
                        format!("批量删除 {} 份快照", snapshots.len()),
                        format!("Delete {} snapshots", snapshots.len()),
                    )
                };
                self.open_confirm(
                    Confirm::typed(
                        title,
                        pick(
                            self.lang,
                            "删除不可恢复；输入服务器名确认",
                            "this cannot be undone; type the server name to confirm",
                        ),
                        server.clone(),
                    ),
                    Pending::DeletePrompt { server, snapshots },
                );
            }
            ActionId::ServerBackupRestore => {
                let Some(server) = self.action_server_name() else {
                    self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
                    return true;
                };
                let Some(snap) = self.selected_snapshot_summary() else {
                    self.set_toast(pick(
                        self.lang,
                        "请先在「备份」页选择快照",
                        "select a snapshot on the Backups tab first",
                    ));
                    return true;
                };
                if !snap.status.is_restorable() {
                    self.set_toast(pick(
                        self.lang,
                        "该快照未完成，不能恢复",
                        "this snapshot is not complete and cannot be restored",
                    ));
                    return true;
                }
                let snapshot = snap.id.to_string();
                self.open_backup_restore_picker(&server, &snapshot);
            }
            ActionId::ServerBackupPrune => {
                let Some(server) = self.action_server_name() else {
                    self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
                    return true;
                };
                if self.tab != Tab::Backups || self.backup_rows.is_empty() {
                    self.open_backup_prune_form(&server);
                    return true;
                }
                let latest_full = self.backup_rows.iter().position(|snap| {
                    snap.kind == mcsup::domain::backup::BackupKind::Full
                        && snap.status.is_restorable()
                });
                let Some(full_index) = latest_full else {
                    self.open_backup_prune_form(&server);
                    return true;
                };
                let ids: Vec<String> = self
                    .backup_rows
                    .iter()
                    .skip(full_index + 1)
                    .map(|snap| snap.id.as_str().to_owned())
                    .collect();
                if ids.is_empty() {
                    self.set_toast(pick(
                        self.lang,
                        "没有早于最新全量备份的快照",
                        "no snapshots older than the latest full backup",
                    ));
                    return true;
                }
                let count = ids.len();
                self.backup_selection = ids.into_iter().collect();
                self.backup_pane = BackupPane::Snapshots;
                self.backup_selected = full_index + 1;
                self.filter.reset();
                self.mode = Mode::Select;
                self.set_toast(pick(
                    self.lang,
                    format!("已选择 {count} 份旧快照，按 Space d 批量删除"),
                    format!("selected {count} old snapshot(s); press Space d to delete"),
                ));
            }
            ActionId::ServerBackupList => {
                if self.tab == Tab::Backups {
                    self.backup_loading = false;
                    self.load_backups();
                } else {
                    self.refresh_tab();
                }
                self.set_toast(pick(self.lang, "已刷新备份", "backups refreshed"));
            }
            ActionId::ServerModAdd => self.open_mod_add_form(),
            ActionId::WorkspaceRemove => self.open_workspace_remove_picker(),
            ActionId::RemoteList => {
                self.refresh_tab();
                self.set_toast(pick(self.lang, "已刷新远端列表", "remotes refreshed"));
            }
            ActionId::RemoteStatus => self.remote_status_action(),
            ActionId::RemoteDisconnect => self.remote_disconnect_action(),
            ActionId::RemoteRevoke => self.open_remote_revoke_form(),
            ActionId::PluginList => {
                self.refresh_tab();
                self.set_toast(pick(self.lang, "已刷新插件列表", "plugins refreshed"));
            }
            ActionId::PluginCall => self.open_plugin_call_form(),
            ActionId::PluginSetup => self.plugin_setup_action(),
            ActionId::ConfigEdit => {
                self.external_request = Some(ExternalAction::ConfigEdit);
            }
            ActionId::JavaList
            | ActionId::JavaScan
            | ActionId::JavaInstall
            | ActionId::JavaUninstall => {
                self.java_action(id);
            }
            ActionId::PluginEnable
            | ActionId::PluginDisable
            | ActionId::PluginStart
            | ActionId::PluginStop
            | ActionId::PluginStatus => {
                self.plugin_action(id);
            }
            ActionId::PluginInstall | ActionId::PluginUpdate | ActionId::PluginRollback => {
                self.plugin_write_action(id);
            }
            ActionId::PluginRemove
            | ActionId::PluginGrant
            | ActionId::PluginRevoke
            | ActionId::PluginVerify
            | ActionId::PluginLogs => {
                self.plugin_admin_action(id);
            }
            ActionId::RemotePing => self.remote_ping_action(),
            ActionId::RemoteReconnect => self.remote_reconnect_action(),
            _ => return false,
        }
        true
    }

    /// 服务器属性 / 设置 / 链接 / Mod 动作
    pub(super) fn server_tools_action(&mut self, id: ActionId) -> bool {
        match id {
            ActionId::ServerSet => self.open_settings(),
            ActionId::ServerLink => self.open_server_link(),
            ActionId::ServerProps => self.open_server_props(),
            ActionId::ServerModFix => self.open_mod_fix(),
            ActionId::ServerModEnable
            | ActionId::ServerModResolveDeps
            | ActionId::ServerModDisable
            | ActionId::ServerModRemove
            | ActionId::ServerModUpdate
            | ActionId::ServerModOutdated => self.mod_action(id),
            _ => return false,
        }
        true
    }

    /// Mod 页动作：启用 / 停用 / 移除 / 补全依赖 / 更新 / 过时
    #[allow(clippy::too_many_lines)]
    pub(super) fn mod_action(&mut self, id: ActionId) {
        let Some(server) = self.action_server_name() else {
            self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
            return;
        };
        match id {
            ActionId::ServerModDisable => {
                let files = self.selected_mod_files();
                if files.is_empty() {
                    self.set_toast(pick(
                        self.lang,
                        "请先在「Mod」页选择文件",
                        "select a file on the Mods tab first",
                    ));
                    return;
                }
                let dependents = self.dependents_to_disable(&files);
                if !dependents.is_empty() {
                    let title = self.mod_target_title(&files, "停用 Mod", "Disable mods");
                    let message = pick(
                        self.lang,
                        "停用所选 Mod 会导致以下已启用 Mod 缺少依赖。\n勾选并确认将同时停用它们；未勾选的 Mod 会保留，并在列表中标记「缺依赖」。",
                        "Disabling the selected mod(s) will leave these enabled mods with missing dependencies.\nChecked mods will be disabled too; unchecked mods stay enabled and will be marked as missing dependencies.",
                    );
                    self.open_dependency_checklist(
                        title,
                        message,
                        &dependents,
                        DependencyIntent::Disable {
                            server,
                            targets: files,
                        },
                    );
                    return;
                }
                self.disable_mod_files(&server, &files);
            }
            ActionId::ServerModRemove => {
                let files = self.selected_mod_files();
                if files.is_empty() {
                    self.set_toast(pick(
                        self.lang,
                        "请先在「Mod」页选择文件",
                        "select a file on the Mods tab first",
                    ));
                    return;
                }
                let dependents = self.dependents_to_disable(&files);
                if !dependents.is_empty() {
                    let title = self.mod_target_title(&files, "移除 Mod", "Remove mods");
                    let message = pick(
                        self.lang,
                        "移除所选 Mod 会导致以下已启用 Mod 缺少依赖。\n确认将移除目标 Mod，并停用勾选的依赖 Mod；未勾选的 Mod 会保留，并在列表中标记「缺依赖」。",
                        "Removing the selected mod(s) will leave these enabled mods with missing dependencies.\nConfirming removes the target mod(s) and disables the checked dependents; unchecked mods stay enabled and will be marked as missing dependencies.",
                    );
                    self.open_dependency_checklist(
                        title,
                        message,
                        &dependents,
                        DependencyIntent::Remove {
                            server,
                            targets: files,
                        },
                    );
                    return;
                }
                let (title, body) = if files.len() == 1 {
                    let file = &files[0];
                    (
                        pick(
                            self.lang,
                            format!("移除 Mod {file}"),
                            format!("Remove mod {file}"),
                        ),
                        pick(
                            self.lang,
                            format!("移入回收站，可恢复；确认移除 {file}？"),
                            format!("moved to trash and recoverable; remove {file}?"),
                        ),
                    )
                } else {
                    let count = files.len();
                    (
                        pick(
                            self.lang,
                            format!("批量移除 {count} 个 Mod"),
                            format!("Remove {count} mods"),
                        ),
                        pick(
                            self.lang,
                            format!("移入回收站，可恢复；确认移除这 {count} 个 Mod？"),
                            format!("moved to trash and recoverable; remove these {count} mods?"),
                        ),
                    )
                };
                self.open_confirm(
                    Confirm::new(title, body),
                    Pending::ModRemove { server, files },
                );
            }
            ActionId::ServerModEnable => {
                if self.mods_view != ModView::Disabled {
                    self.set_toast(pick(
                        self.lang,
                        "请先在「已停用」视图选择要启用的 Mod",
                        "select mods in the Disabled view to enable",
                    ));
                    return;
                }
                let files = self.selected_mod_files();
                if files.is_empty() {
                    self.set_toast(pick(
                        self.lang,
                        "请先在「Mod」页选择文件",
                        "select a file on the Mods tab first",
                    ));
                    return;
                }
                let dependencies = self.dependencies_to_enable(&files);
                let dependents = self.dependents_to_enable(&files);
                if !dependencies.is_empty() || !dependents.is_empty() {
                    let title = self.mod_target_title(&files, "启用 Mod", "Enable mods");
                    let message = if !dependencies.is_empty() && dependents.is_empty() {
                        pick(
                            self.lang,
                            "启用所选 Mod 需要以下已停用的依赖。\n勾选并确认将同时启用它们；未勾选的 Mod 保持停用。",
                            "Enabling the selected mod(s) requires the following disabled dependencies.\nChecked mods will be enabled together; unchecked mods stay disabled.",
                        )
                    } else if dependencies.is_empty() {
                        pick(
                            self.lang,
                            "启用所选 Mod 时，以下已停用 Mod 也依赖它。\n勾选并确认将同时启用它们；未勾选的 Mod 保持停用。",
                            "The following disabled mods also depend on the selected mod(s).\nChecked mods will be enabled together; unchecked mods stay disabled.",
                        )
                    } else {
                        pick(
                            self.lang,
                            "启用所选 Mod 需要以下已停用的依赖，且以下已停用 Mod 也依赖它。\n勾选并确认将同时启用它们；未勾选的 Mod 保持停用。",
                            "Enabling the selected mod(s) requires the following disabled dependencies, and the following disabled mods also depend on them.\nChecked mods will be enabled together; unchecked mods stay disabled.",
                        )
                    };
                    let mut rows = dependencies;
                    for dependent in dependents {
                        if !rows.iter().any(|row| row.file == dependent.file) {
                            rows.push(dependent);
                        }
                    }
                    self.open_dependency_checklist(
                        title,
                        message,
                        &rows,
                        DependencyIntent::Enable {
                            server,
                            targets: files,
                        },
                    );
                    return;
                }
                self.enable_mod_files(&server, &files);
            }
            ActionId::ServerModResolveDeps => self.resolve_selected_mod_deps(&server),
            ActionId::ServerModUpdate => {
                self.set_toast(pick(
                    self.lang,
                    format!("正在检查 {server} 的 Mod 更新…"),
                    format!("checking {server} mod updates…"),
                ));
                self.source.mod_update_plan(&server);
            }
            ActionId::ServerModOutdated => {
                self.set_toast(pick(
                    self.lang,
                    format!("正在检查 {server} 的 Mod 更新…"),
                    format!("checking {server} mod updates…"),
                ));
                self.source.mod_outdated(&server);
            }
            _ => {}
        }
    }

    /// 生成带目标数量的弹窗标题
    fn mod_target_title(&self, files: &[String], zh: &str, en: &str) -> String {
        if files.len() == 1 {
            pick(
                self.lang,
                format!("{zh} · {}", files[0]),
                format!("{en} · {}", files[0]),
            )
        } else {
            pick(
                self.lang,
                format!("{zh} · {} 项", files.len()),
                format!("{en} · {} items", files.len()),
            )
        }
    }

    /// 打开依赖影响确认列表
    fn open_dependency_checklist(
        &mut self,
        title: String,
        message: String,
        rows: &[ModRow],
        intent: DependencyIntent,
    ) {
        let items = rows
            .iter()
            .map(|row| ChecklistItem {
                id: row.file.clone(),
                label: row.name.clone(),
                detail: format!("{} · {}", row.file, row.summary(self.lang)),
            })
            .collect();
        self.modal = Some(Modal::Checklist {
            checklist: Checklist::new(title, message, items),
            intent,
        });
    }

    /// 找出停用/移除目标后会被影响的已启用 Mod
    fn dependents_to_disable(&self, targets: &[String]) -> Vec<ModRow> {
        let provided: Vec<String> = self
            .mod_rows
            .iter()
            .filter(|row| targets.contains(&row.file))
            .flat_map(|row| row.provides.iter().cloned())
            .collect();
        if provided.is_empty() {
            return Vec::new();
        }
        self.mod_rows
            .iter()
            .filter(|row| !targets.contains(&row.file) && row.depends_on(&provided))
            .cloned()
            .collect()
    }

    /// 找出启用目标时可以一并启用的已停用依赖方
    fn dependents_to_enable(&self, targets: &[String]) -> Vec<ModRow> {
        let provided: Vec<String> = self
            .disabled_mods
            .iter()
            .filter(|row| targets.contains(&row.file))
            .flat_map(|row| row.provides.iter().cloned())
            .collect();
        if provided.is_empty() {
            return Vec::new();
        }
        self.disabled_mods
            .iter()
            .filter(|row| !targets.contains(&row.file) && row.depends_on(&provided))
            .cloned()
            .collect()
    }

    /// 找出启用目标所需的已停用依赖（递归包含依赖的依赖）
    fn dependencies_to_enable(&self, targets: &[String]) -> Vec<ModRow> {
        let mut present: Vec<String> = self
            .mod_rows
            .iter()
            .flat_map(|row| row.provides.iter().cloned())
            .collect();
        let mut queue: Vec<ModRow> = Vec::new();
        let mut seen: Vec<String> = targets.to_vec();
        for target in targets {
            if let Some(row) = self.disabled_mods.iter().find(|row| &row.file == target) {
                present.extend(row.provides.iter().cloned());
                queue.push(row.clone());
            }
        }
        let mut dependencies = Vec::new();
        let mut cursor = 0;
        while cursor < queue.len() {
            let row = queue[cursor].clone();
            cursor += 1;
            for dep in &row.depends {
                if mcsup::domain::mod_::id_is_provided(&present, dep) {
                    continue;
                }
                let Some(provider) = self.disabled_mods.iter().find(|candidate| {
                    candidate.provides_id(dep) && !seen.contains(&candidate.file)
                }) else {
                    continue;
                };
                seen.push(provider.file.clone());
                present.extend(provider.provides.iter().cloned());
                dependencies.push(provider.clone());
                queue.push(provider.clone());
            }
        }
        dependencies
    }

    /// 执行依赖确认列表的选择结果
    pub(super) fn execute_dependency_intent(
        &mut self,
        intent: DependencyIntent,
        selected: Vec<String>,
    ) {
        match intent {
            DependencyIntent::Disable {
                server,
                mut targets,
            } => {
                for file in selected {
                    if !targets.contains(&file) {
                        targets.push(file);
                    }
                }
                self.disable_mod_files(&server, &targets);
            }
            DependencyIntent::Enable {
                server,
                mut targets,
            } => {
                for file in selected {
                    if !targets.contains(&file) {
                        targets.push(file);
                    }
                }
                self.enable_mod_files(&server, &targets);
            }
            DependencyIntent::Remove { server, targets } => {
                self.remove_mod_files_with_dependents(&server, &targets, &selected);
            }
        }
    }

    /// 执行一批 Mod 停用并刷新
    fn disable_mod_files(&mut self, server: &str, files: &[String]) {
        let result = self.apply_mod_disable(server, files);
        self.finish_mods(result);
    }

    /// 执行一批 Mod 启用并刷新
    fn enable_mod_files(&mut self, server: &str, files: &[String]) {
        let result = self.apply_mod_enable(server, files);
        self.finish_mods(result);
    }

    /// 执行一批 Mod 移除并刷新（无依赖方时使用）
    pub(super) fn remove_mod_files(&mut self, server: &str, files: &[String]) {
        self.remove_mod_files_with_dependents(server, files, &[]);
    }

    fn remove_mod_files_with_dependents(
        &mut self,
        server: &str,
        targets: &[String],
        disable: &[String],
    ) {
        let mut messages = Vec::new();
        let mut errors = Vec::new();
        for file in targets {
            match self.source.mod_remove(server, file) {
                Ok(message) => messages.push(message),
                Err(err) => errors.push(err),
            }
        }
        for file in disable {
            match self.source.mod_disable(server, file) {
                Ok(message) => messages.push(message),
                Err(err) => errors.push(err),
            }
        }
        let result = if errors.is_empty() {
            if targets.len() == 1 && disable.is_empty() {
                Ok(messages.into_iter().next().unwrap_or_default())
            } else if disable.is_empty() {
                Ok(pick(
                    self.lang,
                    format!("已移除 {} 个 Mod", targets.len()),
                    format!("removed {} mod(s)", targets.len()),
                ))
            } else {
                Ok(pick(
                    self.lang,
                    format!(
                        "已移除 {} 个 Mod，并停用 {} 个依赖 Mod",
                        targets.len(),
                        disable.len()
                    ),
                    format!(
                        "removed {} mod(s) and disabled {} dependent mod(s)",
                        targets.len(),
                        disable.len()
                    ),
                ))
            }
        } else {
            let mut detail = errors.join("; ");
            if !messages.is_empty() {
                detail = pick(
                    self.lang,
                    format!("{} 项已完成，其余失败：{detail}", messages.len()),
                    format!("{} applied; failed: {detail}", messages.len()),
                );
            }
            Err(detail)
        };
        self.finish_mods(result);
    }

    fn apply_mod_disable(&self, server: &str, files: &[String]) -> Result<String, String> {
        let count = files.len();
        let mut messages = Vec::new();
        let mut errors = Vec::new();
        for file in files {
            match self.source.mod_disable(server, file) {
                Ok(message) => messages.push(message),
                Err(err) => errors.push(err),
            }
        }
        if errors.is_empty() {
            Ok(if count == 1 {
                messages.into_iter().next().unwrap_or_default()
            } else {
                pick(
                    self.lang,
                    format!("已停用 {count} 个 Mod"),
                    format!("disabled {count} mod(s)"),
                )
            })
        } else {
            let mut detail = errors.join("; ");
            if !messages.is_empty() {
                detail = pick(
                    self.lang,
                    format!("{} 个已停用，其余失败：{detail}", messages.len()),
                    format!("{} disabled; failed: {detail}", messages.len()),
                );
            }
            Err(detail)
        }
    }

    fn apply_mod_enable(&self, server: &str, files: &[String]) -> Result<String, String> {
        let count = files.len();
        let mut messages = Vec::new();
        let mut errors = Vec::new();
        for file in files {
            match self.source.mod_enable(server, file) {
                Ok(message) => messages.push(message),
                Err(err) => errors.push(err),
            }
        }
        if errors.is_empty() {
            Ok(if count == 1 {
                messages.into_iter().next().unwrap_or_default()
            } else {
                pick(
                    self.lang,
                    format!("已启用 {count} 个 Mod"),
                    format!("enabled {count} mod(s)"),
                )
            })
        } else {
            let mut detail = errors.join("; ");
            if !messages.is_empty() {
                detail = pick(
                    self.lang,
                    format!("{} 个已启用，其余失败：{detail}", messages.len()),
                    format!("{} enabled; failed: {detail}", messages.len()),
                );
            }
            Err(detail)
        }
    }

    /// 一键补全当前 Mod 的缺失依赖：优先启用已停用的提供方，其余交给修复流程下载
    fn resolve_selected_mod_deps(&mut self, server: &str) {
        if matches!(self.mods_view, ModView::Disabled | ModView::Uninstalled) {
            self.set_toast(pick(
                self.lang,
                "请在已启用 / 问题 / 可更新视图选择 Mod",
                "select a mod in the Enabled / Issues / Updates view",
            ));
            return;
        }
        let Some(file) = self
            .tab_rows
            .get(self.row_selected)
            .and_then(|row| row.id.clone())
        else {
            self.set_toast(pick(self.lang, "请先选择 Mod", "select a mod first"));
            return;
        };
        let Some(row) = self.mod_rows.iter().find(|row| row.file == file).cloned() else {
            self.set_toast(pick(self.lang, "请先选择 Mod", "select a mod first"));
            return;
        };
        if row.missing_deps.is_empty() {
            self.set_toast(pick(
                self.lang,
                "当前 Mod 没有缺失依赖",
                "this mod has no missing dependencies",
            ));
            return;
        }
        let mut providers: Vec<String> = Vec::new();
        let mut remaining = Vec::new();
        for dep in &row.missing_deps {
            if let Some(provider) = self
                .disabled_mods
                .iter()
                .find(|entry| entry.provides_id(dep))
            {
                if !providers.contains(&provider.file) {
                    providers.push(provider.file.clone());
                }
            } else {
                remaining.push(dep.clone());
            }
        }
        if !providers.is_empty() {
            let result = self.apply_mod_enable(server, &providers);
            if remaining.is_empty() {
                self.finish_mods(result);
                return;
            }
            if let Err(err) = result {
                self.set_toast(err);
            }
            self.refresh_tab();
            self.request_mods();
        }
        self.set_toast(pick(
            self.lang,
            format!("正在分析剩余缺失依赖：{}…", remaining.join(", ")),
            format!(
                "analyzing remaining missing dependencies: {}…",
                remaining.join(", ")
            ),
        ));
        self.source.mod_fix_plan(server, false);
    }

    /// 插件管理动作：卸载 / 授予能力 / 撤销能力
    pub(super) fn plugin_admin_action(&mut self, id: ActionId) {
        let Some(pid) = self.selected_id(Tab::Plugins) else {
            self.set_toast(pick(
                self.lang,
                "请先在「插件」页选择插件",
                "select a plugin on the Plugins tab first",
            ));
            return;
        };
        match id {
            ActionId::PluginRemove => {
                self.open_confirm(
                    Confirm::typed(
                        pick(self.lang, format!("卸载插件 {pid}"), format!("Uninstall plugin {pid}")),
                        pick(
                            self.lang,
                            "将删除产物、记录、日志与数据，不可恢复；输入插件 id 确认",
                            "this deletes artifacts, records, logs and data and cannot be undone; type the plugin id to confirm",
                        ),
                        pid.clone(),
                    ),
                    Pending::PluginRemove(pid),
                );
            }
            ActionId::PluginVerify => {
                self.set_toast(pick(
                    self.lang,
                    format!("正在校验插件 {pid}…"),
                    format!("verifying plugin {pid}…"),
                ));
                self.source.plugin_verify(&pid);
            }
            ActionId::PluginLogs => {
                self.set_toast(pick(
                    self.lang,
                    format!("正在读取插件 {pid} 的日志…"),
                    format!("reading logs of plugin {pid}…"),
                ));
                self.source.plugin_logs(&pid);
            }
            ActionId::PluginGrant | ActionId::PluginRevoke => {
                let granted = id == ActionId::PluginRevoke;
                let choices = match self.source.plugin_capability_choices(&pid, granted) {
                    Ok(choices) => choices,
                    Err(err) => {
                        self.set_toast(err);
                        return;
                    }
                };
                if choices.is_empty() {
                    self.set_toast(if granted {
                        pick(
                            self.lang,
                            "该插件没有已授权能力",
                            "this plugin has no granted capabilities",
                        )
                    } else {
                        pick(
                            self.lang,
                            "该插件没有待授权能力",
                            "this plugin has no pending capabilities",
                        )
                    });
                    return;
                }
                let labels: Vec<String> = choices.iter().map(|item| item.label.clone()).collect();
                self.pending_choices = choices;
                let purpose = if granted {
                    PickerPurpose::PluginRevoke { id: pid }
                } else {
                    PickerPurpose::PluginGrant { id: pid }
                };
                self.modal = Some(Modal::Picker {
                    picker: Picker::new(
                        if granted {
                            pick(
                                self.lang,
                                "选择要撤销的能力",
                                "choose a capability to revoke",
                            )
                        } else {
                            pick(
                                self.lang,
                                "选择要授予的能力",
                                "choose a capability to grant",
                            )
                        },
                        labels,
                    ),
                    purpose,
                });
            }
            _ => {}
        }
    }

    /// 打开链接外部目录表单
    pub(super) fn open_server_link(&mut self) {
        use crate::tui::form::{ChoiceOption, Field};
        let mut fields = vec![
            Field::required("path", pick(self.lang, "目录路径", "directory path"), ""),
            Field::text("name", pick(self.lang, "服务器名", "server name"), ""),
        ];
        let choices = self.source.workspace_choices().unwrap_or_default();
        if choices.is_empty() {
            fields.push(Field::text(
                "workspace",
                pick(
                    self.lang,
                    "工作区（留空当前）",
                    "workspace (blank = current)",
                ),
                "",
            ));
        } else {
            let default = choices
                .first()
                .map(|item| item.id.clone())
                .unwrap_or_default();
            let options = choices
                .into_iter()
                .map(|item| ChoiceOption::new(item.id, item.label))
                .collect();
            fields.push(Field::choice(
                "workspace",
                pick(self.lang, "目标工作区", "target workspace"),
                default,
                options,
            ));
        }
        self.modal = Some(Modal::Form {
            form: Form::new(
                pick(self.lang, "链接服务器目录", "Link server directory"),
                fields,
            ),
            purpose: FormPurpose::ServerLink,
        });
    }

    /// 提交链接目录表单
    pub(super) fn submit_server_link(&mut self, pairs: &[(String, String)]) {
        let get = |key: &str| {
            pairs
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.trim().to_owned())
                .unwrap_or_default()
        };
        let path = get("path");
        let name = get("name");
        let workspace = get("workspace");
        if path.is_empty() {
            self.set_toast(pick(
                self.lang,
                "目录路径不能为空",
                "directory path cannot be empty",
            ));
            return;
        }
        let workspace = (!workspace.is_empty()).then_some(workspace.as_str());
        match self.source.server_link_in(workspace, &path, &name) {
            Ok(msg) => {
                self.set_toast(msg);
                self.reload_workspace();
                self.reload_console();
                self.refresh_tab();
            }
            Err(err) => self.set_toast(err),
        }
    }

    /// 选择配置键（设置或重置）
    pub(super) fn open_config_key_picker(&mut self, unset: bool) {
        let choices = self.source.config_keys();
        if choices.is_empty() {
            self.set_toast(pick(
                self.lang,
                "没有可用的配置项",
                "no config entries available",
            ));
            return;
        }
        let labels: Vec<String> = choices.iter().map(|item| item.label.clone()).collect();
        self.pending_choices = choices;
        self.modal = Some(Modal::Picker {
            picker: Picker::new(
                if unset {
                    pick(self.lang, "重置配置项", "Reset config entry")
                } else {
                    pick(self.lang, "设置配置项", "Set config entry")
                },
                labels,
            ),
            purpose: PickerPurpose::ConfigKey { unset },
        });
    }

    /// 提交配置项设置表单
    pub(super) fn submit_config_set(&mut self, key: &str, pairs: &[(String, String)]) {
        let value = pairs
            .iter()
            .find(|(k, _)| k == "value")
            .map(|(_, v)| v.trim().to_owned())
            .unwrap_or_default();
        let result = self.source.config_set(key, &value);
        self.finish_sync(result);
    }

    /// 打开当前服务器的属性设置面板
    pub(super) fn open_server_props(&mut self) {
        use crate::tui::form::Field;

        let Some(server) = self.view.current().map(|s| s.name.clone()) else {
            self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
            return;
        };
        let entries = match self.source.server_props_entries(&server) {
            Ok(entries) => entries,
            Err(err) => {
                self.set_toast(err);
                return;
            }
        };
        if entries.is_empty() {
            self.set_toast(pick(
                self.lang,
                format!("{server} 尚无 server.properties（服务器首次启动后由服务端生成）"),
                format!(
                    "{server} has no server.properties yet (the server writes it on first start)"
                ),
            ));
            return;
        }
        let fields = entries
            .iter()
            .map(|(key, value)| Field::text(key, key.clone(), value.clone()))
            .collect();
        let title = pick(
            self.lang,
            format!("服务器属性 · {server}（{} 项）", entries.len()),
            format!("Server properties · {server} ({} entries)", entries.len()),
        );
        self.modal = Some(Modal::Form {
            form: Form::new(title, fields),
            purpose: FormPurpose::ServerProps {
                server,
                original: entries,
            },
        });
    }

    /// 提交属性设置面板：只写入有改动的键值
    pub(super) fn submit_server_props(
        &mut self,
        server: &str,
        original: &[(String, String)],
        pairs: &[(String, String)],
    ) {
        let mut updates = Vec::new();
        for (key, value) in pairs {
            let unchanged = original
                .iter()
                .find(|(original_key, _)| original_key == key)
                .is_some_and(|(_, original_value)| original_value == value);
            if !unchanged {
                updates.push((key.clone(), value.clone()));
            }
        }
        if updates.is_empty() {
            self.set_toast(pick(self.lang, "属性未修改", "no property changes"));
            return;
        }
        match self.source.server_props_set(server, &updates) {
            Ok(msg) => self.set_toast(msg),
            Err(err) => self.set_toast(err),
        }
    }

    /// 打开初始化工作区表单
    pub(super) fn open_workspace_init(&mut self) {
        use crate::tui::form::{ChoiceOption, Field};
        let origins = self.source.workspace_origins();
        let default = origins
            .first()
            .map_or_else(|| "local".to_owned(), |item| item.id.clone());
        let options = origins
            .into_iter()
            .map(|item| ChoiceOption::new(item.id, item.label))
            .collect();
        let fields = vec![
            Field::choice(
                "origin",
                pick(self.lang, "来源", "origin"),
                default,
                options,
            ),
            Field::text("name", pick(self.lang, "工作区名称", "workspace name"), ""),
            Field::text(
                "dir",
                pick(
                    self.lang,
                    "目录路径（远端必填）",
                    "directory path (required for remote)",
                ),
                "",
            ),
        ];
        self.modal = Some(Modal::Form {
            form: Form::new(pick(self.lang, "初始化工作区", "Init workspace"), fields),
            purpose: FormPurpose::WorkspaceInit,
        });
    }

    /// 提交初始化工作区表单
    pub(super) fn submit_workspace_init(&mut self, pairs: &[(String, String)]) {
        let get = |key: &str| {
            pairs
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.trim().to_owned())
                .unwrap_or_default()
        };
        let origin = get("origin");
        let name = get("name");
        let dir = get("dir");
        if name.is_empty() && dir.is_empty() {
            self.set_toast(pick(
                self.lang,
                "工作区名称或目录至少填一项",
                "fill in a workspace name or directory",
            ));
            return;
        }
        let origin = (!origin.is_empty()).then_some(origin.as_str());
        match self.source.workspace_init_in(origin, &name, &dir) {
            Ok(msg) => {
                self.set_toast(msg);
                self.reload_workspace();
                self.reload_console();
                self.refresh_tab();
            }
            Err(err) => self.set_toast(err),
        }
    }

    /// 重连远端页选中的远端
    pub(super) fn remote_reconnect_action(&mut self) {
        let Some(name) = self.selected_id(Tab::Remotes) else {
            self.set_toast(pick(
                self.lang,
                "请先在「远端」页选择远端",
                "select a remote on the Remotes tab first",
            ));
            return;
        };
        self.set_toast(pick(
            self.lang,
            format!("正在重连 {name}…"),
            format!("reconnecting {name}…"),
        ));
        self.source.remote_reconnect(&name);
    }

    /// 打开工作区切换选择器
    pub(super) fn open_workspace_picker(&mut self) {
        let choices = match self.source.workspace_choices() {
            Ok(choices) => choices,
            Err(err) => {
                self.set_toast(err);
                return;
            }
        };
        if choices.is_empty() {
            self.set_toast(pick(self.lang, "暂无工作区", "no workspaces yet"));
            return;
        }
        let labels: Vec<String> = choices.iter().map(|item| item.label.clone()).collect();
        self.pending_choices = choices;
        self.modal = Some(Modal::Picker {
            picker: Picker::new(pick(self.lang, "切换工作区", "Switch workspace"), labels),
            purpose: PickerPurpose::WorkspaceUse,
        });
    }

    /// ping 远端页选中的远端
    pub(super) fn remote_ping_action(&mut self) {
        let Some(name) = self.selected_id(Tab::Remotes) else {
            self.set_toast(pick(
                self.lang,
                "请先在「远端」页选择远端",
                "select a remote on the Remotes tab first",
            ));
            return;
        };
        self.set_toast(pick(
            self.lang,
            format!("正在 ping {name}…"),
            format!("pinging {name}…"),
        ));
        self.source.remote_ping(&name);
    }

    /// Java 列表 / 扫描 / 安装 / 卸载
    pub(super) fn java_action(&mut self, id: ActionId) {
        match id {
            ActionId::JavaList => {
                self.refresh_tab();
                self.set_toast(pick(self.lang, "已刷新 Java", "Java refreshed"));
            }
            ActionId::JavaScan => {
                self.set_toast(pick(self.lang, "扫描 Java…", "scanning Java…"));
                self.source.java_scan();
            }
            ActionId::JavaInstall => {
                self.open_java_install();
            }
            ActionId::JavaUninstall => {
                let Some(path) = self.selected_id(Tab::Java) else {
                    self.set_toast(pick(
                        self.lang,
                        "请先在「Java」页选择运行时",
                        "select a runtime on the Java tab first",
                    ));
                    return;
                };
                self.open_confirm(
                    Confirm::new(
                        pick(self.lang, "卸载 Java", "Uninstall Java"),
                        pick(
                            self.lang,
                            format!("注销并删除运行时？\n{path}"),
                            format!("unregister and delete the runtime?\n{path}"),
                        ),
                    ),
                    Pending::JavaUninstall(path),
                );
            }
            _ => {}
        }
    }

    /// 对插件页选中插件执行启用 / 停用 / 启动 / 停止 / 状态
    pub(super) fn plugin_action(&mut self, id: ActionId) {
        let Some(pid) = self.selected_id(Tab::Plugins) else {
            self.set_toast(pick(
                self.lang,
                "请先在「插件」页选择插件",
                "select a plugin on the Plugins tab first",
            ));
            return;
        };
        let result = match id {
            ActionId::PluginEnable => self.source.plugin_enable(&pid),
            ActionId::PluginDisable => self.source.plugin_disable(&pid),
            ActionId::PluginStart => self.source.plugin_start(&pid),
            ActionId::PluginStop => self.source.plugin_stop(&pid),
            _ => self.source.plugin_status(&pid),
        };
        self.finish_sync(result);
    }

    /// 插件安装 / 更新 / 回滚
    pub(super) fn plugin_write_action(&mut self, id: ActionId) {
        match id {
            ActionId::PluginInstall => self.open_plugin_install(),
            ActionId::PluginUpdate => {
                let Some(pid) = self.selected_id(Tab::Plugins) else {
                    self.set_toast(pick(
                        self.lang,
                        "请先在「插件」页选择插件",
                        "select a plugin on the Plugins tab first",
                    ));
                    return;
                };
                self.open_confirm(
                    Confirm::new(
                        pick(
                            self.lang,
                            format!("更新插件 {pid}"),
                            format!("Update plugin {pid}"),
                        ),
                        pick(
                            self.lang,
                            "按记录里的安装来源重新拉取并升级？",
                            "re-fetch from the recorded source and upgrade?",
                        ),
                    ),
                    Pending::PluginUpdate(pid),
                );
            }
            ActionId::PluginRollback => {
                let Some(pid) = self.selected_id(Tab::Plugins) else {
                    self.set_toast(pick(
                        self.lang,
                        "请先在「插件」页选择插件",
                        "select a plugin on the Plugins tab first",
                    ));
                    return;
                };
                self.open_confirm(
                    Confirm::new(
                        pick(
                            self.lang,
                            format!("回滚插件 {pid}"),
                            format!("Roll back plugin {pid}"),
                        ),
                        pick(
                            self.lang,
                            "切换到上一版本？",
                            "switch to the previous version?",
                        ),
                    ),
                    Pending::PluginRollback(pid),
                );
            }
            _ => {}
        }
    }

    /// 打开添加 Mod 表单
    pub(super) fn open_mod_add_form(&mut self) {
        use crate::tui::form::Field;
        let Some(server) = self.action_server_name() else {
            self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
            return;
        };
        let fields = vec![
            Field::required("project", pick(self.lang, "Mod 项目", "mod project"), ""),
            Field::text("version", pick(self.lang, "版本", "version"), "").optional(),
        ];
        self.modal = Some(Modal::Form {
            form: Form::new(
                pick(
                    self.lang,
                    format!("添加 Mod · {server}"),
                    format!("Add mod · {server}"),
                ),
                fields,
            ),
            purpose: FormPurpose::ModAdd,
        });
    }

    /// 打开工作区删除选择器
    pub(super) fn open_workspace_remove_picker(&mut self) {
        let choices = match self.source.workspace_choices() {
            Ok(choices) => choices,
            Err(err) => {
                self.set_toast(err);
                return;
            }
        };
        if choices.is_empty() {
            self.set_toast(pick(self.lang, "暂无工作区", "no workspaces yet"));
            return;
        }
        let (labels, choices) = crate::tui::app::label_choices(choices);
        self.pending_choices = choices;
        self.modal = Some(Modal::Picker {
            picker: Picker::new(
                pick(
                    self.lang,
                    "选择要删除的工作区",
                    "Choose workspace to remove",
                ),
                labels,
            ),
            purpose: PickerPurpose::WorkspaceRemove,
        });
    }

    /// 远端状态详情
    pub(super) fn remote_status_action(&mut self) {
        let Some(name) = self.selected_id(Tab::Remotes) else {
            self.set_toast(pick(
                self.lang,
                "请先在「远端」页选择远端",
                "select a remote on the Remotes tab first",
            ));
            return;
        };
        match self.source.remote_status(&name) {
            Ok(body) => self.open_info(
                format!("{} · {name}", pick(self.lang, "远端", "Remote")),
                body,
            ),
            Err(err) => self.set_toast(err),
        }
    }

    /// 断开选中的远端（确认后执行）
    pub(super) fn remote_disconnect_action(&mut self) {
        let Some(name) = self.selected_id(Tab::Remotes) else {
            self.set_toast(pick(
                self.lang,
                "请先在「远端」页选择远端",
                "select a remote on the Remotes tab first",
            ));
            return;
        };
        self.open_confirm(
            Confirm::new(
                pick(self.lang, format!("断开远端 {name}"), format!("Disconnect remote {name}")),
                pick(
                    self.lang,
                    "将删除本地配对与凭证并通知对端；确认断开？",
                    "this deletes the local pairing and credentials and notifies the peer; disconnect?",
                ),
            ),
            Pending::RemoteDisconnect(name),
        );
    }

    /// 打开 serve 端客户端撤销表单
    pub(super) fn open_remote_revoke_form(&mut self) {
        use crate::tui::form::Field;
        let fields = vec![Field::required(
            "client",
            pick(self.lang, "客户端 id 或名称", "client id or name"),
            "",
        )];
        self.modal = Some(Modal::Form {
            form: Form::new(pick(self.lang, "撤销客户端", "Revoke client"), fields),
            purpose: FormPurpose::RemoteRevoke,
        });
    }

    /// 打开插件调用表单
    pub(super) fn open_plugin_call_form(&mut self) {
        use crate::tui::form::Field;
        let Some(pid) = self.selected_id(Tab::Plugins) else {
            self.set_toast(pick(
                self.lang,
                "请先在「插件」页选择插件",
                "select a plugin on the Plugins tab first",
            ));
            return;
        };
        let fields = vec![
            Field::required("op", pick(self.lang, "操作名", "operation"), ""),
            Field::text("input", pick(self.lang, "输入 JSON", "input JSON"), "{}"),
        ];
        self.modal = Some(Modal::Form {
            form: Form::new(
                pick(
                    self.lang,
                    format!("调用插件 · {pid}"),
                    format!("Call plugin · {pid}"),
                ),
                fields,
            ),
            purpose: FormPurpose::PluginCall { id: pid },
        });
    }

    /// 插件配置向导：挂起 TUI 后运行交互式向导
    pub(super) fn plugin_setup_action(&mut self) {
        let Some(pid) = self.selected_id(Tab::Plugins) else {
            self.set_toast(pick(
                self.lang,
                "请先在「插件」页选择插件",
                "select a plugin on the Plugins tab first",
            ));
            return;
        };
        self.external_request = Some(ExternalAction::PluginSetup(pid));
    }

    /// 打开插件安装表单
    pub(super) fn open_plugin_install(&mut self) {
        use crate::tui::form::Field;
        let fields = vec![Field::required(
            "source",
            pick(self.lang, "来源", "source"),
            "",
        )];
        self.modal = Some(Modal::Form {
            form: Form::new(pick(self.lang, "安装插件", "Install plugin"), fields),
            purpose: FormPurpose::PluginInstall,
        });
    }

    /// 打开远端连接表单
    pub(super) fn open_remote_connect(&mut self) {
        use crate::tui::form::{ChoiceOption, Field};
        let fields = vec![
            Field::required("target", pick(self.lang, "远端地址", "remote address"), ""),
            Field::text("name", pick(self.lang, "名称", "name"), ""),
            Field::text(
                "code",
                pick(
                    self.lang,
                    "配对码（SSH 目标可留空）",
                    "pairing code (optional for SSH)",
                ),
                "",
            ),
            Field::choice(
                "read_only",
                pick(self.lang, "只读", "read-only"),
                "false",
                vec![
                    ChoiceOption::new("false", pick(self.lang, "否", "no")),
                    ChoiceOption::new("true", pick(self.lang, "是", "yes")),
                ],
            ),
        ];
        self.modal = Some(Modal::Form {
            form: Form::new(pick(self.lang, "连接远端", "Connect remote"), fields),
            purpose: FormPurpose::RemoteConnect,
        });
    }

    /// 打开 Mod 修复来源选择
    pub(super) fn open_mod_fix(&mut self) {
        let Some(server) = self.action_server_name() else {
            self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
            return;
        };
        self.modal = Some(Modal::Picker {
            picker: Picker::new(
                pick(
                    self.lang,
                    format!("修复 Mod · {server}"),
                    format!("Fix mods · {server}"),
                ),
                vec![
                    pick(self.lang, "按元数据检查", "by metadata"),
                    pick(self.lang, "按启动日志归因", "by startup log"),
                ],
            ),
            purpose: PickerPurpose::ModFix { server },
        });
    }
}
