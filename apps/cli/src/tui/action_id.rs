//! TUI 服务动作 id：类型化的命令标识与说明
//!
//! 按键表、页面菜单、动作分派共用同一枚举，避免字符串 id 拼错或菜单 / 文档漂移。

use crate::i18n::{BiText, bi};
use crate::locale::Lang;

/// 服务动作标识
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ActionId {
    /// 配置：编辑
    ConfigEdit,
    /// 配置：设置
    ConfigSet,
    /// 配置：查看
    ConfigShow,
    /// 配置：重置
    ConfigUnset,
    /// Java：安装
    JavaInstall,
    /// Java：列表
    JavaList,
    /// Java：扫描
    JavaScan,
    /// Java：卸载
    JavaUninstall,
    /// 插件：停用
    PluginDisable,
    /// 插件：启用
    PluginEnable,
    /// 插件：授权能力
    PluginGrant,
    /// 插件：安装
    PluginInstall,
    /// 插件：列表
    PluginList,
    /// 插件：日志
    PluginLogs,
    /// 插件：卸载
    PluginRemove,
    /// 插件：撤销能力
    PluginRevoke,
    /// 插件：回滚
    PluginRollback,
    /// 插件：启动
    PluginStart,
    /// 插件：状态
    PluginStatus,
    /// 插件：停止
    PluginStop,
    /// 插件：更新
    PluginUpdate,
    /// 插件：校验
    PluginVerify,
    /// 插件：调用 op
    PluginCall,
    /// 插件：配置向导
    PluginSetup,
    /// 远端：连接
    RemoteConnect,
    /// 远端：断开
    RemoteDisconnect,
    /// 远端：列表
    RemoteList,
    /// 远端：ping
    RemotePing,
    /// 远端：重连
    RemoteReconnect,
    /// 远端：撤销
    RemoteRevoke,
    /// 远端：状态
    RemoteStatus,
    /// 备份：创建
    ServerBackupCreate,
    /// 备份：删除
    ServerBackupDelete,
    /// 备份：列表
    ServerBackupList,
    /// 备份：清理
    ServerBackupPrune,
    /// 备份：恢复
    ServerBackupRestore,
    /// 备份：校验
    ServerBackupVerify,
    /// 服务器：新建
    ServerCreate,
    /// 服务器：安装核心
    ServerInstall,
    /// 服务器：链接目录
    ServerLink,
    /// 服务器：日志
    ServerLogs,
    /// Mod：添加
    ServerModAdd,
    /// Mod：停用
    ServerModDisable,
    /// Mod：修复
    ServerModFix,
    /// Mod：列表
    ServerModList,
    /// Mod：可更新项
    ServerModOutdated,
    /// Mod：移除
    ServerModRemove,
    /// Mod：更新
    ServerModUpdate,
    /// 服务器：查看属性
    ServerProps,
    /// 服务器：删除
    ServerRemove,
    /// 服务器：重启
    ServerRestart,
    /// 服务器：发送控制台命令
    ServerSend,
    /// 服务器：设置
    ServerSet,
    /// 服务器：启动
    ServerStart,
    /// 服务器：停止
    ServerStop,
    /// 服务器：版本信息
    ServerVersion,
    /// 工作区：体检
    WorkspaceDoctor,
    /// 工作区：初始化
    WorkspaceInit,
    /// 工作区：列表
    WorkspaceList,
    /// 工作区：删除
    WorkspaceRemove,
    /// 工作区：切换
    WorkspaceUse,
}

impl ActionId {
    /// 面向用户的动作说明（未接线提示等场景使用）
    pub(crate) fn desc(self, lang: Lang) -> &'static str {
        let text: BiText = match self {
            Self::ConfigEdit => bi("配置：编辑", "config: edit"),
            Self::ConfigSet => bi("配置：设置", "config: set"),
            Self::ConfigShow => bi("配置：查看", "config: show"),
            Self::ConfigUnset => bi("配置：重置", "config: unset"),
            Self::JavaInstall => bi("Java：安装", "java: install"),
            Self::JavaList => bi("Java：列表", "java: list"),
            Self::JavaScan => bi("Java：扫描", "java: scan"),
            Self::JavaUninstall => bi("Java：卸载", "java: uninstall"),
            Self::PluginDisable => bi("插件：停用", "plugins: disable"),
            Self::PluginEnable => bi("插件：启用", "plugins: enable"),
            Self::PluginGrant => bi("插件：授权", "plugins: grant"),
            Self::PluginInstall => bi("插件：安装", "plugins: install"),
            Self::PluginList => bi("插件：列表", "plugins: list"),
            Self::PluginLogs => bi("插件：日志", "plugins: logs"),
            Self::PluginRemove => bi("插件：卸载", "plugins: remove"),
            Self::PluginRevoke => bi("插件：撤销", "plugins: revoke"),
            Self::PluginRollback => bi("插件：回滚", "plugins: rollback"),
            Self::PluginStart => bi("插件：启动", "plugins: start"),
            Self::PluginStatus => bi("插件：状态", "plugins: status"),
            Self::PluginStop => bi("插件：停止", "plugins: stop"),
            Self::PluginUpdate => bi("插件：更新", "plugins: update"),
            Self::PluginVerify => bi("插件：校验", "plugins: verify"),
            Self::PluginCall => bi("插件：调用", "plugins: call"),
            Self::PluginSetup => bi("插件：配置", "plugins: setup"),
            Self::RemoteConnect => bi("远端：连接", "remotes: connect"),
            Self::RemoteDisconnect => bi("远端：断开", "remotes: disconnect"),
            Self::RemoteList => bi("远端：列表", "remotes: list"),
            Self::RemotePing => bi("远端：ping", "remotes: ping"),
            Self::RemoteReconnect => bi("远端：重连", "remotes: reconnect"),
            Self::RemoteRevoke => bi("远端：撤销", "remotes: revoke"),
            Self::RemoteStatus => bi("远端：状态", "remotes: status"),
            Self::ServerBackupCreate => bi("备份：创建", "backups: create"),
            Self::ServerBackupDelete => bi("备份：删除", "backups: delete"),
            Self::ServerBackupList => bi("备份：列表", "backups: list"),
            Self::ServerBackupPrune => bi("备份：清理", "backups: prune"),
            Self::ServerBackupRestore => bi("备份：恢复", "backups: restore"),
            Self::ServerBackupVerify => bi("备份：校验", "backups: verify"),
            Self::ServerCreate => bi("新建服务器", "create server"),
            Self::ServerInstall => bi("安装核心", "install core"),
            Self::ServerLink => bi("链接目录", "link directory"),
            Self::ServerLogs => bi("查看日志", "view logs"),
            Self::ServerModAdd => bi("Mod：添加", "mods: add"),
            Self::ServerModDisable => bi("Mod：停用", "mods: disable"),
            Self::ServerModFix => bi("Mod：修复", "mods: fix"),
            Self::ServerModList => bi("Mod：列表", "mods: list"),
            Self::ServerModOutdated => bi("Mod：可更新", "mods: outdated"),
            Self::ServerModRemove => bi("Mod：移除", "mods: remove"),
            Self::ServerModUpdate => bi("Mod：更新", "mods: update"),
            Self::ServerProps => bi("查看属性", "show properties"),
            Self::ServerRemove => bi("删除服务器", "remove server"),
            Self::ServerRestart => bi("重启", "restart"),
            Self::ServerSend => bi("发送命令", "send command"),
            Self::ServerSet => bi("服务设置", "server settings"),
            Self::ServerStart => bi("启动", "start"),
            Self::ServerStop => bi("停止", "stop"),
            Self::ServerVersion => bi("版本信息", "version info"),
            Self::WorkspaceDoctor => bi("工作区：体检", "workspaces: doctor"),
            Self::WorkspaceInit => bi("工作区：初始化", "workspaces: init"),
            Self::WorkspaceList => bi("工作区：列表", "workspaces: list"),
            Self::WorkspaceRemove => bi("工作区：删除", "workspaces: remove"),
            Self::WorkspaceUse => bi("工作区：切换", "workspaces: use"),
        };
        text.get(lang)
    }
}
