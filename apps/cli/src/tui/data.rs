//! 数据来源抽象：把「界面要的数据从哪来」与「界面怎么画」分开
//!
//! [`LiveSource`](super::live::LiveSource) 接真实 service；[`SampleSource`] 供
//! 测试与无后端场景。界面只依赖本 trait，换数据源不动组件。

use super::form::Field;
use super::model::{ConsoleLine, RowItem, WorkspaceView};
use super::tab::Tab;

/// 启动结果：区分「需要同意 EULA」以便界面弹窗确认
pub(crate) enum StartResult {
    /// 已启动（面向用户的提示）
    Ok(String),
    /// 需要同意 Mojang EULA 才能启动
    EulaRequired,
    /// 其他失败
    Err(String),
}

/// 界面数据来源
///
/// 读方法同步（TUI 事件循环是阻塞的）；动作方法返回面向用户的成功 / 失败文案。
pub(crate) trait DataSource {
    /// 当前工作区快照（服务器列表 + 选中项）
    fn workspace(&self) -> WorkspaceView;

    /// 某台服务器的控制台历史
    fn console(&self, server: &str) -> Vec<ConsoleLine>;

    /// 某个页签的行数据（Servers 页另走 workspace/console）
    fn tab_rows(&self, tab: Tab, server: Option<&str>) -> Vec<RowItem>;

    /// 请求异步加载某服务器的 Mod 列表（默认：数据源不提供异步读）
    fn request_mods(&self, _server: Option<&str>) {}

    /// 读取服务设置表单（默认：数据源不支持）
    fn settings_form(&self, _name: &str) -> Result<Vec<Field>, String> {
        Err("当前数据源不支持设置".to_owned())
    }
    /// 应用设置（默认：数据源不支持）
    fn apply_settings(&self, _name: &str, _pairs: &[(String, String)]) -> Result<String, String> {
        Err("当前数据源不支持设置".to_owned())
    }

    /// 启动（`accept_eula` 为真时同意 EULA；默认：该数据源不支持）
    fn start_server(&self, _name: &str, _accept_eula: bool) -> StartResult {
        StartResult::Err("当前数据源不支持启动".to_owned())
    }
    /// 停止
    fn stop_server(&self, _name: &str) -> Result<String, String> {
        Err("当前数据源不支持停止".to_owned())
    }
    /// 重启
    fn restart_server(&self, _name: &str) -> Result<String, String> {
        Err("当前数据源不支持重启".to_owned())
    }

    /// 新建服务器可选变体（用于建服表单）
    fn variant_choices(&self) -> Vec<String> {
        Vec::new()
    }
    /// 拉取某变体的版本列表（异步：结果经消息回填）
    fn request_versions(&self, _variant: &str) {}
    /// 新建服务器（异步：登记 + 下载核心，结果经消息回填）
    fn server_create(&self, _name: &str, _version: &str, _variant: &str) {}

    /// 创建备份（异步：后台执行，结果经消息回填）
    fn backup_create(&self, _server: &str) {}
    /// 删除快照（异步）
    fn backup_delete(&self, _server: &str, _snapshot: &str) {}
    /// 校验快照（异步）
    fn backup_verify(&self, _server: &str, _snapshot: &str) {}
    /// 清理旧快照 / 回收对象（异步）
    fn backup_prune(&self, _server: &str) {}
    /// 原地恢复快照（异步、危险）
    fn backup_restore(&self, _server: &str, _snapshot: &str) {}

    /// 扫描本机 Java（异步）
    fn java_scan(&self) {}
    /// 安装 Java（异步；`major` 为十进制文本，`package` 为 `jdk`/`jre`）
    fn java_install(&self, _major: &str, _package: &str) {}
    /// 注销 / 卸载 Java（`path` 为运行时路径）
    fn java_uninstall(&self, _path: &str) -> Result<String, String> {
        Err("当前数据源不支持卸载 Java".to_owned())
    }
    /// 启用插件
    fn plugin_enable(&self, _id: &str) -> Result<String, String> {
        Err("当前数据源不支持插件操作".to_owned())
    }
    /// 停用插件
    fn plugin_disable(&self, _id: &str) -> Result<String, String> {
        Err("当前数据源不支持插件操作".to_owned())
    }
    /// 启动插件
    fn plugin_start(&self, _id: &str) -> Result<String, String> {
        Err("当前数据源不支持插件操作".to_owned())
    }
    /// 停止插件
    fn plugin_stop(&self, _id: &str) -> Result<String, String> {
        Err("当前数据源不支持插件操作".to_owned())
    }
    /// 插件状态
    fn plugin_status(&self, _id: &str) -> Result<String, String> {
        Err("当前数据源不支持插件操作".to_owned())
    }
}

/// 骨架 / 测试用的示例数据源
#[cfg(test)]
pub(crate) struct SampleSource;

#[cfg(test)]
impl SampleSource {
    /// 构造
    pub(crate) fn new() -> Self {
        Self
    }
}

#[cfg(test)]
impl DataSource for SampleSource {
    fn workspace(&self) -> WorkspaceView {
        WorkspaceView::sample()
    }

    fn console(&self, server: &str) -> Vec<ConsoleLine> {
        super::model::sample_console(server)
    }

    fn tab_rows(&self, tab: Tab, _server: Option<&str>) -> Vec<RowItem> {
        if tab == Tab::Servers {
            return Vec::new();
        }
        vec![RowItem {
            title: tab.label().to_owned(),
            detail: "示例数据".to_owned(),
            id: Some(tab.label().to_owned()),
        }]
    }

    fn variant_choices(&self) -> Vec<String> {
        vec![
            "vanilla".to_owned(),
            "paper".to_owned(),
            "fabric".to_owned(),
        ]
    }
}
