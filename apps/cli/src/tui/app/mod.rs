//! TUI 应用状态机（纯逻辑，不碰终端）
//!
//! 按键由 [`super::keys`] 折算成语义 [`Action`]，`App` 只把动作变成状态变更；
//! 渲染层只读 `App`。`:` 命令经 [`super::command`] 解析。终端隔离在事件循环里，
//! 因此状态迁移可单测（见文末）。

use std::collections::BTreeSet;
use std::sync::mpsc::Receiver;

use crossterm::event::{KeyCode, KeyModifiers};

use super::command::{self, LocalCmd, Parsed};
use super::data::{DataSource, StartResult};
use super::form::{Confirm, ConfirmOutcome, Form, FormOutcome, Picker, PickerOutcome};
use super::keys::{self, Action, Chord, Mode, Resolve};
use super::model::{ConsoleLine, RowItem, WorkspaceView};
use super::msg::Msg;
use super::tab::Tab;
use super::theme::{StatusKind, Theme};

/// 模态浮层
pub(crate) enum Modal {
    /// 多字段表单（服务设置 / Java 安装等）
    Form {
        /// 表单
        form: Form,
        /// 提交后的用途
        purpose: FormPurpose,
    },
    /// 危险操作确认
    Confirm {
        /// 确认对话框
        dialog: Confirm,
        /// 确认后执行的动作
        pending: Pending,
    },
    /// 列表选择（建服选变体 / 版本等）
    Picker {
        /// 选择器
        picker: Picker,
        /// 选中后推进的步骤
        purpose: PickerPurpose,
    },
}

/// 选择器选中后的用途
#[derive(Clone, Copy)]
pub(crate) enum PickerPurpose {
    /// 建服：选变体（选中后拉取版本列表）
    CreateVariant,
    /// 建服：选版本（选中后进入名称输入）
    CreateVersion,
}

/// 表单提交后的用途
pub(crate) enum FormPurpose {
    /// 服务设置
    Settings,
    /// Java 安装（major / package）
    JavaInstall,
    /// 新建服务器（name / version / variant）
    ServerCreate,
}

/// 确认后要执行的动作（携带确认时已选定的目标）
pub(crate) enum Pending {
    /// 删除快照
    Delete(String),
    /// 原地恢复快照
    Restore(String),
    /// 清理旧快照 / 回收对象
    Prune,
    /// 卸载 Java（路径）
    JavaUninstall(String),
    /// 接受 EULA 后重新启动
    AcceptEula(String),
}

/// 当前聚焦的区块
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pane {
    /// 服务器列表
    List,
    /// 控制台
    Console,
}

/// 文本输入的目标（决定缓冲与提交语义）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextTarget {
    /// 控制台命令
    Console,
    /// `:` 命令
    Command,
    /// `/` 搜索
    Search,
}

/// 应用状态
pub(crate) struct App {
    /// 工作区视图（服务器列表 + 选中项）
    pub(crate) view: WorkspaceView,
    /// 当前服务器控制台历史
    pub(crate) console: Vec<ConsoleLine>,
    /// 聚焦区块
    pub(crate) pane: Pane,
    /// 当前页签
    pub(crate) tab: Tab,
    /// 当前页签的行数据（非 Servers 页）
    pub(crate) tab_rows: Vec<RowItem>,
    /// 非 Servers 页的行选中下标
    pub(crate) row_selected: usize,
    /// 当前模式
    pub(crate) mode: Mode,
    /// leader 已按前缀（Normal/Select）
    pub(crate) prefix: Vec<Chord>,
    /// 多选集合（服务器下标）
    pub(crate) selection: BTreeSet<usize>,
    /// 控制台滚动：距底部行数
    pub(crate) console_scroll: usize,
    /// 控制台输入缓冲
    pub(crate) input: String,
    /// `:` 命令缓冲
    pub(crate) command_line: String,
    /// `/` 搜索缓冲
    pub(crate) search: String,
    /// 帮助浮层
    pub(crate) help_open: bool,
    /// 键位浏览器浮层
    pub(crate) keymap_open: bool,
    /// 状态栏临时提示
    pub(crate) toast: Option<String>,
    /// 当前模态表单（服务设置等）
    pub(crate) modal: Option<Modal>,
    /// 请求退出
    pub(crate) should_quit: bool,
    /// 当前主题
    pub(crate) theme: Theme,
    /// 当前主题名（循环 / 显示用）
    pub(crate) theme_name: &'static str,
    /// 当前排序键
    sort_key: &'static str,
    /// 建服向导已选变体（等待版本列表 / 进入名称输入）
    create_variant: Option<String>,
    /// 建服向导已选版本
    create_version: Option<String>,
    /// 后台任务回填消息
    rx: Receiver<Msg>,
    /// 数据来源
    source: Box<dyn DataSource>,
}

impl App {
    /// 从数据源加载初值（无后台通道；测试用）
    #[cfg(test)]
    pub(crate) fn new(source: Box<dyn DataSource>) -> Self {
        let (_tx, rx) = std::sync::mpsc::channel();
        Self::with_channel(source, rx)
    }

    /// 带后台消息通道构造（真实运行用）
    pub(crate) fn with_channel(source: Box<dyn DataSource>, rx: Receiver<Msg>) -> Self {
        let view = source.workspace();
        let console = view
            .current()
            .map(|s| source.console(&s.name))
            .unwrap_or_default();
        let mut app = Self {
            view,
            console,
            pane: Pane::List,
            tab: Tab::Servers,
            tab_rows: Vec::new(),
            row_selected: 0,
            mode: Mode::Normal,
            prefix: Vec::new(),
            selection: BTreeSet::new(),
            console_scroll: 0,
            input: String::new(),
            command_line: String::new(),
            search: String::new(),
            help_open: false,
            keymap_open: false,
            toast: None,
            modal: None,
            should_quit: false,
            theme: Theme::dark(),
            theme_name: "dark",
            sort_key: "name",
            create_variant: None,
            create_version: None,
            rx,
            source,
        };
        app.refresh_tab();
        app
    }

    /// 排空后台消息（每帧调用）
    pub(crate) fn tick(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Rows { tab, rows } => {
                    if tab == self.tab {
                        self.tab_rows = rows;
                        self.clamp_row_selected();
                    }
                }
                Msg::Toast(text) => {
                    self.toast = Some(text);
                    self.refresh_tab();
                }
                Msg::Created(text) => {
                    self.toast = Some(text);
                    self.reload_workspace();
                    self.reload_console();
                    self.refresh_tab();
                }
                Msg::Versions {
                    variant,
                    versions,
                    error,
                } => self.on_versions(&variant, versions, error),
            }
        }
    }

    /// which-key 可续键（前缀激活时）；否则空
    pub(crate) fn which_key(&self) -> Vec<(Chord, &'static str)> {
        if self.prefix.is_empty() || self.help_open || self.keymap_open {
            return Vec::new();
        }
        keys::continuations(self.mode, &self.prefix)
    }

    /// 处理一个归一化按键
    pub(crate) fn handle_chord(&mut self, chord: Chord) {
        // 全局：Ctrl+C 永远退出
        if chord.code == KeyCode::Char('c') && chord.mods.contains(KeyModifiers::CONTROL) {
            self.should_quit = true;
            return;
        }
        // 模态打开时独占按键
        if let Some(modal) = self.modal.take() {
            match modal {
                Modal::Form { mut form, purpose } => match form.handle(chord) {
                    FormOutcome::None => self.modal = Some(Modal::Form { form, purpose }),
                    FormOutcome::Cancel => self.toast = Some("已取消".to_owned()),
                    FormOutcome::Submit(pairs) => match purpose {
                        FormPurpose::Settings => self.submit_settings(&pairs),
                        FormPurpose::JavaInstall => self.submit_java_install(&pairs),
                        FormPurpose::ServerCreate => self.submit_server_create(&pairs),
                    },
                },
                Modal::Confirm {
                    mut dialog,
                    pending,
                } => match dialog.handle(chord) {
                    ConfirmOutcome::None => {
                        self.modal = Some(Modal::Confirm { dialog, pending });
                    }
                    ConfirmOutcome::Cancel => self.toast = Some("已取消".to_owned()),
                    ConfirmOutcome::Confirm => self.execute_pending(pending),
                },
                Modal::Picker {
                    mut picker,
                    purpose,
                } => match picker.handle(chord) {
                    PickerOutcome::None => {
                        self.modal = Some(Modal::Picker { picker, purpose });
                    }
                    PickerOutcome::Cancel => {
                        self.create_variant = None;
                        self.create_version = None;
                        self.toast = Some("已取消".to_owned());
                    }
                    PickerOutcome::Choose(choice) => self.on_pick(picker, purpose, choice),
                },
            }
            return;
        }
        match self.mode {
            Mode::Insert => self.text_input(chord, TextTarget::Console),
            Mode::Command => self.text_input(chord, TextTarget::Command),
            Mode::Search => self.text_input(chord, TextTarget::Search),
            Mode::Normal | Mode::Select => self.normal_key(chord),
        }
    }

    fn normal_key(&mut self, chord: Chord) {
        // 浮层打开时只响应关闭/退出（Esc 由 resolve 处理）
        let mut resolved = keys::resolve(self.mode, &self.prefix, chord);
        // Select 模式复用 Normal 的全局/leader 绑定
        if matches!(resolved, Resolve::None) && self.mode == Mode::Select {
            resolved = keys::resolve(Mode::Normal, &self.prefix, chord);
        }
        match resolved {
            Resolve::Execute(action) => {
                self.prefix.clear();
                self.apply(action);
            }
            Resolve::Pending => self.prefix.push(chord),
            Resolve::None => self.prefix.clear(),
        }
    }

    fn text_input(&mut self, chord: Chord, target: TextTarget) {
        match chord.code {
            KeyCode::Char(c) if !chord.mods.contains(KeyModifiers::CONTROL) => {
                self.buffer_mut(target).push(c);
            }
            KeyCode::Backspace => {
                self.buffer_mut(target).pop();
            }
            KeyCode::Esc => {
                self.buffer_mut(target).clear();
                self.mode = Mode::Normal;
            }
            KeyCode::Enter => self.commit_text(target),
            _ => {}
        }
    }

    fn buffer_mut(&mut self, target: TextTarget) -> &mut String {
        match target {
            TextTarget::Console => &mut self.input,
            TextTarget::Command => &mut self.command_line,
            TextTarget::Search => &mut self.search,
        }
    }

    fn commit_text(&mut self, target: TextTarget) {
        match target {
            TextTarget::Console => {
                if !self.input.trim().is_empty() {
                    self.toast = Some(format!("已输入命令：{}", self.input.trim()));
                }
                self.input.clear();
            }
            TextTarget::Command => {
                let line = std::mem::take(&mut self.command_line);
                self.mode = Mode::Normal;
                self.execute_parsed(command::parse(&line));
            }
            TextTarget::Search => {
                self.toast = Some(format!("搜索：{}", self.search.trim()));
                self.mode = Mode::Normal;
            }
        }
    }

    fn execute_parsed(&mut self, parsed: Parsed) {
        match parsed {
            Parsed::Action(action) => self.apply(action),
            Parsed::Local(cmd) => self.execute_local(cmd),
            Parsed::Run(id) => self.run_id(&id),
            Parsed::Unknown(word) => self.toast = Some(format!("未知命令：{word}")),
        }
    }

    /// 执行一个服务命令 id
    ///
    /// 生命周期动作（启动/停止/重启）走真实 service 并刷新视图；备份 / Java /
    /// 插件等动作在 [`Self::dispatch_action`] 里分派；其余命令暂提示「功能接线中」。
    fn run_id(&mut self, id: &str) {
        if self.dispatch_action(id) {
            return;
        }
        let name = self.view.current().map(|s| s.name.clone());
        // 启动单独处理：EULA 未同意时弹窗确认
        if id == "server.start" {
            let Some(n) = name else {
                self.toast = Some("未选择服务器".to_owned());
                return;
            };
            self.handle_start(n, false);
            return;
        }
        let result = match (id, name.as_deref()) {
            ("server.stop", Some(n)) => self.source.stop_server(n),
            ("server.restart", Some(n)) => self.source.restart_server(n),
            ("server.stop" | "server.restart", None) => Err("未选择服务器".to_owned()),
            _ => {
                let desc = command::desc_of(id).unwrap_or(id);
                self.toast = Some(format!("{desc}：功能接线中"));
                return;
            }
        };
        match result {
            Ok(msg) => {
                self.toast = Some(msg);
                self.reload_workspace();
                self.reload_console();
                self.refresh_tab();
            }
            Err(err) => self.toast = Some(err),
        }
    }

    /// 处理启动结果：需要 EULA 时弹窗，成功 / 失败刷新
    fn handle_start(&mut self, name: String, accept_eula: bool) {
        match self.source.start_server(&name, accept_eula) {
            StartResult::Ok(msg) => {
                self.toast = Some(msg);
                self.reload_workspace();
                self.reload_console();
                self.refresh_tab();
            }
            StartResult::EulaRequired => {
                self.open_confirm(
                    Confirm::new(
                        "同意 Mojang EULA",
                        format!("{name} 尚未同意 Mojang EULA，接受后才能启动。\n是否接受并启动？"),
                    ),
                    Pending::AcceptEula(name),
                );
            }
            StartResult::Err(err) => self.toast = Some(err),
        }
    }

    /// 分派备份 / Java / 插件动作；命中返回 `true`（已处理并设置提示 / 浮层）
    fn dispatch_action(&mut self, id: &str) -> bool {
        let name = self.view.current().map(|s| s.name.clone());
        match id {
            "server.create" => {
                self.open_server_create();
            }
            "server.backup.create" => {
                let Some(n) = name else {
                    self.toast = Some("未选择服务器".to_owned());
                    return true;
                };
                self.toast = Some(format!("备份 {n}…"));
                self.source.backup_create(&n);
            }
            "server.backup.verify" => {
                let Some(n) = name else {
                    self.toast = Some("未选择服务器".to_owned());
                    return true;
                };
                let Some(snap) = self.selected_snapshot() else {
                    self.toast = Some("请先在「备份」页选择快照".to_owned());
                    return true;
                };
                self.toast = Some(format!("校验 {snap}…"));
                self.source.backup_verify(&n, &snap);
            }
            "server.backup.delete" | "server.backup.restore" => {
                if name.is_none() {
                    self.toast = Some("未选择服务器".to_owned());
                    return true;
                }
                let Some(snap) = self.selected_snapshot() else {
                    self.toast = Some("请先在「备份」页选择快照".to_owned());
                    return true;
                };
                let delete = id.ends_with("delete");
                let (dialog, pending) = if delete {
                    (
                        Confirm::typed(
                            format!("删除快照 {snap}"),
                            "删除不可恢复；输入快照 id 确认",
                            snap.clone(),
                        ),
                        Pending::Delete(snap),
                    )
                } else {
                    (
                        Confirm::typed(
                            format!("恢复快照 {snap}"),
                            "将覆盖当前服务器文件；输入快照 id 确认",
                            snap.clone(),
                        ),
                        Pending::Restore(snap),
                    )
                };
                self.open_confirm(dialog, pending);
            }
            "server.backup.prune" => {
                if name.is_none() {
                    self.toast = Some("未选择服务器".to_owned());
                    return true;
                }
                self.open_confirm(
                    Confirm::new("清理备份", "回收无引用的对象并清理旧快照？"),
                    Pending::Prune,
                );
            }
            "server.backup.list" => {
                self.refresh_tab();
                self.toast = Some("已刷新备份".to_owned());
            }
            "java.list" => {
                self.refresh_tab();
                self.toast = Some("已刷新 Java".to_owned());
            }
            "java.scan" => {
                self.toast = Some("扫描 Java…".to_owned());
                self.source.java_scan();
            }
            "java.install" => {
                self.open_java_install();
            }
            "java.uninstall" => {
                let Some(path) = self.selected_id(Tab::Java) else {
                    self.toast = Some("请先在「Java」页选择运行时".to_owned());
                    return true;
                };
                self.open_confirm(
                    Confirm::new("卸载 Java", format!("注销并删除运行时？\n{path}")),
                    Pending::JavaUninstall(path),
                );
            }
            "plugin.enable" | "plugin.disable" | "plugin.start" | "plugin.stop"
            | "plugin.status" => {
                self.plugin_action(id);
            }
            _ => return false,
        }
        true
    }

    /// 对插件页选中插件执行启用 / 停用 / 启动 / 停止 / 状态
    fn plugin_action(&mut self, id: &str) {
        let Some(pid) = self.selected_id(Tab::Plugins) else {
            self.toast = Some("请先在「插件」页选择插件".to_owned());
            return;
        };
        let result = match id {
            "plugin.enable" => self.source.plugin_enable(&pid),
            "plugin.disable" => self.source.plugin_disable(&pid),
            "plugin.start" => self.source.plugin_start(&pid),
            "plugin.stop" => self.source.plugin_stop(&pid),
            _ => self.source.plugin_status(&pid),
        };
        self.finish_sync(result);
    }

    /// 应用一个语义动作
    pub(crate) fn apply(&mut self, action: Action) {
        match action {
            Action::Quit => self.should_quit = true,
            Action::ToggleHelp => self.help_open = !self.help_open,
            Action::ToggleKeymap => self.keymap_open = !self.keymap_open,
            Action::CycleTheme => self.cycle_theme(),
            Action::CycleSort => self.sort_next(),
            Action::ServerSettings => self.open_settings(),
            Action::EnterCommand => {
                self.mode = Mode::Command;
                self.command_line.clear();
            }
            Action::EnterSearch => {
                self.mode = Mode::Search;
                self.search.clear();
            }
            Action::EnterSelect => {
                self.mode = Mode::Select;
                self.selection.insert(self.view.selected);
            }
            Action::Back => self.on_back(),
            Action::NextTab => self.set_tab(self.tab.step(true)),
            Action::PrevTab => self.set_tab(self.tab.step(false)),
            Action::Tab(n) => {
                if let Some(tab) = Tab::from_number(n) {
                    self.set_tab(tab);
                }
            }
            Action::Pane(n) => self.pane = if n == 0 { Pane::List } else { Pane::Console },
            Action::MoveUp => self.on_move(-1, false),
            Action::MoveDown => self.on_move(1, false),
            Action::HalfPageUp => self.on_move(-10, false),
            Action::HalfPageDown => self.on_move(10, false),
            Action::MoveTop => self.on_move(0, true),
            Action::MoveBottom => self.on_move(0, false),
            Action::Confirm => self.on_confirm(),
            Action::OpenConsole => self.pane = Pane::Console,
            Action::FocusInput => {
                self.pane = Pane::Console;
                self.mode = Mode::Insert;
            }
            Action::SelectToggle => self.toggle_selection(),
            Action::SelectAll => self.selection = (0..self.view.servers.len()).collect(),
            Action::SelectCollapse => {
                self.selection.clear();
                self.selection.insert(self.view.selected);
            }
            Action::YankName => {
                if let Some(s) = self.view.current() {
                    self.toast = Some(format!("已复制名称：{}", s.name));
                }
            }
            Action::PasteName => {
                if let Some(s) = self.view.current() {
                    self.input.push_str(&s.name);
                }
            }
            Action::Run(id) => self.run_id(id),
            Action::Hint(msg) => self.toast = Some(msg.to_owned()),
        }
    }

    fn on_back(&mut self) {
        if self.help_open {
            self.help_open = false;
        } else if self.keymap_open {
            self.keymap_open = false;
        } else if matches!(self.mode, Mode::Insert | Mode::Command | Mode::Search) {
            self.mode = Mode::Normal;
        } else if self.mode == Mode::Select {
            self.selection.clear();
            self.mode = Mode::Normal;
        } else if self.pane == Pane::Console {
            self.pane = Pane::List;
        }
    }

    fn on_move(&mut self, delta: isize, to_top: bool) {
        // 非 Servers 页：移动行选中
        if self.tab != Tab::Servers {
            let n = self.tab_rows.len();
            if n == 0 {
                return;
            }
            if to_top {
                self.row_selected = 0;
            } else if delta == 0 {
                self.row_selected = n - 1;
            } else if delta < 0 {
                self.row_selected = self.row_selected.saturating_sub(u(-delta));
            } else {
                self.row_selected = (self.row_selected + u(delta)).min(n - 1);
            }
            return;
        }
        match self.pane {
            Pane::List => {
                let before = self.view.selected;
                if to_top {
                    self.view.selected = 0;
                } else if delta == 0 {
                    self.view.selected = self.view.servers.len().saturating_sub(1);
                } else if delta < 0 {
                    for _ in 0..(-delta) {
                        self.view.select_prev();
                    }
                } else {
                    for _ in 0..delta {
                        self.view.select_next();
                    }
                }
                if self.view.selected != before {
                    self.reload_console();
                    if self.mode == Mode::Select {
                        self.selection.insert(self.view.selected);
                    }
                }
            }
            Pane::Console => {
                if to_top {
                    self.console_scroll = usize::MAX / 2;
                } else if delta < 0 {
                    self.console_scroll = self.console_scroll.saturating_add(u(-delta));
                } else {
                    self.console_scroll = self.console_scroll.saturating_sub(u(delta));
                }
            }
        }
    }

    fn on_confirm(&mut self) {
        match self.pane {
            Pane::List => self.pane = Pane::Console,
            Pane::Console => self.mode = Mode::Insert,
        }
    }

    fn toggle_selection(&mut self) {
        if !self.selection.remove(&self.view.selected) {
            self.selection.insert(self.view.selected);
        }
    }

    /// 切换页签并刷新其数据
    fn set_tab(&mut self, tab: Tab) {
        if tab != self.tab {
            self.tab = tab;
            self.prefix.clear();
            self.row_selected = 0;
            self.refresh_tab();
            if tab == Tab::Mods {
                let server = self.view.current().map(|s| s.name.clone());
                self.source.request_mods(server.as_deref());
            }
        }
    }

    /// 刷新当前页签的行数据
    pub(crate) fn refresh_tab(&mut self) {
        let server = self.view.current().map(|s| s.name.clone());
        self.tab_rows = self.source.tab_rows(self.tab, server.as_deref());
        self.clamp_row_selected();
    }

    /// 把行选中限制在有效范围内
    fn clamp_row_selected(&mut self) {
        if self.row_selected >= self.tab_rows.len() {
            self.row_selected = self.tab_rows.len().saturating_sub(1);
        }
    }

    /// 重新读取工作区快照（保留按名字的选中项）
    pub(crate) fn reload_workspace(&mut self) {
        let selected = self.view.current().map(|s| s.name.clone());
        self.view = self.source.workspace();
        if let Some(name) = selected
            && let Some(pos) = self.view.servers.iter().position(|s| s.name == name)
        {
            self.view.selected = pos;
        }
    }

    /// 打开选中服务器的设置表单
    fn open_settings(&mut self) {
        let Some(name) = self.view.current().map(|s| s.name.clone()) else {
            self.toast = Some("未选择服务器".to_owned());
            return;
        };
        match self.source.settings_form(&name) {
            Ok(fields) => {
                self.modal = Some(Modal::Form {
                    form: Form::new(format!("服务设置 · {name}"), fields),
                    purpose: FormPurpose::Settings,
                });
            }
            Err(err) => self.toast = Some(err),
        }
    }

    /// 打开确认浮层
    fn open_confirm(&mut self, dialog: Confirm, pending: Pending) {
        self.modal = Some(Modal::Confirm { dialog, pending });
    }

    /// 打开 Java 安装表单
    fn open_java_install(&mut self) {
        use super::form::Field;
        let fields = vec![
            Field::text("major", "Java 大版本", "21"),
            Field::choice(
                "package",
                "包类型",
                "jdk",
                vec!["jdk".to_owned(), "jre".to_owned()],
            ),
        ];
        self.modal = Some(Modal::Form {
            form: Form::new("安装 Java", fields),
            purpose: FormPurpose::JavaInstall,
        });
    }

    /// 打开建服表单
    fn open_server_create(&mut self) {
        let variants = self.source.variant_choices();
        if variants.is_empty() {
            self.toast = Some("没有可用的服务端变体".to_owned());
            return;
        }
        self.create_variant = None;
        self.create_version = None;
        self.modal = Some(Modal::Picker {
            picker: Picker::new("选择变体", variants),
            purpose: PickerPurpose::CreateVariant,
        });
    }

    /// 选择器选中：按步骤推进建服向导
    fn on_pick(&mut self, mut picker: Picker, purpose: PickerPurpose, choice: String) {
        match purpose {
            PickerPurpose::CreateVariant => {
                // 弹窗不关闭：原地切到「加载中」，版本就绪后在同一个弹窗里显示
                self.create_variant = Some(choice.clone());
                picker.begin_loading(format!("选择 {choice} 版本"));
                self.modal = Some(Modal::Picker {
                    picker,
                    purpose: PickerPurpose::CreateVersion,
                });
                self.source.request_versions(&choice);
            }
            PickerPurpose::CreateVersion => {
                self.create_version = Some(choice);
                self.open_create_name_form();
            }
        }
    }

    /// 版本列表就绪：就地更新仍处于加载态的版本选择弹窗
    fn on_versions(&mut self, variant: &str, versions: Vec<String>, error: Option<String>) {
        if self.create_variant.as_deref() != Some(variant) {
            return;
        }
        let Some(Modal::Picker { picker, .. }) = self.modal.as_mut() else {
            return;
        };
        if !picker.loading {
            return;
        }
        match error {
            Some(err) => picker.set_error(format!("加载失败：{err}")),
            None if versions.is_empty() => picker.set_error(format!("{variant} 暂无可用版本")),
            None => picker.set_items(versions),
        }
    }

    /// 建服最后一步：输入名称
    fn open_create_name_form(&mut self) {
        use super::form::Field;
        let fields = vec![Field::text("name", "服务器名", "")];
        self.modal = Some(Modal::Form {
            form: Form::new("新建服务器 · 命名", fields),
            purpose: FormPurpose::ServerCreate,
        });
    }

    /// 当前备份页选中的快照 id（仅备份页有效）
    fn selected_snapshot(&self) -> Option<String> {
        self.selected_id(Tab::Backups)
    }

    /// 当前 `tab` 页选中行的动作目标 id
    fn selected_id(&self, tab: Tab) -> Option<String> {
        if self.tab != tab {
            return None;
        }
        self.tab_rows
            .get(self.row_selected)
            .and_then(|r| r.id.clone())
    }

    /// 执行确认后的动作
    fn execute_pending(&mut self, pending: Pending) {
        match pending {
            Pending::Delete(snap) => {
                let Some(server) = self.view.current().map(|s| s.name.clone()) else {
                    self.toast = Some("未选择服务器".to_owned());
                    return;
                };
                self.toast = Some(format!("删除快照 {snap}…"));
                self.source.backup_delete(&server, &snap);
            }
            Pending::Restore(snap) => {
                let Some(server) = self.view.current().map(|s| s.name.clone()) else {
                    self.toast = Some("未选择服务器".to_owned());
                    return;
                };
                self.toast = Some(format!("恢复快照 {snap}…"));
                self.source.backup_restore(&server, &snap);
            }
            Pending::Prune => {
                let Some(server) = self.view.current().map(|s| s.name.clone()) else {
                    self.toast = Some("未选择服务器".to_owned());
                    return;
                };
                self.toast = Some("清理中…".to_owned());
                self.source.backup_prune(&server);
            }
            Pending::JavaUninstall(path) => {
                let result = self.source.java_uninstall(&path);
                self.finish_sync(result);
            }
            Pending::AcceptEula(name) => {
                self.handle_start(name, true);
            }
        }
    }

    /// 同步动作结果 → 提示并刷新当前页
    fn finish_sync(&mut self, result: Result<String, String>) {
        match result {
            Ok(msg) => {
                self.toast = Some(msg);
                self.refresh_tab();
            }
            Err(err) => self.toast = Some(err),
        }
    }

    /// 提交设置表单
    fn submit_settings(&mut self, pairs: &[(String, String)]) {
        let Some(name) = self.view.current().map(|s| s.name.clone()) else {
            return;
        };
        match self.source.apply_settings(&name, pairs) {
            Ok(msg) => {
                self.toast = Some(msg);
                self.reload_workspace();
                self.refresh_tab();
            }
            Err(err) => self.toast = Some(err),
        }
    }

    /// 提交 Java 安装表单
    fn submit_java_install(&mut self, pairs: &[(String, String)]) {
        let get = |key: &str| {
            pairs
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.trim().to_owned())
                .unwrap_or_default()
        };
        let major = get("major");
        let package = get("package");
        self.toast = Some(format!("安装 Java {major}（{package}）…"));
        self.source.java_install(&major, &package);
    }

    /// 提交建服表单
    fn submit_server_create(&mut self, pairs: &[(String, String)]) {
        let name = pairs
            .iter()
            .find(|(k, _)| k == "name")
            .map(|(_, v)| v.trim().to_owned())
            .unwrap_or_default();
        if name.is_empty() {
            self.toast = Some("服务器名不能为空".to_owned());
            // 保留在命名步骤，方便直接补填
            self.open_create_name_form();
            return;
        }
        let Some(variant) = self.create_variant.clone() else {
            self.toast = Some("未选择变体".to_owned());
            return;
        };
        let Some(version) = self.create_version.clone() else {
            self.toast = Some("未选择版本".to_owned());
            return;
        };
        self.create_variant = None;
        self.create_version = None;
        self.toast = Some(format!("正在创建 {name}（{variant} {version}）…"));
        self.source.server_create(&name, &version, &variant);
    }

    /// 刷新控制台历史（切换服务器 / 接真实数据时调用）
    pub(crate) fn reload_console(&mut self) {
        self.console_scroll = 0;
        self.console = self
            .view
            .current()
            .map(|s| self.source.console(&s.name))
            .unwrap_or_default();
    }

    /// 执行 TUI 本地命令
    fn execute_local(&mut self, cmd: LocalCmd) {
        match cmd {
            LocalCmd::Theme(arg) => {
                if arg.is_empty() {
                    self.toast = Some(format!("当前主题：{}", self.theme_name));
                } else if arg == "next" {
                    self.cycle_theme();
                } else if self.set_theme(&arg) {
                    self.toast = Some(format!("主题：{}", self.theme_name));
                } else {
                    self.toast = Some(format!("未知主题：{arg}"));
                }
            }
            LocalCmd::Echo(msg) => self.toast = Some(msg),
            LocalCmd::Clear => {
                self.console.clear();
                self.toast = Some("已清空控制台显示".to_owned());
            }
            LocalCmd::Reload => {
                self.reload_workspace();
                self.reload_console();
                self.refresh_tab();
                self.toast = Some("已刷新".to_owned());
            }
            LocalCmd::Sort(arg) => {
                if arg.is_empty() {
                    self.sort_next();
                } else if self.sort_by_key(&arg) {
                    self.toast = Some(format!("排序：{arg}"));
                } else {
                    self.toast = Some(format!("未知排序键：{arg}"));
                }
            }
        }
    }

    /// 排序键循环
    const SORT_KEYS: &'static [&'static str] = &["name", "status", "origin"];

    fn cycle_theme(&mut self) {
        let next = Theme::next_name(self.theme_name);
        self.theme_name = next;
        self.theme = Theme::by_name(next).unwrap_or_default();
        self.toast = Some(format!("主题：{next}"));
    }

    fn set_theme(&mut self, arg: &str) -> bool {
        let name: &'static str = match arg {
            "hc" | "contrast" => "high-contrast",
            other => match Theme::NAMES.iter().copied().find(|n| *n == other) {
                Some(n) => n,
                None => return false,
            },
        };
        match Theme::by_name(name) {
            Some(t) => {
                self.theme = t;
                self.theme_name = name;
                true
            }
            None => false,
        }
    }

    fn sort_next(&mut self) {
        let idx = Self::SORT_KEYS
            .iter()
            .position(|k| *k == self.sort_key)
            .unwrap_or(0);
        let next = Self::SORT_KEYS[(idx + 1) % Self::SORT_KEYS.len()];
        self.sort_by_key(next);
        self.toast = Some(format!("排序：{next}"));
    }

    fn sort_by_key(&mut self, key: &str) -> bool {
        let selected = self.view.current().map(|s| s.name.clone());
        match key {
            "name" => self.view.servers.sort_by(|a, b| a.name.cmp(&b.name)),
            "origin" => self
                .view
                .servers
                .sort_by(|a, b| a.origin.cmp(&b.origin).then_with(|| a.name.cmp(&b.name))),
            "status" => self.view.servers.sort_by_key(|s| status_rank(s.status)),
            _ => return false,
        }
        self.sort_key = Self::SORT_KEYS
            .iter()
            .copied()
            .find(|k| *k == key)
            .unwrap_or("name");
        if let Some(name) = selected
            && let Some(pos) = self.view.servers.iter().position(|s| s.name == name)
        {
            self.view.selected = pos;
        }
        true
    }
}

/// 排序用的状态序（运行优先）
fn status_rank(kind: StatusKind) -> u8 {
    match kind {
        StatusKind::Running => 0,
        StatusKind::Starting => 1,
        StatusKind::Stopping => 2,
        StatusKind::Stopped => 3,
        StatusKind::Crashed => 4,
    }
}

/// `isize` 绝对值转 `usize`（move 步长恒为正）
fn u(n: isize) -> usize {
    usize::try_from(n.max(0)).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::data::SampleSource;

    fn app() -> App {
        App::new(Box::new(SampleSource::new()))
    }

    fn chord(code: KeyCode) -> Chord {
        Chord {
            code,
            mods: KeyModifiers::NONE,
        }
    }

    #[test]
    fn starts_normal_on_list() {
        let a = app();
        assert_eq!(a.mode, Mode::Normal);
        assert_eq!(a.pane, Pane::List);
        assert!(!a.console.is_empty());
    }

    #[test]
    fn leader_space_then_s_runs_start() {
        let mut a = app();
        a.handle_chord(chord(KeyCode::Char(' ')));
        assert_eq!(a.mode, Mode::Normal);
        assert!(!a.prefix.is_empty(), "Space 进入前缀等待");
        assert!(!a.which_key().is_empty(), "which-key 应有候选");
        a.handle_chord(chord(KeyCode::Char('s')));
        assert!(a.prefix.is_empty());
        assert!(a.toast.is_some());
    }

    #[test]
    fn command_mode_parses_and_quits() {
        let mut a = app();
        a.handle_chord(chord(KeyCode::Char(':')));
        assert_eq!(a.mode, Mode::Command);
        a.handle_chord(chord(KeyCode::Char('q')));
        a.handle_chord(chord(KeyCode::Enter));
        assert!(a.should_quit);
    }

    #[test]
    fn command_mode_runs_service_command() {
        let mut a = app();
        a.handle_chord(chord(KeyCode::Char(':')));
        for c in "server start".chars() {
            a.handle_chord(chord(KeyCode::Char(c)));
        }
        a.handle_chord(chord(KeyCode::Enter));
        assert_eq!(a.mode, Mode::Normal);
        assert!(a.toast.is_some());
    }

    #[test]
    fn select_mode_multi_select() {
        let mut a = app();
        a.handle_chord(chord(KeyCode::Char('v')));
        assert_eq!(a.mode, Mode::Select);
        a.handle_chord(chord(KeyCode::Char('j')));
        // 初始选中 0，下移到 1 并扩展
        assert!(a.selection.contains(&0) && a.selection.contains(&1));
        a.handle_chord(chord(KeyCode::Esc));
        assert_eq!(a.mode, Mode::Normal);
        assert!(a.selection.is_empty());
    }

    #[test]
    fn insert_mode_sends_console_command() {
        let mut a = app();
        a.apply(Action::FocusInput);
        assert_eq!(a.mode, Mode::Insert);
        for c in "say hi".chars() {
            a.handle_chord(chord(KeyCode::Char(c)));
        }
        a.handle_chord(chord(KeyCode::Enter));
        assert!(a.toast.as_deref().unwrap_or_default().contains("say hi"));
        assert!(a.input.is_empty());
    }

    #[test]
    fn esc_steps_back_through_modes() {
        let mut a = app();
        a.apply(Action::FocusInput);
        a.handle_chord(chord(KeyCode::Esc));
        assert_eq!(a.mode, Mode::Normal);
        assert_eq!(a.pane, Pane::Console);
        a.handle_chord(chord(KeyCode::Esc));
        assert_eq!(a.pane, Pane::List);
    }

    #[test]
    fn theme_cycles_through_all() {
        let mut a = app();
        assert_eq!(a.theme_name, "dark");
        a.apply(Action::CycleTheme);
        assert_eq!(a.theme_name, "light");
        a.apply(Action::CycleTheme);
        assert_eq!(a.theme_name, "high-contrast");
        a.apply(Action::CycleTheme);
        assert_eq!(a.theme_name, "dark");
    }

    #[test]
    fn set_theme_by_name_and_unknown_keeps() {
        let mut a = app();
        a.execute_local(LocalCmd::Theme("light".into()));
        assert_eq!(a.theme_name, "light");
        a.execute_local(LocalCmd::Theme("nope".into()));
        assert_eq!(a.theme_name, "light");
    }

    #[test]
    fn sort_by_status_puts_running_first() {
        let mut a = app();
        a.execute_local(LocalCmd::Sort("status".into()));
        assert_eq!(a.view.servers[0].status, StatusKind::Running);
        // 选中项按名字保留（初始选中 survival）
        assert_eq!(a.view.servers[a.view.selected].name, "survival");
    }

    #[test]
    fn server_settings_without_source_toasts() {
        let mut a = app();
        a.apply(Action::ServerSettings);
        // SampleSource 不支持设置，应给出提示而非 panic
        assert!(a.modal.is_none());
        assert!(a.toast.is_some());
    }

    #[test]
    fn echo_sets_toast() {
        let mut a = app();
        a.execute_local(LocalCmd::Echo("hi".into()));
        assert_eq!(a.toast.as_deref(), Some("hi"));
    }

    #[test]
    fn clear_empties_console_display() {
        let mut a = app();
        assert!(!a.console.is_empty());
        a.execute_local(LocalCmd::Clear);
        assert!(a.console.is_empty());
    }

    #[test]
    fn backup_delete_opens_typed_confirm() {
        let mut a = app();
        a.apply(Action::Tab(2)); // 备份页
        assert_eq!(a.tab, Tab::Backups);
        assert_eq!(a.row_selected, 0);
        a.apply(Action::Run("server.backup.delete"));
        match &a.modal {
            Some(Modal::Confirm { dialog, .. }) => {
                assert_eq!(dialog.expect.as_deref(), Some("备份"));
            }
            _ => panic!("expected confirm modal"),
        }
        // Esc 取消
        a.handle_chord(chord(KeyCode::Esc));
        assert!(a.modal.is_none());
    }

    #[test]
    fn backup_delete_confirm_requires_id_then_executes() {
        let mut a = app();
        a.apply(Action::Tab(2));
        a.apply(Action::Run("server.backup.delete"));
        // 错误输入 + 回车：不执行
        a.handle_chord(chord(KeyCode::Char('x')));
        a.handle_chord(chord(KeyCode::Enter));
        assert!(a.modal.is_some(), "确认文本不符时不应关闭");
        // 改正为正确 id
        a.handle_chord(chord(KeyCode::Backspace));
        a.handle_chord(chord(KeyCode::Char('备')));
        a.handle_chord(chord(KeyCode::Char('份')));
        a.handle_chord(chord(KeyCode::Enter));
        assert!(a.modal.is_none());
        assert!(a.toast.as_deref().unwrap_or_default().contains("删除快照"));
    }

    #[test]
    fn java_uninstall_opens_confirm() {
        let mut a = app();
        a.apply(Action::Tab(4)); // Java 页
        assert_eq!(a.tab, Tab::Java);
        a.apply(Action::Run("java.uninstall"));
        assert!(matches!(a.modal, Some(Modal::Confirm { .. })));
    }

    #[test]
    fn plugin_action_requires_plugin_tab() {
        let mut a = app();
        // 停在服务器页
        a.apply(Action::Run("plugin.enable"));
        assert!(a.modal.is_none());
        assert!(a.toast.as_deref().unwrap_or_default().contains("插件"));
    }

    #[test]
    fn plugin_action_without_source_toasts() {
        let mut a = app();
        a.apply(Action::Tab(6)); // 插件页
        assert_eq!(a.tab, Tab::Plugins);
        a.apply(Action::Run("plugin.enable"));
        assert!(a.modal.is_none());
        assert!(a.toast.is_some());
    }

    #[test]
    fn java_install_opens_form_and_submits() {
        let mut a = app();
        a.apply(Action::Run("java.install"));
        assert!(matches!(
            a.modal,
            Some(Modal::Form {
                purpose: FormPurpose::JavaInstall,
                ..
            })
        ));
        // 单步表单：第 1 项回车 → 第 2 项，第 2 项（最后）回车 → 提交
        a.handle_chord(chord(KeyCode::Enter));
        a.handle_chord(chord(KeyCode::Enter));
        assert!(a.modal.is_none());
        // SampleSource 的 java_install 是空实现，但提示已设置
        assert!(a.toast.is_some());
    }

    #[test]
    fn server_create_opens_variant_picker() {
        let mut a = app();
        a.apply(Action::Run("server.create"));
        assert!(matches!(
            a.modal,
            Some(Modal::Picker {
                purpose: PickerPurpose::CreateVariant,
                ..
            })
        ));
    }

    #[test]
    fn server_create_variant_keeps_popup_in_loading_then_versions() {
        let mut a = app();
        a.apply(Action::Run("server.create"));
        // 选中第一个变体：弹窗不关闭，原地进入加载态
        a.handle_chord(chord(KeyCode::Enter));
        assert_eq!(a.create_variant.as_deref(), Some("vanilla"));
        match &a.modal {
            Some(Modal::Picker { picker, purpose }) => {
                assert!(picker.loading, "选变体后应显示加载中");
                assert!(matches!(purpose, PickerPurpose::CreateVersion));
            }
            _ => panic!("expected loading picker"),
        }
        // 版本就绪：同一弹窗内填入列表
        a.on_versions(
            "vanilla",
            vec!["1.21.1".to_owned(), "1.20.1".to_owned()],
            None,
        );
        match &a.modal {
            Some(Modal::Picker { picker, .. }) => {
                assert!(!picker.loading);
                assert_eq!(picker.items.len(), 2);
            }
            _ => panic!("expected version picker"),
        }
        // 选版本 → 命名表单
        a.handle_chord(chord(KeyCode::Enter));
        assert!(matches!(
            a.modal,
            Some(Modal::Form {
                purpose: FormPurpose::ServerCreate,
                ..
            })
        ));
    }

    #[test]
    fn server_create_requires_name() {
        let mut a = app();
        a.apply(Action::Run("server.create"));
        a.handle_chord(chord(KeyCode::Enter)); // 选变体
        a.on_versions("vanilla", vec!["1.21.1".to_owned()], None);
        a.handle_chord(chord(KeyCode::Enter)); // 选版本 → 命名表单
        // 名称默认空，直接回车提交
        a.handle_chord(chord(KeyCode::Enter));
        assert_eq!(a.toast.as_deref(), Some("服务器名不能为空"));
        // 仍停在命名表单
        assert!(matches!(
            a.modal,
            Some(Modal::Form {
                purpose: FormPurpose::ServerCreate,
                ..
            })
        ));
    }

    #[test]
    fn server_create_submits_with_name() {
        let mut a = app();
        a.apply(Action::Run("server.create"));
        a.handle_chord(chord(KeyCode::Enter)); // 选变体
        a.on_versions("vanilla", vec!["1.21.1".to_owned()], None);
        a.handle_chord(chord(KeyCode::Enter)); // 选版本 → 命名表单
        // 文本自动聚焦，直接输入名称
        for c in "myserver".chars() {
            a.handle_chord(chord(KeyCode::Char(c)));
        }
        a.handle_chord(chord(KeyCode::Enter)); // 最后一项 → 提交
        assert!(a.modal.is_none());
        assert!(a.toast.as_deref().unwrap_or_default().contains("正在创建"));
    }

    #[test]
    fn start_eula_prompts_then_accepts() {
        struct EulaSource;
        impl DataSource for EulaSource {
            fn workspace(&self) -> WorkspaceView {
                WorkspaceView::sample()
            }
            fn console(&self, _s: &str) -> Vec<ConsoleLine> {
                Vec::new()
            }
            fn tab_rows(&self, _t: Tab, _s: Option<&str>) -> Vec<RowItem> {
                Vec::new()
            }
            fn start_server(&self, name: &str, accept: bool) -> StartResult {
                if accept {
                    StartResult::Ok(format!("已启动 {name}"))
                } else {
                    StartResult::EulaRequired
                }
            }
        }
        let mut a = App::new(Box::new(EulaSource));
        a.apply(Action::Run("server.start"));
        // 弹出 EULA 确认
        assert!(matches!(a.modal, Some(Modal::Confirm { .. })));
        // 按 y 接受
        a.handle_chord(chord(KeyCode::Char('y')));
        assert!(a.modal.is_none());
        assert!(a.toast.as_deref().unwrap_or_default().contains("已启动"));
    }
}
