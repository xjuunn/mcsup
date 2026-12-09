//! 可复用组件：标题栏、状态栏、面板边框、状态徽标、which-key、命令栏、浮层
//!
//! 组件只吃 [`Theme`] 与数据，不认识 `App`。新页面拼这些积木即可保持一致观感；
//! 改一处样式，全应用统一。

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph, Wrap};

use super::keys::{self, Binding, Chord, Mode};
use super::theme::{StatusKind, Theme};
use crate::tui::tab::Tab;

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

/// 模式徽标：不同模式不同底色，一眼看出当前在哪个模式
pub(crate) fn mode_badge(theme: Theme, mode: Mode) -> Span<'static> {
    let (label, bg) = match mode {
        Mode::Normal => (" NORMAL ", theme.accent),
        Mode::Insert => (" INSERT ", theme.running),
        Mode::Select => (" SELECT ", theme.accent_alt),
        Mode::Command => (" COMMAND ", theme.starting),
        Mode::Search => (" SEARCH ", theme.stopping),
    };
    Span::styled(
        label,
        Style::default()
            .fg(theme.bg)
            .bg(bg)
            .add_modifier(Modifier::BOLD),
    )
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

/// 底部状态栏：模式徽标 + 快捷键提示 + 右侧临时提示（toast）
pub(crate) fn status_bar(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    mode: Mode,
    hints: &[(&str, &str)],
    toast: Option<&str>,
) {
    let block = Block::default().style(Style::default().bg(theme.footer_bg));
    frame.render_widget(block, area);

    let mut spans: Vec<Span<'_>> = vec![mode_badge(theme, mode), Span::raw(" ")];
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

/// 命令 / 搜索输入栏（占据底部一行）：`<prompt> <buffer>▏`
pub(crate) fn command_bar(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    prompt: char,
    buffer: &str,
) {
    let block = Block::default().style(Style::default().bg(theme.footer_bg));
    frame.render_widget(block, area);
    let line = Line::from(vec![
        Span::styled(
            format!(" {prompt} "),
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(buffer.to_owned(), Style::default().fg(theme.fg)),
        Span::styled("▏", Style::default().fg(theme.accent)),
    ]);
    let pad = Rect {
        x: area.x,
        y: area.y,
        width: area.width.saturating_sub(1),
        height: area.height,
    };
    frame.render_widget(Paragraph::new(line), pad);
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

/// which-key：前缀激活时在底部弹出一列「下一键 + 说明」
///
/// 数据来自 [`keys::continuations`]，与分发同一份表；`Esc`/超时由调用方收起。
pub(crate) fn which_key(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    prefix: &str,
    items: &[(Chord, &'static str)],
) {
    if items.is_empty() {
        return;
    }
    // 每行放两个「键 说明」，宽度不够就一行一个
    let wide = area.width >= 60;
    let per_line = if wide { 2 } else { 1 };
    let rows = items.len().div_ceil(per_line);
    let height = u16::try_from(rows).unwrap_or(u16::MAX).saturating_add(2);
    let height = height.min(area.height);
    let width = area.width.min(if wide { 64 } else { 44 });
    let y = area.bottom().saturating_sub(height);
    let rect = Rect::new(area.x + 1, y, width, height);
    frame.render_widget(Clear, rect);

    let mut lines: Vec<Line<'_>> = Vec::with_capacity(rows + 1);
    lines.push(Line::from(vec![
        Span::styled(" ", Style::default()),
        Span::styled(format!("{prefix} …"), theme.accent_style()),
    ]));
    for chunk in items.chunks(per_line) {
        let mut spans: Vec<Span<'_>> = Vec::new();
        for (i, (chord, desc)) in chunk.iter().enumerate() {
            if i > 0 {
                spans.push(Span::styled("   ", Style::default()));
            }
            spans.push(Span::styled(
                format!(" {} ", chord.label()),
                Style::default()
                    .fg(theme.bg)
                    .bg(theme.accent_alt)
                    .add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::styled(
                format!(" {desc}"),
                Style::default().fg(theme.fg),
            ));
        }
        lines.push(Line::from(spans));
    }
    let block = panel(theme, "which-key", true);
    frame.render_widget(Paragraph::new(lines).block(block), rect);
}

/// 居中的帮助浮层：列出全局快捷键
pub(crate) fn help_overlay(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    entries: &[(&str, &str)],
) {
    let width = area.width.min(58);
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
                format!(" {key:<12}"),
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

/// 键位浏览器：从绑定表生成，双列排布，展示当前模式下全部键位
pub(crate) fn keymap_overlay(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    mode: Mode,
    bindings: &[Binding],
) {
    let rows: Vec<&Binding> = bindings.iter().filter(|b| b.mode == mode).collect();
    let width = area.width.saturating_sub(4).min(96);
    let height = area.height.saturating_sub(2);
    let rect = Rect::new(
        area.x + (area.width.saturating_sub(width)) / 2,
        area.y + 1,
        width,
        height,
    );
    frame.render_widget(Clear, rect);

    let inner_width = width.saturating_sub(4) as usize;
    let col_w = inner_width / 2;
    let per_col = rows.len().div_ceil(2);
    let mut lines: Vec<Line<'_>> = Vec::with_capacity(per_col);
    for i in 0..per_col {
        let left = rows.get(i);
        let right = rows.get(i + per_col);
        let cell = |b: Option<&&Binding>| -> String {
            match b {
                Some(b) => {
                    let k = keys::keys_label(b.keys);
                    format!("{k:<14} {}", b.desc)
                }
                None => String::new(),
            }
        };
        lines.push(Line::from(vec![
            Span::styled(format!(" {}", cell(left)), Style::default().fg(theme.fg)),
            Span::styled(format!("   {}", cell(right)), Style::default().fg(theme.fg)),
        ]));
    }
    let _ = col_w;
    let block = panel(theme, &format!("键位 · {}（Esc 关闭）", mode.label()), true);
    frame.render_widget(Paragraph::new(lines).block(block), rect);
}

/// 命令补全候选（`:` 模式）：底部弹出，最多 6 条
pub(crate) fn completions(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    items: &[(&'static str, &'static str)],
) {
    if items.is_empty() {
        return;
    }
    let show = items.len().min(6);
    let height = u16::try_from(show)
        .unwrap_or(6)
        .saturating_add(2)
        .min(area.height);
    let width = area.width.min(60);
    let y = area.bottom().saturating_sub(height);
    let rect = Rect::new(area.x + 1, y, width, height);
    frame.render_widget(Clear, rect);

    let lines: Vec<Line<'_>> = items
        .iter()
        .take(show)
        .map(|(name, desc)| {
            Line::from(vec![
                Span::styled(
                    format!(" {name:<24}"),
                    Style::default()
                        .fg(theme.accent_alt)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(format!(" {desc}"), Style::default().fg(theme.dim)),
            ])
        })
        .collect();
    let block = panel(theme, "补全", true);
    frame.render_widget(Paragraph::new(lines).block(block), rect);
}

/// 顶部页签栏：数字 + 标题，当前页签高亮
pub(crate) fn tab_bar(frame: &mut Frame<'_>, area: Rect, theme: Theme, active: Tab) {
    let block = Block::default().style(Style::default().bg(theme.header_bg));
    frame.render_widget(block, area);
    let mut spans: Vec<Span<'_>> = vec![Span::raw(" ")];
    for t in Tab::ALL {
        let selected = *t == active;
        let style = if selected {
            Style::default()
                .fg(theme.bg)
                .bg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.dim)
        };
        spans.push(Span::styled(
            format!(" {} {} ", t.number(), t.label()),
            style,
        ));
        spans.push(Span::raw(" "));
    }
    let pad = Rect {
        x: area.x + 1,
        y: area.y,
        width: area.width.saturating_sub(2),
        height: area.height,
    };
    frame.render_widget(Paragraph::new(Line::from(spans)), pad);
}

/// 表单模态：字段列表 + 保存行，居中弹出
pub(crate) fn form_modal(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    form: &crate::tui::form::Form,
) {
    let width = area.width.min(64);
    let rows = form.fields.len() + 1;
    let height = u16::try_from(rows)
        .unwrap_or(u16::MAX)
        .saturating_add(4)
        .min(area.height);
    let vertical = Layout::vertical([Constraint::Length(height)]).flex(Flex::Center);
    let horizontal = Layout::horizontal([Constraint::Length(width)]).flex(Flex::Center);
    let popup = vertical.split(area)[0];
    let popup = horizontal.split(popup)[0];
    frame.render_widget(Clear, popup);

    let mut lines: Vec<Line<'_>> = Vec::with_capacity(rows);
    for (i, f) in form.fields.iter().enumerate() {
        let selected = i == form.selected;
        let marker = if selected { "▸ " } else { "  " };
        let value = if selected && form.editing {
            format!("{}▏", f.value)
        } else {
            f.value.clone()
        };
        let label_style = if selected {
            theme.accent_style()
        } else {
            Style::default().fg(theme.dim)
        };
        let value_style = if selected {
            Style::default().fg(theme.fg).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.fg)
        };
        lines.push(Line::from(vec![
            Span::styled(format!("{marker}{:<14}", f.label), label_style),
            Span::styled(value, value_style),
        ]));
    }
    let save_selected = form.selected == form.fields.len();
    lines.push(Line::from(Span::styled(
        if save_selected {
            "▸ 保存"
        } else {
            "  保存"
        },
        if save_selected {
            theme.accent_style()
        } else {
            Style::default().fg(theme.dim)
        },
    )));
    let block = panel(theme, &form.title, true);
    frame.render_widget(Paragraph::new(lines).block(block), popup);
}

/// 危险操作确认浮层：标题 + 说明 +（可选）输入确认文本，居中弹出
pub(crate) fn confirm_modal(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    dialog: &crate::tui::form::Confirm,
) {
    let width = area.width.min(56);
    let mut lines: Vec<Line<'_>> = Vec::with_capacity(4);
    for seg in dialog.message.split('\n') {
        lines.push(Line::from(Span::styled(
            seg.to_owned(),
            Style::default().fg(theme.fg),
        )));
    }
    if let Some(expect) = &dialog.expect {
        lines.push(Line::from(vec![
            Span::styled("输入 ", Style::default().fg(theme.dim)),
            Span::styled(
                expect.clone(),
                Style::default()
                    .fg(theme.accent_alt)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(" 确认：", Style::default().fg(theme.dim)),
            Span::styled(format!("{}▏", dialog.input), Style::default().fg(theme.fg)),
        ]));
    } else {
        lines.push(Line::from(vec![
            Span::styled(
                " y ",
                Style::default()
                    .fg(theme.bg)
                    .bg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(" 确认   ", Style::default().fg(theme.dim)),
            Span::styled(
                " n ",
                Style::default()
                    .fg(theme.bg)
                    .bg(theme.crashed)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(" 取消", Style::default().fg(theme.dim)),
        ]));
    }
    let height = u16::try_from(lines.len())
        .unwrap_or(u16::MAX)
        .saturating_add(4)
        .min(area.height);
    let vertical = Layout::vertical([Constraint::Length(height)]).flex(Flex::Center);
    let horizontal = Layout::horizontal([Constraint::Length(width)]).flex(Flex::Center);
    let popup = vertical.split(area)[0];
    let popup = horizontal.split(popup)[0];
    frame.render_widget(Clear, popup);
    let block = panel(theme, &dialog.title, true).border_style(Style::default().fg(theme.crashed));
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        popup,
    );
}
