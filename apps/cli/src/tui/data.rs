//! 数据来源抽象：把「界面要的数据从哪来」与「界面怎么画」分开
//!
//! 骨架阶段用 [`SampleSource`] 提供示例数据，界面无需真实后端即可完整运行。
//! 接真实数据时实现同一个 [`DataSource`]（内部调用 `ServerLifecycleService`
//! 的 `describe` / `statuses_for` / `log_watch`），`App` 与所有组件不动——这是
//! 「先做界面、后接功能」的接缝。

use super::model::{ConsoleLine, WorkspaceView};

/// 界面数据来源
pub(crate) trait DataSource {
    /// 一份工作区快照（服务器列表 + 初始选中项）
    fn workspace(&self) -> WorkspaceView;

    /// 某台服务器的控制台历史
    fn console(&self, server: &str) -> Vec<ConsoleLine>;
}

/// 骨架阶段的示例数据源
pub(crate) struct SampleSource;

impl SampleSource {
    /// 构造示例数据源
    pub(crate) fn new() -> Self {
        Self
    }
}

impl DataSource for SampleSource {
    fn workspace(&self) -> WorkspaceView {
        WorkspaceView::sample()
    }

    fn console(&self, server: &str) -> Vec<ConsoleLine> {
        super::model::sample_console(server)
    }
}
