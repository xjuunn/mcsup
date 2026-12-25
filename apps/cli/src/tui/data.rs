//! 数据来源抽象：把「界面要的数据从哪来」与「界面怎么画」分开
//!
//! [`LiveSource`](super::live::LiveSource) 接真实 service；[`SampleSource`] 供
//! 测试与无后端场景。界面只依赖本 trait，换数据源不动组件。

use super::form::Field;
use super::model::{ChoiceItem, ConsoleLine, RowItem, WorkspaceView};
use super::tab::Tab;
use crate::i18n::pick;
use crate::locale::Lang;
use mcsup::domain::backup::{BackupKind, RestoreTarget, RetentionInput, SnapshotSummary};
use mcsup::service::PruneOutcome;

/// 启动结果：区分「需要同意 EULA」以便界面弹窗确认
pub(crate) enum StartResult {
    /// 已启动（面向用户的提示）
    Ok(String),
    /// 需要同意 Mojang EULA 才能启动
    EulaRequired,
    /// 启动前 Mod 预检拦截（尚未真正启动）
    ModsBlocked {
        /// 服务器名
        name: String,
        /// 逐条阻断原因
        issues: Vec<String>,
    },
    /// 其他失败
    Err(String),
}

/// 界面数据来源
///
/// 读方法同步（TUI 事件循环是阻塞的）；动作方法返回面向用户的成功 / 失败文案。
pub(crate) trait DataSource {
    /// 数据源使用的界面语言（默认方法渲染错误提示时用）
    fn lang(&self) -> Lang {
        Lang::En
    }

    /// 当前工作区快照（服务器列表 + 选中项）
    fn workspace(&self) -> WorkspaceView;

    /// 某台服务器的控制台历史
    fn console(&self, server: &str) -> Vec<ConsoleLine>;

    /// 某个页签的行数据（Servers 页另走 workspace/console）
    fn tab_rows(&self, tab: Tab, server: Option<&str>) -> Vec<RowItem>;

    /// 请求异步加载某服务器的 Mod 列表；返回 `true` 表示已发起后台读取
    fn request_mods(&self, _server: Option<&str>) -> bool {
        false
    }

    /// 读取服务设置表单（默认：数据源不支持）
    fn settings_form(&self, _name: &str) -> Result<Vec<Field>, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持设置",
            "this data source does not support settings",
        ))
    }
    /// 表单动态选项：按字段 key 获取候选值（默认无选项）
    fn field_choices(&self, _field_key: &str) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
    /// 应用设置（默认：数据源不支持）
    fn apply_settings(&self, _name: &str, _pairs: &[(String, String)]) -> Result<String, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持设置",
            "this data source does not support settings",
        ))
    }

    /// 启动（`accept_eula` 为真时同意 EULA；默认：该数据源不支持）
    fn start_server(&self, _name: &str, _accept_eula: bool) -> StartResult {
        StartResult::Err(pick(
            self.lang(),
            "当前数据源不支持启动",
            "this data source does not support starting",
        ))
    }
    /// 停止
    fn stop_server(&self, _name: &str) -> Result<String, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持停止",
            "this data source does not support stopping",
        ))
    }
    /// 重启
    fn restart_server(&self, _name: &str) -> Result<String, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持重启",
            "this data source does not support restarting",
        ))
    }

    /// 异步启动（后台执行，结果经 [`Msg::StartDone`] 回填）
    ///
    /// 返回 `true` 表示已发起后台任务；默认 `false` 表示数据源不支持异步，
    /// 调用方回退到同步的 [`Self::start_server`]。
    ///
    /// [`Msg::StartDone`]: super::msg::Msg::StartDone
    fn request_start(&self, _name: &str, _accept_eula: bool) -> bool {
        false
    }
    /// 异步停止（后台执行，结果经 [`Msg::StopDone`] 回填）
    ///
    /// [`Msg::StopDone`]: super::msg::Msg::StopDone
    fn request_stop(&self, _name: &str) -> bool {
        false
    }
    /// 异步重启（后台执行，结果经 [`Msg::StartDone`] 回填）
    ///
    /// [`Msg::StartDone`]: super::msg::Msg::StartDone
    fn request_restart(&self, _name: &str) -> bool {
        false
    }

    /// 新建服务器可选变体（用于建服表单）
    fn variant_choices(&self) -> Vec<String> {
        Vec::new()
    }
    /// 指定工作区（选择器；`None` = 当前工作区）下的可选变体
    ///
    /// 默认复用本地 [`Self::variant_choices`]；远端工作区由实现层按对端能力覆盖。
    fn variant_choices_for(&self, _workspace: Option<&str>) -> Vec<String> {
        self.variant_choices()
    }
    /// 变体标签对应的整合包来源名；非整合包返回 `None`
    fn modpack_source_of(&self, _variant: &str) -> Option<String> {
        None
    }
    /// 指定工作区下的变体标签 → 整合包来源名
    fn modpack_source_of_for(&self, _workspace: Option<&str>, variant: &str) -> Option<String> {
        self.modpack_source_of(variant)
    }
    /// 拉取某变体的版本列表（异步：结果经消息回填）
    fn request_versions(&self, _variant: &str) {}
    /// 指定工作区下拉取某变体的版本列表（异步）
    fn request_versions_for(&self, _workspace: Option<&str>, variant: &str) {
        self.request_versions(variant);
    }
    /// 拉取整合包列表（异步：结果经消息回填；`keyword` 为空即推荐列表）
    fn request_modpacks(
        &self,
        _source: &str,
        _keyword: Option<&str>,
        _page: usize,
        _page_size: usize,
    ) {
    }
    /// 拉取某整合包的版本列表（异步）
    fn request_modpack_versions(&self, _source: &str, _project: &str) {}
    /// 新建服务器（异步：登记 + 下载核心，结果经消息回填）
    fn server_create(&self, _name: &str, _version: &str, _variant: &str) {}
    /// 指定工作区下新建服务器（异步）
    fn server_create_in(&self, _workspace: Option<&str>, name: &str, version: &str, variant: &str) {
        self.server_create(name, version, variant);
    }
    /// 用整合包新建服务器（异步：取回清单 + 装加载器 + 铺文件，结果经消息回填）
    fn server_create_modpack(&self, _name: &str, _source: &str, _project: &str, _version: &str) {}
    /// 指定工作区下用整合包新建服务器（异步）
    fn server_create_modpack_in(
        &self,
        _workspace: Option<&str>,
        name: &str,
        source: &str,
        project: &str,
        version: &str,
    ) {
        self.server_create_modpack(name, source, project, version);
    }

    /// 删除服务器：`purge` 为真时连同磁盘数据一起删（异步不适用，service 同步）
    fn remove_server(&self, _name: &str, _purge: bool) -> Result<String, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持删除服务器",
            "this data source does not support removing servers",
        ))
    }

    /// 向控制台注入一行命令（本地 / 远端由 service 按来源路由）
    fn send_command(&self, _server: &str, _command: &str) -> Result<String, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持控制台命令",
            "this data source does not support console commands",
        ))
    }
    /// 异步刷新某服务器的控制台日志尾部（默认：数据源不提供异步刷新）
    fn request_console(&self, _server: Option<&str>) {}

    /// 重置增量控制台读取器（切换服务器 / 主动刷新后由数据源重新定位）
    fn reset_console_watch(&self) {}

    /// 刷新已有服务器列表的实时状态与运行时长（原地更新，保留顺序 / 选中）
    ///
    /// 默认无操作（测试数据源静态）；真实数据源按当前实时状态覆盖
    /// `view.servers[*].status/uptime`，让界面不依赖「只有动作后才刷新」。
    fn refresh_statuses(&self, _view: &mut WorkspaceView) {}

    /// 异步刷新服务器实时状态：后台采集完成后经 [`Msg::Statuses`] 回填
    ///
    /// 返回 `true` 表示已发起后台任务，调用方等待消息；默认 `false` 表示
    /// 数据源不支持异步刷新，调用方回退到同步的 [`Self::refresh_statuses`]。
    ///
    /// [`Msg::Statuses`]: super::msg::Msg::Statuses
    fn request_statuses(&self) -> bool {
        false
    }

    /// 分析某服务器的 mod 问题（异步：结果经消息回填）
    fn mod_fix_plan(&self, _server: &str, _from_log: bool) {}
    /// 执行上次分析出的 mod 修复计划（异步：结果经消息回填）
    fn mod_fix_apply(&self, _server: &str) {}
    /// 停用 mod 文件（移入停用目录，可恢复）
    fn mod_disable(&self, _server: &str, _file: &str) -> Result<String, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持 Mod 操作",
            "this data source does not support mod operations",
        ))
    }
    /// 启用已停用的 mod 文件（移回 mods/）
    fn mod_enable(&self, _server: &str, _file: &str) -> Result<String, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持 Mod 操作",
            "this data source does not support mod operations",
        ))
    }
    /// 移除 mod 文件（移入回收站，可恢复）
    fn mod_remove(&self, _server: &str, _file: &str) -> Result<String, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持 Mod 操作",
            "this data source does not support mod operations",
        ))
    }
    /// 添加 Mod：解析项目并生成安装计划（异步：结果经消息回填）
    fn mod_add_plan(&self, _server: &str, _project: &str, _version: &str) {}
    /// 执行上次生成的 Mod 添加计划（异步）
    fn mod_add_apply(&self, _server: &str) {}
    /// 检查 Mod 更新并生成计划（异步：结果经消息回填）
    fn mod_update_plan(&self, _server: &str) {}
    /// 执行上次生成的 Mod 更新计划（异步）
    fn mod_update_apply(&self, _server: &str) {}
    /// 只查看可更新的 Mod（异步：结果经消息提示）
    fn mod_outdated(&self, _server: &str) {}

    /// 注册 / 链接外部服务器目录（同步）
    fn server_link(&self, _path: &str, _name: &str) -> Result<String, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持链接目录",
            "this data source does not support linking directories",
        ))
    }
    /// 在指定工作区（本地或远端）注册 / 链接外部服务器目录
    fn server_link_in(
        &self,
        _workspace: Option<&str>,
        path: &str,
        name: &str,
    ) -> Result<String, String> {
        self.server_link(path, name)
    }
    /// 读取 server.properties 的键值（保持文件顺序）
    fn server_props_entries(&self, _name: &str) -> Result<Vec<(String, String)>, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持读取属性",
            "this data source does not support reading properties",
        ))
    }
    /// 写入 server.properties 的若干改动项
    fn server_props_set(
        &self,
        _name: &str,
        _updates: &[(String, String)],
    ) -> Result<String, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持写入属性",
            "this data source does not support writing properties",
        ))
    }

    /// 可设置的配置键列表（`id` 为键名）
    fn config_keys(&self) -> Vec<ChoiceItem> {
        Vec::new()
    }
    /// 配置键当前生效值
    fn config_value(&self, _key: &str) -> Result<String, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持配置操作",
            "this data source does not support config operations",
        ))
    }
    /// 设置配置项
    fn config_set(&self, _key: &str, _value: &str) -> Result<String, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持配置操作",
            "this data source does not support config operations",
        ))
    }
    /// 重置配置项回平台缺省
    fn config_unset(&self, _key: &str) -> Result<String, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持配置操作",
            "this data source does not support config operations",
        ))
    }

    /// 工作区列表（`id` 为工作区名，当前项带标记）
    fn workspace_choices(&self) -> Result<Vec<ChoiceItem>, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持工作区操作",
            "this data source does not support workspace operations",
        ))
    }
    /// 切换当前工作区
    fn workspace_use(&self, _name: &str) -> Result<String, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持工作区操作",
            "this data source does not support workspace operations",
        ))
    }
    /// 初始化工作区可选来源：本地 + 已配对远端
    fn workspace_origins(&self) -> Vec<ChoiceItem> {
        vec![ChoiceItem {
            id: "local".to_owned(),
            label: pick(self.lang(), "本地", "local"),
        }]
    }
    /// 初始化并注册工作区（`dir` 为空时用数据目录下的默认路径）
    fn workspace_init(&self, _name: &str, _dir: &str) -> Result<String, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持工作区操作",
            "this data source does not support workspace operations",
        ))
    }
    /// 在指定来源（`None` / `local` = 本地，其余为远端名）初始化工作区
    fn workspace_init_in(
        &self,
        _origin: Option<&str>,
        name: &str,
        dir: &str,
    ) -> Result<String, String> {
        self.workspace_init(name, dir)
    }
    /// 注销工作区（`purge` 为真时一并删除磁盘目录）
    fn workspace_remove(&self, _name: &str, _purge: bool) -> Result<String, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持工作区操作",
            "this data source does not support workspace operations",
        ))
    }
    /// 工作区体检（异步：结果经信息浮层回填）
    fn workspace_doctor(&self) {}

    /// 读取某服务器的快照列表（最新在前）
    fn backup_snapshots(&self, _server: &str) -> Result<Vec<SnapshotSummary>, String> {
        Ok(Vec::new())
    }
    /// 创建备份时的默认类型：存在可恢复快照则增量，否则全量
    fn backup_default_kind(&self, server: &str) -> BackupKind {
        match self.backup_snapshots(server) {
            Ok(snapshots) => BackupKind::default_for(
                snapshots
                    .iter()
                    .any(|snapshot| snapshot.status.is_restorable()),
            ),
            Err(_) => BackupKind::Full,
        }
    }
    /// 异步读取快照列表（结果经 [`Msg::Backups`] 回填）
    ///
    /// 返回 `false` 表示不支持异步，调用方回退到同步的
    /// [`Self::backup_snapshots`]。
    ///
    /// [`Msg::Backups`]: super::msg::Msg::Backups
    fn request_backups(&self, _server: &str) -> bool {
        false
    }
    /// 创建备份（异步：后台执行，结果经消息回填）
    fn backup_create(&self, _server: &str, _label: Option<&str>, _kind: BackupKind) {}
    /// 修改快照备注（`None` = 清除）；异步实现立即返回提示
    fn backup_update_label(
        &self,
        _server: &str,
        _snapshot: &str,
        _label: Option<&str>,
    ) -> Result<String, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持修改备注",
            "this data source does not support editing labels",
        ))
    }
    /// 删除快照（异步）
    fn backup_delete(&self, _server: &str, _snapshot: &str) {}
    /// 批量删除快照（异步；默认逐个调用 [`Self::backup_delete`]）
    fn backup_delete_many(&self, server: &str, snapshots: &[String]) {
        for snapshot in snapshots {
            self.backup_delete(server, snapshot);
        }
    }
    /// 校验快照（异步）
    fn backup_verify(&self, _server: &str, _snapshot: &str) {}
    /// 清理旧快照 / 回收对象（异步）
    fn backup_prune(&self, _server: &str, _retention: RetentionInput) {}
    /// 同步生成清理预览（dry-run）
    fn backup_prune_preview(
        &self,
        _server: &str,
        _retention: RetentionInput,
    ) -> Result<PruneOutcome, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持清理预览",
            "this data source does not support prune preview",
        ))
    }
    /// 异步生成清理预览（结果经 [`Msg::BackupPrunePreview`] 回填）
    ///
    /// [`Msg::BackupPrunePreview`]: super::msg::Msg::BackupPrunePreview
    fn request_backup_prune_preview(&self, _server: &str, _retention: RetentionInput) -> bool {
        false
    }
    /// 恢复快照（异步、危险）
    fn backup_restore(&self, _server: &str, _snapshot: &str, _target: RestoreTarget) {}

    /// 扫描本机 Java（异步）
    fn java_scan(&self) {}
    /// 安装 Java（异步；`major` 为十进制文本，`package` 为 `jdk`/`jre`）
    fn java_install(&self, _major: &str, _package: &str) {}
    /// 注销 / 卸载 Java（`path` 为运行时路径）
    fn java_uninstall(&self, _path: &str) -> Result<String, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持卸载 Java",
            "this data source does not support uninstalling Java",
        ))
    }
    /// 启用插件
    fn plugin_enable(&self, _id: &str) -> Result<String, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持插件操作",
            "this data source does not support plugin operations",
        ))
    }
    /// 停用插件
    fn plugin_disable(&self, _id: &str) -> Result<String, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持插件操作",
            "this data source does not support plugin operations",
        ))
    }
    /// 启动插件
    fn plugin_start(&self, _id: &str) -> Result<String, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持插件操作",
            "this data source does not support plugin operations",
        ))
    }
    /// 停止插件
    fn plugin_stop(&self, _id: &str) -> Result<String, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持插件操作",
            "this data source does not support plugin operations",
        ))
    }
    /// 插件状态
    fn plugin_status(&self, _id: &str) -> Result<String, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持插件操作",
            "this data source does not support plugin operations",
        ))
    }
    /// 安装插件（异步：来源为 GitHub 链接 / URL / 本地路径）
    fn plugin_install(&self, _source: &str) {}
    /// 按记录里的来源升级插件（异步）
    fn plugin_update(&self, _id: &str) {}
    /// 回滚插件到上一版本
    fn plugin_rollback(&self, _id: &str) -> Result<String, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持插件操作",
            "this data source does not support plugin operations",
        ))
    }
    /// 一次授予插件待确认能力
    fn plugin_grant_all(&self, _id: &str, _caps: &[String]) -> Result<String, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持插件操作",
            "this data source does not support plugin operations",
        ))
    }
    /// 撤销插件已授权能力
    fn plugin_revoke(&self, _id: &str, _cap: &str) -> Result<String, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持插件操作",
            "this data source does not support plugin operations",
        ))
    }
    /// 卸载插件（删除产物、记录、日志与数据）
    fn plugin_remove(&self, _id: &str) -> Result<String, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持插件操作",
            "this data source does not support plugin operations",
        ))
    }
    /// 列出插件可授予 / 已授权的能力（`granted` 为真表示已授权）
    fn plugin_capability_choices(
        &self,
        _id: &str,
        _granted: bool,
    ) -> Result<Vec<ChoiceItem>, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持插件操作",
            "this data source does not support plugin operations",
        ))
    }
    /// 校验已安装插件产物（异步：结果经消息提示）
    fn plugin_verify(&self, _id: &str) {}
    /// 读取插件日志（异步：结果经信息浮层回填）
    fn plugin_logs(&self, _id: &str) {}
    /// 调用插件 op（异步：结果经信息浮层回填）
    fn plugin_call(&self, _id: &str, _op: &str, _input: &str) {}

    /// 探测远端并解析缺省名称（异步；确认指纹前不认证）
    fn remote_probe(&self, _target: &str, _name: &str, _code: &str, _read_only: bool) {}
    /// 确认指纹后配对并保存凭证与配置（异步）
    fn remote_enroll(
        &self,
        _target: &str,
        _name: &str,
        _fingerprint: &str,
        _code: &str,
        _read_only: bool,
    ) {
    }
    /// ping 已配对远端（异步：结果经消息提示）
    fn remote_ping(&self, _name: &str) {}
    /// 重连已配对远端（异步：结果经消息提示）
    fn remote_reconnect(&self, _name: &str) {}
    /// 读取已配对远端详情（同步）
    fn remote_status(&self, _name: &str) -> Result<String, String> {
        Err(pick(
            self.lang(),
            "当前数据源不支持远端操作",
            "this data source does not support remote operations",
        ))
    }
    /// 断开已配对远端（异步：删除本地配对 / 凭证 / 缓存并撤回工作区）
    fn remote_disconnect(&self, _name: &str) {}
    /// 在 serve 端撤销客户端记录（异步：结果经消息提示）
    fn remote_revoke(&self, _client: &str) {}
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
    fn lang(&self) -> Lang {
        Lang::Zh
    }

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
        let label = tab.label(self.lang());
        vec![RowItem {
            title: label.to_owned(),
            detail: "示例数据".to_owned(),
            id: Some(label.to_owned()),
        }]
    }

    fn variant_choices(&self) -> Vec<String> {
        vec![
            "vanilla".to_owned(),
            "paper".to_owned(),
            "fabric".to_owned(),
            "modrinth".to_owned(),
        ]
    }

    fn modpack_source_of(&self, variant: &str) -> Option<String> {
        (variant == "modrinth").then(|| "modrinth".to_owned())
    }

    fn remove_server(&self, name: &str, _purge: bool) -> Result<String, String> {
        Ok(format!("已注销 {name}"))
    }

    fn plugin_rollback(&self, id: &str) -> Result<String, String> {
        Ok(format!("已回滚插件 {id}"))
    }

    fn plugin_grant_all(&self, id: &str, _caps: &[String]) -> Result<String, String> {
        Ok(format!("已授权插件 {id}"))
    }

    fn plugin_revoke(&self, id: &str, cap: &str) -> Result<String, String> {
        Ok(format!("已撤销插件 {id} 的能力 {cap}"))
    }

    fn plugin_remove(&self, id: &str) -> Result<String, String> {
        Ok(format!("已卸载插件 {id}"))
    }

    fn plugin_capability_choices(
        &self,
        _id: &str,
        granted: bool,
    ) -> Result<Vec<ChoiceItem>, String> {
        let (id, label) = if granted {
            ("files:read", "files:read（读取服务器文件）")
        } else {
            ("files:write", "files:write（写入服务器文件）")
        };
        Ok(vec![ChoiceItem {
            id: id.to_owned(),
            label: label.to_owned(),
        }])
    }

    fn mod_disable(&self, _server: &str, file: &str) -> Result<String, String> {
        Ok(format!("已停用 {file}"))
    }

    fn mod_remove(&self, _server: &str, file: &str) -> Result<String, String> {
        Ok(format!("已移除 {file}"))
    }

    fn server_link(&self, _path: &str, name: &str) -> Result<String, String> {
        Ok(format!(
            "已链接 {}",
            if name.is_empty() {
                "新服务器"
            } else {
                name
            }
        ))
    }

    fn config_keys(&self) -> Vec<ChoiceItem> {
        vec![ChoiceItem {
            id: "download-concurrency".to_owned(),
            label: "download-concurrency — 批量下载并发文件数".to_owned(),
        }]
    }

    fn config_value(&self, _key: &str) -> Result<String, String> {
        Ok("24".to_owned())
    }

    fn config_set(&self, key: &str, value: &str) -> Result<String, String> {
        Ok(format!("已设置 {key} = {value}"))
    }

    fn config_unset(&self, key: &str) -> Result<String, String> {
        Ok(format!("已重置 {key}"))
    }

    fn workspace_choices(&self) -> Result<Vec<ChoiceItem>, String> {
        Ok(vec![ChoiceItem {
            id: "main".to_owned(),
            label: "main".to_owned(),
        }])
    }

    fn workspace_use(&self, name: &str) -> Result<String, String> {
        Ok(format!("当前工作区已切换为 {name}"))
    }

    fn workspace_init(&self, name: &str, _dir: &str) -> Result<String, String> {
        Ok(format!("已创建并注册工作区 {name}"))
    }

    fn server_props_entries(&self, name: &str) -> Result<Vec<(String, String)>, String> {
        Ok(vec![
            ("server-name".to_owned(), name.to_owned()),
            ("online-mode".to_owned(), "false".to_owned()),
        ])
    }

    fn server_props_set(
        &self,
        _name: &str,
        updates: &[(String, String)],
    ) -> Result<String, String> {
        Ok(format!("已写入 {} 项属性（重启生效）", updates.len()))
    }

    fn send_command(&self, _server: &str, command: &str) -> Result<String, String> {
        Ok(format!("已发送：{command}"))
    }

    fn backup_snapshots(&self, server: &str) -> Result<Vec<SnapshotSummary>, String> {
        Ok(super::model::sample_backups(server))
    }

    fn backup_update_label(
        &self,
        _server: &str,
        snapshot: &str,
        label: Option<&str>,
    ) -> Result<String, String> {
        Ok(match label {
            Some(label) => format!("已更新 {snapshot} 备注：{label}"),
            None => format!("已清除 {snapshot} 备注"),
        })
    }

    fn backup_prune_preview(
        &self,
        server: &str,
        _retention: RetentionInput,
    ) -> Result<PruneOutcome, String> {
        let removed = super::model::sample_backups(server)
            .into_iter()
            .filter(|snap| snap.label.as_deref() == Some("失败"))
            .collect();
        Ok(PruneOutcome {
            removed,
            objects_reclaimed: 2,
            bytes_reclaimed: 24_000,
            dry_run: true,
        })
    }
}
