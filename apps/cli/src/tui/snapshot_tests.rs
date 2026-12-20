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
    let app = App::new(Box::new(SampleSource::new()));
    render_app(width, height, &app)
}

fn render_app(width: u16, height: u16, app: &App) -> Vec<String> {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("terminal");
    let mut hits = crate::tui::hit::HitMap::new();
    terminal
        .draw(|frame| ui::draw(frame, app, &mut hits))
        .expect("draw");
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
    let text = screen_text(160, 30);
    assert!(text.contains("survival"), "服务器名缺失:\n{text}");
    assert!(text.contains("运"), "状态文案缺失:\n{text}");
    assert!(text.contains("控"), "控制台面板标题缺失:\n{text}");
}

#[test]
fn wide_layout_has_side_by_side_panels() {
    // 宽屏：服务器列表与控制台并排，两面板标题应出现在同一行附近
    let text = screen_text(160, 30);
    assert!(text.contains("服"), "列表面板缺失:\n{text}");
    assert!(text.contains("控"), "控制台面板缺失:\n{text}");
}

#[test]
fn narrow_layout_shows_only_focused_pane() {
    // 窄屏（< 120）只显示当前聚焦的一栏：默认只显示服务器列表
    let mut app = App::new(Box::new(SampleSource::new()));
    for width in [60, 90, 119] {
        let text = render_app(width, 30, &app).join("\n");
        assert!(text.contains("survival"), "窄屏列表面板缺失:\n{text}");
        assert!(
            !text.contains("Starting minecraft"),
            "窄屏默认不应显示控制台:\n{text}"
        );
    }
    // 在列表项上回车：隐藏列表，只显示控制台
    app.apply(crate::tui::keys::Action::Confirm);
    let text = render_app(119, 30, &app).join("\n");
    assert!(
        text.contains("Starting minecraft"),
        "聚焦后应显示控制台:\n{text}"
    );
    assert!(
        !text.contains("creative"),
        "聚焦控制台后不应再显示列表:\n{text}"
    );
}

#[test]
fn console_input_shows_typed_value() {
    use crate::tui::keys::{Action, Chord};
    use crossterm::event::{KeyCode, KeyModifiers};

    let mut app = App::new(Box::new(SampleSource::new()));
    app.apply(Action::FocusInput);
    for c in "say hello".chars() {
        app.handle_chord(Chord {
            code: KeyCode::Char(c),
            mods: KeyModifiers::NONE,
        });
    }
    let text = render_app(100, 30, &app).join("\n");
    assert!(text.contains("say hello"), "输入行应显示输入值:\n{text}");
}

#[test]
fn server_props_form_shows_filter_input_and_narrows_rows() {
    use crate::tui::action_id::ActionId;
    use crate::tui::keys::{Action, Chord};
    use crossterm::event::{KeyCode, KeyModifiers};

    let mut app = App::new(Box::new(SampleSource::new()));
    app.apply(Action::Run(ActionId::ServerProps));
    let text = render_app(100, 30, &app).join("\n");
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("按/过滤"), "顶部过滤输入框缺失:\n{text}");
    assert!(text.contains("server-name"), "字段列表缺失:\n{text}");
    assert!(text.contains("online-mode"), "字段列表缺失:\n{text}");

    app.handle_chord(Chord {
        code: KeyCode::Char('/'),
        mods: KeyModifiers::NONE,
    });
    for c in "online".chars() {
        app.handle_chord(Chord {
            code: KeyCode::Char(c),
            mods: KeyModifiers::NONE,
        });
    }
    let text = render_app(100, 30, &app).join("\n");
    assert!(text.contains("online"), "过滤输入文本缺失:\n{text}");
    assert!(text.contains("online-mode"), "匹配字段缺失:\n{text}");
    assert!(
        !text.contains("server-name"),
        "未匹配字段应隐藏在过滤结果之外:\n{text}"
    );
}

#[test]
fn page_filter_bar_shows_placeholder_and_filters_live() {
    use crate::tui::keys::{Action, Chord};
    use crossterm::event::{KeyCode, KeyModifiers};

    let mut app = App::new(Box::new(SampleSource::new()));
    let text = render_app(100, 30, &app).join("\n");
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact.contains("按/过滤"),
        "页面顶部过滤输入框缺失:\n{text}"
    );
    assert!(text.contains("survival"), "服务器列表缺失:\n{text}");
    app.apply(Action::EnterSearch);
    for c in "creative".chars() {
        app.handle_chord(Chord {
            code: KeyCode::Char(c),
            mods: KeyModifiers::NONE,
        });
    }
    let text = render_app(100, 30, &app).join("\n");
    assert!(text.contains("creative"), "过滤输入或匹配项缺失:\n{text}");
    assert!(!text.contains("survival"), "未匹配服务器应隐藏:\n{text}");
}

#[test]
fn picker_shows_filter_placeholder_and_does_not_autofocus() {
    use crate::tui::action_id::ActionId;
    use crate::tui::app::Modal;
    use crate::tui::keys::{Action, Chord};
    use crossterm::event::{KeyCode, KeyModifiers};

    let mut app = App::new(Box::new(SampleSource::new()));
    app.apply(Action::Run(ActionId::ServerCreate));
    let text = render_app(100, 30, &app).join("\n");
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("按/过滤"), "选择器过滤输入框缺失:\n{text}");
    match &app.modal {
        Some(Modal::Picker { picker, .. }) => {
            assert!(!picker.filter().focused());
            assert_eq!(picker.selected, 0);
        }
        _ => panic!("expected server create picker"),
    }
    app.handle_chord(Chord {
        code: KeyCode::Char('j'),
        mods: KeyModifiers::NONE,
    });
    match &app.modal {
        Some(Modal::Picker { picker, .. }) => {
            assert_eq!(picker.selected, 1);
            assert!(picker.filter().is_empty());
        }
        _ => panic!("expected server create picker"),
    }
}

#[test]
fn confirm_typed_input_is_visible_for_long_message() {
    use crate::tui::action_id::ActionId;
    use crate::tui::keys::{Action, Chord};
    use crossterm::event::{KeyCode, KeyModifiers};

    let mut app = App::new(Box::new(SampleSource::new()));
    app.apply(Action::Run(ActionId::ServerRemove));
    app.handle_chord(Chord {
        code: KeyCode::Down,
        mods: KeyModifiers::NONE,
    });
    app.handle_chord(Chord {
        code: KeyCode::Enter,
        mods: KeyModifiers::NONE,
    });
    for c in "surv".chars() {
        app.handle_chord(Chord {
            code: KeyCode::Char(c),
            mods: KeyModifiers::NONE,
        });
    }
    let text = render_app(80, 24, &app).join("\n");
    assert!(text.contains("> surv"), "确认输入行未显示输入内容:\n{text}");
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact.contains("输入survival确认"),
        "确认提示缺失:\n{text}"
    );
}

#[test]
fn modpack_search_picker_placeholder_says_search() {
    use crate::tui::action_id::ActionId;
    use crate::tui::keys::{Action, Chord};
    use crossterm::event::{KeyCode, KeyModifiers};

    let mut app = App::new(Box::new(SampleSource::new()));
    app.apply(Action::Run(ActionId::ServerCreate));
    for _ in 0..3 {
        app.handle_chord(Chord {
            code: KeyCode::Down,
            mods: KeyModifiers::NONE,
        });
    }
    app.handle_chord(Chord {
        code: KeyCode::Enter,
        mods: KeyModifiers::NONE,
    });
    let text = render_app(100, 30, &app).join("\n");
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("/搜索"), "搜索占位提示缺失:\n{text}");
}

#[test]
fn narrow_tab_bar_scrolls_to_active_tab() {
    use crate::tui::keys::Action;

    let mut app = App::new(Box::new(SampleSource::new()));
    app.apply(Action::Tab(5)); // 插件
    let lines = render_app(60, 20, &app);
    let tab_line = &lines[1];
    assert!(
        tab_line.contains('插') && tab_line.contains('件'),
        "窄屏切到第 6 个页签时应滚动显示当前页签:\n{tab_line}"
    );
    assert!(
        tab_line.contains('‹') || tab_line.contains('›'),
        "窄屏有隐藏页签时应显示滚动指示:\n{tab_line}"
    );

    app.apply(Action::Tab(7)); // 帮助
    let lines = render_app(60, 20, &app);
    let tab_line = &lines[1];
    assert!(
        tab_line.contains('帮') && tab_line.contains('助'),
        "窄屏切到第 7 个页签时应滚动显示当前页签:\n{tab_line}"
    );
}

#[test]
fn help_overlay_renders_when_open() {
    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).expect("terminal");
    let mut app = App::new(Box::new(SampleSource::new()));
    app.apply(crate::tui::keys::Action::ToggleHelp);
    let mut hits = crate::tui::hit::HitMap::new();
    terminal
        .draw(|frame| ui::draw(frame, &app, &mut hits))
        .expect("draw");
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
    use crate::tui::keys::{Chord, SPACE};
    use crossterm::event::{KeyCode, KeyModifiers};

    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).expect("terminal");
    let mut app = App::new(Box::new(SampleSource::new()));
    app.prefix.push(SPACE);
    app.prefix.push(Chord {
        code: KeyCode::Char('V'),
        mods: KeyModifiers::NONE,
    });
    let mut hits = crate::tui::hit::HitMap::new();
    terminal
        .draw(|frame| ui::draw(frame, &app, &mut hits))
        .expect("draw");
    let buffer = terminal.backend().buffer().clone();
    let mut text = String::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            text.push_str(buffer[(x, y)].symbol());
        }
        text.push('\n');
    }
    assert!(text.contains("which-key"), "which-key 面板缺失:\n{text}");
    assert!(text.contains("主"), "which-key 候选缺失:\n{text}");
}

#[test]
fn keymap_overlay_renders_bindings() {
    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).expect("terminal");
    let mut app = App::new(Box::new(SampleSource::new()));
    app.apply(crate::tui::keys::Action::ToggleKeymap);
    let mut hits = crate::tui::hit::HitMap::new();
    terminal
        .draw(|frame| ui::draw(frame, &app, &mut hits))
        .expect("draw");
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

#[test]
fn notice_panel_renders_progress_with_stage_and_percent() {
    use crate::tui::notice::Notice;

    let mut app = App::new(Box::new(SampleSource::new()));
    app.notice.upsert(
        Notice::progress("create:survival", "survival", "下载中…").with_bytes(37, Some(100)),
    );

    let lines = render_app(100, 30, &app);
    let text = lines.join("\n");
    let compact: String = text.chars().filter(|c| *c != ' ').collect();
    assert!(compact.contains("提示"), "角落面板标题缺失:\n{text}");
    assert!(text.contains("survival"), "面板应显示任务名:\n{text}");
    assert!(compact.contains("下载中"), "面板应显示当前步骤:\n{text}");
    assert!(compact.contains("37%"), "面板应显示百分比:\n{text}");
    // 面板应落在屏幕右下区域：最后几行里能找到标题
    let tail = lines
        .iter()
        .rev()
        .take(6)
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    let tail_compact: String = tail.chars().filter(|c| *c != ' ').collect();
    assert!(tail_compact.contains("提示"), "面板应在屏幕底部:\n{tail}");
}

#[test]
fn notice_panel_renders_error_message() {
    use crate::tui::notice::{Level, Notice};

    let mut app = App::new(Box::new(SampleSource::new()));
    app.notice.upsert(Notice::message(
        "err",
        "安装失败",
        "磁盘已满",
        Level::Error,
        false,
    ));
    let text = render_app(100, 30, &app).join("\n");
    let compact: String = text.chars().filter(|c| *c != ' ').collect();
    assert!(compact.contains("安装失败"), "应显示消息标题:\n{text}");
    assert!(compact.contains("磁盘已满"), "应显示消息详情:\n{text}");
}

#[test]
fn notice_panel_hidden_when_modal_open() {
    use crate::tui::notice::Notice;

    let mut app = App::new(Box::new(SampleSource::new()));
    app.notice
        .upsert(Notice::progress("create:survival", "survival", "下载中…"));
    app.apply(crate::tui::keys::Action::ToggleHelp);
    let text = render_app(100, 30, &app).join("\n");
    let compact: String = text.chars().filter(|c| *c != ' ').collect();
    assert!(
        !compact.contains("下载中"),
        "浮层打开时角标应让位，不与其抢屏:\n{text}"
    );
}

#[test]
fn server_item_shows_loading_state_while_installing() {
    use crate::tui::notice::Notice;

    let mut app = App::new(Box::new(SampleSource::new()));
    // SampleSource 第一台是 survival
    app.notice.upsert(
        Notice::progress("server:survival", "survival", "下载中…").with_subject("survival"),
    );
    let text = render_app(100, 30, &app).join("\n");
    let compact: String = text.chars().filter(|c| *c != ' ').collect();
    assert!(compact.contains("安装中"), "列表项应显示加载态:\n{text}");
}

#[test]
fn newly_created_server_row_shows_loading_during_install() {
    use crate::tui::data::DataSource;
    use crate::tui::model::{ConsoleLine, RowItem, ServerView, WorkspaceView};
    use crate::tui::notice::Notice;
    use crate::tui::tab::Tab;
    use crate::tui::theme::StatusKind;

    // 一个已登记但仍在安装的新服务器：workspace 里已经有它，状态按未运行
    struct CreateSource;
    impl DataSource for CreateSource {
        fn workspace(&self) -> WorkspaceView {
            WorkspaceView {
                name: "main".into(),
                servers: vec![ServerView {
                    name: "fresh".into(),
                    status: StatusKind::Stopped,
                    version: "1.21.1".into(),
                    variant: "vanilla".into(),
                    uptime: String::new(),
                    memory: "—".into(),
                    players: "—".into(),
                    origin: "local".into(),
                    path: "/srv/mcsup/servers/fresh".into(),
                }],
                selected: 0,
            }
        }
        fn console(&self, _s: &str) -> Vec<ConsoleLine> {
            Vec::new()
        }
        fn tab_rows(&self, _t: Tab, _s: Option<&str>) -> Vec<RowItem> {
            Vec::new()
        }
    }

    let mut app = App::new(Box::new(CreateSource));
    // 登记后发出进行中任务（subject = fresh），新行在 workspace 里已可见
    app.notice
        .upsert(Notice::progress("create:fresh", "fresh", "下载核心…").with_subject("fresh"));
    let text = render_app(100, 30, &app).join("\n");
    let compact: String = text.chars().filter(|c| *c != ' ').collect();
    assert!(text.contains("fresh"), "新服务器行应可见:\n{text}");
    assert!(
        compact.contains("安装中"),
        "新服务器行应显示加载态:\n{text}"
    );
}

#[test]
fn narrow_toast_has_own_background_not_stale_hint_blocks() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::layout::Rect;

    // 窄屏下提示与快捷键同处底部一行：提示区域的背景必须是状态栏底色，
    // 不能残留被遮挡快捷键的高亮（accent）色块。
    let mut app = App::new(Box::new(SampleSource::new()));
    app.toast = Some("已启动 survival（PID 12345）".into());

    let backend = TestBackend::new(60, 20);
    let mut terminal = Terminal::new(backend).expect("terminal");
    let mut hits = crate::tui::hit::HitMap::new();
    terminal
        .draw(|frame| ui::draw(frame, &app, &mut hits))
        .expect("draw");
    let buffer = terminal.backend().buffer().clone();
    let area = Rect::new(0, 0, buffer.area.width, buffer.area.height);

    // 底部状态栏是最后一行
    let y = area.height - 1;
    let accent = app.theme.accent;

    // 提示文字所在列：找到「已」字所在行包含提示；逐列检查其右半段的背景。
    // 只要提示覆盖到的 cell 背景不是 accent（即不再是残留色块）即通过；
    // 且必须存在若干 footer_bg 背景的 cell（说明铺了底色）。
    let mut toast_cells = 0usize;
    let mut stale_accent_under_text = 0usize;
    for x in 0..area.width {
        let cell = &buffer[(x, y)];
        let sym = cell.symbol();
        // 提示文字是中文/数字/括号，命中「已」起的区域
        if sym == "已" || sym == "启" || sym == "动" || sym == "（" || sym == "）" {
            toast_cells += 1;
            if cell.bg == accent {
                stale_accent_under_text += 1;
            }
        }
    }
    assert!(toast_cells > 0, "窄屏应能看到提示文字");
    assert_eq!(
        stale_accent_under_text, 0,
        "提示文字下方不得残留快捷键高亮色块背景"
    );
}

#[test]
fn bottom_menu_is_page_specific() {
    use crate::tui::keys::{Action, Chord};
    use crossterm::event::{KeyCode, KeyModifiers};

    let space = Chord {
        code: KeyCode::Char(' '),
        mods: KeyModifiers::NONE,
    };
    let mut app = App::new(Box::new(SampleSource::new()));
    let bottom = |app: &App| {
        let line = render_app(160, 30, app).pop().expect("bottom line");
        line.chars().filter(|c| *c != ' ').collect::<String>()
    };
    let screen = |app: &App| {
        render_app(160, 30, app)
            .join("\n")
            .chars()
            .filter(|c| *c != ' ')
            .collect::<String>()
    };
    // 未打开 Space 菜单：只显示 Space 菜单提示，不显示模式徽标与二级动作
    let text = bottom(&app);
    assert!(text.contains("Space菜单"), "底栏应提示 Space 菜单:\n{text}");
    assert!(!text.contains("NORMAL"), "底栏不应显示模式徽标:\n{text}");

    // 按 Space 后在屏幕面板中展开当前页二级动作，底栏仍只保留提示
    app.handle_chord(space);
    let text = screen(&app);
    assert!(text.contains("启动"), "服务器页菜单面板应显示启动:\n{text}");
    assert!(text.contains("停止"), "服务器页菜单面板应显示停止:\n{text}");
    assert!(
        bottom(&app).contains("Space菜单"),
        "菜单打开时底栏仍保持 Space 提示"
    );

    app.apply(Action::Tab(2));
    assert!(
        bottom(&app).contains("Space菜单"),
        "切页后应回到 Space 菜单提示"
    );
    app.handle_chord(space);
    let text = screen(&app);
    assert!(
        text.contains("创建备份"),
        "备份页菜单面板应显示创建备份:\n{text}"
    );
    assert!(
        text.contains("删除快照"),
        "备份页菜单面板应显示删除快照:\n{text}"
    );

    app.open_mods_for("survival".to_owned());
    app.handle_chord(space);
    let text = screen(&app);
    assert!(
        text.contains("修复Mod"),
        "Mod 页菜单面板应显示修复 Mod:\n{text}"
    );

    app.apply(Action::Tab(3));
    app.handle_chord(space);
    let text = screen(&app);
    assert!(
        text.contains("扫描Java"),
        "Java 页菜单面板应显示扫描 Java:\n{text}"
    );
}

#[test]
fn space_menu_collapses_submenu_entries() {
    use crate::tui::keys::Chord;
    use crossterm::event::{KeyCode, KeyModifiers};

    let mut app = App::new(Box::new(SampleSource::new()));
    app.handle_chord(Chord {
        code: KeyCode::Char(' '),
        mods: KeyModifiers::NONE,
    });
    let text = render_app(160, 30, &app).join("\n");
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact.contains("视图"),
        "菜单应显示视图子菜单入口:\n{text}"
    );
    for leaf in ["Vt", "Vs", "Vc", "Vz", "Vh"] {
        assert!(
            !compact.contains(leaf),
            "菜单不应展开二级键 {leaf}:\n{text}"
        );
    }
}

#[test]
fn mouse_click_hit_map_covers_tabs_menu_and_rows() {
    use crate::tui::action_id::ActionId;
    use crate::tui::hit::{ClickTarget, HitMap};
    use crate::tui::keys::Action;
    use crate::tui::tab::Tab;

    let mut app = App::new(Box::new(SampleSource::new()));
    let backend = TestBackend::new(160, 30);
    let mut terminal = Terminal::new(backend).expect("terminal");
    let mut hits = HitMap::new();

    // 点击第 2 个页签（页签栏 y=1，第 2 个页签从 x=12 开始）
    terminal
        .draw(|frame| ui::draw(frame, &app, &mut hits))
        .expect("draw");
    let tab_hit = hits.hit(12, 1).expect("页签应可点击");
    app.handle_click(tab_hit);
    assert_eq!(app.tab, Tab::Backups);

    // 底栏默认 Space 菜单提示可点击，点击后打开菜单
    terminal
        .draw(|frame| ui::draw(frame, &app, &mut hits))
        .expect("draw");
    let menu_hit = hits.hit(1, 29).expect("Space 菜单提示应可点击");
    app.handle_click(menu_hit);
    assert!(app.space_menu_open());

    // 打开后的菜单项在屏幕面板中可点击，点击触发对应动作
    terminal
        .draw(|frame| ui::draw(frame, &app, &mut hits))
        .expect("draw");
    let (x, y) = hits
        .first_hit_matching(|target| {
            matches!(
                target,
                ClickTarget::MenuAction(Action::Run(ActionId::ServerBackupCreate))
            )
        })
        .expect("备份页菜单项应可点击");
    let item_hit = hits.hit(x, y).expect("菜单项命中");
    app.handle_click(item_hit);
    assert!(
        matches!(app.modal, Some(crate::tui::app::Modal::Form { .. })),
        "点击备份页菜单项应打开创建备份表单"
    );
    app.handle_click(ClickTarget::Escape);

    // 切回服务器页，点击第二行服务器应选中它
    app.apply(Action::Tab(1));
    terminal
        .draw(|frame| ui::draw(frame, &app, &mut hits))
        .expect("draw");
    let (x, y) = hits
        .first_hit_matching(|t| matches!(t, ClickTarget::SelectServer(1)))
        .expect("服务器行应可点击");
    app.handle_click(hits.hit(x, y).expect("命中服务器行"));
    assert_eq!(app.view.selected, 1);

    // 点击右侧控制台日志区应聚焦控制台面板
    terminal
        .draw(|frame| ui::draw(frame, &app, &mut hits))
        .expect("draw");
    let console_hit = hits.hit(150, 5).expect("控制台面板应可点击");
    app.handle_click(console_hit);
    assert_eq!(app.pane, crate::tui::app::Pane::Console);
}

#[test]
fn backup_page_renders_master_detail_and_click_targets() {
    use crate::tui::hit::{ClickTarget, HitMap};
    use crate::tui::keys::Action;

    let mut app = App::new(Box::new(SampleSource::new()));
    app.apply(Action::Tab(2));

    // 宽屏：左侧服务器 + 右侧快照列表与详情
    let lines = render_app(160, 36, &app);
    let text = lines.join("\n");
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("升级前"), "快照备注缺失:\n{text}");
    assert!(
        compact.contains("20260102t093000-a1b2c3"),
        "快照详情 ID 缺失:\n{text}"
    );
    assert!(compact.contains("UTC"), "创建时间应标明 UTC:\n{text}");
    assert!(compact.contains("失败"), "失败快照应显示状态:\n{text}");
    assert!(compact.contains("增量"), "快照应显示增量类型:\n{text}");
    assert!(compact.contains("全量"), "快照应显示全量类型:\n{text}");

    // 窄屏：默认只显示服务器栏，回车进入快照栏
    let narrow = render_app(100, 30, &app).join("\n");
    let narrow_compact: String = narrow.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        narrow_compact.contains("skyfactory"),
        "窄屏默认应显示服务器栏:\n{narrow}"
    );
    assert!(
        !narrow_compact.contains("升级前"),
        "窄屏默认不应显示快照栏:\n{narrow}"
    );
    app.apply(Action::Confirm);
    let narrow = render_app(100, 30, &app).join("\n");
    let narrow_compact: String = narrow.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        narrow_compact.contains("升级前"),
        "聚焦后应显示快照栏:\n{narrow}"
    );
    assert!(
        !narrow_compact.contains("skyfactory"),
        "聚焦快照栏后不应显示服务器栏:\n{narrow}"
    );

    // 宽屏命中区：点击快照行切换焦点并选中
    app.apply(Action::Tab(2));
    let backend = TestBackend::new(160, 36);
    let mut terminal = Terminal::new(backend).expect("terminal");
    let mut hits = HitMap::new();
    terminal
        .draw(|frame| ui::draw(frame, &app, &mut hits))
        .expect("draw");
    let (x, y) = hits
        .first_hit_matching(|t| matches!(t, ClickTarget::SelectRow(1)))
        .expect("快照行应可点击");
    let hit = hits.hit(x, y).expect("命中快照行");
    app.handle_click(hit);
    assert_eq!(app.backup_selected, 1);
    assert_eq!(app.backup_pane, crate::tui::app::BackupPane::Snapshots);
}
#[test]
fn backup_multi_select_shows_count_dynamic_menu_and_clickable_checkbox() {
    use crate::tui::hit::{ClickTarget, HitMap};
    use crate::tui::keys::{Action, Chord};
    use crossterm::event::{KeyCode, KeyModifiers};

    let mut app = App::new(Box::new(SampleSource::new()));
    app.apply(Action::Tab(2));
    app.apply(Action::Confirm); // 进入快照栏
    let backend = TestBackend::new(160, 36);
    let mut terminal = Terminal::new(backend).expect("terminal");
    let mut hits = HitMap::new();
    terminal
        .draw(|frame| ui::draw(frame, &app, &mut hits))
        .expect("draw");
    let (x, y) = hits
        .first_hit_matching(|t| matches!(t, ClickTarget::BackupToggle(0)))
        .expect("快照多选复选框应可点击");
    app.handle_click(hits.hit(x, y).expect("命中复选框"));
    assert!(app.backup_selection.contains("20260102t093000-a1b2c3"));
    assert_eq!(app.mode, crate::tui::keys::Mode::Select);

    let text = render_app(160, 36, &app)
        .join("\n")
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>();
    assert!(
        text.contains("已选快照1份"),
        "右侧详情应显示已选数量:\n{text}"
    );

    app.handle_chord(Chord {
        code: KeyCode::Char(' '),
        mods: KeyModifiers::NONE,
    });
    let menu = render_app(160, 36, &app)
        .join("\n")
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>();
    assert!(
        menu.contains("批量删除快照"),
        "多选时菜单应显示 d 批量删除快照:\n{menu}"
    );
}

#[test]
fn mod_page_top_filter_focuses_with_slash_and_filters_rows() {
    use crate::tui::keys::Chord;
    use crate::tui::model::{ModFit, ModRisk, ModRow};
    use crossterm::event::{KeyCode, KeyModifiers};

    let mut app = App::new(Box::new(SampleSource::new()));
    app.open_mods_for("survival".to_owned());
    app.mod_rows = vec![
        ModRow {
            file: "foo.jar".to_owned(),
            name: "Foo".to_owned(),
            mod_id: Some("foo".to_owned()),
            version: "1.0".to_owned(),
            loaders: "fabric".to_owned(),
            mc: "1.21".to_owned(),
            java: Some(21),
            risk: ModRisk::Ok,
            fit: Some(ModFit::Installable),
            fit_issues: Vec::new(),
            missing_deps: Vec::new(),
            dependencies: Vec::new(),
            depends: Vec::new(),
            provides: Vec::new(),
            project: Some("mod/foo".to_owned()),
            homepage: None,
            update: None,
        },
        ModRow {
            file: "bar.jar".to_owned(),
            name: "Bar".to_owned(),
            mod_id: Some("bar".to_owned()),
            version: "2.0".to_owned(),
            loaders: "forge".to_owned(),
            mc: "1.20".to_owned(),
            java: Some(17),
            risk: ModRisk::Review,
            fit: Some(ModFit::Unclear),
            fit_issues: Vec::new(),
            missing_deps: Vec::new(),
            dependencies: Vec::new(),
            depends: Vec::new(),
            provides: Vec::new(),
            project: None,
            homepage: None,
            update: None,
        },
    ];
    app.rebuild_mod_rows();

    let text = render_app(140, 30, &app).join("\n");
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("按/过滤"), "Mod 页顶部过滤框缺失:\n{text}");
    assert!(
        text.contains("Foo") && text.contains("Bar"),
        "Mod 行缺失:\n{text}"
    );

    app.handle_chord(Chord {
        code: KeyCode::Char('/'),
        mods: KeyModifiers::NONE,
    });
    assert!(app.filter().focused());
    for c in "bar".chars() {
        app.handle_chord(Chord {
            code: KeyCode::Char(c),
            mods: KeyModifiers::NONE,
        });
    }
    assert_eq!(app.visible_row_indices(), vec![1]);
    let text = render_app(140, 30, &app).join("\n");
    assert!(text.contains("Bar"), "匹配 Mod 缺失:\n{text}");
    assert!(!text.contains("Foo"), "未匹配 Mod 应隐藏:\n{text}");

    app.handle_chord(Chord {
        code: KeyCode::Esc,
        mods: KeyModifiers::NONE,
    });
    assert!(app.filter().is_empty());
    let text = render_app(140, 30, &app).join("\n");
    assert!(
        text.contains("Foo") && text.contains("Bar"),
        "清除过滤后应恢复全部 Mod:\n{text}"
    );
}

#[test]
fn mod_page_uninstalled_view_shows_file_and_reason() {
    use crate::tui::model::{ModView, UninstalledMod};

    let mut app = App::new(Box::new(SampleSource::new()));
    app.open_mods_for("survival".to_owned());
    app.uninstalled_mods = vec![UninstalledMod {
        file: "broken.jar".to_owned(),
        reason: "invalid zip archive".to_owned(),
    }];
    app.mods_view = ModView::Uninstalled;
    app.rebuild_mod_rows();
    let text = render_app(140, 30, &app).join("\n");
    assert!(text.contains("broken.jar"), "未安装文件名缺失:\n{text}");
    assert!(
        text.contains("invalid zip archive"),
        "未安装原因缺失:\n{text}"
    );
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("未安装1"), "未安装计数缺失:\n{text}");
}

#[test]
fn checklist_modal_renders_scrolls_and_clicks() {
    use crate::tui::app::{DependencyIntent, Modal};
    use crate::tui::form::{Checklist, ChecklistItem};
    use crate::tui::hit::{ClickTarget, HitMap};

    let mut app = App::new(Box::new(SampleSource::new()));
    let items = (0..20)
        .map(|i| ChecklistItem {
            id: format!("mod-{i:02}.jar"),
            label: format!("Mod {i:02}"),
            detail: "依赖 target.jar".to_owned(),
        })
        .collect();
    let mut checklist = Checklist::new("停用 Mod · target.jar", "以下 Mod 依赖它", items);
    checklist.selected = 19;
    app.modal = Some(Modal::Checklist {
        checklist,
        intent: DependencyIntent::Disable {
            server: "survival".to_owned(),
            targets: vec!["target.jar".to_owned()],
        },
    });
    let lines = render_app(100, 24, &app);
    let text = lines.join("\n");
    assert!(text.contains("Mod 19"), "末尾项应滚动可见:\n{text}");
    assert!(text.contains("20/20"), "标题应显示已选数量:\n{text}");
    assert!(!text.contains("Mod 00"), "视口应随光标滚动:\n{text}");

    let backend = TestBackend::new(100, 24);
    let mut terminal = Terminal::new(backend).expect("terminal");
    let mut hits = HitMap::new();
    terminal
        .draw(|frame| ui::draw(frame, &app, &mut hits))
        .expect("draw");
    let (x, y) = hits
        .first_hit_matching(|target| matches!(target, ClickTarget::ChecklistRow(_)))
        .expect("checklist row should be clickable");
    app.handle_click(hits.hit(x, y).expect("hit checklist row"));
    match &app.modal {
        Some(Modal::Checklist { checklist, .. }) => assert_eq!(checklist.checked_count(), 19),
        _ => panic!("expected checklist modal"),
    }
}

#[test]
fn long_mod_list_keeps_viewport_when_moving_up_inside_visible_rows() {
    use crate::tui::keys::Chord;
    use crate::tui::model::{ModFit, ModRisk, ModRow};
    use crossterm::event::{KeyCode, KeyModifiers};

    let mut app = App::new(Box::new(SampleSource::new()));
    app.open_mods_for("survival".to_owned());
    app.mod_rows = (0..20)
        .map(|i| ModRow {
            file: format!("entry-{i:02}.jar"),
            name: format!("Entry {i:02}"),
            mod_id: None,
            version: "1.0".to_owned(),
            loaders: "fabric".to_owned(),
            mc: "1.21".to_owned(),
            java: Some(21),
            risk: ModRisk::Ok,
            fit: Some(ModFit::Installable),
            fit_issues: Vec::new(),
            missing_deps: Vec::new(),
            dependencies: Vec::new(),
            depends: Vec::new(),
            provides: Vec::new(),
            project: None,
            homepage: None,
            update: None,
        })
        .collect();
    app.rebuild_mod_rows();

    // 列表可视 16 行：向下选中末尾后窗口起点为 Entry 04
    for _ in 0..19 {
        app.handle_chord(Chord {
            code: KeyCode::Char('j'),
            mods: KeyModifiers::NONE,
        });
    }
    let down = render_app(100, 30, &app).join("\n");
    assert!(
        down.contains("Entry 04"),
        "向下滚动后首行应为 Entry 04:\n{down}"
    );
    assert!(
        !down.contains("Entry 03"),
        "向下滚动后 Entry 03 不应可见:\n{down}"
    );

    // 在可视区内向上选一行：窗口不应跟着上滚
    app.handle_chord(Chord {
        code: KeyCode::Char('k'),
        mods: KeyModifiers::NONE,
    });
    let up = render_app(100, 30, &app).join("\n");
    assert!(
        up.contains("Entry 04"),
        "向上选择仍在可视区内时不应滚动:\n{up}"
    );
    assert!(
        !up.contains("Entry 03"),
        "向上选择仍在可视区内时不应露出上一项:\n{up}"
    );
    assert!(up.contains("Entry 18"), "选中项应保持可见:\n{up}");
}

#[test]
fn mod_page_renders_views_rows_detail_and_click_targets() {
    use crate::tui::hit::{ClickTarget, HitMap};
    use crate::tui::model::{ModFit, ModRisk, ModRow, ModView};

    let mut app = App::new(Box::new(SampleSource::new()));
    app.open_mods_for("survival".to_owned());
    app.mod_rows = vec![
        ModRow {
            file: "foo.jar".to_owned(),
            name: "Foo".to_owned(),
            mod_id: Some("foo".to_owned()),
            version: "1.0".to_owned(),
            loaders: "fabric".to_owned(),
            mc: "1.21".to_owned(),
            java: Some(21),
            risk: ModRisk::Ok,
            fit: Some(ModFit::Installable),
            fit_issues: Vec::new(),
            missing_deps: Vec::new(),
            dependencies: vec!["bar".to_owned()],
            depends: vec!["bar".to_owned()],
            provides: Vec::new(),
            project: Some("mod/foo".to_owned()),
            homepage: None,
            update: Some("2.0".to_owned()),
        },
        ModRow {
            file: "bar.jar".to_owned(),
            name: "Bar".to_owned(),
            mod_id: None,
            version: "1.0".to_owned(),
            loaders: "fabric".to_owned(),
            mc: "1.21".to_owned(),
            java: Some(21),
            risk: ModRisk::Review,
            fit: Some(ModFit::Unclear),
            fit_issues: vec!["mc mismatch".to_owned()],
            missing_deps: vec!["dep".to_owned()],
            dependencies: Vec::new(),
            depends: Vec::new(),
            provides: Vec::new(),
            project: None,
            homepage: None,
            update: None,
        },
    ];
    app.rebuild_mod_rows();

    let text = render_app(140, 30, &app).join("\n");
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact.contains("Mod·survival"),
        "Mod 页应显示固定服务器:\n{text}"
    );
    assert!(compact.contains("未安装0"), "未安装视图标签缺失:\n{text}");
    assert!(compact.contains("已停用0"), "已停用视图标签缺失:\n{text}");
    assert!(
        !text.contains("显示 1 / 1"),
        "列表顶部不应显示已安装计数状态行:\n{text}"
    );
    assert!(compact.contains("已启用2"), "视图计数缺失:\n{text}");
    assert!(compact.contains("问题1"), "问题视图计数缺失:\n{text}");
    assert!(compact.contains("可更新1"), "更新视图计数缺失:\n{text}");
    assert!(compact.contains("Foo"), "Mod 行缺失:\n{text}");
    assert!(compact.contains("fabric"), "加载器列缺失:\n{text}");
    assert!(compact.contains("Mod详情"), "Mod 详情区缺失:\n{text}");
    assert!(compact.contains("foo.jar"), "详情文件名缺失:\n{text}");
    assert!(compact.contains("依赖:bar"), "详情依赖缺失:\n{text}");
    assert!(compact.contains("项目mod/foo"), "详情项目缺失:\n{text}");

    let backend = TestBackend::new(140, 30);
    let mut terminal = Terminal::new(backend).expect("terminal");
    let mut hits = HitMap::new();
    terminal
        .draw(|frame| ui::draw(frame, &app, &mut hits))
        .expect("draw");
    let (x, y) = hits
        .first_hit_matching(|t| matches!(t, ClickTarget::ModView(ModView::Issues)))
        .expect("Mod 视图标签应可点击");
    app.handle_click(hits.hit(x, y).expect("命中视图标签"));
    assert_eq!(app.mods_view, ModView::Issues);
    assert_eq!(app.tab_rows.len(), 1);
}

#[test]
fn server_resource_modal_renders_and_is_clickable() {
    use crate::tui::hit::{ClickTarget, HitMap};
    use crate::tui::keys::Action;
    use crate::tui::tab::Tab;

    let mut app = App::new(Box::new(SampleSource::new()));
    app.apply(Action::OpenServerResources);
    let text = render_app(120, 30, &app).join("\n");
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact.contains("资源·survival"),
        "资源菜单标题缺失:\n{text}"
    );
    assert!(compact.contains("控制台"), "控制台项缺失:\n{text}");
    assert!(compact.contains("备份"), "备份项缺失:\n{text}");
    assert!(compact.contains("Mod"), "Mod 项缺失:\n{text}");

    let backend = TestBackend::new(120, 30);
    let mut terminal = Terminal::new(backend).expect("terminal");
    let mut hits = HitMap::new();
    terminal
        .draw(|frame| ui::draw(frame, &app, &mut hits))
        .expect("draw");
    let (x, y) = hits
        .first_hit_matching(|t| matches!(t, ClickTarget::ResourceChoose(2)))
        .expect("Mod 资源项应可点击");
    app.handle_click(hits.hit(x, y).expect("命中 Mod 资源项"));
    assert_eq!(app.tab, Tab::Mods);
    assert_eq!(app.mods_server.as_deref(), Some("survival"));
}
