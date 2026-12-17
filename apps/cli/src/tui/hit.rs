//! 鼠标点击命中区：绘制时登记区域，事件层按坐标查表分发
//!
//! 布局与命中区域在同一处产生（绘制函数用实际 `Rect` 登记），坐标不会与渲染
//! 漂移。组件只登记「点到了什么」（[`ClickTarget`]），业务判定仍由 `App`
//! 转成语义动作或既有状态迁移。

use ratatui::layout::Rect;

use super::keys::Action;

/// 一次点击对应的语义目标
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClickTarget {
    /// 直接执行一个语义动作（页签、面板聚焦等）
    Action(Action),
    /// 点击当前页 Space 菜单中的一项
    MenuAction(Action),
    /// 打开当前页的 Space 菜单
    OpenMenu,
    /// 选中服务器列表的一行
    SelectServer(usize),
    /// 选中非 Servers 页的一行
    SelectRow(usize),
    /// 选择器弹窗中点击某一项（下标为过滤后的列表下标）
    PickerChoose(usize),
    /// 等价于按 Enter（弹窗确认 / 表单下一步）
    Enter,
    /// 等价于按 Esc（取消 / 关闭）
    Escape,
}

/// 一条命中区域
#[derive(Debug, Clone, Copy)]
struct HitRegion {
    rect: Rect,
    target: ClickTarget,
}

/// 一帧内的可点击区域表
///
/// 后登记的区域优先命中（模态、浮层、行项可覆盖底层面板）。
#[derive(Debug, Default)]
pub(crate) struct HitMap {
    regions: Vec<HitRegion>,
}

impl HitMap {
    /// 新建空表
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// 清空本帧区域（每帧绘制前调用）
    pub(crate) fn clear(&mut self) {
        self.regions.clear();
    }

    /// 登记一个可点击矩形；空矩形忽略
    pub(crate) fn add(&mut self, rect: Rect, target: ClickTarget) {
        if rect.width > 0 && rect.height > 0 {
            self.regions.push(HitRegion { rect, target });
        }
    }

    /// 查询坐标命中的目标（后登记的优先）
    pub(crate) fn hit(&self, column: u16, row: u16) -> Option<ClickTarget> {
        self.regions
            .iter()
            .rev()
            .find(|region| {
                column >= region.rect.x
                    && column < region.rect.right()
                    && row >= region.rect.y
                    && row < region.rect.bottom()
            })
            .map(|region| region.target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hit_returns_none_outside_regions() {
        let mut map = HitMap::new();
        map.add(Rect::new(2, 3, 4, 1), ClickTarget::OpenMenu);
        assert_eq!(map.hit(1, 3), None);
        assert_eq!(map.hit(2, 3), Some(ClickTarget::OpenMenu));
        assert_eq!(map.hit(5, 3), Some(ClickTarget::OpenMenu));
        assert_eq!(map.hit(6, 3), None);
        assert_eq!(map.hit(2, 4), None);
    }

    #[test]
    fn later_region_wins_and_clear_resets() {
        let mut map = HitMap::new();
        map.add(Rect::new(0, 0, 10, 10), ClickTarget::Action(Action::Back));
        map.add(Rect::new(1, 1, 2, 2), ClickTarget::SelectServer(3));
        assert_eq!(map.hit(1, 1), Some(ClickTarget::SelectServer(3)));
        assert_eq!(map.hit(5, 5), Some(ClickTarget::Action(Action::Back)));
        map.clear();
        assert_eq!(map.hit(1, 1), None);
    }
}
