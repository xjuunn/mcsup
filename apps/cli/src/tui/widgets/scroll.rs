//! 滚动视口状态：控制台日志、信息浮层、长列表复用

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
}
