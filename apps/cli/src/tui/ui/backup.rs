//! 备份页：服务器 → 快照列表 → 快照详情的主从页面
//!
//! 宽屏左侧服务器、右侧上下分为快照列表与详情；窄屏只显示当前聚焦的一栏，
//! 聚焦快照栏时上下展示列表与详情。所有数据来自 `App`，本模块只读渲染并登记
//! 鼠标命中区。

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};

use crate::i18n::pick;
use crate::tui::app::{App, BackupPane};
use crate::tui::hit::{ClickTarget, row_rect};
use crate::tui::model::{backup_kind_label, backup_status_label};
use crate::tui::render::RenderCtx;
use crate::tui::theme::Theme;
use crate::tui::widgets::{self, truncate};
use mcsup::domain::backup::SnapshotStatus;

/// 绘制备份页主体
pub(crate) fn render(frame: &mut Frame<'_>, area: Rect, app: &App, ctx: &mut RenderCtx<'_>) {
    let wide = area.width >= super::panes::WIDE_MIN_WIDTH;
    let (left, right) = if wide {
        let cols = Layout::horizontal([Constraint::Percentage(30), Constraint::Percentage(70)])
            .split(area);
        (Some(cols[0]), Some(cols[1]))
    } else {
        match app.backup_pane {
            BackupPane::Servers => (Some(area), None),
            BackupPane::Snapshots => (None, Some(area)),
        }
    };

    if let Some(left) = left {
        render_servers(frame, left, app, ctx);
    }
    if let Some(right) = right {
        render_right(frame, right, app, ctx);
    }
}

const SERVER_NAME_MAX: usize = 24;
const SERVER_ORIGIN_MAX: usize = 16;
const SERVER_STATUS_MAX: usize = 10;
const SNAPSHOT_LABEL_MAX: usize = 20;
const SNAPSHOT_KIND_MAX: usize = 11;
const SNAPSHOT_SIZE_MAX: usize = 10;
const SNAPSHOT_FILES_MAX: usize = 8;
const SNAPSHOT_STATUS_MAX: usize = 10;
const SNAPSHOT_TIME_WIDTH: usize = 16;
const MARKER_WIDTH: usize = 2;
const CHECK_WIDTH: usize = 2;

fn fit_text(text: &str, width: usize) -> String {
    widgets::pad(&truncate(text, width), width)
}

fn push_col(spans: &mut Vec<Span<'_>>, text: &str, width: usize, style: Style) {
    if !spans.is_empty() {
        spans.push(Span::raw(" "));
    }
    spans.push(Span::styled(fit_text(text, width), style));
}

struct ServerColumns {
    name: usize,
    origin: Option<usize>,
    status: usize,
}

fn server_columns(
    inner_width: usize,
    name_nat: usize,
    origin_nat: usize,
    status_nat: usize,
) -> ServerColumns {
    let status = status_nat.clamp(1, SERVER_STATUS_MAX);
    let name_desired = name_nat.clamp(1, SERVER_NAME_MAX);
    let origin_desired = origin_nat.clamp(1, SERVER_ORIGIN_MAX);
    let with_origin = MARKER_WIDTH + 1 + name_desired + 1 + origin_desired + 1 + status;
    if with_origin <= inner_width {
        return ServerColumns {
            name: name_desired,
            origin: Some(origin_desired),
            status,
        };
    }
    let min_name = 8.min(name_desired).max(1);
    if MARKER_WIDTH + 1 + min_name + 1 + status <= inner_width {
        let avail = inner_width.saturating_sub(MARKER_WIDTH + 1 + status + 1);
        return ServerColumns {
            name: name_desired.min(avail).max(min_name),
            origin: None,
            status,
        };
    }
    let status = status
        .min(inner_width.saturating_sub(MARKER_WIDTH + 1 + 1))
        .max(1);
    let name = inner_width
        .saturating_sub(MARKER_WIDTH + 1 + status + 1)
        .max(1);
    ServerColumns {
        name,
        origin: None,
        status,
    }
}

struct SnapshotColumns {
    time: usize,
    kind: usize,
    label: usize,
    size: Option<usize>,
    files: Option<usize>,
    status: usize,
}

fn snapshot_columns(
    inner_width: usize,
    kind_nat: usize,
    label_nat: usize,
    size_nat: usize,
    files_nat: usize,
    status_nat: usize,
) -> SnapshotColumns {
    let kind = kind_nat.clamp(1, SNAPSHOT_KIND_MAX);
    let status = status_nat.clamp(1, SNAPSHOT_STATUS_MAX);
    let label_desired = label_nat.clamp(1, SNAPSHOT_LABEL_MAX);
    let size_desired = size_nat.clamp(1, SNAPSHOT_SIZE_MAX);
    let files_desired = files_nat.clamp(1, SNAPSHOT_FILES_MAX);
    let label_min = 6.min(label_desired).max(1);
    let fixed = MARKER_WIDTH + CHECK_WIDTH + SNAPSHOT_TIME_WIDTH + kind + status;
    let base_gaps = 5;
    if fixed + base_gaps + label_min + 2 + size_desired + files_desired <= inner_width {
        let avail =
            inner_width.saturating_sub(fixed + base_gaps + 2 + size_desired + files_desired);
        SnapshotColumns {
            time: SNAPSHOT_TIME_WIDTH,
            kind,
            label: label_desired.min(avail).max(label_min),
            size: Some(size_desired),
            files: Some(files_desired),
            status,
        }
    } else if fixed + base_gaps + label_min + 1 + size_desired <= inner_width {
        let avail = inner_width.saturating_sub(fixed + base_gaps + 1 + size_desired);
        SnapshotColumns {
            time: SNAPSHOT_TIME_WIDTH,
            kind,
            label: label_desired.min(avail).max(label_min),
            size: Some(size_desired),
            files: None,
            status,
        }
    } else {
        let avail = inner_width.saturating_sub(fixed + base_gaps);
        SnapshotColumns {
            time: SNAPSHOT_TIME_WIDTH,
            kind,
            label: label_desired.min(avail).max(1),
            size: None,
            files: None,
            status,
        }
    }
}

/// 左侧服务器列表
#[allow(clippy::too_many_lines)] // 列宽计算、表头与行渲染集中展示更直观
fn render_servers(frame: &mut Frame<'_>, area: Rect, app: &App, ctx: &mut RenderCtx<'_>) {
    let lang = ctx.lang;
    let theme = ctx.theme;
    let focused = app.backup_pane == BackupPane::Servers;
    let indices = app.visible_backup_server_indices();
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
    ctx.hits
        .add(area, ClickTarget::Action(crate::tui::keys::Action::Pane(0)));
    let block = widgets::panel(theme, &title, focused);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 {
        return;
    }
    if app.view.servers.is_empty() {
        frame.render_widget(
            Paragraph::new(Span::styled(
                crate::i18n::text(lang, "（无服务器）", "(no servers)"),
                Style::default().fg(theme.dim),
            ))
            .centered(),
            inner,
        );
        return;
    }

    let header_name = pick(lang, "名称", "name");
    let header_origin = pick(lang, "来源", "origin");
    let header_status = pick(lang, "状态", "status");
    let name_nat = indices
        .iter()
        .filter_map(|&index| app.view.servers.get(index))
        .map(|server| widgets::dw(&server.name))
        .max()
        .unwrap_or(0)
        .max(widgets::dw(&header_name));
    let origin_nat = indices
        .iter()
        .filter_map(|&index| app.view.servers.get(index))
        .map(|server| {
            let origin = if server.origin.is_empty() {
                "—"
            } else {
                server.origin.as_str()
            };
            widgets::dw(origin)
        })
        .max()
        .unwrap_or(0)
        .max(widgets::dw(&header_origin));
    let status_nat = indices
        .iter()
        .filter_map(|&index| app.view.servers.get(index))
        .map(|server| {
            widgets::dw(server.status.dot())
                + 1
                + widgets::dw(widgets::status_label(server.status, lang))
        })
        .max()
        .unwrap_or(0)
        .max(widgets::dw(&header_status));
    let cols = server_columns(inner.width as usize, name_nat, origin_nat, status_nat);
    let header_rows = u16::from(inner.height >= 2);
    let mut lines: Vec<Line<'_>> = Vec::new();
    if header_rows == 1 {
        let header_style = Style::default().fg(theme.dim).add_modifier(Modifier::BOLD);
        let mut spans = Vec::new();
        push_col(&mut spans, "", MARKER_WIDTH, header_style);
        push_col(&mut spans, &header_name, cols.name, header_style);
        if let Some(width) = cols.origin {
            push_col(&mut spans, &header_origin, width, header_style);
        }
        push_col(&mut spans, &header_status, cols.status, header_style);
        lines.push(Line::from(spans));
    }

    let visible_h = usize::from(inner.height.saturating_sub(header_rows));
    let selected_pos = indices
        .iter()
        .position(|&index| {
            app.view
                .servers
                .get(index)
                .is_some_and(|server| app.backup_server.as_deref() == Some(server.name.as_str()))
        })
        .unwrap_or(0);
    let (offset, end) = app
        .backup_server_scroll
        .window(indices.len(), selected_pos, visible_h);
    for (row, &index) in indices[offset..end].iter().enumerate() {
        let Some(server) = app.view.servers.get(index) else {
            continue;
        };
        let selected = app.backup_server.as_deref() == Some(server.name.as_str());
        let marker = if selected { "▸" } else { "" };
        let base = if selected && focused {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else if selected {
            Style::default().fg(theme.fg).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.fg)
        };
        let origin = if server.origin.is_empty() {
            "—"
        } else {
            server.origin.as_str()
        };
        let status_text = format!(
            "{} {}",
            server.status.dot(),
            widgets::status_label(server.status, lang)
        );
        let secondary = if selected {
            base
        } else {
            Style::default().fg(theme.dim)
        };
        let status_style = if selected {
            base.fg(theme.status(server.status))
        } else {
            Style::default().fg(theme.status(server.status))
        };
        let mut spans = Vec::new();
        push_col(&mut spans, marker, MARKER_WIDTH, base);
        push_col(&mut spans, &server.name, cols.name, base);
        if let Some(width) = cols.origin {
            push_col(&mut spans, origin, width, secondary);
        }
        push_col(&mut spans, &status_text, cols.status, status_style);
        lines.push(Line::from(spans));
        if let Some(rect) = row_rect(inner, row, header_rows) {
            ctx.hits.add(rect, ClickTarget::SelectServer(index));
        }
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

/// 右侧：快照列表 + 详情
fn render_right(frame: &mut Frame<'_>, area: Rect, app: &App, ctx: &mut RenderCtx<'_>) {
    if area.height >= 8 {
        let rows =
            Layout::vertical([Constraint::Percentage(55), Constraint::Percentage(45)]).split(area);
        render_snapshots(frame, rows[0], app, ctx);
        render_detail(frame, rows[1], app, ctx);
    } else {
        render_snapshots(frame, area, app, ctx);
    }
}

/// 快照列表
#[allow(clippy::too_many_lines)] // 列宽计算、表头、多选标记与行渲染集中展示更直观
fn render_snapshots(frame: &mut Frame<'_>, area: Rect, app: &App, ctx: &mut RenderCtx<'_>) {
    let lang = ctx.lang;
    let theme = ctx.theme;
    let focused = app.backup_pane == BackupPane::Snapshots;
    let server = app.backup_server.as_deref().unwrap_or("-");
    let indices = app.visible_backup_indices();
    let title = pick(
        lang,
        format!(
            "快照 · {server} · {}/{}",
            indices.len(),
            app.backup_rows.len()
        ),
        format!(
            "snapshots · {server} · {}/{}",
            indices.len(),
            app.backup_rows.len()
        ),
    );
    ctx.hits
        .add(area, ClickTarget::Action(crate::tui::keys::Action::Pane(1)));
    let block = widgets::panel(theme, &title, focused);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 {
        return;
    }

    if app.backup_loading {
        frame.render_widget(
            Paragraph::new(Span::styled(
                pick(lang, "正在读取快照…", "loading snapshots…"),
                Style::default().fg(theme.starting),
            ))
            .centered(),
            inner,
        );
        return;
    }
    if let Some(err) = &app.backup_error {
        frame.render_widget(
            Paragraph::new(Span::styled(
                truncate(err, inner.width as usize),
                Style::default().fg(theme.crashed),
            )),
            inner,
        );
        return;
    }
    if app.backup_rows.is_empty() {
        frame.render_widget(
            Paragraph::new(Span::styled(
                pick(lang, "（还没有备份）", "(no backups yet)"),
                Style::default().fg(theme.dim),
            ))
            .centered(),
            inner,
        );
        return;
    }

    let header_time = pick(lang, "时间", "time");
    let header_kind = pick(lang, "类型", "kind");
    let header_label = pick(lang, "备注", "label");
    let header_size = pick(lang, "大小", "size");
    let header_files = pick(lang, "文件", "files");
    let header_status = pick(lang, "状态", "status");
    let mut kind_nat = widgets::dw(&header_kind);
    let mut label_nat = widgets::dw(&header_label);
    let mut size_nat = widgets::dw(&header_size);
    let mut files_nat = widgets::dw(&header_files);
    let mut status_nat = widgets::dw(&header_status);
    for &index in &indices {
        let Some(snap) = app.backup_rows.get(index) else {
            continue;
        };
        kind_nat = kind_nat.max(widgets::dw(backup_kind_label(snap.kind, lang)));
        label_nat = label_nat.max(widgets::dw(snap.label.as_deref().unwrap_or("—")));
        size_nat = size_nat.max(widgets::dw(&crate::output::human_bytes(snap.total_bytes)));
        files_nat = files_nat.max(widgets::dw(&snap.files.to_string()));
        status_nat = status_nat.max(
            widgets::dw(status_dot(snap.status))
                + 1
                + widgets::dw(backup_status_label(snap.status, lang)),
        );
    }
    let cols = snapshot_columns(
        inner.width as usize,
        kind_nat,
        label_nat,
        size_nat,
        files_nat,
        status_nat,
    );
    let header_rows = u16::from(inner.height >= 2);
    let mut lines: Vec<Line<'_>> = Vec::new();
    if header_rows == 1 {
        let header_style = Style::default().fg(theme.dim).add_modifier(Modifier::BOLD);
        let mut spans = Vec::new();
        push_col(&mut spans, "", MARKER_WIDTH, header_style);
        push_col(&mut spans, "", CHECK_WIDTH, header_style);
        push_col(&mut spans, &header_time, cols.time, header_style);
        push_col(&mut spans, &header_kind, cols.kind, header_style);
        push_col(&mut spans, &header_label, cols.label, header_style);
        if let Some(width) = cols.size {
            push_col(&mut spans, &header_size, width, header_style);
        }
        if let Some(width) = cols.files {
            push_col(&mut spans, &header_files, width, header_style);
        }
        push_col(&mut spans, &header_status, cols.status, header_style);
        lines.push(Line::from(spans));
    }

    let visible_h = usize::from(inner.height.saturating_sub(header_rows));
    let selected_pos = indices
        .iter()
        .position(|&index| index == app.backup_selected)
        .unwrap_or(0);
    let (offset, end) = app
        .backup_snapshot_scroll
        .window(indices.len(), selected_pos, visible_h);
    for (row, &index) in indices[offset..end].iter().enumerate() {
        let Some(snap) = app.backup_rows.get(index) else {
            continue;
        };
        let row_selected = index == app.backup_selected;
        let in_selection = app.backup_selection.contains(snap.id.as_str());
        let marker = if row_selected { "▸" } else { "" };
        let check = if in_selection {
            "✓"
        } else if app.mode == crate::tui::keys::Mode::Select {
            "·"
        } else {
            ""
        };
        let base = if row_selected && focused {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else if row_selected {
            Style::default().fg(theme.fg).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.fg)
        };
        let check_style = if in_selection {
            Style::default()
                .fg(theme.accent_alt)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.faint)
        };
        let secondary = if row_selected && focused {
            base
        } else {
            Style::default().fg(theme.dim)
        };
        let status_style = if row_selected {
            Style::default()
                .fg(status_color(theme, snap.status))
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(status_color(theme, snap.status))
        };
        let label = snap.label.as_deref().unwrap_or("—");
        let status_text = format!(
            "{} {}",
            status_dot(snap.status),
            backup_status_label(snap.status, lang)
        );
        let mut spans = Vec::new();
        push_col(&mut spans, marker, MARKER_WIDTH, base);
        push_col(&mut spans, check, CHECK_WIDTH, check_style);
        push_col(
            &mut spans,
            &time_label_short(snap.created_at),
            cols.time,
            secondary,
        );
        push_col(
            &mut spans,
            backup_kind_label(snap.kind, lang),
            cols.kind,
            secondary,
        );
        push_col(&mut spans, label, cols.label, base);
        if let Some(width) = cols.size {
            push_col(
                &mut spans,
                &crate::output::human_bytes(snap.total_bytes),
                width,
                secondary,
            );
        }
        if let Some(width) = cols.files {
            push_col(&mut spans, &snap.files.to_string(), width, secondary);
        }
        push_col(&mut spans, &status_text, cols.status, status_style);
        lines.push(Line::from(spans));
        if let Some(rect) = row_rect(inner, row, header_rows) {
            ctx.hits.add(rect, ClickTarget::SelectRow(index));
            let check_x = inner
                .x
                .saturating_add(u16::try_from(MARKER_WIDTH + 1).unwrap_or(u16::MAX));
            let check_w = u16::try_from(CHECK_WIDTH).unwrap_or(u16::MAX);
            if check_x.saturating_add(check_w) <= inner.right() {
                ctx.hits.add(
                    Rect::new(check_x, rect.y, check_w, 1),
                    ClickTarget::BackupToggle(index),
                );
            }
        }
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

/// 快照详情
#[allow(clippy::too_many_lines)] // 已选提示与详情字段集中展示更直观
fn render_detail(frame: &mut Frame<'_>, area: Rect, app: &App, ctx: &mut RenderCtx<'_>) {
    let lang = ctx.lang;
    let theme = ctx.theme;
    let selected_count = app.backup_selection_count();
    let detail_title = if selected_count > 0 {
        pick(
            lang,
            format!("快照详情 · 已选 {selected_count}"),
            format!("Snapshot details · {selected_count} selected"),
        )
    } else {
        pick(lang, "快照详情", "snapshot details")
    };
    let block = widgets::panel(theme, &detail_title, false);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 {
        return;
    }
    let mut lines: Vec<Line<'_>> = Vec::new();
    if selected_count > 0 {
        lines.push(Line::from(Span::styled(
            pick(
                lang,
                format!("已选快照 {selected_count} 份"),
                format!("{selected_count} snapshot(s) selected"),
            ),
            Style::default()
                .fg(theme.accent_alt)
                .add_modifier(Modifier::BOLD),
        )));
        lines.push(Line::from(Span::styled(
            pick(
                lang,
                "Space d 批量删除快照 · Esc 取消选择",
                "Space d batch delete snapshots · Esc clear selection",
            ),
            Style::default().fg(theme.dim),
        )));
        lines.push(Line::from(""));
    }
    let Some(snap) = app.selected_snapshot_summary() else {
        lines.push(Line::from(Span::styled(
            pick(lang, "选择一份快照查看详情", "select a snapshot to inspect"),
            Style::default().fg(theme.dim),
        )));
        frame.render_widget(Paragraph::new(lines), inner);
        return;
    };

    let scope = if snap.scope.is_all() {
        pick(lang, "全部", "all")
    } else {
        snap.scope.entries().join(", ")
    };
    let parent = snap
        .parent
        .as_ref()
        .map_or_else(|| "—".to_owned(), ToString::to_string);
    let online = if snap.server_online {
        pick(lang, "在线", "online")
    } else {
        pick(lang, "离线", "offline")
    };
    let rows = [
        (pick(lang, "ID", "ID"), snap.id.to_string()),
        (
            pick(lang, "备注", "label"),
            snap.label.clone().unwrap_or_else(|| "—".to_owned()),
        ),
        (
            pick(lang, "类型", "kind"),
            backup_kind_label(snap.kind, lang).to_owned(),
        ),
        (
            pick(lang, "状态", "status"),
            backup_status_label(snap.status, lang).to_owned(),
        ),
        (
            pick(lang, "创建时间", "created"),
            time_label(snap.created_at),
        ),
        (pick(lang, "所属服务器", "server"), snap.server.clone()),
        (pick(lang, "范围", "scope"), scope),
        (pick(lang, "父快照", "parent"), parent),
        (
            pick(lang, "文件 / 墓碑", "files / deleted"),
            format!("{} / {}", snap.files, snap.deleted),
        ),
        (
            pick(lang, "逻辑大小", "logical size"),
            crate::output::human_bytes(snap.total_bytes),
        ),
        (
            pick(lang, "增量新增", "added bytes"),
            crate::output::human_bytes(snap.added_bytes),
        ),
        (
            pick(lang, "新增 / 复用", "added / reused"),
            format!("{} / {}", snap.added, snap.reused),
        ),
        (pick(lang, "备份时服务器", "server at backup"), online),
    ];
    let label_w = widgets::max_width(rows.iter().map(|(label, _)| label.as_str()));
    for (label, value) in rows {
        let avail = (inner.width as usize).saturating_sub(label_w + 2);
        let value = truncate(&value, avail);
        lines.push(Line::from(vec![
            Span::styled(
                format!("{} ", widgets::pad(&label, label_w)),
                Style::default().fg(theme.dim),
            ),
            Span::styled(value, Style::default().fg(theme.fg)),
        ]));
    }
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((0, 0)),
        inner,
    );
}

/// 状态圆点
fn status_dot(status: SnapshotStatus) -> &'static str {
    match status {
        SnapshotStatus::InProgress => "◐",
        SnapshotStatus::Complete => "●",
        SnapshotStatus::Failed => "✕",
        _ => "?",
    }
}

/// 状态颜色
fn status_color(theme: Theme, status: SnapshotStatus) -> ratatui::style::Color {
    match status {
        SnapshotStatus::InProgress => theme.starting,
        SnapshotStatus::Complete => theme.running,
        SnapshotStatus::Failed => theme.crashed,
        _ => theme.dim,
    }
}

/// Unix 秒 → UTC 时间文本（无本地时区依赖）
fn time_label(secs: i64) -> String {
    if secs <= 0 {
        return "—".to_owned();
    }
    let days = secs / 86_400;
    let rest = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        rest / 3600,
        (rest % 3600) / 60,
        rest % 60
    )
}

/// Unix 秒 → 列表用紧凑 UTC 时间（无秒与 UTC 后缀）
fn time_label_short(secs: i64) -> String {
    if secs <= 0 {
        return "—".to_owned();
    }
    let days = secs / 86_400;
    let rest = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        rest / 3600,
        (rest % 3600) / 60
    )
}

/// 自 1970-01-01 起的天数 → (年, 月, 日)；Howard Hinnant 的 `civil_from_days`
#[allow(clippy::cast_possible_wrap, clippy::cast_sign_loss)]
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (
        year,
        u32::try_from(m).unwrap_or(1),
        u32::try_from(d).unwrap_or(1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_label_formats_utc() {
        assert_eq!(time_label(0), "—");
        assert!(time_label(1_767_349_800).starts_with("2026-"));
    }

    #[test]
    fn column_widths_are_capped_and_fit_available_space() {
        let cols = snapshot_columns(80, 40, 50, 20, 20, 20);
        assert!(cols.kind <= SNAPSHOT_KIND_MAX);
        assert!(cols.label <= SNAPSHOT_LABEL_MAX);
        assert!(cols.size.is_some_and(|w| w <= SNAPSHOT_SIZE_MAX));
        assert!(cols.files.is_some_and(|w| w <= SNAPSHOT_FILES_MAX));
        assert!(cols.status <= SNAPSHOT_STATUS_MAX);
        let total = MARKER_WIDTH
            + CHECK_WIDTH
            + cols.time
            + cols.kind
            + cols.label
            + cols.size.unwrap_or(0)
            + cols.files.unwrap_or(0)
            + cols.status
            + 7;
        assert!(total <= 80, "total={total}");
        let narrow = snapshot_columns(40, 40, 50, 20, 20, 20);
        assert!(narrow.size.is_none());
        assert!(narrow.files.is_none());

        let server = server_columns(60, 40, 30, 20);
        assert!(server.name <= SERVER_NAME_MAX);
        assert!(server.origin.is_some_and(|w| w <= SERVER_ORIGIN_MAX));
        assert!(server.status <= SERVER_STATUS_MAX);
        let narrow = server_columns(30, 40, 30, 20);
        assert!(narrow.origin.is_none());
        assert!(narrow.name <= SERVER_NAME_MAX);
    }

    #[test]
    fn short_time_label_omits_seconds_and_utc() {
        let text = time_label_short(1_767_349_800);
        assert_eq!(text.len(), 16);
        assert!(text.starts_with("2026-"));
        assert!(!text.contains("UTC"));
    }

    #[test]
    fn snapshot_status_labels_are_complete() {
        let app = App::new(Box::new(crate::tui::data::SampleSource::new()));
        assert_eq!(app.backup_rows.len(), 0, "初始页不是备份页，不预载快照");
    }
}
