//! 键位注册表：模式、归一化按键、语义动作、绑定表、解析与 which-key
//!
//! 设计目标（见 `docs/tui.md` 的「快捷键架构」）：**键位是一张数据表**。分发
//! （[`resolve`]）、which-key（[`continuations`]）、帮助页都从同一份 [`BINDINGS`]
//! 派生。新增快捷键只需往表里加一行；事件循环、UI、which-key 不用改，因此少出错。
//!
//! 序列绑定天然支持 leader 与 `g` 前缀：`keys` 是多键切片，`resolve` 按前缀匹配，
//! 还有更长匹配就返回 [`Resolve::Pending`]，正好驱动 which-key。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::action_id::ActionId;
use crate::i18n::{BiText, bi};
use crate::locale::Lang;

/// 交互模式
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    /// 导航 / 操作
    Normal,
    /// 控制台 / 搜索输入
    Insert,
    /// 服务器多选
    Select,
    /// `/` 过滤
    Search,
}

impl Mode {
    /// 状态栏徽标文案
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Normal => "NORMAL",
            Self::Insert => "INSERT",
            Self::Select => "SELECT",
            Self::Search => "SEARCH",
        }
    }
}

/// 归一化按键：`(KeyCode, KeyModifiers)`，抹平平台差异
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Chord {
    /// 按键
    pub(crate) code: KeyCode,
    /// 修饰键
    pub(crate) mods: KeyModifiers,
}

impl Chord {
    /// 从终端事件归一化
    ///
    /// 字母的大小写已经体现在 `KeyCode::Char` 里，因此去掉 `SHIFT` 修饰，避免
    /// `Shift+r`（`Char('R')+SHIFT`）与 `Char('R')` 两种形态匹配不上。
    pub(crate) fn from_event(event: KeyEvent) -> Self {
        let mut mods = event.modifiers;
        let mut code = event.code;
        match code {
            // 部分终端把 Shift+Tab 发成 BackTab(+SHIFT/ALT) 或 Tab+SHIFT：
            // 统一归一成无修饰的 BackTab，才能命中 PrevTab 绑定
            KeyCode::Tab if mods.contains(KeyModifiers::SHIFT) => {
                code = KeyCode::BackTab;
                mods = KeyModifiers::empty();
            }
            KeyCode::BackTab => mods = KeyModifiers::empty(),
            KeyCode::Char(_) => mods.remove(KeyModifiers::SHIFT),
            _ => {}
        }
        Self { code, mods }
    }

    /// 面向用户的按键文案（帮助 / which-key）
    pub(crate) fn label(self) -> String {
        let mut s = String::new();
        if self.mods.contains(KeyModifiers::CONTROL) {
            s.push_str("Ctrl+");
        }
        if self.mods.contains(KeyModifiers::ALT) {
            s.push_str("Alt+");
        }
        match self.code {
            KeyCode::Char(' ') => s.push_str("Space"),
            KeyCode::Char(c) => s.push(c),
            KeyCode::Esc => s.push_str("Esc"),
            KeyCode::Enter => s.push_str("Enter"),
            KeyCode::Tab => s.push_str("Tab"),
            KeyCode::BackTab => s.push_str("Shift+Tab"),
            KeyCode::Up => s.push('↑'),
            KeyCode::Down => s.push('↓'),
            KeyCode::Left => s.push('←'),
            KeyCode::Right => s.push('→'),
            KeyCode::Home => s.push_str("Home"),
            KeyCode::End => s.push_str("End"),
            KeyCode::PageUp => s.push_str("PgUp"),
            KeyCode::PageDown => s.push_str("PgDn"),
            KeyCode::Backspace => s.push_str("Bksp"),
            KeyCode::Delete => s.push_str("Del"),
            other => {
                use std::fmt::Write as _;
                let _ = write!(s, "{other:?}");
            }
        }
        s
    }
}

/// 按键序列文案（`Space s`）
pub(crate) fn keys_label(keys: &[Chord]) -> String {
    keys.iter().map(|c| c.label()).collect::<Vec<_>>().join(" ")
}

/// 普通字符
pub(crate) const fn k(c: char) -> Chord {
    Chord {
        code: KeyCode::Char(c),
        mods: KeyModifiers::NONE,
    }
}

/// Ctrl + 字符
pub(crate) const fn ctrl(c: char) -> Chord {
    Chord {
        code: KeyCode::Char(c),
        mods: KeyModifiers::CONTROL,
    }
}

/// 命名键（Esc / Enter / Tab …）
pub(crate) const fn named(code: KeyCode) -> Chord {
    Chord {
        code,
        mods: KeyModifiers::NONE,
    }
}

/// Space（leader）
pub(crate) const SPACE: Chord = k(' ');

/// 语义动作：UI 动作 + 尚未接线的服务命令
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    /// 退出
    Quit,
    /// 帮助浮层
    ToggleHelp,
    /// 键位浏览器
    ToggleKeymap,
    /// 切换主题（循环）
    CycleTheme,
    /// 切换排序（循环 name/status/origin）
    CycleSort,
    /// 进入搜索
    EnterSearch,
    /// 搜索：下一个 / 上一个匹配项
    SearchNext,
    SearchPrev,
    /// 进入多选
    EnterSelect,
    /// 回退一级
    Back,
    /// 下一 / 上一页签
    NextTab,
    PrevTab,
    /// 直达第 N 个页签（1 起）
    Tab(usize),
    /// 直达第 N 个面板
    Pane(usize),
    /// 导航
    MoveUp,
    MoveDown,
    MoveTop,
    MoveBottom,
    HalfPageUp,
    HalfPageDown,
    /// 确认 / 打开
    Confirm,
    /// 多选操作
    SelectToggle,
    SelectAll,
    SelectCollapse,
    /// 打开控制台 / 聚焦输入
    OpenConsole,
    FocusInput,
    /// 打开当前服务器的资源查看菜单（备份 / Mod / 控制台）
    OpenServerResources,
    /// Mod 页切换视图（已安装 / 问题 / 可更新）
    NextModView,
    PrevModView,
    /// 复制 / 粘贴
    YankName,
    YankPath,
    PasteName,
    /// 收藏 / 跳到收藏
    ToggleFavorite,
    JumpFavorite,
    /// 跳转历史后退 / 前进
    JumpBack,
    JumpForward,
    /// 视图开关
    ToggleColumns,
    ToggleMaximize,
    ToggleSidebar,
    /// 服务命令（类型化动作 id）
    Run(ActionId),
}

/// 一条绑定：`mode` 下依次按 `keys` 触发 `action`
pub(crate) struct Binding {
    /// 生效模式
    pub(crate) mode: Mode,
    /// 按键序列（可多键）
    pub(crate) keys: &'static [Chord],
    /// 语义动作
    pub(crate) action: Action,
    /// 说明（which-key / 帮助）
    pub(crate) desc: BiText,
}

macro_rules! bind {
    ($mode:ident, [$($key:expr),+ $(,)?], $action:expr, $desc:expr) => {
        Binding {
            mode: Mode::$mode,
            keys: &[$($key),+],
            action: $action,
            desc: $desc,
        }
    };
}

/// 全部绑定（唯一事实源）
///
/// 顺序不影响匹配（`resolve` 按前缀扫描）；把常用的放前面便于阅读。
pub(crate) static BINDINGS: &[Binding] = &[
    // ---- 全局 / Normal ----
    bind!(Normal, [k('q')], Action::Quit, bi("退出", "quit")),
    bind!(
        Normal,
        [ctrl('c')],
        Action::Quit,
        bi("强制退出", "force quit")
    ),
    bind!(Normal, [k('?')], Action::ToggleHelp, bi("帮助", "help")),
    bind!(Normal, [k('/')], Action::EnterSearch, bi("搜索", "search")),
    bind!(
        Normal,
        [ctrl('n')],
        Action::SearchNext,
        bi("下一个匹配", "next match")
    ),
    bind!(
        Normal,
        [ctrl('p')],
        Action::SearchPrev,
        bi("上一个匹配", "previous match")
    ),
    bind!(
        Normal,
        [named(KeyCode::Esc)],
        Action::Back,
        bi("返回", "back")
    ),
    bind!(
        Normal,
        [named(KeyCode::Tab)],
        Action::NextTab,
        bi("下一页签", "next tab")
    ),
    bind!(
        Normal,
        [named(KeyCode::BackTab)],
        Action::PrevTab,
        bi("上一页签", "previous tab")
    ),
    bind!(
        Normal,
        [k(']')],
        Action::NextTab,
        bi("下一页签", "next tab")
    ),
    bind!(
        Normal,
        [k('[')],
        Action::PrevTab,
        bi("上一页签", "previous tab")
    ),
    bind!(
        Normal,
        [k('1')],
        Action::Tab(1),
        bi("页签：服务器", "tab: servers")
    ),
    bind!(
        Normal,
        [k('2')],
        Action::Tab(2),
        bi("页签：备份", "tab: backups")
    ),
    bind!(
        Normal,
        [k('3')],
        Action::Tab(3),
        bi("页签：Java", "tab: java")
    ),
    bind!(
        Normal,
        [k('4')],
        Action::Tab(4),
        bi("页签：远端", "tab: remotes")
    ),
    bind!(
        Normal,
        [k('5')],
        Action::Tab(5),
        bi("页签：插件", "tab: plugins")
    ),
    bind!(
        Normal,
        [k('6')],
        Action::Tab(6),
        bi("页签：配置", "tab: config")
    ),
    bind!(
        Normal,
        [k('7')],
        Action::Tab(7),
        bi("页签：帮助", "tab: help")
    ),
    bind!(
        Normal,
        [k('h')],
        Action::Pane(0),
        bi("聚焦列表", "focus list")
    ),
    bind!(
        Normal,
        [k('l')],
        Action::OpenConsole,
        bi("聚焦控制台", "focus console")
    ),
    // 导航
    bind!(Normal, [k('j')], Action::MoveDown, bi("下移", "move down")),
    bind!(Normal, [k('k')], Action::MoveUp, bi("上移", "move up")),
    bind!(
        Normal,
        [named(KeyCode::Down)],
        Action::MoveDown,
        bi("下移", "move down")
    ),
    bind!(
        Normal,
        [named(KeyCode::Up)],
        Action::MoveUp,
        bi("上移", "move up")
    ),
    bind!(
        Normal,
        [ctrl('d')],
        Action::HalfPageDown,
        bi("下半页", "half page down")
    ),
    bind!(
        Normal,
        [ctrl('u')],
        Action::HalfPageUp,
        bi("上半页", "half page up")
    ),
    bind!(
        Normal,
        [k('g'), k('g')],
        Action::MoveTop,
        bi("到顶", "go to top")
    ),
    bind!(
        Normal,
        [k('G')],
        Action::MoveBottom,
        bi("到底", "go to bottom")
    ),
    bind!(
        Normal,
        [named(KeyCode::Enter)],
        Action::Confirm,
        bi("打开", "open")
    ),
    bind!(
        Normal,
        [named(KeyCode::Left)],
        Action::PrevModView,
        bi("上一个视图", "previous view")
    ),
    bind!(
        Normal,
        [named(KeyCode::Right)],
        Action::NextModView,
        bi("下一个视图", "next view")
    ),
    bind!(
        Normal,
        [k('o')],
        Action::OpenConsole,
        bi("打开控制台", "open console")
    ),
    bind!(
        Normal,
        [k('i')],
        Action::FocusInput,
        bi("聚焦输入", "focus input")
    ),
    bind!(
        Normal,
        [k('v')],
        Action::OpenServerResources,
        bi("查看服务器资源", "view server resources")
    ),
    bind!(
        Normal,
        [k('V')],
        Action::EnterSelect,
        bi("多选", "multi-select")
    ),
    bind!(
        Normal,
        [k('y')],
        Action::YankName,
        bi("复制名称", "copy name")
    ),
    bind!(
        Normal,
        [k('Y')],
        Action::YankPath,
        bi("复制路径", "copy path")
    ),
    bind!(Normal, [k('p')], Action::PasteName, bi("粘贴", "paste")),
    bind!(
        Normal,
        [k('m')],
        Action::ToggleFavorite,
        bi("收藏/取消收藏", "toggle favorite")
    ),
    bind!(
        Normal,
        [k('\'')],
        Action::JumpFavorite,
        bi("跳到收藏", "jump to favorite")
    ),
    bind!(
        Normal,
        [ctrl('o')],
        Action::JumpBack,
        bi("跳转后退", "jump back")
    ),
    bind!(
        Normal,
        [ctrl('i')],
        Action::JumpForward,
        bi("跳转前进", "jump forward")
    ),
    // Select
    bind!(
        Select,
        [k('j')],
        Action::MoveDown,
        bi("扩展下移", "extend down")
    ),
    bind!(
        Select,
        [k('k')],
        Action::MoveUp,
        bi("扩展上移", "extend up")
    ),
    bind!(
        Select,
        [k('x')],
        Action::SelectToggle,
        bi("切换选中", "toggle selection")
    ),
    bind!(
        Select,
        [k('%')],
        Action::SelectAll,
        bi("全选", "select all")
    ),
    bind!(
        Select,
        [k(';')],
        Action::SelectCollapse,
        bi("收起", "collapse")
    ),
    bind!(
        Select,
        [named(KeyCode::Esc)],
        Action::Back,
        bi("清空选择", "clear selection")
    ),
    // ---- Space leader：高频动作平铺 ----
    bind!(
        Normal,
        [SPACE, k('f')],
        Action::EnterSearch,
        bi("过滤/查找", "filter / find")
    ),
    bind!(
        Normal,
        [SPACE, k('?')],
        Action::ToggleKeymap,
        bi("键位帮助", "keymap help")
    ),
    bind!(Normal, [SPACE, k('q')], Action::Quit, bi("退出", "quit")),
    // ---- Space 子菜单 ----
    // 备份
    bind!(
        Normal,
        [SPACE, k('B'), k('c')],
        Action::Run(ActionId::ServerBackupCreate),
        bi("备份：创建", "backups: create")
    ),
    bind!(
        Normal,
        [SPACE, k('B'), k('l')],
        Action::Run(ActionId::ServerBackupList),
        bi("备份：列表", "backups: list")
    ),
    bind!(
        Normal,
        [SPACE, k('B'), k('r')],
        Action::Run(ActionId::ServerBackupRestore),
        bi("备份：恢复", "backups: restore")
    ),
    bind!(
        Normal,
        [SPACE, k('B'), k('d')],
        Action::Run(ActionId::ServerBackupDelete),
        bi("备份：删除", "backups: delete")
    ),
    bind!(
        Normal,
        [SPACE, k('B'), k('v')],
        Action::Run(ActionId::ServerBackupVerify),
        bi("备份：校验", "backups: verify")
    ),
    bind!(
        Normal,
        [SPACE, k('B'), k('p')],
        Action::Run(ActionId::ServerBackupPrune),
        bi("备份：清理", "backups: prune")
    ),
    // Mod
    bind!(
        Normal,
        [SPACE, k('m'), k('l')],
        Action::Run(ActionId::ServerModList),
        bi("Mod：列表", "mods: list")
    ),
    bind!(
        Normal,
        [SPACE, k('m'), k('a')],
        Action::Run(ActionId::ServerModAdd),
        bi("Mod：添加", "mods: add")
    ),
    bind!(
        Normal,
        [SPACE, k('m'), k('r')],
        Action::Run(ActionId::ServerModRemove),
        bi("Mod：移除", "mods: remove")
    ),
    bind!(
        Normal,
        [SPACE, k('m'), k('D')],
        Action::Run(ActionId::ServerModDisable),
        bi("Mod：停用", "mods: disable")
    ),
    bind!(
        Normal,
        [SPACE, k('m'), k('u')],
        Action::Run(ActionId::ServerModUpdate),
        bi("Mod：更新", "mods: update")
    ),
    bind!(
        Normal,
        [SPACE, k('m'), k('o')],
        Action::Run(ActionId::ServerModOutdated),
        bi("Mod：过时", "mods: outdated")
    ),
    bind!(
        Normal,
        [SPACE, k('m'), k('f')],
        Action::Run(ActionId::ServerModFix),
        bi("Mod：修复", "mods: fix")
    ),
    // Java
    bind!(
        Normal,
        [SPACE, k('j'), k('l')],
        Action::Run(ActionId::JavaList),
        bi("Java：列表", "java: list")
    ),
    bind!(
        Normal,
        [SPACE, k('j'), k('s')],
        Action::Run(ActionId::JavaScan),
        bi("Java：扫描", "java: scan")
    ),
    bind!(
        Normal,
        [SPACE, k('j'), k('i')],
        Action::Run(ActionId::JavaInstall),
        bi("Java：安装", "java: install")
    ),
    bind!(
        Normal,
        [SPACE, k('j'), k('u')],
        Action::Run(ActionId::JavaUninstall),
        bi("Java：卸载", "java: uninstall")
    ),
    // Remote
    bind!(
        Normal,
        [SPACE, k('r'), k('l')],
        Action::Run(ActionId::RemoteList),
        bi("远端：列表", "remotes: list")
    ),
    bind!(
        Normal,
        [SPACE, k('r'), k('c')],
        Action::Run(ActionId::RemoteConnect),
        bi("远端：连接", "remotes: connect")
    ),
    bind!(
        Normal,
        [SPACE, k('r'), k('s')],
        Action::Run(ActionId::RemoteStatus),
        bi("远端：状态", "remotes: status")
    ),
    bind!(
        Normal,
        [SPACE, k('r'), k('p')],
        Action::Run(ActionId::RemotePing),
        bi("远端：ping", "remotes: ping")
    ),
    bind!(
        Normal,
        [SPACE, k('r'), k('d')],
        Action::Run(ActionId::RemoteDisconnect),
        bi("远端：断开", "remotes: disconnect")
    ),
    bind!(
        Normal,
        [SPACE, k('r'), k('v')],
        Action::Run(ActionId::RemoteRevoke),
        bi("远端：撤销", "remotes: revoke")
    ),
    bind!(
        Normal,
        [SPACE, k('r'), k('r')],
        Action::Run(ActionId::RemoteReconnect),
        bi("远端：重连", "remotes: reconnect")
    ),
    // Workspace
    bind!(
        Normal,
        [SPACE, k('w'), k('i')],
        Action::Run(ActionId::WorkspaceInit),
        bi("工作区：初始化", "workspaces: init")
    ),
    bind!(
        Normal,
        [SPACE, k('w'), k('l')],
        Action::Run(ActionId::WorkspaceList),
        bi("工作区：列表", "workspaces: list")
    ),
    bind!(
        Normal,
        [SPACE, k('w'), k('u')],
        Action::Run(ActionId::WorkspaceUse),
        bi("工作区：切换", "workspaces: use")
    ),
    bind!(
        Normal,
        [SPACE, k('w'), k('r')],
        Action::Run(ActionId::WorkspaceRemove),
        bi("工作区：删除", "workspaces: remove")
    ),
    bind!(
        Normal,
        [SPACE, k('w'), k('d')],
        Action::Run(ActionId::WorkspaceDoctor),
        bi("工作区：体检", "workspaces: doctor")
    ),
    // Plugin（代表性子集，其余按同法扩展）
    bind!(
        Normal,
        [SPACE, k('P'), k('l')],
        Action::Run(ActionId::PluginList),
        bi("插件：列表", "plugins: list")
    ),
    bind!(
        Normal,
        [SPACE, k('P'), k('i')],
        Action::Run(ActionId::PluginInstall),
        bi("插件：安装", "plugins: install")
    ),
    bind!(
        Normal,
        [SPACE, k('P'), k('u')],
        Action::Run(ActionId::PluginUpdate),
        bi("插件：更新", "plugins: update")
    ),
    bind!(
        Normal,
        [SPACE, k('P'), k('k')],
        Action::Run(ActionId::PluginRollback),
        bi("插件：回滚", "plugins: rollback")
    ),
    bind!(
        Normal,
        [SPACE, k('P'), k('e')],
        Action::Run(ActionId::PluginEnable),
        bi("插件：启用", "plugins: enable")
    ),
    bind!(
        Normal,
        [SPACE, k('P'), k('D')],
        Action::Run(ActionId::PluginDisable),
        bi("插件：停用", "plugins: disable")
    ),
    bind!(
        Normal,
        [SPACE, k('P'), k('s')],
        Action::Run(ActionId::PluginStart),
        bi("插件：启动", "plugins: start")
    ),
    bind!(
        Normal,
        [SPACE, k('P'), k('x')],
        Action::Run(ActionId::PluginStop),
        bi("插件：停止", "plugins: stop")
    ),
    bind!(
        Normal,
        [SPACE, k('P'), k('t')],
        Action::Run(ActionId::PluginStatus),
        bi("插件：状态", "plugins: status")
    ),
    bind!(
        Normal,
        [SPACE, k('P'), k('c')],
        Action::Run(ActionId::PluginCall),
        bi("插件：调用", "plugins: call")
    ),
    bind!(
        Normal,
        [SPACE, k('P'), k('S')],
        Action::Run(ActionId::PluginSetup),
        bi("插件：配置", "plugins: setup")
    ),
    bind!(
        Normal,
        [SPACE, k('P'), k('g')],
        Action::Run(ActionId::PluginGrant),
        bi("插件：授权", "plugins: grant")
    ),
    bind!(
        Normal,
        [SPACE, k('P'), k('v')],
        Action::Run(ActionId::PluginRevoke),
        bi("插件：撤销", "plugins: revoke")
    ),
    bind!(
        Normal,
        [SPACE, k('P'), k('V')],
        Action::Run(ActionId::PluginVerify),
        bi("插件：校验", "plugins: verify")
    ),
    bind!(
        Normal,
        [SPACE, k('P'), k('L')],
        Action::Run(ActionId::PluginLogs),
        bi("插件：日志", "plugins: logs")
    ),
    bind!(
        Normal,
        [SPACE, k('P'), k('X')],
        Action::Run(ActionId::PluginRemove),
        bi("插件：卸载", "plugins: remove")
    ),
    // Goto（`g` 前缀同款，两段）
    bind!(
        Normal,
        [SPACE, k('g'), k('s')],
        Action::Pane(0),
        bi("跳转：服务器", "goto: servers")
    ),
    bind!(
        Normal,
        [SPACE, k('g'), k('d')],
        Action::Pane(1),
        bi("跳转：详情/控制台", "goto: detail/console")
    ),
    bind!(
        Normal,
        [SPACE, k('g'), k('b')],
        Action::Run(ActionId::ServerBackupList),
        bi("跳转：备份", "goto: backups")
    ),
    bind!(
        Normal,
        [SPACE, k('g'), k('j')],
        Action::Run(ActionId::JavaList),
        bi("跳转：Java", "goto: java")
    ),
    bind!(
        Normal,
        [SPACE, k('g'), k('p')],
        Action::Run(ActionId::PluginList),
        bi("跳转：插件", "goto: plugins")
    ),
    bind!(
        Normal,
        [SPACE, k('g'), k('r')],
        Action::Run(ActionId::RemoteList),
        bi("跳转：远端", "goto: remotes")
    ),
    // View
    bind!(
        Normal,
        [SPACE, k('v'), k('t')],
        Action::CycleTheme,
        bi("视图：切换主题", "view: cycle theme")
    ),
    bind!(
        Normal,
        [SPACE, k('v'), k('s')],
        Action::CycleSort,
        bi("视图：切换排序", "view: cycle sort")
    ),
    bind!(
        Normal,
        [SPACE, k('v'), k('c')],
        Action::ToggleColumns,
        bi("视图：列开关", "view: toggle columns")
    ),
    bind!(
        Normal,
        [SPACE, k('v'), k('z')],
        Action::ToggleMaximize,
        bi("视图：最大化面板", "view: maximize panel")
    ),
    bind!(
        Normal,
        [SPACE, k('v'), k('h')],
        Action::ToggleSidebar,
        bi("视图：隐藏侧栏", "view: hide sidebar")
    ),
    // Config
    bind!(
        Normal,
        [SPACE, k('C'), k('s')],
        Action::Run(ActionId::ConfigShow),
        bi("配置：查看", "config: show")
    ),
    bind!(
        Normal,
        [SPACE, k('C'), k('e')],
        Action::Run(ActionId::ConfigSet),
        bi("配置：设置", "config: set")
    ),
    bind!(
        Normal,
        [SPACE, k('C'), k('u')],
        Action::Run(ActionId::ConfigUnset),
        bi("配置：重置", "config: unset")
    ),
    bind!(
        Normal,
        [SPACE, k('C'), k('E')],
        Action::Run(ActionId::ConfigEdit),
        bi("配置：编辑", "config: edit")
    ),
    // 跳转前缀 `g`
    bind!(
        Normal,
        [k('g'), k('s')],
        Action::Pane(0),
        bi("跳转：服务器", "goto: servers")
    ),
    bind!(
        Normal,
        [k('g'), k('b')],
        Action::Run(ActionId::ServerBackupList),
        bi("跳转：备份", "goto: backups")
    ),
    bind!(
        Normal,
        [k('g'), k('j')],
        Action::Run(ActionId::JavaList),
        bi("跳转：Java", "goto: java")
    ),
    bind!(
        Normal,
        [k('g'), k('r')],
        Action::Run(ActionId::RemoteList),
        bi("跳转：远端", "goto: remotes")
    ),
];

/// 子菜单前缀 → 组名（供 which-key 标注，leaf 绑定只给具体动作说明）
static MENUS: &[(Mode, &[Chord], BiText)] = &[
    (Mode::Normal, &[SPACE], bi("Space", "Space")),
    (Mode::Normal, &[SPACE, k('B')], bi("备份", "backup")),
    (Mode::Normal, &[SPACE, k('m')], bi("Mod", "Mod")),
    (Mode::Normal, &[SPACE, k('j')], bi("Java", "Java")),
    (Mode::Normal, &[SPACE, k('r')], bi("远端", "remotes")),
    (Mode::Normal, &[SPACE, k('w')], bi("工作区", "workspaces")),
    (Mode::Normal, &[SPACE, k('P')], bi("插件", "plugins")),
    (Mode::Normal, &[SPACE, k('g')], bi("跳转", "goto")),
    (Mode::Normal, &[SPACE, k('v')], bi("视图", "view")),
    (Mode::Normal, &[SPACE, k('C')], bi("配置", "config")),
    (Mode::Normal, &[k('g')], bi("跳转", "goto")),
];

/// 解析结果
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Resolve {
    /// 命中完整序列
    Execute(Action),
    /// 命中前缀，还有更长的序列（继续等键 / which-key）
    Pending,
    /// 没有匹配
    None,
}

/// 在 `mode` 下，给定已按的前缀与这次按键，解析出动作或继续等待
pub(crate) fn resolve(mode: Mode, prefix: &[Chord], chord: Chord) -> Resolve {
    let mut seq: Vec<Chord> = prefix.to_vec();
    seq.push(chord);
    let mut pending = false;
    for b in BINDINGS.iter().filter(|b| b.mode == mode) {
        if b.keys.len() < seq.len() {
            continue;
        }
        if b.keys[..seq.len()] == seq[..] {
            if b.keys.len() == seq.len() {
                return Resolve::Execute(b.action);
            }
            pending = true;
        }
    }
    if pending {
        Resolve::Pending
    } else {
        Resolve::None
    }
}

/// 某个前缀下的可续键与说明（which-key）
pub(crate) fn continuations(
    mode: Mode,
    prefix: &[Chord],
    lang: Lang,
) -> Vec<(Chord, &'static str)> {
    let mut out: Vec<(Chord, &'static str)> = Vec::new();
    for b in BINDINGS.iter().filter(|b| b.mode == mode) {
        if b.keys.len() <= prefix.len() || b.keys[..prefix.len()] != *prefix {
            continue;
        }
        let next = b.keys[prefix.len()];
        if out.iter().any(|(c, _)| *c == next) {
            continue;
        }
        let mut child: Vec<Chord> = prefix.to_vec();
        child.push(next);
        let label = menu_label(mode, &child, lang).unwrap_or_else(|| b.desc.get(lang));
        out.push((next, label));
    }
    out
}

/// 某前缀若是子菜单，返回组名
fn menu_label(mode: Mode, prefix: &[Chord], lang: Lang) -> Option<&'static str> {
    MENUS
        .iter()
        .find(|(m, keys, _)| *m == mode && *keys == prefix)
        .map(|(_, _, label)| label.get(lang))
}

/// 全部绑定（供帮助页按模式列出）
pub(crate) fn all() -> &'static [Binding] {
    BINDINGS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(ch: char) -> Chord {
        k(ch)
    }

    #[test]
    fn single_key_resolves() {
        assert_eq!(
            resolve(Mode::Normal, &[], c('q')),
            Resolve::Execute(Action::Quit)
        );
        assert_eq!(resolve(Mode::Normal, &[], c(':')), Resolve::None);
    }

    #[test]
    fn leader_sequence_pends_then_executes() {
        // Space 是前缀
        assert_eq!(resolve(Mode::Normal, &[], SPACE), Resolve::Pending);
        // Space m 仍是前缀
        assert_eq!(resolve(Mode::Normal, &[SPACE], c('m')), Resolve::Pending);
        // Space m l 命中
        assert_eq!(
            resolve(Mode::Normal, &[SPACE, c('m')], c('l')),
            Resolve::Execute(Action::Run(ActionId::ServerModList))
        );
    }

    #[test]
    fn unknown_chord_returns_none() {
        assert_eq!(resolve(Mode::Normal, &[], c('Z')), Resolve::None);
    }

    #[test]
    fn which_key_lists_continuations() {
        let items = continuations(Mode::Normal, &[SPACE], Lang::Zh);
        assert!(items.iter().any(|(k, d)| *k == c('m') && *d == "Mod"));
        assert!(items.iter().any(|(k, d)| *k == c('B') && *d == "备份"));
        let en = continuations(Mode::Normal, &[SPACE], Lang::En);
        assert!(en.iter().any(|(k, d)| *k == c('m') && *d == "Mod"));
    }

    #[test]
    fn shift_tab_normalizes_to_backtab() {
        // 终端常见两种形态：BackTab(+SHIFT) 与 Tab+SHIFT
        for event in [
            KeyEvent::new(KeyCode::BackTab, KeyModifiers::NONE),
            KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT),
            KeyEvent::new(KeyCode::Tab, KeyModifiers::SHIFT),
        ] {
            let chord = Chord::from_event(event);
            assert_eq!(chord.code, KeyCode::BackTab);
            assert_eq!(
                resolve(Mode::Normal, &[], chord),
                Resolve::Execute(Action::PrevTab)
            );
        }
    }

    #[test]
    fn shift_letters_normalize() {
        // Shift+G 的 KeyEvent 是 Char('G')+SHIFT，归一化后应与 Char('G') 匹配
        let ev = KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT);
        let chord = Chord::from_event(ev);
        assert_eq!(
            resolve(Mode::Normal, &[], chord),
            Resolve::Execute(Action::MoveBottom)
        );
    }
}
