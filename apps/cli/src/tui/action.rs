//! 语义动作与键盘映射
//!
//! 按键先被折算成**语义动作**（[`Action`]），再由 [`super::app::App`] 按当前
//! 上下文（焦点在哪块、是否弹出帮助、是否在输入）解释。这样：
//!
//! - 全局快捷键集中在一处（[`resolve`]），新增/改键只改这里；
//! - 判定与终端无关、纯函数，可单测（见文末）；
//! - 组件只认 `Action`，不认具体按键，后续换键位不影响渲染与状态。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// 一次按键在当前上下文里的语义
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    /// 退出 TUI
    Quit,
    /// 打开 / 关闭帮助浮层
    ToggleHelp,
    /// 返回：关闭浮层，或从控制台输入焦点退回列表
    Back,
    /// 切换到下一块（列表 ↔ 控制台）
    NextPane,
    /// 光标上移
    MoveUp,
    /// 光标下移
    MoveDown,
    /// 跳到顶部 / 最早一行
    MoveTop,
    /// 跳到底部 / 最新一行
    MoveBottom,
    /// 确认（列表里聚焦控制台；控制台输入里发送）
    Confirm,
    /// 输入一个字符（仅输入框聚焦时有意义）
    TypeChar(char),
    /// 退格
    Backspace,
    /// 占位动作：功能尚未接入，仅在状态栏提示
    Hint(&'static str),
}

/// 解析按键时的上下文
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct KeyContext {
    /// 帮助浮层是否打开（打开时只有退出/关闭类按键生效）
    pub(crate) overlay: bool,
    /// 控制台输入框是否聚焦（聚焦时普通字符进入输入缓冲）
    pub(crate) input_active: bool,
}

/// 把一次按键折算成语义动作；无意义按键返回 `None`
///
/// 规则按优先级：全局（退出）→ 浮层层（关闭）→ 输入层（字符 / 退格 / 发送）
/// → 导航层（移动 / 切块 / 命令键）。
pub(crate) fn resolve(key: KeyEvent, ctx: KeyContext) -> Option<Action> {
    // 1. 全局：Ctrl+C 永远可退出
    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
        return Some(Action::Quit);
    }

    // 2. 帮助浮层打开：只响应关闭与退出，其余吞掉，避免误操作
    if ctx.overlay {
        return match key.code {
            KeyCode::Esc | KeyCode::Char('?') => Some(Action::ToggleHelp),
            KeyCode::Char('q') => Some(Action::Quit),
            _ => None,
        };
    }

    // 3. 输入框聚焦：字符与退格进入输入缓冲，Enter 发送，Esc 失焦
    if ctx.input_active {
        return match key.code {
            KeyCode::Char(c) => Some(Action::TypeChar(c)),
            KeyCode::Backspace => Some(Action::Backspace),
            KeyCode::Enter => Some(Action::Confirm),
            KeyCode::Esc => Some(Action::Back),
            KeyCode::Tab => Some(Action::NextPane),
            KeyCode::Up => Some(Action::MoveUp),
            KeyCode::Down => Some(Action::MoveDown),
            _ => None,
        };
    }

    // 4. 导航 / 命令层（列表或控制台浏览态）
    match key.code {
        KeyCode::Char('q') => Some(Action::Quit),
        KeyCode::Char('?') => Some(Action::ToggleHelp),
        KeyCode::Esc => Some(Action::Back),
        KeyCode::Tab | KeyCode::BackTab => Some(Action::NextPane),
        KeyCode::Up | KeyCode::Char('k') => Some(Action::MoveUp),
        KeyCode::Down | KeyCode::Char('j') => Some(Action::MoveDown),
        KeyCode::PageUp | KeyCode::Home => Some(Action::MoveTop),
        KeyCode::PageDown | KeyCode::End => Some(Action::MoveBottom),
        KeyCode::Enter => Some(Action::Confirm),
        // 命令键：功能尚未接入，给一条状态栏提示，也让帮助页与键位表对齐
        KeyCode::Char('s') => Some(Action::Hint("启动服务器：功能开发中")),
        KeyCode::Char('x') => Some(Action::Hint("停止服务器：功能开发中")),
        KeyCode::Char('r') => Some(Action::Hint("重启服务器：功能开发中")),
        KeyCode::Char('/') => Some(Action::Hint("命令过滤：功能开发中")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    #[test]
    fn ctrl_c_always_quits() {
        assert_eq!(
            resolve(ctrl('c'), KeyContext::default()),
            Some(Action::Quit)
        );
        // 输入聚焦、浮层打开时同样可退出
        assert_eq!(
            resolve(
                ctrl('c'),
                KeyContext {
                    input_active: true,
                    overlay: true
                }
            ),
            Some(Action::Quit)
        );
    }

    #[test]
    fn overlay_swallows_navigation() {
        let ctx = KeyContext {
            overlay: true,
            input_active: false,
        };
        assert_eq!(resolve(key(KeyCode::Esc), ctx), Some(Action::ToggleHelp));
        assert_eq!(
            resolve(key(KeyCode::Char('?')), ctx),
            Some(Action::ToggleHelp)
        );
        // 打开浮层时下移不应生效
        assert_eq!(resolve(key(KeyCode::Down), ctx), None);
    }

    #[test]
    fn input_focus_types_and_sends() {
        let ctx = KeyContext {
            input_active: true,
            overlay: false,
        };
        assert_eq!(
            resolve(key(KeyCode::Char('q')), ctx),
            Some(Action::TypeChar('q'))
        );
        assert_eq!(
            resolve(key(KeyCode::Backspace), ctx),
            Some(Action::Backspace)
        );
        assert_eq!(resolve(key(KeyCode::Enter), ctx), Some(Action::Confirm));
        assert_eq!(resolve(key(KeyCode::Esc), ctx), Some(Action::Back));
    }

    #[test]
    fn navigation_layer_maps_commands() {
        let ctx = KeyContext::default();
        assert_eq!(resolve(key(KeyCode::Down), ctx), Some(Action::MoveDown));
        assert_eq!(
            resolve(key(KeyCode::Char('j')), ctx),
            Some(Action::MoveDown)
        );
        assert_eq!(resolve(key(KeyCode::Tab), ctx), Some(Action::NextPane));
        assert_eq!(resolve(key(KeyCode::Enter), ctx), Some(Action::Confirm));
        assert!(matches!(
            resolve(key(KeyCode::Char('s')), ctx),
            Some(Action::Hint(_))
        ));
    }
}
