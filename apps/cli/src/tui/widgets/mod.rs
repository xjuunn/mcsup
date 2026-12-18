//! 可复用组件：标题栏、页签、菜单栏、面板、浮层、通知看板与滚动组件
//!
//! 按职责拆分为子模块，统一在此重导出；组件只吃 [`RenderCtx`] 与数据，不认识
//! `App`。新页面拼这些积木即可保持一致观感；改一处样式，全应用统一。

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

mod chrome;
mod filter;
mod notice;
mod overlay;
mod scroll;

pub(crate) use chrome::*;
pub(crate) use filter::*;
pub(crate) use notice::*;
pub(crate) use overlay::*;
pub(crate) use scroll::*;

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
