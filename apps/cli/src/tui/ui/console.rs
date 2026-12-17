//! 控制台面板：日志流 + 命令输入框
//!
//! 上部滚动日志（自动贴底，滚轮/上下键查看更早），底部一行输入框。日志按级别
//! 着色；输入框聚焦时高亮边框并显示光标。当前是浏览态还是输入态由 `App` 给出。

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};

use super::super::edit::LineEdit;
use super::super::model::{ConsoleLine, LogLevel};
use super::super::theme::Theme;
use crate::locale::Lang;
use crate::tui::hit::ClickTarget;
use crate::tui::render::RenderCtx;

/// 渲染控制台；`input_active` 决定输入框是否聚焦
#[allow(clippy::too_many_arguments)] // 渲染所需的独立参数多，打包成结构体反而更绕
pub(crate) fn render(
    frame: &mut Frame<'_>,
    area: Rect,
    ctx: &mut RenderCtx<'_>,
    title: &str,
    lines: &[ConsoleLine],
    scroll: &crate::tui::widgets::ScrollState,
    input: &LineEdit,
    input_active: bool,
    focused: bool,
) {
    let block = crate::tui::widgets::panel(ctx.theme, title, focused);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }

    // 底部留输入框（边框 + 内容两行），中间留给日志
    let input_height = if inner.height >= 3 { 2 } else { 1 };
    let chunks =
        Layout::vertical([Constraint::Min(0), Constraint::Length(input_height)]).split(inner);
    let log_area = chunks[0];
    let input_area = chunks[1];

    render_logs(frame, log_area, ctx.theme, lines, scroll);
    render_input(frame, input_area, ctx.theme, input, input_active, ctx.lang);
    ctx.hits.add(
        input_area,
        ClickTarget::Action(crate::tui::keys::Action::FocusInput),
    );
}

fn render_logs(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    lines: &[ConsoleLine],
    scroll: &crate::tui::widgets::ScrollState,
) {
    let height = area.height as usize;
    let total = lines.len();
    // 复用统一滚动组件换算可视窗口：贴底跟随最新，向上滚动查看更早的行
    let (start, end) = crate::tui::widgets::scroll_window(total, height, scroll);
    let window = &lines[start..end];

    let rendered: Vec<Line<'_>> = window
        .iter()
        .map(|l| {
            let color = match l.level {
                LogLevel::Error => theme.crashed,
                LogLevel::Warn => theme.starting,
                LogLevel::Info => theme.fg,
                LogLevel::Other => theme.dim,
            };
            // 直接借用日志文本，避免每帧为可见行复制字符串
            if l.time.is_empty() {
                Line::from(Span::styled(l.text.as_str(), Style::default().fg(color)))
            } else {
                Line::from(vec![
                    Span::styled(format!("{} ", l.time), Style::default().fg(theme.faint)),
                    Span::styled(l.text.as_str(), Style::default().fg(color)),
                ])
            }
        })
        .collect();

    let para = Paragraph::new(rendered);
    frame.render_widget(para, area);
}

fn render_input(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    input: &LineEdit,
    active: bool,
    lang: Lang,
) {
    let (prompt_color, text_style, border_style) = if active {
        (
            theme.accent,
            Style::default().fg(theme.fg),
            Style::default().fg(theme.accent),
        )
    } else {
        (
            theme.dim,
            Style::default().fg(theme.dim),
            Style::default().fg(theme.border),
        )
    };

    // 有上边框时正文行在边框下一行
    let text_row_y = if area.height >= 2 { area.y + 1 } else { area.y };
    let has_text_row = text_row_y < area.bottom();
    let prompt_w = 3usize; // " › "
    let avail = (area.width as usize).saturating_sub(prompt_w);

    let mut spans = vec![Span::styled(
        " › ",
        Style::default()
            .fg(prompt_color)
            .add_modifier(Modifier::BOLD),
    )];
    if input.is_empty() && !active {
        spans.push(Span::styled(
            crate::i18n::text(lang, "按 Enter 输入命令…", "press Enter to type a command…"),
            Style::default().fg(theme.faint),
        ));
    } else {
        let (shown, caret) = crate::tui::edit::visible_window(input.text(), input.cursor(), avail);
        spans.push(Span::styled(shown, text_style));
        // 把真实终端光标放到输入位置：中文输入法候选跟随光标，且不会因光标
        // 停在屏幕角落而把整屏顶上去（导致只有变化区域重绘的错乱）。
        if active && has_text_row && avail > 0 {
            let x = area
                .x
                .saturating_add(u16::try_from(prompt_w + caret).unwrap_or(u16::MAX))
                .min(area.right().saturating_sub(1));
            let y = text_row_y.min(area.bottom().saturating_sub(1));
            frame.set_cursor_position(ratatui::layout::Position::new(x, y));
        }
    }

    let para = Paragraph::new(Line::from(spans));
    if area.height >= 2 {
        let block = Block::default()
            .borders(Borders::TOP)
            .border_style(border_style);
        frame.render_widget(para.block(block), area);
    } else {
        frame.render_widget(para, area);
    }
}
