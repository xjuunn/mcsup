//! 滚动视口状态：控制台日志、信息浮层、长列表复用

use std::cell::Cell;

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

/// 列表选择视口状态：保持当前滚动起点，仅在选中项越出视口时滚动
///
/// 与 [`ScrollState`] 的「距底部行数」语义不同，列表以选中项为锚点：
/// 选中项在当前可视窗口内移动时不改变窗口起点，只有越过上 / 下边界才滚动。
/// 内部用 `Cell` 保存偏移，使渲染层保持只读 `App` 的同时能更新视口状态。
#[derive(Debug, Default)]
pub(crate) struct ListScrollState {
    offset: Cell<usize>,
}

impl ListScrollState {
    /// 新建视口状态（从顶部开始）
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// 计算选中项所在的可视窗口 `[start, end)`，并保持窗口起点稳定
    ///
    /// `total` 为可见列表项总数，`selected` 为选中项在其中的下标，`height`
    /// 为列表可视行数。选中项在窗口内时保留原起点；越过上边界时把起点贴到
    /// 选中项，越过下边界时把选中项贴到窗口底部。内容变短或视口变高时自动
    /// 钳制起点。
    pub(crate) fn window(&self, total: usize, selected: usize, height: usize) -> (usize, usize) {
        if total == 0 || height == 0 {
            return (0, 0);
        }
        let selected = selected.min(total - 1);
        let max_offset = total.saturating_sub(height);
        let mut offset = self.offset.get().min(max_offset);
        if selected < offset {
            offset = selected;
        } else if selected >= offset.saturating_add(height) {
            offset = selected + 1 - height;
        }
        offset = offset.min(max_offset);
        self.offset.set(offset);
        (offset, (offset + height).min(total))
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
    use super::{ListScrollState, ScrollState, scroll_window};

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
    fn list_window_scrolls_only_when_selection_crosses_edge() {
        let state = ListScrollState::new();
        // 20 项、5 行视口：向下越过底部才开始滚动
        assert_eq!(state.window(20, 0, 5), (0, 5));
        assert_eq!(state.window(20, 4, 5), (0, 5));
        assert_eq!(state.window(20, 5, 5), (1, 6));
        assert_eq!(state.window(20, 10, 5), (6, 11));

        // 回退选中仍在 [6, 11) 内时，窗口起点保持 6，不跟随向上滚
        assert_eq!(state.window(20, 9, 5), (6, 11));
        assert_eq!(state.window(20, 6, 5), (6, 11));

        // 越过上边界才把起点贴到选中项
        assert_eq!(state.window(20, 5, 5), (5, 10));
    }

    #[test]
    fn list_window_clamps_on_jump_and_resize() {
        let state = ListScrollState::new();
        // 跳到末尾：选中项贴窗口底部
        assert_eq!(state.window(20, 19, 5), (15, 20));
        assert_eq!(state.window(20, 18, 5), (15, 20));

        // 视口变高后起点自动收回合法范围
        assert_eq!(state.window(20, 19, 10), (10, 20));

        // 内容变短后仍保持选中可见
        assert_eq!(state.window(8, 7, 10), (0, 8));

        // 空列表与零高度安全
        assert_eq!(state.window(0, 0, 10), (0, 0));
        assert_eq!(state.window(10, 5, 0), (0, 0));
    }
}
