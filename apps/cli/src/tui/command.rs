//! `:` 命令注册表：名字、说明、补全与解析
//!
//! 与 [`super::keys`] 同构：命令也是一张数据表。`:` 的补全与帮助从这里派生；
//! 服务类命令解析成 [`Action::Run`]（id 形如 `server.start`），与 leader 绑定
//! 共用同一套 id，因此同一条命令无论用 leader 还是 `:` 触发，处理路径一致。
//!
//! 骨架阶段：服务命令只回「功能接线中」提示；接后端时把 `App::apply` 的
//! `Action::Run` 分支换成 service 调用即可，本表与补全不用改。

use super::keys::Action;

/// 一条命令：`name` 是 `:` 里的写法（空格分隔），`desc` 是说明
///
/// 运行 id 由 [`id_of`] 从 `name` 派生（空格换点），与 leader 绑定保持一致。
pub(crate) struct CommandSpec {
    /// 命令名（空格分隔，如 `server start`）
    pub(crate) name: &'static str,
    /// 说明
    pub(crate) desc: &'static str,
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
    cmd!("server list", "刷新服务器列表"),
    cmd!("server create", "新建服务器"),
    cmd!("server install", "安装/更换核心"),
    cmd!("server start", "启动"),
    cmd!("server stop", "停止"),
    cmd!("server restart", "重启"),
    cmd!("server status", "状态"),
    cmd!("server console", "打开控制台"),
    cmd!("server send", "注入命令"),
    cmd!("server logs", "查看日志"),
    cmd!("server props", "查看 server.properties"),
    cmd!("server set", "设置服务属性"),
    cmd!("server remove", "删除（危险）"),
    cmd!("server link", "链接外部目录"),
    cmd!("server version", "版本信息"),
    // 备份
    cmd!("server backup create", "创建备份"),
    cmd!("server backup list", "备份列表"),
    cmd!("server backup restore", "恢复（危险）"),
    cmd!("server backup delete", "删除快照（危险）"),
    cmd!("server backup verify", "校验快照"),
    cmd!("server backup prune", "清理旧快照（危险）"),
    // Mod
    cmd!("server mod list", "Mod 列表"),
    cmd!("server mod add", "添加 Mod"),
    cmd!("server mod remove", "移除 Mod"),
    cmd!("server mod disable", "停用 Mod"),
    cmd!("server mod update", "更新 Mod"),
    cmd!("server mod outdated", "可更新项"),
    cmd!("server mod fix", "修复 Mod"),
    // Java / Remote / Workspace / Plugin / Config / 平台
    cmd!("java list", "Java 列表"),
    cmd!("java scan", "扫描 Java"),
    cmd!("java install", "安装 Java"),
    cmd!("java uninstall", "卸载 Java"),
    cmd!("remote list", "远端列表"),
    cmd!("remote connect", "连接远端"),
    cmd!("remote reconnect", "重连远端"),
    cmd!("remote status", "远端状态"),
    cmd!("remote ping", "远端 ping"),
    cmd!("remote disconnect", "断开远端"),
    cmd!("remote revoke", "撤销远端"),
    cmd!("remote serve", "启动 serve 端"),
    cmd!("workspace init", "初始化工作区"),
    cmd!("workspace list", "工作区列表"),
    cmd!("workspace use", "切换工作区"),
    cmd!("workspace remove", "删除工作区"),
    cmd!("workspace doctor", "工作区体检"),
    cmd!("plugin list", "插件列表"),
    cmd!("plugin install", "安装插件"),
    cmd!("plugin update", "更新插件"),
    cmd!("plugin rollback", "回滚插件"),
    cmd!("plugin verify", "校验插件"),
    cmd!("plugin logs", "插件日志"),
    cmd!("plugin enable", "启用插件"),
    cmd!("plugin disable", "停用插件"),
    cmd!("plugin status", "插件状态"),
    cmd!("config show", "查看配置"),
    cmd!("config set", "设置配置"),
    cmd!("config unset", "重置配置"),
    cmd!("config edit", "编辑配置"),
    cmd!("doctor", "平台体检"),
    cmd!("version", "版本信息"),
    cmd!("update", "升级自身"),
];

/// 由命令名派生运行 id（空格换点），与 leader 绑定一致
pub(crate) fn id_of(name: &str) -> String {
    name.replace(' ', ".")
}

/// 运行 id 的说明（`Action::Run` 展示用）
pub(crate) fn desc_of(id: &str) -> Option<&'static str> {
    COMMANDS
        .iter()
        .find(|c| id_of(c.name) == id)
        .map(|c| c.desc)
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
        return Parsed::Action(Action::Hint("空命令"));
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
pub(crate) fn complete(input: &str) -> Vec<(&'static str, &'static str)> {
    let needle = input.trim();
    COMMANDS
        .iter()
        .filter(|c| c.name.starts_with(needle))
        .map(|c| (c.name, c.desc))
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
        let hits = complete("server st");
        assert!(hits.iter().any(|(n, _)| *n == "server start"));
        assert!(hits.iter().any(|(n, _)| *n == "server status"));
    }
}
