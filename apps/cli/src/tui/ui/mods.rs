//! Mod 页：固定服务器上下文、内部视图标签、列表与详情
//!
//! 事件入口只渲染 `App` 的状态并登记点击区域；数据与判定均来自模特层与
//! `App` 已计算好的 `ModRow`。

use ratatui::Frame;
use ratatui::layout::{Constraint, Flex, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

use crate::i18n::pick;
use crate::locale::Lang;
use crate::tui::app::App;
use crate::tui::hit::{ClickTarget, row_rect, span_rect};
use crate::tui::model::{ModFit, ModRisk, ModView, ServerResource};
use crate::tui::render::RenderCtx;
use crate::tui::widgets::{self, truncate};

const MARKER_WIDTH: usize = 2;
const RISK_WIDTH: usize = 8;
const FIT_WIDTH: usize = 8;
const VERSION_WIDTH: usize = 10;
const LOADERS_WIDTH: usize = 10;

struct ModColumns {
    name: usize,
    version: Option<usize>,
    loaders: Option<usize>,
    risk: usize,
    fit: Option<usize>,
}

fn mod_columns(width: usize, lang: Lang) -> ModColumns {
    let risk = widgets::dw(crate::i18n::text(lang, "风险", "risk"))
        .max(RISK_WIDTH.min(widgets::dw("blocking")))
        .min(width);
    let mut used = MARKER_WIDTH + 1 + risk;
    let mut fit = None;
    let mut version = None;
    let mut loaders = None;
    let name_min = 8usize;

    if width >= used + 1 + name_min + 1 + FIT_WIDTH {
        fit = Some(FIT_WIDTH);
        used += 1 + FIT_WIDTH;
    }
    if width >= used + 1 + name_min + 1 + VERSION_WIDTH {
        version = Some(VERSION_WIDTH);
        used += 1 + VERSION_WIDTH;
    }
    if width >= used + 1 + name_min + 1 + LOADERS_WIDTH {
        loaders = Some(LOADERS_WIDTH);
        used += 1 + LOADERS_WIDTH;
    }
    let name = width.saturating_sub(used + 1).max(1);
    ModColumns {
        name,
        version,
        loaders,
        risk,
        fit,
    }
}

fn fit_text(text: &str, width: usize) -> String {
    widgets::pad(&truncate(text, width), width)
}

fn push_col(spans: &mut Vec<Span<'static>>, text: &str, width: usize, style: Style) {
    if !spans.is_empty() {
        spans.push(Span::styled(" ", style));
    }
    spans.push(Span::styled(fit_text(text, width), style));
}

fn risk_style(risk: ModRisk, theme: crate::tui::theme::Theme) -> Style {
    let color = match risk {
        ModRisk::Ok => theme.running,
        ModRisk::Review => theme.starting,
        ModRisk::Blocking => theme.crashed,
    };
    Style::default().fg(color)
}

/// 绘制 Mod 页主体
pub(crate) fn render(frame: &mut Frame<'_>, area: Rect, app: &App, ctx: &mut RenderCtx<'_>) {
    let lang = ctx.lang;
    let theme = ctx.theme;
    let server = app.mods_server.as_deref().unwrap_or("—");
    let title = pick(lang, format!("Mod · {server}"), format!("mods · {server}"));
    let block = widgets::panel(theme, &title, true);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 {
        return;
    }

    let detail_height = if inner.height >= 11 { 6 } else { 0 };
    let chunks = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(detail_height),
    ])
    .split(inner);

    render_views(frame, chunks[0], app, ctx);
    render_status(frame, chunks[1], app, ctx);
    render_table(frame, chunks[2], app, ctx);
    if detail_height > 0 {
        render_detail(frame, chunks[3], app, ctx);
    }
}

fn render_views(frame: &mut Frame<'_>, area: Rect, app: &App, ctx: &mut RenderCtx<'_>) {
    let lang = ctx.lang;
    let theme = ctx.theme;
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut x = area.x;
    for view in ModView::ALL {
        let count = app
            .mod_rows
            .iter()
            .filter(|row| row.matches_view(view))
            .count();
        let text = format!(" {} {count} ", view.label(lang));
        let width = widgets::dw(&text);
        let selected = app.mods_view == view;
        let style = if selected {
            Style::default()
                .fg(theme.bg)
                .bg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.dim)
        };
        spans.push(Span::styled(text, style));
        spans.push(Span::raw(" "));
        if x < area.right() {
            let visible = width.min(area.right().saturating_sub(x) as usize);
            if visible > 0 {
                ctx.hits
                    .add(span_rect(x, area.y, visible), ClickTarget::ModView(view));
            }
        }
        x = x.saturating_add(u16::try_from(width + 1).unwrap_or(u16::MAX));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn render_status(frame: &mut Frame<'_>, area: Rect, app: &App, ctx: &mut RenderCtx<'_>) {
    let lang = ctx.lang;
    let theme = ctx.theme;
    let (text, style) = if app.mods_loading {
        (
            crate::i18n::text(lang, "加载中…", "loading…").to_owned(),
            Style::default().fg(theme.accent),
        )
    } else if let Some(err) = &app.mods_error {
        (err.clone(), Style::default().fg(theme.crashed))
    } else {
        let shown = app.tab_rows.len();
        let total = app.mod_rows.len();
        let mut text = pick(
            lang,
            format!("{} · 显示 {shown} / {total}", app.mods_view.label(lang)),
            format!("{} · showing {shown} / {total}", app.mods_view.label(lang)),
        );
        if app.mode == crate::tui::keys::Mode::Select {
            text.push_str(&pick(
                lang,
                format!(" · 已选 {}", app.mod_selection_count()),
                format!(" · {} selected", app.mod_selection_count()),
            ));
        }
        if app.mods_view == ModView::Updates
            && shown == 0
            && app.mod_rows.iter().all(|r| r.update.is_none())
        {
            text.push_str(&pick(
                lang,
                "（尚无更新信息，按 u 检查更新）",
                " (no update info yet, press u to check)",
            ));
        }
        (text, Style::default().fg(theme.dim))
    };
    frame.render_widget(Paragraph::new(Line::from(Span::styled(text, style))), area);
}

#[allow(clippy::too_many_lines)]
fn render_table(frame: &mut Frame<'_>, area: Rect, app: &App, ctx: &mut RenderCtx<'_>) {
    if area.height == 0 {
        return;
    }
    let lang = ctx.lang;
    let theme = ctx.theme;
    let indices = app.visible_row_indices();
    let cols = mod_columns(area.width as usize, lang);
    let header_style = Style::default().fg(theme.dim).add_modifier(Modifier::BOLD);
    let mut lines: Vec<Line<'static>> = Vec::new();

    if area.height >= 2 {
        let mut spans = Vec::new();
        push_col(&mut spans, "", MARKER_WIDTH, header_style);
        push_col(
            &mut spans,
            crate::i18n::text(lang, "名称", "name"),
            cols.name,
            header_style,
        );
        if let Some(width) = cols.version {
            push_col(
                &mut spans,
                crate::i18n::text(lang, "版本", "version"),
                width,
                header_style,
            );
        }
        if let Some(width) = cols.loaders {
            push_col(
                &mut spans,
                crate::i18n::text(lang, "加载器", "loaders"),
                width,
                header_style,
            );
        }
        push_col(
            &mut spans,
            crate::i18n::text(lang, "风险", "risk"),
            cols.risk,
            header_style,
        );
        if let Some(width) = cols.fit {
            push_col(
                &mut spans,
                crate::i18n::text(lang, "适配", "fit"),
                width,
                header_style,
            );
        }
        lines.push(Line::from(spans));
    }

    let header_rows = u16::from(area.height >= 2);
    let visible_h = area.height.saturating_sub(header_rows) as usize;
    let selected_pos = indices
        .iter()
        .position(|&i| i == app.row_selected)
        .unwrap_or(0);
    let offset = if visible_h == 0 || selected_pos < visible_h {
        0
    } else {
        selected_pos + 1 - visible_h
    };

    if indices.is_empty() {
        let hint = if app.mods_loading {
            crate::i18n::text(lang, "加载中…", "loading…")
        } else if app.mods_view == ModView::Issues {
            crate::i18n::text(lang, "（没有问题）", "(no issues)")
        } else {
            crate::i18n::text(lang, "（无 Mod）", "(no mods)")
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                hint,
                Style::default().fg(theme.dim),
            ))),
            Rect::new(area.x, area.y.saturating_add(header_rows), area.width, 1),
        );
        return;
    }

    for (pos, &actual) in indices.iter().enumerate().skip(offset).take(visible_h) {
        let Some(row) = app.tab_rows.get(actual) else {
            continue;
        };
        let Some(mod_row) = app
            .mod_rows
            .iter()
            .find(|entry| Some(entry.file.as_str()) == row.id.as_deref())
        else {
            continue;
        };
        let is_selected = actual == app.row_selected;
        let checked = row
            .id
            .as_deref()
            .is_some_and(|file| app.mod_selection.contains(file));
        let marker = if is_selected {
            "▸"
        } else if checked {
            "▪"
        } else {
            " "
        };
        let base = if is_selected {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else if checked {
            Style::default().fg(theme.accent)
        } else {
            Style::default().fg(theme.fg)
        };
        let mut spans = Vec::new();
        push_col(&mut spans, marker, MARKER_WIDTH, base);
        push_col(&mut spans, &mod_row.name, cols.name, base);
        if let Some(width) = cols.version {
            push_col(&mut spans, &mod_row.version, width, base);
        }
        if let Some(width) = cols.loaders {
            push_col(&mut spans, &mod_row.loaders, width, base);
        }
        push_col(
            &mut spans,
            mod_row.risk.label(lang),
            cols.risk,
            risk_style(mod_row.risk, theme),
        );
        if let Some(width) = cols.fit {
            let text = mod_row.fit.map_or("—", |fit| fit.label(lang));
            let fit_style = match mod_row.fit {
                Some(ModFit::Rejected) => Style::default().fg(theme.crashed),
                Some(ModFit::Unclear) => Style::default().fg(theme.starting),
                _ => base,
            };
            push_col(&mut spans, text, width, fit_style);
        }
        lines.push(Line::from(spans));

        let line_pos = u16::try_from(pos - offset).unwrap_or(u16::MAX);
        if let Some(hit_rect) = row_rect(area, usize::from(line_pos), header_rows) {
            ctx.hits.add(hit_rect, ClickTarget::SelectRow(actual));
        }
    }
    frame.render_widget(Paragraph::new(lines), area);
}

fn render_detail(frame: &mut Frame<'_>, area: Rect, app: &App, ctx: &mut RenderCtx<'_>) {
    let lang = ctx.lang;
    let theme = ctx.theme;
    let selected_id = app
        .tab_rows
        .get(app.row_selected)
        .and_then(|row| row.id.as_deref());
    let Some(entry) = app
        .mod_rows
        .iter()
        .find(|row| Some(row.file.as_str()) == selected_id)
    else {
        return;
    };
    let block = widgets::panel(
        theme,
        crate::i18n::text(lang, "Mod 详情", "mod details"),
        false,
    );
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 {
        return;
    }
    let width = inner.width as usize;
    let first_line = format!("{} · {} · {}", entry.name, entry.version, entry.file);
    let id = entry.mod_id.as_deref().unwrap_or("—");
    let java = entry
        .java
        .map_or_else(|| "—".to_owned(), |v| format!("{v}+"));
    let mc = if entry.mc.is_empty() {
        "—"
    } else {
        &entry.mc
    };
    let second_line = format!("id {id} · MC {mc} · Java {java} · {}", entry.loaders);
    let mut issues = Vec::new();
    if !entry.missing_deps.is_empty() {
        issues.push(pick(
            lang,
            format!("缺依赖: {}", entry.missing_deps.join(", ")),
            format!("missing deps: {}", entry.missing_deps.join(", ")),
        ));
    }
    if !entry.fit_issues.is_empty() {
        issues.push(entry.fit_issues.join("; "));
    }
    let risk = entry.risk.label(lang);
    let fit = entry.fit.map_or("—", |fit| fit.label(lang));
    let third_line = if issues.is_empty() {
        format!("{risk} · {fit}")
    } else {
        format!("{risk} · {fit} · {}", issues.join(" · "))
    };
    let mut parts = Vec::new();
    if !entry.dependencies.is_empty() {
        parts.push(pick(
            lang,
            format!("依赖: {}", entry.dependencies.join(", ")),
            format!("deps: {}", entry.dependencies.join(", ")),
        ));
    }
    if let Some(project) = &entry.project {
        parts.push(pick(
            lang,
            format!("项目 {project}"),
            format!("project {project}"),
        ));
    }
    if let Some(update) = &entry.update {
        parts.push(pick(
            lang,
            format!("可更新到 {update}"),
            format!("update to {update}"),
        ));
    }
    let fourth_line = parts.join(" · ");
    let detail_lines = vec![
        Line::from(Span::styled(
            truncate(&first_line, width),
            Style::default().fg(theme.fg).add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            truncate(&second_line, width),
            Style::default().fg(theme.dim),
        )),
        Line::from(Span::styled(
            truncate(&third_line, width),
            Style::default().fg(theme.dim),
        )),
        Line::from(Span::styled(
            truncate(&fourth_line, width),
            Style::default().fg(theme.accent_alt),
        )),
    ];
    frame.render_widget(Paragraph::new(detail_lines), inner);
}

/// 服务器资源菜单（控制台 / 备份 / Mod）：居中浮层
pub(crate) fn render_resource_modal(
    frame: &mut Frame<'_>,
    area: Rect,
    ctx: &mut RenderCtx<'_>,
    server: &str,
    selected: usize,
) {
    let lang = ctx.lang;
    let theme = ctx.theme;
    let width = area.width.saturating_sub(4).min(52);
    let height = u16::try_from(ServerResource::ALL.len() + 3)
        .unwrap_or(u16::MAX)
        .min(area.height);
    let vertical = Layout::vertical([Constraint::Length(height)]).flex(Flex::Center);
    let horizontal = Layout::horizontal([Constraint::Length(width)]).flex(Flex::Center);
    let popup = vertical.split(area)[0];
    let popup = horizontal.split(popup)[0];
    frame.render_widget(Clear, popup);
    let title = pick(
        lang,
        format!("资源 · {server}"),
        format!("resources · {server}"),
    );
    let block = widgets::panel(theme, &title, true);
    let inner = block.inner(popup);
    ctx.hits.add(popup, ClickTarget::Escape);
    let mut lines: Vec<Line<'static>> = Vec::new();
    for (i, resource) in ServerResource::ALL.iter().enumerate() {
        let is_selected = i == selected;
        let key = match resource {
            ServerResource::Console => "c",
            ServerResource::Backups => "b",
            ServerResource::Mods => "m",
        };
        let marker = if is_selected { "▸" } else { " " };
        let text = format!("{marker} {key}  {}", resource.label(lang));
        let style = if is_selected {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.fg)
        };
        lines.push(Line::from(vec![
            Span::styled(text, style),
            Span::styled(
                format!("  {}", resource.desc(lang)),
                Style::default().fg(theme.dim),
            ),
        ]));
        if let Some(rect) = row_rect(inner, i, 0) {
            ctx.hits.add(rect, ClickTarget::ResourceChoose(i));
        }
    }
    lines.push(Line::from(Span::styled(
        pick(
            lang,
            " j/k 选择 · Enter 打开 · Esc 关闭",
            " j/k select · Enter open · Esc close",
        ),
        Style::default().fg(theme.dim),
    )));
    frame.render_widget(Paragraph::new(lines).block(block), popup);
}
