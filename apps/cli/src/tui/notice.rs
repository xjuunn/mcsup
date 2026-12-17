//! 右下角统一提示 / 状态 / 进度组件（`NoticeBoard`）
//!
//! 这是 TUI 屏幕**角落**唯一的浮层表面，集中承载三类信息：
//!
//! - **进度条**：下载 / 安装 / 备份等耗时任务，有字节进度时画定长条，未知总量时
//!   画脉冲条，并显示当前步骤；
//! - **加载状态**：进行中但无进度（如运行安装器）显示 spinner + 文案；
//! - **提示 / 状态文本**：成功 / 信息 / 警告 / 错误消息。瞬时提示短暂停留后自动
//!   消失，持久状态一直显示直到被替换或清除。
//!
//! # 为什么要统一
//!
//! 后台任务可能来自任意页面（服务器安装、Java 安装、备份、插件…）。如果每个
//! 功能各自在屏幕角画进度条，多个任务同时跑就会互相覆盖、闪烁。所以规定：
//! **所有「右下角」信息都必须登记到本看板，渲染层只认 [`NoticeBoard`]**，
//! 绝不在此之外另画角标浮层。见 `docs/tui.md` 的「右下角提示 / 状态 / 进度
//! 组件」一节。
//!
//! # 仲裁：优先级 + FIFO，而不是纯队列
//!
//! 角落只有一个，多个 [`Notice`] 争用时必须有序展示、绝不叠放。纯 FIFO 有个
//! 致命问题：一个跑几分钟的安装在队首，期间用户触发的「已删除快照」瞬时提示会
//! 一直排在后面看不到。因此按**优先级**仲裁（[`NoticeKind::priority`]）：
//!
//! ```text
//! 错误消息 > 警告消息 > 成功消息 > 信息消息 > 进行中任务
//! ```
//!
//! 同优先级按进入顺序 FIFO（[`NoticeBoard::active`]）。瞬时消息显示一小段时间
//! 后自动过期，过期后让位给进行中的任务——提示不会长期霸占，也不会被长任务饿死。
//!
//! # 扩展与自定义
//!
//! - 新增一种通知形态：在 [`NoticeKind`] 加一个变体，并在渲染层 [`notice_panel`]
//!   补一个分支即可，仲裁 / 过期 / 队列都自动复用。
//! - 常用外观与节奏通过 [`NoticeConfig`] 配置（角落位置、最大宽度、是否画边框、
//!   面板标题、是否显示标题 / 详情、spinner 帧与动画节拍），由 [`NoticeBoard`]
//!   持有，用 [`NoticeBoard::with_config`] 注入。
//!
//! # 线程模型
//!
//! 看板由主线程独占，后台线程只经 [`Msg`](super::msg::Msg) 投递快照；状态迁移
//! 只在主线程发生，因此无需锁、无竞态。动画帧由主线程每帧 [`NoticeBoard::advance`]
//! 推进。
//!
//! [`notice_panel`]: crate::tui::widgets::notice_panel

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// 屏幕角落
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[allow(dead_code)] // 组件对外契约：支持四角，当前默认右下
pub(crate) enum Corner {
    /// 右下（默认，最不干扰阅读）
    #[default]
    BottomRight,
    /// 右上
    TopRight,
    /// 左下
    BottomLeft,
    /// 左上
    TopLeft,
}

/// 通知组件的外观与节奏配置（全局一份，`NoticeBoard` 持有）
///
/// 全部字段都有合理默认值，构造 [`NoticeConfig::default`] 后按需覆盖即可；这是
/// 「常用自定义配置」的唯一入口，避免散落在渲染层各写魔法数。
#[derive(Debug, Clone)]
pub(crate) struct NoticeConfig {
    /// 显示在哪个角落
    pub(crate) corner: Corner,
    /// 面板最大宽度（列）；窄屏仍会自适应收窄
    pub(crate) max_width: u16,
    /// 是否画边框（无边框更轻，适合极简风格）
    pub(crate) border: bool,
    /// 面板标题（画边框时显示在左上角）
    pub(crate) panel_title: String,
    /// 是否显示标题行（任务名 / 消息主文）
    pub(crate) show_title: bool,
    /// 是否显示详情行（进度任务的步骤 / 消息正文）
    pub(crate) show_detail: bool,
    /// spinner 动画帧
    pub(crate) spinner_frames: &'static [&'static str],
    /// 动画节拍（多久换一帧 / 推进一次）
    pub(crate) tick: Duration,
}

impl Default for NoticeConfig {
    fn default() -> Self {
        Self {
            corner: Corner::default(),
            max_width: 50,
            border: true,
            panel_title: String::new(),
            show_title: true,
            show_detail: true,
            spinner_frames: &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"],
            tick: Duration::from_millis(100),
        }
    }
}

/// 消息 / 状态的级别（决定图标、颜色与停留时长）
///
/// `Info` / `Warning` 目前未在具体流程里使用，但属于组件对外契约：提示 / 状态
/// 的完整谱系要一次给全，调用方与扩展点直接选用，不需要每次都来改枚举。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum Level {
    /// 普通信息
    Info,
    /// 成功
    Success,
    /// 警告
    Warning,
    /// 错误
    Error,
}

impl Level {
    /// 瞬时消息的停留时长：错误 / 警告更久，给用户反应时间
    const fn hold(self) -> Duration {
        match self {
            Self::Error => Duration::from_millis(2800),
            Self::Warning => Duration::from_millis(2200),
            Self::Success | Self::Info => Duration::from_millis(1600),
        }
    }
}

/// 一条通知的内容形态
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NoticeKind {
    /// 进行中的任务：`total` 为 `Some` 画定长进度条，`None` 画脉冲条（加载态）
    Progress {
        /// 已处理字节 / 条目数
        done: u64,
        /// 总量；`None` 表示未知（脉冲条）
        total: Option<u64>,
    },
    /// 消息 / 状态：级别决定图标与颜色；`transient` 为真则短暂停留后自动消失，
    /// 为假表示持久状态（一直显示直到被替换或清除）
    Message {
        /// 级别
        level: Level,
        /// 是否瞬时（自动消失）
        transient: bool,
    },
}

impl NoticeKind {
    /// 仲裁优先级：数值越大越优先占据角落
    ///
    /// 消息高于进行中任务，确保瞬时提示不会被长任务饿死；同类消息按级别细分。
    const fn priority(&self) -> u8 {
        match self {
            Self::Message { level, .. } => match level {
                Level::Error => 110,
                Level::Warning => 100,
                Level::Success => 90,
                Level::Info => 80,
            },
            Self::Progress { .. } => 60,
        }
    }

    /// 是否进行中的任务（决定排队角标 / 列表加载态）
    const fn is_progress(&self) -> bool {
        matches!(self, Self::Progress { .. })
    }
}

/// 角落的一条通知快照（后台线程发来，主线程接管）
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Notice {
    /// 稳定标识（同 key 多次更新合并为一条）
    pub(crate) key: String,
    /// 关联主体（服务器名等）；列表项据此显示加载态，`None` 表示全局任务
    pub(crate) subject: Option<String>,
    /// 展示标题（服务器名 / 插件 id / 消息主文）
    pub(crate) title: String,
    /// 详情 / 当前步骤（进度任务的阶段，或消息正文）
    pub(crate) detail: String,
    /// 内容形态
    pub(crate) kind: NoticeKind,
}

impl Notice {
    /// 一条进行中的任务（初始：无字节进度 → 脉冲条 / 加载态）
    pub(crate) fn progress(
        key: impl Into<String>,
        title: impl Into<String>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            key: key.into(),
            subject: None,
            title: title.into(),
            detail: detail.into(),
            kind: NoticeKind::Progress {
                done: 0,
                total: None,
            },
        }
    }

    /// 一条消息 / 状态（`transient` 为真即瞬时提示，为假即持久状态）
    ///
    /// 组件对外的统一入口之一：任何页面要弹提示 / 挂状态都走这里（持久状态靠
    /// [`NoticeBoard::finish`] 之外的方式撤下时，用消息 key 覆盖或由调用方重建）。
    #[allow(dead_code)] // 对外契约：当前仅测试与 future 页面使用，保持 API 完整
    pub(crate) fn message(
        key: impl Into<String>,
        title: impl Into<String>,
        detail: impl Into<String>,
        level: Level,
        transient: bool,
    ) -> Self {
        Self {
            key: key.into(),
            subject: None,
            title: title.into(),
            detail: detail.into(),
            kind: NoticeKind::Message { level, transient },
        }
    }

    /// 设置关联主体（消费型构造，返回自身）
    #[must_use]
    pub(crate) fn with_subject(mut self, subject: impl Into<String>) -> Self {
        self.subject = Some(subject.into());
        self
    }

    /// 设置字节进度（消费型构造，返回自身；非进度任务忽略）
    #[must_use]
    pub(crate) fn with_bytes(mut self, done: u64, total: Option<u64>) -> Self {
        if matches!(self.kind, NoticeKind::Progress { .. }) {
            self.kind = NoticeKind::Progress { done, total };
        }
        self
    }

    /// 是否进行中的任务
    pub(crate) fn is_progress(&self) -> bool {
        self.kind.is_progress()
    }

    /// 完成度百分比（0–100）；仅定长进度有值
    pub(crate) fn percent(&self) -> Option<u16> {
        let NoticeKind::Progress { done, total } = &self.kind else {
            return None;
        };
        let total = (*total)?;
        if total == 0 {
            return None;
        }
        let done = (*done).min(total);
        Some(u16::try_from(done.saturating_mul(100) / total).unwrap_or(100))
    }
}

/// 进度条平滑系数：每帧把显示比例向目标逼近该比例（约数帧内收敛）
const PROGRESS_EASE: f64 = 0.35;
/// 脉冲条相位推进节拍（约 20 帧/秒，与 spinner 帧解耦）
const PULSE_TICK: Duration = Duration::from_millis(50);

/// 看板内的一条（带过期时间）
#[derive(Debug, Clone)]
struct Entry {
    notice: Notice,
    /// 过期时刻：瞬时消息有值，进行中任务与持久状态为 `None`
    deadline: Option<Instant>,
    /// 定长进度的「平滑显示比例」(`0.0..=1.0`)，每帧向目标比例逼近；
    /// 非定长进度 / 消息为 `None`
    shown: Option<f64>,
}

impl Entry {
    /// 目标进度比例：仅定长进度有值
    fn target_ratio(&self) -> Option<f64> {
        ratio_of(&self.notice)
    }
}

/// 计算通知的目标进度比例（`0.0..=1.0`）：仅定长进度有值
#[allow(clippy::cast_precision_loss)] // 比例展示精度远低于 u64 上限
fn ratio_of(notice: &Notice) -> Option<f64> {
    let NoticeKind::Progress {
        done,
        total: Some(total),
    } = &notice.kind
    else {
        return None;
    };
    if *total == 0 {
        return None;
    }
    Some((*done).min(*total) as f64 / *total as f64)
}

/// 角落统一看板
///
/// 主线程独占；后台经 [`Msg`](super::msg::Msg) 输入。所有方法都是内存状态迁移，
/// 不接触终端，可单测。
#[derive(Debug, Default)]
pub(crate) struct NoticeBoard {
    /// 按进入顺序保存；展示者由优先级决定，见 [`Self::active`]
    entries: VecDeque<Entry>,
    /// spinner 动画帧序号（按 `config.tick` 推进）
    frame: u64,
    /// 上次推进 spinner 帧的时刻
    last_tick: Option<Instant>,
    /// 脉冲条相位（按更快的固定节拍推进，让不定长动画更流畅）
    pulse: u64,
    /// 上次推进脉冲相位的时刻
    last_pulse: Option<Instant>,
    /// 外观与节奏配置
    config: NoticeConfig,
}

impl NoticeBoard {
    /// 新建空看板（默认配置）
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// 当前配置（渲染层读取）
    pub(crate) fn config(&self) -> &NoticeConfig {
        &self.config
    }

    /// 替换配置（运行时调整外观）
    #[allow(dead_code)] // 组件对外契约：供页面或配置入口调整外观
    pub(crate) fn set_config(&mut self, config: NoticeConfig) {
        self.config = config;
    }

    /// 登记或更新一条通知
    ///
    /// - 不存在：追加到队尾（同优先级时先到先展示，不插队）
    /// - 已存在：就地更新，**保持原位置**，避免进度刷新把任务顶到最前
    ///
    /// 瞬时消息在此计算过期时刻；同一瞬时消息重复更新不延长其生命周期。
    pub(crate) fn upsert(&mut self, notice: Notice) {
        let target = ratio_of(&notice);
        let deadline = Self::deadline_for(&notice, None);
        if let Some(entry) = self.entries.iter_mut().find(|e| e.notice.key == notice.key) {
            // 保留已有的瞬时消息截止时刻，避免每次刷新重置计时
            entry.deadline = Self::deadline_for(&notice, entry.deadline);
            // 保留当前显示比例，让进度条平滑过渡到新目标（避免瞬间跳变）；
            // 新出现的定长进度直接落在目标；转为非定长 / 消息则清除
            entry.shown = match (entry.shown, target) {
                (Some(shown), Some(_)) => Some(shown),
                (None, Some(target)) => Some(target),
                _ => None,
            };
            entry.notice = notice;
            return;
        }
        self.entries.push_back(Entry {
            notice,
            deadline,
            shown: target,
        });
    }

    /// 结束一条进行中的任务：转为「成功 / 失败…」瞬时消息并短暂停留
    ///
    /// 任务不存在时（极少见：首个事件前就失败）补建一条，保证失败不被静默吞掉。
    pub(crate) fn finish(&mut self, key: &str, title: &str, level: Level, detail: &str) {
        let deadline = Some(Instant::now() + level.hold());
        if let Some(entry) = self.entries.iter_mut().find(|e| e.notice.key == key) {
            entry.notice.kind = NoticeKind::Message {
                level,
                transient: true,
            };
            if !detail.is_empty() {
                detail.clone_into(&mut entry.notice.detail);
            }
            entry.deadline = deadline;
            entry.shown = None;
            return;
        }
        let notice = Notice {
            key: key.to_owned(),
            subject: None,
            title: title.to_owned(),
            detail: detail.to_owned(),
            kind: NoticeKind::Message {
                level,
                transient: true,
            },
        };
        self.entries.push_back(Entry {
            notice,
            deadline,
            shown: None,
        });
    }

    /// 按 key 清除一条通知（持久状态用它撤下）
    #[allow(dead_code)] // 对外契约：持久状态撤下用，测试已覆盖
    pub(crate) fn clear(&mut self, key: &str) {
        self.entries.retain(|entry| entry.notice.key != key);
    }

    /// 计算某通知应有的截止时间：进行中 / 持久状态为 `None`；
    /// 瞬时消息沿用 `existing`（若有），否则从现在起计时
    fn deadline_for(notice: &Notice, existing: Option<Instant>) -> Option<Instant> {
        match notice.kind {
            NoticeKind::Message {
                level,
                transient: true,
            } => existing.or_else(|| Some(Instant::now() + level.hold())),
            _ => None,
        }
    }

    /// 清掉已过期的瞬时消息
    fn expire(&mut self, now: Instant) {
        self.entries
            .retain(|entry| entry.deadline.is_none_or(|deadline| now < deadline));
    }

    /// 每帧推进：spinner 帧 + 脉冲相位 + 进度平滑 + 过期清理
    pub(crate) fn advance(&mut self, now: Instant) {
        if self
            .last_tick
            .is_none_or(|last| now.duration_since(last) >= self.config.tick)
        {
            self.frame = self.frame.wrapping_add(1);
            self.last_tick = Some(now);
        }
        // 脉冲条用更快的固定节拍（50ms，约 20 帧/秒），不跟随 spinner 的节拍，
        // 让不定长加载动画更流畅；按实际经过时间补步，避免掉帧。
        let elapsed = self
            .last_pulse
            .map_or(PULSE_TICK, |last| now.duration_since(last));
        let steps = u64::try_from(elapsed.as_millis() / PULSE_TICK.as_millis()).unwrap_or(0);
        if steps > 0 {
            self.pulse = self.pulse.wrapping_add(steps);
            self.last_pulse = Some(now);
        }
        self.expire(now);
        // 定长进度每帧按指数逼近目标比例：大跳变（如 10% → 20%）会过渡成
        // 多帧的小步前进，看起来丝滑而不是瞬间跳变。约数帧内收敛。
        for entry in &mut self.entries {
            if let Some(target) = entry.target_ratio() {
                let shown = entry.shown.get_or_insert(target);
                let delta = target - *shown;
                if delta.abs() < 0.0005 {
                    *shown = target;
                } else {
                    *shown += delta * PROGRESS_EASE;
                }
            } else {
                entry.shown = None;
            }
        }
    }

    /// 当前应占据角落的通知条目（优先级最高者，同优先级取最早进入）
    fn active_entry(&self) -> Option<&Entry> {
        self.entries
            .iter()
            .enumerate()
            .max_by_key(|(index, entry)| (entry.notice.kind.priority(), std::cmp::Reverse(*index)))
            .map(|(_, entry)| entry)
    }

    /// 当前应占据角落的通知：优先级最高者，同优先级取最早进入
    pub(crate) fn active(&self) -> Option<&Notice> {
        self.active_entry().map(|entry| &entry.notice)
    }

    /// 当前展示通知的「平滑显示比例」（仅定长进度有值，用于绘制进度条）
    pub(crate) fn shown_ratio(&self) -> Option<f64> {
        self.active_entry().and_then(|entry| entry.shown)
    }

    /// 动画相位（脉冲条用；每 50ms 自增，与 spinner 帧解耦）
    pub(crate) fn phase(&self) -> u64 {
        self.pulse
    }

    /// 排队角标数：除当前展示者外，仍在进行的任务数量
    pub(crate) fn queued(&self) -> usize {
        let active_is_progress = self.active().is_some_and(Notice::is_progress);
        let progress = self
            .entries
            .iter()
            .filter(|entry| entry.notice.is_progress())
            .count();
        progress.saturating_sub(usize::from(active_is_progress))
    }

    /// 是否还有通知（决定要不要画角落）
    pub(crate) fn is_busy(&self) -> bool {
        !self.entries.is_empty()
    }

    /// 当前 spinner 字形（由动画帧与配置决定）
    pub(crate) fn spinner(&self) -> &'static str {
        let frames = self.config.spinner_frames;
        if frames.is_empty() {
            return "";
        }
        #[allow(clippy::cast_possible_truncation)]
        let idx = (self.frame % frames.len() as u64) as usize;
        frames[idx]
    }

    /// 某主体的进行中任务（列表项据此显示加载态），按 `subject` 匹配，与 key 无关
    pub(crate) fn subject_notice(&self, subject: &str) -> Option<&Notice> {
        self.entries
            .iter()
            .find(|entry| {
                entry.notice.is_progress() && entry.notice.subject.as_deref() == Some(subject)
            })
            .map(|entry| &entry.notice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn progress(key: &str) -> Notice {
        Notice::progress(key, key, "下载中…")
    }

    #[test]
    fn empty_board_has_no_active() {
        let board = NoticeBoard::new();
        assert!(!board.is_busy());
        assert!(board.active().is_none());
        assert_eq!(board.queued(), 0);
    }

    #[test]
    fn same_priority_is_fifo() {
        let mut board = NoticeBoard::new();
        board.upsert(progress("a"));
        board.upsert(progress("b"));
        board.upsert(progress("c"));
        assert_eq!(board.active().map(|n| n.key.as_str()), Some("a"));
        assert_eq!(board.queued(), 2, "其余进行中任务排队，不抢屏");
    }

    #[test]
    fn update_keeps_position() {
        let mut board = NoticeBoard::new();
        board.upsert(progress("a"));
        board.upsert(progress("b"));
        let mut b = progress("b");
        b.detail = "解压中…".to_owned();
        board.upsert(b);
        assert_eq!(board.active().map(|n| n.key.as_str()), Some("a"));
    }

    #[test]
    fn transient_message_preempts_long_progress_then_yields() {
        let mut board = NoticeBoard::new();
        board.upsert(progress("install"));
        board.upsert(Notice::message(
            "hint",
            "已删除快照",
            "",
            Level::Success,
            true,
        ));
        assert_eq!(
            board.active().map(|n| n.key.as_str()),
            Some("hint"),
            "瞬时提示应抢占长任务"
        );
        let later = Instant::now() + Level::Success.hold() + Duration::from_millis(50);
        board.advance(later);
        assert_eq!(
            board.active().map(|n| n.key.as_str()),
            Some("install"),
            "提示过期后长任务重新展示，不被饿死"
        );
    }

    #[test]
    fn error_outranks_info_at_same_tier() {
        let mut board = NoticeBoard::new();
        board.upsert(Notice::message("info", "info", "", Level::Info, false));
        board.upsert(Notice::message("err", "err", "", Level::Error, false));
        assert_eq!(board.active().map(|n| n.key.as_str()), Some("err"));
    }

    #[test]
    fn finish_converts_progress_to_transient_message() {
        let mut board = NoticeBoard::new();
        board.upsert(progress("job"));
        board.finish("job", "job", Level::Error, "磁盘已满");
        let active = board.active().expect("active");
        assert_eq!(
            active.kind,
            NoticeKind::Message {
                level: Level::Error,
                transient: true
            }
        );
        assert_eq!(active.detail, "磁盘已满");
        board.advance(Instant::now() + Level::Error.hold() + Duration::from_millis(50));
        assert!(!board.is_busy());
    }

    #[test]
    fn finish_missing_key_creates_message() {
        let mut board = NoticeBoard::new();
        board.finish("ghost", "幽灵任务", Level::Error, "启动前失败");
        assert_eq!(board.active().map(|n| n.title.as_str()), Some("幽灵任务"));
    }

    #[test]
    fn persistent_message_never_expires_until_cleared() {
        let mut board = NoticeBoard::new();
        board.upsert(Notice::message(
            "status",
            "3 台运行中",
            "",
            Level::Info,
            false,
        ));
        board.advance(Instant::now() + Duration::from_secs(3600));
        assert!(board.is_busy(), "持久状态不应自动消失");
        board.clear("status");
        assert!(!board.is_busy());
    }

    #[test]
    fn percent_is_clamped_and_none_without_total() {
        let mut n = progress("a");
        assert_eq!(n.percent(), None);
        n = n.with_bytes(50, Some(200));
        assert_eq!(n.percent(), Some(25));
        n = n.with_bytes(999, Some(100));
        assert_eq!(n.percent(), Some(100), "超出总量应截断到 100");
    }

    #[test]
    fn subject_notice_matches_only_progress() {
        let mut board = NoticeBoard::new();
        board.upsert(
            Notice::progress("create:survival", "survival", "下载中…").with_subject("survival"),
        );
        assert!(board.subject_notice("survival").is_some());
        assert!(board.subject_notice("creative").is_none());
        board.finish("create:survival", "survival", Level::Success, "");
        assert!(
            board.subject_notice("survival").is_none(),
            "完成后不再算进行中"
        );
    }

    #[test]
    fn config_drives_spinner_and_tick() {
        let cfg = NoticeConfig {
            spinner_frames: &["A", "B"],
            tick: Duration::from_millis(10),
            ..NoticeConfig::default()
        };
        let mut board = NoticeBoard::new();
        board.set_config(cfg);
        assert_eq!(board.spinner(), "A");
        board.advance(Instant::now() + Duration::from_millis(20));
        assert_eq!(board.spinner(), "B");
        assert!(
            board.config().panel_title.is_empty(),
            "默认标题留空，由渲染层按当前语言给出"
        );
    }

    #[test]
    fn shown_ratio_eases_toward_target_instead_of_jumping() {
        let mut board = NoticeBoard::new();
        let mut first = progress("dl");
        first = first.with_bytes(10, Some(100));
        board.upsert(first);
        assert!((board.shown_ratio().unwrap() - 0.10).abs() < 1e-9);

        // 目标跳到 20%：显示比例先保持在 10%，不瞬间跳变
        let second = progress("dl").with_bytes(20, Some(100));
        board.upsert(second);
        assert!(
            (board.shown_ratio().unwrap() - 0.10).abs() < 1e-9,
            "更新后应保留旧显示值等待平滑过渡"
        );

        // 推进若干帧：逐步逼近目标，但不一帧到位
        let now = Instant::now();
        board.advance(now);
        let mid = board.shown_ratio().unwrap();
        assert!(mid > 0.10 && mid < 0.20, "应处于过渡中间值: {mid}");

        for i in 0..50 {
            board.advance(now + Duration::from_millis(100 * (i + 1)));
        }
        assert!(
            (board.shown_ratio().unwrap() - 0.20).abs() < 0.001,
            "多帧后应收敛到目标"
        );
    }

    #[test]
    fn phase_advances_each_tick_for_pulse_animation() {
        let mut board = NoticeBoard::new();
        let start = board.phase();
        let now = Instant::now();
        board.advance(now + Duration::from_millis(100));
        assert_eq!(board.phase(), start + 1, "相位应随 tick 递增");
    }
}
