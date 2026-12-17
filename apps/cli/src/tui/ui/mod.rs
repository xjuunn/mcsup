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

use crate::i18n::pick;
use crate::locale::Lang;
use crate::tui::app::{App, Pane};
use crate::tui::hit::{ClickTarget, HitMap};
use crate::tui::keys::{self, Mode};
use crate::tui::menu;
use crate::tui::tab::Tab;
use crate::tui::theme::Theme;
use crate::tui::widgets;

/// 帮助页 / 浮层里的键位概览
pub(crate) fn help_entries(lang: Lang) -> Vec<(&'static str, &'static str)> {
    vec![
        (
            "1-8 / Tab",
            crate::i18n::text(lang, "切换页签", "switch tabs"),
        ),
        (
            "j / k  ↑↓",
            crate::i18n::text(lang, "上移 / 下移", "move up / down"),
        ),
        (
            "g g / G",
            crate::i18n::text(lang, "到顶 / 到底", "go to top / bottom"),
        ),
        (
            "h / l",
            crate::i18n::text(lang, "聚焦列表 / 控制台", "focus list / console"),
        ),
        (
            "Enter",
            crate::i18n::text(lang, "打开 / 聚焦", "open / focus"),
        ),
        (
            "Space",
            crate::i18n::text(lang, "leader 菜单（which-key）", "leader menu (which-key)"),
        ),
        (
            "Space s/x/R",
            crate::i18n::text(lang, "启动 / 停止 / 重启", "start / stop / restart"),
        ),
        (
            "v",
            crate::i18n::text(lang, "多选模式", "multi-select mode"),
        ),
        (
            crate::i18n::text(lang, "底栏", "footer"),
            crate::i18n::text(lang, "每页独立动作菜单", "page-specific action menu"),
        ),
        ("/", crate::i18n::text(lang, "搜索", "search")),
        ("?", crate::i18n::text(lang, "帮助", "help")),
        ("q / Ctrl+C", crate::i18n::text(lang, "退出", "quit")),
    ]
}

/// 绘制整屏；同时重建本帧鼠标命中区
pub(crate) fn draw(frame: &mut Frame<'_>, app: &App, hits: &mut HitMap) {
    hits.clear();
    let theme = app.theme;
    let lang = app.lang();
    let area = frame.area();
    frame.render_widget(ratatui::widgets::Block::default().style(theme.text()), area);

    let rows = Layout::vertical([
        Constraint::Length(1), // 标题栏
        Constraint::Length(1), // 页签栏
        Constraint::Min(3),    // 主体
        Constraint::Length(1), // 状态 / 命令栏
    ])
    .split(area);

    widgets::header(frame, rows[0], theme, &app.view.name, lang);
    widgets::tab_bar(frame, rows[1], theme, app.tab, lang, hits);
    render_body(frame, rows[2], app, theme, hits);

    match app.mode {
        Mode::Search => widgets::command_bar(frame, rows[3], theme, '/', &app.search),
        _ => widgets::menu_bar(
            frame,
            rows[3],
            theme,
            app.mode,
            menu::items(app.tab),
            app.space_menu_open(),
            lang,
            app.toast.as_deref(),
            hits,
        ),
    }

    let wk = app.which_key();
    if !wk.is_empty() {
        let prefix = keys::keys_label(&app.prefix);
        widgets::which_key(frame, rows[2], theme, &prefix, &wk);
    }
    if app.help_open {
        widgets::help_overlay(frame, rows[2], theme, &help_entries(lang), lang);
    }
    if app.keymap_open {
        widgets::keymap_overlay(frame, rows[2], theme, app.mode, keys::all(), lang);
    }
    if app.help_open || app.keymap_open {
        hits.clear();
        hits.add(area, ClickTarget::Action(keys::Action::Back));
    }
    if app.modal.is_some() {
        hits.clear();
    }
    match &app.modal {
        Some(crate::tui::app::Modal::Form { form, .. }) => {
            widgets::form_modal(frame, area, theme, form, lang, hits);
        }
        Some(crate::tui::app::Modal::Confirm { dialog, .. }) => {
            widgets::confirm_modal(frame, area, theme, dialog, lang, hits);
        }
        Some(crate::tui::app::Modal::Picker { picker, .. }) => {
            widgets::picker_modal(frame, area, theme, picker, lang, hits);
        }
        Some(crate::tui::app::Modal::Info {
            title,
            body,
            scroll,
        }) => {
            widgets::info_modal(frame, area, theme, title, body, *scroll, lang, hits);
        }
        None => {}
    }

    // 角落统一看板：进度 / 加载态 / 提示 / 状态全部在此显示。
    // 仲裁：模态浮层、帮助 / 键位浮层是用户主动打开的焦点，优先级高于角标
    // （避免盖住正在操作的内容）；这些浮层未开时才画角标。
    if app.modal.is_none() && !app.help_open && !app.keymap_open && app.notice.is_busy() {
        widgets::notice_panel(frame, rows[2], theme, &app.notice, lang);
    }
}

/// 主体区
fn render_body(frame: &mut Frame<'_>, area: Rect, app: &App, theme: Theme, hits: &mut HitMap) {
    let lang = app.lang();
    match app.tab {
        Tab::Servers => render_servers(frame, area, app, theme, hits),
        Tab::Help => render_pairs(
            frame,
            area,
            theme,
            crate::i18n::text(lang, "帮助", "help"),
            &help_entries(lang),
            None,
            lang,
            hits,
        ),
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
                app.tab.label(lang),
                &rows,
                Some(app.row_selected),
                lang,
                hits,
            );
        }
    }
}

/// Servers 页：宽屏左右分栏（列表 + 控制台），窄屏只显示当前聚焦的一栏
fn render_servers(frame: &mut Frame<'_>, area: Rect, app: &App, theme: Theme, hits: &mut HitMap) {
    let lang = app.lang();
    let focus = if app.pane == Pane::Console {
        panes::PaneFocus::Detail
    } else {
        panes::PaneFocus::Primary
    };
    let layout = panes::responsive_split(area, focus, 38, 62);

    if let Some(list_area) = layout.primary {
        hits.add(list_area, ClickTarget::Action(keys::Action::Pane(0)));
        if app.view.servers.is_empty() {
            list::render_empty(frame, list_area, theme, app.pane == Pane::List, lang);
        } else {
            list::render(
                frame,
                list_area,
                theme,
                &app.view,
                &app.selection,
                app.pane == Pane::List,
                &app.notice,
                lang,
                hits,
            );
        }
    }

    if let Some(console_area) = layout.detail {
        hits.add(console_area, ClickTarget::Action(keys::Action::Pane(1)));
        let title = app.view.current().map_or_else(
            || pick(lang, "控制台", "console"),
            |s| {
                pick(
                    lang,
                    format!("控制台 · {} · {} · {}", s.name, s.origin, s.memory),
                    format!("console · {} · {} · {}", s.name, s.origin, s.memory),
                )
            },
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
            lang,
            hits,
        );
    }
}

/// 通用「主文本 + 说明」列表页（备份 / Java / 插件 / 配置 / 帮助）
#[allow(clippy::too_many_arguments)] // 渲染所需的独立参数多，打包结构体反而更绕
fn render_pairs(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    title: &str,
    rows: &[(&str, &str)],
    selected: Option<usize>,
    lang: Lang,
    hits: &mut HitMap,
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
                crate::i18n::text(lang, "（空）", "(empty)"),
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
    if selected.is_some() {
        for i in 0..rows.len() {
            let y = inner.y.saturating_add(u16::try_from(i).unwrap_or(u16::MAX));
            if y >= inner.bottom() {
                break;
            }
            hits.add(
                Rect::new(inner.x, y, inner.width, 1),
                ClickTarget::SelectRow(i),
            );
        }
    }
    frame.render_widget(Paragraph::new(lines), inner);
}
