//! `:` 命令注册表：名字、说明、补全与解析
//!
//! 与 [`super::keys`] 同构：命令也是一张数据表。`:` 的补全与帮助从这里派生；
//! 服务类命令解析成 [`Action::Run`]（id 形如 `server.start`），与 leader 绑定
//! 共用同一套 id，因此同一条命令无论用 leader 还是 `:` 触发，处理路径一致。
//!
//! 骨架阶段：服务命令只回「功能接线中」提示；接后端时把 `App::apply` 的
//! `Action::Run` 分支换成 service 调用即可，本表与补全不用改。

use super::keys::Action;
use crate::i18n::{BiText, bi};
use crate::locale::Lang;

/// 一条命令：`name` 是 `:` 里的写法（空格分隔），`desc` 是说明
///
/// 运行 id 由 [`id_of`] 从 `name` 派生（空格换点），与 leader 绑定保持一致。
pub(crate) struct CommandSpec {
    /// 命令名（空格分隔，如 `server start`）
    pub(crate) name: &'static str,
    /// 说明
    pub(crate) desc: BiText,
}

macro_rules! cmd {
    ($name:expr, $desc:expr) => {
        CommandSpec {
            name: $name,
            desc: $desc,
        }
    };
}

/// 全部命令（唯一事实源）
pub(crate) static COMMANDS: &[CommandSpec] = &[
    // 服务器
    cmd!(
        "server list",
        bi("刷新服务器列表", "refresh the server list")
    ),
    cmd!("server create", bi("新建服务器", "create a server")),
    cmd!(
        "server install",
        bi("安装/更换核心", "install / replace the core")
    ),
    cmd!("server start", bi("启动", "start")),
    cmd!("server stop", bi("停止", "stop")),
    cmd!("server restart", bi("重启", "restart")),
    cmd!("server status", bi("状态", "status")),
    cmd!("server console", bi("打开控制台", "open console")),
    cmd!("server send", bi("注入命令", "send a command")),
    cmd!("server logs", bi("查看日志", "view logs")),
    cmd!(
        "server props",
        bi("查看 server.properties", "show server.properties")
    ),
    cmd!("server set", bi("设置服务属性", "set server properties")),
    cmd!("server remove", bi("删除（危险）", "remove (dangerous)")),
    cmd!(
        "server link",
        bi("链接外部目录", "link an external directory")
    ),
    cmd!("server version", bi("版本信息", "version info")),
    // 备份
    cmd!("server backup create", bi("创建备份", "create a backup")),
    cmd!("server backup list", bi("备份列表", "list backups")),
    cmd!(
        "server backup restore",
        bi("恢复（危险）", "restore (dangerous)")
    ),
    cmd!(
        "server backup delete",
        bi("删除快照（危险）", "delete a snapshot (dangerous)")
    ),
    cmd!("server backup verify", bi("校验快照", "verify a snapshot")),
    cmd!(
        "server backup prune",
        bi("清理旧快照（危险）", "prune old snapshots (dangerous)")
    ),
    // Mod
    cmd!("server mod list", bi("Mod 列表", "mod list")),
    cmd!("server mod add", bi("添加 Mod", "add a mod")),
    cmd!("server mod remove", bi("移除 Mod", "remove a mod")),
    cmd!("server mod disable", bi("停用 Mod", "disable a mod")),
    cmd!("server mod update", bi("更新 Mod", "update mods")),
    cmd!("server mod outdated", bi("可更新项", "pending updates")),
    cmd!("server mod fix", bi("修复 Mod", "fix mods")),
    // Java / Remote / Workspace / Plugin / Config / 平台
    cmd!("java list", bi("Java 列表", "java list")),
    cmd!("java scan", bi("扫描 Java", "scan for Java")),
    cmd!("java install", bi("安装 Java", "install Java")),
    cmd!("java uninstall", bi("卸载 Java", "uninstall Java")),
    cmd!("remote list", bi("远端列表", "remote list")),
    cmd!("remote connect", bi("连接远端", "connect a remote")),
    cmd!("remote reconnect", bi("重连远端", "reconnect a remote")),
    cmd!("remote status", bi("远端状态", "remote status")),
    cmd!("remote ping", bi("远端 ping", "ping a remote")),
    cmd!("remote disconnect", bi("断开远端", "disconnect a remote")),
    cmd!("remote revoke", bi("撤销远端", "revoke a remote")),
    cmd!("remote serve", bi("启动 serve 端", "start the serve side")),
    cmd!("workspace init", bi("初始化工作区", "init a workspace")),
    cmd!("workspace list", bi("工作区列表", "workspace list")),
    cmd!("workspace use", bi("切换工作区", "switch workspace")),
    cmd!("workspace remove", bi("删除工作区", "remove a workspace")),
    cmd!("workspace doctor", bi("工作区体检", "workspace doctor")),
    cmd!("plugin list", bi("插件列表", "plugin list")),
    cmd!("plugin install", bi("安装插件", "install a plugin")),
    cmd!("plugin update", bi("更新插件", "update a plugin")),
    cmd!("plugin rollback", bi("回滚插件", "roll back a plugin")),
    cmd!("plugin verify", bi("校验插件", "verify a plugin")),
    cmd!("plugin logs", bi("插件日志", "plugin logs")),
    cmd!("plugin enable", bi("启用插件", "enable a plugin")),
    cmd!("plugin disable", bi("停用插件", "disable a plugin")),
    cmd!("plugin status", bi("插件状态", "plugin status")),
    cmd!("config show", bi("查看配置", "show config")),
    cmd!("config set", bi("设置配置", "set config")),
    cmd!("config unset", bi("重置配置", "unset config")),
    cmd!("config edit", bi("编辑配置", "edit config")),
    cmd!("doctor", bi("平台体检", "platform doctor")),
    cmd!("version", bi("版本信息", "version info")),
    cmd!("update", bi("升级自身", "upgrade mcsup")),
];

/// 由命令名派生运行 id（空格换点），与 leader 绑定一致
pub(crate) fn id_of(name: &str) -> String {
    name.replace(' ', ".")
}

/// 运行 id 的说明（`Action::Run` 展示用）
pub(crate) fn desc_of(id: &str, lang: Lang) -> Option<&'static str> {
    COMMANDS
        .iter()
        .find(|c| id_of(c.name) == id)
        .map(|c| c.desc.get(lang))
}

/// `:` 解析结果
/// TUI 本地命令（不涉及后端，直接在界面内生效）
pub(crate) enum LocalCmd {
    /// 主题：空 = 显示当前，`next` = 循环，其余 = 按名切换
    Theme(String),
    /// 状态栏回显
    Echo(String),
    /// 清空控制台显示
    Clear,
    /// 刷新当前面板
    Reload,
    /// 排序：空 = 循环，其余 = 按 key
    Sort(String),
    /// 角落通知组件配置：`br|tr|bl|tl` 切角落，`width <n>` 设最大宽度，`border on|off`，
    /// 空 = 显示当前配置
    Notice(String),
}

/// `:` 解析结果
pub(crate) enum Parsed {
    /// TUI 本地动作
    Action(Action),
    /// TUI 本地命令（带参数）
    Local(LocalCmd),
    /// 服务命令（运行 id，如 `server.start`）
    Run(String),
    /// 未识别
    Unknown(String),
}

/// 解析 `:` 输入
///
/// 先处理 TUI 本地命令，再匹配最长的服务命令名（允许后跟参数）。未知返回
/// [`Parsed::Unknown`]，把输入原样回显到状态栏，而不是静默吞掉。
pub(crate) fn parse(line: &str) -> Parsed {
    let line = line.trim();
    if line.is_empty() {
        return Parsed::Action(Action::Hint(bi("空命令", "empty command")));
    }
    match line {
        "q" | "quit" | "qa" => return Parsed::Action(Action::Quit),
        "help" => return Parsed::Action(Action::ToggleHelp),
        "keymap" => return Parsed::Action(Action::ToggleKeymap),
        _ => {}
    }
    if let Some(rest) = arg_after(line, "theme") {
        return Parsed::Local(LocalCmd::Theme(rest.to_owned()));
    }
    if let Some(rest) = arg_after(line, "echo") {
        return Parsed::Local(LocalCmd::Echo(rest.to_owned()));
    }
    if let Some(rest) = arg_after(line, "sort") {
        return Parsed::Local(LocalCmd::Sort(rest.to_owned()));
    }
    if let Some(rest) = arg_after(line, "notice") {
        return Parsed::Local(LocalCmd::Notice(rest.to_owned()));
    }
    if line == "clear" {
        return Parsed::Local(LocalCmd::Clear);
    }
    if line == "w" || line == "reload" {
        return Parsed::Local(LocalCmd::Reload);
    }
    let mut best: Option<&'static str> = None;
    for c in COMMANDS {
        let matches = line == c.name
            || (line.starts_with(c.name) && line.as_bytes().get(c.name.len()) == Some(&b' '));
        if matches && best.is_none_or(|b| c.name.len() > b.len()) {
            best = Some(c.name);
        }
    }
    match best {
        Some(name) => Parsed::Run(id_of(name)),
        None => Parsed::Unknown(line.to_owned()),
    }
}

/// 取命令后的参数：`line == kw` 或 `line` 以 `kw ` 开头时返回其后的文本
fn arg_after<'a>(line: &'a str, kw: &str) -> Option<&'a str> {
    if line == kw {
        Some("")
    } else {
        line.strip_prefix(kw)
            .filter(|rest| rest.starts_with(' '))
            .map(str::trim)
    }
}

/// 补全：返回以 `input` 开头的命令名与说明
pub(crate) fn complete(input: &str, lang: Lang) -> Vec<(&'static str, &'static str)> {
    let needle = input.trim();
    COMMANDS
        .iter()
        .filter(|c| c.name.starts_with(needle))
        .map(|c| (c.name, c.desc.get(lang)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_service_command_to_run() {
        match parse("server start survival") {
            Parsed::Run(id) => assert_eq!(id, "server.start"),
            _ => panic!("expected Run"),
        }
    }

    #[test]
    fn parses_local_quit() {
        assert!(matches!(parse("q"), Parsed::Action(Action::Quit)));
        assert!(matches!(parse("quit"), Parsed::Action(Action::Quit)));
    }

    #[test]
    fn unknown_command_is_unknown() {
        assert!(matches!(parse("frobnicate"), Parsed::Unknown(_)));
    }

    #[test]
    fn completion_matches_prefix() {
        let hits = complete("server st", Lang::Zh);
        assert!(hits.iter().any(|(n, _)| *n == "server start"));
        assert!(hits.iter().any(|(n, _)| *n == "server status"));
    }
}
