//! TUI 屏幕布局：标题栏 / 页签栏 / 主体 / 状态栏 / 浮层
//!
//! 只读 [`App`]。Servers 页是列表 + 控制台；其它页渲染各自的行数据。布局按宽度
//! 自适应，组件统一取自 [`super::widgets`]。

mod console;
mod list;
mod panes;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::tui::app::{App, Pane};
use crate::tui::command;
use crate::tui::keys::{self, Mode};
use crate::tui::tab::Tab;
use crate::tui::theme::Theme;
use crate::tui::widgets;

/// 底部状态栏里的全局快捷键提示
const FOOTER_HINTS: &[(&str, &str)] = &[
    ("Space", "菜单"),
    ("1-8", "页签"),
    (":", "命令"),
    ("?", "帮助"),
    ("q", "退出"),
];

/// 帮助页 / 浮层里的键位概览
pub(crate) const HELP_ENTRIES: &[(&str, &str)] = &[
    ("1-8 / Tab", "切换页签"),
    ("j / k  ↑↓", "上移 / 下移"),
    ("g g / G", "到顶 / 到底"),
    ("h / l", "聚焦列表 / 控制台"),
    ("Enter", "打开 / 聚焦"),
    ("Space", "leader 菜单（which-key）"),
    ("Space s/x/R", "启动 / 停止 / 重启"),
    ("v", "多选模式"),
    (":", "命令模式"),
    ("/", "搜索"),
    ("?", "帮助"),
    ("q / Ctrl+C", "退出"),
];

/// 绘制整屏
pub(crate) fn draw(frame: &mut Frame<'_>, app: &App) {
    let theme = app.theme;
    let area = frame.area();
    frame.render_widget(ratatui::widgets::Block::default().style(theme.text()), area);

    let rows = Layout::vertical([
        Constraint::Length(1), // 标题栏
        Constraint::Length(1), // 页签栏
        Constraint::Min(3),    // 主体
        Constraint::Length(1), // 状态 / 命令栏
    ])
    .split(area);

    widgets::header(frame, rows[0], theme, &app.view.name);
    widgets::tab_bar(frame, rows[1], theme, app.tab);
    render_body(frame, rows[2], app, theme);

    match app.mode {
        Mode::Command => widgets::command_bar(frame, rows[3], theme, ':', &app.command_line),
        Mode::Search => widgets::command_bar(frame, rows[3], theme, '/', &app.search),
        _ => widgets::status_bar(
            frame,
            rows[3],
            theme,
            app.mode,
            FOOTER_HINTS,
            app.toast.as_deref(),
        ),
    }

    let wk = app.which_key();
    if !wk.is_empty() {
        let prefix = keys::keys_label(&app.prefix);
        widgets::which_key(frame, rows[2], theme, &prefix, &wk);
    }
    if app.mode == Mode::Command && !app.command_line.text().trim().is_empty() {
        let items = command::complete(app.command_line.text());
        widgets::completions(frame, rows[2], theme, &items);
    }

    if app.help_open {
        widgets::help_overlay(frame, rows[2], theme, HELP_ENTRIES);
    }
    if app.keymap_open {
        widgets::keymap_overlay(frame, rows[2], theme, app.mode, keys::all());
    }
    match &app.modal {
        Some(crate::tui::app::Modal::Form { form, .. }) => {
            widgets::form_modal(frame, area, theme, form);
        }
        Some(crate::tui::app::Modal::Confirm { dialog, .. }) => {
            widgets::confirm_modal(frame, area, theme, dialog);
        }
        Some(crate::tui::app::Modal::Picker { picker, .. }) => {
            widgets::picker_modal(frame, area, theme, picker);
        }
        Some(crate::tui::app::Modal::Info {
            title,
            body,
            scroll,
        }) => {
            widgets::info_modal(frame, area, theme, title, body, *scroll);
        }
        None => {}
    }

    // 角落统一看板：进度 / 加载态 / 提示 / 状态全部在此显示。
    // 仲裁：模态浮层、帮助 / 键位浮层是用户主动打开的焦点，优先级高于角标
    // （避免盖住正在操作的内容）；这些浮层未开时才画角标。
    if app.modal.is_none() && !app.help_open && !app.keymap_open && app.notice.is_busy() {
        widgets::notice_panel(frame, rows[2], theme, &app.notice);
    }
}

/// 主体区
fn render_body(frame: &mut Frame<'_>, area: Rect, app: &App, theme: Theme) {
    match app.tab {
        Tab::Servers => render_servers(frame, area, app, theme),
        Tab::Help => render_pairs(frame, area, theme, "帮助", HELP_ENTRIES, None),
        _ => {
            let rows: Vec<(&str, &str)> = app
                .tab_rows
                .iter()
                .map(|r| (r.title.as_str(), r.detail.as_str()))
                .collect();
            render_pairs(
                frame,
                area,
                theme,
                app.tab.label(),
                &rows,
                Some(app.row_selected),
            );
        }
    }
}

/// Servers 页：宽屏左右分栏（列表 + 控制台），窄屏只显示当前聚焦的一栏
fn render_servers(frame: &mut Frame<'_>, area: Rect, app: &App, theme: Theme) {
    let focus = if app.pane == Pane::Console {
        panes::PaneFocus::Detail
    } else {
        panes::PaneFocus::Primary
    };
    let layout = panes::responsive_split(area, area.width >= 80, focus, 38, 62);

    if let Some(list_area) = layout.primary {
        if app.view.servers.is_empty() {
            list::render_empty(frame, list_area, theme, app.pane == Pane::List);
        } else {
            list::render(
                frame,
                list_area,
                theme,
                &app.view,
                &app.selection,
                app.pane == Pane::List,
                &app.notice,
            );
        }
    }

    if let Some(console_area) = layout.detail {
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
            &app.console_scroll,
            &app.input,
            app.mode == Mode::Insert,
            app.pane == Pane::Console,
        );
    }
}

/// 通用「主文本 + 说明」列表页（备份 / Java / 插件 / 配置 / 帮助）
fn render_pairs(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    title: &str,
    rows: &[(&str, &str)],
    selected: Option<usize>,
) {
    let block = widgets::panel(theme, title, true);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 {
        return;
    }
    if rows.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "（空）",
                Style::default().fg(theme.dim),
            )))
            .centered(),
            inner,
        );
        return;
    }
    let primary_w = widgets::max_width(rows.iter().map(|(p, _)| *p));
    let lines: Vec<Line<'_>> = rows
        .iter()
        .enumerate()
        .map(|(i, (primary, detail))| {
            let is_sel = selected == Some(i);
            let marker = if is_sel { "▸" } else { " " };
            let primary_style = if is_sel {
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.fg).add_modifier(Modifier::BOLD)
            };
            Line::from(vec![
                Span::styled(
                    format!(" {marker} {}", widgets::pad(primary, primary_w)),
                    primary_style,
                ),
                Span::styled(format!("  {detail}"), Style::default().fg(theme.dim)),
            ])
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
}
