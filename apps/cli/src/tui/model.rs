//! 只读视图模型：TUI 渲染所需的数据快照
//!
//! 骨架阶段先用样例数据（[`WorkspaceView::sample`]）填充，界面与交互可以完整
//! 走通。接真实数据时，只需在某个 adapter 里用 `ServerLifecycleService` 的
//! `describe` / `statuses_for` 产出同样的结构，渲染层与交互层不动。

use super::theme::StatusKind;

/// 一台服务器在列表中的一行
#[derive(Debug, Clone)]
pub(crate) struct ServerView {
    /// 服务器名（唯一）
    pub(crate) name: String,
    /// 运行状态
    pub(crate) status: StatusKind,
    /// 服务端版本（MC）
    pub(crate) version: String,
    /// 变体（fabric / forge / paper …）
    pub(crate) variant: String,
    /// 运行时长文案（如 `3h 12m`；未运行则空）
    pub(crate) uptime: String,
    /// 内存文案（如 `2.0 / 4.0 GiB`）
    pub(crate) memory: String,
    /// 在线玩家文案（如 `3 / 20`）
    pub(crate) players: String,
    /// 归属来源（`local` 或远端名）
    pub(crate) origin: String,
}

/// 控制台里的一行
#[derive(Debug, Clone)]
pub(crate) struct ConsoleLine {
    /// 时间（`HH:MM:SS`）
    pub(crate) time: String,
    /// 日志级别（INFO / WARN / ERROR …），决定着色
    pub(crate) level: LogLevel,
    /// 正文
    pub(crate) text: String,
}

/// 日志级别（用于着色，识别不到的归 `Other`）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LogLevel {
    /// 信息
    Info,
    /// 警告
    Warn,
    /// 错误
    Error,
    /// 其他（普通输出）
    Other,
}

impl LogLevel {
    /// 从原始行里粗略识别级别（骨架阶段的样例用；真实数据走解析器）
    pub(crate) fn parse(line: &str) -> Self {
        if line.contains("ERROR") || line.contains("/FATAL") {
            Self::Error
        } else if line.contains("WARN") {
            Self::Warn
        } else if line.contains("INFO") {
            Self::Info
        } else {
            Self::Other
        }
    }
}

/// 整个工作区的只读视图
#[derive(Debug, Clone, Default)]
pub(crate) struct WorkspaceView {
    /// 工作区名
    pub(crate) name: String,
    /// 服务器列表
    pub(crate) servers: Vec<ServerView>,
    /// 当前选中服务器（`servers` 下标）
    pub(crate) selected: usize,
}

impl WorkspaceView {
    /// 骨架阶段样例数据：覆盖所有状态，便于查看配色与布局
    #[cfg(test)]
    pub(crate) fn sample() -> Self {
        let servers = vec![
            ServerView {
                name: "survival".into(),
                status: StatusKind::Running,
                version: "1.20.1".into(),
                variant: "fabric".into(),
                uptime: "3h 12m".into(),
                memory: "2.4 / 4.0 GiB".into(),
                players: "3 / 20".into(),
                origin: "local".into(),
            },
            ServerView {
                name: "creative".into(),
                status: StatusKind::Running,
                version: "1.21.1".into(),
                variant: "paper".into(),
                uptime: "1d 4h".into(),
                memory: "1.1 / 2.0 GiB".into(),
                players: "0 / 30".into(),
                origin: "local".into(),
            },
            ServerView {
                name: "atm10".into(),
                status: StatusKind::Starting,
                version: "1.20.1".into(),
                variant: "neoforge".into(),
                uptime: "—".into(),
                memory: "0.6 / 8.0 GiB".into(),
                players: "—".into(),
                origin: "local".into(),
            },
            ServerView {
                name: "skyfactory".into(),
                status: StatusKind::Stopping,
                version: "1.12.2".into(),
                variant: "forge".into(),
                uptime: "12s".into(),
                memory: "0.3 / 4.0 GiB".into(),
                players: "1 / 10".into(),
                origin: "prod-box".into(),
            },
            ServerView {
                name: "modded-test".into(),
                status: StatusKind::Stopped,
                version: "1.20.1".into(),
                variant: "forge".into(),
                uptime: "—".into(),
                memory: "—".into(),
                players: "—".into(),
                origin: "local".into(),
            },
            ServerView {
                name: "pvp-arena".into(),
                status: StatusKind::Crashed,
                version: "1.20.4".into(),
                variant: "fabric".into(),
                uptime: "—".into(),
                memory: "—".into(),
                players: "—".into(),
                origin: "prod-box".into(),
            },
        ];
        Self {
            name: "main".into(),
            servers,
            selected: 0,
        }
    }

    /// 当前选中的服务器
    pub(crate) fn current(&self) -> Option<&ServerView> {
        self.servers.get(self.selected)
    }

    /// 选中项上移
    pub(crate) fn select_prev(&mut self) {
        if self.servers.is_empty() {
            return;
        }
        self.selected = if self.selected == 0 {
            self.servers.len() - 1
        } else {
            self.selected - 1
        };
    }

    /// 选中项下移
    pub(crate) fn select_next(&mut self) {
        if self.servers.is_empty() {
            return;
        }
        self.selected = (self.selected + 1) % self.servers.len();
    }
}

/// 样例控制台历史（骨架阶段）
#[cfg(test)]
pub(crate) fn sample_console(server: &str) -> Vec<ConsoleLine> {
    let raw = [
        "INFO Starting minecraft server version 1.20.1",
        "INFO Loading properties",
        "INFO Default game type: SURVIVAL",
        "INFO Generating keypair",
        "INFO Starting Minecraft server on *:25565",
        "INFO Using epoll channel type",
        "INFO Preparing level \"world\"",
        "WARN Can't keep up! Is the server overloaded? Running 2500ms behind",
        "INFO Done (7.482s)! For help, type \"help\"",
        "INFO player Alex joined the game",
        "INFO player Alex left the game",
        "ERROR Could not save chunk data: chunk not loaded",
        "INFO Saved the game",
    ];
    raw.iter()
        .enumerate()
        .map(|(i, line)| ConsoleLine {
            time: format!("12:{:02}:{:02}", 8 + i / 60, i % 60),
            level: LogLevel::parse(line),
            text: format!("[{server}] {line}"),
        })
        .collect()
}

/// 通用列表行（非 Servers 页使用：备份 / Java / 插件 / 配置 …）
#[derive(Debug, Clone)]
pub(crate) struct RowItem {
    /// 主文本
    pub(crate) title: String,
    /// 次文本（说明）
    pub(crate) detail: String,
    /// 动作目标（如快照 id / Java 路径 / 插件 id），供动作按选中行定位
    pub(crate) id: Option<String>,
}

impl RowItem {
    /// 仅文本的行（无动作目标）
    pub(crate) fn new(title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            detail: detail.into(),
            id: None,
        }
    }
}

/// 选择器候选项：展示标签 + 动作目标 id
///
/// 浮层只显示 [`Self::label`]；选中后按标签回查 id，避免把 id 拼进用户可见文本
/// 再解析回来。整合包项目 / 版本列表都复用它。
#[derive(Debug, Clone)]
pub(crate) struct ChoiceItem {
    /// 动作目标（整合包项目 ID / 版本 ID）
    pub(crate) id: String,
    /// 展示标签
    pub(crate) label: String,
}
