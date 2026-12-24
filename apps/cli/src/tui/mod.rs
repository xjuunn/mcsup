//! `mcsup tui`：全屏 / 内联终端界面
//!
//! TUI 是 CLI 入口的一部分（见 `docs/architecture.md` 的 TUI 节）：只负责
//! Input / Rendering / Interaction，业务一律进 Service。当前阶段先把**界面与交互
//! 骨架**做完整（样例数据驱动），后续把 [`data::SampleSource`] 换成真实
//! `DataSource` 即可接入功能，组件与布局不动。
//!
//! 模块划分：
//! - [`theme`]：设计令牌（配色 / 样式 / 符号），样式统一只改这里；
//! - [`model`]：只读视图模型；
//! - [`data`]：数据来源抽象（先样例，后真实）；
//! - [`action`]：语义动作 + 键盘映射（可单测）；
//! - [`app`]：状态机（纯逻辑，可单测）；
//! - [`widgets`] / [`ui`]：可复用组件与页面布局；
//! - [`run`]：唯一接触终端的事件循环。

mod action_id;
mod app;
mod data;
mod edit;
mod filter;
mod form;
mod hit;
mod keys;
mod live;
mod menu;
mod model;
mod msg;
mod notice;
mod render;
mod run;
mod tab;
mod theme;
mod ui;
mod widgets;

#[cfg(test)]
mod snapshot_tests;

/// 运行 TUI
///
/// `inline` 为真时使用内联视口（保留终端滚动历史），否则全屏备用屏。
///
/// # Errors
///
/// 终端初始化或运行失败时返回错误
pub(crate) fn start(inline: bool, lang: crate::locale::Lang) -> anyhow::Result<()> {
    let (mc, members) = crate::bootstrap::open_mcsup_with_remotes_cached_with_members()?;
    let mc = std::sync::Arc::new(mc);
    let exe = std::env::current_exe()?;
    let handle = tokio::runtime::Handle::current();
    let (tx, rx) = std::sync::mpsc::channel();
    let source: Box<dyn data::DataSource> =
        Box::new(live::LiveSource::new(mc, members, exe, handle, tx, lang));
    run::run(inline, source, rx, lang)
}
