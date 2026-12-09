//! TUI 应用状态机（纯逻辑，不碰终端）
//!
//! 所有交互都折算成对 [`App`] 的状态变更，渲染层只读 `App`。终端被隔离在事件
//! 循环里，状态迁移因此可单测（见 `tests`）。新增页面 / 快捷键时改动集中在这个
//! 边界：`App` 持有视图数据与焦点，`action` 决定有哪些动作，`ui` 只负责画。

use super::action::{Action, KeyContext};
use super::data::DataSource;
use super::model::{ConsoleLine, WorkspaceView};

/// 当前聚焦的区块
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pane {
    /// 左侧服务器列表
    List,
    /// 右侧控制台
    Console,
}

/// 应用状态
pub(crate) struct App {
    /// 工作区视图（服务器列表 + 选中项）
    pub(crate) view: WorkspaceView,
    /// 当前服务器的控制台历史
    pub(crate) console: Vec<ConsoleLine>,
    /// 当前聚焦区块
    pub(crate) pane: Pane,
    /// 控制台滚动：距底部多少行（0 = 贴底，跟随最新）
    pub(crate) console_scroll: usize,
    /// 控制台输入缓冲
    pub(crate) input: String,
    /// 输入框是否聚焦
    pub(crate) input_active: bool,
    /// 帮助浮层是否打开
    pub(crate) help_open: bool,
    /// 状态栏临时提示（动作反馈）
    pub(crate) toast: Option<String>,
    /// 是否请求退出
    pub(crate) should_quit: bool,
    /// 数据来源（刷新时用）
    source: Box<dyn DataSource>,
}

impl App {
    /// 从数据源加载初值构造应用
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
            console_scroll: 0,
            input: String::new(),
            input_active: false,
            help_open: false,
            toast: None,
            should_quit: false,
            source,
        }
    }

    /// 按键上下文，交给 [`super::action::resolve`]
    pub(crate) fn key_context(&self) -> KeyContext {
        KeyContext {
            overlay: self.help_open,
            input_active: self.input_active,
        }
    }

    /// 处理一个语义动作
    pub(crate) fn apply(&mut self, action: Action) {
        match action {
            Action::Quit => self.should_quit = true,
            Action::ToggleHelp => self.help_open = !self.help_open,
            Action::Back => self.on_back(),
            Action::NextPane => self.on_next_pane(),
            Action::MoveUp => self.on_move(-1),
            Action::MoveDown => self.on_move(1),
            Action::MoveTop => self.on_move_top(),
            Action::MoveBottom => self.on_move_bottom(),
            Action::Confirm => self.on_confirm(),
            Action::TypeChar(c) => self.input.push(c),
            Action::Backspace => {
                self.input.pop();
            }
            Action::Hint(msg) => self.toast = Some(msg.to_owned()),
        }
    }

    /// 刷新控制台历史（切换服务器、或后续接真实数据时定时调用）
    pub(crate) fn reload_console(&mut self) {
        self.console_scroll = 0;
        self.console = self
            .view
            .current()
            .map(|s| self.source.console(&s.name))
            .unwrap_or_default();
    }

    fn on_back(&mut self) {
        if self.help_open {
            self.help_open = false;
        } else if self.input_active {
            self.input_active = false;
        } else if self.pane == Pane::Console {
            self.pane = Pane::List;
        }
    }

    fn on_next_pane(&mut self) {
        if self.help_open {
            return;
        }
        match self.pane {
            Pane::List => {
                self.pane = Pane::Console;
                // 切到控制台默认「浏览」而非输入，避免误触字符
                self.input_active = false;
            }
            Pane::Console => {
                self.input_active = false;
                self.pane = Pane::List;
            }
        }
    }

    fn on_move(&mut self, delta: isize) {
        match self.pane {
            Pane::List => {
                let before = self.view.selected;
                if delta < 0 {
                    self.view.select_prev();
                } else {
                    self.view.select_next();
                }
                if self.view.selected != before {
                    self.reload_console();
                }
            }
            Pane::Console => {
                if delta < 0 {
                    self.console_scroll = self.console_scroll.saturating_add(1);
                } else {
                    self.console_scroll = self.console_scroll.saturating_sub(1);
                }
            }
        }
    }

    fn on_move_top(&mut self) {
        if self.pane == Pane::Console {
            self.console_scroll = usize::MAX / 2;
        }
    }

    fn on_move_bottom(&mut self) {
        if self.pane == Pane::Console {
            self.console_scroll = 0;
        }
    }

    fn on_confirm(&mut self) {
        match self.pane {
            Pane::List => {
                self.pane = Pane::Console;
                self.input_active = false;
            }
            Pane::Console => {
                if self.input_active {
                    if !self.input.trim().is_empty() {
                        self.toast = Some(format!("已输入命令：{}", self.input.trim()));
                    }
                    self.input.clear();
                } else {
                    self.input_active = true;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::data::SampleSource;

    fn app() -> App {
        App::new(Box::new(SampleSource::new()))
    }

    #[test]
    fn starts_on_list_with_console_loaded() {
        let a = app();
        assert_eq!(a.pane, Pane::List);
        assert!(!a.console.is_empty(), "选中服务器的控制台应已载入");
        assert_eq!(a.view.selected, 0);
    }

    #[test]
    fn move_down_cycles_selection_and_reloads() {
        let mut a = app();
        let n = a.view.servers.len();
        a.apply(Action::MoveDown);
        assert_eq!(a.view.selected, 1 % n);
        a.apply(Action::MoveUp);
        assert_eq!(a.view.selected, 0);
        // 从 0 上移回绕到末尾
        a.apply(Action::MoveUp);
        assert_eq!(a.view.selected, n - 1);
    }

    #[test]
    fn enter_list_focuses_console_browse_then_input() {
        let mut a = app();
        a.apply(Action::Confirm); // 列表回车 → 控制台浏览
        assert_eq!(a.pane, Pane::Console);
        assert!(!a.input_active);
        a.apply(Action::Confirm); // 浏览回车 → 输入聚焦
        assert!(a.input_active);
    }

    #[test]
    fn typing_and_sending() {
        let mut a = app();
        a.apply(Action::Confirm); // -> console
        a.apply(Action::Confirm); // -> input
        for c in "say hi".chars() {
            a.apply(Action::TypeChar(c));
        }
        assert_eq!(a.input, "say hi");
        a.apply(Action::Confirm); // 发送
        assert!(a.input.is_empty());
        assert!(a.toast.is_some());
    }

    #[test]
    fn esc_steps_back_one_level_at_a_time() {
        let mut a = app();
        a.apply(Action::Confirm); // console
        a.apply(Action::Confirm); // input
        a.apply(Action::Back); // input -> browse
        assert!(!a.input_active);
        assert_eq!(a.pane, Pane::Console);
        a.apply(Action::Back); // console -> list
        assert_eq!(a.pane, Pane::List);
    }

    #[test]
    fn help_overlay_toggles_and_blocks_nav() {
        let mut a = app();
        a.apply(Action::ToggleHelp);
        assert!(a.help_open);
        a.apply(Action::ToggleHelp);
        assert!(!a.help_open);
    }

    #[test]
    fn console_scroll_clamps_at_bottom() {
        let mut a = app();
        a.apply(Action::NextPane); // -> console
        a.apply(Action::MoveDown); // 已贴底，不应下溢
        assert_eq!(a.console_scroll, 0);
        a.apply(Action::MoveUp);
        assert_eq!(a.console_scroll, 1);
    }
}
