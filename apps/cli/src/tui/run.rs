//! TUI 入口与事件循环：唯一接触终端的地方
//!
//! 进入 raw mode + 备用屏 → 循环「画一帧 → 读一个按键」→ 退出时恢复终端。
//! 渲染只读 `App`，按键先归一化为 [`super::keys::Chord`] 再交给 `App`；
//! 本模块不含任何业务判定，换掉 `DataSource` 即可接真实数据。

use std::io::{self, Stdout};
use std::sync::mpsc::Receiver;

use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, MouseButton, MouseEventKind,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::{Terminal, TerminalOptions, Viewport};

use super::app::{App, ExternalAction};
use super::data::DataSource;
use super::hit::ClickTarget;
use super::hit::HitMap;
use super::keys::Chord;
use super::msg::Msg;
use super::ui;
use crate::locale::Lang;

/// 每帧轮询按键的间隔：决定界面刷新粒度（约 20 帧/秒，让动画与进度条更流畅）
const TICK: std::time::Duration = std::time::Duration::from_millis(50);

/// 一帧内最多处理的事件数：快速滚轮会连发大量事件，先批量消费再重绘一次，
/// 避免「一个事件一次全屏重绘」造成的积压；上限防止持续输入饿死重绘。
const MAX_EVENTS_PER_FRAME: usize = 64;

/// 运行 TUI，直到用户退出
///
/// `inline` 为真时用内联视口（占用当前终端高度，退出后保留滚动历史）；否则用
/// 备用屏（全屏，退出后恢复原画面）。
///
/// # Errors
///
/// 终端初始化、绘制或读取按键 / 尺寸失败时返回错误
pub(crate) fn run(
    inline: bool,
    source: Box<dyn DataSource>,
    rx: Receiver<Msg>,
    lang: Lang,
) -> anyhow::Result<()> {
    // release 下 `panic = "abort"`，`Drop` 不执行：恐慌退出前必须由钩子恢复终端，
    // 否则会把用户留在 raw mode / 备用屏里。钩子链在既有钩子之前，先恢复再转交。
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore(inline);
        previous(info);
    }));

    let result = event_loop(inline, source, rx, lang);
    restore(inline);
    result
}

/// 初始化终端，返回可绘制句柄
fn setup(inline: bool) -> anyhow::Result<Terminal<CrosstermBackend<Stdout>>> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    // 内联视口不改备用屏；全屏进备用屏
    if !inline {
        execute!(stdout, EnterAlternateScreen)?;
    }
    // 启用鼠标捕获：把滚轮等鼠标事件交给 TUI 处理，而不是让终端滚动
    // 自己的缓冲区（否则滚轮会翻出进入 TUI 前的 shell / 命令行历史）。
    execute!(stdout, EnableMouseCapture)?;
    let viewport = if inline {
        Viewport::Inline(terminal_rows())
    } else {
        Viewport::Fullscreen
    };
    let backend = CrosstermBackend::new(stdout);
    let terminal = Terminal::with_options(backend, TerminalOptions { viewport })?;
    Ok(terminal)
}

/// 恢复终端：关闭鼠标捕获、退出备用屏、关闭 raw mode（尽力而为，忽略错误）
fn restore(inline: bool) {
    let _ = execute!(io::stdout(), DisableMouseCapture);
    let _ = disable_raw_mode();
    if !inline {
        let _ = execute!(io::stdout(), LeaveAlternateScreen);
    }
}

/// 内联视口高度：取终端行数，留一行给 shell 提示符，至少 10 行
fn terminal_rows() -> u16 {
    crossterm::terminal::size().map_or(24, |(_, rows)| rows.saturating_sub(1).max(10))
}

fn open_url(url: &str, lang: Lang) -> Result<String, String> {
    let spawned = {
        #[cfg(target_os = "macos")]
        {
            std::process::Command::new("open").arg(url).spawn()
        }
        #[cfg(target_os = "windows")]
        {
            std::process::Command::new("rundll32")
                .args(["url.dll,FileProtocolHandler", url])
                .spawn()
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            std::process::Command::new("xdg-open").arg(url).spawn()
        }
    };
    spawned
        .map(|_| crate::i18n::pick(lang, "已打开 Mod 主页", "opened mod homepage"))
        .map_err(|err| {
            crate::i18n::pick(
                lang,
                format!("打开浏览器失败：{err}"),
                format!("failed to open browser: {err}"),
            )
        })
}

fn resume_external(
    app: &mut App,
    inline: bool,
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    result: Result<String, String>,
) -> anyhow::Result<()> {
    *terminal = setup(inline)?;
    match result {
        Ok(msg) => {
            app.set_toast(msg);
            app.reload_workspace();
            app.reload_console();
            app.refresh_tab();
        }
        Err(err) => app.set_toast(err),
    }
    Ok(())
}

/// 主循环
fn event_loop(
    inline: bool,
    source: Box<dyn DataSource>,
    rx: Receiver<Msg>,
    lang: Lang,
) -> anyhow::Result<()> {
    let mut app = App::with_channel(source, rx, lang);
    let mut hits = HitMap::new();
    let mut last_click: Option<(std::time::Instant, ClickTarget)> = None;
    let mut terminal = setup(inline)?;
    terminal.draw(|frame| ui::draw(frame, &app, &mut hits))?;

    loop {
        if app.should_quit {
            break;
        }
        if let Some(request) = app.take_external_request() {
            match request {
                ExternalAction::OpenUrl(url) => match open_url(&url, lang) {
                    Ok(msg) => app.set_toast(msg),
                    Err(err) => app.set_toast(err),
                },
                ExternalAction::ConfigEdit => {
                    restore(inline);
                    let result = crate::commands::config::edit_for_tui(lang);
                    resume_external(&mut app, inline, &mut terminal, result)?;
                }
                ExternalAction::PluginSetup(id) => {
                    restore(inline);
                    let result = crate::commands::plugin::setup_for_tui(&id, lang);
                    resume_external(&mut app, inline, &mut terminal, result)?;
                }
            }
        }
        // 轮询：有按键 / 鼠标事件就折算成动作；超时则下一帧重画。
        if event::poll(TICK)? {
            // 批量消费已到达的事件：快速滚轮一次会来一串，逐事件重绘会积压；
            // 消费完这一批再 tick + 重绘一次，界面跟手且不丢事件。
            let mut processed = 0usize;
            loop {
                match event::read()? {
                    // 只处理按下，Windows 会产生 Release 事件
                    Event::Key(key) if key.kind != event::KeyEventKind::Release => {
                        app.handle_chord(Chord::from_event(key));
                    }
                    // 鼠标：左键点击先查命中区转成语义目标，滚轮等仍交给 App。
                    Event::Mouse(mouse) => match mouse.kind {
                        MouseEventKind::Down(MouseButton::Left) => {
                            if let Some(target) = hits.hit(mouse.column, mouse.row) {
                                let now = std::time::Instant::now();
                                let is_double = last_click.is_some_and(|(at, prev)| {
                                    prev == target
                                        && now.duration_since(at)
                                            <= std::time::Duration::from_millis(400)
                                });
                                if is_double {
                                    app.handle_double_click(target);
                                    last_click = None;
                                } else {
                                    app.handle_click(target);
                                    last_click = Some((now, target));
                                }
                            }
                        }
                        _ => app.handle_mouse(mouse),
                    },
                    // Resize / 其他事件忽略，下一帧自动重排
                    _ => {}
                }
                processed += 1;
                if processed >= MAX_EVENTS_PER_FRAME || !event::poll(std::time::Duration::ZERO)? {
                    break;
                }
            }
        }
        app.tick();
        terminal.draw(|frame| ui::draw(frame, &app, &mut hits))?;
    }
    Ok(())
}
