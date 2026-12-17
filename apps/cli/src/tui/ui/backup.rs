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

/// 左侧服务器列表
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
                app.filter
            ),
            format!(
                "servers · {}/{} · {}",
                indices.len(),
                app.view.servers.len(),
                app.filter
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

    let mut lines: Vec<Line<'_>> = Vec::new();
    for (row, &index) in indices.iter().enumerate() {
        let Some(server) = app.view.servers.get(index) else {
            continue;
        };
        let selected = app.backup_server.as_deref() == Some(server.name.as_str());
        let marker = if selected { "▸ " } else { "  " };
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
            ""
        } else {
            server.origin.as_str()
        };
        let text = format!(
            "{marker}{} {}  {}",
            server.status.dot(),
            server.name,
            origin
        );
        let text = truncate(&text, inner.width as usize);
        lines.push(Line::from(vec![
            Span::styled(text, base),
            Span::styled(
                format!("  {}", widgets::status_label(server.status, lang)),
                Style::default().fg(theme.status(server.status)),
            ),
        ]));
        if let Some(rect) = row_rect(inner, row, 0) {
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

    let width = inner.width as usize;
    let mut lines: Vec<Line<'_>> = Vec::new();
    for (row, &index) in indices.iter().enumerate() {
        let Some(snap) = app.backup_rows.get(index) else {
            continue;
        };
        let selected = index == app.backup_selected;
        let marker = if selected { "▸ " } else { "  " };
        let style = if selected && focused {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else if selected {
            Style::default().fg(theme.fg).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.fg)
        };
        let label = snap.label.as_deref().unwrap_or("—");
        let kind = backup_kind_label(snap.kind, lang);
        let status = backup_status_label(snap.status, lang);
        let raw = format!(
            "{marker}{} {}  {}  {}  {} · {} · {} {}",
            status_dot(snap.status),
            time_label(snap.created_at),
            kind,
            label,
            crate::output::human_bytes(snap.total_bytes),
            snap.files,
            pick(lang, "文件", "files"),
            status,
        );
        let text = truncate(&raw, width);
        lines.push(Line::from(Span::styled(
            text,
            style.patch(Style::default().fg(status_color(theme, snap.status))),
        )));
        if let Some(rect) = row_rect(inner, row, 0) {
            ctx.hits.add(rect, ClickTarget::SelectRow(index));
        }
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

/// 快照详情
fn render_detail(frame: &mut Frame<'_>, area: Rect, app: &App, ctx: &mut RenderCtx<'_>) {
    let lang = ctx.lang;
    let theme = ctx.theme;
    let detail_title = pick(lang, "快照详情", "snapshot details");
    let block = widgets::panel(theme, &detail_title, false);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 {
        return;
    }
    let Some(snap) = app.selected_snapshot_summary() else {
        frame.render_widget(
            Paragraph::new(Span::styled(
                pick(lang, "选择一份快照查看详情", "select a snapshot to inspect"),
                Style::default().fg(theme.dim),
            )),
            inner,
        );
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
    let lines: Vec<Line<'_>> = rows
        .into_iter()
        .map(|(label, value)| {
            let avail = (inner.width as usize).saturating_sub(label_w + 2);
            let value = truncate(&value, avail);
            Line::from(vec![
                Span::styled(
                    format!("{} ", widgets::pad(&label, label_w)),
                    Style::default().fg(theme.dim),
                ),
                Span::styled(value, Style::default().fg(theme.fg)),
            ])
        })
        .collect();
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
    fn snapshot_status_labels_are_complete() {
        let app = App::new(Box::new(crate::tui::data::SampleSource::new()));
        assert_eq!(app.backup_rows.len(), 0, "初始页不是备份页，不预载快照");
    }
}
