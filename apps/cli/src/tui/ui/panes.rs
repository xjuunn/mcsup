//! 响应式双栏布局组件：宽屏并排显示主/详情，窄屏只显示当前聚焦的一栏
//!
//! 供任何「列表 + 详情/控制台」页面复用，口径统一：窄屏不上下堆叠两个面板，
//! 而是只展示当前聚焦的那一个，聚焦切换由页面的焦点状态驱动。

use ratatui::layout::{Constraint, Layout, Rect};

/// 宽屏并排显示的最小终端宽度（列）
///
/// 所有使用响应式布局的页面统一以此阈值为准，不再由各页面各自传入宽窄判定；
/// 低于该宽度时只显示当前聚焦的一栏并占满整块区域。宽屏阈值从 80 提高到
/// 120，避免中等宽度下列表栏过窄导致两栏都难以阅读。
pub(crate) const WIDE_MIN_WIDTH: u16 = 120;

/// 当前聚焦的栏位
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PaneFocus {
    /// 主栏（列表）
    Primary,
    /// 详情栏（控制台 / 详情）
    Detail,
}

/// 分栏结果：窄屏只返回一个区域，宽屏两个都返回
pub(crate) struct PaneAreas {
    /// 主栏区域
    pub(crate) primary: Option<Rect>,
    /// 详情栏区域
    pub(crate) detail: Option<Rect>,
}

/// 按宽度与焦点分配主/详情区域
///
/// - 宽屏（宽度 >= [`WIDE_MIN_WIDTH`]）：按百分比左右并排，两个区域都显示；
/// - 窄屏：只显示当前聚焦的一栏并占满整块区域。
#[must_use]
pub(crate) fn responsive_split(
    area: Rect,
    focus: PaneFocus,
    primary_pct: u16,
    detail_pct: u16,
) -> PaneAreas {
    if area.width >= WIDE_MIN_WIDTH {
        let cols = Layout::horizontal([
            Constraint::Percentage(primary_pct),
            Constraint::Percentage(detail_pct),
        ])
        .split(area);
        PaneAreas {
            primary: Some(cols[0]),
            detail: Some(cols[1]),
        }
    } else {
        match focus {
            PaneFocus::Primary => PaneAreas {
                primary: Some(area),
                detail: None,
            },
            PaneFocus::Detail => PaneAreas {
                primary: None,
                detail: Some(area),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_breakpoint_is_shared_for_all_pages() {
        let narrow = Rect::new(0, 0, WIDE_MIN_WIDTH - 1, 20);
        let narrow_split = responsive_split(narrow, PaneFocus::Primary, 38, 62);
        assert!(narrow_split.primary.is_some());
        assert!(narrow_split.detail.is_none());

        let wide = Rect::new(0, 0, WIDE_MIN_WIDTH, 20);
        let wide_split = responsive_split(wide, PaneFocus::Primary, 38, 62);
        assert!(wide_split.primary.is_some());
        assert!(wide_split.detail.is_some());
    }

    #[test]
    fn narrow_detail_takes_the_whole_area() {
        let area = Rect::new(0, 0, WIDE_MIN_WIDTH - 1, 20);
        let split = responsive_split(area, PaneFocus::Detail, 38, 62);
        assert!(split.primary.is_none());
        assert_eq!(split.detail, Some(area));
    }
}
