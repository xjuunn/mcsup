//! 可复用组件：标题栏、状态栏、面板边框、状态徽标、which-key、命令栏、浮层
//!
//! 组件只吃 [`Theme`] 与数据，不认识 `App`。新页面拼这些积木即可保持一致观感；
//! 改一处样式，全应用统一。

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph, Wrap};
use unicode_width::UnicodeWidthStr;

use super::keys::{self, Binding, Chord, Mode};
use super::theme::{StatusKind, Theme};
use crate::tui::tab::Tab;

/// 字符串显示宽度（CJK / 全角记 2 列，制表对齐按此计算）
pub(crate) fn dw(s: &str) -> usize {
    UnicodeWidthStr::width(s)
}

/// 右侧补空格到指定显示宽度（已超宽则原样返回）
pub(crate) fn pad(s: &str, width: usize) -> String {
    let w = dw(s);
    if w >= width {
        s.to_owned()
    } else {
        format!("{s}{}", " ".repeat(width - w))
    }
}

/// 一组文本里最宽的显示宽度
pub(crate) fn max_width<'a>(items: impl IntoIterator<Item = &'a str>) -> usize {
    items.into_iter().map(dw).max().unwrap_or(0)
}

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
/// 多列按显示宽度对齐（CJK 记 2 列），列与列之间留统一间距。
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
    let labels: Vec<String> = items.iter().map(|(c, _)| c.label()).collect();
    let key_w = max_width(labels.iter().map(String::as_str));
    let desc_w = max_width(items.iter().map(|(_, d)| *d));
    let gutter = 3;
    let cell_w = key_w + 3 + desc_w;
    let avail = area.width.saturating_sub(4) as usize;
    let cols = ((avail + gutter) / (cell_w + gutter)).clamp(1, 4);
    let cols = cols.min(items.len()).max(1);
    let rows = items.len().div_ceil(cols);

    let content_w = cols * cell_w + cols.saturating_sub(1) * gutter;
    let width = (u16::try_from(content_w).unwrap_or(u16::MAX)).saturating_add(4);
    let width = width.min(area.width);
    let height = u16::try_from(rows)
        .unwrap_or(u16::MAX)
        .saturating_add(2)
        .min(area.height);
    let y = area.bottom().saturating_sub(height);
    let rect = Rect::new(area.x + 1, y, width, height);
    frame.render_widget(Clear, rect);

    let mut lines: Vec<Line<'_>> = Vec::with_capacity(rows + 1);
    lines.push(Line::from(vec![
        Span::styled(" ", Style::default()),
        Span::styled(format!("{prefix} …"), theme.accent_style()),
    ]));
    for r in 0..rows {
        let mut spans: Vec<Span<'_>> = Vec::new();
        for c in 0..cols {
            if c > 0 {
                spans.push(Span::styled(" ".repeat(gutter), Style::default()));
            }
            let idx = c * rows + r;
            if let Some((chord, desc)) = items.get(idx) {
                let key = pad(&chord.label(), key_w);
                spans.push(Span::styled(
                    format!(" {key} "),
                    Style::default()
                        .fg(theme.bg)
                        .bg(theme.accent_alt)
                        .add_modifier(Modifier::BOLD),
                ));
                spans.push(Span::styled(
                    format!(" {}", pad(desc, desc_w)),
                    Style::default().fg(theme.fg),
                ));
            } else {
                spans.push(Span::styled(" ".repeat(cell_w), Style::default()));
            }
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
    let key_w = max_width(entries.iter().map(|(k, _)| *k));
    let desc_w = max_width(entries.iter().map(|(_, d)| *d));
    let content_w = key_w + 3 + desc_w;
    let width = (u16::try_from(content_w).unwrap_or(u16::MAX))
        .saturating_add(6)
        .min(area.width);
    let rows = u16::try_from(entries.len()).unwrap_or(u16::MAX);
    let height = rows.saturating_add(4).min(area.height);
    let vertical = Layout::vertical([Constraint::Length(height)]).flex(Flex::Center);
    let horizontal = Layout::horizontal([Constraint::Length(width)]).flex(Flex::Center);
    frame.render_widget(Clear, area);
    let popup = vertical.split(area)[0];
    let popup = horizontal.split(popup)[0];

    let mut lines: Vec<Line<'_>> = Vec::with_capacity(entries.len() + 1);
    lines.push(Line::from(Span::styled("快捷键", theme.accent_style())));
    for (key, desc) in entries {
        lines.push(Line::from(vec![
            Span::styled(
                format!(" {}", pad(key, key_w)),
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
    if rows.is_empty() {
        return;
    }
    let key_labels: Vec<String> = rows.iter().map(|b| keys::keys_label(b.keys)).collect();
    let key_w = max_width(key_labels.iter().map(String::as_str));
    let desc_w = max_width(rows.iter().map(|b| b.desc));
    let cell_w = key_w + 3 + desc_w;
    let gutter = 4;
    let width = area.width.saturating_sub(4).min(96);
    let inner = width.saturating_sub(4) as usize;
    let two_cols = inner >= cell_w * 2 + gutter;
    let cols = if two_cols { 2 } else { 1 };
    let per_col = rows.len().div_ceil(cols);

    let height = area.height;
    let rect = Rect::new(
        area.x + (area.width.saturating_sub(width)) / 2,
        area.y,
        width,
        height,
    );
    frame.render_widget(Clear, area);

    let mut lines: Vec<Line<'_>> = Vec::with_capacity(per_col);
    for i in 0..per_col {
        let mut spans: Vec<Span<'_>> = Vec::new();
        for c in 0..cols {
            if c > 0 {
                spans.push(Span::styled(" ".repeat(gutter), Style::default()));
            }
            let idx = c * per_col + i;
            match rows.get(idx) {
                Some(b) => {
                    let key = pad(&key_labels[idx], key_w);
                    spans.push(Span::styled(
                        format!(" {key} "),
                        Style::default()
                            .fg(theme.accent_alt)
                            .add_modifier(Modifier::BOLD),
                    ));
                    spans.push(Span::styled(
                        format!(" {}", pad(b.desc, desc_w)),
                        Style::default().fg(theme.fg),
                    ));
                }
                None => {
                    spans.push(Span::styled(" ".repeat(cell_w), Style::default()));
                }
            }
        }
        lines.push(Line::from(spans));
    }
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
    let name_w = max_width(items.iter().take(show).map(|(n, _)| *n));
    let desc_w = max_width(items.iter().take(show).map(|(_, d)| *d));
    let content_w = name_w + 3 + desc_w;
    let width = (u16::try_from(content_w).unwrap_or(u16::MAX))
        .saturating_add(4)
        .min(area.width);
    let height = u16::try_from(show)
        .unwrap_or(6)
        .saturating_add(2)
        .min(area.height);
    let y = area.bottom().saturating_sub(height);
    let rect = Rect::new(area.x + 1, y, width, height);
    frame.render_widget(Clear, rect);

    let lines: Vec<Line<'_>> = items
        .iter()
        .take(show)
        .map(|(name, desc)| {
            Line::from(vec![
                Span::styled(
                    format!(" {}", pad(name, name_w)),
                    Style::default()
                        .fg(theme.accent_alt)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(format!("  {desc}"), Style::default().fg(theme.dim)),
            ])
        })
        .collect();
    let block = panel(theme, "补全", true);
    frame.render_widget(Paragraph::new(lines).block(block), rect);
}

/// 顶部页签栏：数字 + 标题，当前页签高亮；各页签等宽对齐
pub(crate) fn tab_bar(frame: &mut Frame<'_>, area: Rect, theme: Theme, active: Tab) {
    let block = Block::default().style(Style::default().bg(theme.header_bg));
    frame.render_widget(block, area);
    let label_w = max_width(Tab::ALL.iter().map(|t| t.label()));
    let items: Vec<String> = Tab::ALL
        .iter()
        .map(|t| format!(" {} {} ", t.number(), pad(t.label(), label_w)))
        .collect();
    let widths: Vec<usize> = items.iter().map(|s| dw(s)).collect();
    let pad_area = Rect {
        x: area.x + 1,
        y: area.y,
        width: area.width.saturating_sub(2),
        height: area.height,
    };
    let active_idx = Tab::ALL.iter().position(|t| *t == active).unwrap_or(0);
    let (start, end) = visible_tab_range(&widths, active_idx, pad_area.width as usize);

    let mut spans: Vec<Span<'static>> = Vec::new();
    if start > 0 {
        spans.push(Span::styled(
            "‹",
            Style::default().fg(theme.dim).add_modifier(Modifier::BOLD),
        ));
    }
    for (index, item) in items.iter().enumerate().take(end).skip(start) {
        let selected = index == active_idx;
        let style = if selected {
            Style::default()
                .fg(theme.bg)
                .bg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.dim)
        };
        spans.push(Span::styled(item.clone(), style));
        if index + 1 < end {
            spans.push(Span::raw(" "));
        }
    }
    if end < items.len() {
        spans.push(Span::styled(
            "›",
            Style::default().fg(theme.dim).add_modifier(Modifier::BOLD),
        ));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), pad_area);
}

/// 计算窄屏下可见的页签窗口：始终包含当前页签，尽量多显示，并在两端放滚动指示
fn visible_tab_range(widths: &[usize], active: usize, avail: usize) -> (usize, usize) {
    let n = widths.len();
    if n == 0 {
        return (0, 0);
    }
    let total: usize = widths.iter().sum::<usize>() + n.saturating_sub(1);
    if total <= avail {
        return (0, n);
    }
    let mut best: Option<(usize, usize, usize)> = None;
    for start in 0..=active.min(n.saturating_sub(1)) {
        for end in (active + 1).min(n)..=n {
            if start >= end || active < start || active >= end {
                continue;
            }
            let width = widths[start..end].iter().sum::<usize>()
                + (end - start).saturating_sub(1)
                + usize::from(start > 0)
                + usize::from(end < n);
            if width > avail {
                continue;
            }
            let count = end - start;
            let better = match best {
                None => true,
                Some((best_count, best_start, best_end)) => {
                    count > best_count
                        || (count == best_count
                            && center_distance(active, start, end)
                                < center_distance(active, best_start, best_end))
                }
            };
            if better {
                best = Some((count, start, end));
            }
        }
    }
    match best {
        Some((_, start, end)) => (start, end),
        None => (active, (active + 1).min(n)),
    }
}

fn center_distance(active: usize, start: usize, end: usize) -> usize {
    let mid = (start + end).saturating_sub(1) / 2;
    active.abs_diff(mid)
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

/// 只读文本信息浮层：标题 + 可滚动正文，居中弹出
pub(crate) fn info_modal(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    title: &str,
    body: &str,
    scroll: u16,
) {
    let width = area.width.saturating_sub(4).min(76);
    let height = area.height.saturating_sub(4).min(22);
    let vertical = Layout::vertical([Constraint::Length(height)]).flex(Flex::Center);
    let horizontal = Layout::horizontal([Constraint::Length(width)]).flex(Flex::Center);
    let popup = vertical.split(area)[0];
    let popup = horizontal.split(popup)[0];
    frame.render_widget(Clear, popup);
    let rows = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).split(popup);
    let block = panel(theme, title, true);
    frame.render_widget(
        Paragraph::new(body.to_owned())
            .block(block)
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0)),
        rows[0],
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            " j/k 滚动 · PgUp/PgDn 翻页 · Esc/q 关闭",
            Style::default().fg(theme.dim),
        ))),
        rows[1],
    );
}

/// 单步表单模态：一次显示一项（自动聚焦文本 / 左右切选项）+ 操作提示，居中弹出
pub(crate) fn form_modal(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    form: &crate::tui::form::Form,
) {
    let width = area.width.min(60);
    let height = 6u16.min(area.height);
    let vertical = Layout::vertical([Constraint::Length(height)]).flex(Flex::Center);
    let horizontal = Layout::horizontal([Constraint::Length(width)]).flex(Flex::Center);
    let popup = vertical.split(area)[0];
    let popup = horizontal.split(popup)[0];
    frame.render_widget(Clear, popup);

    let (cur, total) = form.step();
    let mut lines: Vec<Line<'_>> = Vec::with_capacity(2);
    if let Some(f) = form.current() {
        let label = Span::styled(format!("{} ", f.label), theme.accent_style());
        let value = match &f.kind {
            crate::tui::form::FieldKind::Text => Span::styled(
                format!("{}▏", f.value),
                Style::default().fg(theme.fg).add_modifier(Modifier::BOLD),
            ),
            crate::tui::form::FieldKind::Choice(_) => Span::styled(
                format!("◀ {} ▶", f.value),
                Style::default().fg(theme.fg).add_modifier(Modifier::BOLD),
            ),
        };
        lines.push(Line::from(vec![label, value]));
    }
    let hint = if form.is_last() {
        "Enter 完成 · Tab 切换 · Esc 取消"
    } else {
        "Enter 下一步 · Tab 切换 · Esc 取消"
    };
    lines.push(Line::from(Span::styled(
        hint,
        Style::default().fg(theme.dim),
    )));
    let title = format!("{}（{cur}/{total}）", form.title);
    let block = panel(theme, &title, true);
    frame.render_widget(Paragraph::new(lines).block(block), popup);
}

pub(crate) fn picker_modal(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    picker: &crate::tui::form::Picker,
) {
    let width = area.width.min(60);
    let max_list = 10usize;
    let filtered = picker.filtered();
    let content_rows = if picker.loading || picker.error.is_some() {
        1
    } else {
        filtered.len().clamp(1, max_list)
    };
    // 过滤输入行 + 内容行 + 边框
    let height = u16::try_from(1 + content_rows)
        .unwrap_or(u16::MAX)
        .saturating_add(2)
        .min(area.height);
    let vertical = Layout::vertical([Constraint::Length(height)]).flex(Flex::Center);
    let horizontal = Layout::horizontal([Constraint::Length(width)]).flex(Flex::Center);
    let popup = vertical.split(area)[0];
    let popup = horizontal.split(popup)[0];
    frame.render_widget(Clear, popup);

    let mut lines: Vec<Line<'_>> = Vec::with_capacity(1 + content_rows);
    if picker.loading {
        lines.push(Line::from(Span::styled("加载中…", theme.accent_style())));
    } else {
        lines.push(Line::from(vec![
            Span::styled("/ ", Style::default().fg(theme.accent)),
            Span::styled(picker.filter.clone(), Style::default().fg(theme.fg)),
            Span::styled("▏", Style::default().fg(theme.accent)),
        ]));
        if let Some(err) = &picker.error {
            lines.push(Line::from(Span::styled(
                err.clone(),
                Style::default().fg(theme.crashed),
            )));
        } else if filtered.is_empty() {
            lines.push(Line::from(Span::styled(
                "（无匹配）",
                Style::default().fg(theme.dim),
            )));
        } else {
            let visible = content_rows;
            let offset = if picker.selected >= visible {
                picker.selected + 1 - visible
            } else {
                0
            };
            for (i, item) in filtered.iter().enumerate().skip(offset).take(visible) {
                let selected = i == picker.selected;
                let (marker, style) = if selected {
                    (
                        "▸ ",
                        Style::default()
                            .fg(theme.bg)
                            .bg(theme.accent)
                            .add_modifier(Modifier::BOLD),
                    )
                } else {
                    ("  ", Style::default().fg(theme.fg))
                };
                lines.push(Line::from(Span::styled(format!("{marker}{item}"), style)));
            }
        }
    }
    let block = panel(theme, &picker.title, true);
    frame.render_widget(Paragraph::new(lines).block(block), popup);
}
