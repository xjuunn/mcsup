//! 后台任务进度观察者：把 service 事件汇聚成角落看板通知

use super::{
    Duration, Lang, Msg, Mutex, Notice, ProgressSink, Sender, TaskObserver, TaskStage, pick,
    task_stage,
};

/// 把 service 的阶段 / 进度事件汇聚成角落看板的通知快照，经 `Msg::Notice` 送回主线程
///
/// - 事件是旁路：回调绝不 panic / 阻塞业务，`send` 失败（界面已关）直接忽略
/// - 阶段切换：更新 `stage` 文案并把字节计数归零（换阶段即换进度口径）
/// - 字节进度：写入 `done` / `total`；总量未知的阶段（安装器）保持 `None`，
///   渲染层自动降级为脉冲条
/// - 高频进度做时间节流：同一条任务约每 100ms 发一次快照（约 10 次/秒），
///   让角落进度条动画流畅；具体重绘由看板每帧的平滑过渡再做插值
pub(super) struct UiTaskObserver {
    /// 任务标识（`server:<name>` / `create:<name>` …）
    key: String,
    /// 关联主体（服务器名等）；列表项据此显示加载态
    subject: Option<String>,
    /// 任务展示名（服务器名 / 插件 id 等）
    title: String,
    tx: Sender<Msg>,
    lang: Lang,
    state: Mutex<ObserverState>,
}

#[derive(Default)]
struct ObserverState {
    stage: String,
    done: u64,
    total: Option<u64>,
    last_sent: Option<std::time::Instant>,
}

impl UiTaskObserver {
    pub(super) fn new(
        key: impl Into<String>,
        title: impl Into<String>,
        tx: Sender<Msg>,
        lang: Lang,
    ) -> Self {
        let this = Self {
            key: key.into(),
            subject: None,
            title: title.into(),
            tx,
            lang,
            state: Mutex::new(ObserverState {
                stage: pick(lang, "准备中…", "preparing…"),
                ..ObserverState::default()
            }),
        };
        // 立刻登记一次：让列表项 / 看板在首个阶段事件到来前就显示「进行中」，
        // 避免任务已经开始但界面还没反应的空白窗口
        this.emit(true);
        this
    }

    /// 设置关联主体（消费型，构建时链式调用）
    #[must_use]
    pub(super) fn subject(mut self, subject: impl Into<String>) -> Self {
        self.subject = Some(subject.into());
        self
    }

    /// 构造当前快照并发送；`force` 为假时做约 100ms 节流
    fn emit(&self, force: bool) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        let now = std::time::Instant::now();
        if !force
            && state
                .last_sent
                .is_some_and(|last| now.duration_since(last) < Duration::from_millis(100))
        {
            return;
        }
        let mut notice =
            Notice::progress(self.key.clone(), self.title.clone(), state.stage.clone())
                .with_bytes(state.done, state.total);
        if let Some(subject) = &self.subject {
            notice = notice.with_subject(subject.clone());
        }
        state.last_sent = Some(now);
        // mpsc::Sender 的 send 不阻塞；界面已关（接收端 drop）时忽略失败
        let _ = self.tx.send(Msg::Notice(notice));
    }
}

impl ProgressSink for UiTaskObserver {
    fn on_progress(&self, transferred: u64, total: Option<u64>) {
        if let Ok(mut state) = self.state.lock() {
            state.done = transferred;
            state.total = total;
        }
        self.emit(false);
    }
}

// 安装器（Forge/NeoForge）会刷大量日志行；看板只关心阶段与字节，不逐行
// 透传到 TUI（否则会把角落刷屏）。这里保持空实现即可满足 super trait 约束。
impl mcsup::port::InstallerOutputSink for UiTaskObserver {}

impl TaskObserver for UiTaskObserver {
    fn on_stage(&self, stage: TaskStage) {
        if let Ok(mut state) = self.state.lock() {
            task_stage(stage, self.lang).clone_into(&mut state.stage);
            // 换阶段即换进度口径：字节计数归零，避免沿用上一段的 done/total
            state.done = 0;
            state.total = None;
        }
        self.emit(true);
    }
}
