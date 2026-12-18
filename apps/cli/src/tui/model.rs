//! 只读视图模型：TUI 渲染所需的数据快照
//!
//! 骨架阶段先用样例数据（[`WorkspaceView::sample`]）填充，界面与交互可以完整
//! 走通。接真实数据时，只需在某个 adapter 里用 `ServerLifecycleService` 的
//! `describe` / `statuses_for` 产出同样的结构，渲染层与交互层不动。

use super::theme::StatusKind;
use crate::locale::Lang;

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
    /// 服务器目录（远端条目为空）
    pub(crate) path: String,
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
                path: "/srv/mcsup/servers/survival".into(),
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
                path: "/srv/mcsup/servers/creative".into(),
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
                path: "/srv/mcsup/servers/atm10".into(),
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
                path: "/srv/mcsup/servers/skyfactory".into(),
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
                path: "/srv/mcsup/servers/modded-test".into(),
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
                path: "/srv/mcsup/servers/pvp-arena".into(),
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

/// 服务器资源菜单项：服务器固定上下文下的二级入口
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ServerResource {
    /// 控制台
    Console,
    /// 备份
    Backups,
    /// Mod
    Mods,
}

impl ServerResource {
    /// 展示顺序
    pub(crate) const ALL: [ServerResource; 3] = [Self::Console, Self::Backups, Self::Mods];

    /// 名称
    pub(crate) const fn label(self, lang: Lang) -> &'static str {
        match self {
            Self::Console => crate::i18n::text(lang, "控制台", "console"),
            Self::Backups => crate::i18n::text(lang, "备份", "backups"),
            Self::Mods => "Mod",
        }
    }

    /// 说明
    pub(crate) const fn desc(self, lang: Lang) -> &'static str {
        match self {
            Self::Console => {
                crate::i18n::text(lang, "查看日志并输入命令", "view logs and send commands")
            }
            Self::Backups => {
                crate::i18n::text(lang, "快照、校验与恢复", "snapshots, verify and restore")
            }
            Self::Mods => crate::i18n::text(
                lang,
                "已启用 / 已停用 Mod 与检查",
                "enabled / disabled mods and checks",
            ),
        }
    }
}

/// Mod 页内部视图
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModView {
    /// 已启用（启动服务器时会生效）的 Mod
    Enabled,
    /// 已停用的 Mod（手动停用或检查阶段移入停用目录）
    Disabled,
    /// 安装阶段被过滤、从未下载的 Mod 与原因
    Uninstalled,
    /// 有风险、缺依赖或与服务器不匹配的 Mod
    Issues,
    /// 有可用更新（已检查）的 Mod
    Updates,
}

impl ModView {
    /// 视图顺序（切换循环 / 点击标签使用）
    pub(crate) const ALL: [ModView; 5] = [
        Self::Enabled,
        Self::Disabled,
        Self::Uninstalled,
        Self::Issues,
        Self::Updates,
    ];

    /// 标签
    pub(crate) const fn label(self, lang: Lang) -> &'static str {
        match self {
            Self::Enabled => crate::i18n::text(lang, "已启用", "enabled"),
            Self::Disabled => crate::i18n::text(lang, "已停用", "disabled"),
            Self::Uninstalled => crate::i18n::text(lang, "未安装", "not installed"),
            Self::Issues => crate::i18n::text(lang, "问题", "issues"),
            Self::Updates => crate::i18n::text(lang, "可更新", "updates"),
        }
    }

    /// 下一个视图
    pub(crate) fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|v| *v == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }

    /// 上一个视图
    pub(crate) fn prev(self) -> Self {
        let idx = Self::ALL.iter().position(|v| *v == self).unwrap_or(0);
        Self::ALL[(idx + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

/// Mod 风险等级（与领域 `Risk` 同构，供界面着色与筛选）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModRisk {
    /// 正常
    Ok,
    /// 需人工确认
    Review,
    /// 不可用于服务端
    Blocking,
}

impl ModRisk {
    /// 文案
    pub(crate) const fn label(self, lang: Lang) -> &'static str {
        match self {
            Self::Ok => crate::i18n::text(lang, "正常", "ok"),
            Self::Review => crate::i18n::text(lang, "待确认", "review"),
            Self::Blocking => crate::i18n::text(lang, "不可用", "blocking"),
        }
    }
}

/// 与目标服务端的适配结论（与领域 `FitVerdict` 同构）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModFit {
    /// 可用
    Installable,
    /// 判不出
    Unclear,
    /// 不匹配
    Rejected,
}

impl ModFit {
    /// 文案
    pub(crate) const fn label(self, lang: Lang) -> &'static str {
        match self {
            Self::Installable => crate::i18n::text(lang, "可用", "fits"),
            Self::Unclear => crate::i18n::text(lang, "未知", "unclear"),
            Self::Rejected => crate::i18n::text(lang, "不匹配", "mismatch"),
        }
    }
}

/// 未安装（安装阶段被过滤、从未下载）的 Mod 文件
#[derive(Debug, Clone)]
pub(crate) struct UninstalledMod {
    /// 文件名
    pub(crate) file: String,
    /// 未安装原因
    pub(crate) reason: String,
}

/// Mod 页的一行（固定服务器上下文）
#[derive(Debug, Clone)]
pub(crate) struct ModRow {
    /// 文件名（动作目标）
    pub(crate) file: String,
    /// 显示名（优先元数据名称）
    pub(crate) name: String,
    /// modid（元数据给出时）
    pub(crate) mod_id: Option<String>,
    /// mod 版本
    pub(crate) version: String,
    /// 加载器
    pub(crate) loaders: String,
    /// 目标 MC 区间
    pub(crate) mc: String,
    /// Java 要求
    pub(crate) java: Option<u32>,
    /// 风险
    pub(crate) risk: ModRisk,
    /// 与当前服务器的适配
    pub(crate) fit: Option<ModFit>,
    /// 适配说明
    pub(crate) fit_issues: Vec<String>,
    /// 缺失的必需依赖
    pub(crate) missing_deps: Vec<String>,
    /// 声明的依赖（展示用）
    pub(crate) dependencies: Vec<String>,
    /// 上游项目标识（识别后）
    pub(crate) project: Option<String>,
    /// 上游项目主页（`Modrinth` / `CurseForge`）
    pub(crate) homepage: Option<String>,
    /// 可更新的目标版本
    pub(crate) update: Option<String>,
}

impl ModRow {
    /// 是否有需要处理的问题
    pub(crate) fn has_issue(&self) -> bool {
        self.risk != ModRisk::Ok
            || !self.missing_deps.is_empty()
            || self.fit.is_some_and(|fit| fit != ModFit::Installable)
    }

    /// 是否属于某个视图
    pub(crate) fn matches_view(&self, view: ModView) -> bool {
        match view {
            ModView::Enabled => true,
            ModView::Disabled | ModView::Uninstalled => false,
            ModView::Issues => self.has_issue(),
            ModView::Updates => self.update.is_some(),
        }
    }

    /// 列表/搜索用次文本
    pub(crate) fn summary(&self, lang: Lang) -> String {
        let fit = self.fit.map_or("—", |fit| fit.label(lang));
        let mut text = format!(
            "{} · {} · {} · {}",
            self.version,
            self.loaders,
            self.risk.label(lang),
            fit
        );
        if !self.missing_deps.is_empty() {
            text.push_str(if lang == Lang::Zh {
                " · 缺 "
            } else {
                " · missing "
            });
            text.push_str(&self.missing_deps.join(", "));
        }
        if let Some(update) = &self.update {
            text.push_str(" · → ");
            text.push_str(update);
        }
        text
    }
}

/// 由上游身份生成 Mod 项目主页 URL（支持 `Modrinth` / `CurseForge`）
pub(crate) fn mod_homepage(
    source: Option<&str>,
    slug: Option<&str>,
    project_id: &str,
) -> Option<String> {
    let key = slug
        .map(str::trim)
        .filter(|slug| !slug.is_empty())
        .unwrap_or_else(|| project_id.trim());
    if key.is_empty()
        || !key
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
    {
        return None;
    }
    let source = source.unwrap_or_else(|| {
        if !project_id.trim().is_empty() && project_id.trim().chars().all(|ch| ch.is_ascii_digit())
        {
            "curseforge"
        } else {
            "modrinth"
        }
    });
    match source {
        "modrinth" => Some(format!("https://modrinth.com/mod/{key}")),
        "curseforge" => Some(format!(
            "https://www.curseforge.com/minecraft/mc-mods/{key}"
        )),
        _ => None,
    }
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

/// 样例备份快照（测试与无后端演示用）
#[cfg(test)]
pub(crate) fn sample_backups(server: &str) -> Vec<mcsup::domain::backup::SnapshotSummary> {
    use mcsup::domain::backup::{
        BackupKind, BackupScope, SnapshotId, SnapshotStatus, SnapshotSummary,
    };

    let rows = [
        (
            "20260102t093000-a1b2c3",
            Some("升级前"),
            SnapshotStatus::Complete,
            BackupKind::Incremental,
            Some("20260101t220000-d4e5f6"),
            128,
            3,
            124,
            4,
            1_048_576,
            262_144,
            true,
            1_767_349_800_i64,
        ),
        (
            "20260101t220000-d4e5f6",
            None,
            SnapshotStatus::Complete,
            BackupKind::Full,
            None,
            120,
            0,
            120,
            0,
            987_654,
            987_654,
            false,
            1_767_312_000_i64,
        ),
        (
            "20251231t180000-778899",
            Some("失败"),
            SnapshotStatus::Failed,
            BackupKind::Full,
            None,
            14,
            0,
            14,
            0,
            12_000,
            12_000,
            false,
            1_767_200_000_i64,
        ),
    ];
    rows.into_iter()
        .map(
            |(
                id,
                label,
                status,
                kind,
                parent,
                files,
                deleted,
                added,
                reused,
                total_bytes,
                added_bytes,
                server_online,
                created_at,
            )| SnapshotSummary {
                id: SnapshotId::parse(id).expect("sample snapshot id"),
                workspace_id: "main".to_owned(),
                server: server.to_owned(),
                label: label.map(str::to_owned),
                parent: parent.map(|raw| SnapshotId::parse(raw).expect("sample parent id")),
                kind,
                scope: BackupScope::all(),
                status,
                files,
                deleted,
                added,
                reused,
                total_bytes,
                added_bytes,
                server_online,
                created_at,
            },
        )
        .collect()
}

/// 备份类型展示文案
pub(crate) fn backup_kind_label(
    kind: mcsup::domain::backup::BackupKind,
    lang: Lang,
) -> &'static str {
    use mcsup::domain::backup::BackupKind;
    match kind {
        BackupKind::Full => crate::i18n::text(lang, "全量", "full"),
        BackupKind::Incremental => crate::i18n::text(lang, "增量", "incremental"),
        _ => crate::i18n::text(lang, "未知", "unknown"),
    }
}

/// 快照状态展示文案
pub(crate) fn backup_status_label(
    status: mcsup::domain::backup::SnapshotStatus,
    lang: Lang,
) -> &'static str {
    use mcsup::domain::backup::SnapshotStatus;
    match status {
        SnapshotStatus::InProgress => crate::i18n::text(lang, "备份中", "in progress"),
        SnapshotStatus::Complete => crate::i18n::text(lang, "完成", "complete"),
        SnapshotStatus::Failed => crate::i18n::text(lang, "失败", "failed"),
        _ => crate::i18n::text(lang, "未知", "unknown"),
    }
}
