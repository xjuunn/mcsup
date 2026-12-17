//! 页面菜单：每个页签底部展示的动作菜单
//!
//! 菜单是一张数据表：每个页签绑定一组 [`MenuItem`]，底部菜单渲染与按键分派
//! 都从同一份定义派生。新增页面动作只需往对应页签的表里加一行；新增页签只需
//! 在 [`items`] 加一个分支，无需改动渲染或事件循环。

use super::keys::{Action, Chord, k};
use super::tab::Tab;
use crate::i18n::{BiText, bi};
use crate::locale::Lang;

/// 一条页面菜单项
#[derive(Debug, Clone, Copy)]
pub(crate) struct MenuItem {
    /// 直接按键（Normal 模式下单键触发）
    pub(crate) key: Chord,
    /// 菜单文案（双语）
    pub(crate) desc: BiText,
    /// 触发动作
    pub(crate) action: Action,
}

const fn item(key: char, zh: &'static str, en: &'static str, action: Action) -> MenuItem {
    MenuItem {
        key: k(key),
        desc: bi(zh, en),
        action,
    }
}

static SERVER_MENU: &[MenuItem] = &[
    item('s', "启动", "start", Action::Run("server.start")),
    item('x', "停止", "stop", Action::Run("server.stop")),
    item('R', "重启", "restart", Action::Run("server.restart")),
    item('N', "新建", "new", Action::Run("server.create")),
    item('d', "删除", "remove", Action::Run("server.remove")),
    item('c', "控制台", "console", Action::OpenConsole),
    item('b', "备份", "backup", Action::Run("server.backup.create")),
    item('S', "设置", "settings", Action::ServerSettings),
    item('e', "属性", "props", Action::Run("server.props")),
    item('L', "日志", "logs", Action::Run("server.logs")),
];

static BACKUP_MENU: &[MenuItem] = &[
    item(
        'c',
        "创建备份",
        "create",
        Action::Run("server.backup.create"),
    ),
    item(
        'd',
        "删除快照",
        "delete",
        Action::Run("server.backup.delete"),
    ),
    item(
        'r',
        "恢复快照",
        "restore",
        Action::Run("server.backup.restore"),
    ),
    item(
        'V',
        "校验快照",
        "verify",
        Action::Run("server.backup.verify"),
    ),
    item(
        'u',
        "清理旧快照",
        "prune",
        Action::Run("server.backup.prune"),
    ),
    item(
        'f',
        "刷新列表",
        "refresh",
        Action::Run("server.backup.list"),
    ),
];

static MOD_MENU: &[MenuItem] = &[
    item('u', "更新 Mod", "update", Action::Run("server.mod.update")),
    item('f', "修复 Mod", "fix", Action::Run("server.mod.fix")),
    item(
        'd',
        "停用 Mod",
        "disable",
        Action::Run("server.mod.disable"),
    ),
    item('r', "移除 Mod", "remove", Action::Run("server.mod.remove")),
    item(
        'O',
        "可更新项",
        "outdated",
        Action::Run("server.mod.outdated"),
    ),
];

static JAVA_MENU: &[MenuItem] = &[
    item('s', "扫描 Java", "scan", Action::Run("java.scan")),
    item('I', "安装 Java", "install", Action::Run("java.install")),
    item('u', "卸载 Java", "uninstall", Action::Run("java.uninstall")),
    item('f', "刷新列表", "refresh", Action::Run("java.list")),
];

static REMOTE_MENU: &[MenuItem] = &[
    item('c', "连接远端", "connect", Action::Run("remote.connect")),
    item('P', "ping 远端", "ping", Action::Run("remote.ping")),
    item(
        'r',
        "重连远端",
        "reconnect",
        Action::Run("remote.reconnect"),
    ),
];

static PLUGIN_MENU: &[MenuItem] = &[
    item('I', "安装插件", "install", Action::Run("plugin.install")),
    item('u', "更新插件", "update", Action::Run("plugin.update")),
    item('K', "回滚插件", "rollback", Action::Run("plugin.rollback")),
    item('e', "启用插件", "enable", Action::Run("plugin.enable")),
    item('D', "停用插件", "disable", Action::Run("plugin.disable")),
    item('s', "启动插件", "start", Action::Run("plugin.start")),
    item('x', "停止插件", "stop", Action::Run("plugin.stop")),
    item('t', "插件状态", "status", Action::Run("plugin.status")),
    item('V', "校验插件", "verify", Action::Run("plugin.verify")),
    item('L', "插件日志", "logs", Action::Run("plugin.logs")),
    item('A', "授权能力", "grant", Action::Run("plugin.grant")),
    item('R', "撤销能力", "revoke", Action::Run("plugin.revoke")),
    item('X', "卸载插件", "remove", Action::Run("plugin.remove")),
];

static CONFIG_MENU: &[MenuItem] = &[
    item('V', "查看配置", "show", Action::Run("config.show")),
    item('s', "设置配置", "set", Action::Run("config.set")),
    item('u', "重置配置", "unset", Action::Run("config.unset")),
    item(
        'n',
        "初始化工作区",
        "init workspace",
        Action::Run("workspace.init"),
    ),
    item(
        'w',
        "切换工作区",
        "switch workspace",
        Action::Run("workspace.use"),
    ),
    item(
        'd',
        "工作区体检",
        "workspace doctor",
        Action::Run("workspace.doctor"),
    ),
];

static HELP_MENU: &[MenuItem] = &[
    item('?', "帮助", "help", Action::ToggleHelp),
    item('K', "键位表", "keymap", Action::ToggleKeymap),
    item('t', "切换主题", "theme", Action::CycleTheme),
    item('s', "切换排序", "sort", Action::CycleSort),
];

/// 尚未接入页面菜单的服务命令说明（leader 里保留的接线中命令用）
static EXTRA_DESCS: &[(&str, BiText)] = &[
    ("server.mod.list", bi("Mod：列表", "mods: list")),
    ("server.mod.add", bi("Mod：添加", "mods: add")),
    ("remote.list", bi("远端：列表", "remotes: list")),
    ("remote.status", bi("远端：状态", "remotes: status")),
    ("remote.disconnect", bi("远端：断开", "remotes: disconnect")),
    ("remote.revoke", bi("远端：撤销", "remotes: revoke")),
    ("workspace.list", bi("工作区：列表", "workspaces: list")),
    ("workspace.remove", bi("工作区：删除", "workspaces: remove")),
    ("plugin.list", bi("插件：列表", "plugins: list")),
    ("config.edit", bi("配置：编辑", "config: edit")),
];

/// 当前页签的菜单项（展示顺序即优先级）
pub(crate) fn items(tab: Tab) -> &'static [MenuItem] {
    match tab {
        Tab::Servers => SERVER_MENU,
        Tab::Backups => BACKUP_MENU,
        Tab::Mods => MOD_MENU,
        Tab::Java => JAVA_MENU,
        Tab::Remotes => REMOTE_MENU,
        Tab::Plugins => PLUGIN_MENU,
        Tab::Config => CONFIG_MENU,
        Tab::Help => HELP_MENU,
    }
}

/// 解析当前页签的菜单按键；命中返回动作
pub(crate) fn resolve(tab: Tab, chord: Chord) -> Option<Action> {
    items(tab)
        .iter()
        .find(|item| item.key == chord)
        .map(|item| item.action)
}

/// 运行 id 的说明（`Action::Run` 提示用）
pub(crate) fn desc_of(id: &str, lang: Lang) -> Option<&'static str> {
    for tab in Tab::ALL {
        for item in items(*tab) {
            if let Action::Run(run) = item.action
                && run == id
            {
                return Some(item.desc.get(lang));
            }
        }
    }
    EXTRA_DESCS
        .iter()
        .find(|(run, _)| *run == id)
        .map(|(_, desc)| desc.get(lang))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::keys::{Mode, Resolve};

    #[test]
    fn every_tab_has_menu_with_unique_keys() {
        for tab in Tab::ALL {
            let items = items(*tab);
            assert!(!items.is_empty(), "{tab:?} 应有页面菜单");
            let mut seen = Vec::new();
            for item in items {
                assert!(
                    !seen.contains(&item.key),
                    "{tab:?} 菜单按键重复：{:?}",
                    item.key
                );
                seen.push(item.key);
            }
        }
    }

    #[test]
    fn menu_keys_do_not_conflict_with_global_bindings() {
        for tab in Tab::ALL {
            for item in items(*tab) {
                if let Resolve::Execute(global) =
                    super::super::keys::resolve(Mode::Normal, &[], item.key)
                {
                    assert_eq!(
                        global, item.action,
                        "{tab:?} 菜单键 {:?} 与全局绑定冲突",
                        item.key
                    );
                }
            }
        }
    }

    #[test]
    fn resolve_returns_page_specific_action() {
        assert!(matches!(
            resolve(Tab::Servers, k('s')),
            Some(Action::Run("server.start"))
        ));
        assert!(matches!(
            resolve(Tab::Backups, k('c')),
            Some(Action::Run("server.backup.create"))
        ));
        assert!(matches!(
            resolve(Tab::Mods, k('f')),
            Some(Action::Run("server.mod.fix"))
        ));
        assert!(resolve(Tab::Servers, k('f')).is_none());
    }

    #[test]
    fn descriptions_are_bilingual() {
        assert_eq!(desc_of("server.mod.add", Lang::Zh), Some("Mod：添加"));
        assert_eq!(desc_of("server.mod.add", Lang::En), Some("mods: add"));
    }
}
