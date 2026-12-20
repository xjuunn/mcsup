//! 服务器列表面板
//!
//! 按内容显示宽度自适应列：每列宽度取表头与单元格的最大显示宽度（CJK 按 2 列），
//! 空间不足时按优先级隐藏次要列，超长文本以 `…` 截断。选中行整行高亮，状态用
//! 彩色圆点。表格不画竖线，靠留白分组。

use std::borrow::Cow;
use std::collections::BTreeSet;

use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Paragraph, Row, Table};

use super::super::model::WorkspaceView;
use super::super::theme::Theme;
use crate::locale::Lang;
use crate::tui::hit::{ClickTarget, row_rect};
use crate::tui::notice::NoticeBoard;
use crate::tui::render::RenderCtx;
use crate::tui::widgets::{
    self, ListScrollState, dw, loading_badge, status_badge, status_label, truncate,
};

/// 服务器列表的列
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Column {
    Status,
    Name,
    Version,
    Variant,
    Players,
    Uptime,
}

impl Column {
    /// 全部列的展示顺序
    const ALL: [Self; 6] = [
        Self::Status,
        Self::Name,
        Self::Version,
        Self::Variant,
        Self::Players,
        Self::Uptime,
    ];

    /// 空间不足时优先保留的次要列顺序（状态 / 名称始终保留）
    const OPTIONAL_PRIORITY: [Self; 4] =
        [Self::Players, Self::Uptime, Self::Version, Self::Variant];

    /// 表头文案；状态列不显示表头
    fn header(self, lang: Lang) -> &'static str {
        match self {
            Self::Status => "",
            Self::Name => crate::i18n::text(lang, "名称", "name"),
            Self::Version => crate::i18n::text(lang, "版本", "version"),
            Self::Variant => crate::i18n::text(lang, "变体", "variant"),
            Self::Players => crate::i18n::text(lang, "在线", "players"),
            Self::Uptime => crate::i18n::text(lang, "时长", "uptime"),
        }
    }
}

/// 各列按内容计算出的自然宽度
#[derive(Debug, Clone, Copy, Default)]
struct NaturalWidths {
    status: usize,
    name: usize,
    version: usize,
    variant: usize,
    players: usize,
    uptime: usize,
}

impl NaturalWidths {
    fn get(self, col: Column) -> usize {
        match col {
            Column::Status => self.status,
            Column::Name => self.name,
            Column::Version => self.version,
            Column::Variant => self.variant,
            Column::Players => self.players,
            Column::Uptime => self.uptime,
        }
    }
}

/// 列宽分配结果
struct ColumnLayout {
    /// 实际显示的列（按展示顺序）
    columns: Vec<Column>,
    /// 各列最终宽度
    widths: Vec<usize>,
}

impl ColumnLayout {
    #[cfg(test)]
    fn width_of(&self, col: Column) -> usize {
        self.columns
            .iter()
            .position(|&c| c == col)
            .map_or(0, |i| self.widths[i])
    }
}

/// 名称列前缀：收藏星标与多选标记
fn name_marker(favorite: bool, multi: bool) -> &'static str {
    match (favorite, multi) {
        (true, true) => "★▪ ",
        (true, false) => "★ ",
        (false, true) => "▪ ",
        (false, false) => "",
    }
}

/// 计算所有列的自然宽度：单次遍历行数据，取表头与每列文本的最大显示宽度
#[allow(clippy::too_many_arguments)]
fn natural_widths(
    view: &WorkspaceView,
    indices: &[usize],
    favorites: &BTreeSet<String>,
    selection: &BTreeSet<usize>,
    busy: &[bool],
    spinner_width: usize,
    loading_label: &str,
    lang: Lang,
) -> NaturalWidths {
    let mut widths = NaturalWidths {
        status: 0,
        name: dw(Column::Name.header(lang)),
        version: dw(Column::Version.header(lang)),
        variant: dw(Column::Variant.header(lang)),
        players: dw(Column::Players.header(lang)),
        uptime: dw(Column::Uptime.header(lang)),
    };
    let loading_width = spinner_width + 1 + dw(loading_label);
    for &i in indices {
        let Some(server) = view.servers.get(i) else {
            continue;
        };
        let status_width = if busy.get(i).copied().unwrap_or(false) {
            loading_width
        } else {
            dw(server.status.dot()) + 1 + dw(status_label(server.status, lang))
        };
        widths.status = widths.status.max(status_width);

        let marker = name_marker(favorites.contains(&server.name), selection.contains(&i));
        let name_width = dw(marker) + dw(&server.name);
        widths.name = widths.name.max(name_width);
        widths.version = widths.version.max(dw(&server.version));
        widths.variant = widths.variant.max(dw(&server.variant));
        widths.players = widths.players.max(dw(&server.players));
        widths.uptime = widths.uptime.max(dw(&server.uptime));
    }
    widths
}

/// 按可用宽度选择可见列并分配列宽
///
/// 状态 / 名称必显；次要列按优先级依次尝试加入，放不下则隐藏。名称列优先
/// 保留最小可读宽度，剩余空间不足时截断并以省略号收尾。
fn layout_columns(
    inner_width: usize,
    natural: NaturalWidths,
    lang: Lang,
    compact: bool,
) -> ColumnLayout {
    let header_name = dw(Column::Name.header(lang));
    let min_name = natural.name.min(header_name.max(8).min(inner_width));
    let status_width = natural.status.min(inner_width.saturating_sub(min_name + 1));
    let mut used = status_width + 1 + min_name;
    let mut selected = vec![Column::Status, Column::Name];

    if !compact {
        for col in Column::OPTIONAL_PRIORITY {
            let width = natural.get(col);
            if width == 0 {
                continue;
            }
            if used + 1 + width <= inner_width {
                used += 1 + width;
                selected.push(col);
            }
        }
    }
    // 按展示顺序排列可见列
    selected.sort_by_key(|col| Column::ALL.iter().position(|c| c == col));

    let spacing = selected.len().saturating_sub(1);
    let optional_width: usize = selected
        .iter()
        .filter(|col| !matches!(col, Column::Status | Column::Name))
        .map(|col| natural.get(*col))
        .sum();
    let name_avail = inner_width.saturating_sub(status_width + optional_width + spacing);
    let name_width = natural.name.min(name_avail);

    let widths = selected
        .iter()
        .map(|col| match col {
            Column::Status => status_width,
            Column::Name => name_width,
            other => natural.get(*other),
        })
        .collect();
    ColumnLayout {
        columns: selected,
        widths,
    }
}

/// 超宽文本截断为省略号；未超宽时零拷贝复用
fn fit(text: &str, width: usize) -> Cow<'_, str> {
    if dw(text) <= width {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(truncate(text, width))
    }
}

/// 已拥有文本的截断版本：未超宽直接移动，避免额外分配
fn fit_owned(text: String, width: usize) -> String {
    if dw(&text) <= width {
        text
    } else {
        truncate(&text, width)
    }
}

/// 构建表头行
fn header_row(
    layout: &ColumnLayout,
    needs_truncate: &[bool],
    theme: Theme,
    lang: Lang,
) -> Row<'static> {
    let cells: Vec<Cell<'static>> = layout
        .columns
        .iter()
        .zip(&layout.widths)
        .zip(needs_truncate)
        .map(|((col, &width), &truncate)| {
            let label = col.header(lang);
            if label.is_empty() {
                Cell::from("")
            } else {
                let text = if truncate {
                    Cow::Owned(fit(label, width).into_owned())
                } else {
                    Cow::Borrowed(label)
                };
                Cell::from(Span::styled(
                    text,
                    Style::default()
                        .fg(theme.faint)
                        .add_modifier(Modifier::BOLD),
                ))
            }
        })
        .collect();
    Row::new(cells).height(1)
}

/// 构建状态单元格：放得下时直接用徽标，放不下时截断并保持原配色
#[allow(clippy::too_many_arguments)]
fn status_cell(
    theme: Theme,
    status: crate::tui::theme::StatusKind,
    is_busy: bool,
    spinner: &str,
    loading_label: &str,
    width: usize,
    needs_truncate: bool,
    lang: Lang,
) -> Cell<'static> {
    let span = if is_busy {
        let full_width = dw(spinner) + 1 + dw(loading_label);
        if !needs_truncate || full_width <= width {
            loading_badge(theme, spinner, loading_label)
        } else {
            let text = format!("{spinner} {loading_label}");
            Span::styled(
                fit_owned(text, width),
                Style::default()
                    .fg(theme.starting)
                    .add_modifier(Modifier::BOLD),
            )
        }
    } else {
        let full_width = dw(status.dot()) + 1 + dw(status_label(status, lang));
        if !needs_truncate || full_width <= width {
            status_badge(theme, status, lang)
        } else {
            let text = format!("{} {}", status.dot(), status_label(status, lang));
            Span::styled(
                fit_owned(text, width),
                Style::default()
                    .fg(theme.status(status))
                    .add_modifier(Modifier::BOLD),
            )
        }
    };
    Cell::from(span)
}

/// 构建一台服务器的一行单元格
#[allow(clippy::too_many_arguments, clippy::fn_params_excessive_bools)] // 行渲染所需的独立参数多，打包结构体反而更绕
fn server_row<'a>(
    layout: &ColumnLayout,
    needs_truncate: &[bool],
    server: &'a super::super::model::ServerView,
    selected: bool,
    multi: bool,
    favorite: bool,
    is_busy: bool,
    theme: Theme,
    spinner: &str,
    loading_label: &str,
    lang: Lang,
) -> Row<'a> {
    let dim = if selected {
        Style::default().fg(theme.bg).bg(theme.accent)
    } else {
        Style::default().fg(theme.dim)
    };
    let mut cells = Vec::with_capacity(layout.columns.len());
    for ((&col, &width), &truncate) in layout
        .columns
        .iter()
        .zip(&layout.widths)
        .zip(needs_truncate)
    {
        let cell = match col {
            Column::Status => status_cell(
                theme,
                server.status,
                is_busy,
                spinner,
                loading_label,
                width,
                truncate,
                lang,
            ),
            Column::Name => {
                let marked = format!("{}{}", name_marker(favorite, multi), server.name);
                let text = if truncate {
                    fit_owned(marked, width)
                } else {
                    marked
                };
                let style = if selected {
                    theme.selected()
                } else if multi {
                    Style::default()
                        .fg(theme.accent_alt)
                        .add_modifier(Modifier::BOLD)
                } else if favorite {
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.fg)
                };
                Cell::from(Span::styled(text, style))
            }
            Column::Version => {
                let text = if truncate {
                    Cow::Owned(fit(&server.version, width).into_owned())
                } else {
                    Cow::Borrowed(server.version.as_str())
                };
                Cell::from(Span::styled(text, dim))
            }
            Column::Variant => {
                let text = if truncate {
                    Cow::Owned(fit(&server.variant, width).into_owned())
                } else {
                    Cow::Borrowed(server.variant.as_str())
                };
                Cell::from(Span::styled(text, dim))
            }
            Column::Players => {
                let text = if truncate {
                    Cow::Owned(fit(&server.players, width).into_owned())
                } else {
                    Cow::Borrowed(server.players.as_str())
                };
                Cell::from(Span::styled(text, dim))
            }
            Column::Uptime => {
                let text = if truncate {
                    Cow::Owned(fit(&server.uptime, width).into_owned())
                } else {
                    Cow::Borrowed(server.uptime.as_str())
                };
                Cell::from(Span::styled(text, dim))
            }
        };
        cells.push(cell);
    }
    Row::new(cells).style(if selected {
        Style::default().bg(theme.accent)
    } else {
        Style::default()
    })
}

/// 渲染列表；`focused` 决定边框是否高亮
#[allow(clippy::too_many_arguments)] // 渲染所需的独立参数多，打包成结构体反而更绕
pub(crate) fn render(
    frame: &mut Frame<'_>,
    area: Rect,
    ctx: &mut RenderCtx<'_>,
    view: &WorkspaceView,
    indices: &[usize],
    scroll: &ListScrollState,
    favorites: &BTreeSet<String>,
    selection: &BTreeSet<usize>,
    compact: bool,
    focused: bool,
    title: &str,
    notice: &NoticeBoard,
) {
    let block = widgets::panel(ctx.theme, title, focused);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }

    let spinner = notice.spinner();
    let loading_label = crate::i18n::text(ctx.lang, "安装中", "installing");
    let busy: Vec<bool> = view
        .servers
        .iter()
        .map(|s| notice.subject_notice(&s.name).is_some())
        .collect();
    let natural = natural_widths(
        view,
        indices,
        favorites,
        selection,
        &busy,
        dw(spinner),
        loading_label,
        ctx.lang,
    );
    let layout = layout_columns(inner.width as usize, natural, ctx.lang, compact);

    let needs_truncate: Vec<bool> = layout
        .columns
        .iter()
        .zip(&layout.widths)
        .map(|(&col, &width)| width < natural.get(col))
        .collect();
    let header = header_row(&layout, &needs_truncate, ctx.theme, ctx.lang);
    let visible_h = usize::from(inner.height.saturating_sub(1));
    let selected_pos = indices
        .iter()
        .position(|&i| i == view.selected)
        .unwrap_or(0);
    let (offset, end) = scroll.window(indices.len(), selected_pos, visible_h);
    let visible = &indices[offset..end];
    let rows: Vec<Row<'_>> = visible
        .iter()
        .filter_map(|&i| view.servers.get(i).map(|s| (i, s)))
        .map(|(i, s)| {
            server_row(
                &layout,
                &needs_truncate,
                s,
                i == view.selected,
                selection.contains(&i),
                favorites.contains(&s.name),
                busy.get(i).copied().unwrap_or(false),
                ctx.theme,
                spinner,
                loading_label,
                ctx.lang,
            )
        })
        .collect();
    let widths: Vec<Constraint> = layout
        .widths
        .iter()
        .map(|&w| Constraint::Length(u16::try_from(w).unwrap_or(u16::MAX)))
        .collect();
    let table = Table::new(rows, widths).header(header).column_spacing(1);
    frame.render_widget(table, inner);
    // 行命中区：表头占第一行，之后每行一项；只登记可见行并映射回真实下标
    for (row, &server_idx) in visible.iter().enumerate() {
        let Some(rect) = row_rect(inner, row, 1) else {
            break;
        };
        ctx.hits.add(rect, ClickTarget::SelectServer(server_idx));
    }
}

/// 空列表时的占位
pub(crate) fn render_empty(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    focused: bool,
    lang: Lang,
) {
    let block = widgets::panel(theme, crate::i18n::text(lang, "服务器", "servers"), focused);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::model::{ServerView, WorkspaceView};
    use crate::tui::theme::StatusKind;

    fn view(names: &[&str]) -> WorkspaceView {
        WorkspaceView {
            name: "main".to_owned(),
            servers: names
                .iter()
                .map(|name| ServerView {
                    name: (*name).to_owned(),
                    status: StatusKind::Running,
                    version: "1.20.1".to_owned(),
                    variant: "fabric".to_owned(),
                    uptime: "3h 12m".to_owned(),
                    memory: String::new(),
                    players: "3 / 20".to_owned(),
                    origin: "local".to_owned(),
                    path: format!("/srv/mcsup/servers/{name}"),
                })
                .collect(),
            selected: 0,
        }
    }

    fn natural(view: &WorkspaceView) -> NaturalWidths {
        let indices: Vec<usize> = (0..view.servers.len()).collect();
        natural_widths(
            view,
            &indices,
            &BTreeSet::new(),
            &BTreeSet::new(),
            &[false; 8],
            1,
            "安装中",
            Lang::Zh,
        )
    }

    #[test]
    fn natural_width_uses_longest_name_not_remaining_space() {
        let widths = natural(&view(&["survival", "creative"]));
        assert_eq!(widths.name, "survival".len());
        assert_eq!(widths.version, "1.20.1".len());
    }

    #[test]
    fn layout_keeps_compact_name_and_fits_more_columns() {
        let view = view(&["survival", "creative"]);
        let layout = layout_columns(70, natural(&view), Lang::Zh, false);
        assert_eq!(layout.width_of(Column::Name), "survival".len());
        assert!(layout.columns.contains(&Column::Players));
        assert!(layout.columns.contains(&Column::Uptime));
        assert!(layout.columns.contains(&Column::Version));
        assert!(layout.columns.contains(&Column::Variant));
    }

    #[test]
    fn compact_layout_keeps_only_status_and_name() {
        let view = WorkspaceView::sample();
        let layout = layout_columns(70, natural(&view), Lang::Zh, true);
        assert_eq!(layout.columns, vec![Column::Status, Column::Name]);
    }

    #[test]
    fn layout_hides_columns_that_do_not_fit_and_truncates_long_name() {
        let long_name = "a-very-long-server-name-that-does-not-fit";
        let view = view(&[long_name]);
        let layout = layout_columns(30, natural(&view), Lang::Zh, false);
        assert!(layout.width_of(Column::Name) < dw(long_name));
        assert!(!layout.columns.contains(&Column::Variant));
        assert!(!layout.columns.contains(&Column::Version));
        assert!(fit(long_name, layout.width_of(Column::Name)).ends_with('…'));
    }

    #[test]
    fn fit_keeps_short_text_and_truncates_wide_cjk() {
        assert_eq!(fit("abc", 3), "abc");
        assert_eq!(fit("abcdef", 4), "abc…");
        assert_eq!(fit("服务器名字", 5), "服务…");
    }
}
