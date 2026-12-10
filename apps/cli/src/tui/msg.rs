//! 后台任务回填到 UI 的消息
//!
//! TUI 事件循环是阻塞的，异步 service（mods.list、安装、备份…）在后台 tokio 任务里
//! 跑，完成后通过 [`std::sync::mpsc`] 发一条 [`Msg`]，主循环每次 `tick` 排空。

use super::model::RowItem;
use super::tab::Tab;

/// 一条后台消息
pub(crate) enum Msg {
    /// 某页签的行数据刷新完成
    Rows {
        /// 目标页签
        tab: Tab,
        /// 行数据
        rows: Vec<RowItem>,
    },
    /// 后台动作完成（备份 / 校验等），回填一条提示并刷新当前页
    Toast(String),
    /// 新建 / 安装服务器完成：回填提示并重新读取服务器列表
    Created(String),
    /// 建服：某变体的版本列表就绪（`error` 非空表示拉取失败）
    Versions {
        /// 对应变体
        variant: String,
        /// 版本 id 列表
        versions: Vec<String>,
        /// 失败原因
        error: Option<String>,
    },
}
