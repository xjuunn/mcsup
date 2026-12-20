//! TUI 屏幕布局：标题栏 / 页签栏 / 主体 / 状态栏 / 浮层
//!
//! 只读 [`App`]。Servers 页是列表 + 控制台；其它页渲染各自的行数据。布局按宽度
//! 自适应，组件统一取自 [`super::widgets`]。

mod backup;
mod console;
mod list;
mod mods;
mod panes;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::i18n::pick;
use crate::locale::Lang;
use crate::tui::app::{App, Pane};
use crate::tui::hit::{ClickTarget, HitLayer, HitMap, row_rect};
use crate::tui::keys::{self, Mode};
use crate::tui::menu;
use crate::tui::render::RenderCtx;
use crate::tui::tab::Tab;
use crate::tui::widgets;

/// 帮助页 / 浮层里的键位概览
pub(crate) fn help_entries(lang: Lang) -> Vec<(&'static str, &'static str)> {
    vec![
        (
            "1-7 / Tab",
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
            crate::i18n::text(
                lang,
                "菜单（当前页 + 全局动作）",
                "menu (page + global actions)",
            ),
        ),
        (
            "Space ?",
            crate::i18n::text(lang, "键位帮助", "keymap help"),
        ),
        (
            "Space V",
            crate::i18n::text(lang, "视图子菜单", "view submenu"),
        ),
        (
            "V",
            crate::i18n::text(lang, "多选模式", "multi-select mode"),
        ),
        (
            "v",
            crate::i18n::text(lang, "服务器页查看资源", "server resources on Servers"),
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
    let mut ctx = RenderCtx { theme, lang, hits };
    widgets::tab_bar(frame, rows[1], &mut ctx, app.tab);
    let body = rows[2];
    let body_area = if app.tab == Tab::Help {
        body
    } else {
        let chunks = Layout::vertical([Constraint::Length(1), Constraint::Min(2)]).split(body);
        widgets::filter_bar(
            frame,
            chunks[0],
            &mut ctx,
            app.filter(),
            ClickTarget::PageFilter,
            None,
        );
        chunks[1]
    };
    render_body(frame, body_area, app, &mut ctx);

    widgets::menu_bar(frame, rows[3], &mut ctx, app.mode, app.toast.as_deref());

    if app.space_menu_open() {
        ctx.hits.begin_layer(HitLayer::Overlay);
        ctx.hits.add(area, ClickTarget::Escape);
        let menu_items = menu::panel_items_for(
            app.tab,
            app.backup_selection_count() > 0,
            app.mod_selection_count() > 0,
            lang,
        );
        widgets::menu_panel(frame, rows[2], &mut ctx, app.tab.label(lang), &menu_items);
    }

    let wk = app.which_key();
    if !wk.is_empty() {
        let prefix = keys::keys_label(&app.prefix);
        widgets::which_key(frame, rows[2], &mut ctx, &prefix, &wk);
    }
    if app.help_open {
        widgets::help_overlay(frame, rows[2], theme, &help_entries(lang), lang);
    }
    if app.keymap_open {
        widgets::keymap_overlay(frame, rows[2], theme, app.mode, keys::all(), lang);
    }
    if app.help_open || app.keymap_open {
        ctx.hits.begin_layer(HitLayer::Overlay);
        ctx.hits.add(area, ClickTarget::Action(keys::Action::Back));
    }
    if app.modal.is_some() {
        ctx.hits.begin_layer(HitLayer::Modal);
    }
    match &app.modal {
        Some(crate::tui::app::Modal::Form { form, .. }) => {
            widgets::form_modal(frame, area, &mut ctx, form);
        }
        Some(crate::tui::app::Modal::Confirm { dialog, .. }) => {
            widgets::confirm_modal(frame, area, &mut ctx, dialog);
        }
        Some(crate::tui::app::Modal::Checklist { checklist, .. }) => {
            widgets::checklist_modal(frame, area, &mut ctx, checklist);
        }
        Some(crate::tui::app::Modal::Picker { picker, .. }) => {
            widgets::picker_modal(frame, area, &mut ctx, picker);
        }
        Some(crate::tui::app::Modal::Info {
            title,
            body,
            scroll,
        }) => {
            widgets::info_modal(frame, area, &mut ctx, title, body, *scroll);
        }
        Some(crate::tui::app::Modal::ServerResources { server, selected }) => {
            mods::render_resource_modal(frame, area, &mut ctx, server, *selected);
        }
        None => {}
    }

    // 角落统一看板：进度 / 加载态 / 提示 / 状态全部在此显示。
    // 仲裁：模态浮层、帮助 / 键位浮层是用户主动打开的焦点，优先级高于角标
    // （避免盖住正在操作的内容）；这些浮层未开时才画角标。
    if app.modal.is_none() && !app.help_open && !app.keymap_open && app.notice.is_busy() {
        widgets::notice_panel(frame, rows[2], &mut ctx, &app.notice);
    }
}

/// 主体区
fn render_body(frame: &mut Frame<'_>, area: Rect, app: &App, ctx: &mut RenderCtx<'_>) {
    let lang = app.lang();
    match app.tab {
        Tab::Servers => render_servers(frame, area, app, ctx),
        Tab::Backups => backup::render(frame, area, app, ctx),
        Tab::Mods => mods::render(frame, area, app, ctx),
        Tab::Help => render_pairs(
            frame,
            area,
            ctx,
            crate::i18n::text(lang, "帮助", "help"),
            &help_entries(lang),
            None,
            None,
            None,
        ),
        _ => {
            let indices = app.visible_row_indices();
            let rows: Vec<(&str, &str)> = indices
                .iter()
                .filter_map(|&i| app.tab_rows.get(i))
                .map(|r| (r.title.as_str(), r.detail.as_str()))
                .collect();
            render_pairs(
                frame,
                area,
                ctx,
                app.tab.label(lang),
                &rows,
                Some(app.row_selected),
                Some(&indices),
                Some(&app.row_scroll),
            );
        }
    }
}

/// Servers 页：宽屏左右分栏（列表 + 控制台），窄屏只显示当前聚焦的一栏
fn render_servers(frame: &mut Frame<'_>, area: Rect, app: &App, ctx: &mut RenderCtx<'_>) {
    let lang = app.lang();
    let theme = ctx.theme;
    let focus = if app.pane == Pane::Console {
        panes::PaneFocus::Detail
    } else {
        panes::PaneFocus::Primary
    };
    let split = panes::responsive_split(area, focus, 38, 62);
    let (list_area, console_area) = if app.sidebar_hidden {
        (None, Some(area))
    } else if app.maximized {
        match app.pane {
            Pane::List => (Some(area), None),
            Pane::Console => (None, Some(area)),
        }
    } else {
        (split.primary, split.detail)
    };

    let indices = app.visible_server_indices();
    if let Some(list_area) = list_area {
        ctx.hits
            .add(list_area, ClickTarget::Action(keys::Action::Pane(0)));
        if app.view.servers.is_empty() {
            list::render_empty(frame, list_area, theme, app.pane == Pane::List, lang);
        } else {
            let title = if app.filter.is_empty() {
                pick(lang, "服务器", "servers").clone()
            } else {
                pick(
                    lang,
                    format!(
                        "服务器 · {}/{} · {}",
                        indices.len(),
                        app.view.servers.len(),
                        app.filter.text()
                    ),
                    format!(
                        "servers · {}/{} · {}",
                        indices.len(),
                        app.view.servers.len(),
                        app.filter.text()
                    ),
                )
            };
            list::render(
                frame,
                list_area,
                ctx,
                &app.view,
                &indices,
                &app.server_scroll,
                &app.favorites,
                &app.selection,
                app.compact_columns,
                app.pane == Pane::List,
                &title,
                &app.notice,
            );
        }
    }

    if let Some(console_area) = console_area {
        ctx.hits
            .add(console_area, ClickTarget::Action(keys::Action::Pane(1)));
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
            ctx,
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
#[allow(clippy::too_many_arguments)]
fn render_pairs(
    frame: &mut Frame<'_>,
    area: Rect,
    ctx: &mut RenderCtx<'_>,
    title: &str,
    rows: &[(&str, &str)],
    selected: Option<usize>,
    row_indices: Option<&[usize]>,
    scroll: Option<&widgets::ListScrollState>,
) {
    let theme = ctx.theme;
    let lang = ctx.lang;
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
    let selected_pos = selected.and_then(|actual| {
        row_indices.map_or_else(
            || (actual < rows.len()).then_some(actual),
            |indices| indices.iter().position(|&index| index == actual),
        )
    });
    let height = usize::from(inner.height);
    let (offset, end) = match (scroll, selected_pos) {
        (Some(scroll), Some(pos)) => scroll.window(rows.len(), pos, height),
        _ => (0, rows.len().min(height)),
    };
    let visible_rows = &rows[offset..end];
    let primary_w = widgets::max_width(rows.iter().map(|(p, _)| *p));
    let lines: Vec<Line<'_>> = visible_rows
        .iter()
        .enumerate()
        .map(|(row, (primary, detail))| {
            let actual = row_indices.map_or(offset + row, |indices| indices[offset + row]);
            let is_sel = selected == Some(actual);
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
        for (row, _) in visible_rows.iter().enumerate() {
            let Some(rect) = row_rect(inner, row, 0) else {
                break;
            };
            let actual = row_indices.map_or(offset + row, |indices| indices[offset + row]);
            ctx.hits.add(rect, ClickTarget::SelectRow(actual));
        }
    }
    frame.render_widget(Paragraph::new(lines), inner);
}
