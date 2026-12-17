//! 浮层组件：which-key、帮助、键位浏览器、确认 / 信息 / 表单 / 选择器模态

use ratatui::Frame;
use ratatui::layout::{Constraint, Flex, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph, Wrap};

use super::super::hit::{ClickTarget, span_rect};
use super::super::keys::{self, Binding, Chord, Mode};
use super::super::render::RenderCtx;
use super::super::theme::Theme;
use super::{dw, max_width, pad, panel};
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

/// 危险操作确认浮层：标题 + 说明 +（可选）输入确认文本 + 可点击按钮
#[allow(clippy::too_many_lines)] // 确认弹窗内容与按钮布局集中展示更直观
pub(crate) fn confirm_modal(
    frame: &mut Frame<'_>,
    area: Rect,
    ctx: &mut RenderCtx<'_>,
    dialog: &crate::tui::form::Confirm,
) {
    let width = area.width.min(56);
    let typed = dialog.expect.is_some();
    let mut lines: Vec<Line<'_>> = Vec::with_capacity(4);
    for seg in dialog.message.split('\n') {
        lines.push(Line::from(Span::styled(
            seg.to_owned(),
            Style::default().fg(ctx.theme.fg),
        )));
    }
    if let Some(expect) = &dialog.expect {
        lines.push(Line::from(vec![
            Span::styled(
                pick(ctx.lang, "输入 ", "type "),
                Style::default().fg(ctx.theme.dim),
            ),
            Span::styled(
                expect.clone(),
                Style::default()
                    .fg(ctx.theme.accent_alt)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                pick(ctx.lang, " 确认：", " to confirm: "),
                Style::default().fg(ctx.theme.dim),
            ),
            Span::styled(
                format!("{}▏", dialog.input),
                Style::default().fg(ctx.theme.fg),
            ),
        ]));
    }
    let content_rows = u16::try_from(lines.len()).unwrap_or(u16::MAX);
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
    let rows = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), rows[0]);

    let confirm_key = if typed { "Enter" } else { "y" };
    let cancel_key = if typed { "Esc" } else { "n" };
    let confirm_label = pick(ctx.lang, "确认", "confirm");
    let cancel_label = pick(ctx.lang, "取消", "cancel");
    let confirm_chip = format!(" {confirm_key} ");
    let cancel_chip = format!(" {cancel_key} ");
    let confirm_w = dw(&confirm_chip) + 1 + dw(&confirm_label);
    let cancel_w = dw(&cancel_chip) + 1 + dw(&cancel_label);
    let bx = rows[1].x;
    let confirm_rect = Rect::new(
        bx,
        rows[1].y,
        u16::try_from(confirm_w)
            .unwrap_or(u16::MAX)
            .min(rows[1].width),
        1,
    );
    let cancel_x = bx.saturating_add(u16::try_from(confirm_w + 3).unwrap_or(u16::MAX));
    let cancel_rect = Rect::new(
        cancel_x,
        rows[1].y,
        u16::try_from(cancel_w)
            .unwrap_or(u16::MAX)
            .min(rows[1].width),
        1,
    );
    ctx.hits.add(confirm_rect, ClickTarget::Enter);
    ctx.hits.add(cancel_rect, ClickTarget::Escape);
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
        rows[1],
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

/// 单步表单模态：一次显示一项（自动聚焦文本 / 左右切选项）+ 可点击按钮，居中弹出
pub(crate) fn form_modal(
    frame: &mut Frame<'_>,
    area: Rect,
    ctx: &mut RenderCtx<'_>,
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
    let title = format!("{}（{cur}/{total}）", form.title);
    let block = panel(ctx.theme, &title, true);
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    if inner.height == 0 {
        return;
    }
    let rows = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    if rows[0].height > 0 {
        if let Some(f) = form.current() {
            let label = Span::styled(format!("{} ", f.label), ctx.theme.accent_style());
            let value = match &f.kind {
                crate::tui::form::FieldKind::Text => Span::styled(
                    format!("{}▏", f.value),
                    Style::default()
                        .fg(ctx.theme.fg)
                        .add_modifier(Modifier::BOLD),
                ),
                crate::tui::form::FieldKind::Choice(_) => Span::styled(
                    format!("◀ {} ▶", f.value),
                    Style::default()
                        .fg(ctx.theme.fg)
                        .add_modifier(Modifier::BOLD),
                ),
            };
            frame.render_widget(Paragraph::new(Line::from(vec![label, value])), rows[0]);
        }
        ctx.hits.add(rows[0], ClickTarget::Enter);
    }

    let step_label = if form.is_last() {
        pick(ctx.lang, "完成", "finish")
    } else {
        pick(ctx.lang, "下一步", "next")
    };
    let cancel_label = pick(ctx.lang, "取消", "cancel");
    let confirm_chip = " Enter ";
    let cancel_chip = " Esc ";
    let confirm_w = dw(confirm_chip) + 1 + dw(&step_label);
    let cancel_w = dw(cancel_chip) + 1 + dw(&cancel_label);
    let bx = rows[1].x;
    ctx.hits.add(
        Rect::new(
            bx,
            rows[1].y,
            u16::try_from(confirm_w)
                .unwrap_or(u16::MAX)
                .min(rows[1].width),
            1,
        ),
        ClickTarget::Enter,
    );
    let cancel_x = bx.saturating_add(u16::try_from(confirm_w + 3).unwrap_or(u16::MAX));
    ctx.hits.add(
        Rect::new(
            cancel_x,
            rows[1].y,
            u16::try_from(cancel_w)
                .unwrap_or(u16::MAX)
                .min(rows[1].width),
            1,
        ),
        ClickTarget::Escape,
    );
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                confirm_chip,
                Style::default()
                    .fg(ctx.theme.bg)
                    .bg(ctx.theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!(" {step_label}"), Style::default().fg(ctx.theme.dim)),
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
        rows[1],
    );
}

pub(crate) fn picker_modal(
    frame: &mut Frame<'_>,
    area: Rect,
    ctx: &mut RenderCtx<'_>,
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
    let block = panel(ctx.theme, &picker.title, true);
    let inner = block.inner(popup);

    let mut lines: Vec<Line<'_>> = Vec::with_capacity(1 + content_rows);
    if picker.loading {
        lines.push(Line::from(Span::styled(
            crate::i18n::text(ctx.lang, "加载中…", "loading…"),
            ctx.theme.accent_style(),
        )));
    } else {
        lines.push(Line::from(vec![
            Span::styled("/ ", Style::default().fg(ctx.theme.accent)),
            Span::styled(picker.filter.clone(), Style::default().fg(ctx.theme.fg)),
            Span::styled("▏", Style::default().fg(ctx.theme.accent)),
        ]));
        if let Some(err) = &picker.error {
            lines.push(Line::from(Span::styled(
                err.clone(),
                Style::default().fg(ctx.theme.crashed),
            )));
        } else if filtered.is_empty() {
            lines.push(Line::from(Span::styled(
                crate::i18n::text(ctx.lang, "（无匹配）", "(no matches)"),
                Style::default().fg(ctx.theme.dim),
            )));
        } else {
            let visible = content_rows;
            let offset = if picker.selected >= visible {
                picker.selected + 1 - visible
            } else {
                0
            };
            for (i, item) in filtered.iter().enumerate().skip(offset).take(visible) {
                let line_index = 1 + (i - offset);
                let y = inner
                    .y
                    .saturating_add(u16::try_from(line_index).unwrap_or(u16::MAX));
                if y < inner.bottom() {
                    ctx.hits.add(
                        Rect::new(inner.x, y, inner.width, 1),
                        ClickTarget::PickerChoose(i),
                    );
                }
                let selected = i == picker.selected;
                let (marker, style) = if selected {
                    (
                        "▸ ",
                        Style::default()
                            .fg(ctx.theme.bg)
                            .bg(ctx.theme.accent)
                            .add_modifier(Modifier::BOLD),
                    )
                } else {
                    ("  ", Style::default().fg(ctx.theme.fg))
                };
                lines.push(Line::from(Span::styled(format!("{marker}{item}"), style)));
            }
        }
    }
    frame.render_widget(Paragraph::new(lines).block(block), popup);
}
