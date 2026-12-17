//! 渲染上下文：把主题、语言与命中区收进一个参数，避免每个组件签名持续膨胀

use super::hit::HitMap;
use super::theme::Theme;
use crate::locale::Lang;

/// 一帧渲染共享的上下文
pub(crate) struct RenderCtx<'a> {
    /// 当前主题
    pub(crate) theme: Theme,
    /// 界面语言
    pub(crate) lang: Lang,
    /// 本帧鼠标命中区
    pub(crate) hits: &'a mut HitMap,
}
