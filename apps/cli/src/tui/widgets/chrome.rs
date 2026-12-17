//! 页面框架组件：标题栏、页签栏、菜单栏、输入栏、面板与状态徽标

use ratatui::Frame;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph};

use super::super::hit::ClickTarget;
use super::super::keys::{Action, Mode};
use super::super::menu::MenuItem;
use super::super::render::RenderCtx;
use super::super::theme::{StatusKind, Theme};
use super::{dw, max_width, pad, truncate};
use crate::i18n::pick;
use crate::locale::Lang;
use crate::tui::tab::Tab;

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
    ctx: &mut RenderCtx<'_>,
    mode: Mode,
    items: &[MenuItem],
    open: bool,
    toast: Option<&str>,
) {
    let block = Block::default().style(Style::default().bg(ctx.theme.footer_bg));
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
                crate::i18n::text(ctx.lang, "发送", "send").to_owned(),
                ClickTarget::Enter,
            ),
            (
                "Esc".to_owned(),
                crate::i18n::text(ctx.lang, "返回", "back").to_owned(),
                ClickTarget::Escape,
            ),
        ]
    } else if open {
        items
            .iter()
            .map(|item| {
                (
                    item.key.label(),
                    item.desc.get(ctx.lang).to_owned(),
                    ClickTarget::MenuAction(item.action),
                )
            })
            .collect()
    } else {
        vec![(
            "Space".to_owned(),
            crate::i18n::text(ctx.lang, "菜单", "menu").to_owned(),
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
        ctx.hits.add(Rect::new(chip_x, pad.y, chip_w, 1), *target);
        spans.push(Span::styled(
            format!(" {key} "),
            Style::default()
                .fg(ctx.theme.bg)
                .bg(ctx.theme.accent)
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(
            format!(" {desc}"),
            Style::default().fg(ctx.theme.dim),
        ));
        used += need;
    }
    if hidden && used + 2 <= menu_avail {
        spans.push(Span::styled(" …", Style::default().fg(ctx.theme.faint)));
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
            Block::default().style(Style::default().bg(ctx.theme.footer_bg)),
            rect,
        );
        frame.render_widget(
            Paragraph::new(Span::styled(
                text,
                Style::default()
                    .fg(ctx.theme.accent_alt)
                    .bg(ctx.theme.footer_bg)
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

/// 顶部页签栏：数字 + 标题，当前页签高亮；各页签等宽对齐
pub(crate) fn tab_bar(frame: &mut Frame<'_>, area: Rect, ctx: &mut RenderCtx<'_>, active: Tab) {
    let block = Block::default().style(Style::default().bg(ctx.theme.header_bg));
    frame.render_widget(block, area);
    let label_w = max_width(Tab::ALL.iter().map(|t| t.label(ctx.lang)));
    let items: Vec<String> = Tab::ALL
        .iter()
        .map(|t| format!(" {} {} ", t.number(), pad(t.label(ctx.lang), label_w)))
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
            Style::default()
                .fg(ctx.theme.dim)
                .add_modifier(Modifier::BOLD),
        ));
        ctx.hits.add(
            Rect::new(x, pad_area.y, 1, 1),
            ClickTarget::Action(Action::PrevTab),
        );
        x = x.saturating_add(1);
    }
    for (index, item) in items.iter().enumerate().take(end).skip(start) {
        let selected = index == active_idx;
        let style = if selected {
            Style::default()
                .fg(ctx.theme.bg)
                .bg(ctx.theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(ctx.theme.dim)
        };
        let width = u16::try_from(widths[index]).unwrap_or(u16::MAX);
        ctx.hits.add(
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
            Style::default()
                .fg(ctx.theme.dim)
                .add_modifier(Modifier::BOLD),
        ));
        ctx.hits.add(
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
