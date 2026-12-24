//! 鼠标点击命中区：绘制时登记区域，事件层按坐标查表分发
//!
//! 布局与命中区域在同一处产生（绘制函数用实际 `Rect` 登记），坐标不会与渲染
//! 漂移。组件只登记「点到了什么」（[`ClickTarget`]），业务判定仍由 `App`
//! 转成语义动作或既有状态迁移。

use ratatui::layout::Rect;

use super::keys::{Action, Chord};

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
    /// 选择器弹窗中点击分页导航项（目标页，0 起）
    PickerPage(usize),
    /// 表单弹窗中点击某一字段行
    FormRow(usize),
    /// 表单弹窗顶部过滤输入框（点击聚焦）
    FormFilter,
    /// 选择器弹窗顶部过滤输入框（点击聚焦）
    PickerFilter,
    /// 页面顶部过滤输入框（点击聚焦）
    PageFilter,
    /// 多选确认列表中点击某一行（切换勾选）
    ChecklistRow(usize),
    /// 备份页切换某份快照的多选状态
    BackupToggle(usize),
    /// Mod 页切换某个内部视图
    ModView(super::model::ModView),
    /// 服务器资源菜单选择第 `index` 项
    ResourceChoose(usize),
    /// 等价于按 Enter（弹窗确认 / 表单下一步）
    Enter,
    /// 等价于按 Esc（取消 / 关闭）
    Escape,
    /// 等价于按下某个按键（which-key 子菜单点击）
    Key(Chord),
    /// 关闭当前角落通知
    DismissNotice,
}

/// 命中层：高层覆盖低层，模态层会拦截未命中的点击（不穿透到底层）
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub(crate) enum HitLayer {
    /// 基础页面（页签、列表、菜单、面板）
    #[default]
    Base,
    /// 帮助 / 键位浮层
    Overlay,
    /// 模态弹窗
    Modal,
}

/// 一条命中区域
#[derive(Debug, Clone, Copy)]
struct HitRegion {
    rect: Rect,
    target: ClickTarget,
    layer: HitLayer,
}

/// 一帧内的可点击区域表
///
/// 同一层内后登记的区域优先命中；高层优先于低层，模态层拦截所有未命中点击。
#[derive(Debug, Default)]
pub(crate) struct HitMap {
    regions: Vec<HitRegion>,
    layer: HitLayer,
}

impl HitMap {
    /// 新建空表
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// 清空本帧区域（每帧绘制前调用）
    pub(crate) fn clear(&mut self) {
        self.regions.clear();
        self.layer = HitLayer::Base;
    }

    /// 切换后续登记所属的层
    pub(crate) fn begin_layer(&mut self, layer: HitLayer) {
        self.layer = layer;
    }

    /// 登记一个可点击矩形；空矩形忽略
    pub(crate) fn add(&mut self, rect: Rect, target: ClickTarget) {
        if rect.width > 0 && rect.height > 0 {
            self.regions.push(HitRegion {
                rect,
                target,
                layer: self.layer,
            });
        }
    }

    /// 查询坐标命中的目标（高层优先，同层后登记优先）
    pub(crate) fn hit(&self, column: u16, row: u16) -> Option<ClickTarget> {
        let contains = |region: &&HitRegion| {
            column >= region.rect.x
                && column < region.rect.right()
                && row >= region.rect.y
                && row < region.rect.bottom()
        };
        let max_layer = self.regions.iter().map(|r| r.layer).max()?;
        if let Some(region) = self
            .regions
            .iter()
            .rev()
            .find(|r| r.layer == max_layer && contains(r))
        {
            return Some(region.target);
        }
        if max_layer == HitLayer::Modal {
            return None;
        }
        self.regions
            .iter()
            .rev()
            .find(|r| r.layer == HitLayer::Base && contains(r))
            .map(|r| r.target)
    }

    #[cfg(test)]
    pub(crate) fn first_hit_matching(
        &self,
        predicate: impl Fn(ClickTarget) -> bool,
    ) -> Option<(u16, u16)> {
        self.regions
            .iter()
            .rev()
            .find_map(|region| predicate(region.target).then_some((region.rect.x, region.rect.y)))
    }
}

/// 由 x/y 与显示宽度构造一行命中矩形
pub(crate) fn span_rect(x: u16, y: u16, width: usize) -> Rect {
    Rect::new(x, y, u16::try_from(width).unwrap_or(u16::MAX), 1)
}

/// 列表内第 `index` 行的命中矩形；`header_rows` 为列表头占用的行数
pub(crate) fn row_rect(area: Rect, index: usize, header_rows: u16) -> Option<Rect> {
    let y = area
        .y
        .saturating_add(header_rows)
        .saturating_add(u16::try_from(index).unwrap_or(u16::MAX));
    (y < area.bottom()).then(|| Rect::new(area.x, y, area.width, 1))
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

    #[test]
    fn higher_layer_wins_and_modal_blocks_fallthrough() {
        let mut map = HitMap::new();
        map.add(Rect::new(0, 0, 10, 10), ClickTarget::Action(Action::Back));
        map.begin_layer(HitLayer::Modal);
        map.add(Rect::new(2, 2, 2, 2), ClickTarget::Enter);
        assert_eq!(map.hit(2, 2), Some(ClickTarget::Enter));
        assert_eq!(map.hit(8, 8), None, "模态层未命中也不穿透到底层");
        map.begin_layer(HitLayer::Overlay);
        map.add(Rect::new(0, 0, 10, 10), ClickTarget::Escape);
        map.clear();
        map.begin_layer(HitLayer::Overlay);
        map.add(Rect::new(0, 0, 10, 10), ClickTarget::Escape);
        assert_eq!(map.hit(8, 8), Some(ClickTarget::Escape));
    }
}
