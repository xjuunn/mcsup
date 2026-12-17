//! 通知看板组件：加载徽标、进度 / 状态 / 提示面板与进度条计算

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph};

use super::super::hit::ClickTarget;
use super::super::render::RenderCtx;
use super::super::theme::Theme;
use super::{dw, panel, truncate};
use crate::i18n::pick;

/// 脉冲条每帧前进的格数：与 50ms 渲染节拍配合约 1.3s 一轮，观感更快更顺
const PULSE_STEP: u64 = 2;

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
    ctx: &mut RenderCtx<'_>,
    board: &crate::tui::notice::NoticeBoard,
) {
    use crate::tui::notice::{Level, NoticeKind};

    let Some(notice) = board.active() else {
        return;
    };
    let theme = ctx.theme;
    let lang = ctx.lang;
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
    ctx.hits.add(rect, ClickTarget::DismissNotice);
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

#[cfg(test)]
mod tests {
    use super::progress_bar_cells;

    #[test]
    fn determinate_bar_fills_head_and_leaves_track_after() {
        let (before, filled, after) = progress_bar_cells(10, Some(0.5), 0);
        assert!(before.is_empty(), "定长条前段为空，填充段在中间");
        assert_eq!(filled.chars().count(), 5, "50% 应填一半");
        assert_eq!(after.chars().count(), 5, "剩余为轨道");
        // 填充段用高亮字符 ━，轨道用 ─
        assert!(filled.chars().all(|c| c == '━'));
        assert!(after.chars().all(|c| c == '─'));
    }

    #[test]
    fn determinate_bar_clamps_extremes() {
        let (_, filled, after) = progress_bar_cells(8, Some(1.5), 0);
        assert_eq!(filled.chars().count(), 8);
        assert!(after.is_empty());
        let (_, filled, after) = progress_bar_cells(8, Some(-0.5), 0);
        assert!(filled.is_empty());
        assert_eq!(after.chars().count(), 8);
    }

    #[test]
    fn pulse_bar_sweeps_left_to_right_and_wraps() {
        // width=12 → block=4, period=16；每帧前进 2 格
        let at = |p| progress_bar_cells(12, None, p);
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
