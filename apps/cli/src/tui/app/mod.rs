//! TUI 应用状态机（纯逻辑，不碰终端）
//!
//! 按键由 [`super::keys`] 折算成语义 [`Action`]，`App` 只把动作变成状态变更；
//! 渲染层只读 `App`。`:` 命令经 [`super::command`] 解析。终端隔离在事件循环里，
//! 因此状态迁移可单测（见文末）。

use std::collections::BTreeSet;

use crossterm::event::{KeyCode, KeyModifiers};

use super::command::{self, Parsed};
use super::data::DataSource;
use super::keys::{self, Action, Chord, Mode, Resolve};
use super::model::{ConsoleLine, WorkspaceView};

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
    /// 请求退出
    pub(crate) should_quit: bool,
    /// 数据来源
    source: Box<dyn DataSource>,
}

impl App {
    /// 从数据源加载初值
    pub(crate) fn new(source: Box<dyn DataSource>) -> Self {
        let view = source.workspace();
        let console = view
            .current()
            .map(|s| source.console(&s.name))
            .unwrap_or_default();
        Self {
            view,
            console,
            pane: Pane::List,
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
            should_quit: false,
            source,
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
            Parsed::Run(id) => self.run_id(&id),
            Parsed::Unknown(word) => self.toast = Some(format!("未知命令：{word}")),
        }
    }

    /// 执行一个服务命令 id（骨架阶段只提示；接线时改这里调用 service）
    fn run_id(&mut self, id: &str) {
        let desc = command::desc_of(id).unwrap_or(id);
        self.toast = Some(format!("{desc}：功能接线中"));
    }

    /// 应用一个语义动作
    pub(crate) fn apply(&mut self, action: Action) {
        match action {
            Action::Quit => self.should_quit = true,
            Action::ToggleHelp => self.help_open = !self.help_open,
            Action::ToggleKeymap => self.keymap_open = !self.keymap_open,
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
            Action::NextPane => self.cycle_pane(true),
            Action::PrevPane => self.cycle_pane(false),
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

    fn cycle_pane(&mut self, forward: bool) {
        self.pane = match (self.pane, forward) {
            (Pane::List, true) | (Pane::Console, false) => Pane::Console,
            _ => Pane::List,
        };
    }

    fn on_move(&mut self, delta: isize, to_top: bool) {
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

    /// 刷新控制台历史（切换服务器 / 接真实数据时调用）
    pub(crate) fn reload_console(&mut self) {
        self.console_scroll = 0;
        self.console = self
            .view
            .current()
            .map(|s| self.source.console(&s.name))
            .unwrap_or_default();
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
        assert!(
            a.toast
                .as_deref()
                .unwrap_or_default()
                .contains("功能接线中")
        );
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
        assert!(
            a.toast
                .as_deref()
                .unwrap_or_default()
                .contains("功能接线中")
        );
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
}
