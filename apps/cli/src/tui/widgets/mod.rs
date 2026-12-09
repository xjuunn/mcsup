//! 可复用组件：标题栏、状态栏、面板边框、状态徽标、帮助浮层
//!
//! 组件只吃 [`Theme`] 与数据，不认识 `App`。新页面拼这些积木即可保持一致观感；
//! 改一处样式，全应用统一。

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph, Wrap};

use super::theme::{StatusKind, Theme};

/// 状态徽标：圆点 + 文案，按状态着色
pub(crate) fn status_badge(theme: Theme, kind: StatusKind) -> Span<'static> {
    let color = theme.status(kind);
    Span::styled(
        format!("{} {}", kind.dot(), status_label(kind)),
        Style::default().fg(color).add_modifier(Modifier::BOLD),
    )
}

/// 状态文案（中文，给用户看）
pub(crate) fn status_label(kind: StatusKind) -> &'static str {
    match kind {
        StatusKind::Running => "运行中",
        StatusKind::Starting => "启动中",
        StatusKind::Stopping => "停止中",
        StatusKind::Stopped => "未运行",
        StatusKind::Crashed => "已崩溃",
    }
}

/// 顶部标题栏：左侧品牌 + 工作区，右侧版本
pub(crate) fn header(frame: &mut Frame<'_>, area: Rect, theme: Theme, workspace: &str) {
    let block = Block::default().style(Style::default().bg(theme.header_bg));
    frame.render_widget(block, area);
    let left = Line::from(vec![
        Span::styled(" ◆ ", Style::default().fg(theme.accent)),
        Span::styled(
            "mcsup",
            Style::default().fg(theme.fg).add_modifier(Modifier::BOLD),
        ),
        Span::styled("  ", Style::default()),
        Span::styled(
            format!("工作区 ⟨{workspace}⟩"),
            Style::default().fg(theme.dim),
        ),
    ]);
    let right = Line::from(Span::styled(
        format!("v{}", env!("CARGO_PKG_VERSION")),
        Style::default().fg(theme.faint),
    ));
    let pad = Rect {
        x: area.x + 1,
        y: area.y,
        width: area.width.saturating_sub(2),
        height: area.height,
    };
    frame.render_widget(Paragraph::new(left), pad);
    frame.render_widget(Paragraph::new(right).alignment(Alignment::Right), pad);
}

/// 底部状态栏：左侧快捷键提示，右侧临时提示（toast）
pub(crate) fn footer(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    hints: &[(&str, &str)],
    toast: Option<&str>,
) {
    let block = Block::default().style(Style::default().bg(theme.footer_bg));
    frame.render_widget(block, area);

    let mut spans: Vec<Span<'_>> = Vec::new();
    for (i, (key, desc)) in hints.iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled("  ", Style::default()));
        }
        spans.push(Span::styled(
            format!(" {key} "),
            Style::default()
                .fg(theme.bg)
                .bg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(
            format!(" {desc}"),
            Style::default().fg(theme.dim),
        ));
    }
    let pad = Rect {
        x: area.x + 1,
        y: area.y,
        width: area.width.saturating_sub(2),
        height: area.height,
    };
    frame.render_widget(Paragraph::new(Line::from(spans)), pad);
    if let Some(msg) = toast {
        frame.render_widget(
            Paragraph::new(Span::styled(
                msg.to_owned(),
                Style::default().fg(theme.accent_alt),
            ))
            .alignment(Alignment::Right),
            pad,
        );
    }
}

/// 面板边框：带标题，聚焦时高亮
pub(crate) fn panel(theme: Theme, title: &str, focused: bool) -> Block<'static> {
    let title_style = if focused {
        theme.accent_style()
    } else {
        Style::default().fg(theme.dim)
    };
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.border_style(focused))
        .title(Span::styled(format!(" {title} "), title_style))
        .title_alignment(Alignment::Left)
        .padding(Padding::horizontal(1))
}

/// 居中的帮助浮层：列出全局快捷键
pub(crate) fn help_overlay(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    entries: &[(&str, &str)],
) {
    let width = area.width.min(56);
    let rows = u16::try_from(entries.len()).unwrap_or(u16::MAX);
    let height = rows.saturating_add(4).min(area.height);
    let vertical = Layout::vertical([Constraint::Length(height)]).flex(Flex::Center);
    let horizontal = Layout::horizontal([Constraint::Length(width)]).flex(Flex::Center);
    let popup = vertical.split(area)[0];
    let popup = horizontal.split(popup)[0];
    frame.render_widget(Clear, popup);

    let mut lines: Vec<Line<'_>> = Vec::with_capacity(entries.len() + 1);
    lines.push(Line::from(Span::styled("快捷键", theme.accent_style())));
    for (key, desc) in entries {
        lines.push(Line::from(vec![
            Span::styled(
                format!(" {key:<10}"),
                Style::default()
                    .fg(theme.accent_alt)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!("  {desc}"), Style::default().fg(theme.fg)),
        ]));
    }
    let block = panel(theme, "帮助", true);
    let para = Paragraph::new(lines).block(block).wrap(Wrap { trim: true });
    frame.render_widget(para, popup);
}
