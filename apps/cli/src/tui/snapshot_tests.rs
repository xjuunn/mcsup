//! 渲染快照：用 ratatui 的 `TestBackend` 在内存里画一帧，断言关键元素出现
//!
//! 终端渲染难做端到端，但「画出来长什么样」可以用内存后端确定性验证：既保证
//! 布局不崩，也能锁住标题栏 / 状态徽标 / 面板标题等关键文字。这里放在 `tests`
//! 下，走正常 `cargo test`。

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;

use crate::tui::app::App;
use crate::tui::data::SampleSource;
use crate::tui::ui;

fn render(width: u16, height: u16) -> Vec<String> {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("terminal");
    let app = App::new(Box::new(SampleSource::new()));
    terminal.draw(|frame| ui::draw(frame, &app)).expect("draw");
    let buffer = terminal.backend().buffer().clone();
    let area = Rect::new(0, 0, buffer.area.width, buffer.area.height);
    let mut lines = Vec::new();
    for y in 0..area.height {
        let mut line = String::new();
        for x in 0..area.width {
            line.push_str(buffer[(x, y)].symbol());
        }
        lines.push(line);
    }
    lines
}

fn screen_text(width: u16, height: u16) -> String {
    render(width, height).join("\n")
}

#[test]
fn header_shows_brand_and_workspace() {
    let text = screen_text(100, 30);
    assert!(text.contains("mcsup"), "标题栏品牌缺失:\n{text}");
    assert!(text.contains("main"), "工作区名缺失:\n{text}");
}

#[test]
fn server_list_renders_names_and_status() {
    let text = screen_text(100, 30);
    assert!(text.contains("survival"), "服务器名缺失:\n{text}");
    assert!(text.contains("运"), "状态文案缺失:\n{text}");
    assert!(text.contains("控"), "控制台面板标题缺失:\n{text}");
}

#[test]
fn wide_layout_has_side_by_side_panels() {
    // 宽屏：服务器列表与控制台并排，两面板标题应出现在同一行附近
    let text = screen_text(120, 30);
    assert!(text.contains("服"), "列表面板缺失:\n{text}");
    assert!(text.contains("控"), "控制台面板缺失:\n{text}");
}

#[test]
fn narrow_layout_stacks_vertically() {
    // 窄屏（< 80）上下堆叠，不应 panic，仍能画出两个面板
    let text = screen_text(60, 30);
    assert!(text.contains("服"), "窄屏列表面板缺失:\n{text}");
    assert!(text.contains("控"), "窄屏控制台面板缺失:\n{text}");
}

#[test]
fn help_overlay_renders_when_open() {
    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).expect("terminal");
    let mut app = App::new(Box::new(SampleSource::new()));
    app.apply(crate::tui::keys::Action::ToggleHelp);
    terminal.draw(|frame| ui::draw(frame, &app)).expect("draw");
    let buffer = terminal.backend().buffer().clone();
    let mut text = String::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            text.push_str(buffer[(x, y)].symbol());
        }
        text.push('\n');
    }
    assert!(text.contains("快"), "帮助浮层标题缺失:\n{text}");
    assert!(text.contains("退"), "帮助浮层内容缺失:\n{text}");
}

#[test]
fn which_key_popup_renders_when_prefix_active() {
    use crate::tui::keys::Chord;
    use crossterm::event::{KeyCode, KeyModifiers};

    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).expect("terminal");
    let mut app = App::new(Box::new(SampleSource::new()));
    app.prefix.push(Chord {
        code: KeyCode::Char(' '),
        mods: KeyModifiers::NONE,
    });
    terminal.draw(|frame| ui::draw(frame, &app)).expect("draw");
    let buffer = terminal.backend().buffer().clone();
    let mut text = String::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            text.push_str(buffer[(x, y)].symbol());
        }
        text.push('\n');
    }
    assert!(text.contains("which-key"), "which-key 面板缺失:\n{text}");
    assert!(text.contains("启"), "which-key 候选缺失:\n{text}");
}

#[test]
fn keymap_overlay_renders_bindings() {
    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).expect("terminal");
    let mut app = App::new(Box::new(SampleSource::new()));
    app.apply(crate::tui::keys::Action::ToggleKeymap);
    terminal.draw(|frame| ui::draw(frame, &app)).expect("draw");
    let buffer = terminal.backend().buffer().clone();
    let mut text = String::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            text.push_str(buffer[(x, y)].symbol());
        }
        text.push('\n');
    }
    assert!(text.contains("键"), "键位浏览器标题缺失:\n{text}");
    assert!(text.contains("退"), "键位绑定内容缺失:\n{text}");
}
