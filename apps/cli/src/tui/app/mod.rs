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
use super::edit::LineEdit;
use super::form::{Confirm, ConfirmOutcome, Form, FormOutcome, Picker, PickerOutcome};
use super::keys::{self, Action, Chord, Mode, Resolve};
use super::model::{ChoiceItem, ConsoleLine, LogLevel, RowItem, WorkspaceView};
use super::msg::{Msg, PluginVerb, StatusUpdate};
use super::notice::{Level, Notice, NoticeBoard};
use super::tab::Tab;
use super::theme::{StatusKind, Theme};
use crate::i18n::pick;
use crate::locale::Lang;

/// 修复来源选择项「按启动日志归因」的展示文本（跨语言比对用）
const MOD_FIX_BY_LOG: crate::i18n::BiText = crate::i18n::bi("按启动日志归因", "by startup log");

/// 状态栏临时提示的存活时长：到点由 [`App::expire_toast`] 自动清空
const TOAST_TTL: std::time::Duration = std::time::Duration::from_secs(3);
/// 服务器状态刷新间隔（按墙钟时间，不随事件频率变化）
const STATUS_REFRESH_INTERVAL: std::time::Duration = std::time::Duration::from_millis(500);
/// 本地控制台日志刷新间隔（增量读便宜，快刷）
const CONSOLE_POLL_LOCAL: std::time::Duration = std::time::Duration::from_millis(250);
/// 远端控制台日志刷新间隔（一次性尾读，降频）
const CONSOLE_POLL_REMOTE: std::time::Duration = std::time::Duration::from_secs(1);
/// 控制台保留的最大行数（超出从头部丢弃，避免无限增长）
const MAX_CONSOLE_LINES: usize = 4000;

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
    /// 只读文本信息（属性文件 / 日志 / 体检报告）
    Info {
        /// 标题
        title: String,
        /// 正文（按行显示，可滚动）
        body: String,
        /// 已向下滚动的行数
        scroll: u16,
    },
}

/// 选择器选中后的用途
#[derive(Clone)]
pub(crate) enum PickerPurpose {
    /// 建服：选变体（选中后拉取版本列表 / 打开整合包搜索）
    CreateVariant,
    /// 建服：选版本（选中后进入名称输入）
    CreateVersion,
    /// 建服：选整合包项目（选中后拉取版本列表）
    CreateModpackProject,
    /// 建服：选整合包版本（选中后进入名称输入）
    CreateModpackVersion,
    /// 删除服务器：选是否连磁盘数据一起删
    RemoveServer {
        /// 目标服务器名
        name: String,
    },
    /// 修复 Mod：选分析来源
    ModFix {
        /// 目标服务器名
        server: String,
    },
    /// 插件能力：选择要授予的能力
    PluginGrant {
        /// 插件 id
        id: String,
    },
    /// 插件能力：选择要撤销的能力
    PluginRevoke {
        /// 插件 id
        id: String,
    },
    /// 配置：选择配置键（`unset` 为真表示重置）
    ConfigKey {
        /// 是否重置
        unset: bool,
    },
    /// 工作区：选择要切换的工作区
    WorkspaceUse,
}

/// 表单提交后的用途
pub(crate) enum FormPurpose {
    /// 服务设置
    Settings,
    /// Java 安装（major / package）
    JavaInstall,
    /// 新建服务器（name / version / variant）
    ServerCreate,
    /// 连接远端（`target` / `name` / `code` / `read_only`）
    RemoteConnect,
    /// 安装插件（source）
    PluginInstall,
    /// 链接外部服务器目录（path / name）
    ServerLink,
    /// 设置配置项（value）
    ConfigSet {
        /// 配置键名
        key: String,
    },
    /// 初始化工作区（name / dir）
    WorkspaceInit,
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
    /// 删除服务器（是否连磁盘数据）
    RemoveServer {
        /// 服务器名
        name: String,
        /// 是否删除磁盘数据
        purge: bool,
    },
    /// 执行 Mod 修复计划
    ModFixApply(String),
    /// 移除 Mod 文件
    ModRemove {
        /// 服务器名
        server: String,
        /// 文件名
        file: String,
    },
    /// 执行 Mod 更新计划
    ModUpdateApply(String),
    /// 重新安装服务器核心
    ServerInstall(String),
    /// 回滚插件
    PluginRollback(String),
    /// 按记录来源更新插件
    PluginUpdate(String),
    /// 安装插件（来源文本）
    PluginInstall(String),
    /// 卸载插件
    PluginRemove(String),
    /// 撤销插件已授权能力
    PluginRevoke {
        /// 插件 id
        id: String,
        /// 能力名
        cap: String,
    },
    /// 授予插件待确认能力
    PluginGrant {
        /// 插件 id
        id: String,
        /// 待授权能力（`id` 为能力名）
        caps: Vec<ChoiceItem>,
    },
    /// 重置配置项
    ConfigUnset(String),
    /// 确认指纹后配对远端
    RemoteConnect {
        /// 归一后的目标地址
        target: String,
        /// 远端名
        name: String,
        /// 证书指纹
        fingerprint: String,
        /// 配对码
        code: String,
        /// 是否只读
        read_only: bool,
    },
}

/// 删除服务器时磁盘数据的处理方式
#[derive(Clone, Copy)]
enum RemoveChoice {
    /// 仅注销，保留磁盘数据
    Unregister,
    /// 注销并删除磁盘数据
    Purge,
}

impl RemoveChoice {
    /// 选择器展示文本
    fn label(self, lang: Lang) -> &'static str {
        match self {
            Self::Unregister => crate::i18n::text(
                lang,
                "仅注销（保留磁盘数据）",
                "unregister only (keep disk data)",
            ),
            Self::Purge => crate::i18n::text(
                lang,
                "注销并删除磁盘数据（危险）",
                "unregister and delete disk data (dangerous)",
            ),
        }
    }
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
#[allow(clippy::struct_excessive_bools)] // 交互状态开关各自独立，合并成枚举反而失真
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
    /// 控制台滚动状态（距底部行数；0 = 贴底跟随最新）
    pub(crate) console_scroll: crate::tui::widgets::ScrollState,
    /// 控制台日志后台刷新是否在途
    console_loading: bool,
    /// 当前已加载控制台的服务器名（用于避免重复连接远程服务器）
    console_server: Option<String>,
    /// 上次控制台日志轮询时刻
    last_console_poll: std::time::Instant,
    /// 上次服务器状态刷新时刻
    last_status_refresh: std::time::Instant,
    /// 服务器状态刷新是否在途
    status_loading: bool,
    /// 已请求启动、等待真正进入 Running 的服务器（名字 → 是否已见过 Starting）
    ///
    /// 启动返回 Ok 只代表进程已拉起（尚未就绪）。成功提示要等状态刷新看到
    /// `Running` 才发；中途崩溃 / 退出则报失败。
    pending_start: std::collections::BTreeMap<String, bool>,
    /// 已请求停止、等待后台停止完成的服务器：期间暂停启动结果判定，
    /// 避免状态落到 Stopped 时被误报成「启动失败」
    pending_stop: BTreeSet<String>,
    /// 控制台输入缓冲（带光标位置，可编辑中间字符）
    pub(crate) input: LineEdit,
    /// `:` 命令缓冲
    pub(crate) command_line: LineEdit,
    /// `/` 搜索缓冲
    pub(crate) search: LineEdit,
    /// 控制台命令历史（↑ / ↓ 回看）
    input_history: Vec<String>,
    /// 历史回看位置（`None` 表示正在编辑新输入）
    history_pos: Option<usize>,
    /// 帮助浮层
    pub(crate) help_open: bool,
    /// 键位浏览器浮层
    pub(crate) keymap_open: bool,
    /// 状态栏临时提示
    pub(crate) toast: Option<String>,
    /// 有条目的 toast 何时过期；`None` 表示无计时（测试直接写 `toast` 不设置）
    ///
    /// 用时间戳而不是每帧唤醒定时器：`tick` 每帧只比较一次 `Instant`，无需额外线程，
    /// 也不会因重绘频率变化而漂移。到点由 [`Self::expire_toast`] 清空。
    toast_deadline: Option<std::time::Instant>,
    /// 角落统一看板：集中承载所有后台任务的进度 / 加载态 / 提示 / 状态，
    /// 按优先级 + FIFO 仲裁，避免多点抢屏
    pub(crate) notice: NoticeBoard,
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
    /// 建服向导：整合包来源名（`None` 表示普通变体流程）
    create_source: Option<String>,
    /// 建服向导：整合包项目 ID
    create_modpack_project: Option<String>,
    /// 建服向导：整合包标题（命名步骤展示用）
    create_modpack_title: Option<String>,
    /// 当前选择器候选项的 id 映射（标签 → 目标）
    pending_choices: Vec<ChoiceItem>,
    /// 后台任务回填消息
    rx: Receiver<Msg>,
    /// 数据来源
    source: Box<dyn DataSource>,
    /// 界面语言
    lang: Lang,
}

impl App {
    /// 从数据源加载初值（无后台通道；测试用）
    #[cfg(test)]
    pub(crate) fn new(source: Box<dyn DataSource>) -> Self {
        let (_tx, rx) = std::sync::mpsc::channel();
        Self::with_channel(source, rx, Lang::Zh)
    }

    /// 带后台消息通道构造（真实运行用）
    pub(crate) fn with_channel(source: Box<dyn DataSource>, rx: Receiver<Msg>, lang: Lang) -> Self {
        let view = source.workspace();
        // 启动时只加载本地服务器的控制台；远程服务器要等用户进入控制台面板
        // （回车 / 聚焦右侧控制台）才连接，避免打开 TUI 就触发远端认证。
        let local_current = view
            .current()
            .filter(|s| s.origin == "local")
            .map(|s| s.name.clone());
        let console = local_current
            .as_deref()
            .map(|name| source.console(name))
            .unwrap_or_default();
        let mut app = Self {
            view,
            console,
            console_server: local_current,
            pane: Pane::List,
            tab: Tab::Servers,
            tab_rows: Vec::new(),
            row_selected: 0,
            mode: Mode::Normal,
            prefix: Vec::new(),
            selection: BTreeSet::new(),
            console_scroll: crate::tui::widgets::ScrollState::new(),
            console_loading: false,
            last_console_poll: std::time::Instant::now(),
            last_status_refresh: std::time::Instant::now(),
            status_loading: false,
            pending_start: std::collections::BTreeMap::new(),
            pending_stop: BTreeSet::new(),
            input: LineEdit::new(),
            command_line: LineEdit::new(),
            search: LineEdit::new(),
            input_history: Vec::new(),
            history_pos: None,
            help_open: false,
            keymap_open: false,
            toast: None,
            toast_deadline: None,
            notice: NoticeBoard::new(),
            modal: None,
            should_quit: false,
            theme: Theme::dark(),
            theme_name: "dark",
            sort_key: "name",
            create_variant: None,
            create_version: None,
            create_source: None,
            create_modpack_project: None,
            create_modpack_title: None,
            pending_choices: Vec::new(),
            rx,
            source,
            lang,
        };
        app.refresh_tab();
        app
    }

    /// 排空后台消息并按墙钟节拍触发后台刷新（每帧调用）
    ///
    /// 刷新节拍按 `Instant` 计时而不是按循环次数：快速滚轮会一帧内处理多个
    /// 事件，按次数计数会把定时刷新放大成每几个事件一次，卡住界面。
    pub(crate) fn tick(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            self.apply_msg(msg);
        }
        let now = std::time::Instant::now();
        // 推进角落看板动画 + 清理过期提示（不接触终端，纯状态迁移）
        self.notice.advance(now);
        self.expire_toast(now);
        // 周期刷新服务器实时状态：长驻界面不能只在动作后刷新，否则状态会停在旧值
        if now.duration_since(self.last_status_refresh) >= STATUS_REFRESH_INTERVAL {
            self.last_status_refresh = now;
            self.request_status_refresh();
        }
        if now.duration_since(self.last_console_poll) >= self.console_poll_interval() {
            self.last_console_poll = now;
            self.maybe_poll_console();
        }
    }

    /// 当前服务器的控制台轮询间隔
    fn console_poll_interval(&self) -> std::time::Duration {
        match self.view.current() {
            Some(server) if server.origin == "local" => CONSOLE_POLL_LOCAL,
            _ => CONSOLE_POLL_REMOTE,
        }
    }

    /// 请求后台刷新服务器实时状态
    ///
    /// 真实数据源异步采集并经 [`Msg::Statuses`] 回填，不阻塞界面；测试数据源
    /// 不支持异步时回退到同步刷新。
    fn request_status_refresh(&mut self) {
        if self.status_loading || self.view.servers.is_empty() {
            return;
        }
        if self.source.request_statuses() {
            self.status_loading = true;
        } else {
            self.refresh_statuses();
        }
    }

    /// 当前选中服务器是否允许拉取控制台
    ///
    /// 本地服务器保持原行为（选中即读取）；远程服务器只有在用户进入控制台
    /// 面板（回车 / 聚焦右侧控制台）时才连接，避免仅移动选中项就触发远端
    /// 认证（SSH 密码提示）。
    fn console_allowed(&self, origin: &str) -> bool {
        origin == "local" || self.pane == Pane::Console
    }

    /// 进入控制台面板：远程服务器在此时才按需连接并加载控制台
    ///
    /// 已为同一台远程服务器加载过则不重复连接（保留现有内容与滚动位置）。
    fn focus_console(&mut self) {
        let entering = self.pane != Pane::Console;
        self.pane = Pane::Console;
        if !entering {
            return;
        }
        let Some((origin, name)) = self
            .view
            .current()
            .map(|s| (s.origin.clone(), s.name.clone()))
        else {
            return;
        };
        if origin == "local" || self.console_server.as_deref() == Some(name.as_str()) {
            return;
        }
        self.reload_console();
    }

    /// 按需异步拉取当前服务器的控制台日志
    ///
    /// 本地日志走增量读取（便宜，快刷）；远端只有一次性尾读（稍慢，降频）。
    /// 远程服务器在未聚焦控制台时不轮询，避免选中即触发远端连接。
    fn maybe_poll_console(&mut self) {
        if self.tab != Tab::Servers || self.console_loading {
            return;
        }
        let Some(server) = self.view.current() else {
            return;
        };
        if !self.console_allowed(&server.origin) {
            return;
        }
        let name = server.name.clone();
        self.console_loading = true;
        self.source.request_console(Some(&name));
    }

    /// 同步刷新服务器实时状态（测试数据源 / 不支持异步时的回退）
    ///
    /// 启动返回 `Ok` 只代表进程已拉起；真正就绪要看状态到 `Running`。这里把
    /// 状态刷新与启动结果绑定：到 Running 才报成功，中途崩溃 / 退出报失败。
    fn refresh_statuses(&mut self) {
        if self.view.servers.is_empty() {
            return;
        }
        let before = self.status_snapshot();
        self.source.refresh_statuses(&mut self.view);
        self.resolve_pending_start(&before);
    }

    /// 应用后台回填的实时状态
    fn apply_statuses(&mut self, updates: Vec<StatusUpdate>) {
        self.status_loading = false;
        if self.view.servers.is_empty() {
            return;
        }
        let before = self.status_snapshot();
        for update in updates {
            if let Some(srv) = self.view.servers.iter_mut().find(|s| s.name == update.name) {
                srv.status = update.status;
                srv.uptime = update.uptime;
            }
        }
        self.resolve_pending_start(&before);
    }

    /// 记录刷新前的状态快照（用于判断启动迁移）
    fn status_snapshot(&self) -> std::collections::BTreeMap<String, StatusKind> {
        self.view
            .servers
            .iter()
            .map(|s| (s.name.clone(), s.status))
            .collect()
    }

    /// 按刷新后的状态推进「启动等待」并发出成功 / 失败提示
    fn resolve_pending_start(&mut self, before: &std::collections::BTreeMap<String, StatusKind>) {
        if self.pending_start.is_empty() {
            return;
        }
        let mut resolved: Vec<(String, bool, &'static str)> = Vec::new();
        for (name, seen_starting) in &mut self.pending_start {
            if self.pending_stop.contains(name) {
                continue;
            }
            let Some(srv) = self.view.servers.iter().find(|s| &s.name == name) else {
                continue;
            };
            match srv.status {
                StatusKind::Running => resolved.push((name.clone(), true, "已启动")),
                StatusKind::Crashed => resolved.push((name.clone(), false, "已崩溃")),
                StatusKind::Starting => *seen_starting = true,
                StatusKind::Stopped => {
                    // 见过 Starting 或从 Starting 落下：说明启动后退出，判失败；
                    // 否则可能只是拉起后状态尚未翻转，继续等。
                    if *seen_starting || before.get(name) == Some(&StatusKind::Starting) {
                        resolved.push((name.clone(), false, "已退出"));
                    }
                }
                StatusKind::Stopping => {}
            }
        }
        for (name, ok, detail) in resolved {
            self.pending_start.remove(&name);
            let key = format!("start:{name}");
            if ok {
                self.notice.finish(&key, &name, Level::Success, detail);
                self.set_toast(format!("已启动 {name}"));
            } else {
                self.notice.finish(&key, &name, Level::Error, detail);
                self.set_toast(format!("启动失败：{name}（{detail}）"));
            }
        }
    }

    /// 处理整段控制台刷新（切换服务器 / 首次读取）
    fn on_console(&mut self, server: &str, lines: Option<Vec<ConsoleLine>>) {
        self.console_loading = false;
        if self.view.current().map(|s| s.name.as_str()) == Some(server)
            && let Some(lines) = lines
        {
            self.console = lines;
        }
    }

    /// 处理控制台增量追加
    fn on_console_append(&mut self, server: &str, lines: Vec<ConsoleLine>) {
        self.console_loading = false;
        if self.view.current().map(|s| s.name.as_str()) == Some(server) {
            self.append_console(lines);
        }
    }

    /// 追加控制台增量行：贴底时跟随最新，向上查看历史时补偿偏移保持阅读位置
    fn append_console(&mut self, lines: Vec<ConsoleLine>) {
        if lines.is_empty() {
            return;
        }
        let added = lines.len();
        if self.console_scroll.from_bottom > 0 {
            self.console_scroll.from_bottom = self.console_scroll.from_bottom.saturating_add(added);
        }
        self.console.extend(lines);
        if self.console.len() > MAX_CONSOLE_LINES {
            let drop = self.console.len() - MAX_CONSOLE_LINES;
            self.console.drain(0..drop);
            self.console_scroll.from_bottom = self.console_scroll.from_bottom.saturating_sub(drop);
        }
    }

    /// 设置状态栏临时提示，并在 [`TOAST_TTL`] 后自动过期
    ///
    /// 统一入口：所有面向用户的瞬时提示都应经此设置，避免散落的直接赋值绕过
    /// 计时。重复设置会重置计时（新提示从头开始计）。
    fn set_toast(&mut self, message: impl Into<String>) {
        self.toast = Some(message.into());
        self.toast_deadline = Some(std::time::Instant::now() + TOAST_TTL);
    }

    /// 到期则清空状态栏提示；未计时（`toast_deadline` 为 `None`）不处理
    fn expire_toast(&mut self, now: std::time::Instant) {
        if self.toast_deadline.is_some_and(|deadline| now >= deadline) {
            self.toast = None;
            self.toast_deadline = None;
        }
    }

    /// 处理一条后台消息（从 [`Self::tick`] 拆出，保持 `tick` 精炼）
    fn apply_msg(&mut self, msg: Msg) {
        match msg {
            Msg::Notice(notice) => self.notice.upsert(notice),
            Msg::NoticeFinish {
                key,
                title,
                level,
                detail,
            } => self.notice.finish(&key, &title, level, &detail),
            Msg::Rows { tab, rows } => {
                if tab == self.tab {
                    self.tab_rows = rows;
                    self.clamp_row_selected();
                }
            }
            Msg::Console { server, lines } => self.on_console(&server, lines),
            Msg::ConsoleAppend { server, lines } => self.on_console_append(&server, lines),
            Msg::Statuses(updates) => self.apply_statuses(updates),
            Msg::StartDone {
                name,
                restarting,
                result,
            } => self.on_start_done(&name, restarting, result),
            Msg::StopDone { name, result } => self.on_stop_done(&name, result),
            Msg::Info { title, body, error } => match error {
                Some(err) => self.set_toast(err),
                None => self.open_info(title, body),
            },
            Msg::Toast(text) => {
                self.set_toast(text);
                self.refresh_tab();
                if self.tab == Tab::Mods {
                    let server = self.view.current().map(|s| s.name.clone());
                    self.source.request_mods(server.as_deref());
                }
            }
            Msg::Created(text) => {
                self.set_toast(text);
                self.reload_workspace();
                self.reload_console();
                self.refresh_tab();
            }
            Msg::WorkspaceReload => {
                self.reload_workspace();
                self.refresh_tab();
            }
            Msg::Versions {
                variant,
                versions,
                error,
            } => self.on_versions(&variant, versions, error),
            Msg::Modpacks {
                source,
                keyword,
                items,
                error,
            } => self.on_modpacks(&source, keyword, items, error),
            Msg::ModpackVersions {
                source,
                project,
                items,
                error,
            } => self.on_modpack_versions(&source, &project, items, error),
            Msg::ModFixPlanned {
                server,
                summary,
                error,
            } => self.on_mod_fix_planned(server, &summary, error),
            Msg::ModUpdatePlanned {
                server,
                summary,
                error,
            } => self.on_mod_update_planned(server, &summary, error),
            Msg::PluginInstalled {
                id,
                version,
                pending,
                verb,
                setup,
                error,
            } => self.on_plugin_installed(&id, &version, pending, verb, setup, error),
            Msg::RemoteProbed {
                target,
                name,
                code,
                read_only,
                fingerprint,
                server_name,
                agent_version,
                error,
            } => self.on_remote_probed(
                &target,
                &name,
                &code,
                read_only,
                &fingerprint,
                &server_name,
                &agent_version,
                error,
            ),
        }
    }

    /// 当前界面语言
    pub(crate) const fn lang(&self) -> Lang {
        self.lang
    }

    /// which-key 可续键（前缀激活时）；否则空
    pub(crate) fn which_key(&self) -> Vec<(Chord, &'static str)> {
        if self.prefix.is_empty() || self.help_open || self.keymap_open {
            return Vec::new();
        }
        keys::continuations(self.mode, &self.prefix, self.lang)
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
                    FormOutcome::Cancel => self.set_toast(pick(self.lang, "已取消", "cancelled")),
                    FormOutcome::Submit(pairs) => match purpose {
                        FormPurpose::Settings => self.submit_settings(&pairs),
                        FormPurpose::JavaInstall => self.submit_java_install(&pairs),
                        FormPurpose::ServerCreate => self.submit_server_create(&pairs),
                        FormPurpose::RemoteConnect => self.submit_remote_connect(&pairs),
                        FormPurpose::PluginInstall => self.submit_plugin_install(&pairs),
                        FormPurpose::ServerLink => self.submit_server_link(&pairs),
                        FormPurpose::ConfigSet { key } => self.submit_config_set(&key, &pairs),
                        FormPurpose::WorkspaceInit => self.submit_workspace_init(&pairs),
                    },
                },
                Modal::Confirm {
                    mut dialog,
                    pending,
                } => match dialog.handle(chord) {
                    ConfirmOutcome::None => {
                        self.modal = Some(Modal::Confirm { dialog, pending });
                    }
                    ConfirmOutcome::Cancel => {
                        self.set_toast(pick(self.lang, "已取消", "cancelled"));
                    }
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
                        self.reset_create_state();
                        self.set_toast(pick(self.lang, "已取消", "cancelled"));
                    }
                    PickerOutcome::Choose(choice) => self.on_pick(picker, purpose, choice),
                    PickerOutcome::Search(keyword) => {
                        self.on_picker_search(picker, purpose, &keyword);
                    }
                },
                Modal::Info {
                    title,
                    body,
                    scroll,
                } => self.handle_info_modal(title, body, scroll, chord),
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

    /// 处理鼠标事件：仅消费滚轮用于 TUI 内部滚动
    ///
    /// TUI 已启用鼠标捕获（见 `run::setup`），终端不再自行滚动缓冲区，因此
    /// 滚轮只在这里转换成「滚动某个滚动区」。当前支持：信息浮层正文、控制台
    /// 日志。其他鼠标事件（点击 / 移动）一律忽略——不消费会让某些终端把滚轮
    /// 交回终端翻历史。
    pub(crate) fn handle_mouse(&mut self, mouse: crossterm::event::MouseEvent) {
        use crossterm::event::MouseEventKind;
        // 每格滚动行数：一次滚轮步进滚 3 行，手感接近常见分页器
        const STEP: isize = 3;
        match mouse.kind {
            MouseEventKind::ScrollUp => self.scroll_active(-STEP),
            MouseEventKind::ScrollDown => self.scroll_active(STEP),
            // 点击 / 移动 / 拖拽暂不处理
            _ => {}
        }
    }

    /// 把滚轮增量作用到当前「可滚动区域」
    ///
    /// 优先级：打开的模态（信息浮层正文）> 控制台面板。向上（负增量）看更早的
    /// 内容，向下（正增量）回到更新的内容。
    fn scroll_active(&mut self, delta: isize) {
        // 信息浮层：滚其正文（u16 偏移）
        if let Some(Modal::Info {
            title,
            body,
            scroll,
        }) = self.modal.take()
        {
            let step = u16::try_from(delta.unsigned_abs()).unwrap_or(u16::MAX);
            let next = if delta < 0 {
                scroll.saturating_add(step)
            } else {
                scroll.saturating_sub(step)
            };
            self.modal = Some(Modal::Info {
                title,
                body,
                scroll: next,
            });
            return;
        }
        // 其他模态打开时不滚动底层内容，避免误操作
        if self.modal.is_some() {
            return;
        }
        // 控制台：仅当控制台为可见/聚焦区时才吞滚轮（列表页滚轮不动作）
        if self.pane == Pane::Console {
            let sc = &mut self.console_scroll;
            if delta < 0 {
                sc.scroll_up(u(-delta));
            } else {
                sc.scroll_down(u(delta));
            }
        }
    }

    /// 信息浮层按键：滚动或关闭
    fn handle_info_modal(&mut self, title: String, body: String, scroll: u16, chord: Chord) {
        let scroll = match chord.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Enter => {
                self.modal = None;
                return;
            }
            KeyCode::Char('j') | KeyCode::Down => scroll.saturating_add(1),
            KeyCode::Char('k') | KeyCode::Up => scroll.saturating_sub(1),
            KeyCode::PageDown => scroll.saturating_add(10),
            KeyCode::PageUp => scroll.saturating_sub(10),
            _ => scroll,
        };
        self.modal = Some(Modal::Info {
            title,
            body,
            scroll,
        });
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
                self.buffer_mut(target).insert_char(c);
            }
            KeyCode::Backspace => self.buffer_mut(target).backspace(),
            KeyCode::Delete => self.buffer_mut(target).delete(),
            KeyCode::Left => self.buffer_mut(target).move_left(),
            KeyCode::Right => self.buffer_mut(target).move_right(),
            KeyCode::Home => self.buffer_mut(target).move_home(),
            KeyCode::End => self.buffer_mut(target).move_end(),
            // 控制台输入用 ↑/↓ 回看历史命令；命令 / 搜索单行输入不动
            KeyCode::Up if matches!(target, TextTarget::Console) => self.history_prev(),
            KeyCode::Down if matches!(target, TextTarget::Console) => self.history_next(),
            KeyCode::Esc => {
                self.buffer_mut(target).clear();
                if matches!(target, TextTarget::Console) {
                    self.history_pos = None;
                    self.pane = Pane::List;
                }
                self.mode = Mode::Normal;
            }
            KeyCode::Enter => self.commit_text(target),
            _ => {}
        }
    }

    /// 上一条历史命令（光标移到行尾）
    fn history_prev(&mut self) {
        if self.input_history.is_empty() {
            return;
        }
        let next = match self.history_pos {
            None => self.input_history.len() - 1,
            Some(pos) => pos.saturating_sub(1),
        };
        self.history_pos = Some(next);
        let text = self.input_history[next].clone();
        self.input = LineEdit::from_text(text);
    }

    /// 下一条历史命令；越过末尾回到空白输入
    fn history_next(&mut self) {
        let Some(pos) = self.history_pos else {
            return;
        };
        if pos + 1 < self.input_history.len() {
            self.history_pos = Some(pos + 1);
            let text = self.input_history[pos + 1].clone();
            self.input = LineEdit::from_text(text);
        } else {
            self.history_pos = None;
            self.input.clear();
        }
    }

    fn buffer_mut(&mut self, target: TextTarget) -> &mut LineEdit {
        match target {
            TextTarget::Console => &mut self.input,
            TextTarget::Command => &mut self.command_line,
            TextTarget::Search => &mut self.search,
        }
    }

    fn commit_text(&mut self, target: TextTarget) {
        match target {
            TextTarget::Console => {
                let command = self.input.text().trim().to_owned();
                self.input.clear();
                self.history_pos = None;
                if command.is_empty() {
                    return;
                }
                if self.input_history.last().map(String::as_str) != Some(command.as_str()) {
                    self.input_history.push(command.clone());
                }
                let Some(server) = self.view.current().map(|s| s.name.clone()) else {
                    self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
                    return;
                };
                match self.source.send_command(&server, &command) {
                    Ok(msg) => {
                        self.console.push(ConsoleLine {
                            time: String::new(),
                            level: LogLevel::Other,
                            text: format!("› {command}"),
                        });
                        self.console_scroll.go_bottom();
                        self.maybe_poll_console();
                        self.set_toast(msg);
                    }
                    Err(err) => self.set_toast(err),
                }
            }
            TextTarget::Command => {
                let line = self.command_line.take();
                self.mode = Mode::Normal;
                self.execute_parsed(command::parse(&line));
            }
            TextTarget::Search => {
                self.set_toast(pick(
                    self.lang,
                    format!("搜索：{}", self.search.text().trim()),
                    format!("search: {}", self.search.text().trim()),
                ));
                self.mode = Mode::Normal;
            }
        }
    }

    fn execute_parsed(&mut self, parsed: Parsed) {
        match parsed {
            Parsed::Action(action) => self.apply(action),
            Parsed::Local(cmd) => self.execute_local(cmd),
            Parsed::Run(id) => self.run_id(&id),
            Parsed::Unknown(word) => self.set_toast(pick(
                self.lang,
                format!("未知命令：{word}"),
                format!("unknown command: {word}"),
            )),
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
                self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
                return;
            };
            self.handle_start(n, false);
            return;
        }
        if id == "server.restart" {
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
            return;
        }
        if id == "server.stop" {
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
            return;
        }
        let desc = command::desc_of(id, self.lang).unwrap_or(id);
        self.set_toast(pick(
            self.lang,
            format!("{desc}：功能接线中"),
            format!("{desc}: not wired yet"),
        ));
    }

    /// 处理启动结果：需要 EULA 时弹窗，成功则进入「等待就绪」流程
    fn handle_start(&mut self, name: String, accept_eula: bool) {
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
            StartResult::Err(err) => self.set_toast(err),
        }
    }

    /// 弹出接受 Mojang EULA 确认框
    fn prompt_eula(&mut self, name: String) {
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
    fn on_start_done(&mut self, name: &str, restarting: bool, result: StartResult) {
        match result {
            StartResult::Ok(_msg) => self.begin_start(name, restarting),
            StartResult::EulaRequired => self.prompt_eula(name.to_owned()),
            StartResult::Err(err) => self.set_toast(err),
        }
    }

    /// 后台停止完成
    fn on_stop_done(&mut self, name: &str, result: Result<String, String>) {
        self.pending_stop.remove(name);
        match result {
            Ok(msg) => self.finish_stop(name, msg),
            Err(err) => self.set_toast(err),
        }
    }

    /// 停止成功：提示并刷新视图；若之前正在等待启动就绪，取消等待并收尾通知
    fn finish_stop(&mut self, name: &str, msg: String) {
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
    fn begin_start(&mut self, name: &str, restarting: bool) {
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
    #[allow(clippy::too_many_lines)] // 命令到动作的集中分派表，拆开反而难查
    fn dispatch_action(&mut self, id: &str) -> bool {
        if self.server_tools_action(id) {
            return true;
        }
        let name = self.view.current().map(|s| s.name.clone());
        match id {
            "server.create" => self.open_server_create(),
            "server.remove" => self.open_remove_selected(),
            "remote.connect" => self.open_remote_connect(),
            "config.show" => self.show_config(),
            "config.set" | "config.unset" => self.open_config_key_picker(id == "config.unset"),
            "workspace.list" | "workspace.use" => self.open_workspace_picker(),
            "workspace.init" => self.open_workspace_init(),
            "workspace.doctor" => {
                self.set_toast(pick(self.lang, "正在体检工作区…", "checking workspace…"));
                self.source.workspace_doctor();
            }
            "server.backup.create" => {
                let Some(n) = name else {
                    self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
                    return true;
                };
                self.set_toast(pick(
                    self.lang,
                    format!("备份 {n}…"),
                    format!("backing up {n}…"),
                ));
                self.source.backup_create(&n);
            }
            "server.backup.verify" => {
                let Some(n) = name else {
                    self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
                    return true;
                };
                let Some(snap) = self.selected_snapshot() else {
                    self.set_toast(pick(
                        self.lang,
                        "请先在「备份」页选择快照",
                        "select a snapshot on the Backups tab first",
                    ));
                    return true;
                };
                self.set_toast(pick(
                    self.lang,
                    format!("校验 {snap}…"),
                    format!("verifying {snap}…"),
                ));
                self.source.backup_verify(&n, &snap);
            }
            "server.backup.delete" | "server.backup.restore" => {
                if name.is_none() {
                    self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
                    return true;
                }
                let Some(snap) = self.selected_snapshot() else {
                    self.set_toast(pick(
                        self.lang,
                        "请先在「备份」页选择快照",
                        "select a snapshot on the Backups tab first",
                    ));
                    return true;
                };
                let delete = id.ends_with("delete");
                let (dialog, pending) = if delete {
                    (
                        Confirm::typed(
                            pick(
                                self.lang,
                                format!("删除快照 {snap}"),
                                format!("Delete snapshot {snap}"),
                            ),
                            pick(
                                self.lang,
                                "删除不可恢复；输入快照 id 确认",
                                "this cannot be undone; type the snapshot id to confirm",
                            ),
                            snap.clone(),
                        ),
                        Pending::Delete(snap),
                    )
                } else {
                    (
                        Confirm::typed(
                            pick(
                                self.lang,
                                format!("恢复快照 {snap}"),
                                format!("Restore snapshot {snap}"),
                            ),
                            pick(
                                self.lang,
                                "将覆盖当前服务器文件；输入快照 id 确认",
                                "this overwrites the current server files; type the snapshot id to confirm",
                            ),
                            snap.clone(),
                        ),
                        Pending::Restore(snap),
                    )
                };
                self.open_confirm(dialog, pending);
            }
            "server.backup.prune" => {
                if name.is_none() {
                    self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
                    return true;
                }
                self.open_confirm(
                    Confirm::new(
                        pick(self.lang, "清理备份", "Prune backups"),
                        pick(
                            self.lang,
                            "回收无引用的对象并清理旧快照？",
                            "reclaim unreferenced objects and prune old snapshots?",
                        ),
                    ),
                    Pending::Prune,
                );
            }
            "server.backup.list" => {
                self.refresh_tab();
                self.set_toast(pick(self.lang, "已刷新备份", "backups refreshed"));
            }
            "java.list" | "java.scan" | "java.install" | "java.uninstall" => {
                self.java_action(id);
            }
            "plugin.enable" | "plugin.disable" | "plugin.start" | "plugin.stop"
            | "plugin.status" => {
                self.plugin_action(id);
            }
            "plugin.install" | "plugin.update" | "plugin.rollback" => {
                self.plugin_write_action(id);
            }
            "plugin.remove" | "plugin.grant" | "plugin.revoke" | "plugin.verify"
            | "plugin.logs" => {
                self.plugin_admin_action(id);
            }
            "remote.ping" => self.remote_ping_action(),
            "remote.reconnect" => self.remote_reconnect_action(),
            _ => return false,
        }
        true
    }

    /// 服务器核心 / 版本 / 日志 / 输入 / 设置 / 链接 / Mod 动作
    fn server_tools_action(&mut self, id: &str) -> bool {
        match id {
            "server.install" => self.open_server_install(),
            "server.version" => self.show_server_version(),
            "server.logs" => self.open_logs(),
            "server.send" => self.focus_console_input(),
            "server.set" => self.open_settings(),
            "server.link" => self.open_server_link(),
            "server.props" => self.show_server_props(),
            "server.mod.fix" => self.open_mod_fix(),
            "server.mod.disable"
            | "server.mod.remove"
            | "server.mod.update"
            | "server.mod.outdated" => self.mod_action(id),
            _ => return false,
        }
        true
    }

    /// 服务器核心安装 / 版本 / 日志 / 发送命令
    fn open_server_install(&mut self) {
        let Some(server) = self.view.current().map(|s| s.name.clone()) else {
            self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
            return;
        };
        self.open_confirm(
            Confirm::new(
                pick(self.lang, format!("安装核心 · {server}"), format!("Install core · {server}")),
                pick(
                    self.lang,
                    "按已注册的变体与版本重新下载并安装核心文件？",
                    "re-download and install the core files for the registered variant and version?",
                ),
            ),
            Pending::ServerInstall(server),
        );
    }

    fn show_server_version(&mut self) {
        let Some(server) = self.view.current().map(|s| s.name.clone()) else {
            self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
            return;
        };
        match self.source.server_version(&server) {
            Ok(msg) => self.set_toast(msg),
            Err(err) => self.set_toast(err),
        }
    }

    fn open_logs(&mut self) {
        self.pane = Pane::Console;
        self.reload_console();
        self.set_toast(pick(
            self.lang,
            "已打开控制台（日志尾部）",
            "opened console (log tail)",
        ));
    }

    fn focus_console_input(&mut self) {
        self.pane = Pane::Console;
        self.mode = Mode::Insert;
        self.input.clear();
        self.set_toast(pick(
            self.lang,
            "输入控制台命令并回车发送",
            "type a console command and press Enter",
        ));
    }

    /// Mod 页动作：停用 / 移除 / 更新 / 过时
    fn mod_action(&mut self, id: &str) {
        let Some(server) = self.view.current().map(|s| s.name.clone()) else {
            self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
            return;
        };
        match id {
            "server.mod.disable" => {
                let Some(file) = self.selected_id(Tab::Mods) else {
                    self.set_toast(pick(
                        self.lang,
                        "请先在「Mod」页选择文件",
                        "select a file on the Mods tab first",
                    ));
                    return;
                };
                let result = self.source.mod_disable(&server, &file);
                self.finish_mods(result);
            }
            "server.mod.remove" => {
                let Some(file) = self.selected_id(Tab::Mods) else {
                    self.set_toast(pick(
                        self.lang,
                        "请先在「Mod」页选择文件",
                        "select a file on the Mods tab first",
                    ));
                    return;
                };
                self.open_confirm(
                    Confirm::new(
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
                    ),
                    Pending::ModRemove { server, file },
                );
            }
            "server.mod.update" => {
                self.set_toast(pick(
                    self.lang,
                    format!("正在检查 {server} 的 Mod 更新…"),
                    format!("checking {server} mod updates…"),
                ));
                self.source.mod_update_plan(&server);
            }
            "server.mod.outdated" => {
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

    /// 插件管理动作：卸载 / 授予能力 / 撤销能力
    fn plugin_admin_action(&mut self, id: &str) {
        let Some(pid) = self.selected_id(Tab::Plugins) else {
            self.set_toast(pick(
                self.lang,
                "请先在「插件」页选择插件",
                "select a plugin on the Plugins tab first",
            ));
            return;
        };
        match id {
            "plugin.remove" => {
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
            "plugin.verify" => {
                self.set_toast(pick(
                    self.lang,
                    format!("正在校验插件 {pid}…"),
                    format!("verifying plugin {pid}…"),
                ));
                self.source.plugin_verify(&pid);
            }
            "plugin.logs" => {
                self.set_toast(pick(
                    self.lang,
                    format!("正在读取插件 {pid} 的日志…"),
                    format!("reading logs of plugin {pid}…"),
                ));
                self.source.plugin_logs(&pid);
            }
            "plugin.grant" | "plugin.revoke" => {
                let granted = id == "plugin.revoke";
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
    fn open_server_link(&mut self) {
        use super::form::Field;
        let fields = vec![
            Field::text("path", pick(self.lang, "目录路径", "directory path"), ""),
            Field::text(
                "name",
                pick(
                    self.lang,
                    "服务器名（留空自动取名）",
                    "server name (auto if empty)",
                ),
                "",
            ),
        ];
        self.modal = Some(Modal::Form {
            form: Form::new(
                pick(self.lang, "链接服务器目录", "Link server directory"),
                fields,
            ),
            purpose: FormPurpose::ServerLink,
        });
    }

    /// 提交链接目录表单
    fn submit_server_link(&mut self, pairs: &[(String, String)]) {
        let get = |key: &str| {
            pairs
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.trim().to_owned())
                .unwrap_or_default()
        };
        let path = get("path");
        let name = get("name");
        if path.is_empty() {
            self.set_toast(pick(
                self.lang,
                "目录路径不能为空",
                "directory path cannot be empty",
            ));
            return;
        }
        match self.source.server_link(&path, &name) {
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
    fn open_config_key_picker(&mut self, unset: bool) {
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
    fn submit_config_set(&mut self, key: &str, pairs: &[(String, String)]) {
        let value = pairs
            .iter()
            .find(|(k, _)| k == "value")
            .map(|(_, v)| v.trim().to_owned())
            .unwrap_or_default();
        let result = self.source.config_set(key, &value);
        self.finish_sync(result);
    }

    /// 读取并展示 server.properties 原文
    fn show_server_props(&mut self) {
        let Some(server) = self.view.current().map(|s| s.name.clone()) else {
            self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
            return;
        };
        match self.source.server_props(&server) {
            Ok(body) => self.open_info(format!("server.properties · {server}"), body),
            Err(err) => self.set_toast(err),
        }
    }

    /// 打开初始化工作区表单
    fn open_workspace_init(&mut self) {
        use super::form::Field;
        let fields = vec![
            Field::text(
                "name",
                pick(
                    self.lang,
                    "工作区名称（目录留空时必填）",
                    "workspace name (required if dir empty)",
                ),
                "",
            ),
            Field::text(
                "dir",
                pick(
                    self.lang,
                    "目录路径（留空用数据目录）",
                    "directory path (empty = data directory)",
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
    fn submit_workspace_init(&mut self, pairs: &[(String, String)]) {
        let get = |key: &str| {
            pairs
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.trim().to_owned())
                .unwrap_or_default()
        };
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
        match self.source.workspace_init(&name, &dir) {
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
    fn remote_reconnect_action(&mut self) {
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
    fn open_workspace_picker(&mut self) {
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
    fn remote_ping_action(&mut self) {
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
    fn java_action(&mut self, id: &str) {
        match id {
            "java.list" => {
                self.refresh_tab();
                self.set_toast(pick(self.lang, "已刷新 Java", "Java refreshed"));
            }
            "java.scan" => {
                self.set_toast(pick(self.lang, "扫描 Java…", "scanning Java…"));
                self.source.java_scan();
            }
            "java.install" => {
                self.open_java_install();
            }
            "java.uninstall" => {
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
    fn plugin_action(&mut self, id: &str) {
        let Some(pid) = self.selected_id(Tab::Plugins) else {
            self.set_toast(pick(
                self.lang,
                "请先在「插件」页选择插件",
                "select a plugin on the Plugins tab first",
            ));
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

    /// 插件安装 / 更新 / 回滚
    fn plugin_write_action(&mut self, id: &str) {
        match id {
            "plugin.install" => self.open_plugin_install(),
            "plugin.update" => {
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
            "plugin.rollback" => {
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

    /// 打开插件安装表单
    fn open_plugin_install(&mut self) {
        use super::form::Field;
        let fields = vec![Field::text(
            "source",
            pick(
                self.lang,
                "来源（GitHub 链接 / URL / 本地路径）",
                "source (GitHub link / URL / local path)",
            ),
            "",
        )];
        self.modal = Some(Modal::Form {
            form: Form::new(pick(self.lang, "安装插件", "Install plugin"), fields),
            purpose: FormPurpose::PluginInstall,
        });
    }

    /// 打开远端连接表单
    fn open_remote_connect(&mut self) {
        use super::form::Field;
        let fields = vec![
            Field::text(
                "target",
                pick(
                    self.lang,
                    "远端地址 host[:port]",
                    "remote address host[:port]",
                ),
                "",
            ),
            Field::text(
                "name",
                pick(self.lang, "名称（留空自动命名）", "name (auto if empty)"),
                "",
            ),
            Field::text(
                "code",
                pick(
                    self.lang,
                    "配对码（对端 serve 屏幕显示）",
                    "pairing code (shown on the peer serve screen)",
                ),
                "",
            ),
            Field::choice(
                "read_only",
                pick(self.lang, "只读", "read-only"),
                "false",
                vec!["false".to_owned(), "true".to_owned()],
            ),
        ];
        self.modal = Some(Modal::Form {
            form: Form::new(pick(self.lang, "连接远端", "Connect remote"), fields),
            purpose: FormPurpose::RemoteConnect,
        });
    }

    /// 打开 Mod 修复来源选择
    fn open_mod_fix(&mut self) {
        let Some(server) = self.view.current().map(|s| s.name.clone()) else {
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
            Action::Pane(n) => {
                if n == 0 {
                    self.pane = Pane::List;
                } else {
                    self.focus_console();
                }
            }
            Action::MoveUp => self.on_move(-1, false),
            Action::MoveDown => self.on_move(1, false),
            Action::HalfPageUp => self.on_move(-10, false),
            Action::HalfPageDown => self.on_move(10, false),
            Action::MoveTop => self.on_move(0, true),
            Action::MoveBottom => self.on_move(0, false),
            Action::Confirm => self.on_confirm(),
            Action::OpenConsole | Action::FocusInput => {
                self.focus_console();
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
                    self.set_toast(pick(
                        self.lang,
                        format!("已复制名称：{}", s.name),
                        format!("copied name: {}", s.name),
                    ));
                }
            }
            Action::PasteName => {
                if let Some(s) = self.view.current() {
                    self.input.push_str(&s.name);
                }
            }
            Action::Run(id) => self.run_id(id),
            Action::Hint(msg) => self.set_toast(msg.get(self.lang).to_owned()),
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
                    self.console_scroll.go_top();
                } else if delta < 0 {
                    self.console_scroll.scroll_up(u(-delta));
                } else {
                    self.console_scroll.scroll_down(u(delta));
                }
            }
        }
    }

    fn on_confirm(&mut self) {
        match self.pane {
            Pane::List => {
                self.focus_console();
                self.mode = Mode::Insert;
            }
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
            self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
            return;
        };
        match self.source.settings_form(&name) {
            Ok(fields) => {
                self.modal = Some(Modal::Form {
                    form: Form::new(
                        pick(
                            self.lang,
                            format!("服务设置 · {name}"),
                            format!("Server settings · {name}"),
                        ),
                        fields,
                    ),
                    purpose: FormPurpose::Settings,
                });
            }
            Err(err) => self.set_toast(err),
        }
    }

    /// 打开只读文本信息浮层
    fn open_info(&mut self, title: impl Into<String>, body: impl Into<String>) {
        self.modal = Some(Modal::Info {
            title: title.into(),
            body: body.into(),
            scroll: 0,
        });
    }

    /// 打开确认浮层
    fn open_confirm(&mut self, dialog: Confirm, pending: Pending) {
        self.modal = Some(Modal::Confirm { dialog, pending });
    }

    /// 打开 Java 安装表单
    fn open_java_install(&mut self) {
        use super::form::Field;
        let fields = vec![
            Field::text(
                "major",
                pick(self.lang, "Java 大版本", "Java major version"),
                "21",
            ),
            Field::choice(
                "package",
                pick(self.lang, "包类型", "package type"),
                "jdk",
                vec!["jdk".to_owned(), "jre".to_owned()],
            ),
        ];
        self.modal = Some(Modal::Form {
            form: Form::new(pick(self.lang, "安装 Java", "Install Java"), fields),
            purpose: FormPurpose::JavaInstall,
        });
    }

    /// 打开建服表单
    fn open_server_create(&mut self) {
        let variants = self.source.variant_choices();
        if variants.is_empty() {
            self.set_toast(pick(
                self.lang,
                "没有可用的服务端变体",
                "no server variants available",
            ));
            return;
        }
        self.reset_create_state();
        self.modal = Some(Modal::Picker {
            picker: Picker::new(pick(self.lang, "选择变体", "Choose variant"), variants),
            purpose: PickerPurpose::CreateVariant,
        });
    }

    /// 删除当前选中服务器：先选是否连磁盘数据一起删
    fn open_remove_selected(&mut self) {
        let Some(name) = self.view.current().map(|s| s.name.clone()) else {
            self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
            return;
        };
        self.open_remove_server(name);
    }

    /// 打开删除服务器：先选是否连磁盘数据一起删
    fn open_remove_server(&mut self, name: String) {
        self.reset_create_state();
        self.modal = Some(Modal::Picker {
            picker: Picker::new(
                pick(
                    self.lang,
                    format!("删除服务器 · {name}"),
                    format!("Remove server · {name}"),
                ),
                vec![
                    RemoveChoice::Unregister.label(self.lang).to_owned(),
                    RemoveChoice::Purge.label(self.lang).to_owned(),
                ],
            ),
            purpose: PickerPurpose::RemoveServer { name },
        });
    }

    /// 清空建服 / 选择器中间状态
    fn reset_create_state(&mut self) {
        self.create_variant = None;
        self.create_version = None;
        self.create_source = None;
        self.create_modpack_project = None;
        self.create_modpack_title = None;
        self.pending_choices.clear();
    }

    /// 按展示标签取回候选项（选择器只回传标签）
    fn take_choice(&self, label: &str) -> Option<ChoiceItem> {
        self.pending_choices
            .iter()
            .find(|item| item.label == label)
            .cloned()
    }

    /// 选择器选中：按步骤推进建服 / 删除向导
    #[allow(clippy::too_many_lines)] // 向导各步骤的集中转移表
    fn on_pick(&mut self, mut picker: Picker, purpose: PickerPurpose, choice: String) {
        match purpose {
            PickerPurpose::CreateVariant => {
                if let Some(source) = self.source.modpack_source_of(&choice) {
                    // 整合包：原地转入整合包搜索，选中项目后再拉版本
                    self.create_variant = Some(choice.clone());
                    self.create_source = Some(source.clone());
                    self.pending_choices.clear();
                    picker.begin_loading(pick(
                        self.lang,
                        format!("搜索「{choice}」整合包"),
                        format!("Search modpacks \"{choice}\""),
                    ));
                    picker.search_on_enter = true;
                    self.modal = Some(Modal::Picker {
                        picker,
                        purpose: PickerPurpose::CreateModpackProject,
                    });
                    self.source.request_modpacks(&source, None);
                } else {
                    // 普通变体：原地切到「加载中」，版本就绪后在同一个弹窗里显示
                    self.create_variant = Some(choice.clone());
                    picker.begin_loading(pick(
                        self.lang,
                        format!("选择 {choice} 版本"),
                        format!("Choose {choice} version"),
                    ));
                    self.modal = Some(Modal::Picker {
                        picker,
                        purpose: PickerPurpose::CreateVersion,
                    });
                    self.source.request_versions(&choice);
                }
            }
            PickerPurpose::CreateVersion => {
                self.create_version = Some(choice);
                self.open_create_name_form();
            }
            PickerPurpose::CreateModpackProject => {
                let Some(item) = self.take_choice(&choice) else {
                    self.set_toast(pick(self.lang, "无效选择", "invalid choice"));
                    return;
                };
                let Some(source) = self.create_source.clone() else {
                    self.set_toast(pick(
                        self.lang,
                        "整合包来源丢失，请重新创建",
                        "modpack source lost; recreate it",
                    ));
                    return;
                };
                self.create_modpack_project = Some(item.id.clone());
                self.create_modpack_title = Some(item.label.clone());
                self.pending_choices.clear();
                picker.begin_loading(pick(
                    self.lang,
                    format!("选择「{}」版本", item.label),
                    format!("Choose a version of \"{}\"", item.label),
                ));
                picker.search_on_enter = false;
                self.modal = Some(Modal::Picker {
                    picker,
                    purpose: PickerPurpose::CreateModpackVersion,
                });
                self.source.request_modpack_versions(&source, &item.id);
            }
            PickerPurpose::CreateModpackVersion => {
                let Some(item) = self.take_choice(&choice) else {
                    self.set_toast(pick(self.lang, "无效选择", "invalid choice"));
                    return;
                };
                self.create_version = Some(item.id);
                self.open_create_name_form();
            }
            PickerPurpose::RemoveServer { name } => {
                let purge = choice == RemoveChoice::Purge.label(self.lang);
                let message = if purge {
                    pick(
                        self.lang,
                        "将永久删除所有存档、备份与磁盘数据，无法恢复；输入服务器名确认",
                        "this permanently deletes all worlds, backups and disk data and cannot be undone; type the server name to confirm",
                    )
                } else {
                    pick(
                        self.lang,
                        "将注销该服务器，磁盘数据保留；输入服务器名确认",
                        "this unregisters the server and keeps its disk data; type the server name to confirm",
                    )
                };
                self.open_confirm(
                    Confirm::typed(
                        pick(
                            self.lang,
                            format!("删除服务器 {name}"),
                            format!("Delete server {name}"),
                        ),
                        message,
                        name.clone(),
                    ),
                    Pending::RemoveServer { name, purge },
                );
            }
            PickerPurpose::ModFix { server } => {
                let from_log = choice == MOD_FIX_BY_LOG.get(self.lang);
                self.set_toast(pick(
                    self.lang,
                    format!("正在分析 {server} 的 Mod…"),
                    format!("analyzing mods of {server}…"),
                ));
                self.source.mod_fix_plan(&server, from_log);
            }
            PickerPurpose::PluginGrant { id } => {
                self.on_pick_capability(&choice, id, true);
            }
            PickerPurpose::PluginRevoke { id } => {
                self.on_pick_capability(&choice, id, false);
            }
            PickerPurpose::ConfigKey { unset } => self.on_pick_config_key(&choice, unset),
            PickerPurpose::WorkspaceUse => self.on_pick_workspace(&choice),
        }
    }

    /// 配置键选择：重置走确认，设置进入值表单
    fn on_pick_config_key(&mut self, choice: &str, unset: bool) {
        let Some(item) = self.take_choice(choice) else {
            self.set_toast(pick(self.lang, "无效选择", "invalid choice"));
            return;
        };
        if unset {
            self.open_confirm(
                Confirm::new(
                    pick(
                        self.lang,
                        format!("重置配置项 {}", item.id),
                        format!("Reset config entry {}", item.id),
                    ),
                    pick(
                        self.lang,
                        "清除显式设置并恢复平台缺省？",
                        "clear the explicit setting and restore the platform default?",
                    ),
                ),
                Pending::ConfigUnset(item.id),
            );
            return;
        }
        let current = match self.source.config_value(&item.id) {
            Ok(value) => value,
            Err(err) => {
                self.set_toast(err);
                return;
            }
        };
        let label = pick(
            self.lang,
            format!("{} 的值", item.id),
            format!("value of {}", item.id),
        );
        let fields = vec![super::form::Field::text("value", &label, current)];
        self.modal = Some(Modal::Form {
            form: Form::new(
                pick(
                    self.lang,
                    format!("设置配置项 · {}", item.id),
                    format!("Set config entry · {}", item.id),
                ),
                fields,
            ),
            purpose: FormPurpose::ConfigSet { key: item.id },
        });
    }

    /// 工作区选择：切换当前工作区并重读视图
    fn on_pick_workspace(&mut self, choice: &str) {
        let Some(item) = self.take_choice(choice) else {
            self.set_toast(pick(self.lang, "无效选择", "invalid choice"));
            return;
        };
        match self.source.workspace_use(&item.id) {
            Ok(msg) => {
                self.set_toast(msg);
                self.reload_workspace();
                self.reload_console();
                self.refresh_tab();
            }
            Err(err) => self.set_toast(err),
        }
    }

    /// 插件能力选择：授予 / 撤销前再确认一次
    fn on_pick_capability(&mut self, choice: &str, id: String, grant: bool) {
        let Some(item) = self.take_choice(choice) else {
            self.set_toast(pick(self.lang, "无效选择", "invalid choice"));
            return;
        };
        if grant {
            self.open_confirm(
                Confirm::new(
                    pick(
                        self.lang,
                        format!("授予插件 {id} 能力"),
                        format!("Grant capability to plugin {id}"),
                    ),
                    pick(
                        self.lang,
                        format!("授予能力 {}？", item.label),
                        format!("grant capability {}?", item.label),
                    ),
                ),
                Pending::PluginGrant {
                    id,
                    caps: vec![item],
                },
            );
        } else {
            self.open_confirm(
                Confirm::new(
                    pick(
                        self.lang,
                        format!("撤销插件 {id} 能力"),
                        format!("Revoke capability from plugin {id}"),
                    ),
                    pick(
                        self.lang,
                        format!("撤销能力 {}？", item.label),
                        format!("revoke capability {}?", item.label),
                    ),
                ),
                Pending::PluginRevoke { id, cap: item.id },
            );
        }
    }

    /// 切到配置页
    fn show_config(&mut self) {
        self.set_tab(Tab::Config);
        self.set_toast(pick(self.lang, "配置", "config"));
    }

    /// 整合包搜索框回车：用当前过滤文本重新检索
    fn on_picker_search(&mut self, mut picker: Picker, purpose: PickerPurpose, keyword: &str) {
        match purpose {
            PickerPurpose::CreateModpackProject => {
                let Some(source) = self.create_source.clone() else {
                    self.set_toast(pick(
                        self.lang,
                        "整合包来源丢失，请重新创建",
                        "modpack source lost; recreate it",
                    ));
                    return;
                };
                self.pending_choices.clear();
                picker.begin_loading(pick(
                    self.lang,
                    format!("搜索「{keyword}」整合包"),
                    format!("Search modpacks \"{keyword}\""),
                ));
                self.modal = Some(Modal::Picker { picker, purpose });
                self.source.request_modpacks(&source, Some(keyword));
            }
            // 其余选择器不支持远端搜索：保持原样，不吞掉按键
            _ => self.modal = Some(Modal::Picker { picker, purpose }),
        }
    }

    /// 版本列表就绪：就地更新仍处于加载态的版本选择弹窗
    fn on_versions(&mut self, variant: &str, versions: Vec<String>, error: Option<String>) {
        if self.create_variant.as_deref() != Some(variant) || self.create_source.is_some() {
            return;
        }
        let Some(Modal::Picker { picker, .. }) = self.modal.as_mut() else {
            return;
        };
        if !picker.loading {
            return;
        }
        match error {
            Some(err) => picker.set_error(pick(
                self.lang,
                format!("加载失败：{err}"),
                format!("load failed: {err}"),
            )),
            None if versions.is_empty() => picker.set_error(pick(
                self.lang,
                format!("{variant} 暂无可用版本"),
                format!("no versions available for {variant}"),
            )),
            None => picker.set_items(versions),
        }
    }

    /// 整合包搜索结果就绪：就地填入仍处于加载态的项目选择弹窗
    fn on_modpacks(
        &mut self,
        source: &str,
        _keyword: Option<String>,
        items: Vec<ChoiceItem>,
        error: Option<String>,
    ) {
        if self.create_source.as_deref() != Some(source) {
            return;
        }
        let Some(Modal::Picker { picker, purpose }) = self.modal.as_mut() else {
            return;
        };
        if !matches!(purpose, PickerPurpose::CreateModpackProject) || !picker.loading {
            return;
        }
        match error {
            Some(err) => picker.set_error(pick(
                self.lang,
                format!("搜索失败：{err}"),
                format!("search failed: {err}"),
            )),
            None if items.is_empty() => picker.set_error(pick(
                self.lang,
                "没有匹配的整合包，输入关键词后回车重试",
                "no matching modpacks; type a keyword and press Enter to retry",
            )),
            None => {
                let (labels, items) = label_choices(items);
                self.pending_choices = items;
                picker.set_items(labels);
            }
        }
    }

    /// 整合包版本列表就绪：就地填入版本选择弹窗
    fn on_modpack_versions(
        &mut self,
        source: &str,
        project: &str,
        items: Vec<ChoiceItem>,
        error: Option<String>,
    ) {
        if self.create_source.as_deref() != Some(source)
            || self.create_modpack_project.as_deref() != Some(project)
        {
            return;
        }
        let Some(Modal::Picker { picker, purpose }) = self.modal.as_mut() else {
            return;
        };
        if !matches!(purpose, PickerPurpose::CreateModpackVersion) || !picker.loading {
            return;
        }
        match error {
            Some(err) => picker.set_error(pick(
                self.lang,
                format!("加载失败：{err}"),
                format!("load failed: {err}"),
            )),
            None if items.is_empty() => picker.set_error(pick(
                self.lang,
                "该整合包没有可用版本",
                "this modpack has no available versions",
            )),
            None => {
                let (labels, items) = label_choices(items);
                self.pending_choices = items;
                picker.set_items(labels);
            }
        }
    }

    /// Mod 修复计划就绪：展示摘要并请求确认
    fn on_mod_fix_planned(&mut self, server: String, summary: &str, error: Option<String>) {
        if let Some(err) = error {
            self.set_toast(pick(
                self.lang,
                format!("分析失败：{err}"),
                format!("analysis failed: {err}"),
            ));
            return;
        }
        self.open_confirm(
            Confirm::new(
                pick(
                    self.lang,
                    format!("修复 Mod · {server}"),
                    format!("Fix mods · {server}"),
                ),
                pick(
                    self.lang,
                    format!("{summary}\n\n按此计划执行修复？"),
                    format!("{summary}\n\napply this fix plan?"),
                ),
            ),
            Pending::ModFixApply(server),
        );
    }

    /// Mod 更新计划就绪：展示摘要并请求确认
    fn on_mod_update_planned(&mut self, server: String, summary: &str, error: Option<String>) {
        if let Some(err) = error {
            self.set_toast(pick(
                self.lang,
                format!("检查更新失败：{err}"),
                format!("update check failed: {err}"),
            ));
            return;
        }
        self.open_confirm(
            Confirm::new(
                pick(
                    self.lang,
                    format!("更新 Mod · {server}"),
                    format!("Update mods · {server}"),
                ),
                pick(
                    self.lang,
                    format!("{summary}\n\n按以上计划执行更新？"),
                    format!("{summary}\n\napply this update plan?"),
                ),
            ),
            Pending::ModUpdateApply(server),
        );
    }

    /// 插件安装 / 更新完成：有待授权能力时弹确认，否则提示
    fn on_plugin_installed(
        &mut self,
        id: &str,
        version: &str,
        pending: Vec<ChoiceItem>,
        verb: PluginVerb,
        setup: bool,
        error: Option<String>,
    ) {
        if let Some(err) = error {
            self.set_toast(err);
            return;
        }
        let setup_toast = if setup {
            pick(
                self.lang,
                format!("；可运行 `mcsup plugin setup {id}` 补全配置"),
                format!("; run `mcsup plugin setup {id}` to finish configuration"),
            )
        } else {
            String::new()
        };
        if pending.is_empty() {
            let done = match verb {
                PluginVerb::Install => pick(
                    self.lang,
                    format!("已安装插件 {id} {version}{setup_toast}"),
                    format!("installed plugin {id} {version}{setup_toast}"),
                ),
                PluginVerb::Update => pick(
                    self.lang,
                    format!("已更新插件 {id} {version}{setup_toast}"),
                    format!("updated plugin {id} {version}{setup_toast}"),
                ),
            };
            self.set_toast(done);
            self.refresh_tab();
            return;
        }
        let lines: Vec<String> = pending
            .iter()
            .map(|item| format!("- {}", item.label))
            .collect();
        let setup_note = if setup {
            pick(
                self.lang,
                format!(
                    "\n\n注意：该插件声明了安装配置，授权后可用 `mcsup plugin setup {id}` 补全。"
                ),
                format!(
                    "\n\nnote: this plugin declares setup configuration; run `mcsup plugin setup {id}` after granting."
                ),
            )
        } else {
            String::new()
        };
        let message = pick(
            self.lang,
            format!(
                "插件 {id} {version} 申请以下权限：\n{}\n\n授予以上权限？{setup_note}",
                lines.join("\n")
            ),
            format!(
                "plugin {id} {version} requests the following permissions:\n{}\n\ngrant them?{setup_note}",
                lines.join("\n")
            ),
        );
        self.open_confirm(
            Confirm::new(
                pick(self.lang, "授予插件权限", "Grant plugin permissions"),
                message,
            ),
            Pending::PluginGrant {
                id: id.to_owned(),
                caps: pending,
            },
        );
    }

    /// 远端探测完成：展示指纹并请求确认
    #[allow(clippy::too_many_arguments)]
    fn on_remote_probed(
        &mut self,
        target: &str,
        name: &str,
        code: &str,
        read_only: bool,
        fingerprint: &str,
        server_name: &str,
        agent_version: &str,
        error: Option<String>,
    ) {
        if let Some(err) = error {
            self.set_toast(err);
            return;
        }
        let message = pick(
            self.lang,
            format!(
                "首次连接 {name}（{target}）\n对端：{server_name}（{agent_version}）\n指纹：{fingerprint}\n\n确认信任这台机器并配对？"
            ),
            format!(
                "first connection to {name} ({target})\npeer: {server_name} ({agent_version})\nfingerprint: {fingerprint}\n\ntrust this machine and pair?"
            ),
        );
        self.open_confirm(
            Confirm::new(
                pick(self.lang, "确认远端指纹", "Confirm remote fingerprint"),
                message,
            ),
            Pending::RemoteConnect {
                target: target.to_owned(),
                name: name.to_owned(),
                fingerprint: fingerprint.to_owned(),
                code: code.to_owned(),
                read_only,
            },
        );
    }

    /// 建服最后一步：输入名称
    fn open_create_name_form(&mut self) {
        use super::form::Field;
        let fields = vec![Field::text(
            "name",
            pick(self.lang, "服务器名", "server name"),
            "",
        )];
        let title = self.create_modpack_title.as_deref().map_or(
            pick(self.lang, "新建服务器 · 命名", "Create server · Name"),
            |title| {
                pick(
                    self.lang,
                    format!("新建服务器 · {title}"),
                    format!("Create server · {title}"),
                )
            },
        );
        self.modal = Some(Modal::Form {
            form: Form::new(title, fields),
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
    #[allow(clippy::too_many_lines)] // 确认动作的集中分派表
    fn execute_pending(&mut self, pending: Pending) {
        match pending {
            Pending::Delete(snap) => {
                let Some(server) = self.view.current().map(|s| s.name.clone()) else {
                    self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
                    return;
                };
                self.set_toast(pick(
                    self.lang,
                    format!("删除快照 {snap}…"),
                    format!("deleting snapshot {snap}…"),
                ));
                self.source.backup_delete(&server, &snap);
            }
            Pending::Restore(snap) => {
                let Some(server) = self.view.current().map(|s| s.name.clone()) else {
                    self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
                    return;
                };
                self.set_toast(pick(
                    self.lang,
                    format!("恢复快照 {snap}…"),
                    format!("restoring snapshot {snap}…"),
                ));
                self.source.backup_restore(&server, &snap);
            }
            Pending::Prune => {
                let Some(server) = self.view.current().map(|s| s.name.clone()) else {
                    self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
                    return;
                };
                self.set_toast(pick(self.lang, "清理中…", "pruning…"));
                self.source.backup_prune(&server);
            }
            Pending::JavaUninstall(path) => {
                let result = self.source.java_uninstall(&path);
                self.finish_sync(result);
            }
            Pending::AcceptEula(name) => {
                self.handle_start(name, true);
            }
            Pending::RemoveServer { name, purge } => {
                match self.source.remove_server(&name, purge) {
                    Ok(msg) => {
                        self.set_toast(msg);
                        // 列表里已经少了一台，必须重读工作区而不是只刷新当前页
                        self.reload_workspace();
                        self.reload_console();
                        self.refresh_tab();
                    }
                    Err(err) => self.set_toast(err),
                }
            }
            Pending::ModFixApply(server) => {
                self.set_toast(pick(
                    self.lang,
                    format!("正在执行 {server} 的修复…"),
                    format!("applying fix for {server}…"),
                ));
                self.source.mod_fix_apply(&server);
            }
            Pending::ModRemove { server, file } => {
                let result = self.source.mod_remove(&server, &file);
                self.finish_mods(result);
            }
            Pending::ModUpdateApply(server) => {
                self.set_toast(pick(
                    self.lang,
                    format!("正在更新 {server} 的 Mod…"),
                    format!("updating mods of {server}…"),
                ));
                self.source.mod_update_apply(&server);
            }
            Pending::ServerInstall(server) => {
                self.set_toast(pick(
                    self.lang,
                    format!("正在安装 {server} 的核心…"),
                    format!("installing core of {server}…"),
                ));
                self.source.server_install(&server);
            }
            Pending::PluginRemove(id) => {
                let result = self.source.plugin_remove(&id);
                self.finish_sync(result);
            }
            Pending::PluginRevoke { id, cap } => {
                let result = self.source.plugin_revoke(&id, &cap);
                self.finish_sync(result);
            }
            Pending::PluginRollback(id) => {
                let result = self.source.plugin_rollback(&id);
                self.finish_sync(result);
            }
            Pending::PluginUpdate(id) => {
                self.set_toast(pick(
                    self.lang,
                    format!("正在更新插件 {id}…"),
                    format!("updating plugin {id}…"),
                ));
                self.source.plugin_update(&id);
            }
            Pending::PluginInstall(source) => {
                self.set_toast(pick(self.lang, "正在安装插件…", "installing plugin…"));
                self.source.plugin_install(&source);
            }
            Pending::PluginGrant { id, caps } => {
                let names: Vec<String> = caps.iter().map(|cap| cap.id.clone()).collect();
                let result = self.source.plugin_grant_all(&id, &names);
                self.finish_sync(result);
            }
            Pending::ConfigUnset(key) => {
                let result = self.source.config_unset(&key);
                self.finish_sync(result);
            }
            Pending::RemoteConnect {
                target,
                name,
                fingerprint,
                code,
                read_only,
            } => {
                self.set_toast(pick(
                    self.lang,
                    format!("正在配对 {name}…"),
                    format!("pairing {name}…"),
                ));
                self.source
                    .remote_enroll(&target, &name, &fingerprint, &code, read_only);
            }
        }
    }

    /// 同步动作结果 → 提示并刷新当前页
    fn finish_sync(&mut self, result: Result<String, String>) {
        match result {
            Ok(msg) => {
                self.set_toast(msg);
                self.refresh_tab();
            }
            Err(err) => self.set_toast(err),
        }
    }

    /// Mod 页同步动作结果 → 提示并重新拉取当前服务器的 Mod 列表
    fn finish_mods(&mut self, result: Result<String, String>) {
        match result {
            Ok(msg) => {
                self.set_toast(msg);
                self.refresh_tab();
                let server = self.view.current().map(|s| s.name.clone());
                self.source.request_mods(server.as_deref());
            }
            Err(err) => self.set_toast(err),
        }
    }

    /// 提交设置表单
    fn submit_settings(&mut self, pairs: &[(String, String)]) {
        let Some(name) = self.view.current().map(|s| s.name.clone()) else {
            return;
        };
        match self.source.apply_settings(&name, pairs) {
            Ok(msg) => {
                self.set_toast(msg);
                self.reload_workspace();
                self.refresh_tab();
            }
            Err(err) => self.set_toast(err),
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
        self.set_toast(pick(
            self.lang,
            format!("安装 Java {major}（{package}）…"),
            format!("installing Java {major} ({package})…"),
        ));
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
            self.set_toast(pick(
                self.lang,
                "服务器名不能为空",
                "server name cannot be empty",
            ));
            // 保留在命名步骤，方便直接补填
            self.open_create_name_form();
            return;
        }
        let Some(variant) = self.create_variant.clone() else {
            self.set_toast(pick(self.lang, "未选择变体", "no variant selected"));
            return;
        };
        let Some(version) = self.create_version.clone() else {
            self.set_toast(pick(self.lang, "未选择版本", "no version selected"));
            return;
        };
        let source = self.create_source.clone();
        let project = self.create_modpack_project.clone();
        let title = self
            .create_modpack_title
            .clone()
            .unwrap_or_else(|| variant.clone());
        self.reset_create_state();
        if let (Some(source), Some(project)) = (source, project) {
            self.set_toast(pick(
                self.lang,
                format!("正在创建 {name}（{title} {version}）…"),
                format!("creating {name} ({title} {version})…"),
            ));
            self.source
                .server_create_modpack(&name, &source, &project, &version);
        } else {
            self.set_toast(pick(
                self.lang,
                format!("正在创建 {name}（{variant} {version}）…"),
                format!("creating {name} ({variant} {version})…"),
            ));
            self.source.server_create(&name, &version, &variant);
        }
    }

    /// 提交远端连接表单：先探测，确认指纹后再配对
    fn submit_remote_connect(&mut self, pairs: &[(String, String)]) {
        let get = |key: &str| {
            pairs
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.trim().to_owned())
                .unwrap_or_default()
        };
        let target = get("target");
        let name = get("name");
        let code = get("code");
        let read_only = get("read_only").eq_ignore_ascii_case("true");
        if target.is_empty() {
            self.set_toast(pick(
                self.lang,
                "远端地址不能为空",
                "remote address cannot be empty",
            ));
            return;
        }
        if code.is_empty() {
            self.set_toast(pick(
                self.lang,
                "配对码不能为空",
                "pairing code cannot be empty",
            ));
            return;
        }
        self.set_toast(pick(
            self.lang,
            format!("正在探测 {target}…"),
            format!("probing {target}…"),
        ));
        self.source.remote_probe(&target, &name, &code, read_only);
    }

    /// 提交插件安装表单：先确认来源，再后台安装
    fn submit_plugin_install(&mut self, pairs: &[(String, String)]) {
        let source = pairs
            .iter()
            .find(|(k, _)| k == "source")
            .map(|(_, v)| v.trim().to_owned())
            .unwrap_or_default();
        if source.is_empty() {
            self.set_toast(pick(
                self.lang,
                "插件来源不能为空",
                "plugin source cannot be empty",
            ));
            return;
        }
        self.open_confirm(
            Confirm::new(
                pick(self.lang, "安装插件", "Install plugin"),
                pick(
                    self.lang,
                    format!("确认安装插件？\n来源：{source}"),
                    format!("install this plugin?\nsource: {source}"),
                ),
            ),
            Pending::PluginInstall(source),
        );
    }

    /// 刷新控制台历史（切换服务器 / 接真实数据时调用）
    ///
    /// 远程服务器在控制台未聚焦时只清空旧内容、不连接；聚焦后由
    /// [`Self::focus_console`] 触发加载。
    pub(crate) fn reload_console(&mut self) {
        self.console_scroll.go_bottom();
        self.console_loading = false;
        // 让数据源丢弃旧服务器的增量读取器，下次拉取重新定位
        self.source.reset_console_watch();
        let allowed = self
            .view
            .current()
            .is_some_and(|s| self.console_allowed(&s.origin));
        if allowed {
            self.console_server = self.view.current().map(|s| s.name.clone());
            self.console = self
                .view
                .current()
                .map(|s| self.source.console(&s.name))
                .unwrap_or_default();
        } else {
            self.console_server = None;
            self.console.clear();
        }
    }

    /// 执行 TUI 本地命令
    fn execute_local(&mut self, cmd: LocalCmd) {
        match cmd {
            LocalCmd::Theme(arg) => {
                if arg.is_empty() {
                    self.set_toast(pick(
                        self.lang,
                        format!("当前主题：{}", self.theme_name),
                        format!("current theme: {}", self.theme_name),
                    ));
                } else if arg == "next" {
                    self.cycle_theme();
                } else if self.set_theme(&arg) {
                    self.set_toast(pick(
                        self.lang,
                        format!("主题：{}", self.theme_name),
                        format!("theme: {}", self.theme_name),
                    ));
                } else {
                    self.set_toast(pick(
                        self.lang,
                        format!("未知主题：{arg}"),
                        format!("unknown theme: {arg}"),
                    ));
                }
            }
            LocalCmd::Echo(msg) => self.set_toast(msg),
            LocalCmd::Clear => {
                self.console.clear();
                self.set_toast(pick(
                    self.lang,
                    "已清空控制台显示",
                    "console display cleared",
                ));
            }
            LocalCmd::Reload => {
                self.reload_workspace();
                self.reload_console();
                self.refresh_tab();
                self.set_toast(pick(self.lang, "已刷新", "refreshed"));
            }
            LocalCmd::Sort(arg) => {
                if arg.is_empty() {
                    self.sort_next();
                } else if self.sort_by_key(&arg) {
                    self.set_toast(pick(
                        self.lang,
                        format!("排序：{arg}"),
                        format!("sort: {arg}"),
                    ));
                } else {
                    self.set_toast(pick(
                        self.lang,
                        format!("未知排序键：{arg}"),
                        format!("unknown sort key: {arg}"),
                    ));
                }
            }
            LocalCmd::Notice(arg) => self.configure_notice(&arg),
        }
    }

    /// 运行时调整角落通知组件配置（`:` 命令 / 常用自定义）
    ///
    /// 支持：`br|tr|bl|tl` 切角落、`width <n>` 设最大宽度、`border on|off`，
    /// 空参数显示当前配置。所有改动只影响下帧渲染，无需重连后端。
    fn configure_notice(&mut self, arg: &str) {
        use super::notice::Corner;
        let arg = arg.trim();
        let mut cfg = self.notice.config().clone();
        if arg.is_empty() {
            let corner = match cfg.corner {
                Corner::BottomRight => "right-bottom",
                Corner::TopRight => "right-top",
                Corner::BottomLeft => "left-bottom",
                Corner::TopLeft => "left-top",
            };
            self.set_toast(pick(
                self.lang,
                format!(
                    "通知角落：{corner} · 宽度 {} · 边框 {}",
                    cfg.max_width,
                    if cfg.border { "on" } else { "off" }
                ),
                format!(
                    "notice corner: {corner} · width {} · border {}",
                    cfg.max_width,
                    if cfg.border { "on" } else { "off" }
                ),
            ));
            return;
        }
        let mut parts = arg.split_whitespace();
        let head = parts.next().unwrap_or_default();
        let rest = parts.next();
        match (head, rest) {
            ("br", _) => cfg.corner = Corner::BottomRight,
            ("tr", _) => cfg.corner = Corner::TopRight,
            ("bl", _) => cfg.corner = Corner::BottomLeft,
            ("tl", _) => cfg.corner = Corner::TopLeft,
            ("width", Some(n)) => match n.parse::<u16>() {
                Ok(w) if w >= 16 => cfg.max_width = w,
                _ => {
                    self.set_toast(pick(
                        self.lang,
                        "宽度需为 ≥16 的整数",
                        "width must be an integer ≥16",
                    ));
                    return;
                }
            },
            ("border", Some("on")) => cfg.border = true,
            ("border", Some("off")) => cfg.border = false,
            _ => {
                self.set_toast(pick(
                    self.lang,
                    "用法：:notice br|tr|bl|tl | width <n> | border on|off",
                    "usage: :notice br|tr|bl|tl | width <n> | border on|off",
                ));
                return;
            }
        }
        self.notice.set_config(cfg);
        self.set_toast(pick(self.lang, "通知配置已更新", "notice config updated"));
    }

    /// 排序键循环
    const SORT_KEYS: &'static [&'static str] = &["name", "status", "origin"];

    fn cycle_theme(&mut self) {
        let next = Theme::next_name(self.theme_name);
        self.theme_name = next;
        self.theme = Theme::by_name(next).unwrap_or_default();
        self.set_toast(pick(
            self.lang,
            format!("主题：{next}"),
            format!("theme: {next}"),
        ));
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
        self.set_toast(pick(
            self.lang,
            format!("排序：{next}"),
            format!("sort: {next}"),
        ));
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

/// 为候选项生成唯一展示标签，并保证标签 → 项的回查不歧义
///
/// 选择器只回传标签；同名项目（不同 id）会让回查命中第一个。重名时追加 id
/// 后缀，使每个标签在本次列表内唯一。
fn label_choices(mut items: Vec<ChoiceItem>) -> (Vec<String>, Vec<ChoiceItem>) {
    let mut seen = std::collections::HashSet::new();
    for item in &mut items {
        if seen.insert(item.label.clone()) {
            continue;
        }
        let base = item.label.clone();
        let mut candidate = format!("{base} · {}", item.id);
        let mut n = 2;
        while !seen.insert(candidate.clone()) {
            candidate = format!("{base} · {} ({n})", item.id);
            n += 1;
        }
        item.label = candidate;
    }
    let labels = items.iter().map(|item| item.label.clone()).collect();
    (labels, items)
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
        assert!(
            a.console.iter().any(|line| line.text.contains("say hi")),
            "发送的命令应回显在控制台"
        );
    }

    #[test]
    fn opening_console_enters_insert_mode() {
        let mut a = app();
        a.apply(Action::OpenConsole);
        assert_eq!(a.pane, Pane::Console);
        assert_eq!(a.mode, Mode::Insert);
    }

    #[test]
    fn esc_steps_back_through_modes() {
        let mut a = app();
        a.apply(Action::FocusInput);
        a.handle_chord(chord(KeyCode::Esc));
        assert_eq!(a.mode, Mode::Normal);
        // 从控制台输入按 Esc 直接回到服务器列表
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
    fn toast_expires_after_ttl() {
        let mut a = app();
        a.execute_local(LocalCmd::Echo("hi".into()));
        // 未到期：保留
        a.expire_toast(std::time::Instant::now());
        assert_eq!(a.toast.as_deref(), Some("hi"));
        // 超过 TTL：清空
        a.expire_toast(std::time::Instant::now() + TOAST_TTL + std::time::Duration::from_millis(1));
        assert!(a.toast.is_none(), "提示应在 TTL 后自动消失");
    }

    #[test]
    fn set_toast_resets_deadline() {
        let mut a = app();
        a.set_toast("first");
        let first = a.toast_deadline.expect("deadline set");
        // 稍后再设一条，计时应重置（新的截止时间不早于旧值）
        a.set_toast("second");
        assert_eq!(a.toast.as_deref(), Some("second"));
        let second = a.toast_deadline.expect("deadline set");
        assert!(second >= first);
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
    fn server_remove_confirms_with_typed_name_then_unregisters() {
        let mut a = app();
        a.apply(Action::Run("server.remove"));
        // 先选处理方式：默认「仅注销」
        match &a.modal {
            Some(Modal::Picker { purpose, .. }) => {
                assert!(matches!(
                    purpose,
                    PickerPurpose::RemoveServer { name } if name == "survival"
                ));
            }
            _ => panic!("expected remove picker"),
        }
        a.handle_chord(chord(KeyCode::Enter));
        match &a.modal {
            Some(Modal::Confirm { dialog, .. }) => {
                assert_eq!(dialog.expect.as_deref(), Some("survival"));
            }
            _ => panic!("expected typed confirm"),
        }
        for c in "survival".chars() {
            a.handle_chord(chord(KeyCode::Char(c)));
        }
        a.handle_chord(chord(KeyCode::Enter));
        assert!(a.modal.is_none());
        assert!(a.toast.as_deref().unwrap_or_default().contains("已注销"));
    }

    #[test]
    fn server_remove_purge_selects_dangerous_branch() {
        let mut a = app();
        a.apply(Action::Run("server.remove"));
        a.handle_chord(chord(KeyCode::Down));
        a.handle_chord(chord(KeyCode::Enter));
        match &a.modal {
            Some(Modal::Confirm { pending, .. }) => {
                assert!(matches!(pending, Pending::RemoveServer { purge: true, .. }));
            }
            _ => panic!("expected typed confirm"),
        }
    }

    #[test]
    fn server_create_modpack_walks_project_and_version() {
        let mut a = app();
        a.apply(Action::Run("server.create"));
        for _ in 0..3 {
            a.handle_chord(chord(KeyCode::Down)); // vanilla → modrinth
        }
        a.handle_chord(chord(KeyCode::Enter));
        assert_eq!(a.create_source.as_deref(), Some("modrinth"));
        match &a.modal {
            Some(Modal::Picker { picker, purpose }) => {
                assert!(matches!(purpose, PickerPurpose::CreateModpackProject));
                assert!(picker.loading);
                assert!(picker.search_on_enter);
            }
            _ => panic!("expected modpack project picker"),
        }
        a.on_modpacks(
            "modrinth",
            None,
            vec![ChoiceItem {
                id: "abc".to_owned(),
                label: "Fabulously Optimized".to_owned(),
            }],
            None,
        );
        a.handle_chord(chord(KeyCode::Enter));
        assert_eq!(a.create_modpack_project.as_deref(), Some("abc"));
        match &a.modal {
            Some(Modal::Picker { picker, purpose }) => {
                assert!(matches!(purpose, PickerPurpose::CreateModpackVersion));
                assert!(picker.loading);
                assert!(!picker.search_on_enter);
            }
            _ => panic!("expected modpack version picker"),
        }
        a.on_modpack_versions(
            "modrinth",
            "abc",
            vec![ChoiceItem {
                id: "v1".to_owned(),
                label: "1.0.0 · release · 服务端".to_owned(),
            }],
            None,
        );
        a.handle_chord(chord(KeyCode::Enter));
        assert!(matches!(
            a.modal,
            Some(Modal::Form {
                purpose: FormPurpose::ServerCreate,
                ..
            })
        ));
        for c in "pack1".chars() {
            a.handle_chord(chord(KeyCode::Char(c)));
        }
        a.handle_chord(chord(KeyCode::Enter));
        assert!(a.modal.is_none());
        let toast = a.toast.as_deref().unwrap_or_default();
        assert!(toast.contains("正在创建"));
        assert!(toast.contains("Fabulously Optimized"));
    }

    #[test]
    fn modpack_project_enter_with_filter_searches() {
        let mut a = app();
        a.apply(Action::Run("server.create"));
        for _ in 0..3 {
            a.handle_chord(chord(KeyCode::Down));
        }
        a.handle_chord(chord(KeyCode::Enter));
        a.on_modpacks(
            "modrinth",
            None,
            vec![ChoiceItem {
                id: "abc".to_owned(),
                label: "Alpha".to_owned(),
            }],
            None,
        );
        for c in "opt".chars() {
            a.handle_chord(chord(KeyCode::Char(c)));
        }
        a.handle_chord(chord(KeyCode::Enter));
        match &a.modal {
            Some(Modal::Picker { picker, purpose }) => {
                assert!(matches!(purpose, PickerPurpose::CreateModpackProject));
                assert!(picker.loading, "回车应发起远端搜索");
                assert_eq!(picker.title, "搜索「opt」整合包");
            }
            _ => panic!("expected modpack project picker"),
        }
    }

    #[test]
    fn duplicate_choice_labels_are_disambiguated() {
        let items = vec![
            ChoiceItem {
                id: "1".to_owned(),
                label: "Same".to_owned(),
            },
            ChoiceItem {
                id: "2".to_owned(),
                label: "Same".to_owned(),
            },
        ];
        let (labels, items) = label_choices(items);
        assert_eq!(labels, vec!["Same".to_owned(), "Same · 2".to_owned()]);
        assert_eq!(items[1].id, "2");
    }

    #[test]
    fn server_remove_reloads_workspace() {
        struct RemoveSource {
            removed: std::cell::RefCell<Option<String>>,
        }
        impl DataSource for RemoveSource {
            fn workspace(&self) -> WorkspaceView {
                let mut view = WorkspaceView::sample();
                if let Some(name) = self.removed.borrow().as_deref() {
                    view.servers.retain(|s| s.name != name);
                }
                view
            }
            fn console(&self, _s: &str) -> Vec<ConsoleLine> {
                Vec::new()
            }
            fn tab_rows(&self, _t: Tab, _s: Option<&str>) -> Vec<RowItem> {
                Vec::new()
            }
            fn remove_server(&self, name: &str, _purge: bool) -> Result<String, String> {
                *self.removed.borrow_mut() = Some(name.to_owned());
                Ok(format!("已注销 {name}"))
            }
        }
        let mut a = App::new(Box::new(RemoveSource {
            removed: std::cell::RefCell::new(None),
        }));
        a.apply(Action::Run("server.remove"));
        a.handle_chord(chord(KeyCode::Enter));
        for c in "survival".chars() {
            a.handle_chord(chord(KeyCode::Char(c)));
        }
        a.handle_chord(chord(KeyCode::Enter));
        assert!(a.view.servers.iter().all(|s| s.name != "survival"));
    }

    #[test]
    fn remote_connect_probes_then_confirms_fingerprint() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut a = App::with_channel(Box::new(SampleSource::new()), rx, Lang::Zh);
        let pairs = vec![
            ("target".to_owned(), "127.0.0.1".to_owned()),
            ("name".to_owned(), String::new()),
            ("code".to_owned(), "1234-5678".to_owned()),
            ("read_only".to_owned(), "false".to_owned()),
        ];
        a.submit_remote_connect(&pairs);
        assert!(a.toast.as_deref().unwrap_or_default().contains("正在探测"));
        tx.send(Msg::RemoteProbed {
            target: "127.0.0.1:7681".to_owned(),
            name: "r1".to_owned(),
            code: "1234-5678".to_owned(),
            read_only: false,
            fingerprint: "ab:cd".to_owned(),
            server_name: "peer".to_owned(),
            agent_version: "0.1.0".to_owned(),
            error: None,
        })
        .expect("send");
        a.tick();
        match &a.modal {
            Some(Modal::Confirm { pending, .. }) => {
                assert!(matches!(pending, Pending::RemoteConnect { name, .. } if name == "r1"));
            }
            _ => panic!("expected fingerprint confirm"),
        }
        a.handle_chord(chord(KeyCode::Char('y')));
        assert!(a.modal.is_none());
        assert!(a.toast.as_deref().unwrap_or_default().contains("正在配对"));
    }

    #[test]
    fn remote_connect_requires_target_and_code() {
        let mut a = app();
        a.submit_remote_connect(&[
            ("target".to_owned(), String::new()),
            ("code".to_owned(), "1234".to_owned()),
        ]);
        assert_eq!(a.toast.as_deref(), Some("远端地址不能为空"));
        a.submit_remote_connect(&[
            ("target".to_owned(), "127.0.0.1".to_owned()),
            ("code".to_owned(), String::new()),
        ]);
        assert_eq!(a.toast.as_deref(), Some("配对码不能为空"));
    }

    #[test]
    fn plugin_install_grants_pending_capabilities() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut a = App::with_channel(Box::new(SampleSource::new()), rx, Lang::Zh);
        a.submit_plugin_install(&[("source".to_owned(), "github.com/o/r".to_owned())]);
        match &a.modal {
            Some(Modal::Confirm { pending, .. }) => {
                assert!(matches!(pending, Pending::PluginInstall(_)));
            }
            _ => panic!("expected install confirm"),
        }
        a.handle_chord(chord(KeyCode::Char('y')));
        assert!(a.modal.is_none());
        assert!(
            a.toast
                .as_deref()
                .unwrap_or_default()
                .contains("正在安装插件")
        );
        tx.send(Msg::PluginInstalled {
            id: "demo".to_owned(),
            version: "1.0.0".to_owned(),
            pending: vec![ChoiceItem {
                id: "files:write".to_owned(),
                label: "files:write（写入服务器文件）".to_owned(),
            }],
            verb: PluginVerb::Install,
            setup: false,
            error: None,
        })
        .expect("send");
        a.tick();
        match &a.modal {
            Some(Modal::Confirm { pending, .. }) => {
                assert!(matches!(pending, Pending::PluginGrant { id, .. } if id == "demo"));
            }
            _ => panic!("expected grant confirm"),
        }
        a.handle_chord(chord(KeyCode::Char('y')));
        assert!(a.modal.is_none());
        assert!(a.toast.as_deref().unwrap_or_default().contains("已授权"));
    }

    #[test]
    fn plugin_rollback_requires_plugin_tab_then_confirms() {
        let mut a = app();
        a.apply(Action::Run("plugin.rollback"));
        assert!(a.toast.as_deref().unwrap_or_default().contains("插件"));
        a.apply(Action::Tab(6));
        assert_eq!(a.tab, Tab::Plugins);
        a.apply(Action::Run("plugin.rollback"));
        assert!(matches!(a.modal, Some(Modal::Confirm { .. })));
        a.handle_chord(chord(KeyCode::Char('y')));
        assert!(a.modal.is_none());
        assert!(
            a.toast
                .as_deref()
                .unwrap_or_default()
                .contains("已回滚插件")
        );
    }

    #[test]
    fn mod_fix_plans_then_confirms_and_applies() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut a = App::with_channel(Box::new(SampleSource::new()), rx, Lang::Zh);
        a.apply(Action::Run("server.mod.fix"));
        match &a.modal {
            Some(Modal::Picker { purpose, .. }) => {
                assert!(matches!(
                    purpose,
                    PickerPurpose::ModFix { server } if server == "survival"
                ));
            }
            _ => panic!("expected fix source picker"),
        }
        a.handle_chord(chord(KeyCode::Enter));
        assert!(a.modal.is_none());
        assert!(a.toast.as_deref().unwrap_or_default().contains("正在分析"));
        tx.send(Msg::ModFixPlanned {
            server: "survival".to_owned(),
            summary: "补装 1 项：foo".to_owned(),
            error: None,
        })
        .expect("send");
        a.tick();
        match &a.modal {
            Some(Modal::Confirm { pending, .. }) => {
                assert!(matches!(pending, Pending::ModFixApply(server) if server == "survival"));
            }
            _ => panic!("expected fix confirm"),
        }
        a.handle_chord(chord(KeyCode::Char('y')));
        assert!(a.modal.is_none());
        assert!(
            a.toast
                .as_deref()
                .unwrap_or_default()
                .contains("正在执行 survival 的修复")
        );
    }

    #[test]
    fn server_version_and_install_and_console_actions() {
        let mut a = app();
        a.apply(Action::Run("server.version"));
        assert!(
            a.toast
                .as_deref()
                .unwrap_or_default()
                .contains("survival：vanilla 1.20.1")
        );
        a.apply(Action::Run("server.install"));
        assert!(matches!(a.modal, Some(Modal::Confirm { .. })));
        a.handle_chord(chord(KeyCode::Char('y')));
        assert!(
            a.toast
                .as_deref()
                .unwrap_or_default()
                .contains("正在安装 survival 的核心")
        );
        a.apply(Action::Run("server.logs"));
        assert_eq!(a.pane, Pane::Console);
        a.apply(Action::Run("server.send"));
        assert_eq!(a.mode, Mode::Insert);
        assert_eq!(a.pane, Pane::Console);
        assert!(a.input.is_empty());
    }

    #[test]
    fn mod_disable_and_remove_use_selected_row() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut a = App::with_channel(Box::new(SampleSource::new()), rx, Lang::Zh);
        a.apply(Action::Run("server.mod.disable"));
        assert!(
            a.toast
                .as_deref()
                .unwrap_or_default()
                .contains("请先在「Mod」页选择文件")
        );
        a.apply(Action::Tab(3));
        tx.send(Msg::Rows {
            tab: Tab::Mods,
            rows: vec![RowItem {
                title: "foo.jar".to_owned(),
                detail: String::new(),
                id: Some("foo.jar".to_owned()),
            }],
        })
        .expect("send");
        a.tick();
        a.apply(Action::Run("server.mod.disable"));
        assert!(
            a.toast
                .as_deref()
                .unwrap_or_default()
                .contains("已停用 foo.jar")
        );
        tx.send(Msg::Rows {
            tab: Tab::Mods,
            rows: vec![RowItem {
                title: "foo.jar".to_owned(),
                detail: String::new(),
                id: Some("foo.jar".to_owned()),
            }],
        })
        .expect("send");
        a.tick();
        a.apply(Action::Run("server.mod.remove"));
        assert!(matches!(a.modal, Some(Modal::Confirm { .. })));
        a.handle_chord(chord(KeyCode::Char('y')));
        assert!(
            a.toast
                .as_deref()
                .unwrap_or_default()
                .contains("已移除 foo.jar")
        );
    }

    #[test]
    fn mod_update_plans_then_confirms_and_applies() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut a = App::with_channel(Box::new(SampleSource::new()), rx, Lang::Zh);
        a.apply(Action::Run("server.mod.update"));
        assert!(
            a.toast
                .as_deref()
                .unwrap_or_default()
                .contains("正在检查 survival 的 Mod 更新")
        );
        tx.send(Msg::ModUpdatePlanned {
            server: "survival".to_owned(),
            summary: "更新 1 项：foo.jar（1.0 → 2.0）".to_owned(),
            error: None,
        })
        .expect("send");
        a.tick();
        assert!(matches!(a.modal, Some(Modal::Confirm { .. })));
        a.handle_chord(chord(KeyCode::Char('y')));
        assert!(a.modal.is_none());
        assert!(
            a.toast
                .as_deref()
                .unwrap_or_default()
                .contains("正在更新 survival 的 Mod")
        );
    }

    #[test]
    fn plugin_grant_revoke_and_remove_flow() {
        let mut a = app();
        a.apply(Action::Tab(6));
        a.apply(Action::Run("plugin.grant"));
        match &a.modal {
            Some(Modal::Picker { purpose, .. }) => {
                assert!(matches!(purpose, PickerPurpose::PluginGrant { .. }));
            }
            _ => panic!("expected grant picker"),
        }
        a.handle_chord(chord(KeyCode::Enter));
        assert!(matches!(a.modal, Some(Modal::Confirm { .. })));
        a.handle_chord(chord(KeyCode::Char('y')));
        assert!(
            a.toast
                .as_deref()
                .unwrap_or_default()
                .contains("已授权插件")
        );
        a.apply(Action::Run("plugin.revoke"));
        a.handle_chord(chord(KeyCode::Enter));
        a.handle_chord(chord(KeyCode::Char('y')));
        assert!(
            a.toast
                .as_deref()
                .unwrap_or_default()
                .contains("已撤销插件")
        );
        a.apply(Action::Run("plugin.remove"));
        match &a.modal {
            Some(Modal::Confirm { dialog, .. }) => {
                assert!(dialog.expect.is_some());
            }
            _ => panic!("expected typed remove confirm"),
        }
        for c in "插件".chars() {
            a.handle_chord(chord(KeyCode::Char(c)));
        }
        a.handle_chord(chord(KeyCode::Enter));
        assert!(a.modal.is_none());
        assert!(
            a.toast
                .as_deref()
                .unwrap_or_default()
                .contains("已卸载插件")
        );
    }

    #[test]
    fn config_show_switches_to_config_tab() {
        let mut a = app();
        a.apply(Action::Run("config.show"));
        assert_eq!(a.tab, Tab::Config);
        assert!(a.toast.is_some());
    }

    #[test]
    fn server_set_and_link_actions() {
        let mut a = app();
        a.apply(Action::Run("server.set"));
        assert_eq!(a.toast.as_deref(), Some("当前数据源不支持设置"));
        a.apply(Action::Run("server.link"));
        assert!(matches!(
            a.modal,
            Some(Modal::Form {
                purpose: FormPurpose::ServerLink,
                ..
            })
        ));
        a.submit_server_link(&[
            ("path".to_owned(), "/tmp/foo".to_owned()),
            ("name".to_owned(), "foo".to_owned()),
        ]);
        assert!(
            a.toast
                .as_deref()
                .unwrap_or_default()
                .contains("已链接 foo")
        );
    }

    #[test]
    fn config_set_and_unset_flow() {
        let mut a = app();
        a.apply(Action::Run("config.set"));
        match &a.modal {
            Some(Modal::Picker { purpose, .. }) => {
                assert!(matches!(purpose, PickerPurpose::ConfigKey { unset: false }));
            }
            _ => panic!("expected config key picker"),
        }
        a.handle_chord(chord(KeyCode::Enter));
        assert!(matches!(
            a.modal,
            Some(Modal::Form {
                purpose: FormPurpose::ConfigSet { .. },
                ..
            })
        ));
        a.handle_chord(chord(KeyCode::Enter));
        assert!(
            a.toast
                .as_deref()
                .unwrap_or_default()
                .contains("已设置 download-concurrency = 24")
        );
        a.apply(Action::Run("config.unset"));
        a.handle_chord(chord(KeyCode::Enter));
        assert!(matches!(a.modal, Some(Modal::Confirm { .. })));
        a.handle_chord(chord(KeyCode::Char('y')));
        assert!(
            a.toast
                .as_deref()
                .unwrap_or_default()
                .contains("已重置 download-concurrency")
        );
    }

    #[test]
    fn workspace_picker_switches_current() {
        let mut a = app();
        a.apply(Action::Run("workspace.list"));
        match &a.modal {
            Some(Modal::Picker { purpose, .. }) => {
                assert!(matches!(purpose, PickerPurpose::WorkspaceUse));
            }
            _ => panic!("expected workspace picker"),
        }
        a.handle_chord(chord(KeyCode::Enter));
        assert!(
            a.toast
                .as_deref()
                .unwrap_or_default()
                .contains("当前工作区已切换为 main")
        );
    }

    #[test]
    fn plugin_verify_and_remote_ping_actions() {
        let mut a = app();
        a.apply(Action::Tab(6));
        a.apply(Action::Run("plugin.verify"));
        assert!(
            a.toast
                .as_deref()
                .unwrap_or_default()
                .contains("正在校验插件")
        );
        a.apply(Action::Tab(5));
        a.apply(Action::Run("remote.ping"));
        assert!(a.toast.as_deref().unwrap_or_default().contains("正在 ping"));
    }

    #[test]
    fn server_props_opens_scrollable_info_modal() {
        let mut a = app();
        a.apply(Action::Run("server.props"));
        match &a.modal {
            Some(Modal::Info {
                title,
                body,
                scroll,
            }) => {
                assert!(title.contains("server.properties"));
                assert!(body.contains("server-name=survival"));
                assert_eq!(*scroll, 0);
            }
            _ => panic!("expected info modal"),
        }
        a.handle_chord(chord(KeyCode::Char('j')));
        match &a.modal {
            Some(Modal::Info { scroll, .. }) => assert_eq!(*scroll, 1),
            _ => panic!("expected info modal after scroll"),
        }
        a.handle_chord(chord(KeyCode::Char('q')));
        assert!(a.modal.is_none());
    }

    #[test]
    fn workspace_init_and_doctor_actions() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut a = App::with_channel(Box::new(SampleSource::new()), rx, Lang::Zh);
        a.apply(Action::Run("workspace.init"));
        assert!(matches!(
            a.modal,
            Some(Modal::Form {
                purpose: FormPurpose::WorkspaceInit,
                ..
            })
        ));
        a.submit_workspace_init(&[
            ("name".to_owned(), "ws2".to_owned()),
            ("dir".to_owned(), String::new()),
        ]);
        assert!(
            a.toast
                .as_deref()
                .unwrap_or_default()
                .contains("已创建并注册工作区 ws2")
        );
        a.apply(Action::Run("workspace.doctor"));
        assert!(a.toast.as_deref().unwrap_or_default().contains("正在体检"));
        tx.send(Msg::Info {
            title: "工作区体检".to_owned(),
            body: "检查通过".to_owned(),
            error: None,
        })
        .expect("send");
        a.tick();
        assert!(matches!(a.modal, Some(Modal::Info { .. })));
        a.handle_chord(chord(KeyCode::Esc));
        assert!(a.modal.is_none());
    }

    #[test]
    fn plugin_logs_and_remote_reconnect_actions() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut a = App::with_channel(Box::new(SampleSource::new()), rx, Lang::Zh);
        a.apply(Action::Tab(6));
        a.apply(Action::Run("plugin.logs"));
        assert!(
            a.toast
                .as_deref()
                .unwrap_or_default()
                .contains("正在读取插件")
        );
        tx.send(Msg::Info {
            title: "插件日志 · 插件".to_owned(),
            body: "line1".to_owned(),
            error: None,
        })
        .expect("send");
        a.tick();
        assert!(matches!(a.modal, Some(Modal::Info { .. })));
        a.handle_chord(chord(KeyCode::Esc));
        a.apply(Action::Tab(5));
        a.apply(Action::Run("remote.reconnect"));
        assert!(a.toast.as_deref().unwrap_or_default().contains("正在重连"));
    }

    #[test]
    fn console_refresh_message_updates_current_server_only() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut a = App::with_channel(Box::new(SampleSource::new()), rx, Lang::Zh);
        tx.send(Msg::Console {
            server: "survival".to_owned(),
            lines: Some(vec![ConsoleLine {
                time: String::new(),
                level: LogLevel::Info,
                text: "fresh line".to_owned(),
            }]),
        })
        .expect("send");
        a.tick();
        assert!(a.console.iter().any(|line| line.text == "fresh line"));
        // 切换到另一台后，旧服务器的回填不能覆盖当前控制台
        a.apply(Action::MoveDown);
        tx.send(Msg::Console {
            server: "survival".to_owned(),
            lines: Some(vec![ConsoleLine {
                time: String::new(),
                level: LogLevel::Info,
                text: "stale line".to_owned(),
            }]),
        })
        .expect("send");
        a.tick();
        assert!(a.console.iter().all(|line| line.text != "stale line"));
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
        // 启动返回只代表进程拉起：此刻应提示「正在启动」，而非「已启动」
        assert!(a.toast.as_deref().unwrap_or_default().contains("正在启动"));
        assert!(
            a.pending_start.contains_key("survival"),
            "应进入等待就绪状态"
        );
    }

    /// 状态刷新看到到 Running 后才报「已启动」，并清理等待状态
    #[test]
    fn start_reports_success_only_when_running() {
        use crate::tui::theme::StatusKind;
        struct ProgressSource {
            status: std::cell::Cell<StatusKind>,
        }
        impl DataSource for ProgressSource {
            fn workspace(&self) -> WorkspaceView {
                WorkspaceView::sample()
            }
            fn console(&self, _s: &str) -> Vec<ConsoleLine> {
                Vec::new()
            }
            fn tab_rows(&self, _t: Tab, _s: Option<&str>) -> Vec<RowItem> {
                Vec::new()
            }
            fn start_server(&self, name: &str, _accept: bool) -> StartResult {
                StartResult::Ok(format!("已启动 {name}"))
            }
            fn refresh_statuses(&self, view: &mut WorkspaceView) {
                for s in &mut view.servers {
                    if s.name == "survival" {
                        s.status = self.status.get();
                    }
                }
            }
        }
        let mut a = App::new(Box::new(ProgressSource {
            status: std::cell::Cell::new(StatusKind::Starting),
        }));
        a.apply(Action::Run("server.start"));
        assert!(a.pending_start.contains_key("survival"));
        a.refresh_statuses();
        // 仍在 Starting：不能报成功
        assert!(a.pending_start.contains_key("survival"), "未就绪前保持等待");
        // 状态到 Running：报成功并移除等待
        let src = ProgressSource {
            status: std::cell::Cell::new(StatusKind::Running),
        };
        let mut a = App::new(Box::new(src));
        a.apply(Action::Run("server.start"));
        a.refresh_statuses();
        assert!(a.pending_start.is_empty(), "已就绪后清空等待");
        assert_eq!(a.toast.as_deref(), Some("已启动 survival"));
    }

    #[test]
    fn async_lifecycle_stop_during_start_does_not_block_or_report_failure() {
        use crate::tui::theme::StatusKind;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Arc, Mutex};

        struct AsyncSource {
            started: Arc<Mutex<Vec<(String, bool)>>>,
            stopped: Arc<Mutex<Vec<String>>>,
            sync_started: Arc<AtomicUsize>,
        }
        impl DataSource for AsyncSource {
            fn workspace(&self) -> WorkspaceView {
                WorkspaceView::sample()
            }
            fn console(&self, _s: &str) -> Vec<ConsoleLine> {
                Vec::new()
            }
            fn tab_rows(&self, _t: Tab, _s: Option<&str>) -> Vec<RowItem> {
                Vec::new()
            }
            fn start_server(&self, _name: &str, _accept: bool) -> StartResult {
                self.sync_started.fetch_add(1, Ordering::SeqCst);
                StartResult::Ok(String::new())
            }
            fn request_start(&self, name: &str, accept: bool) -> bool {
                self.started.lock().unwrap().push((name.to_owned(), accept));
                true
            }
            fn request_stop(&self, name: &str) -> bool {
                self.stopped.lock().unwrap().push(name.to_owned());
                true
            }
        }

        let started = Arc::new(Mutex::new(Vec::new()));
        let stopped = Arc::new(Mutex::new(Vec::new()));
        let sync_started = Arc::new(AtomicUsize::new(0));
        let (tx, rx) = std::sync::mpsc::channel();
        let mut a = App::with_channel(
            Box::new(AsyncSource {
                started: Arc::clone(&started),
                stopped: Arc::clone(&stopped),
                sync_started: Arc::clone(&sync_started),
            }),
            rx,
            Lang::Zh,
        );

        a.apply(Action::Run("server.start"));
        assert_eq!(sync_started.load(Ordering::SeqCst), 0, "应走异步启动");
        assert_eq!(
            started.lock().unwrap().as_slice(),
            [("survival".into(), false)]
        );
        assert!(
            a.toast
                .as_deref()
                .is_some_and(|toast| toast.contains("正在启动")),
            "启动请求应立即给出提示"
        );

        tx.send(Msg::StartDone {
            name: "survival".to_owned(),
            restarting: false,
            result: StartResult::Ok("已启动 survival".to_owned()),
        })
        .expect("send");
        a.tick();
        assert!(a.pending_start.contains_key("survival"));

        // 启动过程中请求停止：不阻塞，并登记待停止
        a.apply(Action::Run("server.stop"));
        assert_eq!(stopped.lock().unwrap().as_slice(), ["survival"]);
        assert!(a.pending_stop.contains("survival"));

        // 停止途中状态落到 Stopped：不能误报成启动失败
        tx.send(Msg::Statuses(vec![StatusUpdate {
            name: "survival".to_owned(),
            status: StatusKind::Stopped,
            uptime: String::new(),
        }]))
        .expect("send");
        a.tick();
        assert!(a.pending_start.contains_key("survival"));
        assert!(
            a.toast
                .as_deref()
                .is_none_or(|toast| !toast.contains("启动失败"))
        );

        tx.send(Msg::StopDone {
            name: "survival".to_owned(),
            result: Ok("已停止 survival".to_owned()),
        })
        .expect("send");
        a.tick();
        assert!(!a.pending_start.contains_key("survival"));
        assert!(!a.pending_stop.contains("survival"));
        assert_eq!(a.toast.as_deref(), Some("已停止 survival"));
    }

    #[test]
    fn async_start_eula_prompt_retries_with_accept() {
        use std::sync::{Arc, Mutex};

        struct EulaSource {
            accepted: Arc<Mutex<Vec<bool>>>,
        }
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
            fn request_start(&self, _name: &str, accept: bool) -> bool {
                self.accepted.lock().unwrap().push(accept);
                true
            }
        }

        let accepted = Arc::new(Mutex::new(Vec::new()));
        let (tx, rx) = std::sync::mpsc::channel();
        let mut a = App::with_channel(
            Box::new(EulaSource {
                accepted: Arc::clone(&accepted),
            }),
            rx,
            Lang::Zh,
        );
        a.apply(Action::Run("server.start"));
        tx.send(Msg::StartDone {
            name: "survival".to_owned(),
            restarting: false,
            result: StartResult::EulaRequired,
        })
        .expect("send");
        a.tick();
        assert!(matches!(a.modal, Some(Modal::Confirm { .. })));
        a.handle_chord(chord(KeyCode::Char('y')));
        assert!(a.modal.is_none());
        assert_eq!(accepted.lock().unwrap().as_slice(), [false, true]);
    }

    #[test]
    fn notice_messages_drive_notice_board() {
        use crate::tui::notice::{Level, Notice};

        let mut a = app();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut a2 = App::with_channel(Box::new(SampleSource::new()), rx, Lang::Zh);
        // 两条同优先级进行中任务：FIFO，队首先展示
        tx.send(Msg::Notice(
            Notice::progress("create:survival", "survival", "下载中…").with_bytes(10, Some(100)),
        ))
        .unwrap();
        tx.send(Msg::Notice(Notice::progress(
            "java:install",
            "Java 21",
            "探测源…",
        )))
        .unwrap();
        a2.tick();
        assert_eq!(
            a2.notice.active().map(|n| n.key.as_str()),
            Some("create:survival"),
            "队首任务优先展示"
        );
        assert_eq!(a2.notice.queued(), 1);
        // 瞬时提示抢占进行中任务
        tx.send(Msg::Notice(Notice::message(
            "hint",
            "已删除快照",
            "",
            Level::Success,
            true,
        )))
        .unwrap();
        a2.tick();
        assert_eq!(a2.notice.active().map(|n| n.key.as_str()), Some("hint"));
        // 结束任务：转为终态消息（保留展示）
        tx.send(Msg::NoticeFinish {
            key: "create:survival".into(),
            title: "survival".into(),
            level: Level::Success,
            detail: String::new(),
        })
        .unwrap();
        a2.tick();
        // 原 app 也能直接登记
        a.notice.upsert(Notice::progress("server:x", "x", "步骤"));
        assert!(a.notice.is_busy());
    }

    fn mouse(kind: crossterm::event::MouseEventKind) -> crossterm::event::MouseEvent {
        crossterm::event::MouseEvent {
            kind,
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        }
    }

    #[test]
    fn wheel_scrolls_console_when_console_focused() {
        use crossterm::event::MouseEventKind;
        let mut a = app();
        a.pane = Pane::Console;
        a.handle_mouse(mouse(MouseEventKind::ScrollUp));
        assert_eq!(a.console_scroll.from_bottom, 3, "滚轮向上应查看更早的行");
        a.handle_mouse(mouse(MouseEventKind::ScrollDown));
        assert_eq!(a.console_scroll.from_bottom, 0, "滚轮向下回到底部");
    }

    #[test]
    fn wheel_ignored_when_list_focused() {
        use crossterm::event::MouseEventKind;
        let mut a = app();
        // 默认聚焦列表：滚轮不应动任何滚动状态
        a.handle_mouse(mouse(MouseEventKind::ScrollUp));
        assert_eq!(a.console_scroll.from_bottom, 0);
    }

    #[test]
    fn wheel_scrolls_info_modal_body() {
        use crossterm::event::MouseEventKind;
        let mut a = app();
        a.modal = Some(Modal::Info {
            title: "t".into(),
            body: "b".into(),
            scroll: 0,
        });
        a.handle_mouse(mouse(MouseEventKind::ScrollDown));
        // 向下滚应保持 0（不越界）
        match &a.modal {
            Some(Modal::Info { scroll, .. }) => assert_eq!(*scroll, 0),
            _ => panic!("expected info modal"),
        }
        a.handle_mouse(mouse(MouseEventKind::ScrollUp));
        match &a.modal {
            Some(Modal::Info { scroll, .. }) => assert_eq!(*scroll, 3),
            _ => panic!("expected info modal"),
        }
    }

    #[test]
    fn console_append_follows_bottom_when_at_bottom() {
        use crate::tui::model::ConsoleLine;
        let (tx, rx) = std::sync::mpsc::channel();
        let mut a = App::with_channel(Box::new(SampleSource::new()), rx, Lang::Zh);
        let before = a.console.len();
        let server = a.view.current().unwrap().name.clone();
        tx.send(Msg::ConsoleAppend {
            server,
            lines: vec![ConsoleLine {
                time: String::new(),
                level: LogLevel::Info,
                text: "new line".into(),
            }],
        })
        .unwrap();
        a.tick();
        assert_eq!(a.console.len(), before + 1);
        assert_eq!(a.console.last().unwrap().text, "new line");
        assert_eq!(a.console_scroll.from_bottom, 0, "贴底时跟随最新");
    }

    #[test]
    fn console_append_compensates_scroll_when_reading_history() {
        use crate::tui::model::ConsoleLine;
        let (tx, rx) = std::sync::mpsc::channel();
        let mut a = App::with_channel(Box::new(SampleSource::new()), rx, Lang::Zh);
        a.console_scroll.scroll_up(5);
        let server = a.view.current().unwrap().name.clone();
        tx.send(Msg::ConsoleAppend {
            server,
            lines: vec![
                ConsoleLine {
                    time: String::new(),
                    level: LogLevel::Info,
                    text: "a".into(),
                },
                ConsoleLine {
                    time: String::new(),
                    level: LogLevel::Info,
                    text: "b".into(),
                },
            ],
        })
        .unwrap();
        a.tick();
        // 追加 2 行、原偏移 5 → 补偿到 7，保持正在看的历史窗口不动
        assert_eq!(a.console_scroll.from_bottom, 7);
    }

    #[test]
    fn console_input_arrow_keys_edit_in_middle() {
        let mut a = app();
        a.apply(Action::FocusInput);
        for c in "hello".chars() {
            a.handle_chord(chord(KeyCode::Char(c)));
        }
        // 光标左移两次到 l 与 l 之间，再插入 X
        a.handle_chord(chord(KeyCode::Left));
        a.handle_chord(chord(KeyCode::Left));
        a.handle_chord(chord(KeyCode::Char('X')));
        assert_eq!(a.input.text(), "helXlo");
        // Delete 删除光标处字符
        a.handle_chord(chord(KeyCode::Delete));
        assert_eq!(a.input.text(), "helXo");
        // Home / End 移动光标
        a.handle_chord(chord(KeyCode::Home));
        a.handle_chord(chord(KeyCode::Char('>')));
        a.handle_chord(chord(KeyCode::End));
        a.handle_chord(chord(KeyCode::Char('<')));
        assert_eq!(a.input.text(), ">helXo<");
    }

    #[test]
    fn console_history_navigates_with_up_down() {
        let mut a = app();
        a.apply(Action::FocusInput);
        for c in "say hi".chars() {
            a.handle_chord(chord(KeyCode::Char(c)));
        }
        a.handle_chord(chord(KeyCode::Enter));
        for c in "list".chars() {
            a.handle_chord(chord(KeyCode::Char(c)));
        }
        a.handle_chord(chord(KeyCode::Enter));
        // 上一条是 list
        a.handle_chord(chord(KeyCode::Up));
        assert_eq!(a.input.text(), "list");
        // 再上一条是 say hi
        a.handle_chord(chord(KeyCode::Up));
        assert_eq!(a.input.text(), "say hi");
        // 向下回到 list，再向下回到空白
        a.handle_chord(chord(KeyCode::Down));
        assert_eq!(a.input.text(), "list");
        a.handle_chord(chord(KeyCode::Down));
        assert!(a.input.is_empty());
    }

    #[test]
    fn command_input_supports_cursor_movement() {
        let mut a = app();
        a.apply(Action::EnterCommand);
        for c in "abc".chars() {
            a.handle_chord(chord(KeyCode::Char(c)));
        }
        a.handle_chord(chord(KeyCode::Left));
        a.handle_chord(chord(KeyCode::Char('X')));
        assert_eq!(a.command_line.text(), "abXc");
    }

    /// 后台状态回填：更新视图、清除在途标记，并推进「启动等待」
    #[test]
    fn status_message_applies_updates_and_resolves_pending_start() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut a = App::with_channel(Box::new(SampleSource::new()), rx, Lang::Zh);
        a.pending_start.insert("survival".to_owned(), false);
        a.status_loading = true;
        tx.send(Msg::Statuses(vec![StatusUpdate {
            name: "survival".to_owned(),
            status: StatusKind::Running,
            uptime: "1m".to_owned(),
        }]))
        .unwrap();
        a.tick();
        assert!(!a.status_loading, "回填后应清除刷新中标记");
        let srv = a
            .view
            .servers
            .iter()
            .find(|s| s.name == "survival")
            .expect("survival");
        assert_eq!(srv.status, StatusKind::Running);
        assert_eq!(srv.uptime, "1m");
        assert!(a.pending_start.is_empty(), "到 Running 后清空启动等待");
        assert!(
            a.toast
                .as_deref()
                .unwrap_or_default()
                .contains("已启动 survival")
        );
    }

    /// 状态刷新按墙钟节拍触发，且支持异步时走后台请求而非同步阻塞
    #[test]
    fn tick_prefers_async_status_refresh() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct AsyncSource {
            requested: Arc<AtomicUsize>,
            synced: Arc<AtomicUsize>,
        }
        impl DataSource for AsyncSource {
            fn workspace(&self) -> WorkspaceView {
                WorkspaceView::sample()
            }
            fn console(&self, _s: &str) -> Vec<ConsoleLine> {
                Vec::new()
            }
            fn tab_rows(&self, _t: Tab, _s: Option<&str>) -> Vec<RowItem> {
                Vec::new()
            }
            fn refresh_statuses(&self, _view: &mut WorkspaceView) {
                self.synced.fetch_add(1, Ordering::SeqCst);
            }
            fn request_statuses(&self) -> bool {
                self.requested.fetch_add(1, Ordering::SeqCst);
                true
            }
        }

        let requested = Arc::new(AtomicUsize::new(0));
        let synced = Arc::new(AtomicUsize::new(0));
        let (tx, rx) = std::sync::mpsc::channel();
        let mut a = App::with_channel(
            Box::new(AsyncSource {
                requested: Arc::clone(&requested),
                synced: Arc::clone(&synced),
            }),
            rx,
            Lang::Zh,
        );
        // 把上次刷新时刻拨到间隔之前，确保本次 tick 触发刷新
        a.last_status_refresh = std::time::Instant::now()
            .checked_sub(STATUS_REFRESH_INTERVAL + std::time::Duration::from_millis(1))
            .expect("instant subtraction");
        a.tick();
        assert_eq!(requested.load(Ordering::SeqCst), 1);
        assert_eq!(synced.load(Ordering::SeqCst), 0, "异步源不应走同步刷新");
        assert!(a.status_loading, "发起后台刷新后应在途");
        // 在途期间再次 tick 不重复发起
        a.tick();
        assert_eq!(requested.load(Ordering::SeqCst), 1);
        tx.send(Msg::Statuses(Vec::new())).unwrap();
        a.tick();
        assert!(!a.status_loading, "回填后结束在途状态");
    }

    /// 控制台轮询按墙钟节流：快速 tick（如滚轮事件触发）不放大请求频率
    #[test]
    fn console_poll_is_time_throttled() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct CountSource {
            polls: Arc<AtomicUsize>,
        }
        impl DataSource for CountSource {
            fn workspace(&self) -> WorkspaceView {
                WorkspaceView::sample()
            }
            fn console(&self, _s: &str) -> Vec<ConsoleLine> {
                Vec::new()
            }
            fn tab_rows(&self, _t: Tab, _s: Option<&str>) -> Vec<RowItem> {
                Vec::new()
            }
            fn request_console(&self, _server: Option<&str>) {
                self.polls.fetch_add(1, Ordering::SeqCst);
            }
        }

        let polls = Arc::new(AtomicUsize::new(0));
        let (_tx, rx) = std::sync::mpsc::channel();
        let mut a = App::with_channel(
            Box::new(CountSource {
                polls: Arc::clone(&polls),
            }),
            rx,
            Lang::Zh,
        );
        a.last_console_poll = std::time::Instant::now()
            .checked_sub(CONSOLE_POLL_LOCAL + std::time::Duration::from_millis(1))
            .expect("instant subtraction");
        a.tick();
        assert_eq!(polls.load(Ordering::SeqCst), 1, "到点应发起一次轮询");
        a.tick();
        assert_eq!(polls.load(Ordering::SeqCst), 1, "间隔未到不应重复轮询");
    }

    fn console_spy_view() -> WorkspaceView {
        use crate::tui::model::ServerView;
        use crate::tui::theme::StatusKind;
        let srv = |name: &str, origin: &str| ServerView {
            name: name.to_owned(),
            status: StatusKind::Stopped,
            version: "1.21.1".to_owned(),
            variant: "vanilla".to_owned(),
            uptime: String::new(),
            memory: "—".to_owned(),
            players: "—".to_owned(),
            origin: origin.to_owned(),
        };
        WorkspaceView {
            name: "main".to_owned(),
            servers: vec![srv("local1", "local"), srv("remote1", "prod-box")],
            selected: 0,
        }
    }

    type CallLog = std::sync::Arc<std::sync::Mutex<Vec<String>>>;

    struct ConsoleSpy {
        view: WorkspaceView,
        console_calls: CallLog,
        poll_calls: CallLog,
    }

    impl DataSource for ConsoleSpy {
        fn workspace(&self) -> WorkspaceView {
            self.view.clone()
        }
        fn console(&self, server: &str) -> Vec<ConsoleLine> {
            self.console_calls
                .lock()
                .expect("lock")
                .push(server.to_owned());
            vec![ConsoleLine {
                time: String::new(),
                level: LogLevel::Info,
                text: format!("lines for {server}"),
            }]
        }
        fn tab_rows(&self, _t: Tab, _s: Option<&str>) -> Vec<RowItem> {
            Vec::new()
        }
        fn request_console(&self, server: Option<&str>) {
            if let Some(server) = server {
                self.poll_calls
                    .lock()
                    .expect("lock")
                    .push(server.to_owned());
            }
        }
    }

    fn console_spy(selected: usize) -> (ConsoleSpy, CallLog, CallLog) {
        let console_calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let poll_calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut view = console_spy_view();
        view.selected = selected;
        let spy = ConsoleSpy {
            view,
            console_calls: std::sync::Arc::clone(&console_calls),
            poll_calls: std::sync::Arc::clone(&poll_calls),
        };
        (spy, console_calls, poll_calls)
    }

    /// 选中远程服务器不连接；回车进入控制台后才加载
    #[test]
    fn remote_console_connects_only_when_focused() {
        let (spy, console_calls, poll_calls) = console_spy(0);
        let (_tx, rx) = std::sync::mpsc::channel();
        let mut a = App::with_channel(Box::new(spy), rx, Lang::Zh);
        // 初始选中的是本地服务器：照常加载
        assert_eq!(
            *console_calls.lock().expect("lock"),
            vec!["local1".to_owned()]
        );
        assert!(a.console.iter().any(|l| l.text.contains("local1")));

        // 仅移动到远程服务器：不拉取、不轮询，清掉旧服务器内容
        a.apply(Action::MoveDown);
        assert_eq!(a.view.current().expect("current").name, "remote1");
        assert_eq!(
            *console_calls.lock().expect("lock"),
            vec!["local1".to_owned()],
            "选中远程服务器不应拉取控制台"
        );
        assert!(a.console.is_empty(), "选中远程服务器时应清空旧控制台内容");

        // 轮询到点也不应连接远程
        a.last_console_poll = std::time::Instant::now()
            .checked_sub(CONSOLE_POLL_REMOTE + std::time::Duration::from_millis(1))
            .expect("instant subtraction");
        a.tick();
        assert!(
            poll_calls.lock().expect("lock").is_empty(),
            "未聚焦控制台时不应轮询远程服务器"
        );

        // 回车进入控制台：此时才连接并加载
        a.apply(Action::Confirm);
        assert_eq!(a.pane, Pane::Console);
        assert_eq!(
            *console_calls.lock().expect("lock"),
            vec!["local1".to_owned(), "remote1".to_owned()]
        );
        assert!(a.console.iter().any(|l| l.text.contains("remote1")));

        // 返回列表再回车同一台远程：已加载过，不重复连接
        a.apply(Action::Back); // 退出输入模式
        a.apply(Action::Back); // 回到列表
        assert_eq!(a.pane, Pane::List);
        a.apply(Action::Confirm);
        assert_eq!(
            *console_calls.lock().expect("lock"),
            vec!["local1".to_owned(), "remote1".to_owned()],
            "同一台远程服务器不重复连接"
        );
    }

    /// 聚焦控制台动作（l / o / 打开控制台）同样触发远程连接
    #[test]
    fn open_console_action_loads_remote() {
        let (spy, console_calls, _poll_calls) = console_spy(0);
        let (_tx, rx) = std::sync::mpsc::channel();
        let mut a = App::with_channel(Box::new(spy), rx, Lang::Zh);
        a.apply(Action::MoveDown);
        a.apply(Action::OpenConsole);
        assert_eq!(a.pane, Pane::Console);
        assert_eq!(
            *console_calls.lock().expect("lock"),
            vec!["local1".to_owned(), "remote1".to_owned()]
        );
        assert!(a.console.iter().any(|l| l.text.contains("remote1")));
    }

    /// 本地服务器保持原行为：选中即加载、定时轮询照常
    #[test]
    fn local_console_keeps_loading_on_selection_and_poll() {
        // 初始选中远程服务器：启动时不连接
        let (spy, console_calls, poll_calls) = console_spy(1);
        let (_tx, rx) = std::sync::mpsc::channel();
        let mut a = App::with_channel(Box::new(spy), rx, Lang::Zh);
        assert!(console_calls.lock().expect("lock").is_empty());
        assert!(a.console.is_empty());

        // 选中本地服务器：照常加载
        a.apply(Action::MoveUp);
        assert_eq!(a.view.current().expect("current").name, "local1");
        assert_eq!(
            *console_calls.lock().expect("lock"),
            vec!["local1".to_owned()]
        );
        assert!(a.console.iter().any(|l| l.text.contains("local1")));

        // 本地轮询照常触发
        a.last_console_poll = std::time::Instant::now()
            .checked_sub(CONSOLE_POLL_LOCAL + std::time::Duration::from_millis(1))
            .expect("instant subtraction");
        a.tick();
        assert_eq!(*poll_calls.lock().expect("lock"), vec!["local1".to_owned()]);
    }
}
