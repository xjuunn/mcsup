//! TUI 屏幕布局：把标题栏 / 状态栏 / 列表 / 控制台 / 浮层拼起来
//!
//! 只读 [`App`]，不修改状态。布局按终端宽度自适应：宽屏左右两栏（列表 + 控制台），
//! 窄屏上下堆叠。所有区块都用同一套 [`super::widgets`] 组件，保证风格一致。

mod console;
mod list;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};

use crate::tui::app::{App, Pane};
use crate::tui::theme::Theme;
use crate::tui::widgets;

/// 底部状态栏里展示的全局快捷键提示
const FOOTER_HINTS: &[(&str, &str)] = &[
    ("↑↓", "选择"),
    ("Enter", "进入/发送"),
    ("Tab", "切换面板"),
    ("?", "帮助"),
    ("q", "退出"),
];

/// 帮助浮层里的完整键位表（与 keymap 一致）
pub(crate) const HELP_ENTRIES: &[(&str, &str)] = &[
    ("↑ / ↓  j / k", "在列表或控制台中移动"),
    ("Home / End", "跳到顶部 / 底部"),
    ("Enter", "列表进入控制台；控制台聚焦/发送命令"),
    ("Tab", "在服务器列表与控制台之间切换"),
    ("Esc", "返回上一级（输入 → 浏览 → 列表）"),
    ("s / x / r", "启动 / 停止 / 重启（功能开发中）"),
    ("?", "打开 / 关闭本帮助"),
    ("q / Ctrl+C", "退出 mcsup tui"),
];

/// 绘制整屏
pub(crate) fn draw(frame: &mut Frame<'_>, app: &App, theme: Theme) {
    let area = frame.area();
    // 铺底色：整屏先刷一遍背景，避免组件间空隙露出终端默认色
    frame.render_widget(ratatui::widgets::Block::default().style(theme.text()), area);

    let rows = Layout::vertical([
        Constraint::Length(1), // 标题栏
        Constraint::Min(3),    // 主体
        Constraint::Length(1), // 状态栏
    ])
    .split(area);

    widgets::header(frame, rows[0], theme, &app.view.name);

    render_body(frame, rows[1], app, theme);

    widgets::footer(frame, rows[2], theme, FOOTER_HINTS, app.toast.as_deref());

    if app.help_open {
        widgets::help_overlay(frame, area, theme, HELP_ENTRIES);
    }
}

/// 主体区：宽屏左右分栏，窄屏上下堆叠
fn render_body(frame: &mut Frame<'_>, area: Rect, app: &App, theme: Theme) {
    let wide = area.width >= 80;
    let (list_area, console_area) = if wide {
        let cols = Layout::horizontal([Constraint::Percentage(38), Constraint::Percentage(62)])
            .split(area);
        (cols[0], cols[1])
    } else {
        let rows =
            Layout::vertical([Constraint::Percentage(45), Constraint::Percentage(55)]).split(area);
        (rows[0], rows[1])
    };

    // 列表
    if app.view.servers.is_empty() {
        list::render_empty(frame, list_area, theme, app.pane == Pane::List);
    } else {
        list::render(frame, list_area, theme, &app.view, app.pane == Pane::List);
    }

    // 控制台标题带上来源与内存，让详情信息在聚焦控制台时也能一眼看到
    let title = app.view.current().map_or_else(
        || "控制台".to_owned(),
        |s| format!("控制台 · {} · {} · {}", s.name, s.origin, s.memory),
    );
    console::render(
        frame,
        console_area,
        theme,
        &title,
        &app.console,
        app.console_scroll,
        &app.input,
        app.input_active,
        app.pane == Pane::Console,
    );
}
