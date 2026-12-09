//! 真实数据源：把 TUI 接到 `Mcsup` 的 service
//!
//! 读走同步 service（TUI 事件循环是阻塞的，同步读最简单可靠）：服务器列表 +
//! 实时状态 + 控制台历史 + Java 列表。动作（启动 / 停止 / 重启 / 注入命令）也
//! 走同步 lifecycle。异步操作（Java 安装、mod fix、插件安装等）后续用后台运行时
//! 接，先不在本数据源暴露。

use std::path::PathBuf;
use std::time::Duration;

use mcsup::bootstrap::Mcsup;
use mcsup::domain::server::status::ServerStatus;
use mcsup::port::StopSpec;
use mcsup::service::StartOptions;

use super::data::DataSource;
use super::model::{ConsoleLine, LogLevel, RowItem, ServerView, WorkspaceView};
use super::tab::Tab;
use super::theme::StatusKind;

/// 真实数据源
pub(crate) struct LiveSource {
    mc: Mcsup,
    exe: PathBuf,
}

impl LiveSource {
    /// 用组合根与自身可执行文件构造
    pub(crate) fn new(mc: Mcsup, exe: PathBuf) -> Self {
        Self { mc, exe }
    }

    fn start_options(&self) -> StartOptions {
        StartOptions {
            // TUI 不替用户同意 EULA：缺失时由 service 返回错误，界面如实提示
            accept_eula: false,
            skip_mod_check: false,
            ram_mib: None,
            supervisor_exe: self.exe.clone(),
            supervisor_args: vec![std::ffi::OsString::from("__supervise")],
        }
    }
}

impl DataSource for LiveSource {
    fn workspace(&self) -> WorkspaceView {
        let name = self
            .mc
            .workspaces
            .current_workspace()
            .map_or_else(|_| "main".to_owned(), |w| w.name.as_str().to_owned());
        let statuses = self.mc.lifecycle.statuses().ok();
        let servers = self
            .mc
            .registry
            .list()
            .unwrap_or_default()
            .into_iter()
            .map(|srv| {
                let key = srv.meta.name.as_str().to_owned();
                let live = statuses
                    .as_ref()
                    .and_then(|m| m.get(&key))
                    .and_then(|r| r.as_ref().ok())
                    .and_then(|o| o.as_ref());
                let (status, uptime) = match live {
                    Some(st) => (
                        map_status(st.status),
                        st.uptime.map(fmt_dur).unwrap_or_default(),
                    ),
                    None => (StatusKind::Stopped, String::new()),
                };
                ServerView {
                    name: key,
                    status,
                    version: srv.meta.version.as_str().to_owned(),
                    variant: srv.meta.variant.as_str().to_owned(),
                    uptime,
                    memory: "—".to_owned(),
                    players: "—".to_owned(),
                    origin: "local".to_owned(),
                }
            })
            .collect();
        WorkspaceView {
            name,
            servers,
            selected: 0,
        }
    }

    fn console(&self, server: &str) -> Vec<ConsoleLine> {
        self.mc
            .lifecycle
            .log_watch_tail(server, 300)
            .map(|(history, _watch)| history)
            .unwrap_or_default()
            .into_iter()
            .map(|line| ConsoleLine {
                time: String::new(),
                level: LogLevel::parse(&line),
                text: line,
            })
            .collect()
    }

    fn tab_rows(&self, tab: Tab, _server: Option<&str>) -> Vec<RowItem> {
        match tab {
            Tab::Java => match self.mc.java.list() {
                Ok(list) => list
                    .into_iter()
                    .map(|r| RowItem {
                        title: format!("Java {}", r.major),
                        detail: format!(
                            "{} · {} · {}",
                            r.version,
                            r.vendor.as_str(),
                            r.path.display()
                        ),
                    })
                    .collect(),
                Err(err) => vec![RowItem {
                    title: "读取 Java 失败".to_owned(),
                    detail: err.to_string(),
                }],
            },
            Tab::Servers => Vec::new(),
            other => vec![RowItem {
                title: format!("{}（暂未接线）", other.label()),
                detail: "该页数据将在后续接入".to_owned(),
            }],
        }
    }

    fn start_server(&self, name: &str) -> Result<String, String> {
        self.mc
            .lifecycle
            .start(name, &self.start_options(), &mut || {}, &mut |_| {})
            .map(|out| format!("已启动 {name}（PID {}）", out.supervisor_pid))
            .map_err(|err| err.to_string())
    }

    fn stop_server(&self, name: &str) -> Result<String, String> {
        let spec = StopSpec {
            grace: Duration::from_secs(30),
            force: false,
        };
        self.mc
            .lifecycle
            .stop(name, spec)
            .map(|_| format!("已停止 {name}"))
            .map_err(|err| err.to_string())
    }

    fn restart_server(&self, name: &str) -> Result<String, String> {
        self.stop_server(name)?;
        self.start_server(name)
    }
}

fn map_status(status: ServerStatus) -> StatusKind {
    match status {
        ServerStatus::Running => StatusKind::Running,
        ServerStatus::Starting => StatusKind::Starting,
        ServerStatus::Stopping => StatusKind::Stopping,
        ServerStatus::Crashed => StatusKind::Crashed,
        _ => StatusKind::Stopped,
    }
}

fn fmt_dur(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 86_400 {
        format!("{}d {}h", s / 86_400, (s % 86_400) / 3_600)
    } else if s >= 3_600 {
        format!("{}h {}m", s / 3_600, (s % 3_600) / 60)
    } else if s >= 60 {
        format!("{}m", s / 60)
    } else {
        format!("{s}s")
    }
}
