//! Mod 页：固定服务器上下文、内部视图标签、列表与详情
//!
//! 事件入口只渲染 `App` 的状态并登记点击区域；数据与判定均来自模特层与
//! `App` 已计算好的 `ModRow`。

use ratatui::Frame;
use ratatui::layout::{Constraint, Flex, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph, Wrap};

use crate::i18n::pick;
use crate::locale::Lang;
use crate::tui::app::App;
use crate::tui::hit::{ClickTarget, row_rect, span_rect};
use crate::tui::model::{ModFit, ModRisk, ModView, ServerResource};
use crate::tui::render::RenderCtx;
use crate::tui::widgets::{self, truncate};

const MARKER_WIDTH: usize = 2;
const NAME_MIN: usize = 8;
const NAME_MAX: usize = 48;
const VERSION_MIN: usize = 6;
const VERSION_MAX: usize = 20;
const LOADERS_MIN: usize = 6;
const LOADERS_MAX: usize = 18;
const RISK_MAX: usize = 12;
const FIT_MIN: usize = 8;
const FIT_MAX: usize = 12;

struct ModColumns {
    name: usize,
    version: Option<usize>,
    loaders: Option<usize>,
    risk: usize,
    fit: Option<usize>,
}

#[allow(clippy::too_many_lines)]
fn mod_columns(width: usize, lang: Lang, name_nat: usize) -> ModColumns {
    let risk_min = widgets::dw(crate::i18n::text(lang, "风险", "risk"))
        .max(widgets::dw(crate::i18n::text(lang, "不可用", "blocking")));
    let header_name = widgets::dw(crate::i18n::text(lang, "名称", "name"));
    let name_desired = name_nat.max(header_name).clamp(NAME_MIN, NAME_MAX);
    let mut show_version = true;
    let mut show_loaders = true;
    let mut show_fit = true;
    loop {
        let optionals =
            usize::from(show_version) + usize::from(show_loaders) + usize::from(show_fit);
        let gaps = 2 + optionals;
        let min_total = MARKER_WIDTH
            + gaps
            + NAME_MIN
            + risk_min
            + usize::from(show_version) * VERSION_MIN
            + usize::from(show_loaders) * LOADERS_MIN
            + usize::from(show_fit) * FIT_MIN;
        if min_total <= width {
            break;
        }
        if show_fit {
            show_fit = false;
        } else if show_loaders {
            show_loaders = false;
        } else if show_version {
            show_version = false;
        } else {
            break;
        }
    }
    let optionals = usize::from(show_version) + usize::from(show_loaders) + usize::from(show_fit);
    let gaps = 2 + optionals;
    let avail = width.saturating_sub(MARKER_WIDTH + gaps);
    let other_mins = risk_min
        + usize::from(show_version) * VERSION_MIN
        + usize::from(show_loaders) * LOADERS_MIN
        + usize::from(show_fit) * FIT_MIN;
    let name = if avail > other_mins {
        name_desired.min(avail - other_mins).max(1)
    } else {
        1.min(avail)
    };
    let remaining = avail.saturating_sub(name);
    let mut mins = Vec::new();
    let mut maxs = Vec::new();
    if show_version {
        mins.push(VERSION_MIN);
        maxs.push(VERSION_MAX);
    }
    if show_loaders {
        mins.push(LOADERS_MIN);
        maxs.push(LOADERS_MAX);
    }
    mins.push(risk_min);
    maxs.push(RISK_MAX);
    if show_fit {
        mins.push(FIT_MIN);
        maxs.push(FIT_MAX);
    }
    let mut widths = mins.clone();
    let mut extra = remaining.saturating_sub(mins.iter().sum::<usize>());
    while extra > 0 {
        let mut progressed = false;
        for i in 0..widths.len() {
            if extra == 0 {
                break;
            }
            if widths[i] < maxs[i] {
                widths[i] += 1;
                extra -= 1;
                progressed = true;
            }
        }
        if !progressed {
            break;
        }
    }
    let mut idx = 0;
    let version = if show_version {
        let width = widths[idx];
        idx += 1;
        Some(width)
    } else {
        None
    };
    let loaders = if show_loaders {
        let width = widths[idx];
        idx += 1;
        Some(width)
    } else {
        None
    };
    let risk = widths[idx];
    idx += 1;
    let fit = if show_fit { Some(widths[idx]) } else { None };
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

    let detail_height = if inner.height >= 10 { 6 } else { 0 };
    let chunks = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(detail_height),
    ])
    .split(inner);

    render_views(frame, chunks[0], app, ctx);
    render_table(frame, chunks[1], app, ctx);
    if detail_height > 0 {
        render_detail(frame, chunks[2], app, ctx);
    }
}

fn render_views(frame: &mut Frame<'_>, area: Rect, app: &App, ctx: &mut RenderCtx<'_>) {
    let lang = ctx.lang;
    let theme = ctx.theme;
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut x = area.x;
    for view in ModView::ALL {
        let count = match view {
            ModView::Enabled => app.mod_rows.len(),
            ModView::Disabled => app.disabled_mods.len(),
            ModView::Uninstalled => app.uninstalled_mods.len(),
            _ => app
                .mod_rows
                .iter()
                .filter(|row| row.matches_view(view))
                .count(),
        };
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
    if app.mode == crate::tui::keys::Mode::Select && app.mod_selection_count() > 0 {
        spans.push(Span::styled(
            pick(
                lang,
                format!(" 已选 {}", app.mod_selection_count()),
                format!(" {} selected", app.mod_selection_count()),
            ),
            Style::default().fg(theme.accent_alt),
        ));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn empty_table_hint(
    app: &App,
    lang: Lang,
    theme: crate::tui::theme::Theme,
    view: ModView,
    width: usize,
) -> (String, Style) {
    if app.mods_loading {
        (
            crate::i18n::text(lang, "加载中…", "loading…").to_owned(),
            Style::default().fg(theme.accent),
        )
    } else if let Some(err) = &app.mods_error {
        (truncate(err, width), Style::default().fg(theme.crashed))
    } else if !app.filter.is_empty() {
        (
            crate::i18n::text(lang, "（无匹配）", "(no matches)").to_owned(),
            Style::default().fg(theme.dim),
        )
    } else if view == ModView::Disabled {
        (
            crate::i18n::text(lang, "（没有已停用 Mod）", "(no disabled mods)").to_owned(),
            Style::default().fg(theme.dim),
        )
    } else if view == ModView::Uninstalled {
        (
            crate::i18n::text(lang, "（没有未安装项）", "(no uninstalled items)").to_owned(),
            Style::default().fg(theme.dim),
        )
    } else if view == ModView::Issues {
        (
            crate::i18n::text(lang, "（没有问题）", "(no issues)").to_owned(),
            Style::default().fg(theme.dim),
        )
    } else if view == ModView::Updates {
        let text = if app.mod_rows.iter().all(|r| r.update.is_none()) {
            crate::i18n::text(
                lang,
                "（尚无更新信息，按 u 检查更新）",
                "(no update info yet, press u to check)",
            )
        } else {
            crate::i18n::text(lang, "（没有可更新项）", "(no updates)")
        };
        (text.to_owned(), Style::default().fg(theme.dim))
    } else {
        (
            crate::i18n::text(lang, "（无 Mod）", "(no mods)").to_owned(),
            Style::default().fg(theme.dim),
        )
    }
}

#[allow(clippy::too_many_lines)]
fn render_table(frame: &mut Frame<'_>, area: Rect, app: &App, ctx: &mut RenderCtx<'_>) {
    if area.height == 0 {
        return;
    }
    let indices = app.visible_row_indices();
    if app.mods_view == ModView::Uninstalled {
        render_uninstalled_table(frame, area, app, ctx, &indices);
        return;
    }
    let lang = ctx.lang;
    let theme = ctx.theme;
    let source_rows = if app.mods_view == ModView::Disabled {
        &app.disabled_mods
    } else {
        &app.mod_rows
    };
    let name_nat = source_rows
        .iter()
        .map(|row| widgets::dw(&row.name))
        .max()
        .unwrap_or(0);
    let cols = mod_columns(area.width as usize, lang, name_nat);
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
    let (offset, end) = app
        .row_scroll
        .window(indices.len(), selected_pos, visible_h);

    if indices.is_empty() {
        let (hint, style) = empty_table_hint(app, lang, theme, app.mods_view, area.width as usize);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(hint, style))),
            Rect::new(area.x, area.y.saturating_add(header_rows), area.width, 1),
        );
        return;
    }

    for (line_pos, &actual) in indices[offset..end].iter().enumerate() {
        let Some(row) = app.tab_rows.get(actual) else {
            continue;
        };
        let Some(mod_row) = source_rows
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
        let missing = !mod_row.missing_deps.is_empty();
        let risk_text = if missing {
            pick(lang, "缺依赖", "missing")
        } else {
            mod_row.risk.label(lang).to_owned()
        };
        let risk = if missing {
            Style::default()
                .fg(theme.crashed)
                .add_modifier(Modifier::BOLD)
        } else {
            risk_style(mod_row.risk, theme)
        };
        push_col(&mut spans, &risk_text, cols.risk, risk);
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

        let line_pos = u16::try_from(line_pos).unwrap_or(u16::MAX);
        if let Some(hit_rect) = row_rect(area, usize::from(line_pos), header_rows) {
            ctx.hits.add(hit_rect, ClickTarget::SelectRow(actual));
        }
    }
    frame.render_widget(Paragraph::new(lines), area);
}

fn render_uninstalled_table(
    frame: &mut Frame<'_>,
    area: Rect,
    app: &App,
    ctx: &mut RenderCtx<'_>,
    indices: &[usize],
) {
    let lang = ctx.lang;
    let theme = ctx.theme;
    let header_style = Style::default().fg(theme.dim).add_modifier(Modifier::BOLD);
    let file_nat = indices
        .iter()
        .filter_map(|&index| app.tab_rows.get(index))
        .map(|row| widgets::dw(&row.title))
        .max()
        .unwrap_or(0);
    let header_file = widgets::dw(crate::i18n::text(lang, "文件", "file"));
    let header_reason = widgets::dw(crate::i18n::text(lang, "原因", "reason"));
    let avail = (area.width as usize).saturating_sub(MARKER_WIDTH + 2);
    let file_w = file_nat
        .max(header_file)
        .clamp(8, 36)
        .min(avail.saturating_sub(header_reason.max(8)))
        .max(1);
    let reason_w = avail.saturating_sub(file_w);
    let mut lines: Vec<Line<'static>> = Vec::new();
    if area.height >= 2 {
        let mut spans = Vec::new();
        push_col(&mut spans, "", MARKER_WIDTH, header_style);
        push_col(
            &mut spans,
            crate::i18n::text(lang, "文件", "file"),
            file_w,
            header_style,
        );
        push_col(
            &mut spans,
            crate::i18n::text(lang, "原因", "reason"),
            reason_w,
            header_style,
        );
        lines.push(Line::from(spans));
    }
    let header_rows = u16::from(area.height >= 2);
    let visible_h = area.height.saturating_sub(header_rows) as usize;
    let selected_pos = indices
        .iter()
        .position(|&index| index == app.row_selected)
        .unwrap_or(0);
    let (offset, end) = app
        .row_scroll
        .window(indices.len(), selected_pos, visible_h);
    if indices.is_empty() {
        let (hint, style) =
            empty_table_hint(app, lang, theme, ModView::Uninstalled, area.width as usize);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(hint, style))),
            Rect::new(area.x, area.y.saturating_add(header_rows), area.width, 1),
        );
        return;
    }
    for (line_pos, &actual) in indices[offset..end].iter().enumerate() {
        let Some(row) = app.tab_rows.get(actual) else {
            continue;
        };
        let selected = actual == app.row_selected;
        let base = if selected {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.fg)
        };
        let reason_style = if selected {
            base
        } else {
            Style::default().fg(theme.dim)
        };
        let marker = if selected { "▸" } else { " " };
        let mut spans = Vec::new();
        push_col(&mut spans, marker, MARKER_WIDTH, base);
        push_col(&mut spans, &row.title, file_w, base);
        push_col(&mut spans, &row.detail, reason_w, reason_style);
        lines.push(Line::from(spans));
        let line_pos = u16::try_from(line_pos).unwrap_or(u16::MAX);
        if let Some(hit_rect) = row_rect(area, usize::from(line_pos), header_rows) {
            ctx.hits.add(hit_rect, ClickTarget::SelectRow(actual));
        }
    }
    frame.render_widget(Paragraph::new(lines), area);
}

fn render_uninstalled_detail(
    frame: &mut Frame<'_>,
    area: Rect,
    app: &App,
    ctx: &mut RenderCtx<'_>,
    selected_id: Option<&str>,
) {
    let lang = ctx.lang;
    let theme = ctx.theme;
    let Some(file) = selected_id else {
        return;
    };
    let Some(entry) = app.uninstalled_mods.iter().find(|row| row.file == file) else {
        return;
    };
    let block = widgets::panel(
        theme,
        crate::i18n::text(lang, "未安装详情", "not installed details"),
        false,
    );
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 {
        return;
    }
    let lines = vec![
        Line::from(Span::styled(
            truncate(&entry.file, inner.width as usize),
            Style::default().fg(theme.fg).add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            truncate(&entry.reason, inner.width as usize),
            Style::default().fg(theme.dim),
        )),
    ];
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

#[allow(clippy::too_many_lines)]
fn render_detail(frame: &mut Frame<'_>, area: Rect, app: &App, ctx: &mut RenderCtx<'_>) {
    let lang = ctx.lang;
    let theme = ctx.theme;
    let selected_id = app
        .tab_rows
        .get(app.row_selected)
        .and_then(|row| row.id.as_deref());
    if app.mods_view == ModView::Uninstalled {
        render_uninstalled_detail(frame, area, app, ctx, selected_id);
        return;
    }
    let source_rows = if app.mods_view == ModView::Disabled {
        &app.disabled_mods
    } else {
        &app.mod_rows
    };
    let Some(entry) = source_rows
        .iter()
        .find(|row| Some(row.file.as_str()) == selected_id)
    else {
        return;
    };
    let title = if app.mods_view == ModView::Disabled {
        crate::i18n::text(lang, "已停用 Mod 详情", "disabled mod details")
    } else {
        crate::i18n::text(lang, "Mod 详情", "mod details")
    };
    let block = widgets::panel(theme, title, false);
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
    if !entry.missing_deps.is_empty() {
        if app.mods_view == ModView::Disabled {
            parts.push(pick(lang, "Space e 启用", "Space e enable"));
        } else {
            parts.push(pick(lang, "Space p 补全依赖", "Space p resolve deps"));
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn used_width(cols: &ModColumns) -> usize {
        let optionals = usize::from(cols.version.is_some())
            + usize::from(cols.loaders.is_some())
            + usize::from(cols.fit.is_some());
        let gaps = 2 + optionals;
        MARKER_WIDTH
            + gaps
            + cols.name
            + cols.version.unwrap_or(0)
            + cols.loaders.unwrap_or(0)
            + cols.risk
            + cols.fit.unwrap_or(0)
    }

    #[test]
    fn columns_cap_name_and_share_remaining_width() {
        let wide = mod_columns(120, Lang::Zh, 100);
        assert_eq!(wide.name, NAME_MAX);
        assert!(used_width(&wide) <= 120);
        assert!(used_width(&wide) >= 110, "宽屏应尽量利用宽度");

        let narrow = mod_columns(60, Lang::Zh, 100);
        assert!(narrow.name < NAME_MAX, "窄屏应自动缩短名称列");
        assert!(used_width(&narrow) <= 60);

        let tiny = mod_columns(30, Lang::Zh, 100);
        assert!(tiny.fit.is_none() && tiny.loaders.is_none());
        assert!(used_width(&tiny) <= 30);
    }
}
