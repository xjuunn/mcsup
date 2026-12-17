//! 可复用组件：标题栏、状态栏、面板边框、状态徽标、which-key、命令栏、浮层
//!
//! 组件只吃 [`Theme`] 与数据，不认识 `App`。新页面拼这些积木即可保持一致观感；
//! 改一处样式，全应用统一。

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph, Wrap};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::hit::{ClickTarget, HitMap};
use super::keys::{self, Action, Binding, Chord, Mode};
use super::menu::MenuItem;
use super::theme::{StatusKind, Theme};
use crate::i18n::pick;
use crate::locale::Lang;
use crate::tui::tab::Tab;

/// 脉冲条每帧前进的格数：与 50ms 渲染节拍配合约 1.3s 一轮，观感更快更顺
const PULSE_STEP: u64 = 2;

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
pub(crate) fn status_badge(theme: Theme, kind: StatusKind, lang: Lang) -> Span<'static> {
    let color = theme.status(kind);
    Span::styled(
        format!("{} {}", kind.dot(), status_label(kind, lang)),
        Style::default().fg(color).add_modifier(Modifier::BOLD),
    )
}

/// 状态文案
pub(crate) fn status_label(kind: StatusKind, lang: Lang) -> &'static str {
    match kind {
        StatusKind::Running => crate::i18n::text(lang, "运行中", "running"),
        StatusKind::Starting => crate::i18n::text(lang, "启动中", "starting"),
        StatusKind::Stopping => crate::i18n::text(lang, "停止中", "stopping"),
        StatusKind::Stopped => crate::i18n::text(lang, "未运行", "stopped"),
        StatusKind::Crashed => crate::i18n::text(lang, "已崩溃", "crashed"),
    }
}

/// 顶部标题栏：左侧品牌 + 工作区，右侧版本
pub(crate) fn header(frame: &mut Frame<'_>, area: Rect, theme: Theme, workspace: &str, lang: Lang) {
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
            pick(
                lang,
                format!("工作区 ⟨{workspace}⟩"),
                format!("workspace ⟨{workspace}⟩"),
            ),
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

/// 底部菜单栏：Space 菜单提示 / 当前页二级动作 / Insert 提示 + 右侧 toast
///
/// 未打开 Space 菜单时只显示 `Space 菜单` 提示；按 Space 后展示当前页的二级
/// 快捷键。菜单项按可用宽度自适应，放不下的以 `…` 收尾；有提示时在右侧预留
/// 提示区域，避免按键高亮色块与提示文字重叠。
#[allow(clippy::too_many_arguments, clippy::too_many_lines)] // 渲染所需的独立参数多，打包结构体反而更绕
pub(crate) fn menu_bar(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    mode: Mode,
    items: &[MenuItem],
    open: bool,
    lang: Lang,
    toast: Option<&str>,
    hits: &mut HitMap,
) {
    let block = Block::default().style(Style::default().bg(theme.footer_bg));
    frame.render_widget(block, area);
    let pad = Rect {
        x: area.x + 1,
        y: area.y,
        width: area.width.saturating_sub(2),
        height: area.height,
    };
    if pad.width == 0 || pad.height == 0 {
        return;
    }

    let chips: Vec<(String, String, ClickTarget)> = if mode == Mode::Insert {
        vec![
            (
                "Enter".to_owned(),
                crate::i18n::text(lang, "发送", "send").to_owned(),
                ClickTarget::Enter,
            ),
            (
                "Esc".to_owned(),
                crate::i18n::text(lang, "返回", "back").to_owned(),
                ClickTarget::Escape,
            ),
        ]
    } else if open {
        items
            .iter()
            .map(|item| {
                (
                    item.key.label(),
                    item.desc.get(lang).to_owned(),
                    ClickTarget::MenuAction(item.action),
                )
            })
            .collect()
    } else {
        vec![(
            "Space".to_owned(),
            crate::i18n::text(lang, "菜单", "menu").to_owned(),
            ClickTarget::OpenMenu,
        )]
    };

    let toast_text = toast.map(|msg| truncate(msg, pad.width.saturating_sub(1) as usize));
    let toast_w = toast_text
        .as_ref()
        .map_or(0, |text| dw(text).saturating_add(1).min(pad.width as usize));
    let reserve_right = if toast_text.is_some() { toast_w + 2 } else { 0 };
    let menu_avail = (pad.width as usize).saturating_sub(reserve_right);

    let mut spans: Vec<Span<'_>> = Vec::new();
    let mut used = 0usize;
    let mut hidden = false;
    for (idx, (key, desc, target)) in chips.iter().enumerate() {
        let item_w = dw(key) + dw(desc) + 3;
        let need = item_w + usize::from(idx > 0) * 2;
        if used + need > menu_avail {
            hidden = true;
            break;
        }
        if idx > 0 {
            spans.push(Span::raw("  "));
        }
        let chip_x = pad
            .x
            .saturating_add(u16::try_from(used).unwrap_or(u16::MAX));
        let chip_w = u16::try_from(item_w).unwrap_or(u16::MAX);
        hits.add(Rect::new(chip_x, pad.y, chip_w, 1), *target);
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
        used += need;
    }
    if hidden && used + 2 <= menu_avail {
        spans.push(Span::styled(" …", Style::default().fg(theme.faint)));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), pad);

    if let Some(text) = toast_text {
        let tw = u16::try_from(dw(&text))
            .unwrap_or(pad.width)
            .saturating_add(1)
            .min(pad.width);
        let rect = Rect {
            x: pad.right().saturating_sub(tw),
            y: pad.y,
            width: tw,
            height: pad.height,
        };
        frame.render_widget(Clear, rect);
        frame.render_widget(
            Block::default().style(Style::default().bg(theme.footer_bg)),
            rect,
        );
        frame.render_widget(
            Paragraph::new(Span::styled(
                text,
                Style::default()
                    .fg(theme.accent_alt)
                    .bg(theme.footer_bg)
                    .add_modifier(Modifier::BOLD),
            ))
            .alignment(Alignment::Right),
            rect,
        );
    }
}

/// 命令 / 搜索输入栏（占据底部一行）：`<prompt> <buffer>` + 真实终端光标
pub(crate) fn command_bar(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    prompt: char,
    buffer: &crate::tui::edit::LineEdit,
) {
    let block = Block::default().style(Style::default().bg(theme.footer_bg));
    frame.render_widget(block, area);
    let pad = Rect {
        x: area.x,
        y: area.y,
        width: area.width.saturating_sub(1),
        height: area.height,
    };
    let prompt_w = 3usize; // " : "
    let avail = (pad.width as usize).saturating_sub(prompt_w);
    let (shown, caret) = crate::tui::edit::visible_window(buffer.text(), buffer.cursor(), avail);
    let line = Line::from(vec![
        Span::styled(
            format!(" {prompt} "),
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(shown, Style::default().fg(theme.fg)),
    ]);
    frame.render_widget(Paragraph::new(line), pad);
    // 真实终端光标跟随输入位置：中文输入法候选随之定位，不会把界面顶走
    if avail > 0 && pad.height > 0 {
        let x = area
            .x
            .saturating_add(u16::try_from(prompt_w + caret).unwrap_or(u16::MAX))
            .min(area.right().saturating_sub(1));
        let y = area.y.min(area.bottom().saturating_sub(1));
        frame.set_cursor_position(ratatui::layout::Position::new(x, y));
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

/// 顶部页签栏：数字 + 标题，当前页签高亮；各页签等宽对齐
pub(crate) fn tab_bar(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    active: Tab,
    lang: Lang,
    hits: &mut HitMap,
) {
    let block = Block::default().style(Style::default().bg(theme.header_bg));
    frame.render_widget(block, area);
    let label_w = max_width(Tab::ALL.iter().map(|t| t.label(lang)));
    let items: Vec<String> = Tab::ALL
        .iter()
        .map(|t| format!(" {} {} ", t.number(), pad(t.label(lang), label_w)))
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
    let mut x = pad_area.x;
    if start > 0 {
        spans.push(Span::styled(
            "‹",
            Style::default().fg(theme.dim).add_modifier(Modifier::BOLD),
        ));
        hits.add(
            Rect::new(x, pad_area.y, 1, 1),
            ClickTarget::Action(Action::PrevTab),
        );
        x = x.saturating_add(1);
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
        let width = u16::try_from(widths[index]).unwrap_or(u16::MAX);
        hits.add(
            Rect::new(x, pad_area.y, width, 1),
            ClickTarget::Action(Action::Tab(Tab::ALL[index].number())),
        );
        x = x.saturating_add(width);
        spans.push(Span::styled(item.clone(), style));
        if index + 1 < end {
            spans.push(Span::raw(" "));
            x = x.saturating_add(1);
        }
    }
    if end < items.len() {
        spans.push(Span::styled(
            "›",
            Style::default().fg(theme.dim).add_modifier(Modifier::BOLD),
        ));
        hits.add(
            Rect::new(x, pad_area.y, 1, 1),
            ClickTarget::Action(Action::NextTab),
        );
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

/// 危险操作确认浮层：标题 + 说明 +（可选）输入确认文本 + 可点击按钮
pub(crate) fn confirm_modal(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    dialog: &crate::tui::form::Confirm,
    lang: Lang,
    hits: &mut HitMap,
) {
    let width = area.width.min(56);
    let typed = dialog.expect.is_some();
    let mut lines: Vec<Line<'_>> = Vec::with_capacity(4);
    for seg in dialog.message.split('\n') {
        lines.push(Line::from(Span::styled(
            seg.to_owned(),
            Style::default().fg(theme.fg),
        )));
    }
    if let Some(expect) = &dialog.expect {
        lines.push(Line::from(vec![
            Span::styled(pick(lang, "输入 ", "type "), Style::default().fg(theme.dim)),
            Span::styled(
                expect.clone(),
                Style::default()
                    .fg(theme.accent_alt)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                pick(lang, " 确认：", " to confirm: "),
                Style::default().fg(theme.dim),
            ),
            Span::styled(format!("{}▏", dialog.input), Style::default().fg(theme.fg)),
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

    let block = panel(theme, &dialog.title, true).border_style(Style::default().fg(theme.crashed));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    if inner.height == 0 {
        return;
    }
    let rows = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), rows[0]);

    let confirm_key = if typed { "Enter" } else { "y" };
    let cancel_key = if typed { "Esc" } else { "n" };
    let confirm_label = pick(lang, "确认", "confirm");
    let cancel_label = pick(lang, "取消", "cancel");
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
    hits.add(confirm_rect, ClickTarget::Enter);
    hits.add(cancel_rect, ClickTarget::Escape);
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
        ])),
        rows[1],
    );
}

/// 只读文本信息浮层：标题 + 可滚动正文，居中弹出
#[allow(clippy::too_many_arguments)] // 渲染所需的独立参数多，打包结构体反而更绕
pub(crate) fn info_modal(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    title: &str,
    body: &str,
    scroll: u16,
    lang: Lang,
    hits: &mut HitMap,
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
    hits.add(rows[1], ClickTarget::Escape);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            pick(
                lang,
                " j/k 滚动 · PgUp/PgDn 翻页 · Esc/q 关闭",
                " j/k scroll · PgUp/PgDn page · Esc/q close",
            ),
            Style::default().fg(theme.dim),
        ))),
        rows[1],
    );
}

/// 单步表单模态：一次显示一项（自动聚焦文本 / 左右切选项）+ 可点击按钮，居中弹出
pub(crate) fn form_modal(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    form: &crate::tui::form::Form,
    lang: Lang,
    hits: &mut HitMap,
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
    let block = panel(theme, &title, true);
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    if inner.height == 0 {
        return;
    }
    let rows = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    if rows[0].height > 0 {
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
            frame.render_widget(Paragraph::new(Line::from(vec![label, value])), rows[0]);
        }
        hits.add(rows[0], ClickTarget::Enter);
    }

    let step_label = if form.is_last() {
        pick(lang, "完成", "finish")
    } else {
        pick(lang, "下一步", "next")
    };
    let cancel_label = pick(lang, "取消", "cancel");
    let confirm_chip = " Enter ";
    let cancel_chip = " Esc ";
    let confirm_w = dw(confirm_chip) + 1 + dw(&step_label);
    let cancel_w = dw(cancel_chip) + 1 + dw(&cancel_label);
    let bx = rows[1].x;
    hits.add(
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
    hits.add(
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
                    .fg(theme.bg)
                    .bg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!(" {step_label}"), Style::default().fg(theme.dim)),
            Span::raw("   "),
            Span::styled(
                cancel_chip,
                Style::default()
                    .fg(theme.bg)
                    .bg(theme.crashed)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!(" {cancel_label}"), Style::default().fg(theme.dim)),
        ])),
        rows[1],
    );
}

pub(crate) fn picker_modal(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    picker: &crate::tui::form::Picker,
    lang: Lang,
    hits: &mut HitMap,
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
    let block = panel(theme, &picker.title, true);
    let inner = block.inner(popup);

    let mut lines: Vec<Line<'_>> = Vec::with_capacity(1 + content_rows);
    if picker.loading {
        lines.push(Line::from(Span::styled(
            crate::i18n::text(lang, "加载中…", "loading…"),
            theme.accent_style(),
        )));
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
                crate::i18n::text(lang, "（无匹配）", "(no matches)"),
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
                let line_index = 1 + (i - offset);
                let y = inner
                    .y
                    .saturating_add(u16::try_from(line_index).unwrap_or(u16::MAX));
                if y < inner.bottom() {
                    hits.add(
                        Rect::new(inner.x, y, inner.width, 1),
                        ClickTarget::PickerChoose(i),
                    );
                }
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
    frame.render_widget(Paragraph::new(lines).block(block), popup);
}

/// 列表项上的「加载中」徽标：spinner 字形 + 文案
///
/// 只表达「这台服务器正在忙」，进度 / 步骤交给角落通知面板（见
/// [`notice_panel`]）——列表项不重复画进度条，保持列表整洁，进度细节集中在
/// 屏幕角统一呈现。
pub(crate) fn loading_badge(theme: Theme, glyph: &str, label: &str) -> Span<'static> {
    Span::styled(
        format!("{glyph} {label}"),
        Style::default()
            .fg(theme.starting)
            .add_modifier(Modifier::BOLD),
    )
}

/// 角落通知面板：统一渲染进度条 / 加载态 / 提示 / 状态
///
/// 只画**当前优先**的一条通知（见 [`NoticeBoard::active`]）；外观与位置取自
/// [`NoticeConfig`]：角落（[`Corner`]）、最大宽度、是否画边框 / 面板标题、
/// 是否显示标题 / 详情。
///
/// 三种形态：
/// - 进度任务：spinner + 标题（+ 排队角标 `+N`）+ 进度条 / 脉冲条 + 百分比 + 步骤；
/// - 瞬时消息：级别图标 + 标题 + 详情，短暂停留后自动消失；
/// - 持久状态：级别图标 + 标题 + 详情，常驻直到被替换 / 清除。
///
/// [`NoticeBoard::active`]: crate::tui::notice::NoticeBoard::active
/// [`NoticeConfig`]: crate::tui::notice::NoticeConfig
/// [`Corner`]: crate::tui::notice::Corner
pub(crate) fn notice_panel(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    board: &crate::tui::notice::NoticeBoard,
    lang: Lang,
) {
    use crate::tui::notice::{Level, NoticeKind};

    let Some(notice) = board.active() else {
        return;
    };
    let cfg = board.config();

    let width = area.width.saturating_sub(2).min(cfg.max_width);
    if width < 16 || area.width < 20 {
        return;
    }
    let inner_w = width.saturating_sub(if cfg.border { 4 } else { 0 }) as usize;

    // 图标 + 颜色由形态 / 级别决定
    let (glyph, glyph_color) = match &notice.kind {
        NoticeKind::Progress { .. } => (board.spinner().to_owned(), theme.accent),
        NoticeKind::Message { level, .. } => {
            let (g, c) = match level {
                Level::Info => ("ℹ", theme.stopping),
                Level::Success => ("✓", theme.running),
                Level::Warning => ("▲", theme.starting),
                Level::Error => ("✕", theme.crashed),
            };
            (g.to_owned(), c)
        }
    };

    let mut lines: Vec<Line<'_>> = Vec::with_capacity(2);

    // 标题行：图标 + 标题 +（进度任务的排队角标）
    if cfg.show_title && !notice.title.is_empty() {
        let mut spans = vec![
            Span::styled(
                format!("{glyph} "),
                Style::default()
                    .fg(glyph_color)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                truncate(&notice.title, inner_w.saturating_sub(2)),
                Style::default().fg(theme.fg).add_modifier(Modifier::BOLD),
            ),
        ];
        let queued = board.queued();
        if queued > 0 && notice.is_progress() {
            spans.push(Span::styled(
                format!("  +{queued}"),
                Style::default()
                    .fg(theme.accent_alt)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        lines.push(Line::from(spans));
    }

    // 进度行 / 详情行
    match &notice.kind {
        NoticeKind::Progress { .. } => {
            lines.push(progress_line(
                theme,
                inner_w,
                board.shown_ratio(),
                notice.percent(),
                board.phase(),
            ));
            if cfg.show_detail && !notice.detail.is_empty() {
                lines.push(Line::from(Span::styled(
                    truncate(&notice.detail, inner_w),
                    Style::default().fg(theme.dim),
                )));
            }
        }
        NoticeKind::Message { level, .. } => {
            if cfg.show_detail && !notice.detail.is_empty() {
                lines.push(Line::from(Span::styled(
                    truncate(&notice.detail, inner_w),
                    Style::default().fg(message_color(theme, *level)),
                )));
            }
        }
    }

    // 定高：边框占 2 行，无边框按内容行数
    let content_rows = u16::try_from(lines.len()).unwrap_or(2);
    let height = if cfg.border {
        (content_rows + 2).min(area.height)
    } else {
        content_rows.min(area.height)
    };
    if height == 0 || area.height < height {
        return;
    }
    let rect = place(area, width, height, cfg.corner);
    frame.render_widget(Clear, rect);
    // 先用面板底色铺满整块矩形：窄屏时面板会压在内容 / 状态栏之上，
    // 只画边框与文字的话，未被文字覆盖的 cell 会透出下方的旧内容（如快捷键
    // 色块），出现「文字是提示、背景是别的东西」的残影。铺底即彻底遮挡。
    frame.render_widget(Block::default().style(Style::default().bg(theme.bg)), rect);

    let para = Paragraph::new(lines);
    if cfg.border {
        let title = if cfg.panel_title.is_empty() {
            pick(lang, " 提示 ", " notice ")
        } else {
            cfg.panel_title.clone()
        };
        let block = panel(theme, &title, true);
        frame.render_widget(para.block(block), rect);
    } else {
        frame.render_widget(para, rect);
    }
}

/// 消息级别对应的正文色
fn message_color(theme: Theme, level: crate::tui::notice::Level) -> ratatui::style::Color {
    use crate::tui::notice::Level;
    match level {
        Level::Info => theme.stopping,
        Level::Success => theme.running,
        Level::Warning => theme.starting,
        Level::Error => theme.crashed,
    }
}

/// 按角落计算面板矩形
fn place(area: Rect, width: u16, height: u16, corner: crate::tui::notice::Corner) -> Rect {
    use crate::tui::notice::Corner;
    let x = match corner {
        Corner::BottomRight | Corner::TopRight => area.right().saturating_sub(width + 1),
        Corner::BottomLeft | Corner::TopLeft => area.x + 1,
    };
    let y = match corner {
        Corner::BottomRight | Corner::BottomLeft => area.bottom().saturating_sub(height),
        Corner::TopRight | Corner::TopLeft => area.y,
    };
    Rect::new(x, y, width, height)
}

/// 进度行：定长画进度条 + 百分比，未知总量画脉冲条
///
/// `ratio` 是经过平滑处理的显示比例（`None` 表示不定长 → 脉冲条）；
/// `percent` 是实际完成百分比文案；`phase` 驱动脉冲条动画。
fn progress_line(
    theme: Theme,
    inner_w: usize,
    ratio: Option<f64>,
    percent: Option<u16>,
    phase: u64,
) -> Line<'static> {
    let pct_text = percent.map_or_else(String::new, |p| format!(" {p:>3}%"));
    let bar_w = inner_w.saturating_sub(dw(&pct_text));
    let (before, filled, after) = progress_bar_cells(bar_w, ratio, phase);
    let mut spans = Vec::with_capacity(4);
    // 未走到的轨道用灰色（faint，视觉上像半透明底轨）；走过的部分用主题色
    if !before.is_empty() {
        spans.push(Span::styled(before, Style::default().fg(theme.faint)));
    }
    if !filled.is_empty() {
        spans.push(Span::styled(
            filled,
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ));
    }
    if !after.is_empty() {
        spans.push(Span::styled(after, Style::default().fg(theme.faint)));
    }
    if !pct_text.is_empty() {
        spans.push(Span::styled(pct_text, Style::default().fg(theme.dim)));
    }
    Line::from(spans)
}

/// 计算进度条的三段文本：`(前段轨道, 已填充高亮段, 后段轨道)`
///
/// 定长进度：`("", 已填充, 未填充)`，按 `ratio` 取整填 `━` / 留 `─`；
/// 未知总量：脉冲条，一个高亮块沿轨道来回扫动 `(前段轨道, 高亮块, 后段轨道)`，
/// 位置由动画相位驱动（不再依赖 spinner 字形，避免字形首字节恒定导致不动）。
fn progress_bar_cells(width: usize, ratio: Option<f64>, phase: u64) -> (String, String, String) {
    if width == 0 {
        return (String::new(), String::new(), String::new());
    }
    if let Some(ratio) = ratio {
        let ratio = ratio.clamp(0.0, 1.0);
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss
        )]
        let filled = ((ratio * width as f64).round() as usize).min(width);
        return (
            String::new(),
            "━".repeat(filled),
            "─".repeat(width - filled),
        );
    }
    // 总量未知：高亮线段从左侧进入 → 向右滑动 → 从右侧退出 → 再从左侧出现
    // （跑马灯）。`t` 在 `0..period` 循环，线段起点从 `-block` 滑到 `width`。
    let block = (width / 3).clamp(1, width);
    let period = width + block;
    #[allow(clippy::cast_possible_truncation)]
    let t = (phase.wrapping_mul(PULSE_STEP) % period as u64) as usize;
    if t < block {
        // 从左侧进入：可见长度从 0 递增，贴住左端
        (String::new(), "━".repeat(t), "─".repeat(width - t))
    } else if t < width {
        // 完整线段向右滑动
        let start = t - block;
        (
            "─".repeat(start),
            "━".repeat(block),
            "─".repeat(width - start - block),
        )
    } else {
        // 从右侧退出：可见长度递减，贴住右端
        let visible = period - t;
        let start = width - visible;
        ("─".repeat(start), "━".repeat(visible), String::new())
    }
}

/// 按显示宽度截断字符串，超出时以 `…` 收尾（CJK 按 2 列计）
pub(crate) fn truncate(s: &str, max: usize) -> String {
    if dw(s) <= max {
        return s.to_owned();
    }
    if max == 0 {
        return String::new();
    }
    let budget = max.saturating_sub(1);
    let mut out = String::new();
    let mut used = 0;
    for ch in s.chars() {
        let w = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + w > budget {
            break;
        }
        used += w;
        out.push(ch);
    }
    out.push('…');
    out
}

/// 滚动视口状态：可复用的滚动组件状态
///
/// 供控制台日志、信息浮层、任何长列表复用。语义统一为「距底部的行数」：
/// `0` 表示贴底（跟随最新内容），越大表示往上看越早的行。贴底时新内容到达
/// 自动跟随；用户向上滚动后保持原位，直到滚回底部。
///
/// 只存滚动状态，不认识 `App` 与业务；渲染方通过 [`clamp_rows`] 把它转成
/// 可视窗口起点。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ScrollState {
    /// 距底部的行数（0 = 贴底跟随最新）
    pub(crate) from_bottom: usize,
}

impl ScrollState {
    /// 新建贴底状态
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// 回到最新（贴底）
    pub(crate) fn go_bottom(&mut self) {
        self.from_bottom = 0;
    }

    /// 滚到最顶（保留为极大值，渲染时按内容高度 clamp）
    pub(crate) fn go_top(&mut self) {
        self.from_bottom = usize::MAX / 2;
    }

    /// 向上滚（看更早的行）：`lines` 为步长
    pub(crate) fn scroll_up(&mut self, lines: usize) {
        self.from_bottom = self.from_bottom.saturating_add(lines);
    }

    /// 向下滚（看更近的行）：`lines` 为步长
    pub(crate) fn scroll_down(&mut self, lines: usize) {
        self.from_bottom = self.from_bottom.saturating_sub(lines);
    }
}

/// 把[`ScrollState`]换算成某个 `total` 行内容在 `height` 行视口里的可视窗口
///
/// 返回 `(start, end)` 半开区间，`end` 为窗口末尾（贴底时为 `total`）。
/// `from_bottom` 超出内容时自动 clamp，保证 `start < end <= total`。
pub(crate) fn scroll_window(total: usize, height: usize, state: &ScrollState) -> (usize, usize) {
    if height == 0 {
        return (0, 0);
    }
    // 最多只能滚到「第一行贴着视口底部」的位置
    let max_scroll = total.saturating_sub(height);
    let from_bottom = state.from_bottom.min(max_scroll);
    let end = total.saturating_sub(from_bottom);
    let start = end.saturating_sub(height);
    (start, end)
}

#[cfg(test)]
mod scroll_tests {
    use super::{ScrollState, scroll_window};

    #[test]
    fn at_bottom_shows_latest_window() {
        let state = ScrollState::new();
        // 100 行、视口 10 行、贴底 → 显示 [90, 100)
        assert_eq!(scroll_window(100, 10, &state), (90, 100));
    }

    #[test]
    fn scroll_up_reveals_earlier_rows() {
        let mut state = ScrollState::new();
        state.scroll_up(5);
        assert_eq!(state.from_bottom, 5);
        assert_eq!(scroll_window(100, 10, &state), (85, 95));
    }

    #[test]
    fn scroll_down_returns_toward_bottom_and_clamps() {
        let mut state = ScrollState::new();
        state.scroll_up(20);
        state.scroll_down(8);
        assert_eq!(state.from_bottom, 12);
        // 再往下超过底部：clamp 到 0（贴底）
        state.scroll_down(999);
        assert_eq!(state.from_bottom, 0);
        assert_eq!(scroll_window(100, 10, &state), (90, 100));
    }

    #[test]
    fn to_top_shows_first_rows() {
        let mut state = ScrollState::new();
        state.go_top();
        assert_eq!(scroll_window(100, 10, &state), (0, 10));
    }

    #[test]
    fn short_content_never_scrolls() {
        let mut state = ScrollState::new();
        state.scroll_up(50);
        // 内容不足一屏：仍显示全部
        assert_eq!(scroll_window(3, 10, &state), (0, 3));
    }

    #[test]
    fn window_is_safe_with_zero_height() {
        assert_eq!(scroll_window(10, 0, &ScrollState::new()), (0, 0));
    }

    #[test]
    fn scroll_up_saturates_at_top() {
        let mut state = ScrollState::new();
        state.scroll_up(usize::MAX);
        // 极大值经 window 计算后仍落在合法区间
        let (start, end) = scroll_window(100, 10, &state);
        assert_eq!(start, 0);
        assert!(end <= 100);
    }

    #[test]
    fn determinate_bar_fills_head_and_leaves_track_after() {
        let (before, filled, after) = super::progress_bar_cells(10, Some(0.5), 0);
        assert!(before.is_empty(), "定长条前段为空，填充段在中间");
        assert_eq!(filled.chars().count(), 5, "50% 应填一半");
        assert_eq!(after.chars().count(), 5, "剩余为轨道");
        // 填充段用高亮字符 ━，轨道用 ─
        assert!(filled.chars().all(|c| c == '━'));
        assert!(after.chars().all(|c| c == '─'));
    }

    #[test]
    fn determinate_bar_clamps_extremes() {
        let (_, filled, after) = super::progress_bar_cells(8, Some(1.5), 0);
        assert_eq!(filled.chars().count(), 8);
        assert!(after.is_empty());
        let (_, filled, after) = super::progress_bar_cells(8, Some(-0.5), 0);
        assert!(filled.is_empty());
        assert_eq!(after.chars().count(), 8);
    }

    #[test]
    fn pulse_bar_sweeps_left_to_right_and_wraps() {
        // width=12 → block=4, period=16；每帧前进 2 格
        let at = |p| super::progress_bar_cells(12, None, p);
        // phase 0：刚从左侧外进入，不可见
        assert_eq!(at(0).1.chars().count(), 0);
        // phase 2：t=4，完整线段贴左端
        let (before, filled, after) = at(2);
        assert_eq!(before.chars().count(), 0);
        assert_eq!(filled.chars().count(), 4);
        assert_eq!(after.chars().count(), 8);
        // phase 5：t=10，线段向右滑动（前段轨道变长）
        let (before2, filled2, _) = at(5);
        assert_eq!(before2.chars().count(), 6);
        assert_eq!(filled2.chars().count(), 4);
        // phase 6：t=12，贴右端，开始从右侧退出
        let (before3, filled3, after3) = at(6);
        assert_eq!(after3.chars().count(), 0);
        assert_eq!(filled3.chars().count(), 4);
        assert_eq!(before3.chars().count(), 8);
        // phase 7：t=14，右侧退出中（可见长度 2）
        assert_eq!(at(7).1.chars().count(), 2);
        // phase 8：t=16 取模后回到左外，重新从左侧出现
        assert_eq!(at(8).1.chars().count(), 0);
        // 任意相位总宽度恒为轨道宽
        for p in 0..12 {
            let (b, f, a) = at(p);
            assert_eq!(
                b.chars().count() + f.chars().count() + a.chars().count(),
                12
            );
        }
    }
}
