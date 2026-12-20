//! 页面菜单：每个页签底部展示的动作菜单
//!
//! 菜单是一张数据表：每个页签绑定一组 [`MenuItem`]，底部菜单渲染与按键分派
//! 都从同一份定义派生。新增页面动作只需往对应页签的表里加一行；新增页签只需
//! 在 [`items`] 加一个分支，无需改动渲染或事件循环。

use super::action_id::ActionId;
use super::keys::{self, Action, Chord, k};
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

/// 菜单面板项点击后的行为
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PanelAction {
    /// 直接执行动作
    Action(Action),
    /// 进入子菜单前缀
    Key(Chord),
}

/// 菜单面板中的一行（含当前页动作与全局 Space 入口）
#[derive(Debug, Clone)]
pub(crate) struct PanelItem {
    /// 显示用的按键标签（单键或 `Space` 后的组合键）
    pub(crate) key: String,
    /// 当前语言的说明
    pub(crate) desc: String,
    /// 点击后的行为
    pub(crate) action: PanelAction,
}

static SERVER_MENU: &[MenuItem] = &[
    item('s', "启动", "start", Action::Run(ActionId::ServerStart)),
    item('x', "停止", "stop", Action::Run(ActionId::ServerStop)),
    item('R', "重启", "restart", Action::Run(ActionId::ServerRestart)),
    item('N', "新建", "new", Action::Run(ActionId::ServerCreate)),
    item('d', "删除", "remove", Action::Run(ActionId::ServerRemove)),
    item('c', "控制台", "console", Action::OpenConsole),
    item('v', "查看资源", "resources", Action::OpenServerResources),
    item(
        'b',
        "备份",
        "backup",
        Action::Run(ActionId::ServerBackupCreate),
    ),
    item('S', "设置", "settings", Action::Run(ActionId::ServerSet)),
    item('e', "属性", "props", Action::Run(ActionId::ServerProps)),
    item(
        'A',
        "链接目录",
        "link dir",
        Action::Run(ActionId::ServerLink),
    ),
];

static BACKUP_MENU: &[MenuItem] = &[
    item(
        'c',
        "创建备份",
        "create",
        Action::Run(ActionId::ServerBackupCreate),
    ),
    item(
        'e',
        "修改备注",
        "edit label",
        Action::Run(ActionId::ServerBackupLabel),
    ),
    item(
        'r',
        "恢复快照",
        "restore",
        Action::Run(ActionId::ServerBackupRestore),
    ),
    item(
        'I',
        "复制快照 ID",
        "copy snapshot ID",
        Action::Run(ActionId::ServerBackupCopyId),
    ),
    item(
        'X',
        "校验快照",
        "verify",
        Action::Run(ActionId::ServerBackupVerify),
    ),
    item(
        'd',
        "删除快照",
        "delete",
        Action::Run(ActionId::ServerBackupDelete),
    ),
    item(
        'u',
        "清理旧快照",
        "prune",
        Action::Run(ActionId::ServerBackupPrune),
    ),
    item(
        'f',
        "刷新列表",
        "refresh",
        Action::Run(ActionId::ServerBackupList),
    ),
];

static MOD_MENU: &[MenuItem] = &[
    item('t', "切换视图", "switch view", Action::NextModView),
    item('b', "打开主页", "open homepage", Action::OpenModHomepage),
    item(
        'a',
        "添加 Mod",
        "add mod",
        Action::Run(ActionId::ServerModAdd),
    ),
    item(
        'u',
        "更新 Mod",
        "update",
        Action::Run(ActionId::ServerModUpdate),
    ),
    item('f', "修复 Mod", "fix", Action::Run(ActionId::ServerModFix)),
    item(
        'e',
        "启用 Mod",
        "enable mod",
        Action::Run(ActionId::ServerModEnable),
    ),
    item(
        'p',
        "补全依赖",
        "resolve deps",
        Action::Run(ActionId::ServerModResolveDeps),
    ),
    item(
        'd',
        "停用 Mod",
        "disable",
        Action::Run(ActionId::ServerModDisable),
    ),
    item(
        'r',
        "移除 Mod",
        "remove",
        Action::Run(ActionId::ServerModRemove),
    ),
    item(
        'O',
        "可更新项",
        "outdated",
        Action::Run(ActionId::ServerModOutdated),
    ),
];

static JAVA_MENU: &[MenuItem] = &[
    item('s', "扫描 Java", "scan", Action::Run(ActionId::JavaScan)),
    item(
        'I',
        "安装 Java",
        "install",
        Action::Run(ActionId::JavaInstall),
    ),
    item(
        'u',
        "卸载 Java",
        "uninstall",
        Action::Run(ActionId::JavaUninstall),
    ),
    item('f', "刷新列表", "refresh", Action::Run(ActionId::JavaList)),
];

static REMOTE_MENU: &[MenuItem] = &[
    item(
        'c',
        "连接远端",
        "connect",
        Action::Run(ActionId::RemoteConnect),
    ),
    item(
        's',
        "远端状态",
        "status",
        Action::Run(ActionId::RemoteStatus),
    ),
    item('P', "ping 远端", "ping", Action::Run(ActionId::RemotePing)),
    item(
        'r',
        "重连远端",
        "reconnect",
        Action::Run(ActionId::RemoteReconnect),
    ),
    item(
        'd',
        "断开远端",
        "disconnect",
        Action::Run(ActionId::RemoteDisconnect),
    ),
    item(
        'X',
        "撤销客户端",
        "revoke client",
        Action::Run(ActionId::RemoteRevoke),
    ),
    item(
        'f',
        "刷新列表",
        "refresh",
        Action::Run(ActionId::RemoteList),
    ),
];

static PLUGIN_MENU: &[MenuItem] = &[
    item(
        'c',
        "调用插件",
        "call plugin",
        Action::Run(ActionId::PluginCall),
    ),
    item(
        'f',
        "刷新列表",
        "refresh",
        Action::Run(ActionId::PluginList),
    ),
    item(
        'S',
        "配置向导",
        "setup plugin",
        Action::Run(ActionId::PluginSetup),
    ),
    item(
        'I',
        "安装插件",
        "install",
        Action::Run(ActionId::PluginInstall),
    ),
    item(
        'u',
        "更新插件",
        "update",
        Action::Run(ActionId::PluginUpdate),
    ),
    item(
        'K',
        "回滚插件",
        "rollback",
        Action::Run(ActionId::PluginRollback),
    ),
    item(
        'e',
        "启用插件",
        "enable",
        Action::Run(ActionId::PluginEnable),
    ),
    item(
        'D',
        "停用插件",
        "disable",
        Action::Run(ActionId::PluginDisable),
    ),
    item('s', "启动插件", "start", Action::Run(ActionId::PluginStart)),
    item('x', "停止插件", "stop", Action::Run(ActionId::PluginStop)),
    item(
        't',
        "插件状态",
        "status",
        Action::Run(ActionId::PluginStatus),
    ),
    item(
        'C',
        "校验插件",
        "verify",
        Action::Run(ActionId::PluginVerify),
    ),
    item('L', "插件日志", "logs", Action::Run(ActionId::PluginLogs)),
    item('A', "授权能力", "grant", Action::Run(ActionId::PluginGrant)),
    item(
        'R',
        "撤销能力",
        "revoke",
        Action::Run(ActionId::PluginRevoke),
    ),
    item(
        'X',
        "卸载插件",
        "remove",
        Action::Run(ActionId::PluginRemove),
    ),
];

static CONFIG_MENU: &[MenuItem] = &[
    item('L', "查看配置", "show", Action::Run(ActionId::ConfigShow)),
    item('s', "设置配置", "set", Action::Run(ActionId::ConfigSet)),
    item('u', "重置配置", "unset", Action::Run(ActionId::ConfigUnset)),
    item('e', "编辑配置", "edit", Action::Run(ActionId::ConfigEdit)),
    item(
        'n',
        "初始化工作区",
        "init workspace",
        Action::Run(ActionId::WorkspaceInit),
    ),
    item(
        'w',
        "切换工作区",
        "switch workspace",
        Action::Run(ActionId::WorkspaceUse),
    ),
    item(
        'x',
        "删除工作区",
        "remove workspace",
        Action::Run(ActionId::WorkspaceRemove),
    ),
    item(
        'd',
        "工作区体检",
        "workspace doctor",
        Action::Run(ActionId::WorkspaceDoctor),
    ),
];

static HELP_MENU: &[MenuItem] = &[
    item('t', "切换主题", "theme", Action::CycleTheme),
    item('s', "切换排序", "sort", Action::CycleSort),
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

/// 当前页签菜单项；多选时把批量动作动态标注
pub(crate) fn items_for(
    tab: Tab,
    backup_has_selection: bool,
    mod_has_selection: bool,
) -> Vec<MenuItem> {
    let mut list = items(tab).to_vec();
    if tab == Tab::Backups && backup_has_selection {
        for item in &mut list {
            if item.key == k('d') {
                item.desc = bi("批量删除快照", "batch delete snapshots");
            }
        }
    }
    if tab == Tab::Mods && mod_has_selection {
        for item in &mut list {
            if item.key == k('d') {
                item.desc = bi("批量停用 Mod", "batch disable mods");
            } else if item.key == k('r') {
                item.desc = bi("批量移除 Mod", "batch remove mods");
            }
        }
    }
    list
}

/// 菜单面板项：当前页菜单 + 全局 Space 一级入口（子菜单折叠为组键）
pub(crate) fn panel_items_for(
    tab: Tab,
    backup_has_selection: bool,
    mod_has_selection: bool,
    lang: Lang,
) -> Vec<PanelItem> {
    let mut list: Vec<PanelItem> = items_for(tab, backup_has_selection, mod_has_selection)
        .into_iter()
        .map(|item| PanelItem {
            key: item.key.label(),
            desc: item.desc.get(lang).to_owned(),
            action: PanelAction::Action(item.action),
        })
        .collect();
    for entry in keys::space_bindings() {
        let (key, desc, action) = match entry {
            keys::SpaceEntry::Action { key, desc, action } => {
                (key, desc.get(lang).to_owned(), PanelAction::Action(action))
            }
            keys::SpaceEntry::Submenu { key, desc, chord } => {
                (key, desc.get(lang).to_owned(), PanelAction::Key(chord))
            }
        };
        if list.iter().any(|item| item.key == key) {
            continue;
        }
        list.push(PanelItem { key, desc, action });
    }
    list
}

/// 解析当前页签的菜单按键；命中返回动作
pub(crate) fn resolve(tab: Tab, chord: Chord) -> Option<Action> {
    items(tab)
        .iter()
        .find(|item| item.key == chord)
        .map(|item| item.action)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locale::Lang;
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
                if let Resolve::Execute(global) = keys::resolve(Mode::Normal, &[], item.key) {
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
            Some(Action::Run(ActionId::ServerStart))
        ));
        assert!(matches!(
            resolve(Tab::Backups, k('c')),
            Some(Action::Run(ActionId::ServerBackupCreate))
        ));
        assert!(matches!(
            resolve(Tab::Mods, k('f')),
            Some(Action::Run(ActionId::ServerModFix))
        ));
        assert!(matches!(
            resolve(Tab::Mods, k('b')),
            Some(Action::OpenModHomepage)
        ));
        assert!(matches!(
            resolve(Tab::Servers, k('e')),
            Some(Action::Run(ActionId::ServerProps))
        ));
        assert!(resolve(Tab::Servers, k('f')).is_none());
        for key in ['L', 'I', 'V', 'u'] {
            assert!(
                resolve(Tab::Servers, k(key)).is_none(),
                "服务器页菜单不应再提供 {key}"
            );
        }
    }

    #[test]
    fn backup_menu_uses_batch_delete_desc_when_selection_active() {
        let normal = items_for(Tab::Backups, false, false);
        let delete = normal
            .iter()
            .find(|item| item.key == k('d'))
            .expect("delete item");
        assert_eq!(delete.desc.get(Lang::Zh), "删除快照");
        let batch = items_for(Tab::Backups, true, false);
        let delete = batch
            .iter()
            .find(|item| item.key == k('d'))
            .expect("delete item");
        assert_eq!(delete.desc.get(Lang::Zh), "批量删除快照");
        assert_eq!(delete.desc.get(Lang::En), "batch delete snapshots");
    }

    #[test]
    fn action_descriptions_are_bilingual() {
        assert_eq!(ActionId::ServerModAdd.desc(Lang::Zh), "Mod：添加");
        assert_eq!(ActionId::ServerModAdd.desc(Lang::En), "mods: add");
    }

    #[test]
    fn space_bindings_are_all_visible_in_panel() {
        for tab in Tab::ALL {
            let panel = panel_items_for(*tab, false, false, Lang::Zh);
            let mut keys: Vec<String> = Vec::new();
            for item in &panel {
                assert!(
                    !keys.contains(&item.key),
                    "{tab:?} 菜单面板存在重复按键：{}",
                    item.key
                );
                keys.push(item.key.clone());
            }
            for item in items(*tab) {
                assert!(
                    keys.contains(&item.key.label()),
                    "{tab:?} 菜单面板缺少页面动作 {}",
                    item.key.label()
                );
            }
            for entry in keys::space_bindings() {
                let key = match entry {
                    keys::SpaceEntry::Action { key, .. }
                    | keys::SpaceEntry::Submenu { key, .. } => key,
                };
                assert!(keys.contains(&key), "{tab:?} 菜单面板缺少 Space 入口 {key}");
            }
        }
    }

    #[test]
    fn panel_collapses_global_submenus_to_group_key() {
        let panel = panel_items_for(Tab::Servers, false, false, Lang::Zh);
        let keys: Vec<&str> = panel.iter().map(|item| item.key.as_str()).collect();
        assert!(keys.contains(&"V"));
        for leaf in ["V t", "V s", "V c", "V z", "V h"] {
            assert!(!keys.contains(&leaf), "菜单面板不应展开二级键 {leaf}");
        }
        let view = panel
            .iter()
            .find(|item| item.key == "V")
            .expect("view submenu entry");
        assert_eq!(view.desc, "视图");
        assert!(matches!(
            view.action,
            PanelAction::Key(chord) if chord == k('V')
        ));
        let en = panel_items_for(Tab::Servers, false, false, Lang::En);
        let view = en
            .iter()
            .find(|item| item.key == "V")
            .expect("view submenu entry");
        assert_eq!(view.desc, "view");
    }
}
