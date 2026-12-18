use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::super::edit::visible_window;
use super::super::filter::Filter;
use super::super::hit::ClickTarget;
use super::super::render::RenderCtx;
use super::truncate;
use crate::i18n::pick;

pub(crate) fn filter_bar(
    frame: &mut Frame<'_>,
    area: Rect,
    ctx: &mut RenderCtx<'_>,
    filter: &Filter,
    target: ClickTarget,
    placeholder: Option<(&'static str, &'static str)>,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let theme = ctx.theme;
    let lang = ctx.lang;
    let focused = filter.focused();
    let row_bg = theme.header_bg;
    ctx.hits.add(area, target);
    let prompt_style = if focused {
        Style::default()
            .fg(theme.accent)
            .bg(row_bg)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(theme.dim).bg(row_bg)
    };
    let prompt_w = 3usize;
    let avail = (area.width as usize).saturating_sub(prompt_w);
    let mut spans = vec![Span::styled(" / ", prompt_style)];
    if focused {
        let (shown, caret) = visible_window(filter.text(), filter.cursor(), avail);
        spans.push(Span::styled(
            shown,
            Style::default().fg(theme.fg).bg(row_bg),
        ));
        if avail > 0 {
            let x = area
                .x
                .saturating_add(u16::try_from(prompt_w + caret).unwrap_or(u16::MAX))
                .min(area.right().saturating_sub(1));
            frame.set_cursor_position(ratatui::layout::Position::new(x, area.y));
        }
    } else if filter.is_empty() {
        let (zh, en) = placeholder.unwrap_or(("按 / 过滤", "press / to filter"));
        spans.push(Span::styled(
            pick(lang, zh, en),
            Style::default().fg(theme.faint).bg(row_bg),
        ));
    } else {
        spans.push(Span::styled(
            truncate(filter.text(), avail),
            Style::default().fg(theme.fg).bg(row_bg),
        ));
    }
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(Style::default().bg(row_bg)),
        area,
    );
}
