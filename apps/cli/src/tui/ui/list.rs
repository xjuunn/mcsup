//! 服务器列表面板
//!
//! 按可用宽度自适应列：窄屏只显示「状态点 + 名称」，宽屏才显示版本/变体/在线/
//! 时长等列。选中行整行高亮，状态用彩色圆点。表格不画竖线，靠留白分组。

use std::collections::BTreeSet;

use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Paragraph, Row, Table};

use super::super::model::WorkspaceView;
use super::super::theme::Theme;
use crate::locale::Lang;
use crate::tui::notice::NoticeBoard;
use crate::tui::widgets::status_badge;

/// 渲染列表；`focused` 决定边框是否高亮
#[allow(clippy::too_many_arguments)] // 渲染所需的独立参数多，打包成结构体反而更绕
pub(crate) fn render(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    view: &WorkspaceView,
    selection: &BTreeSet<usize>,
    focused: bool,
    notice: &NoticeBoard,
    lang: Lang,
) {
    let block =
        crate::tui::widgets::panel(theme, crate::i18n::text(lang, "服务器", "servers"), focused);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }

    // 宽度自适应：< 46 列只放状态点 + 名称，避免挤成一团
    let wide = inner.width >= 46;
    let very_wide = inner.width >= 64;

    let mut header_cells = vec![Cell::from("")];
    header_cells.push(Cell::from(Span::styled(
        crate::i18n::text(lang, "名称", "name"),
        Style::default()
            .fg(theme.faint)
            .add_modifier(Modifier::BOLD),
    )));
    if very_wide {
        header_cells.push(Cell::from(Span::styled(
            crate::i18n::text(lang, "版本", "version"),
            Style::default().fg(theme.faint),
        )));
        header_cells.push(Cell::from(Span::styled(
            crate::i18n::text(lang, "变体", "variant"),
            Style::default().fg(theme.faint),
        )));
    }
    if wide {
        header_cells.push(Cell::from(Span::styled(
            crate::i18n::text(lang, "在线", "players"),
            Style::default().fg(theme.faint),
        )));
        header_cells.push(Cell::from(Span::styled(
            crate::i18n::text(lang, "时长", "uptime"),
            Style::default().fg(theme.faint),
        )));
    }
    let header = Row::new(header_cells).height(1);

    let rows: Vec<Row<'_>> = view
        .servers
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let selected = i == view.selected;
            let multi = selection.contains(&i);
            // 该服务器是否有进行中的后台任务：有则状态列显示旋转加载徽标，
            // 具体进度 / 步骤统一在角落看板呈现，列表项不重复画进度条。
            let busy = notice.subject_notice(&s.name);
            let status_cell = if busy.is_some() {
                Cell::from(crate::tui::widgets::loading_badge(
                    theme,
                    notice.spinner(),
                    crate::i18n::text(lang, "安装中", "installing"),
                ))
            } else {
                Cell::from(status_badge(theme, s.status, lang))
            };
            let mut cells = vec![status_cell];
            let (name_text, name_style) = if selected {
                (s.name.clone(), theme.selected())
            } else if multi {
                (
                    format!("▪ {}", s.name),
                    Style::default()
                        .fg(theme.accent_alt)
                        .add_modifier(Modifier::BOLD),
                )
            } else {
                (s.name.clone(), Style::default().fg(theme.fg))
            };
            cells.push(Cell::from(Span::styled(name_text, name_style)));
            let dim = if selected {
                Style::default().fg(theme.bg).bg(theme.accent)
            } else {
                Style::default().fg(theme.dim)
            };
            if very_wide {
                cells.push(Cell::from(Span::styled(s.version.clone(), dim)));
                cells.push(Cell::from(Span::styled(s.variant.clone(), dim)));
            }
            if wide {
                cells.push(Cell::from(Span::styled(s.players.clone(), dim)));
                cells.push(Cell::from(Span::styled(s.uptime.clone(), dim)));
            }
            Row::new(cells).style(if selected {
                Style::default().bg(theme.accent)
            } else {
                Style::default()
            })
        })
        .collect();

    let mut widths = vec![Constraint::Length(9), Constraint::Min(10)];
    if very_wide {
        widths.push(Constraint::Length(8));
        widths.push(Constraint::Length(10));
    }
    if wide {
        widths.push(Constraint::Length(8));
        widths.push(Constraint::Length(8));
    }

    let table = Table::new(rows, widths).header(header).column_spacing(1);
    frame.render_widget(table, inner);
}

/// 空列表时的占位
pub(crate) fn render_empty(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    focused: bool,
    lang: Lang,
) {
    let block =
        crate::tui::widgets::panel(theme, crate::i18n::text(lang, "服务器", "servers"), focused);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            crate::i18n::text(lang, "暂无服务器", "no servers"),
            Style::default().fg(theme.dim),
        )))
        .centered(),
        inner,
    );
}
