//! 浮层组件：which-key、帮助、键位浏览器、确认 / 信息 / 表单 / 选择器模态

use crossterm::event::{KeyCode, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Flex, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph, Wrap};

use super::super::hit::{ClickTarget, row_rect, span_rect};
use super::super::keys::{self, Binding, Chord, Mode};
use super::super::menu::{PanelAction, PanelItem};
use super::super::render::RenderCtx;
use super::super::theme::Theme;
use super::{dw, filter_bar, max_width, pad, panel, truncate};
use crate::i18n::pick;
use crate::locale::Lang;

/// which-key：前缀激活时在底部弹出一列「下一键 + 说明」
///
/// 数据来自 [`keys::continuations`]，与分发同一份表；`Esc`/超时由调用方收起。
/// 多列按显示宽度对齐（CJK 记 2 列），列与列之间留统一间距。
pub(crate) fn which_key(
    frame: &mut Frame<'_>,
    area: Rect,
    ctx: &mut RenderCtx<'_>,
    prefix: &str,
    items: &[(Chord, &'static str)],
) {
    if items.is_empty() {
        return;
    }
    let theme = ctx.theme;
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
    let inner = block.inner(rect);
    for r in 0..rows {
        for c in 0..cols {
            let idx = c * rows + r;
            let Some((chord, _)) = items.get(idx) else {
                continue;
            };
            let x = inner
                .x
                .saturating_add(u16::try_from(c * (cell_w + gutter)).unwrap_or(u16::MAX));
            let y = inner
                .y
                .saturating_add(1)
                .saturating_add(u16::try_from(r).unwrap_or(u16::MAX));
            if y < inner.bottom() {
                ctx.hits
                    .add(span_rect(x, y, cell_w), ClickTarget::Key(*chord));
            }
        }
    }
    frame.render_widget(Paragraph::new(lines).block(block), rect);
}

/// 页面菜单面板：Space 菜单打开时在屏幕中央展示当前页全部动作
#[allow(clippy::too_many_lines)] // 网格布局与命中区登记集中展示更直观
pub(crate) fn menu_panel(
    frame: &mut Frame<'_>,
    area: Rect,
    ctx: &mut RenderCtx<'_>,
    title: &str,
    items: &[PanelItem],
) {
    if items.is_empty() {
        return;
    }
    let theme = ctx.theme;
    let lang = ctx.lang;
    let labels: Vec<&str> = items.iter().map(|item| item.key.as_str()).collect();
    let key_w = max_width(labels.iter().copied());
    let desc_w = max_width(items.iter().map(|item| item.desc.as_str()));
    let gutter = 3usize;
    let cell_w = key_w + 3 + desc_w;
    let avail = area.width.saturating_sub(4) as usize;
    let cols = ((avail + gutter) / (cell_w + gutter))
        .clamp(1, 4)
        .min(items.len())
        .max(1);
    let rows = items.len().div_ceil(cols);
    let content_w = cols * cell_w + cols.saturating_sub(1) * gutter;
    let width = (u16::try_from(content_w).unwrap_or(u16::MAX))
        .saturating_add(4)
        .min(area.width);
    let height = u16::try_from(rows)
        .unwrap_or(u16::MAX)
        .saturating_add(2)
        .min(area.height);
    let vertical = Layout::vertical([Constraint::Length(height)]).flex(Flex::Center);
    let horizontal = Layout::horizontal([Constraint::Length(width)]).flex(Flex::Center);
    let popup = vertical.split(area)[0];
    let popup = horizontal.split(popup)[0];
    frame.render_widget(Clear, popup);

    let mut lines: Vec<Line<'_>> = Vec::with_capacity(rows);
    for r in 0..rows {
        let mut spans: Vec<Span<'_>> = Vec::new();
        for c in 0..cols {
            if c > 0 {
                spans.push(Span::styled(" ".repeat(gutter), Style::default()));
            }
            let idx = c * rows + r;
            if let Some(item) = items.get(idx) {
                let key = pad(&item.key, key_w);
                spans.push(Span::styled(
                    format!(" {key} "),
                    Style::default()
                        .fg(theme.bg)
                        .bg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ));
                spans.push(Span::styled(
                    format!(" {}", pad(&item.desc, desc_w)),
                    Style::default().fg(theme.fg),
                ));
            } else {
                spans.push(Span::styled(" ".repeat(cell_w), Style::default()));
            }
        }
        lines.push(Line::from(spans));
    }
    let title = pick(lang, format!("菜单 · {title}"), format!("Menu · {title}"));
    let block = panel(theme, &title, true);
    let inner = block.inner(popup);
    for r in 0..rows {
        for c in 0..cols {
            let idx = c * rows + r;
            let Some(item) = items.get(idx) else {
                continue;
            };
            let x = inner
                .x
                .saturating_add(u16::try_from(c * (cell_w + gutter)).unwrap_or(u16::MAX));
            let y = inner.y.saturating_add(u16::try_from(r).unwrap_or(u16::MAX));
            if y < inner.bottom() {
                let target = match item.action {
                    PanelAction::Action(action) => ClickTarget::MenuAction(action),
                    PanelAction::Key(chord) => ClickTarget::Key(chord),
                };
                ctx.hits.add(
                    Rect::new(
                        x,
                        y,
                        u16::try_from(cell_w).unwrap_or(u16::MAX).min(inner.width),
                        1,
                    ),
                    target,
                );
            }
        }
    }
    frame.render_widget(Paragraph::new(lines).block(block), popup);
}

/// 居中的帮助浮层：列出全局快捷键
pub(crate) fn help_overlay(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    entries: &[(&str, &str)],
    lang: Lang,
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
    lines.push(Line::from(Span::styled(
        crate::i18n::text(lang, "快捷键", "shortcuts"),
        theme.accent_style(),
    )));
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
    let block = panel(theme, crate::i18n::text(lang, "帮助", "help"), true);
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
    lang: Lang,
) {
    let rows: Vec<&Binding> = bindings.iter().filter(|b| b.mode == mode).collect();
    if rows.is_empty() {
        return;
    }
    let key_labels: Vec<String> = rows.iter().map(|b| keys::keys_label(b.keys)).collect();
    let key_w = max_width(key_labels.iter().map(String::as_str));
    let desc_w = max_width(rows.iter().map(|b| b.desc.get(lang)));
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
                        format!(" {}", pad(b.desc.get(lang), desc_w)),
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
    let title = pick(
        lang,
        format!("键位 · {}（Esc 关闭）", mode.label()),
        format!("keymap · {} (Esc to close)", mode.label()),
    );
    let block = panel(theme, &title, true);
    frame.render_widget(Paragraph::new(lines).block(block), rect);
}

/// 多选确认列表浮层：说明 + 可滚动勾选列表 + y 确认 / n 取消
#[allow(clippy::too_many_lines)] // 列表、滚动、点击区与底部按钮布局集中展示更直观
pub(crate) fn checklist_modal(
    frame: &mut Frame<'_>,
    area: Rect,
    ctx: &mut RenderCtx<'_>,
    checklist: &crate::tui::form::Checklist,
) {
    let theme = ctx.theme;
    let lang = ctx.lang;
    let width = area.width.min(78);
    let content_w = usize::from(width.saturating_sub(4)).max(1);
    let message_rows = wrapped_rows(&checklist.message, content_w);
    let max_list = usize::from(
        area.height
            .saturating_sub(message_rows.saturating_add(6))
            .max(3),
    )
    .min(14);
    let visible_rows = checklist.items.len().clamp(1, max_list);
    let height = message_rows
        .saturating_add(1)
        .saturating_add(u16::try_from(visible_rows).unwrap_or(u16::MAX))
        .saturating_add(1)
        .saturating_add(2)
        .min(area.height);
    let vertical = Layout::vertical([Constraint::Length(height)]).flex(Flex::Center);
    let horizontal = Layout::horizontal([Constraint::Length(width)]).flex(Flex::Center);
    let popup = vertical.split(area)[0];
    let popup = horizontal.split(popup)[0];
    frame.render_widget(Clear, popup);

    let title = format!(
        "{} · {}/{}",
        checklist.title,
        checklist.checked_count(),
        checklist.items.len()
    );
    let block = panel(theme, &title, true);
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    if inner.height == 0 {
        return;
    }
    let message_h = message_rows.min(inner.height.saturating_sub(2));
    let rows = Layout::vertical([
        Constraint::Length(message_h),
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .split(inner);
    frame.render_widget(
        Paragraph::new(checklist.message.clone())
            .style(Style::default().fg(theme.fg))
            .wrap(Wrap { trim: false }),
        rows[0],
    );

    let list_area = rows[1];
    let total = checklist.items.len();
    let (offset, end) =
        checklist
            .scroll
            .window(total, checklist.selected, usize::from(list_area.height));
    let label_w = max_width(checklist.items.iter().map(|item| item.label.as_str()))
        .clamp(8, 28)
        .min((list_area.width as usize).saturating_sub(10).max(8));
    let mut lines: Vec<Line<'_>> = Vec::with_capacity(end.saturating_sub(offset));
    for (row, (index, item)) in checklist
        .items
        .iter()
        .enumerate()
        .skip(offset)
        .take(end.saturating_sub(offset))
        .enumerate()
    {
        let selected = index == checklist.selected;
        let checked = checklist.is_checked(&item.id);
        let row_style = if selected {
            Style::default()
                .fg(theme.bg)
                .bg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.fg)
        };
        let check_style = if selected {
            row_style
        } else if checked {
            Style::default()
                .fg(theme.accent_alt)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.dim)
        };
        let detail_style = if selected {
            row_style
        } else {
            Style::default().fg(theme.dim)
        };
        let marker = if selected { "▸" } else { " " };
        let check = if checked { "[✓]" } else { "[ ]" };
        let label = pad(&truncate(&item.label, label_w), label_w);
        let used = 2 + 1 + 3 + 1 + label_w + 2;
        let detail_w = (list_area.width as usize).saturating_sub(used);
        let detail = truncate(&item.detail, detail_w);
        lines.push(Line::from(vec![
            Span::styled(format!(" {marker} "), row_style),
            Span::styled(format!("{check} "), check_style),
            Span::styled(label, row_style),
            Span::styled(format!("  {detail}"), detail_style),
        ]));
        if let Some(rect) = row_rect(list_area, row, 0) {
            ctx.hits.add(rect, ClickTarget::ChecklistRow(index));
        }
    }
    frame.render_widget(Paragraph::new(lines), list_area);

    let footer = rows[2];
    let confirm_label = pick(lang, "确认", "confirm");
    let cancel_label = pick(lang, "取消", "cancel");
    let confirm_chip = " y ";
    let cancel_chip = " n ";
    let confirm_w = dw(confirm_chip) + 1 + dw(&confirm_label);
    let cancel_w = dw(cancel_chip) + 1 + dw(&cancel_label);
    let confirm_rect = Rect::new(
        footer.x,
        footer.y,
        u16::try_from(confirm_w)
            .unwrap_or(u16::MAX)
            .min(footer.width),
        1,
    );
    let cancel_x = footer
        .x
        .saturating_add(u16::try_from(confirm_w + 3).unwrap_or(u16::MAX));
    let cancel_rect = Rect::new(
        cancel_x,
        footer.y,
        u16::try_from(cancel_w)
            .unwrap_or(u16::MAX)
            .min(footer.right().saturating_sub(cancel_x)),
        1,
    );
    ctx.hits.add(confirm_rect, ClickTarget::Key(keys::k('y')));
    ctx.hits.add(cancel_rect, ClickTarget::Key(keys::k('n')));
    let hint = pick(
        lang,
        " j/k 移动 · Space 切换 · a 全选 · A/N 全不选 ",
        " j/k move · Space toggle · a all · A/N none ",
    );
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                confirm_chip,
                Style::default()
                    .fg(theme.bg)
                    .bg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!(" {confirm_label}"), Style::default().fg(theme.dim)),
            Span::raw("   "),
            Span::styled(
                cancel_chip,
                Style::default()
                    .fg(theme.bg)
                    .bg(theme.crashed)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!(" {cancel_label}"), Style::default().fg(theme.dim)),
            Span::styled(hint, Style::default().fg(theme.dim)),
        ])),
        footer,
    );
}

/// 危险操作确认浮层：标题 + 说明 +（可选）输入确认文本 + 可点击按钮
fn wrapped_rows(text: &str, width: usize) -> u16 {
    if width == 0 {
        return 1;
    }
    let rows: usize = text
        .split('\n')
        .map(|line| {
            let line_width = dw(line);
            if line_width == 0 {
                1
            } else {
                line_width.div_ceil(width)
            }
        })
        .sum();
    u16::try_from(rows.max(1)).unwrap_or(u16::MAX)
}

#[allow(clippy::too_many_lines)] // 确认弹窗内容与按钮布局集中展示更直观
pub(crate) fn confirm_modal(
    frame: &mut Frame<'_>,
    area: Rect,
    ctx: &mut RenderCtx<'_>,
    dialog: &crate::tui::form::Confirm,
) {
    let width = area.width.min(56);
    let typed = dialog.expect.is_some();
    let content_w = usize::from(width.saturating_sub(4)).max(1);
    let message_rows = wrapped_rows(&dialog.message, content_w);
    let prompt = dialog.expect.as_ref().map(|expect| {
        pick(
            ctx.lang,
            format!("输入 {expect} 确认："),
            format!("type {expect} to confirm:"),
        )
    });
    let prompt_rows = prompt
        .as_deref()
        .map_or(0, |text| wrapped_rows(text, content_w));
    let input_rows = u16::from(typed);
    let content_rows = message_rows
        .saturating_add(prompt_rows)
        .saturating_add(input_rows);
    let height = content_rows
        .saturating_add(1)
        .saturating_add(2)
        .min(area.height);
    let vertical = Layout::vertical([Constraint::Length(height)]).flex(Flex::Center);
    let horizontal = Layout::horizontal([Constraint::Length(width)]).flex(Flex::Center);
    let popup = vertical.split(area)[0];
    let popup = horizontal.split(popup)[0];
    frame.render_widget(Clear, popup);

    let block =
        panel(ctx.theme, &dialog.title, true).border_style(Style::default().fg(ctx.theme.crashed));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    if inner.height == 0 {
        return;
    }
    let footer = Rect::new(
        inner.x,
        inner.y.saturating_add(inner.height.saturating_sub(1)),
        inner.width,
        1,
    );
    let content = Rect::new(
        inner.x,
        inner.y,
        inner.width,
        inner.height.saturating_sub(1),
    );
    let mut constraints = vec![Constraint::Length(message_rows)];
    if typed {
        constraints.push(Constraint::Length(prompt_rows));
        constraints.push(Constraint::Length(1));
    }
    constraints.push(Constraint::Min(0));
    let sections = Layout::vertical(constraints).split(content);
    let mut index = 0;
    frame.render_widget(
        Paragraph::new(dialog.message.clone()).wrap(Wrap { trim: false }),
        sections[index],
    );
    index += 1;
    if let Some(prompt) = prompt {
        frame.render_widget(
            Paragraph::new(prompt)
                .style(Style::default().fg(ctx.theme.dim))
                .wrap(Wrap { trim: false }),
            sections[index],
        );
        index += 1;
        let avail = usize::from(sections[index].width).saturating_sub(2);
        let (shown, caret) =
            crate::tui::edit::visible_window(&dialog.input, dialog.input.chars().count(), avail);
        if avail > 0 {
            let x = sections[index]
                .x
                .saturating_add(2)
                .saturating_add(u16::try_from(caret).unwrap_or(u16::MAX))
                .min(sections[index].right().saturating_sub(1));
            frame.set_cursor_position(ratatui::layout::Position::new(x, sections[index].y));
        }
        let input_line = Line::from(vec![
            Span::styled(
                "> ",
                Style::default()
                    .fg(ctx.theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(shown, Style::default().fg(ctx.theme.fg)),
            Span::styled("▏", Style::default().fg(ctx.theme.accent)),
        ]);
        frame.render_widget(Paragraph::new(input_line), sections[index]);
    }

    let (confirm_key, cancel_key, confirm_target, cancel_target) = if typed {
        ("Enter", "Esc", ClickTarget::Enter, ClickTarget::Escape)
    } else {
        (
            "y",
            "n",
            ClickTarget::Key(keys::k('y')),
            ClickTarget::Key(keys::k('n')),
        )
    };
    let confirm_label = pick(ctx.lang, "确认", "confirm");
    let cancel_label = pick(ctx.lang, "取消", "cancel");
    let confirm_chip = format!(" {confirm_key} ");
    let cancel_chip = format!(" {cancel_key} ");
    let confirm_w = dw(&confirm_chip) + 1 + dw(&confirm_label);
    let cancel_w = dw(&cancel_chip) + 1 + dw(&cancel_label);
    let bx = footer.x;
    let confirm_rect = Rect::new(
        bx,
        footer.y,
        u16::try_from(confirm_w)
            .unwrap_or(u16::MAX)
            .min(footer.width),
        1,
    );
    let cancel_x = bx.saturating_add(u16::try_from(confirm_w + 3).unwrap_or(u16::MAX));
    let cancel_rect = Rect::new(
        cancel_x,
        footer.y,
        u16::try_from(cancel_w)
            .unwrap_or(u16::MAX)
            .min(footer.width),
        1,
    );
    ctx.hits.add(confirm_rect, confirm_target);
    ctx.hits.add(cancel_rect, cancel_target);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                confirm_chip,
                Style::default()
                    .fg(ctx.theme.bg)
                    .bg(ctx.theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" {confirm_label}"),
                Style::default().fg(ctx.theme.dim),
            ),
            Span::raw("   "),
            Span::styled(
                cancel_chip,
                Style::default()
                    .fg(ctx.theme.bg)
                    .bg(ctx.theme.crashed)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" {cancel_label}"),
                Style::default().fg(ctx.theme.dim),
            ),
        ])),
        footer,
    );
}

/// 只读文本信息浮层：标题 + 可滚动正文，居中弹出
#[allow(clippy::too_many_arguments)] // 渲染所需的独立参数多，打包结构体反而更绕
pub(crate) fn info_modal(
    frame: &mut Frame<'_>,
    area: Rect,
    ctx: &mut RenderCtx<'_>,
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
    let block = panel(ctx.theme, title, true);
    frame.render_widget(
        Paragraph::new(body.to_owned())
            .block(block)
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0)),
        rows[0],
    );
    ctx.hits.add(rows[1], ClickTarget::Escape);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            pick(
                ctx.lang,
                " j/k 滚动 · PgUp/PgDn 翻页 · Esc/q 关闭",
                " j/k scroll · PgUp/PgDn page · Esc/q close",
            ),
            Style::default().fg(ctx.theme.dim),
        ))),
        rows[1],
    );
}

/// 表格式表单模态：显示全部字段列表，顶部过滤输入，上下/jk 选择，回车进入行内编辑或选择列表
#[allow(clippy::too_many_lines)] // 列表、行内编辑、校验提示与按钮布局集中展示更直观
pub(crate) fn form_modal(
    frame: &mut Frame<'_>,
    area: Rect,
    ctx: &mut RenderCtx<'_>,
    form: &crate::tui::form::Form,
) {
    let theme = ctx.theme;
    let lang = ctx.lang;
    let width = area.width.min(72);
    let issue = form.issue();
    let issue_rows = u16::from(issue.is_some());
    let visible = form.visible_indices();
    let total = visible.len();
    let max_visible = usize::from(area.height.saturating_sub(5 + issue_rows).max(1));
    let visible_rows = total.clamp(1, max_visible);
    let height = u16::try_from(visible_rows)
        .unwrap_or(u16::MAX)
        .saturating_add(4 + issue_rows)
        .min(area.height);
    let vertical = Layout::vertical([Constraint::Length(height)]).flex(Flex::Center);
    let horizontal = Layout::horizontal([Constraint::Length(width)]).flex(Flex::Center);
    let popup = vertical.split(area)[0];
    let popup = horizontal.split(popup)[0];
    frame.render_widget(Clear, popup);

    let title = if form.is_editing() {
        pick(
            lang,
            format!("{} · 编辑", form.title),
            format!("{} · editing", form.title),
        )
    } else {
        form.title.clone()
    };
    let block = panel(theme, &title, true);
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    if inner.height == 0 {
        return;
    }
    let rows = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(issue_rows),
        Constraint::Length(1),
    ])
    .split(inner);
    let filter_area = rows[0];
    let content = rows[1];
    let issue_area = rows[2];
    let footer = rows[3];

    filter_bar(
        frame,
        filter_area,
        ctx,
        form.filter(),
        ClickTarget::FormFilter,
        None,
    );

    let selected_pos = visible
        .iter()
        .position(|&index| index == form.selected)
        .unwrap_or(0);
    let (offset, end) = form.scroll.window(total, selected_pos, visible_rows);
    let label_w = max_width(form.fields.iter().map(|f| f.label.as_str()));
    let inner_w = content.width as usize;
    let mut lines: Vec<Line<'_>> = Vec::with_capacity(visible_rows);
    for (row, &i) in visible[offset..end].iter().enumerate() {
        let Some(field) = form.fields.get(i) else {
            break;
        };
        let selected = i == form.selected;
        let editing = form.editing() == Some(i);
        let marker = if selected { "▸" } else { " " };
        let label = pad(&field.label, label_w);
        let value_text = if editing {
            match &field.kind {
                crate::tui::form::FieldKind::Text(_) => {
                    text_with_cursor(&field.value, form.edit_cursor())
                }
                crate::tui::form::FieldKind::Choice(_) => {
                    format!("◀ {} ▶", field.display_value())
                }
                crate::tui::form::FieldKind::Dynamic => field.value.clone(),
            }
        } else if field.value.is_empty() && field.is_optional() {
            pick(lang, "（默认）", "(default)")
        } else {
            field.display_value().to_owned()
        };
        let left_w = 3 + label_w;
        let gap_min = 2;
        let max_value_w = inner_w.saturating_sub(left_w + gap_min).max(1);
        let value_text = truncate(&value_text, max_value_w);
        let value_w = dw(&value_text);
        let gap = inner_w.saturating_sub(left_w + value_w).max(gap_min);
        let row_style = if editing {
            Style::default()
                .fg(theme.bg)
                .bg(theme.accent_alt)
                .add_modifier(Modifier::BOLD)
        } else if selected {
            theme.selected()
        } else {
            Style::default().fg(theme.fg)
        };
        let value_style = if editing || selected {
            row_style
        } else {
            Style::default().fg(theme.dim)
        };
        let left_arrow = value_text.starts_with('◀');
        let right_arrow_x = value_text
            .strip_suffix('▶')
            .and_then(|prefix| u16::try_from(dw(prefix)).ok());
        lines.push(Line::from(vec![
            Span::styled(format!(" {marker} {label}"), row_style),
            Span::styled(" ".repeat(gap), row_style),
            Span::styled(value_text, value_style),
        ]));
        let y = content
            .y
            .saturating_add(u16::try_from(row).unwrap_or(u16::MAX));
        if y < content.bottom() {
            ctx.hits.add(
                Rect::new(content.x, y, content.width, 1),
                ClickTarget::FormRow(i),
            );
            if editing && matches!(field.kind, crate::tui::form::FieldKind::Choice(_)) {
                let value_x = content
                    .x
                    .saturating_add(u16::try_from(left_w + gap).unwrap_or(u16::MAX));
                if left_arrow && value_x < content.right() {
                    ctx.hits.add(
                        span_rect(value_x, y, 1),
                        ClickTarget::Key(Chord {
                            code: KeyCode::Left,
                            mods: KeyModifiers::NONE,
                        }),
                    );
                }
                if let Some(offset) = right_arrow_x {
                    let x = value_x.saturating_add(offset);
                    if x < content.right() {
                        ctx.hits.add(
                            span_rect(x, y, 1),
                            ClickTarget::Key(Chord {
                                code: KeyCode::Right,
                                mods: KeyModifiers::NONE,
                            }),
                        );
                    }
                }
            }
        }
    }
    if form.fields.is_empty() {
        lines.push(Line::from(Span::styled(
            pick(lang, "（无可设置项）", "(no settings)"),
            Style::default().fg(theme.dim),
        )));
    } else if total == 0 {
        lines.push(Line::from(Span::styled(
            pick(lang, "（无匹配项）", "(no matches)"),
            Style::default().fg(theme.dim),
        )));
    }
    frame.render_widget(Paragraph::new(lines), content);

    if let Some(issue) = issue {
        let message = match issue {
            crate::tui::form::FieldIssue::Required => {
                pick(lang, "此项必填", "this field is required")
            }
            crate::tui::form::FieldIssue::InvalidNumber { min, max } => pick(
                lang,
                format!("请输入 {min}–{max} 之间的数字"),
                format!("enter a number between {min} and {max}"),
            ),
        };
        frame.render_widget(
            Paragraph::new(Span::styled(
                format!(" ! {message}"),
                Style::default()
                    .fg(theme.crashed)
                    .add_modifier(Modifier::BOLD),
            )),
            issue_area,
        );
    }

    let buttons: Vec<(&str, &str, ClickTarget)> = if form.is_editing() {
        vec![
            (
                "Enter",
                crate::i18n::text(lang, "确认", "confirm"),
                ClickTarget::Enter,
            ),
            (
                "Esc",
                crate::i18n::text(lang, "取消修改", "revert"),
                ClickTarget::Escape,
            ),
        ]
    } else {
        let enter_label = if form.selected_needs_list() {
            crate::i18n::text(lang, "选择", "select")
        } else {
            crate::i18n::text(lang, "编辑", "edit")
        };
        vec![
            ("Enter", enter_label, ClickTarget::Enter),
            (
                "y",
                crate::i18n::text(lang, "保存", "save"),
                ClickTarget::Key(keys::k('y')),
            ),
            (
                "Esc/n",
                crate::i18n::text(lang, "取消", "cancel"),
                ClickTarget::Escape,
            ),
        ]
    };
    let mut spans: Vec<Span<'_>> = Vec::new();
    let mut bx = footer.x;
    for (i, (key, label, target)) in buttons.iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw("   "));
            bx = bx.saturating_add(3);
        }
        let chip = format!(" {key} ");
        let button_w = dw(&chip) + 1 + dw(label);
        let rect_w = u16::try_from(button_w)
            .unwrap_or(u16::MAX)
            .min(footer.right().saturating_sub(bx));
        if rect_w > 0 {
            ctx.hits.add(Rect::new(bx, footer.y, rect_w, 1), *target);
        }
        let chip_bg = if matches!(target, ClickTarget::Escape) {
            theme.crashed
        } else {
            theme.accent
        };
        spans.push(Span::styled(
            chip,
            Style::default()
                .fg(theme.bg)
                .bg(chip_bg)
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(
            format!(" {label}"),
            Style::default().fg(theme.dim),
        ));
        bx = bx.saturating_add(u16::try_from(button_w).unwrap_or(u16::MAX));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), footer);
}

/// 在文本值中插入光标标记（`▏`）
fn text_with_cursor(text: &str, cursor: usize) -> String {
    let mut out = String::new();
    let mut placed = false;
    for (idx, ch) in text.chars().enumerate() {
        if idx == cursor {
            out.push('▏');
            placed = true;
        }
        out.push(ch);
    }
    if !placed {
        out.push('▏');
    }
    out
}

#[allow(clippy::too_many_lines)]
pub(crate) fn picker_modal(
    frame: &mut Frame<'_>,
    area: Rect,
    ctx: &mut RenderCtx<'_>,
    picker: &crate::tui::form::Picker,
) {
    let width = area.width.min(60);
    let max_list = 10usize;
    let filtered = picker.filtered();
    let nav = picker.page_nav();
    let total_rows = filtered.len() + nav.len();
    let content_rows = if picker.loading || picker.error.is_some() {
        1
    } else {
        total_rows.clamp(1, max_list)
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
    let block = panel(ctx.theme, &picker.title, true);
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    if inner.height == 0 {
        return;
    }
    let rows = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).split(inner);
    let placeholder = if picker.search_on_enter {
        Some(("搜索", "search"))
    } else {
        None
    };
    filter_bar(
        frame,
        rows[0],
        ctx,
        picker.filter(),
        ClickTarget::PickerFilter,
        placeholder,
    );
    let content = rows[1];

    let mut lines: Vec<Line<'_>> = Vec::with_capacity(content_rows);
    if picker.loading {
        lines.push(Line::from(Span::styled(
            crate::i18n::text(ctx.lang, "加载中…", "loading…"),
            ctx.theme.accent_style(),
        )));
    } else if let Some(err) = &picker.error {
        lines.push(Line::from(Span::styled(
            err.clone(),
            Style::default().fg(ctx.theme.crashed),
        )));
    } else if total_rows == 0 {
        lines.push(Line::from(Span::styled(
            crate::i18n::text(ctx.lang, "（无匹配）", "(no matches)"),
            Style::default().fg(ctx.theme.dim),
        )));
    } else {
        let visible = content_rows;
        let selected_pos = picker.selected.min(total_rows.saturating_sub(1));
        let (offset, end) = picker.scroll.window(total_rows, selected_pos, visible);
        for row in offset..end {
            let y = content
                .y
                .saturating_add(u16::try_from(row - offset).unwrap_or(u16::MAX));
            let (label, target) = if row < filtered.len() {
                (filtered[row].clone(), ClickTarget::PickerChoose(row))
            } else {
                let nav_index = row - filtered.len();
                match nav.get(nav_index) {
                    Some(crate::tui::form::PickerPageNav::Prev(page)) => (
                        crate::i18n::text(ctx.lang, "‹ 上一页", "‹ previous").to_owned(),
                        ClickTarget::PickerPage(*page),
                    ),
                    Some(crate::tui::form::PickerPageNav::Next(page)) => (
                        crate::i18n::text(ctx.lang, "下一页 ›", "next ›").to_owned(),
                        ClickTarget::PickerPage(*page),
                    ),
                    None => continue,
                }
            };
            if y < content.bottom() {
                ctx.hits
                    .add(Rect::new(content.x, y, content.width, 1), target);
            }
            let selected = row == picker.selected;
            let (marker, style) = if selected {
                (
                    "▸ ",
                    Style::default()
                        .fg(ctx.theme.bg)
                        .bg(ctx.theme.accent)
                        .add_modifier(Modifier::BOLD),
                )
            } else if row >= filtered.len() {
                ("  ", Style::default().fg(ctx.theme.dim))
            } else {
                ("  ", Style::default().fg(ctx.theme.fg))
            };
            lines.push(Line::from(Span::styled(format!("{marker}{label}"), style)));
        }
    }
    frame.render_widget(Paragraph::new(lines), content);
}
