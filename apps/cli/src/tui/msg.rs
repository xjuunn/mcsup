//! 后台任务回填到 UI 的消息
//!
//! TUI 事件循环是阻塞的，异步 service（mods.list、安装、备份…）在后台 tokio 任务里
//! 跑，完成后通过 [`std::sync::mpsc`] 发一条 [`Msg`]，主循环每次 `tick` 排空。

use super::data::StartResult;
use super::model::{ChoiceItem, ConsoleLine, ModRow, UninstalledMod};
use super::notice::{Level, Notice};
use super::theme::StatusKind;
use mcsup::domain::backup::{RetentionInput, SnapshotSummary};
use mcsup::service::PruneOutcome;

/// 插件安装 / 更新的动作（界面按语言渲染）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PluginVerb {
    /// 安装
    Install,
    /// 更新
    Update,
}

/// 后台状态刷新回填的一台服务器
#[derive(Debug, Clone)]
pub(crate) struct StatusUpdate {
    /// 服务器名（与视图中的 `ServerView::name` 一致）
    pub(crate) name: String,
    /// 实时运行状态
    pub(crate) status: StatusKind,
    /// 运行时长文案
    pub(crate) uptime: String,
}

/// 一条后台消息
pub(crate) enum Msg {
    /// 后台采集的服务器实时状态（非阻塞刷新结果）
    Statuses(Vec<StatusUpdate>),
    /// 角落看板更新：后台任务 / 任意页面把一条通知快照发来，主循环交给
    /// [`NoticeBoard`] 接管。同一 `key` 的多条消息按到达顺序覆盖。
    ///
    /// [`NoticeBoard`]: super::notice::NoticeBoard
    Notice(Notice),
    /// 结束一条进行中的任务：转为「成功 / 失败」瞬时消息并短暂停留（保留标题 /
    /// 主体，仅改终态，比重新发整快照更稳妥）
    NoticeFinish {
        /// 任务标识
        key: String,
        /// 标题（任务不存在时补建用）
        title: String,
        /// 终态级别（成功 / 失败 / 警告 / 信息）
        level: Level,
        /// 结束详情（如失败原因）
        detail: String,
    },
    /// 某台服务器的 Mod 列表加载完成（`error` 非空表示读取失败）
    Mods {
        /// 服务器名
        server: String,
        /// 已启用 Mod 行
        rows: Vec<ModRow>,
        /// 已停用 Mod 行
        disabled: Vec<ModRow>,
        /// 未安装（安装阶段被过滤、从未下载）的文件与原因
        uninstalled: Vec<UninstalledMod>,
        /// 失败原因
        error: Option<String>,
    },
    /// 某台服务器的备份快照加载完成（`error` 非空表示读取失败）
    Backups {
        /// 服务器名
        server: String,
        /// 快照列表（最新在前）
        snapshots: Vec<SnapshotSummary>,
        /// 失败原因
        error: Option<String>,
    },
    /// 清理预览（dry-run）完成
    BackupPrunePreview {
        /// 服务器名
        server: String,
        /// 请求时使用的保留策略
        retention: RetentionInput,
        /// 预览结果或失败原因
        result: Result<PruneOutcome, String>,
    },
    /// 后台动作完成（备份 / 校验等），回填一条提示并刷新当前页
    Toast(String),
    /// 后台动作完成并改变了工作区 / 服务器 / 远端列表：提示并整体刷新
    Refreshed(String),
    /// 控制台日志刷新（`lines` 为 `None` 表示读取失败，保留旧内容）
    Console {
        /// 服务器名（与当前选中比较，避免切换后串台）
        server: String,
        /// 最新日志尾部
        lines: Option<Vec<ConsoleLine>>,
    },
    /// 控制台日志增量追加（仅新增行；贴底时跟随，向上滚动时保持阅读位置）
    ConsoleAppend {
        /// 服务器名（与当前选中比较，避免切换后串台）
        server: String,
        /// 本次新增的日志行（可为空，用于结束「刷新中」状态）
        lines: Vec<ConsoleLine>,
    },
    /// 后台读取完成的长文本，打开只读信息浮层（`error` 非空时只提示）
    Info {
        /// 标题
        title: String,
        /// 正文
        body: String,
        /// 失败原因
        error: Option<String>,
    },
    /// 新建 / 安装服务器完成：回填提示并重新读取服务器列表
    Created(String),
    /// 服务器已在注册表登记，但安装可能仍在进行：立即重读列表，让新行出现，
    /// 从而在安装期间就能显示加载态（否则要等安装结束才看得到这台服务器）
    WorkspaceReload,
    /// 建服：某变体的版本列表就绪（`error` 非空表示拉取失败）
    Versions {
        /// 对应变体
        variant: String,
        /// 版本 id 列表
        versions: Vec<String>,
        /// 失败原因
        error: Option<String>,
    },
    /// 建服：整合包搜索结果就绪（`error` 非空表示拉取失败）
    Modpacks {
        /// 整合包来源名
        source: String,
        /// 搜索关键词（`None` 表示推荐列表）
        keyword: Option<String>,
        /// 当前页（0 起）
        page: usize,
        /// 每页条数
        page_size: usize,
        /// 匹配总数
        total: u64,
        /// 结果项
        items: Vec<ChoiceItem>,
        /// 失败原因
        error: Option<String>,
    },
    /// 建服：整合包版本列表就绪
    ModpackVersions {
        /// 整合包来源名
        source: String,
        /// 项目 ID
        project: String,
        /// 版本选项
        items: Vec<ChoiceItem>,
        /// 失败原因
        error: Option<String>,
    },
    /// Mod 修复计划就绪（`error` 非空表示分析失败）
    ModFixPlanned {
        /// 服务器名
        server: String,
        /// 计划摘要（确认浮层展示）
        summary: String,
        /// 失败原因
        error: Option<String>,
    },
    /// Mod 添加计划就绪（`error` 非空表示分析失败）
    ModAddPlanned {
        /// 服务器名
        server: String,
        /// 计划摘要（确认浮层展示）
        summary: String,
        /// 失败原因
        error: Option<String>,
    },
    /// Mod 更新计划就绪（`error` 非空表示检查失败）
    ModUpdatePlanned {
        /// 服务器名
        server: String,
        /// 计划摘要（确认浮层展示）
        summary: String,
        /// 失败原因
        error: Option<String>,
    },
    /// 插件安装 / 更新完成（`error` 非空表示失败）
    PluginInstalled {
        /// 插件 id
        id: String,
        /// 当前版本
        version: String,
        /// 待授权能力（展示标签 + 能力名 id）
        pending: Vec<ChoiceItem>,
        /// 动作：安装 / 更新
        verb: PluginVerb,
        /// 插件是否声明了安装向导配置（TUI 不执行 setup，需提示用户）
        setup: bool,
        /// 失败原因
        error: Option<String>,
    },
    /// 后台启动 / 重启完成
    StartDone {
        /// 服务器名
        name: String,
        /// 是否重启（决定「正在重启」文案）
        restarting: bool,
        /// 启动结果
        result: StartResult,
    },
    /// 后台停止完成
    StopDone {
        /// 服务器名
        name: String,
        /// 成功提示或失败原因
        result: Result<String, String>,
    },
    /// 远端探测完成（确认指纹前）
    RemoteProbed {
        /// 归一后的目标地址
        target: String,
        /// 解析后的远端名
        name: String,
        /// 配对码
        code: String,
        /// 是否只读
        read_only: bool,
        /// 证书指纹
        fingerprint: String,
        /// 对端名称
        server_name: String,
        /// 对端版本
        agent_version: String,
        /// 失败原因
        error: Option<String>,
    },
}
