//! TUI 应用状态机（纯逻辑，不碰终端）
//!
//! 按键由 [`super::keys`] 折算成语义 [`Action`]，页面菜单键由 [`super::menu`]
//! 解析；`App` 只把动作变成状态变更，渲染层只读 `App`。终端隔离在事件循环里，
//! 因此状态迁移可单测（见文末）。

mod actions;
mod click;
mod modals;

use std::collections::BTreeSet;
use std::sync::mpsc::Receiver;

use crossterm::event::{KeyCode, KeyModifiers};

use super::action_id::ActionId;
use super::data::{DataSource, StartResult};
use super::edit::LineEdit;
use super::filter::{Filter, FilterOutcome};
use super::form::{
    Checklist, ChecklistOutcome, Confirm, ConfirmOutcome, Form, FormOutcome, Picker, PickerOutcome,
};
use super::hit::ClickTarget;
use super::keys::{self, Action, Chord, Mode, Resolve};
use super::menu;
use super::model::{
    ChoiceItem, ConsoleLine, LogLevel, ModRow, ModView, RowItem, ServerResource, UninstalledMod,
    WorkspaceView,
};
use super::msg::{Msg, PluginVerb, StatusUpdate};
use super::notice::{Level, Notice, NoticeBoard};
use super::tab::Tab;
use super::theme::{StatusKind, Theme};
use crate::i18n::pick;
use crate::locale::Lang;
use mcsup::domain::backup::{RestoreTarget, RetentionInput, SnapshotSummary};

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
    /// 依赖影响确认列表：列出受影响的 Mod，可多选后确认
    Checklist {
        /// 多选确认列表
        checklist: Checklist,
        /// 确认后的动作
        intent: DependencyIntent,
    },
    /// 列表选择（建服选变体 / 版本等）
    Picker {
        /// 选择器
        picker: Picker,
        /// 选中后推进的步骤
        purpose: PickerPurpose,
    },
    /// 只读文本信息（日志 / 体检报告）
    Info {
        /// 标题
        title: String,
        /// 正文（按行显示，可滚动）
        body: String,
        /// 已向下滚动的行数
        scroll: u16,
    },
    /// 固定服务器的资源菜单（控制台 / 备份 / Mod）
    ServerResources {
        /// 服务器名
        server: String,
        /// 当前选中项下标
        selected: usize,
    },
}

/// 选择器选中后的用途
#[derive(Clone)]
pub(crate) enum PickerPurpose {
    /// 建服：选择目标工作区（本地 / 远端）
    CreateWorkspace,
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
    /// 工作区：选择要删除的工作区
    WorkspaceRemove,
    /// 工作区删除方式：仅注销 / 连磁盘数据一起删
    WorkspaceRemoveMode {
        /// 目标工作区名
        name: String,
    },
    /// 表单字段：从动态 / 长选项列表中选择
    FormField {
        /// 表单字段下标
        field: usize,
    },
    /// 备份：选择恢复目标（原地 / 新服务器）
    BackupRestoreTarget {
        /// 来源服务器名
        server: String,
        /// 快照 id
        snapshot: String,
    },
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
    /// 服务器属性（server / 原始键值用于计算改动）
    ServerProps {
        /// 目标服务器名
        server: String,
        /// 打开面板时的原始键值，保存时只提交改动项
        original: Vec<(String, String)>,
    },
    /// 初始化工作区（name / dir）
    WorkspaceInit,
    /// 添加 Mod（project / version）
    ModAdd,
    /// 调用插件 op（op / input JSON）
    PluginCall {
        /// 插件 id
        id: String,
    },
    /// 撤销 serve 端客户端记录（client）
    RemoteRevoke,
    /// 备份：输入备注后创建
    BackupCreate {
        /// 目标服务器名
        server: String,
    },
    /// 备份：编辑快照备注
    BackupLabel {
        /// 目标服务器名
        server: String,
        /// 快照 id
        snapshot: String,
    },
    /// 备份：恢复到新服务器（输入新名字）
    BackupRestoreNew {
        /// 来源服务器名
        server: String,
        /// 快照 id
        snapshot: String,
    },
    /// 备份：输入保留策略后生成清理预览
    BackupPrune {
        /// 目标服务器名
        server: String,
    },
}

/// 打开字段选择列表时暂存的表单（选择 / 取消后恢复原设置面板）
pub(crate) struct SuspendedForm {
    /// 表单
    pub(crate) form: Form,
    /// 表单用途
    pub(crate) purpose: FormPurpose,
}

/// 依赖确认后的批量 Mod 动作
pub(crate) enum DependencyIntent {
    /// 停用目标 Mod（可附带停用勾选的依赖方）
    Disable {
        /// 服务器名
        server: String,
        /// 用户原本选中的目标文件
        targets: Vec<String>,
    },
    /// 移除目标 Mod（可附带停用勾选的依赖方）
    Remove {
        /// 服务器名
        server: String,
        /// 用户原本选中的目标文件
        targets: Vec<String>,
    },
    /// 启用目标 Mod（可附带启用勾选的依赖方）
    Enable {
        /// 服务器名
        server: String,
        /// 用户原本选中的目标文件
        targets: Vec<String>,
    },
}

/// 确认后要执行的动作（携带确认时已选定的目标）
pub(crate) enum Pending {
    /// 删除快照：先输入服务器名确认
    DeletePrompt {
        /// 目标服务器名
        server: String,
        /// 待删除快照 id 列表
        snapshots: Vec<String>,
    },
    /// 删除快照：不可撤销二次确认后执行
    Delete {
        /// 目标服务器名
        server: String,
        /// 待删除快照 id 列表
        snapshots: Vec<String>,
    },
    /// 恢复快照（原地或恢复为新服务器）
    Restore {
        /// 来源服务器名
        server: String,
        /// 快照 id
        snapshot: String,
        /// 恢复目标
        target: RestoreTarget,
    },
    /// 清理旧快照 / 回收对象
    Prune {
        /// 目标服务器名
        server: String,
        /// 保留策略
        retention: RetentionInput,
    },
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
    /// 移除 Mod 文件（支持批量）
    ModRemove {
        /// 服务器名
        server: String,
        /// 文件名列表
        files: Vec<String>,
    },
    /// 执行 Mod 更新计划
    ModUpdateApply(String),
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
    /// 删除工作区（是否连磁盘数据）
    WorkspaceRemove {
        /// 工作区名
        name: String,
        /// 是否删除磁盘数据
        purge: bool,
    },
    /// 断开已配对远端
    RemoteDisconnect(String),
    /// 执行 Mod 添加计划
    ModAddApply(String),
}

/// 需要挂起 TUI 终端的外部交互任务
pub(crate) enum ExternalAction {
    /// 打开编辑器编辑平台配置
    ConfigEdit,
    /// 运行插件交互式配置向导
    PluginSetup(String),
    /// 用系统默认浏览器打开链接
    OpenUrl(String),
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
            Self::Unregister => crate::i18n::text(lang, "仅注销", "unregister only"),
            Self::Purge => crate::i18n::text(
                lang,
                "注销并删除磁盘数据",
                "unregister and delete disk data",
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

/// 备份页内部聚焦的栏位
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BackupPane {
    /// 左侧服务器列表
    Servers,
    /// 右侧快照列表 / 详情
    Snapshots,
}

/// 跳转历史目标：页签 + 服务器名 + 行下标
#[derive(Clone)]
struct JumpTarget {
    tab: Tab,
    server: Option<String>,
    row: usize,
}

/// 应用状态
#[allow(clippy::struct_excessive_bools)] // 交互状态开关各自独立，合并成枚举反而失真
pub(crate) struct App {
    /// 工作区视图（服务器列表 + 选中项）
    pub(crate) view: WorkspaceView,
    /// 服务器列表滚动视口
    pub(crate) server_scroll: crate::tui::widgets::ListScrollState,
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
    /// 非 Servers 页（含 Mod 页）列表滚动视口
    pub(crate) row_scroll: crate::tui::widgets::ListScrollState,
    /// Mod 页固定服务器名
    pub(crate) mods_server: Option<String>,
    /// Mod 页全部已启用行
    pub(crate) mod_rows: Vec<ModRow>,
    /// Mod 页已停用行
    pub(crate) disabled_mods: Vec<ModRow>,
    /// Mod 页未安装（从未下载）的文件与原因
    pub(crate) uninstalled_mods: Vec<UninstalledMod>,
    /// Mod 页当前内部视图
    pub(crate) mods_view: ModView,
    /// Mod 页多选集合（文件名）
    pub(crate) mod_selection: BTreeSet<String>,
    /// Mod 列表是否在加载
    pub(crate) mods_loading: bool,
    /// Mod 读取错误
    pub(crate) mods_error: Option<String>,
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
    /// 当前页顶部过滤输入（空 = 不过滤）
    pub(crate) filter: Filter,
    /// 收藏服务器名（置顶显示）
    pub(crate) favorites: BTreeSet<String>,
    /// 最近一次 yank 的内容（`y` 名称 / `Y` 路径），`p` 粘贴
    register: String,
    /// 视图：隐藏次要列，仅显示状态与名称
    pub(crate) compact_columns: bool,
    /// 视图：最大化当前聚焦面板
    pub(crate) maximized: bool,
    /// 视图：隐藏服务器列表侧栏，仅显示控制台
    pub(crate) sidebar_hidden: bool,
    /// 跳转历史后退 / 前进栈
    jump_back: Vec<JumpTarget>,
    jump_forward: Vec<JumpTarget>,
    /// 备份页聚焦栏位
    pub(crate) backup_pane: BackupPane,
    /// 备份页当前选中的服务器名
    pub(crate) backup_server: Option<String>,
    /// 备份页服务器列表滚动视口
    pub(crate) backup_server_scroll: crate::tui::widgets::ListScrollState,
    /// 备份页当前服务器的快照列表（最新在前）
    pub(crate) backup_rows: Vec<SnapshotSummary>,
    /// 备份页选中的快照下标
    pub(crate) backup_selected: usize,
    /// 备份页快照列表滚动视口
    pub(crate) backup_snapshot_scroll: crate::tui::widgets::ListScrollState,
    /// 备份页多选集合（快照 id）
    pub(crate) backup_selection: BTreeSet<String>,
    /// 备份页快照列表是否在异步加载
    pub(crate) backup_loading: bool,
    /// 备份页快照读取错误
    pub(crate) backup_error: Option<String>,
    /// 建服向导已选目标工作区（选择器；`None` = 当前工作区）
    create_workspace: Option<String>,
    /// 建服向导：整合包搜索关键词（翻页时复用）
    create_modpack_keyword: Option<String>,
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
    /// 表单字段选择列表期间暂存的表单
    suspended_form: Option<SuspendedForm>,
    /// 需要挂起终端执行的外部交互任务
    external_request: Option<ExternalAction>,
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
            server_scroll: crate::tui::widgets::ListScrollState::new(),
            console,
            console_server: local_current,
            pane: Pane::List,
            tab: Tab::Servers,
            tab_rows: Vec::new(),
            row_selected: 0,
            row_scroll: crate::tui::widgets::ListScrollState::new(),
            mods_server: None,
            mod_rows: Vec::new(),
            disabled_mods: Vec::new(),
            uninstalled_mods: Vec::new(),
            mods_view: ModView::Enabled,
            mod_selection: BTreeSet::new(),
            mods_loading: false,
            mods_error: None,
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
            filter: Filter::new(),
            favorites: BTreeSet::new(),
            register: String::new(),
            compact_columns: false,
            maximized: false,
            sidebar_hidden: false,
            jump_back: Vec::new(),
            jump_forward: Vec::new(),
            backup_pane: BackupPane::Servers,
            backup_server: None,
            backup_server_scroll: crate::tui::widgets::ListScrollState::new(),
            backup_rows: Vec::new(),
            backup_selected: 0,
            backup_snapshot_scroll: crate::tui::widgets::ListScrollState::new(),
            backup_selection: BTreeSet::new(),
            backup_loading: false,
            backup_error: None,
            create_workspace: None,
            create_modpack_keyword: None,
            create_variant: None,
            create_version: None,
            create_source: None,
            create_modpack_project: None,
            create_modpack_title: None,
            pending_choices: Vec::new(),
            suspended_form: None,
            external_request: None,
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
    pub(crate) fn set_toast(&mut self, message: impl Into<String>) {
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
    #[allow(clippy::too_many_lines)] // 后台消息的集中分派表
    fn apply_msg(&mut self, msg: Msg) {
        match msg {
            Msg::Notice(notice) => self.notice.upsert(notice),
            Msg::NoticeFinish {
                key,
                title,
                level,
                detail,
            } => self.notice.finish(&key, &title, level, &detail),
            Msg::Mods {
                server,
                rows,
                disabled,
                uninstalled,
                error,
            } => {
                if self.tab == Tab::Mods && self.mods_server.as_deref() == Some(server.as_str()) {
                    self.mods_loading = false;
                    self.mods_error = error;
                    if self.mods_error.is_none() {
                        self.mod_rows = rows;
                        self.disabled_mods = disabled;
                        self.uninstalled_mods = uninstalled;
                    } else {
                        self.mod_rows.clear();
                        self.disabled_mods.clear();
                        self.uninstalled_mods.clear();
                    }
                    let files: BTreeSet<&str> = if self.mods_view == ModView::Disabled {
                        self.disabled_mods
                            .iter()
                            .map(|row| row.file.as_str())
                            .collect()
                    } else {
                        self.mod_rows.iter().map(|row| row.file.as_str()).collect()
                    };
                    self.mod_selection
                        .retain(|file| files.contains(file.as_str()));
                    self.rebuild_mod_rows();
                }
            }
            Msg::Backups {
                server,
                snapshots,
                error,
            } => {
                if self.backup_server.as_deref() == Some(server.as_str()) {
                    self.backup_loading = false;
                    self.backup_error = error;
                    if self.backup_error.is_none() {
                        self.set_backup_rows(snapshots);
                    } else {
                        self.backup_rows.clear();
                        self.backup_selected = 0;
                        self.backup_selection.clear();
                    }
                }
            }
            Msg::BackupPrunePreview {
                server,
                retention,
                result,
            } => match result {
                Ok(outcome) => self.open_backup_prune_preview(&server, retention, &outcome),
                Err(err) => self.set_toast(err),
            },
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
                    self.request_mods();
                }
            }
            Msg::Refreshed(text) | Msg::Created(text) => {
                self.set_toast(text);
                self.reload_workspace();
                self.reload_console();
                self.refresh_tab();
            }
            Msg::ModAddPlanned {
                server,
                summary,
                error,
            } => self.on_mod_add_planned(server, &summary, error),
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
                page,
                page_size,
                total,
                items,
                error,
            } => self.on_modpacks(&source, keyword, page, page_size, total, items, error),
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

    /// 当前页顶部过滤输入
    pub(crate) fn filter(&self) -> &Filter {
        &self.filter
    }

    /// 取出待执行的挂起任务（由事件循环恢复终端后执行）
    pub(crate) fn take_external_request(&mut self) -> Option<ExternalAction> {
        self.external_request.take()
    }

    /// 当前是否处于 Space 菜单（前缀恰为 Space）
    pub(crate) fn space_menu_open(&self) -> bool {
        matches!(self.mode, Mode::Normal | Mode::Select)
            && self.prefix.len() == 1
            && self.prefix[0] == keys::SPACE
    }

    /// which-key 可续键（前缀激活时）；否则空
    ///
    /// Space 菜单由底部菜单栏展示二级动作，不再重复弹出 which-key。
    pub(crate) fn which_key(&self) -> Vec<(Chord, &'static str)> {
        if self.prefix.is_empty() || self.help_open || self.keymap_open || self.space_menu_open() {
            return Vec::new();
        }
        keys::continuations(self.mode, &self.prefix, self.lang)
    }

    /// 处理一个归一化按键
    #[allow(clippy::too_many_lines)]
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
                    FormOutcome::OpenList { field } => {
                        self.open_form_field_list(form, purpose, field);
                    }
                    FormOutcome::Submit(pairs) => match purpose {
                        FormPurpose::Settings => self.submit_settings(&pairs),
                        FormPurpose::ServerProps { server, original } => {
                            self.submit_server_props(&server, &original, &pairs);
                        }
                        FormPurpose::JavaInstall => self.submit_java_install(&pairs),
                        FormPurpose::ServerCreate => self.submit_server_create(&pairs),
                        FormPurpose::RemoteConnect => self.submit_remote_connect(&pairs),
                        FormPurpose::PluginInstall => self.submit_plugin_install(&pairs),
                        FormPurpose::ServerLink => self.submit_server_link(&pairs),
                        FormPurpose::ConfigSet { key } => self.submit_config_set(&key, &pairs),
                        FormPurpose::WorkspaceInit => self.submit_workspace_init(&pairs),
                        FormPurpose::ModAdd => self.submit_mod_add(&pairs),
                        FormPurpose::PluginCall { id } => self.submit_plugin_call(&id, &pairs),
                        FormPurpose::RemoteRevoke => self.submit_remote_revoke(&pairs),
                        FormPurpose::BackupCreate { server } => {
                            self.submit_backup_create(&server, &pairs);
                        }
                        FormPurpose::BackupLabel { server, snapshot } => {
                            self.submit_backup_label(&server, &snapshot, &pairs);
                        }
                        FormPurpose::BackupRestoreNew { server, snapshot } => {
                            self.submit_backup_restore_new(&server, &snapshot, &pairs);
                        }
                        FormPurpose::BackupPrune { server } => {
                            self.submit_backup_prune(&server, &pairs);
                        }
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
                    ConfirmOutcome::CancelAll => {
                        self.set_toast(pick(self.lang, "已关闭", "closed"));
                    }
                    ConfirmOutcome::Confirm => self.execute_pending(pending),
                },
                Modal::Checklist {
                    mut checklist,
                    intent,
                } => match checklist.handle(chord) {
                    ChecklistOutcome::None => {
                        self.modal = Some(Modal::Checklist { checklist, intent });
                    }
                    ChecklistOutcome::Cancel => {
                        self.set_toast(pick(self.lang, "已取消", "cancelled"));
                    }
                    ChecklistOutcome::CancelAll => {
                        self.set_toast(pick(self.lang, "已关闭", "closed"));
                    }
                    ChecklistOutcome::Confirm(selected) => {
                        self.execute_dependency_intent(intent, selected);
                    }
                },
                Modal::Picker {
                    mut picker,
                    purpose,
                } => match picker.handle(chord) {
                    PickerOutcome::None => {
                        self.modal = Some(Modal::Picker { picker, purpose });
                    }
                    PickerOutcome::Cancel => {
                        if matches!(purpose, PickerPurpose::FormField { .. })
                            && let Some(suspended) = self.suspended_form.take()
                        {
                            self.modal = Some(Modal::Form {
                                form: suspended.form,
                                purpose: suspended.purpose,
                            });
                        } else {
                            self.reset_create_state();
                            self.set_toast(pick(self.lang, "已取消", "cancelled"));
                        }
                    }
                    PickerOutcome::Choose(choice) => self.on_pick(picker, purpose, choice),
                    PickerOutcome::Search(keyword) => {
                        self.on_picker_search(picker, purpose, &keyword);
                    }
                    PickerOutcome::Page(page) => self.on_picker_page(picker, purpose, page),
                },
                Modal::Info {
                    title,
                    body,
                    scroll,
                } => self.handle_info_modal(title, body, scroll, chord),
                Modal::ServerResources { server, selected } => {
                    self.handle_server_resources_modal(server, selected, chord);
                }
            }
            return;
        }
        match self.mode {
            Mode::Insert => self.text_input(chord),
            Mode::Search => self.handle_page_filter(chord),
            Mode::Normal | Mode::Select => self.normal_key(chord),
        }
    }

    /// 服务器资源菜单按键：导航、回车选择、Esc 关闭
    fn handle_server_resources_modal(&mut self, server: String, mut selected: usize, chord: Chord) {
        let len = ServerResource::ALL.len();
        selected = selected.min(len.saturating_sub(1));
        match chord.code {
            KeyCode::Esc | KeyCode::Char('q' | 'n' | 'N') => {
                self.modal = None;
            }
            KeyCode::Char('j') | KeyCode::Down => {
                self.modal = Some(Modal::ServerResources {
                    server,
                    selected: (selected + 1).min(len - 1),
                });
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.modal = Some(Modal::ServerResources {
                    server,
                    selected: selected.saturating_sub(1),
                });
            }
            KeyCode::Enter | KeyCode::Char('y' | 'Y') => {
                self.modal = None;
                self.choose_server_resource(server, ServerResource::ALL[selected]);
            }
            KeyCode::Char('c') => {
                self.modal = None;
                self.choose_server_resource(server, ServerResource::Console);
            }
            KeyCode::Char('b') => {
                self.modal = None;
                self.choose_server_resource(server, ServerResource::Backups);
            }
            KeyCode::Char('m') => {
                self.modal = None;
                self.choose_server_resource(server, ServerResource::Mods);
            }
            _ => {
                self.modal = Some(Modal::ServerResources { server, selected });
            }
        }
    }

    /// 信息浮层按键：滚动或关闭
    fn handle_info_modal(&mut self, title: String, body: String, scroll: u16, chord: Chord) {
        let scroll = match chord.code {
            KeyCode::Esc | KeyCode::Char('q' | 'y' | 'Y' | 'n' | 'N') | KeyCode::Enter => {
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
        // Space 菜单：前缀恰为 Space 时优先命中当前页菜单，避免误触单键操作
        if self.space_menu_open()
            && let Some(action) = menu::resolve(self.tab, chord)
        {
            self.prefix.clear();
            self.apply(action);
            return;
        }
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

    fn handle_page_filter(&mut self, chord: Chord) {
        if !self.filter.focused() {
            self.mode = Mode::Normal;
            self.normal_key(chord);
            return;
        }
        match self.filter.handle_focused(chord) {
            FilterOutcome::NotHandled => match chord.code {
                KeyCode::Up => self.on_move(-1, false),
                KeyCode::Down => self.on_move(1, false),
                KeyCode::Tab => {
                    self.filter.reset();
                    self.mode = Mode::Normal;
                    self.set_tab(self.tab.step(true));
                }
                KeyCode::BackTab => {
                    self.filter.reset();
                    self.mode = Mode::Normal;
                    self.set_tab(self.tab.step(false));
                }
                _ => {}
            },
            FilterOutcome::Changed => self.select_first_filtered(),
            FilterOutcome::Handled => {}
            FilterOutcome::Confirmed | FilterOutcome::Cancelled => {
                self.mode = Mode::Normal;
            }
        }
    }

    fn text_input(&mut self, chord: Chord) {
        match chord.code {
            KeyCode::Char(c) if !chord.mods.contains(KeyModifiers::CONTROL) => {
                self.input.insert_char(c);
            }
            KeyCode::Backspace => self.input.backspace(),
            KeyCode::Delete => self.input.delete(),
            KeyCode::Left => self.input.move_left(),
            KeyCode::Right => self.input.move_right(),
            KeyCode::Home => self.input.move_home(),
            KeyCode::End => self.input.move_end(),
            KeyCode::Up => self.history_prev(),
            KeyCode::Down => self.history_next(),
            KeyCode::Esc => {
                self.input.clear();
                self.history_pos = None;
                self.pane = Pane::List;
                self.mode = Mode::Normal;
            }
            KeyCode::Enter => self.commit_console(),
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

    fn commit_console(&mut self) {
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

    /// 应用一个语义动作
    #[allow(clippy::too_many_lines)] // 语义动作的集中分派表
    pub(crate) fn apply(&mut self, action: Action) {
        match action {
            Action::Quit => self.should_quit = true,
            Action::ToggleHelp => self.help_open = !self.help_open,
            Action::ToggleKeymap => self.keymap_open = !self.keymap_open,
            Action::CycleTheme => self.cycle_theme(),
            Action::CycleSort => self.sort_next(),
            Action::EnterSearch => {
                if self.tab == Tab::Help {
                    self.set_toast(pick(
                        self.lang,
                        "当前页不可筛选",
                        "this tab cannot be filtered",
                    ));
                } else {
                    self.filter.focus();
                    self.mode = Mode::Search;
                }
            }
            Action::SearchNext => self.step_search(true),
            Action::SearchPrev => self.step_search(false),
            Action::EnterSelect => self.enter_select_mode(),
            Action::Back => self.on_back(),
            Action::NextTab => self.set_tab(self.tab.step(true)),
            Action::PrevTab => self.set_tab(self.tab.step(false)),
            Action::Tab(n) => {
                if let Some(tab) = Tab::from_number(n) {
                    self.set_tab(tab);
                }
            }
            Action::Pane(n) => {
                if self.tab == Tab::Backups {
                    self.backup_pane = if n == 0 {
                        BackupPane::Servers
                    } else {
                        BackupPane::Snapshots
                    };
                } else if n == 0 {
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
            Action::OpenServerResources => self.open_server_resources(),
            Action::OpenModHomepage => self.open_mod_homepage(),
            Action::NextModView => self.cycle_mod_view(true),
            Action::PrevModView => self.cycle_mod_view(false),
            Action::SelectToggle => self.toggle_selection(),
            Action::SelectAll => self.select_all_visible(),
            Action::SelectCollapse => self.collapse_selection(),
            Action::YankName => {
                if self.tab == Tab::Backups {
                    if let Some(id) = self
                        .selected_snapshot_summary()
                        .map(|snap| snap.id.to_string())
                    {
                        self.copy_snapshot_id(&id);
                    } else {
                        self.set_toast(pick(
                            self.lang,
                            "请先在「备份」页选择快照",
                            "select a snapshot on the Backups tab first",
                        ));
                    }
                } else if let Some(s) = self.view.current() {
                    self.register = s.name.clone();
                    let name = s.name.clone();
                    self.set_toast(pick(
                        self.lang,
                        format!("已复制名称：{name}"),
                        format!("copied name: {name}"),
                    ));
                }
            }
            Action::YankPath => {
                if let Some(s) = self.view.current() {
                    let path = if s.path.is_empty() {
                        s.name.clone()
                    } else {
                        s.path.clone()
                    };
                    self.register.clone_from(&path);
                    self.set_toast(pick(
                        self.lang,
                        format!("已复制路径：{path}"),
                        format!("copied path: {path}"),
                    ));
                }
            }
            Action::PasteName => {
                let text = if self.register.is_empty() {
                    self.view
                        .current()
                        .map(|s| s.name.clone())
                        .unwrap_or_default()
                } else {
                    self.register.clone()
                };
                if text.is_empty() {
                    return;
                }
                self.focus_console();
                self.mode = Mode::Insert;
                self.input.push_str(&text);
                self.set_toast(pick(
                    self.lang,
                    format!("已粘贴：{text}"),
                    format!("pasted: {text}"),
                ));
            }
            Action::ToggleFavorite => self.toggle_favorite(),
            Action::JumpFavorite => self.jump_favorite(),
            Action::JumpBack => self.jump_history(false),
            Action::JumpForward => self.jump_history(true),
            Action::ToggleColumns => {
                self.compact_columns = !self.compact_columns;
                self.set_toast(pick(
                    self.lang,
                    if self.compact_columns {
                        "列：仅状态与名称"
                    } else {
                        "列：完整显示"
                    },
                    if self.compact_columns {
                        "columns: status and name only"
                    } else {
                        "columns: all visible"
                    },
                ));
            }
            Action::ToggleMaximize => {
                self.maximized = !self.maximized;
                if self.maximized {
                    self.sidebar_hidden = false;
                }
                self.set_toast(pick(
                    self.lang,
                    if self.maximized {
                        "面板：已最大化"
                    } else {
                        "面板：已恢复分栏"
                    },
                    if self.maximized {
                        "panel: maximized"
                    } else {
                        "panel: split restored"
                    },
                ));
            }
            Action::ToggleSidebar => {
                self.sidebar_hidden = !self.sidebar_hidden;
                if self.sidebar_hidden {
                    self.maximized = false;
                    self.pane = Pane::Console;
                    self.reload_console();
                } else {
                    self.pane = Pane::List;
                }
                self.set_toast(pick(
                    self.lang,
                    if self.sidebar_hidden {
                        "侧栏：已隐藏"
                    } else {
                        "侧栏：已显示"
                    },
                    if self.sidebar_hidden {
                        "sidebar: hidden"
                    } else {
                        "sidebar: shown"
                    },
                ));
            }
            Action::Run(id) => self.run_id(id),
        }
    }

    fn on_back(&mut self) {
        if self.help_open {
            self.help_open = false;
        } else if self.keymap_open {
            self.keymap_open = false;
        } else if self.mode == Mode::Insert {
            self.mode = Mode::Normal;
        } else if self.mode == Mode::Search {
            self.filter.reset();
            self.mode = Mode::Normal;
        } else if self.mode == Mode::Select {
            if self.tab == Tab::Backups && self.backup_pane == BackupPane::Snapshots {
                self.backup_selection.clear();
            } else if self.tab == Tab::Mods {
                self.mod_selection.clear();
            } else {
                self.selection.clear();
            }
            self.mode = Mode::Normal;
        } else if !self.filter.is_empty() {
            self.filter.clear();
            self.set_toast(pick(self.lang, "已清除筛选", "filter cleared"));
        } else if self.tab == Tab::Backups && self.backup_pane == BackupPane::Snapshots {
            self.backup_pane = BackupPane::Servers;
        } else if self.tab == Tab::Mods {
            self.set_tab(Tab::Servers);
        } else if self.pane == Pane::Console {
            self.pane = Pane::List;
        }
    }

    fn filter_match_count(&self, query: &str) -> usize {
        let needle = Filter::normalize(query);
        if needle.is_empty() {
            return match self.tab {
                Tab::Servers => self.view.servers.len(),
                Tab::Backups => {
                    if self.backup_pane == BackupPane::Servers {
                        self.view.servers.len()
                    } else {
                        self.backup_rows.len()
                    }
                }
                Tab::Help => 0,
                _ => self.tab_rows.len(),
            };
        }
        match self.tab {
            Tab::Backups => {
                if self.backup_pane == BackupPane::Servers {
                    self.visible_server_indices().len()
                } else {
                    self.visible_backup_indices().len()
                }
            }
            Tab::Servers => self
                .view
                .servers
                .iter()
                .filter(|s| {
                    Filter::matches_lower(
                        &needle,
                        &[
                            s.name.as_str(),
                            s.version.as_str(),
                            s.variant.as_str(),
                            s.origin.as_str(),
                            s.path.as_str(),
                        ],
                    )
                })
                .count(),
            Tab::Help => 0,
            _ => self.visible_row_indices().len(),
        }
    }

    /// 当前过滤词下可见的服务器下标（保持原顺序）
    pub(crate) fn visible_server_indices(&self) -> Vec<usize> {
        let needle = self.filter.needle_lower();
        if needle.is_empty() {
            return (0..self.view.servers.len()).collect();
        }
        self.view
            .servers
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                Filter::matches_lower(
                    &needle,
                    &[
                        s.name.as_str(),
                        s.version.as_str(),
                        s.variant.as_str(),
                        s.origin.as_str(),
                        s.path.as_str(),
                    ],
                )
            })
            .map(|(i, _)| i)
            .collect()
    }

    /// 当前过滤词下可见的非 Servers 页行下标
    pub(crate) fn visible_row_indices(&self) -> Vec<usize> {
        if self.tab == Tab::Backups {
            return self.visible_backup_indices();
        }
        let needle = self.filter.needle_lower();
        if needle.is_empty() {
            return (0..self.tab_rows.len()).collect();
        }
        if self.tab == Tab::Mods && self.mods_view != ModView::Uninstalled {
            return self.visible_mod_indices(&needle);
        }
        self.tab_rows
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                Filter::matches_lower(
                    &needle,
                    &[
                        r.title.as_str(),
                        r.detail.as_str(),
                        r.id.as_deref().unwrap_or(""),
                    ],
                )
            })
            .map(|(i, _)| i)
            .collect()
    }

    fn visible_mod_indices(&self, needle_lower: &str) -> Vec<usize> {
        let source = if self.mods_view == ModView::Disabled {
            &self.disabled_mods
        } else {
            &self.mod_rows
        };
        self.tab_rows
            .iter()
            .enumerate()
            .filter(|(_, row)| {
                let Some(file) = row.id.as_deref() else {
                    return false;
                };
                source
                    .iter()
                    .find(|entry| entry.file == file)
                    .is_some_and(|entry| {
                        Self::mod_row_matches_filter(entry, needle_lower, self.lang)
                    })
            })
            .map(|(i, _)| i)
            .collect()
    }

    fn mod_row_matches_filter(row: &ModRow, needle_lower: &str, lang: Lang) -> bool {
        let java = row.java.map(|v| v.to_string()).unwrap_or_default();
        let summary = row.summary(lang);
        Filter::matches_lower(
            needle_lower,
            &[
                row.file.as_str(),
                row.name.as_str(),
                row.mod_id.as_deref().unwrap_or(""),
                row.version.as_str(),
                row.loaders.as_str(),
                row.mc.as_str(),
                java.as_str(),
                row.project.as_deref().unwrap_or(""),
                row.update.as_deref().unwrap_or(""),
                summary.as_str(),
            ],
        ) || row
            .fit_issues
            .iter()
            .chain(&row.missing_deps)
            .chain(&row.dependencies)
            .any(|text| Filter::matches_lower(needle_lower, &[text.as_str()]))
    }

    fn select_first_filtered(&mut self) {
        match self.tab {
            Tab::Servers => {
                if let Some(index) = self.visible_server_indices().into_iter().next() {
                    self.set_selected_server(index);
                }
            }
            Tab::Help => {}
            Tab::Backups => {
                if self.backup_pane == BackupPane::Servers {
                    if let Some(index) = self.visible_server_indices().into_iter().next() {
                        self.select_backup_server(index);
                    }
                } else if let Some(index) = self.visible_backup_indices().into_iter().next() {
                    self.backup_selected = index;
                }
            }
            _ => {
                if let Some(index) = self.visible_row_indices().into_iter().next() {
                    self.row_selected = index;
                }
            }
        }
    }

    fn step_search(&mut self, forward: bool) {
        if self.filter.is_empty() {
            self.set_toast(pick(
                self.lang,
                "未启用搜索（按 / 筛选当前面板）",
                "no active search (press / to filter the current panel)",
            ));
            return;
        }
        if self.tab == Tab::Servers {
            let indices = self.visible_server_indices();
            if indices.len() < 2 {
                return;
            }
            let pos = indices
                .iter()
                .position(|&i| i == self.view.selected)
                .unwrap_or(0);
            let next = if forward {
                (pos + 1) % indices.len()
            } else {
                (pos + indices.len() - 1) % indices.len()
            };
            let target = indices[next];
            self.record_jump();
            self.set_selected_server(target);
        } else if self.tab == Tab::Backups {
            if self.backup_pane == BackupPane::Servers {
                let indices = self.visible_backup_server_indices();
                if indices.len() < 2 {
                    return;
                }
                let pos = self
                    .backup_server
                    .as_deref()
                    .and_then(|name| {
                        indices
                            .iter()
                            .position(|&i| self.view.servers[i].name == name)
                    })
                    .unwrap_or(0);
                let next = if forward {
                    (pos + 1) % indices.len()
                } else {
                    (pos + indices.len() - 1) % indices.len()
                };
                self.record_jump();
                self.select_backup_server(indices[next]);
            } else {
                let indices = self.visible_backup_indices();
                if indices.len() < 2 {
                    return;
                }
                let pos = indices
                    .iter()
                    .position(|&i| i == self.backup_selected)
                    .unwrap_or(0);
                let next = if forward {
                    (pos + 1) % indices.len()
                } else {
                    (pos + indices.len() - 1) % indices.len()
                };
                self.record_jump();
                self.backup_selected = indices[next];
            }
        } else if self.tab != Tab::Help {
            let indices = self.visible_row_indices();
            if indices.len() < 2 {
                return;
            }
            let pos = indices
                .iter()
                .position(|&i| i == self.row_selected)
                .unwrap_or(0);
            let next = if forward {
                (pos + 1) % indices.len()
            } else {
                (pos + indices.len() - 1) % indices.len()
            };
            self.record_jump();
            self.row_selected = indices[next];
        }
    }

    fn jump_target(&self) -> JumpTarget {
        JumpTarget {
            tab: self.tab,
            server: self.view.current().map(|s| s.name.clone()),
            row: self.row_selected,
        }
    }

    fn record_jump(&mut self) {
        let target = self.jump_target();
        if self.jump_back.last().is_none_or(|prev| {
            prev.tab != target.tab || prev.server != target.server || prev.row != target.row
        }) {
            self.jump_back.push(target);
            if self.jump_back.len() > 100 {
                self.jump_back.remove(0);
            }
            self.jump_forward.clear();
        }
    }

    fn jump_history(&mut self, forward: bool) {
        let target = if forward {
            self.jump_forward.pop()
        } else {
            self.jump_back.pop()
        };
        let Some(target) = target else {
            self.set_toast(pick(
                self.lang,
                if forward {
                    "没有更晚的跳转"
                } else {
                    "没有更早的跳转"
                },
                if forward {
                    "no later jump"
                } else {
                    "no earlier jump"
                },
            ));
            return;
        };
        let current = self.jump_target();
        if forward {
            self.jump_back.push(current);
        } else {
            self.jump_forward.push(current);
        }
        self.restore_jump(target);
    }

    fn restore_jump(&mut self, target: JumpTarget) {
        self.filter.reset();
        self.tab = target.tab;
        self.row_selected = target.row;
        self.refresh_tab();
        if let Some(name) = target.server
            && let Some(pos) = self.view.servers.iter().position(|s| s.name == name)
            && pos != self.view.selected
        {
            self.set_selected_server(pos);
        }
        self.clamp_row_selected();
        self.clamp_server_selected();
    }

    fn toggle_favorite(&mut self) {
        let Some(name) = self.view.current().map(|s| s.name.clone()) else {
            self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
            return;
        };
        if self.favorites.remove(&name) {
            self.set_toast(pick(
                self.lang,
                format!("已取消收藏：{name}"),
                format!("removed favorite: {name}"),
            ));
        } else {
            self.favorites.insert(name.clone());
            self.set_toast(pick(
                self.lang,
                format!("已收藏：{name}"),
                format!("favorited: {name}"),
            ));
        }
        self.pin_favorites(Some(&name));
    }

    fn jump_favorite(&mut self) {
        if self.favorites.is_empty() {
            self.set_toast(pick(
                self.lang,
                "没有收藏的服务器（按 m 收藏）",
                "no favorite servers (press m to favorite)",
            ));
            return;
        }
        self.record_jump();
        if self.tab != Tab::Servers {
            self.tab = Tab::Servers;
            self.row_selected = 0;
            self.refresh_tab();
        }
        let mut indices = self.visible_server_indices();
        if !indices
            .iter()
            .any(|&i| self.favorites.contains(&self.view.servers[i].name))
            && !self.filter.is_empty()
        {
            self.filter.clear();
            indices = self.visible_server_indices();
        }
        let favs: Vec<usize> = indices
            .iter()
            .copied()
            .filter(|&i| self.favorites.contains(&self.view.servers[i].name))
            .collect();
        let Some(&first) = favs.first() else {
            self.set_toast(pick(
                self.lang,
                "收藏的服务器不在当前筛选结果中",
                "favorite servers are outside the current filter",
            ));
            return;
        };
        let current = self.view.current().map(|s| s.name.clone());
        let target = if current
            .as_deref()
            .is_some_and(|name| self.favorites.contains(name))
        {
            let pos = favs
                .iter()
                .position(|&i| Some(&self.view.servers[i].name) == current.as_ref())
                .unwrap_or(0);
            favs[(pos + 1) % favs.len()]
        } else {
            first
        };
        self.set_selected_server(target);
        self.pane = Pane::List;
        let name = self.view.servers[target].name.clone();
        self.set_toast(pick(
            self.lang,
            format!("跳到收藏：{name}"),
            format!("jumped to favorite: {name}"),
        ));
    }

    fn pin_favorites(&mut self, selected: Option<&str>) {
        if !self.favorites.is_empty() {
            self.view
                .servers
                .sort_by_key(|s| !self.favorites.contains(&s.name));
        }
        if let Some(name) = selected
            && let Some(pos) = self.view.servers.iter().position(|s| s.name == name)
        {
            self.view.selected = pos;
        }
        self.clamp_server_selected();
    }

    fn set_selected_server(&mut self, index: usize) {
        if index >= self.view.servers.len() {
            return;
        }
        let changed = self.view.selected != index;
        self.view.selected = index;
        if changed {
            self.reload_console();
        }
        if self.mode == Mode::Select {
            self.selection.insert(index);
        }
    }

    fn clamp_server_selected(&mut self) {
        let indices = self.visible_server_indices();
        if indices.is_empty() {
            self.view.selected = self
                .view
                .selected
                .min(self.view.servers.len().saturating_sub(1));
            return;
        }
        if !indices.contains(&self.view.selected) {
            self.view.selected = indices[0];
        }
    }

    fn on_move(&mut self, delta: isize, to_top: bool) {
        if self.tab == Tab::Backups {
            self.on_move_backups(delta, to_top);
            return;
        }
        // 非 Servers 页：在过滤后的可见行中移动选中
        if self.tab != Tab::Servers {
            let indices = self.visible_row_indices();
            let n = indices.len();
            if n == 0 {
                return;
            }
            let pos = indices
                .iter()
                .position(|&i| i == self.row_selected)
                .unwrap_or(0);
            let next = if to_top {
                0
            } else if delta == 0 {
                n - 1
            } else if delta < 0 {
                pos.saturating_sub(u(-delta))
            } else {
                (pos + u(delta)).min(n - 1)
            };
            let target = indices[next];
            if target != self.row_selected {
                self.record_jump();
                self.row_selected = target;
            }
            if self.tab == Tab::Mods
                && self.mode == Mode::Select
                && let Some(file) = self.tab_rows.get(target).and_then(|row| row.id.clone())
            {
                self.mod_selection.insert(file);
            }
            return;
        }
        match self.pane {
            Pane::List => {
                let indices = self.visible_server_indices();
                let n = indices.len();
                if n == 0 {
                    return;
                }
                let pos = indices
                    .iter()
                    .position(|&i| i == self.view.selected)
                    .unwrap_or(0);
                let next = if to_top {
                    0
                } else if delta == 0 {
                    n - 1
                } else {
                    let forward = delta > 0;
                    let mut cur = pos;
                    for _ in 0..delta.unsigned_abs() % n {
                        cur = if forward {
                            (cur + 1) % n
                        } else {
                            (cur + n - 1) % n
                        };
                    }
                    cur
                };
                let target = indices[next];
                if target != self.view.selected {
                    self.record_jump();
                    self.set_selected_server(target);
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

    /// 备份页移动选中：服务器栏切换服务器，快照栏移动快照选中
    fn on_move_backups(&mut self, delta: isize, to_top: bool) {
        match self.backup_pane {
            BackupPane::Servers => {
                let indices = self.visible_backup_server_indices();
                let n = indices.len();
                if n == 0 {
                    return;
                }
                let pos = self
                    .backup_server
                    .as_deref()
                    .and_then(|name| {
                        indices
                            .iter()
                            .position(|&i| self.view.servers[i].name == name)
                    })
                    .unwrap_or(0);
                let next = if to_top {
                    0
                } else if delta == 0 {
                    n - 1
                } else if delta < 0 {
                    pos.saturating_sub(u(-delta))
                } else {
                    (pos + u(delta)).min(n - 1)
                };
                self.select_backup_server(indices[next]);
            }
            BackupPane::Snapshots => {
                let indices = self.visible_backup_indices();
                let n = indices.len();
                if n == 0 {
                    return;
                }
                let pos = indices
                    .iter()
                    .position(|&i| i == self.backup_selected)
                    .unwrap_or(0);
                let next = if to_top {
                    0
                } else if delta == 0 {
                    n - 1
                } else if delta < 0 {
                    pos.saturating_sub(u(-delta))
                } else {
                    (pos + u(delta)).min(n - 1)
                };
                let target = indices[next];
                if target != self.backup_selected {
                    self.record_jump();
                    self.backup_selected = target;
                }
                if self.mode == Mode::Select
                    && let Some(id) = self
                        .backup_rows
                        .get(target)
                        .map(|snap| snap.id.as_str().to_owned())
                {
                    self.backup_selection.insert(id);
                }
            }
        }
    }

    fn on_confirm(&mut self) {
        if self.tab == Tab::Backups {
            if self.backup_pane == BackupPane::Servers {
                self.backup_pane = BackupPane::Snapshots;
            }
            return;
        }
        if self.tab == Tab::Mods {
            return;
        }
        match self.pane {
            Pane::List => {
                self.focus_console();
                self.mode = Mode::Insert;
            }
            Pane::Console => self.mode = Mode::Insert,
        }
    }

    /// 复制快照 ID 到内部寄存器并提示
    pub(super) fn copy_snapshot_id(&mut self, id: &str) {
        id.clone_into(&mut self.register);
        self.set_toast(pick(
            self.lang,
            format!("已复制快照 ID：{id}"),
            format!("copied snapshot ID: {id}"),
        ));
    }

    fn enter_select_mode(&mut self) {
        self.mode = Mode::Select;
        if self.tab == Tab::Backups && self.backup_pane == BackupPane::Snapshots {
            if let Some(id) = self
                .selected_snapshot_summary()
                .map(|snap| snap.id.as_str().to_owned())
            {
                self.backup_selection.insert(id);
            }
        } else if self.tab == Tab::Mods {
            if let Some(file) = self
                .tab_rows
                .get(self.row_selected)
                .and_then(|row| row.id.clone())
            {
                self.mod_selection.insert(file);
            }
        } else {
            self.selection.insert(self.view.selected);
        }
    }

    fn toggle_selection(&mut self) {
        if self.tab == Tab::Backups && self.backup_pane == BackupPane::Snapshots {
            if let Some(id) = self
                .selected_snapshot_summary()
                .map(|snap| snap.id.as_str().to_owned())
                && !self.backup_selection.remove(&id)
            {
                self.backup_selection.insert(id);
            }
            return;
        }
        if self.tab == Tab::Mods {
            if let Some(file) = self
                .tab_rows
                .get(self.row_selected)
                .and_then(|row| row.id.clone())
                && !self.mod_selection.remove(&file)
            {
                self.mod_selection.insert(file);
            }
            return;
        }
        if !self.selection.remove(&self.view.selected) {
            self.selection.insert(self.view.selected);
        }
    }

    fn select_all_visible(&mut self) {
        if self.tab == Tab::Backups && self.backup_pane == BackupPane::Snapshots {
            let ids: Vec<String> = self
                .visible_backup_indices()
                .into_iter()
                .filter_map(|index| self.backup_rows.get(index))
                .map(|snap| snap.id.as_str().to_owned())
                .collect();
            self.backup_selection = ids.into_iter().collect();
            return;
        }
        if self.tab == Tab::Mods {
            let ids: Vec<String> = self
                .visible_row_indices()
                .into_iter()
                .filter_map(|index| self.tab_rows.get(index))
                .filter_map(|row| row.id.clone())
                .collect();
            self.mod_selection = ids.into_iter().collect();
            return;
        }
        self.selection = self.visible_server_indices().into_iter().collect();
    }

    fn collapse_selection(&mut self) {
        if self.tab == Tab::Backups && self.backup_pane == BackupPane::Snapshots {
            self.backup_selection.clear();
            if let Some(id) = self
                .selected_snapshot_summary()
                .map(|snap| snap.id.as_str().to_owned())
            {
                self.backup_selection.insert(id);
            }
            return;
        }
        if self.tab == Tab::Mods {
            self.mod_selection.clear();
            if let Some(file) = self
                .tab_rows
                .get(self.row_selected)
                .and_then(|row| row.id.clone())
            {
                self.mod_selection.insert(file);
            }
            return;
        }
        self.selection.clear();
        self.selection.insert(self.view.selected);
    }

    /// 当前已选快照数量（仅备份页快照多选）
    pub(crate) fn backup_selection_count(&self) -> usize {
        self.backup_selection.len()
    }

    /// 切换页签并刷新其数据
    fn set_tab(&mut self, tab: Tab) {
        if tab != self.tab {
            self.record_jump();
            self.tab = tab;
            self.prefix.clear();
            self.filter.reset();
            self.row_selected = 0;
            if tab == Tab::Backups {
                self.backup_pane = BackupPane::Servers;
                self.backup_server = None;
                self.backup_rows.clear();
                self.backup_selected = 0;
                self.backup_selection.clear();
                self.backup_loading = false;
                self.backup_error = None;
            }
            if tab == Tab::Mods {
                self.mod_rows.clear();
                self.disabled_mods.clear();
                self.uninstalled_mods.clear();
                self.tab_rows.clear();
                self.mods_view = ModView::Enabled;
                self.mod_selection.clear();
                self.mods_loading = false;
                self.mods_error = None;
            }
            self.refresh_tab();
            if tab == Tab::Mods {
                self.request_mods();
            }
        }
    }

    /// 当前服务器名（备份页取备份栏选中，其余页取服务器列表选中）
    pub(super) fn action_server_name(&self) -> Option<String> {
        if self.tab == Tab::Backups {
            self.backup_server.clone()
        } else if self.tab == Tab::Mods {
            self.mods_server
                .clone()
                .or_else(|| self.view.current().map(|s| s.name.clone()))
        } else {
            self.view.current().map(|s| s.name.clone())
        }
    }

    /// 确保备份页有一台有效的选中服务器
    fn ensure_backup_server(&mut self) {
        let valid = self
            .backup_server
            .as_deref()
            .is_some_and(|name| self.view.servers.iter().any(|s| s.name == name));
        if valid {
            return;
        }
        let visible = self.visible_backup_server_indices();
        self.backup_server = visible
            .first()
            .and_then(|&i| self.view.servers.get(i))
            .or_else(|| self.view.servers.first())
            .map(|s| s.name.clone());
        self.backup_selected = 0;
        self.backup_rows.clear();
        self.backup_selection.clear();
        self.backup_error = None;
        self.backup_loading = false;
    }

    /// 读取当前备份服务器的快照（异步优先，数据源不支持时同步回退）
    fn load_backups(&mut self) {
        self.ensure_backup_server();
        let Some(server) = self.backup_server.clone() else {
            self.backup_rows.clear();
            self.backup_loading = false;
            self.backup_error = None;
            return;
        };
        if self.backup_loading {
            return;
        }
        if self.source.request_backups(&server) {
            self.backup_loading = true;
            self.backup_error = None;
            return;
        }
        match self.source.backup_snapshots(&server) {
            Ok(rows) => {
                self.backup_error = None;
                self.set_backup_rows(rows);
            }
            Err(err) => {
                self.backup_rows.clear();
                self.backup_selected = 0;
                self.backup_selection.clear();
                self.backup_error = Some(err);
            }
        }
    }

    /// 替换快照列表并尽量保持原来选中的快照
    fn set_backup_rows(&mut self, rows: Vec<SnapshotSummary>) {
        let previous = self
            .backup_rows
            .get(self.backup_selected)
            .map(|snap| snap.id.as_str().to_owned());
        self.backup_rows = rows;
        if let Some(id) = previous
            && let Some(index) = self
                .backup_rows
                .iter()
                .position(|snap| snap.id.as_str() == id)
        {
            self.backup_selected = index;
        }
        let ids: BTreeSet<String> = self
            .backup_rows
            .iter()
            .map(|snap| snap.id.as_str().to_owned())
            .collect();
        self.backup_selection.retain(|id| ids.contains(id));
        self.clamp_backup_selected();
    }

    /// 把快照选中限制在过滤后的可见项上
    fn clamp_backup_selected(&mut self) {
        let indices = self.visible_backup_indices();
        if indices.is_empty() {
            self.backup_selected = self
                .backup_selected
                .min(self.backup_rows.len().saturating_sub(1));
            return;
        }
        if !indices.contains(&self.backup_selected) {
            self.backup_selected = indices[0];
        }
    }

    /// 选中备份页某台服务器（切换后立即读取其快照）
    pub(crate) fn select_backup_server(&mut self, index: usize) {
        let Some(name) = self.view.servers.get(index).map(|s| s.name.clone()) else {
            return;
        };
        if self.backup_server.as_deref() == Some(name.as_str()) {
            return;
        }
        self.backup_server = Some(name);
        self.backup_rows.clear();
        self.backup_selected = 0;
        self.backup_selection.clear();
        self.backup_error = None;
        self.backup_loading = false;
        self.load_backups();
    }

    /// 当前过滤词下可见的快照下标
    ///
    /// 过滤只作用于当前聚焦的栏位：焦点在服务器栏时快照列表不过滤，
    /// 反之服务器列表保持全量。
    pub(crate) fn visible_backup_indices(&self) -> Vec<usize> {
        let needle = if self.tab == Tab::Backups && self.backup_pane == BackupPane::Servers {
            String::new()
        } else {
            self.filter.needle_lower()
        };
        self.backup_rows
            .iter()
            .enumerate()
            .filter(|(_, snap)| self.matches_backup_filter(&needle, snap))
            .map(|(i, _)| i)
            .collect()
    }

    /// 备份页当前可见的服务器下标（焦点在快照栏时不过滤服务器）
    pub(crate) fn visible_backup_server_indices(&self) -> Vec<usize> {
        if self.tab == Tab::Backups && self.backup_pane == BackupPane::Snapshots {
            (0..self.view.servers.len()).collect()
        } else {
            self.visible_server_indices()
        }
    }

    fn matches_backup_filter(&self, needle_lower: &str, snap: &SnapshotSummary) -> bool {
        Filter::matches_lower(
            needle_lower,
            &[
                snap.id.as_str(),
                snap.label.as_deref().unwrap_or(""),
                super::model::backup_kind_label(snap.kind, self.lang),
                super::model::backup_status_label(snap.status, self.lang),
            ],
        )
    }

    /// 当前备份页选中的快照摘要
    pub(crate) fn selected_snapshot_summary(&self) -> Option<&SnapshotSummary> {
        if self.tab != Tab::Backups {
            return None;
        }
        self.backup_rows.get(self.backup_selected)
    }

    /// 刷新当前页签的行数据
    pub(crate) fn refresh_tab(&mut self) {
        let server = self.view.current().map(|s| s.name.clone());
        if self.tab == Tab::Backups {
            self.tab_rows.clear();
            self.load_backups();
        } else if self.tab == Tab::Mods {
            self.rebuild_mod_rows();
        } else {
            self.tab_rows = self.source.tab_rows(self.tab, server.as_deref());
        }
        if !self.filter.is_empty()
            && !self.filter.focused()
            && self.filter_match_count(self.filter.text()) == 0
        {
            self.filter.clear();
        }
        self.clamp_row_selected();
        if self.tab == Tab::Backups {
            self.clamp_backup_selected();
        }
    }

    /// 由全部 Mod 行按当前内部视图重建通用行表（保持原选中文件）
    pub(crate) fn rebuild_mod_rows(&mut self) {
        let selected_file = self
            .tab_rows
            .get(self.row_selected)
            .and_then(|row| row.id.clone());
        self.tab_rows = if self.mods_view == ModView::Uninstalled {
            self.uninstalled_mods
                .iter()
                .map(|row| RowItem {
                    title: row.file.clone(),
                    detail: row.reason.clone(),
                    id: Some(row.file.clone()),
                })
                .collect()
        } else if self.mods_view == ModView::Disabled {
            self.disabled_mods
                .iter()
                .map(|row| RowItem {
                    title: row.name.clone(),
                    detail: row.summary(self.lang),
                    id: Some(row.file.clone()),
                })
                .collect()
        } else {
            self.mod_rows
                .iter()
                .filter(|row| row.matches_view(self.mods_view))
                .map(|row| RowItem {
                    title: row.name.clone(),
                    detail: row.summary(self.lang),
                    id: Some(row.file.clone()),
                })
                .collect()
        };
        if let Some(file) = selected_file
            && let Some(index) = self
                .tab_rows
                .iter()
                .position(|row| row.id.as_deref() == Some(file.as_str()))
        {
            self.row_selected = index;
        }
        self.clamp_row_selected();
    }

    /// 为当前固定服务器请求 Mod 列表
    pub(crate) fn request_mods(&mut self) {
        let Some(server) = self.action_server_name() else {
            self.mods_loading = false;
            self.mods_error = None;
            self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
            return;
        };
        if self.source.request_mods(Some(&server)) {
            self.mods_loading = true;
            self.mods_error = None;
        } else {
            self.mods_loading = false;
        }
    }

    /// 打开某台服务器的固定 Mod 子页
    pub(crate) fn open_mods_for(&mut self, server: String) {
        self.mods_server = Some(server);
        self.mod_rows.clear();
        self.disabled_mods.clear();
        self.uninstalled_mods.clear();
        self.tab_rows.clear();
        self.mods_view = ModView::Enabled;
        self.mod_selection.clear();
        self.mods_loading = false;
        self.mods_error = None;
        self.row_selected = 0;
        self.mode = Mode::Normal;
        self.prefix.clear();
        self.filter.reset();
        if self.tab == Tab::Mods {
            self.refresh_tab();
            self.request_mods();
        } else {
            self.set_tab(Tab::Mods);
        }
    }

    /// 打开当前选中 Mod 的项目主页
    fn open_mod_homepage(&mut self) {
        if self.tab != Tab::Mods {
            self.set_toast(pick(
                self.lang,
                "请在 Mod 页打开项目主页",
                "open a mod homepage from the Mods page",
            ));
            return;
        }
        let Some(file) = self
            .tab_rows
            .get(self.row_selected)
            .and_then(|row| row.id.as_deref())
        else {
            self.set_toast(pick(self.lang, "请先选择 Mod", "select a mod first"));
            return;
        };
        let Some(homepage) = self
            .mod_rows
            .iter()
            .chain(self.disabled_mods.iter())
            .find(|row| row.file == file)
            .and_then(|row| row.homepage.clone())
        else {
            self.set_toast(pick(
                self.lang,
                "未识别该 Mod 的项目主页",
                "mod homepage is unknown",
            ));
            return;
        };
        self.external_request = Some(ExternalAction::OpenUrl(homepage));
    }

    /// 打开当前单选服务器的资源菜单（`v`）
    fn open_server_resources(&mut self) {
        if self.tab != Tab::Servers {
            self.set_toast(pick(
                self.lang,
                "请在服务器页按 v 查看资源",
                "press v on the Servers tab to view resources",
            ));
            return;
        }
        if self.selection.len() > 1 {
            self.set_toast(pick(
                self.lang,
                "请先单选一台服务器再查看资源",
                "select exactly one server before viewing resources",
            ));
            return;
        }
        let Some(server) = self
            .selection
            .iter()
            .next()
            .and_then(|&index| self.view.servers.get(index))
            .or_else(|| self.view.current())
            .map(|server| server.name.clone())
        else {
            self.set_toast(pick(self.lang, "未选择服务器", "no server selected"));
            return;
        };
        self.prefix.clear();
        self.modal = Some(Modal::ServerResources {
            server,
            selected: 0,
        });
    }

    /// 执行服务器资源菜单选择
    fn choose_server_resource(&mut self, server: String, resource: ServerResource) {
        match resource {
            ServerResource::Console => {
                if self.tab != Tab::Servers {
                    self.set_tab(Tab::Servers);
                }
                if let Some(index) = self.view.servers.iter().position(|s| s.name == server) {
                    self.set_selected_server(index);
                }
                self.focus_console();
                self.mode = Mode::Insert;
            }
            ServerResource::Backups => {
                if self.tab != Tab::Backups {
                    self.set_tab(Tab::Backups);
                }
                if let Some(index) = self.view.servers.iter().position(|s| s.name == server) {
                    self.select_backup_server(index);
                }
            }
            ServerResource::Mods => self.open_mods_for(server),
        }
    }

    /// Mod 页切换内部视图（上/下一个，或点击指定）
    pub(crate) fn set_mod_view(&mut self, view: ModView) {
        if self.tab != Tab::Mods || self.mods_view == view {
            return;
        }
        self.mods_view = view;
        self.row_selected = 0;
        self.rebuild_mod_rows();
    }

    fn cycle_mod_view(&mut self, forward: bool) {
        if self.tab != Tab::Mods {
            return;
        }
        let next = if forward {
            self.mods_view.next()
        } else {
            self.mods_view.prev()
        };
        self.set_mod_view(next);
    }

    /// Mod 页当前应操作的适配文件列表（多选优先，否则当前行）
    pub(crate) fn selected_mod_files(&self) -> Vec<String> {
        if self.tab != Tab::Mods {
            return Vec::new();
        }
        let selected: Vec<String> = self
            .tab_rows
            .iter()
            .filter(|row| {
                row.id
                    .as_deref()
                    .is_some_and(|file| self.mod_selection.contains(file))
            })
            .filter_map(|row| row.id.clone())
            .collect();
        if !selected.is_empty() {
            return selected;
        }
        self.selected_id(Tab::Mods).into_iter().collect()
    }

    /// Mod 页多选数量
    pub(crate) fn mod_selection_count(&self) -> usize {
        self.mod_selection.len()
    }

    /// 把行选中限制在有效范围内（过滤时也保持在可见项上）
    fn clamp_row_selected(&mut self) {
        if self.tab == Tab::Backups {
            self.clamp_backup_selected();
            return;
        }
        if self.tab == Tab::Servers || self.tab == Tab::Help {
            if self.row_selected >= self.tab_rows.len() {
                self.row_selected = self.tab_rows.len().saturating_sub(1);
            }
            return;
        }
        let indices = self.visible_row_indices();
        if indices.is_empty() {
            self.row_selected = self.row_selected.min(self.tab_rows.len().saturating_sub(1));
            return;
        }
        if !indices.contains(&self.row_selected) {
            self.row_selected = indices[0];
        }
    }

    /// 重新读取工作区快照（保留按名字的选中项，收藏置顶）
    pub(crate) fn reload_workspace(&mut self) {
        let selected = self.view.current().map(|s| s.name.clone());
        self.view = self.source.workspace();
        self.pin_favorites(selected.as_deref());
        if !self.filter.is_empty()
            && !self.filter.focused()
            && self.filter_match_count(self.filter.text()) == 0
        {
            self.filter.clear();
        }
        self.clamp_server_selected();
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

    #[cfg(test)]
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
        self.pin_favorites(selected.as_deref());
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
mod tests;
