//! App 状态机单元测试

use super::*;
use crate::tui::data::SampleSource;
use crate::tui::model::{ModFit, ModRisk, ModRow, UninstalledMod, mod_homepage};

fn app() -> App {
    App::new(Box::new(SampleSource::new()))
}

fn mod_row(file: &str, name: &str) -> ModRow {
    ModRow {
        file: file.to_owned(),
        name: name.to_owned(),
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
    }
}

#[derive(Clone, Default)]
struct ModLog {
    disabled: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    enabled: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    removed: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

struct ModActionSource {
    log: ModLog,
    start: Option<StartResult>,
}

impl ModActionSource {
    fn new() -> (Self, ModLog) {
        let log = ModLog::default();
        (
            Self {
                log: log.clone(),
                start: None,
            },
            log,
        )
    }
}

impl DataSource for ModActionSource {
    fn workspace(&self) -> WorkspaceView {
        WorkspaceView::sample()
    }
    fn console(&self, _server: &str) -> Vec<ConsoleLine> {
        Vec::new()
    }
    fn tab_rows(&self, _tab: Tab, _server: Option<&str>) -> Vec<RowItem> {
        Vec::new()
    }
    fn mod_disable(&self, _server: &str, file: &str) -> Result<String, String> {
        self.log.disabled.lock().expect("log").push(file.to_owned());
        Ok(format!("已停用 {file}"))
    }
    fn mod_enable(&self, _server: &str, file: &str) -> Result<String, String> {
        self.log.enabled.lock().expect("log").push(file.to_owned());
        Ok(format!("已启用 {file}"))
    }
    fn mod_remove(&self, _server: &str, file: &str) -> Result<String, String> {
        self.log.removed.lock().expect("log").push(file.to_owned());
        Ok(format!("已移除 {file}"))
    }
    fn start_server(&self, _name: &str, _accept_eula: bool) -> StartResult {
        match &self.start {
            Some(StartResult::ModsBlocked { name, issues }) => StartResult::ModsBlocked {
                name: name.clone(),
                issues: issues.clone(),
            },
            _ => StartResult::Err("unexpected".to_owned()),
        }
    }
}

fn dep_mod_row(
    file: &str,
    name: &str,
    mod_id: &str,
    depends: &[&str],
    provides: &[&str],
) -> ModRow {
    let mut row = mod_row(file, name);
    row.mod_id = Some(mod_id.to_owned());
    row.depends = depends.iter().map(|id| (*id).to_owned()).collect();
    row.provides = provides.iter().map(|id| (*id).to_owned()).collect();
    row
}

type PropsLog = std::sync::Arc<std::sync::Mutex<Vec<Vec<(String, String)>>>>;

struct PropsSource {
    entries: Vec<(String, String)>,
    saved: PropsLog,
}

impl PropsSource {
    fn new(entries: Vec<(String, String)>) -> (Self, PropsLog) {
        let saved = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        (
            Self {
                entries,
                saved: std::sync::Arc::clone(&saved),
            },
            saved,
        )
    }
}

impl DataSource for PropsSource {
    fn workspace(&self) -> WorkspaceView {
        WorkspaceView::sample()
    }
    fn console(&self, _server: &str) -> Vec<ConsoleLine> {
        Vec::new()
    }
    fn tab_rows(&self, _tab: Tab, _server: Option<&str>) -> Vec<RowItem> {
        Vec::new()
    }
    fn server_props_entries(&self, _name: &str) -> Result<Vec<(String, String)>, String> {
        Ok(self.entries.clone())
    }
    fn server_props_set(
        &self,
        _name: &str,
        updates: &[(String, String)],
    ) -> Result<String, String> {
        self.saved.lock().unwrap().push(updates.to_vec());
        Ok(format!("已写入 {} 项属性（重启生效）", updates.len()))
    }
}

fn props_app(entries: Vec<(String, String)>) -> (App, PropsLog) {
    let (source, saved) = PropsSource::new(entries);
    (App::new(Box::new(source)), saved)
}

fn chord(code: KeyCode) -> Chord {
    Chord {
        code,
        mods: KeyModifiers::NONE,
    }
}

fn ctrl_s() -> Chord {
    Chord {
        code: KeyCode::Char('s'),
        mods: KeyModifiers::CONTROL,
    }
}

#[test]
fn starts_normal_on_list() {
    let a = app();
    assert_eq!(a.mode, Mode::Normal);
    assert_eq!(a.pane, Pane::List);
    assert!(!a.console.is_empty());
}

#[test]
fn leader_space_then_s_runs_start() {
    let mut a = app();
    a.handle_chord(chord(KeyCode::Char(' ')));
    assert_eq!(a.mode, Mode::Normal);
    assert!(a.space_menu_open(), "Space 打开当前页菜单");
    a.handle_chord(chord(KeyCode::Char('s')));
    assert!(a.prefix.is_empty());
    assert!(a.toast.is_some());
}

#[test]
fn colon_no_longer_enters_command_mode() {
    let mut a = app();
    a.handle_chord(chord(KeyCode::Char(':')));
    assert_eq!(a.mode, Mode::Normal);
    assert!(!a.should_quit);
}

#[test]
fn page_menu_requires_space_prefix() {
    let mut a = app();
    a.handle_chord(chord(KeyCode::Char('s')));
    assert!(a.toast.is_none(), "未按 Space 时 s 不应触发启动");
    assert_eq!(a.mode, Mode::Normal);
    // 按 Space 打开菜单，再按 s 触发启动
    a.handle_chord(chord(KeyCode::Char(' ')));
    assert!(a.space_menu_open());
    a.handle_chord(chord(KeyCode::Char('s')));
    assert!(a.toast.is_some(), "Space s 应触发启动");
    assert!(!a.space_menu_open());
    // 备份页菜单
    a.apply(Action::Tab(2));
    assert_eq!(a.tab, Tab::Backups);
    a.handle_chord(chord(KeyCode::Char(' ')));
    a.handle_chord(chord(KeyCode::Char('c')));
    assert!(
        matches!(a.modal, Some(Modal::Form { .. })),
        "Space c 在备份页应打开创建备份表单"
    );
}

#[test]
fn select_mode_multi_select() {
    let mut a = app();
    a.handle_chord(chord(KeyCode::Char('V')));
    assert_eq!(a.mode, Mode::Select);
    a.handle_chord(chord(KeyCode::Char('j')));
    // 初始选中 0，下移到 1 并扩展
    assert!(a.selection.contains(&0) && a.selection.contains(&1));
    a.handle_chord(chord(KeyCode::Esc));
    assert_eq!(a.mode, Mode::Normal);
    assert!(a.selection.is_empty());
}

#[test]
fn insert_mode_sends_console_command() {
    let mut a = app();
    a.apply(Action::FocusInput);
    assert_eq!(a.mode, Mode::Insert);
    for c in "say hi".chars() {
        a.handle_chord(chord(KeyCode::Char(c)));
    }
    a.handle_chord(chord(KeyCode::Enter));
    assert!(a.toast.as_deref().unwrap_or_default().contains("say hi"));
    assert!(a.input.is_empty());
    assert!(
        a.console.iter().any(|line| line.text.contains("say hi")),
        "发送的命令应回显在控制台"
    );
}

#[test]
fn opening_console_enters_insert_mode() {
    let mut a = app();
    a.apply(Action::OpenConsole);
    assert_eq!(a.pane, Pane::Console);
    assert_eq!(a.mode, Mode::Insert);
}

#[test]
fn esc_steps_back_through_modes() {
    let mut a = app();
    a.apply(Action::FocusInput);
    a.handle_chord(chord(KeyCode::Esc));
    assert_eq!(a.mode, Mode::Normal);
    // 从控制台输入按 Esc 直接回到服务器列表
    assert_eq!(a.pane, Pane::List);
}

#[test]
fn theme_cycles_through_all() {
    let mut a = app();
    assert_eq!(a.theme_name, "dark");
    a.apply(Action::CycleTheme);
    assert_eq!(a.theme_name, "light");
    a.apply(Action::CycleTheme);
    assert_eq!(a.theme_name, "high-contrast");
    a.apply(Action::CycleTheme);
    assert_eq!(a.theme_name, "dark");
}

#[test]
fn set_theme_by_name_and_unknown_keeps() {
    let mut a = app();
    assert!(a.set_theme("light"));
    assert_eq!(a.theme_name, "light");
    assert!(!a.set_theme("nope"));
    assert_eq!(a.theme_name, "light");
}

#[test]
fn sort_by_status_puts_running_first() {
    let mut a = app();
    assert!(a.sort_by_key("status"));
    assert_eq!(a.view.servers[0].status, StatusKind::Running);
    // 选中项按名字保留（初始选中 survival）
    assert_eq!(a.view.servers[a.view.selected].name, "survival");
}

#[test]
fn server_settings_without_source_toasts() {
    let mut a = app();
    a.apply(Action::Run(ActionId::ServerSet));
    // SampleSource 不支持设置，应给出提示而非 panic
    assert!(a.modal.is_none());
    assert!(a.toast.is_some());
}

fn clickable_target(app: &App, wanted: ClickTarget) -> ClickTarget {
    let backend = ratatui::backend::TestBackend::new(100, 30);
    let mut terminal = ratatui::Terminal::new(backend).expect("terminal");
    let mut hits = crate::tui::hit::HitMap::new();
    terminal
        .draw(|frame| crate::tui::ui::draw(frame, app, &mut hits))
        .expect("draw");
    let (x, y) = hits
        .first_hit_matching(|target| target == wanted)
        .unwrap_or_else(|| panic!("{wanted:?} should be clickable"));
    hits.hit(x, y).expect("click target")
}

fn form_filter_target(app: &App) -> ClickTarget {
    clickable_target(app, ClickTarget::FormFilter)
}

fn form_arrow_target(app: &App, code: KeyCode) -> ClickTarget {
    let backend = ratatui::backend::TestBackend::new(100, 30);
    let mut terminal = ratatui::Terminal::new(backend).expect("terminal");
    let mut hits = crate::tui::hit::HitMap::new();
    terminal
        .draw(|frame| crate::tui::ui::draw(frame, app, &mut hits))
        .expect("draw");
    let (x, y) = hits
        .first_hit_matching(|t| {
            matches!(
                t,
                ClickTarget::Key(Chord {
                    code: hit_code,
                    ..
                }) if hit_code == code
            )
        })
        .expect("choice arrow should be clickable");
    hits.hit(x, y).expect("click choice arrow")
}

#[test]
fn settings_form_lists_fields_and_inline_edits() {
    use crate::tui::form::Field;
    use std::sync::{Arc, Mutex};

    struct SettingsSource {
        saved: Arc<Mutex<Vec<(String, String)>>>,
    }
    impl DataSource for SettingsSource {
        fn workspace(&self) -> WorkspaceView {
            WorkspaceView::sample()
        }
        fn console(&self, _s: &str) -> Vec<ConsoleLine> {
            Vec::new()
        }
        fn tab_rows(&self, _t: Tab, _s: Option<&str>) -> Vec<RowItem> {
            Vec::new()
        }
        fn settings_form(&self, _name: &str) -> Result<Vec<Field>, String> {
            Ok(vec![
                Field::text("ram", "内存", "2048"),
                Field::choice(
                    "autostart",
                    "自启",
                    "true",
                    vec![
                        crate::tui::form::ChoiceOption::new("true", "true"),
                        crate::tui::form::ChoiceOption::new("false", "false"),
                    ],
                ),
            ])
        }
        fn apply_settings(
            &self,
            _name: &str,
            pairs: &[(String, String)],
        ) -> Result<String, String> {
            *self.saved.lock().unwrap() = pairs.to_vec();
            Ok("已保存".to_owned())
        }
    }

    let saved = Arc::new(Mutex::new(Vec::new()));
    let mut a = App::new(Box::new(SettingsSource {
        saved: Arc::clone(&saved),
    }));
    a.apply(Action::Run(ActionId::ServerSet));
    match &a.modal {
        Some(Modal::Form {
            form,
            purpose: FormPurpose::Settings,
        }) => {
            assert_eq!(form.fields.len(), 2);
            assert_eq!(form.selected, 0);
            assert!(!form.is_editing());
        }
        _ => panic!("expected settings form"),
    }
    // j/k 上下切换
    a.handle_chord(chord(KeyCode::Char('j')));
    match &a.modal {
        Some(Modal::Form { form, .. }) => assert_eq!(form.selected, 1),
        _ => panic!("expected form"),
    }
    a.handle_chord(chord(KeyCode::Char('k')));
    // 回车编辑文本，回车确认
    a.handle_chord(chord(KeyCode::Enter));
    a.handle_chord(chord(KeyCode::Backspace));
    a.handle_chord(chord(KeyCode::Char('0')));
    a.handle_chord(chord(KeyCode::Enter));
    // 下移编辑选择项，左右切换
    a.handle_chord(chord(KeyCode::Down));
    a.handle_chord(chord(KeyCode::Enter));
    // 点击值两侧的箭头等同于按左右键
    a.handle_click(form_arrow_target(&a, KeyCode::Left));
    match &a.modal {
        Some(Modal::Form { form, .. }) => assert_eq!(form.fields[1].value, "false"),
        _ => panic!("expected form"),
    }
    let right = form_arrow_target(&a, KeyCode::Right);
    a.handle_click(right);
    match &a.modal {
        Some(Modal::Form { form, .. }) => assert_eq!(form.fields[1].value, "true"),
        _ => panic!("expected form"),
    }
    a.handle_click(right);
    match &a.modal {
        Some(Modal::Form { form, .. }) => assert_eq!(form.fields[1].value, "false"),
        _ => panic!("expected form"),
    }
    a.handle_chord(chord(KeyCode::Enter));
    a.handle_chord(chord(KeyCode::Char('y')));
    assert!(a.modal.is_none());
    let pairs = saved.lock().unwrap().clone();
    assert_eq!(
        pairs,
        vec![
            ("ram".to_owned(), "2040".to_owned()),
            ("autostart".to_owned(), "false".to_owned())
        ]
    );
}

#[test]
fn settings_form_dynamic_field_opens_picker_and_returns() {
    use crate::tui::form::Field;
    use std::sync::{Arc, Mutex};

    struct SettingsSource {
        saved: Arc<Mutex<Vec<(String, String)>>>,
    }
    impl DataSource for SettingsSource {
        fn workspace(&self) -> WorkspaceView {
            WorkspaceView::sample()
        }
        fn console(&self, _s: &str) -> Vec<ConsoleLine> {
            Vec::new()
        }
        fn tab_rows(&self, _t: Tab, _s: Option<&str>) -> Vec<RowItem> {
            Vec::new()
        }
        fn settings_form(&self, _name: &str) -> Result<Vec<Field>, String> {
            Ok(vec![
                Field::dynamic("java-version", "Java 大版本", ""),
                Field::number("ram", "内存", "2048", 128, 1_048_576),
                Field::choice(
                    "autostart",
                    "自启",
                    "true",
                    vec![
                        crate::tui::form::ChoiceOption::new("true", "true"),
                        crate::tui::form::ChoiceOption::new("false", "false"),
                    ],
                ),
            ])
        }
        fn field_choices(&self, key: &str) -> Result<Vec<String>, String> {
            assert_eq!(key, "java-version");
            Ok(vec!["21".to_owned(), "17".to_owned()])
        }
        fn apply_settings(
            &self,
            _name: &str,
            pairs: &[(String, String)],
        ) -> Result<String, String> {
            *self.saved.lock().unwrap() = pairs.to_vec();
            Ok("已保存".to_owned())
        }
    }

    let saved = Arc::new(Mutex::new(Vec::new()));
    let mut a = App::new(Box::new(SettingsSource {
        saved: Arc::clone(&saved),
    }));
    a.apply(Action::Run(ActionId::ServerSet));
    // 回车动态字段 → 打开选择列表
    a.handle_chord(chord(KeyCode::Enter));
    match &a.modal {
        Some(Modal::Picker {
            picker,
            purpose: PickerPurpose::FormField { field: 0 },
        }) => {
            assert_eq!(picker.items, vec!["21".to_owned(), "17".to_owned()]);
        }
        _ => panic!("expected form field picker"),
    }
    // 选择后回到设置面板，并回填值
    a.handle_chord(chord(KeyCode::Enter));
    match &a.modal {
        Some(Modal::Form {
            form,
            purpose: FormPurpose::Settings,
        }) => {
            assert_eq!(form.fields[0].value, "21");
            assert_eq!(form.selected, 0);
        }
        _ => panic!("expected settings form after pick"),
    }
    a.handle_chord(chord(KeyCode::Char('y')));
    assert!(a.modal.is_none());
    let pairs = saved.lock().unwrap().clone();
    assert_eq!(pairs[0], ("java-version".to_owned(), "21".to_owned()));
}

#[test]
fn settings_optional_field_can_choose_unset() {
    use crate::tui::form::Field;
    use std::sync::{Arc, Mutex};

    struct SettingsSource {
        saved: Arc<Mutex<Vec<(String, String)>>>,
    }
    impl DataSource for SettingsSource {
        fn workspace(&self) -> WorkspaceView {
            WorkspaceView::sample()
        }
        fn console(&self, _s: &str) -> Vec<ConsoleLine> {
            Vec::new()
        }
        fn tab_rows(&self, _t: Tab, _s: Option<&str>) -> Vec<RowItem> {
            Vec::new()
        }
        fn settings_form(&self, _name: &str) -> Result<Vec<Field>, String> {
            Ok(vec![
                Field::dynamic("java-version", "Java 大版本", "21").optional(),
            ])
        }
        fn field_choices(&self, _key: &str) -> Result<Vec<String>, String> {
            Ok(vec!["21".to_owned(), "17".to_owned()])
        }
        fn apply_settings(
            &self,
            _name: &str,
            pairs: &[(String, String)],
        ) -> Result<String, String> {
            *self.saved.lock().unwrap() = pairs.to_vec();
            Ok("已保存".to_owned())
        }
    }

    let saved = Arc::new(Mutex::new(Vec::new()));
    let mut a = App::new(Box::new(SettingsSource {
        saved: Arc::clone(&saved),
    }));
    a.apply(Action::Run(ActionId::ServerSet));
    a.handle_chord(chord(KeyCode::Enter));
    match &a.modal {
        Some(Modal::Picker { picker, .. }) => {
            assert_eq!(picker.items[0], "不设置");
            assert_eq!(picker.selected, 1, "默认应定位到当前值 21");
        }
        _ => panic!("expected picker"),
    }
    // 上移到「不设置」并确认
    a.handle_chord(chord(KeyCode::Up));
    a.handle_chord(chord(KeyCode::Enter));
    match &a.modal {
        Some(Modal::Form { form, .. }) => assert_eq!(form.fields[0].value, ""),
        _ => panic!("expected form"),
    }
    a.handle_chord(chord(KeyCode::Char('y')));
    assert_eq!(
        saved.lock().unwrap().as_slice(),
        [("java-version".to_owned(), String::new())]
    );
}

#[test]
fn form_field_picker_cancel_restores_form() {
    use crate::tui::form::Field;

    struct SettingsSource;
    impl DataSource for SettingsSource {
        fn workspace(&self) -> WorkspaceView {
            WorkspaceView::sample()
        }
        fn console(&self, _s: &str) -> Vec<ConsoleLine> {
            Vec::new()
        }
        fn tab_rows(&self, _t: Tab, _s: Option<&str>) -> Vec<RowItem> {
            Vec::new()
        }
        fn settings_form(&self, _name: &str) -> Result<Vec<Field>, String> {
            Ok(vec![Field::dynamic("java-version", "Java 大版本", "")])
        }
        fn field_choices(&self, _key: &str) -> Result<Vec<String>, String> {
            Ok(vec!["21".to_owned()])
        }
    }

    let mut a = App::new(Box::new(SettingsSource));
    a.apply(Action::Run(ActionId::ServerSet));
    a.handle_chord(chord(KeyCode::Enter));
    assert!(matches!(a.modal, Some(Modal::Picker { .. })));
    a.handle_chord(chord(KeyCode::Esc));
    match &a.modal {
        Some(Modal::Form {
            purpose: FormPurpose::Settings,
            ..
        }) => {}
        _ => panic!("cancel should restore the settings form"),
    }
}

#[test]
fn set_toast_sets_message() {
    let mut a = app();
    a.set_toast("hi");
    assert_eq!(a.toast.as_deref(), Some("hi"));
}

#[test]
fn toast_expires_after_ttl() {
    let mut a = app();
    a.set_toast("hi");
    // 未到期：保留
    a.expire_toast(std::time::Instant::now());
    assert_eq!(a.toast.as_deref(), Some("hi"));
    // 超过 TTL：清空
    a.expire_toast(std::time::Instant::now() + TOAST_TTL + std::time::Duration::from_millis(1));
    assert!(a.toast.is_none(), "提示应在 TTL 后自动消失");
}

#[test]
fn set_toast_resets_deadline() {
    let mut a = app();
    a.set_toast("first");
    let first = a.toast_deadline.expect("deadline set");
    // 稍后再设一条，计时应重置（新的截止时间不早于旧值）
    a.set_toast("second");
    assert_eq!(a.toast.as_deref(), Some("second"));
    let second = a.toast_deadline.expect("deadline set");
    assert!(second >= first);
}

#[test]
fn backup_delete_opens_typed_confirm() {
    let mut a = app();
    a.apply(Action::Tab(2)); // 备份页
    assert_eq!(a.tab, Tab::Backups);
    assert_eq!(a.row_selected, 0);
    a.apply(Action::Run(ActionId::ServerBackupDelete));
    match &a.modal {
        Some(Modal::Confirm { dialog, .. }) => {
            assert_eq!(dialog.expect.as_deref(), Some("survival"));
        }
        _ => panic!("expected confirm modal"),
    }
    // Esc 取消
    a.handle_chord(chord(KeyCode::Esc));
    assert!(a.modal.is_none());
}

#[test]
fn backup_delete_requires_server_name_then_y_confirmation() {
    let mut a = app();
    a.apply(Action::Tab(2));
    a.apply(Action::Run(ActionId::ServerBackupDelete));
    // 错误输入 + 回车：不执行
    a.handle_chord(chord(KeyCode::Char('x')));
    a.handle_chord(chord(KeyCode::Enter));
    match &a.modal {
        Some(Modal::Confirm { dialog, .. }) => {
            assert_eq!(dialog.expect.as_deref(), Some("survival"));
        }
        _ => panic!("expected first confirm modal"),
    }
    // 输入正确服务器名并回车，进入不可撤销二次确认
    a.handle_chord(chord(KeyCode::Backspace));
    for c in "survival".chars() {
        a.handle_chord(chord(KeyCode::Char(c)));
    }
    a.handle_chord(chord(KeyCode::Enter));
    match &a.modal {
        Some(Modal::Confirm { dialog, .. }) => {
            assert!(dialog.expect.is_none(), "第二段应为 y/n 确认");
            assert!(dialog.message.contains("不可撤销"));
        }
        _ => panic!("expected irreversible confirmation"),
    }
    // 输入 Y 后才真正删除
    a.handle_chord(chord(KeyCode::Char('Y')));
    assert!(a.modal.is_none());
    assert!(a.toast.as_deref().unwrap_or_default().contains("删除快照"));
}

#[test]
fn java_uninstall_opens_confirm() {
    let mut a = app();
    a.apply(Action::Tab(3)); // Java 页
    assert_eq!(a.tab, Tab::Java);
    a.apply(Action::Run(ActionId::JavaUninstall));
    assert!(matches!(a.modal, Some(Modal::Confirm { .. })));
}

#[test]
fn plugin_action_requires_plugin_tab() {
    let mut a = app();
    // 停在服务器页
    a.apply(Action::Run(ActionId::PluginEnable));
    assert!(a.modal.is_none());
    assert!(a.toast.as_deref().unwrap_or_default().contains("插件"));
}

#[test]
fn plugin_action_without_source_toasts() {
    let mut a = app();
    a.apply(Action::Tab(5)); // 插件页
    assert_eq!(a.tab, Tab::Plugins);
    a.apply(Action::Run(ActionId::PluginEnable));
    assert!(a.modal.is_none());
    assert!(a.toast.is_some());
}

#[test]
fn java_install_opens_form_and_submits() {
    let mut a = app();
    a.apply(Action::Run(ActionId::JavaInstall));
    assert!(matches!(
        a.modal,
        Some(Modal::Form {
            purpose: FormPurpose::JavaInstall,
            ..
        })
    ));
    // Ctrl+S 不再保存表单
    a.handle_chord(ctrl_s());
    assert!(a.modal.is_some());
    // 表单列表默认值按 y 直接保存
    a.handle_chord(chord(KeyCode::Char('y')));
    assert!(a.modal.is_none());
    // SampleSource 的 java_install 是空实现，但提示已设置
    assert!(a.toast.is_some());
}

#[test]
fn server_create_opens_variant_picker() {
    let mut a = app();
    a.apply(Action::Run(ActionId::ServerCreate));
    assert!(matches!(
        a.modal,
        Some(Modal::Picker {
            purpose: PickerPurpose::CreateVariant,
            ..
        })
    ));
}

#[test]
fn server_create_variant_keeps_popup_in_loading_then_versions() {
    let mut a = app();
    a.apply(Action::Run(ActionId::ServerCreate));
    // 选中第一个变体：弹窗不关闭，原地进入加载态
    a.handle_chord(chord(KeyCode::Enter));
    assert_eq!(a.create_variant.as_deref(), Some("vanilla"));
    match &a.modal {
        Some(Modal::Picker { picker, purpose }) => {
            assert!(picker.loading, "选变体后应显示加载中");
            assert!(matches!(purpose, PickerPurpose::CreateVersion));
        }
        _ => panic!("expected loading picker"),
    }
    // 版本就绪：同一弹窗内填入列表
    a.on_versions(
        "vanilla",
        vec!["1.21.1".to_owned(), "1.20.1".to_owned()],
        None,
    );
    match &a.modal {
        Some(Modal::Picker { picker, .. }) => {
            assert!(!picker.loading);
            assert_eq!(picker.items.len(), 2);
        }
        _ => panic!("expected version picker"),
    }
    // 选版本 → 命名表单
    a.handle_chord(chord(KeyCode::Enter));
    assert!(matches!(
        a.modal,
        Some(Modal::Form {
            purpose: FormPurpose::ServerCreate,
            ..
        })
    ));
}

#[test]
fn server_create_requires_name() {
    let mut a = app();
    a.apply(Action::Run(ActionId::ServerCreate));
    a.handle_chord(chord(KeyCode::Enter)); // 选变体
    a.on_versions("vanilla", vec!["1.21.1".to_owned()], None);
    a.handle_chord(chord(KeyCode::Enter)); // 选版本 → 命名表单
    // 名称默认空，直接保存提交
    a.handle_chord(chord(KeyCode::Char('y')));
    assert_eq!(a.toast.as_deref(), Some("服务器名不能为空"));
    // 仍停在命名表单
    assert!(matches!(
        a.modal,
        Some(Modal::Form {
            purpose: FormPurpose::ServerCreate,
            ..
        })
    ));
}

#[test]
fn server_create_submits_with_name() {
    let mut a = app();
    a.apply(Action::Run(ActionId::ServerCreate));
    a.handle_chord(chord(KeyCode::Enter)); // 选变体
    a.on_versions("vanilla", vec!["1.21.1".to_owned()], None);
    a.handle_chord(chord(KeyCode::Enter)); // 选版本 → 命名表单
    // 回车进入行内编辑，输入名称，回车确认，y 保存
    a.handle_chord(chord(KeyCode::Enter));
    for c in "myserver".chars() {
        a.handle_chord(chord(KeyCode::Char(c)));
    }
    a.handle_chord(chord(KeyCode::Enter));
    a.handle_chord(chord(KeyCode::Char('y')));
    assert!(a.modal.is_none());
    assert!(a.toast.as_deref().unwrap_or_default().contains("正在创建"));
}

#[test]
fn server_remove_confirms_with_typed_name_then_unregisters() {
    let mut a = app();
    a.apply(Action::Run(ActionId::ServerRemove));
    // 先选处理方式：默认「仅注销」
    match &a.modal {
        Some(Modal::Picker { purpose, .. }) => {
            assert!(matches!(
                purpose,
                PickerPurpose::RemoveServer { name } if name == "survival"
            ));
        }
        _ => panic!("expected remove picker"),
    }
    a.handle_chord(chord(KeyCode::Enter));
    match &a.modal {
        Some(Modal::Confirm { dialog, .. }) => {
            assert_eq!(dialog.expect.as_deref(), Some("survival"));
        }
        _ => panic!("expected typed confirm"),
    }
    for c in "survival".chars() {
        a.handle_chord(chord(KeyCode::Char(c)));
    }
    a.handle_chord(chord(KeyCode::Enter));
    assert!(a.modal.is_none());
    assert!(a.toast.as_deref().unwrap_or_default().contains("已注销"));
}

#[test]
fn server_remove_purge_selects_dangerous_branch() {
    let mut a = app();
    a.apply(Action::Run(ActionId::ServerRemove));
    a.handle_chord(chord(KeyCode::Down));
    a.handle_chord(chord(KeyCode::Enter));
    match &a.modal {
        Some(Modal::Confirm { pending, .. }) => {
            assert!(matches!(pending, Pending::RemoveServer { purge: true, .. }));
        }
        _ => panic!("expected typed confirm"),
    }
}

#[test]
fn server_create_modpack_walks_project_and_version() {
    let mut a = app();
    a.apply(Action::Run(ActionId::ServerCreate));
    for _ in 0..3 {
        a.handle_chord(chord(KeyCode::Down)); // vanilla → modrinth
    }
    a.handle_chord(chord(KeyCode::Enter));
    assert_eq!(a.create_source.as_deref(), Some("modrinth"));
    match &a.modal {
        Some(Modal::Picker { picker, purpose }) => {
            assert!(matches!(purpose, PickerPurpose::CreateModpackProject));
            assert!(picker.loading);
            assert!(picker.search_on_enter);
        }
        _ => panic!("expected modpack project picker"),
    }
    a.on_modpacks(
        "modrinth",
        None,
        0,
        20,
        1,
        vec![ChoiceItem {
            id: "abc".to_owned(),
            label: "Fabulously Optimized".to_owned(),
        }],
        None,
    );
    a.handle_chord(chord(KeyCode::Enter));
    assert_eq!(a.create_modpack_project.as_deref(), Some("abc"));
    match &a.modal {
        Some(Modal::Picker { picker, purpose }) => {
            assert!(matches!(purpose, PickerPurpose::CreateModpackVersion));
            assert!(picker.loading);
            assert!(!picker.search_on_enter);
        }
        _ => panic!("expected modpack version picker"),
    }
    a.on_modpack_versions(
        "modrinth",
        "abc",
        vec![ChoiceItem {
            id: "v1".to_owned(),
            label: "1.0.0 · release · 服务端".to_owned(),
        }],
        None,
    );
    a.handle_chord(chord(KeyCode::Enter));
    assert!(matches!(
        a.modal,
        Some(Modal::Form {
            purpose: FormPurpose::ServerCreate,
            ..
        })
    ));
    a.handle_chord(chord(KeyCode::Enter));
    for c in "pack1".chars() {
        a.handle_chord(chord(KeyCode::Char(c)));
    }
    a.handle_chord(chord(KeyCode::Enter));
    a.handle_chord(chord(KeyCode::Char('y')));
    assert!(a.modal.is_none());
    let toast = a.toast.as_deref().unwrap_or_default();
    assert!(toast.contains("正在创建"));
    assert!(toast.contains("Fabulously Optimized"));
}

#[test]
fn modpack_search_pagination_selects_nav_item_and_hotkey() {
    let mut a = app();
    a.apply(Action::Run(ActionId::ServerCreate));
    for _ in 0..3 {
        a.handle_chord(chord(KeyCode::Down));
    }
    a.handle_chord(chord(KeyCode::Enter));
    a.on_modpacks(
        "modrinth",
        None,
        0,
        20,
        45,
        vec![ChoiceItem {
            id: "abc".to_owned(),
            label: "Alpha".to_owned(),
        }],
        None,
    );
    match &a.modal {
        Some(Modal::Picker { picker, purpose }) => {
            assert!(matches!(purpose, PickerPurpose::CreateModpackProject));
            assert_eq!(
                picker.page_nav(),
                vec![crate::tui::form::PickerPageNav::Next(1)]
            );
        }
        _ => panic!("expected modpack project picker"),
    }
    // 列表末尾的「下一页」项可直接选中
    a.handle_chord(chord(KeyCode::End));
    a.handle_chord(chord(KeyCode::Enter));
    match &a.modal {
        Some(Modal::Picker { picker, purpose }) => {
            assert!(matches!(purpose, PickerPurpose::CreateModpackProject));
            assert!(picker.loading, "选择下一页后应重新请求");
        }
        _ => panic!("expected modpack project picker"),
    }
    a.on_modpacks(
        "modrinth",
        None,
        1,
        20,
        45,
        vec![ChoiceItem {
            id: "def".to_owned(),
            label: "Beta".to_owned(),
        }],
        None,
    );
    match &a.modal {
        Some(Modal::Picker { picker, purpose }) => {
            assert!(matches!(purpose, PickerPurpose::CreateModpackProject));
            assert_eq!(
                picker.page_nav(),
                vec![
                    crate::tui::form::PickerPageNav::Prev(0),
                    crate::tui::form::PickerPageNav::Next(2)
                ]
            );
        }
        _ => panic!("expected modpack project picker"),
    }
    // PageUp / PageDown 快捷键翻页
    a.handle_chord(chord(KeyCode::PageUp));
    assert!(matches!(
        a.modal,
        Some(Modal::Picker { picker, .. }) if picker.loading
    ));
}

#[test]
#[allow(clippy::too_many_lines)]
fn server_create_chooses_workspace_before_variant_and_passes_it() {
    type CreatedLog = std::sync::Arc<std::sync::Mutex<Vec<(Option<String>, String)>>>;
    struct WorkspaceSource {
        created: CreatedLog,
    }
    impl DataSource for WorkspaceSource {
        fn workspace(&self) -> WorkspaceView {
            WorkspaceView::sample()
        }
        fn console(&self, _server: &str) -> Vec<ConsoleLine> {
            Vec::new()
        }
        fn tab_rows(&self, _tab: Tab, _server: Option<&str>) -> Vec<RowItem> {
            Vec::new()
        }
        fn workspace_choices(&self) -> Result<Vec<ChoiceItem>, String> {
            Ok(vec![
                ChoiceItem {
                    id: "local/main".to_owned(),
                    label: "main".to_owned(),
                },
                ChoiceItem {
                    id: "prod/w1".to_owned(),
                    label: "prod/w1".to_owned(),
                },
            ])
        }
        fn variant_choices_for(&self, workspace: Option<&str>) -> Vec<String> {
            assert_eq!(workspace, Some("prod/w1"));
            vec!["modrinth".to_owned()]
        }
        fn modpack_source_of_for(&self, _workspace: Option<&str>, variant: &str) -> Option<String> {
            (variant == "modrinth").then(|| "modrinth".to_owned())
        }
        fn request_modpacks(
            &self,
            _source: &str,
            _keyword: Option<&str>,
            _page: usize,
            _page_size: usize,
        ) {
        }
        fn server_create_modpack_in(
            &self,
            workspace: Option<&str>,
            name: &str,
            _source: &str,
            _project: &str,
            _version: &str,
        ) {
            self.created
                .lock()
                .expect("created")
                .push((workspace.map(str::to_owned), name.to_owned()));
        }
    }
    let created = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut a = App::new(Box::new(WorkspaceSource {
        created: std::sync::Arc::clone(&created),
    }));
    a.apply(Action::Run(ActionId::ServerCreate));
    match &a.modal {
        Some(Modal::Picker { picker, purpose }) => {
            assert!(matches!(purpose, PickerPurpose::CreateWorkspace));
            assert_eq!(picker.items.len(), 2);
        }
        _ => panic!("expected workspace picker"),
    }
    a.handle_chord(chord(KeyCode::Down));
    a.handle_chord(chord(KeyCode::Enter));
    assert_eq!(a.create_workspace.as_deref(), Some("prod/w1"));
    a.handle_chord(chord(KeyCode::Enter)); // 选 modrinth
    a.on_modpacks(
        "modrinth",
        None,
        0,
        20,
        1,
        vec![ChoiceItem {
            id: "abc".to_owned(),
            label: "Alpha".to_owned(),
        }],
        None,
    );
    a.handle_chord(chord(KeyCode::Enter));
    a.on_modpack_versions(
        "modrinth",
        "abc",
        vec![ChoiceItem {
            id: "v1".to_owned(),
            label: "1.0.0".to_owned(),
        }],
        None,
    );
    a.handle_chord(chord(KeyCode::Enter));
    a.handle_chord(chord(KeyCode::Enter));
    for c in "remote-pack".chars() {
        a.handle_chord(chord(KeyCode::Char(c)));
    }
    a.handle_chord(chord(KeyCode::Enter));
    a.handle_chord(chord(KeyCode::Char('y')));
    assert_eq!(
        *created.lock().expect("created"),
        vec![(Some("prod/w1".to_owned()), "remote-pack".to_owned())]
    );
}

#[test]
fn modpack_project_enter_with_filter_searches() {
    let mut a = app();
    a.apply(Action::Run(ActionId::ServerCreate));
    for _ in 0..3 {
        a.handle_chord(chord(KeyCode::Down));
    }
    a.handle_chord(chord(KeyCode::Enter));
    a.on_modpacks(
        "modrinth",
        None,
        0,
        20,
        1,
        vec![ChoiceItem {
            id: "abc".to_owned(),
            label: "Alpha".to_owned(),
        }],
        None,
    );
    a.handle_chord(chord(KeyCode::Char('/')));
    for c in "opt".chars() {
        a.handle_chord(chord(KeyCode::Char(c)));
    }
    a.handle_chord(chord(KeyCode::Enter));
    match &a.modal {
        Some(Modal::Picker { picker, purpose }) => {
            assert!(matches!(purpose, PickerPurpose::CreateModpackProject));
            assert!(picker.loading, "回车应发起远端搜索");
            assert_eq!(picker.title, "搜索「opt」整合包");
        }
        _ => panic!("expected modpack project picker"),
    }
}

#[test]
fn picker_opens_unfocused_and_jk_navigates_until_slash() {
    let mut a = app();
    a.apply(Action::Run(ActionId::ServerCreate));
    match &a.modal {
        Some(Modal::Picker { picker, .. }) => {
            assert!(!picker.filter().focused());
            assert_eq!(picker.selected, 0);
        }
        _ => panic!("expected server create picker"),
    }
    a.handle_chord(chord(KeyCode::Char('j')));
    match &a.modal {
        Some(Modal::Picker { picker, .. }) => {
            assert_eq!(picker.selected, 1);
            assert!(picker.filter().is_empty());
            assert!(!picker.filter().focused());
        }
        _ => panic!("expected server create picker"),
    }
    a.handle_chord(chord(KeyCode::Char('/')));
    match &a.modal {
        Some(Modal::Picker { picker, .. }) => assert!(picker.filter().focused()),
        _ => panic!("expected server create picker"),
    }
    a.handle_chord(chord(KeyCode::Char('p')));
    match &a.modal {
        Some(Modal::Picker { picker, .. }) => {
            assert_eq!(picker.filter().text(), "p");
        }
        _ => panic!("expected server create picker"),
    }
    a.handle_chord(chord(KeyCode::Esc));
    match &a.modal {
        Some(Modal::Picker { picker, .. }) => {
            assert!(!picker.filter().focused());
            assert!(picker.filter().is_empty());
        }
        _ => panic!("expected server create picker to stay open"),
    }
    a.handle_chord(chord(KeyCode::Esc));
    assert!(a.modal.is_none());
}

#[test]
fn duplicate_choice_labels_are_disambiguated() {
    let items = vec![
        ChoiceItem {
            id: "1".to_owned(),
            label: "Same".to_owned(),
        },
        ChoiceItem {
            id: "2".to_owned(),
            label: "Same".to_owned(),
        },
    ];
    let (labels, items) = label_choices(items);
    assert_eq!(labels, vec!["Same".to_owned(), "Same · 2".to_owned()]);
    assert_eq!(items[1].id, "2");
}

#[test]
fn server_remove_reloads_workspace() {
    struct RemoveSource {
        removed: std::cell::RefCell<Option<String>>,
    }
    impl DataSource for RemoveSource {
        fn workspace(&self) -> WorkspaceView {
            let mut view = WorkspaceView::sample();
            if let Some(name) = self.removed.borrow().as_deref() {
                view.servers.retain(|s| s.name != name);
            }
            view
        }
        fn console(&self, _s: &str) -> Vec<ConsoleLine> {
            Vec::new()
        }
        fn tab_rows(&self, _t: Tab, _s: Option<&str>) -> Vec<RowItem> {
            Vec::new()
        }
        fn remove_server(&self, name: &str, _purge: bool) -> Result<String, String> {
            *self.removed.borrow_mut() = Some(name.to_owned());
            Ok(format!("已注销 {name}"))
        }
    }
    let mut a = App::new(Box::new(RemoveSource {
        removed: std::cell::RefCell::new(None),
    }));
    a.apply(Action::Run(ActionId::ServerRemove));
    a.handle_chord(chord(KeyCode::Enter));
    for c in "survival".chars() {
        a.handle_chord(chord(KeyCode::Char(c)));
    }
    a.handle_chord(chord(KeyCode::Enter));
    assert!(a.view.servers.iter().all(|s| s.name != "survival"));
}

#[test]
fn remote_connect_probes_then_confirms_fingerprint() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut a = App::with_channel(Box::new(SampleSource::new()), rx, Lang::Zh);
    let pairs = vec![
        ("target".to_owned(), "127.0.0.1".to_owned()),
        ("name".to_owned(), String::new()),
        ("code".to_owned(), "1234-5678".to_owned()),
        ("read_only".to_owned(), "false".to_owned()),
    ];
    a.submit_remote_connect(&pairs);
    assert!(a.toast.as_deref().unwrap_or_default().contains("正在探测"));
    tx.send(Msg::RemoteProbed {
        target: "127.0.0.1:7681".to_owned(),
        name: "r1".to_owned(),
        code: "1234-5678".to_owned(),
        read_only: false,
        fingerprint: "ab:cd".to_owned(),
        server_name: "peer".to_owned(),
        agent_version: "0.1.0".to_owned(),
        error: None,
    })
    .expect("send");
    a.tick();
    match &a.modal {
        Some(Modal::Confirm { pending, .. }) => {
            assert!(matches!(pending, Pending::RemoteConnect { name, .. } if name == "r1"));
        }
        _ => panic!("expected fingerprint confirm"),
    }
    a.handle_chord(chord(KeyCode::Char('y')));
    assert!(a.modal.is_none());
    assert!(a.toast.as_deref().unwrap_or_default().contains("正在配对"));
}

#[test]
fn remote_connect_requires_target_and_code() {
    let mut a = app();
    a.submit_remote_connect(&[
        ("target".to_owned(), String::new()),
        ("code".to_owned(), "1234".to_owned()),
    ]);
    assert_eq!(a.toast.as_deref(), Some("远端地址不能为空"));
    a.submit_remote_connect(&[
        ("target".to_owned(), "127.0.0.1".to_owned()),
        ("code".to_owned(), String::new()),
    ]);
    assert_eq!(a.toast.as_deref(), Some("配对码不能为空"));
    a.submit_remote_connect(&[
        ("target".to_owned(), "user@host".to_owned()),
        ("code".to_owned(), String::new()),
    ]);
    assert!(
        a.toast
            .as_deref()
            .unwrap_or_default()
            .contains("正在探测 user@host")
    );
}

#[test]
fn plugin_install_grants_pending_capabilities() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut a = App::with_channel(Box::new(SampleSource::new()), rx, Lang::Zh);
    a.submit_plugin_install(&[("source".to_owned(), "github.com/o/r".to_owned())]);
    match &a.modal {
        Some(Modal::Confirm { pending, .. }) => {
            assert!(matches!(pending, Pending::PluginInstall(_)));
        }
        _ => panic!("expected install confirm"),
    }
    a.handle_chord(chord(KeyCode::Char('y')));
    assert!(a.modal.is_none());
    assert!(
        a.toast
            .as_deref()
            .unwrap_or_default()
            .contains("正在安装插件")
    );
    tx.send(Msg::PluginInstalled {
        id: "demo".to_owned(),
        version: "1.0.0".to_owned(),
        pending: vec![ChoiceItem {
            id: "files:write".to_owned(),
            label: "files:write（写入服务器文件）".to_owned(),
        }],
        verb: PluginVerb::Install,
        setup: false,
        error: None,
    })
    .expect("send");
    a.tick();
    match &a.modal {
        Some(Modal::Confirm { pending, .. }) => {
            assert!(matches!(pending, Pending::PluginGrant { id, .. } if id == "demo"));
        }
        _ => panic!("expected grant confirm"),
    }
    a.handle_chord(chord(KeyCode::Char('y')));
    assert!(a.modal.is_none());
    assert!(a.toast.as_deref().unwrap_or_default().contains("已授权"));
}

#[test]
fn plugin_rollback_requires_plugin_tab_then_confirms() {
    let mut a = app();
    a.apply(Action::Run(ActionId::PluginRollback));
    assert!(a.toast.as_deref().unwrap_or_default().contains("插件"));
    a.apply(Action::Tab(5));
    assert_eq!(a.tab, Tab::Plugins);
    a.apply(Action::Run(ActionId::PluginRollback));
    assert!(matches!(a.modal, Some(Modal::Confirm { .. })));
    a.handle_chord(chord(KeyCode::Char('y')));
    assert!(a.modal.is_none());
    assert!(
        a.toast
            .as_deref()
            .unwrap_or_default()
            .contains("已回滚插件")
    );
}

#[test]
fn mod_fix_plans_then_confirms_and_applies() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut a = App::with_channel(Box::new(SampleSource::new()), rx, Lang::Zh);
    a.apply(Action::Run(ActionId::ServerModFix));
    match &a.modal {
        Some(Modal::Picker { purpose, .. }) => {
            assert!(matches!(
                purpose,
                PickerPurpose::ModFix { server } if server == "survival"
            ));
        }
        _ => panic!("expected fix source picker"),
    }
    a.handle_chord(chord(KeyCode::Enter));
    assert!(a.modal.is_none());
    assert!(a.toast.as_deref().unwrap_or_default().contains("正在分析"));
    tx.send(Msg::ModFixPlanned {
        server: "survival".to_owned(),
        summary: "补装 1 项：foo".to_owned(),
        error: None,
    })
    .expect("send");
    a.tick();
    match &a.modal {
        Some(Modal::Confirm { pending, .. }) => {
            assert!(matches!(pending, Pending::ModFixApply(server) if server == "survival"));
        }
        _ => panic!("expected fix confirm"),
    }
    a.handle_chord(chord(KeyCode::Char('y')));
    assert!(a.modal.is_none());
    assert!(
        a.toast
            .as_deref()
            .unwrap_or_default()
            .contains("正在执行 survival 的修复")
    );
}

#[test]
fn mod_disable_and_remove_use_selected_row() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut a = App::with_channel(Box::new(SampleSource::new()), rx, Lang::Zh);
    a.apply(Action::Run(ActionId::ServerModDisable));
    assert!(
        a.toast
            .as_deref()
            .unwrap_or_default()
            .contains("请先在「Mod」页选择文件")
    );
    a.open_mods_for("survival".to_owned());
    tx.send(Msg::Mods {
        server: "survival".to_owned(),
        rows: vec![mod_row("foo.jar", "foo")],
        disabled: Vec::new(),
        uninstalled: Vec::new(),
        error: None,
    })
    .expect("send");
    a.tick();
    a.apply(Action::Run(ActionId::ServerModDisable));
    assert!(
        a.toast
            .as_deref()
            .unwrap_or_default()
            .contains("已停用 foo.jar")
    );
    tx.send(Msg::Mods {
        server: "survival".to_owned(),
        rows: vec![mod_row("foo.jar", "foo")],
        disabled: Vec::new(),
        uninstalled: Vec::new(),
        error: None,
    })
    .expect("send");
    a.tick();
    a.apply(Action::Run(ActionId::ServerModRemove));
    assert!(matches!(a.modal, Some(Modal::Confirm { .. })));
    a.handle_chord(chord(KeyCode::Char('y')));
    assert!(
        a.toast
            .as_deref()
            .unwrap_or_default()
            .contains("已移除 foo.jar")
    );
}

#[test]
fn disable_mod_with_dependents_opens_checklist_and_respects_checked() {
    let (source, log) = ModActionSource::new();
    let mut a = App::new(Box::new(source));
    a.open_mods_for("survival".to_owned());
    let target = dep_mod_row("target.jar", "Target", "lib", &[], &["lib"]);
    let dependent = dep_mod_row("dep.jar", "Dependent", "dep", &["lib"], &[]);
    // 直接构造 App 内状态：模拟列表加载完成
    a.mod_rows = vec![target, dependent];
    a.rebuild_mod_rows();
    a.apply(Action::Run(ActionId::ServerModDisable));
    match &a.modal {
        Some(Modal::Checklist { checklist, .. }) => {
            assert_eq!(checklist.items.len(), 1);
            assert_eq!(checklist.items[0].id, "dep.jar");
            assert_eq!(checklist.checked_count(), 1);
        }
        _ => panic!("expected dependency checklist"),
    }
    // 点击取消当前项后确认：只停用目标 Mod，依赖方保留
    a.handle_click(ClickTarget::ChecklistRow(0));
    a.handle_chord(chord(KeyCode::Char('y')));
    assert_eq!(
        *log.disabled.lock().expect("log"),
        vec!["target.jar".to_owned()]
    );
    assert!(a.modal.is_none());
}

#[test]
fn disable_mod_with_dependents_can_cancel_whole_action() {
    let (source, log) = ModActionSource::new();
    let mut a = App::new(Box::new(source));
    a.open_mods_for("survival".to_owned());
    a.mod_rows = vec![
        dep_mod_row("target.jar", "Target", "lib", &[], &["lib"]),
        dep_mod_row("dep.jar", "Dependent", "dep", &["lib"], &[]),
    ];
    a.rebuild_mod_rows();
    a.apply(Action::Run(ActionId::ServerModDisable));
    assert!(matches!(a.modal, Some(Modal::Checklist { .. })));
    a.handle_chord(chord(KeyCode::Char('n')));
    assert!(a.modal.is_none());
    assert!(log.disabled.lock().expect("log").is_empty());
}

#[test]
fn remove_mod_with_dependents_removes_target_and_disables_checked() {
    let (source, log) = ModActionSource::new();
    let mut a = App::new(Box::new(source));
    a.open_mods_for("survival".to_owned());
    a.mod_rows = vec![
        dep_mod_row("target.jar", "Target", "lib", &[], &["lib"]),
        dep_mod_row("dep.jar", "Dependent", "dep", &["lib"], &[]),
    ];
    a.rebuild_mod_rows();
    a.apply(Action::Run(ActionId::ServerModRemove));
    assert!(matches!(a.modal, Some(Modal::Checklist { .. })));
    a.handle_chord(chord(KeyCode::Char('y')));
    assert_eq!(
        *log.removed.lock().expect("log"),
        vec!["target.jar".to_owned()]
    );
    assert_eq!(
        *log.disabled.lock().expect("log"),
        vec!["dep.jar".to_owned()]
    );
}

#[test]
fn resolve_deps_enables_disabled_provider() {
    let (source, log) = ModActionSource::new();
    let mut a = App::new(Box::new(source));
    a.open_mods_for("survival".to_owned());
    let mut row = dep_mod_row("consumer.jar", "Consumer", "consumer", &["lib"], &[]);
    row.missing_deps = vec!["lib".to_owned()];
    a.mod_rows = vec![row];
    a.disabled_mods = vec![dep_mod_row(
        "provider.jar",
        "Provider",
        "lib",
        &[],
        &["lib"],
    )];
    a.rebuild_mod_rows();
    a.apply(Action::Run(ActionId::ServerModResolveDeps));
    assert_eq!(
        *log.enabled.lock().expect("log"),
        vec!["provider.jar".to_owned()]
    );
    assert!(a.modal.is_none());
}

#[test]
fn enable_mod_with_disabled_dependents_opens_checklist() {
    let (source, log) = ModActionSource::new();
    let mut a = App::new(Box::new(source));
    a.open_mods_for("survival".to_owned());
    a.mod_rows.clear();
    a.disabled_mods = vec![
        dep_mod_row("target.jar", "Target", "lib", &[], &["lib"]),
        dep_mod_row("dep.jar", "Dependent", "dep", &["lib"], &[]),
    ];
    a.mods_view = ModView::Disabled;
    a.rebuild_mod_rows();
    a.apply(Action::Run(ActionId::ServerModEnable));
    match &a.modal {
        Some(Modal::Checklist { checklist, .. }) => {
            assert_eq!(checklist.items.len(), 1);
            assert_eq!(checklist.items[0].id, "dep.jar");
        }
        _ => panic!("expected enable dependency checklist"),
    }
    a.handle_chord(chord(KeyCode::Char('y')));
    let mut enabled = log.enabled.lock().expect("log").clone();
    enabled.sort();
    assert_eq!(enabled, vec!["dep.jar".to_owned(), "target.jar".to_owned()]);
}

#[test]
fn enable_mod_with_disabled_dependency_opens_checklist_and_enables_both() {
    let (source, log) = ModActionSource::new();
    let mut a = App::new(Box::new(source));
    a.open_mods_for("survival".to_owned());
    a.mod_rows.clear();
    a.disabled_mods = vec![
        dep_mod_row("lib.jar", "Library", "lib", &[], &["lib"]),
        dep_mod_row("consumer.jar", "Consumer", "consumer", &["lib"], &[]),
    ];
    a.mods_view = ModView::Disabled;
    a.rebuild_mod_rows();
    a.row_selected = 1;
    a.apply(Action::Run(ActionId::ServerModEnable));
    match &a.modal {
        Some(Modal::Checklist { checklist, .. }) => {
            assert_eq!(checklist.items.len(), 1);
            assert_eq!(checklist.items[0].id, "lib.jar");
            assert_eq!(checklist.checked_count(), 1);
        }
        _ => panic!("expected missing dependency checklist"),
    }
    a.handle_chord(chord(KeyCode::Char('y')));
    let mut enabled = log.enabled.lock().expect("log").clone();
    enabled.sort();
    assert_eq!(
        enabled,
        vec!["consumer.jar".to_owned(), "lib.jar".to_owned()]
    );
}

#[test]
fn enable_mod_dependency_checklist_can_uncheck_dependency() {
    let (source, log) = ModActionSource::new();
    let mut a = App::new(Box::new(source));
    a.open_mods_for("survival".to_owned());
    a.mod_rows.clear();
    a.disabled_mods = vec![
        dep_mod_row("lib.jar", "Library", "lib", &[], &["lib"]),
        dep_mod_row("consumer.jar", "Consumer", "consumer", &["lib"], &[]),
    ];
    a.mods_view = ModView::Disabled;
    a.rebuild_mod_rows();
    a.row_selected = 1;
    a.apply(Action::Run(ActionId::ServerModEnable));
    assert!(matches!(a.modal, Some(Modal::Checklist { .. })));
    a.handle_chord(chord(KeyCode::Char(' ')));
    a.handle_chord(chord(KeyCode::Char('y')));
    assert_eq!(
        *log.enabled.lock().expect("log"),
        vec!["consumer.jar".to_owned()]
    );
}

#[test]
fn enable_mod_with_transitive_disabled_dependencies() {
    let (source, log) = ModActionSource::new();
    let mut a = App::new(Box::new(source));
    a.open_mods_for("survival".to_owned());
    a.mod_rows.clear();
    a.disabled_mods = vec![
        dep_mod_row("base.jar", "Base", "base", &[], &["base"]),
        dep_mod_row("lib.jar", "Library", "lib", &["base"], &["lib"]),
        dep_mod_row("consumer.jar", "Consumer", "consumer", &["lib"], &[]),
    ];
    a.mods_view = ModView::Disabled;
    a.rebuild_mod_rows();
    a.row_selected = 2;
    a.apply(Action::Run(ActionId::ServerModEnable));
    match &a.modal {
        Some(Modal::Checklist { checklist, .. }) => {
            let ids: Vec<&str> = checklist
                .items
                .iter()
                .map(|item| item.id.as_str())
                .collect();
            assert_eq!(ids, vec!["lib.jar", "base.jar"]);
        }
        _ => panic!("expected transitive dependency checklist"),
    }
    a.handle_chord(chord(KeyCode::Char('y')));
    let mut enabled = log.enabled.lock().expect("log").clone();
    enabled.sort();
    assert_eq!(
        enabled,
        vec![
            "base.jar".to_owned(),
            "consumer.jar".to_owned(),
            "lib.jar".to_owned()
        ]
    );
}

#[test]
fn enable_mod_dependency_checklist_n_and_esc_cancel_without_changes() {
    let (source, log) = ModActionSource::new();
    let mut a = App::new(Box::new(source));
    a.open_mods_for("survival".to_owned());
    a.mod_rows.clear();
    a.disabled_mods = vec![
        dep_mod_row("lib.jar", "Library", "lib", &[], &["lib"]),
        dep_mod_row("consumer.jar", "Consumer", "consumer", &["lib"], &[]),
    ];
    a.mods_view = ModView::Disabled;
    a.rebuild_mod_rows();
    a.row_selected = 1;
    a.apply(Action::Run(ActionId::ServerModEnable));
    a.handle_chord(chord(KeyCode::Char('n')));
    assert!(a.modal.is_none());
    assert!(log.enabled.lock().expect("log").is_empty());
    a.apply(Action::Run(ActionId::ServerModEnable));
    a.handle_chord(chord(KeyCode::Esc));
    assert!(a.modal.is_none());
    assert!(log.enabled.lock().expect("log").is_empty());
}

#[test]
fn start_blocked_opens_scrollable_info_with_issues() {
    let (mut source, _log) = ModActionSource::new();
    source.start = Some(StartResult::ModsBlocked {
        name: "survival".to_owned(),
        issues: vec!["a.jar: 缺少必需依赖 b".to_owned()],
    });
    let mut a = App::new(Box::new(source));
    a.apply(Action::Run(ActionId::ServerStart));
    match &a.modal {
        Some(Modal::Info { title, body, .. }) => {
            assert!(title.contains("survival"), "{title}");
            assert!(body.contains("缺少必需依赖 b"), "{body}");
        }
        _ => panic!("expected start blocked info modal"),
    }
}

#[test]
fn mod_update_plans_then_confirms_and_applies() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut a = App::with_channel(Box::new(SampleSource::new()), rx, Lang::Zh);
    a.apply(Action::Run(ActionId::ServerModUpdate));
    assert!(
        a.toast
            .as_deref()
            .unwrap_or_default()
            .contains("正在检查 survival 的 Mod 更新")
    );
    tx.send(Msg::ModUpdatePlanned {
        server: "survival".to_owned(),
        summary: "更新 1 项：foo.jar（1.0 → 2.0）".to_owned(),
        error: None,
    })
    .expect("send");
    a.tick();
    assert!(matches!(a.modal, Some(Modal::Confirm { .. })));
    a.handle_chord(chord(KeyCode::Char('y')));
    assert!(a.modal.is_none());
    assert!(
        a.toast
            .as_deref()
            .unwrap_or_default()
            .contains("正在更新 survival 的 Mod")
    );
}

#[test]
fn plugin_grant_revoke_and_remove_flow() {
    let mut a = app();
    a.apply(Action::Tab(5));
    a.apply(Action::Run(ActionId::PluginGrant));
    match &a.modal {
        Some(Modal::Picker { purpose, .. }) => {
            assert!(matches!(purpose, PickerPurpose::PluginGrant { .. }));
        }
        _ => panic!("expected grant picker"),
    }
    a.handle_chord(chord(KeyCode::Enter));
    assert!(matches!(a.modal, Some(Modal::Confirm { .. })));
    a.handle_chord(chord(KeyCode::Char('y')));
    assert!(
        a.toast
            .as_deref()
            .unwrap_or_default()
            .contains("已授权插件")
    );
    a.apply(Action::Run(ActionId::PluginRevoke));
    a.handle_chord(chord(KeyCode::Enter));
    a.handle_chord(chord(KeyCode::Char('y')));
    assert!(
        a.toast
            .as_deref()
            .unwrap_or_default()
            .contains("已撤销插件")
    );
    a.apply(Action::Run(ActionId::PluginRemove));
    match &a.modal {
        Some(Modal::Confirm { dialog, .. }) => {
            assert!(dialog.expect.is_some());
        }
        _ => panic!("expected typed remove confirm"),
    }
    for c in "插件".chars() {
        a.handle_chord(chord(KeyCode::Char(c)));
    }
    a.handle_chord(chord(KeyCode::Enter));
    assert!(a.modal.is_none());
    assert!(
        a.toast
            .as_deref()
            .unwrap_or_default()
            .contains("已卸载插件")
    );
}

#[test]
fn config_show_switches_to_config_tab() {
    let mut a = app();
    a.apply(Action::Run(ActionId::ConfigShow));
    assert_eq!(a.tab, Tab::Config);
    assert!(a.toast.is_some());
}

#[test]
fn server_set_and_link_actions() {
    let mut a = app();
    a.apply(Action::Run(ActionId::ServerSet));
    assert_eq!(a.toast.as_deref(), Some("当前数据源不支持设置"));
    a.apply(Action::Run(ActionId::ServerLink));
    assert!(matches!(
        a.modal,
        Some(Modal::Form {
            purpose: FormPurpose::ServerLink,
            ..
        })
    ));
    a.submit_server_link(&[
        ("path".to_owned(), "/tmp/foo".to_owned()),
        ("name".to_owned(), "foo".to_owned()),
    ]);
    assert!(
        a.toast
            .as_deref()
            .unwrap_or_default()
            .contains("已链接 foo")
    );
}

#[test]
fn config_set_and_unset_flow() {
    let mut a = app();
    a.apply(Action::Run(ActionId::ConfigSet));
    match &a.modal {
        Some(Modal::Picker { purpose, .. }) => {
            assert!(matches!(purpose, PickerPurpose::ConfigKey { unset: false }));
        }
        _ => panic!("expected config key picker"),
    }
    a.handle_chord(chord(KeyCode::Enter));
    assert!(matches!(
        a.modal,
        Some(Modal::Form {
            purpose: FormPurpose::ConfigSet { .. },
            ..
        })
    ));
    a.handle_chord(chord(KeyCode::Char('y')));
    assert!(
        a.toast
            .as_deref()
            .unwrap_or_default()
            .contains("已设置 download-concurrency = 24")
    );
    a.apply(Action::Run(ActionId::ConfigUnset));
    a.handle_chord(chord(KeyCode::Enter));
    assert!(matches!(a.modal, Some(Modal::Confirm { .. })));
    a.handle_chord(chord(KeyCode::Char('y')));
    assert!(
        a.toast
            .as_deref()
            .unwrap_or_default()
            .contains("已重置 download-concurrency")
    );
}

#[test]
fn workspace_picker_switches_current() {
    let mut a = app();
    a.apply(Action::Run(ActionId::WorkspaceUse));
    match &a.modal {
        Some(Modal::Picker { purpose, .. }) => {
            assert!(matches!(purpose, PickerPurpose::WorkspaceUse));
        }
        _ => panic!("expected workspace picker"),
    }
    a.handle_chord(chord(KeyCode::Enter));
    assert!(
        a.toast
            .as_deref()
            .unwrap_or_default()
            .contains("当前工作区已切换为 main")
    );
}

#[test]
fn plugin_verify_and_remote_ping_actions() {
    let mut a = app();
    a.apply(Action::Tab(5));
    a.apply(Action::Run(ActionId::PluginVerify));
    assert!(
        a.toast
            .as_deref()
            .unwrap_or_default()
            .contains("正在校验插件")
    );
    a.apply(Action::Tab(4));
    a.apply(Action::Run(ActionId::RemotePing));
    assert!(a.toast.as_deref().unwrap_or_default().contains("正在 ping"));
}

#[test]
fn server_props_form_edits_and_saves_only_changed_entries() {
    let (mut a, saved) = props_app(vec![
        ("server-name".to_owned(), "survival".to_owned()),
        ("online-mode".to_owned(), "false".to_owned()),
        ("motd".to_owned(), "A server".to_owned()),
    ]);
    a.apply(Action::Run(ActionId::ServerProps));
    match &a.modal {
        Some(Modal::Form {
            form,
            purpose: FormPurpose::ServerProps { server, original },
        }) => {
            assert_eq!(server, "survival");
            assert_eq!(original.len(), 3);
            assert!(form.title.contains("服务器属性"));
            assert!(form.title.contains("survival"));
            assert!(form.title.contains("3 项"));
            assert_eq!(form.fields.len(), 3);
            assert_eq!(form.fields[0].key, "server-name");
            assert_eq!(form.fields[0].label, "server-name");
            assert_eq!(form.fields[0].value, "survival");
            assert_eq!(form.fields[1].key, "online-mode");
            assert_eq!(form.fields[1].value, "false");
        }
        _ => panic!("expected server properties form"),
    }
    // 下移到 online-mode，回车就地编辑，清空后改成 true
    a.handle_chord(chord(KeyCode::Char('j')));
    a.handle_chord(chord(KeyCode::Enter));
    for _ in 0.."false".len() {
        a.handle_chord(chord(KeyCode::Backspace));
    }
    for c in "true".chars() {
        a.handle_chord(chord(KeyCode::Char(c)));
    }
    a.handle_chord(chord(KeyCode::Enter));
    a.handle_chord(chord(KeyCode::Char('y')));
    assert!(a.modal.is_none());
    assert_eq!(
        *saved.lock().unwrap(),
        vec![vec![("online-mode".to_owned(), "true".to_owned())]]
    );
    assert!(
        a.toast
            .as_deref()
            .unwrap_or_default()
            .contains("已写入 1 项属性")
    );
}

#[test]
fn server_props_filter_shortcut_narrows_fields_and_edits() {
    let (mut a, saved) = props_app(vec![
        ("server-name".to_owned(), "survival".to_owned()),
        ("online-mode".to_owned(), "false".to_owned()),
        ("motd".to_owned(), "A server".to_owned()),
    ]);
    a.apply(Action::Run(ActionId::ServerProps));
    // `/` 直接聚焦顶部过滤输入，输入实时过滤
    a.handle_chord(chord(KeyCode::Char('/')));
    match &a.modal {
        Some(Modal::Form { form, .. }) => assert!(form.filter().focused()),
        _ => panic!("expected server properties form"),
    }
    for c in "online".chars() {
        a.handle_chord(chord(KeyCode::Char(c)));
    }
    match &a.modal {
        Some(Modal::Form { form, .. }) => {
            assert_eq!(form.filter().text(), "online");
            assert_eq!(form.visible_indices(), vec![1]);
            assert_eq!(form.selected, 1);
        }
        _ => panic!("expected server properties form"),
    }
    // 确认过滤后，回车编辑过滤出的属性
    a.handle_chord(chord(KeyCode::Enter));
    a.handle_chord(chord(KeyCode::Enter));
    for _ in 0.."false".len() {
        a.handle_chord(chord(KeyCode::Backspace));
    }
    for c in "true".chars() {
        a.handle_chord(chord(KeyCode::Char(c)));
    }
    a.handle_chord(chord(KeyCode::Enter));
    a.handle_chord(chord(KeyCode::Char('y')));
    assert!(a.modal.is_none());
    assert_eq!(
        *saved.lock().unwrap(),
        vec![vec![("online-mode".to_owned(), "true".to_owned())]]
    );
}

#[test]
fn server_props_filter_row_is_clickable_and_focuses_input() {
    let (mut a, _saved) = props_app(vec![
        ("server-name".to_owned(), "survival".to_owned()),
        ("online-mode".to_owned(), "false".to_owned()),
        ("motd".to_owned(), "A server".to_owned()),
    ]);
    a.apply(Action::Run(ActionId::ServerProps));
    let target = form_filter_target(&a);
    assert_eq!(target, ClickTarget::FormFilter);
    a.handle_click(target);
    match &a.modal {
        Some(Modal::Form { form, .. }) => assert!(form.filter().focused()),
        _ => panic!("expected server properties form"),
    }
    for c in "motd".chars() {
        a.handle_chord(chord(KeyCode::Char(c)));
    }
    match &a.modal {
        Some(Modal::Form { form, .. }) => {
            assert_eq!(form.filter().text(), "motd");
            assert_eq!(form.visible_indices(), vec![2]);
            assert_eq!(form.selected, 2);
        }
        _ => panic!("expected server properties form"),
    }
}

#[test]
fn server_props_unchanged_save_and_empty_file_hint() {
    let (mut a, saved) = props_app(vec![("server-name".to_owned(), "survival".to_owned())]);
    a.apply(Action::Run(ActionId::ServerProps));
    a.handle_chord(chord(KeyCode::Char('y')));
    assert!(a.modal.is_none());
    assert!(saved.lock().unwrap().is_empty());
    assert!(
        a.toast
            .as_deref()
            .unwrap_or_default()
            .contains("属性未修改")
    );

    let (mut empty, _) = props_app(Vec::new());
    empty.apply(Action::Run(ActionId::ServerProps));
    assert!(empty.modal.is_none());
    assert!(
        empty
            .toast
            .as_deref()
            .unwrap_or_default()
            .contains("尚无 server.properties")
    );
}

#[test]
fn workspace_init_and_doctor_actions() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut a = App::with_channel(Box::new(SampleSource::new()), rx, Lang::Zh);
    a.apply(Action::Run(ActionId::WorkspaceInit));
    assert!(matches!(
        a.modal,
        Some(Modal::Form {
            purpose: FormPurpose::WorkspaceInit,
            ..
        })
    ));
    a.submit_workspace_init(&[
        ("name".to_owned(), "ws2".to_owned()),
        ("dir".to_owned(), String::new()),
    ]);
    assert!(
        a.toast
            .as_deref()
            .unwrap_or_default()
            .contains("已创建并注册工作区 ws2")
    );
    a.apply(Action::Run(ActionId::WorkspaceDoctor));
    assert!(a.toast.as_deref().unwrap_or_default().contains("正在体检"));
    tx.send(Msg::Info {
        title: "工作区体检".to_owned(),
        body: "检查通过".to_owned(),
        error: None,
    })
    .expect("send");
    a.tick();
    assert!(matches!(a.modal, Some(Modal::Info { .. })));
    a.handle_chord(chord(KeyCode::Esc));
    assert!(a.modal.is_none());
}

#[test]
fn plugin_logs_and_remote_reconnect_actions() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut a = App::with_channel(Box::new(SampleSource::new()), rx, Lang::Zh);
    a.apply(Action::Tab(5));
    a.apply(Action::Run(ActionId::PluginLogs));
    assert!(
        a.toast
            .as_deref()
            .unwrap_or_default()
            .contains("正在读取插件")
    );
    tx.send(Msg::Info {
        title: "插件日志 · 插件".to_owned(),
        body: "line1".to_owned(),
        error: None,
    })
    .expect("send");
    a.tick();
    assert!(matches!(a.modal, Some(Modal::Info { .. })));
    a.handle_chord(chord(KeyCode::Esc));
    a.apply(Action::Tab(4));
    a.apply(Action::Run(ActionId::RemoteReconnect));
    assert!(a.toast.as_deref().unwrap_or_default().contains("正在重连"));
}

#[test]
fn console_refresh_message_updates_current_server_only() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut a = App::with_channel(Box::new(SampleSource::new()), rx, Lang::Zh);
    tx.send(Msg::Console {
        server: "survival".to_owned(),
        lines: Some(vec![ConsoleLine {
            time: String::new(),
            level: LogLevel::Info,
            text: "fresh line".to_owned(),
        }]),
    })
    .expect("send");
    a.tick();
    assert!(a.console.iter().any(|line| line.text == "fresh line"));
    // 切换到另一台后，旧服务器的回填不能覆盖当前控制台
    a.apply(Action::MoveDown);
    tx.send(Msg::Console {
        server: "survival".to_owned(),
        lines: Some(vec![ConsoleLine {
            time: String::new(),
            level: LogLevel::Info,
            text: "stale line".to_owned(),
        }]),
    })
    .expect("send");
    a.tick();
    assert!(a.console.iter().all(|line| line.text != "stale line"));
}

#[test]
fn start_eula_prompts_then_accepts() {
    struct EulaSource;
    impl DataSource for EulaSource {
        fn workspace(&self) -> WorkspaceView {
            WorkspaceView::sample()
        }
        fn console(&self, _s: &str) -> Vec<ConsoleLine> {
            Vec::new()
        }
        fn tab_rows(&self, _t: Tab, _s: Option<&str>) -> Vec<RowItem> {
            Vec::new()
        }
        fn start_server(&self, name: &str, accept: bool) -> StartResult {
            if accept {
                StartResult::Ok(format!("已启动 {name}"))
            } else {
                StartResult::EulaRequired
            }
        }
    }
    let mut a = App::new(Box::new(EulaSource));
    a.apply(Action::Run(ActionId::ServerStart));
    // 弹出 EULA 确认
    assert!(matches!(a.modal, Some(Modal::Confirm { .. })));
    // 按 y 接受
    a.handle_chord(chord(KeyCode::Char('y')));
    assert!(a.modal.is_none());
    // 启动返回只代表进程拉起：此刻应提示「正在启动」，而非「已启动」
    assert!(a.toast.as_deref().unwrap_or_default().contains("正在启动"));
    assert!(
        a.pending_start.contains_key("survival"),
        "应进入等待就绪状态"
    );
}

/// 状态刷新看到到 Running 后才报「已启动」，并清理等待状态
#[test]
fn start_reports_success_only_when_running() {
    use crate::tui::theme::StatusKind;
    struct ProgressSource {
        status: std::cell::Cell<StatusKind>,
    }
    impl DataSource for ProgressSource {
        fn workspace(&self) -> WorkspaceView {
            WorkspaceView::sample()
        }
        fn console(&self, _s: &str) -> Vec<ConsoleLine> {
            Vec::new()
        }
        fn tab_rows(&self, _t: Tab, _s: Option<&str>) -> Vec<RowItem> {
            Vec::new()
        }
        fn start_server(&self, name: &str, _accept: bool) -> StartResult {
            StartResult::Ok(format!("已启动 {name}"))
        }
        fn refresh_statuses(&self, view: &mut WorkspaceView) {
            for s in &mut view.servers {
                if s.name == "survival" {
                    s.status = self.status.get();
                }
            }
        }
    }
    let mut a = App::new(Box::new(ProgressSource {
        status: std::cell::Cell::new(StatusKind::Starting),
    }));
    a.apply(Action::Run(ActionId::ServerStart));
    assert!(a.pending_start.contains_key("survival"));
    a.refresh_statuses();
    // 仍在 Starting：不能报成功
    assert!(a.pending_start.contains_key("survival"), "未就绪前保持等待");
    // 状态到 Running：报成功并移除等待
    let src = ProgressSource {
        status: std::cell::Cell::new(StatusKind::Running),
    };
    let mut a = App::new(Box::new(src));
    a.apply(Action::Run(ActionId::ServerStart));
    a.refresh_statuses();
    assert!(a.pending_start.is_empty(), "已就绪后清空等待");
    assert_eq!(a.toast.as_deref(), Some("已启动 survival"));
}

#[test]
fn async_lifecycle_stop_during_start_does_not_block_or_report_failure() {
    use crate::tui::theme::StatusKind;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    struct AsyncSource {
        started: Arc<Mutex<Vec<(String, bool)>>>,
        stopped: Arc<Mutex<Vec<String>>>,
        sync_started: Arc<AtomicUsize>,
    }
    impl DataSource for AsyncSource {
        fn workspace(&self) -> WorkspaceView {
            WorkspaceView::sample()
        }
        fn console(&self, _s: &str) -> Vec<ConsoleLine> {
            Vec::new()
        }
        fn tab_rows(&self, _t: Tab, _s: Option<&str>) -> Vec<RowItem> {
            Vec::new()
        }
        fn start_server(&self, _name: &str, _accept: bool) -> StartResult {
            self.sync_started.fetch_add(1, Ordering::SeqCst);
            StartResult::Ok(String::new())
        }
        fn request_start(&self, name: &str, accept: bool) -> bool {
            self.started.lock().unwrap().push((name.to_owned(), accept));
            true
        }
        fn request_stop(&self, name: &str) -> bool {
            self.stopped.lock().unwrap().push(name.to_owned());
            true
        }
    }

    let started = Arc::new(Mutex::new(Vec::new()));
    let stopped = Arc::new(Mutex::new(Vec::new()));
    let sync_started = Arc::new(AtomicUsize::new(0));
    let (tx, rx) = std::sync::mpsc::channel();
    let mut a = App::with_channel(
        Box::new(AsyncSource {
            started: Arc::clone(&started),
            stopped: Arc::clone(&stopped),
            sync_started: Arc::clone(&sync_started),
        }),
        rx,
        Lang::Zh,
    );

    a.apply(Action::Run(ActionId::ServerStart));
    assert_eq!(sync_started.load(Ordering::SeqCst), 0, "应走异步启动");
    assert_eq!(
        started.lock().unwrap().as_slice(),
        [("survival".into(), false)]
    );
    assert!(
        a.toast
            .as_deref()
            .is_some_and(|toast| toast.contains("正在启动")),
        "启动请求应立即给出提示"
    );

    tx.send(Msg::StartDone {
        name: "survival".to_owned(),
        restarting: false,
        result: StartResult::Ok("已启动 survival".to_owned()),
    })
    .expect("send");
    a.tick();
    assert!(a.pending_start.contains_key("survival"));

    // 启动过程中请求停止：不阻塞，并登记待停止
    a.apply(Action::Run(ActionId::ServerStop));
    assert_eq!(stopped.lock().unwrap().as_slice(), ["survival"]);
    assert!(a.pending_stop.contains("survival"));

    // 停止途中状态落到 Stopped：不能误报成启动失败
    tx.send(Msg::Statuses(vec![StatusUpdate {
        name: "survival".to_owned(),
        status: StatusKind::Stopped,
        uptime: String::new(),
    }]))
    .expect("send");
    a.tick();
    assert!(a.pending_start.contains_key("survival"));
    assert!(
        a.toast
            .as_deref()
            .is_none_or(|toast| !toast.contains("启动失败"))
    );

    tx.send(Msg::StopDone {
        name: "survival".to_owned(),
        result: Ok("已停止 survival".to_owned()),
    })
    .expect("send");
    a.tick();
    assert!(!a.pending_start.contains_key("survival"));
    assert!(!a.pending_stop.contains("survival"));
    assert_eq!(a.toast.as_deref(), Some("已停止 survival"));
}

#[test]
fn async_start_eula_prompt_retries_with_accept() {
    use std::sync::{Arc, Mutex};

    struct EulaSource {
        accepted: Arc<Mutex<Vec<bool>>>,
    }
    impl DataSource for EulaSource {
        fn workspace(&self) -> WorkspaceView {
            WorkspaceView::sample()
        }
        fn console(&self, _s: &str) -> Vec<ConsoleLine> {
            Vec::new()
        }
        fn tab_rows(&self, _t: Tab, _s: Option<&str>) -> Vec<RowItem> {
            Vec::new()
        }
        fn request_start(&self, _name: &str, accept: bool) -> bool {
            self.accepted.lock().unwrap().push(accept);
            true
        }
    }

    let accepted = Arc::new(Mutex::new(Vec::new()));
    let (tx, rx) = std::sync::mpsc::channel();
    let mut a = App::with_channel(
        Box::new(EulaSource {
            accepted: Arc::clone(&accepted),
        }),
        rx,
        Lang::Zh,
    );
    a.apply(Action::Run(ActionId::ServerStart));
    tx.send(Msg::StartDone {
        name: "survival".to_owned(),
        restarting: false,
        result: StartResult::EulaRequired,
    })
    .expect("send");
    a.tick();
    assert!(matches!(a.modal, Some(Modal::Confirm { .. })));
    a.handle_chord(chord(KeyCode::Char('y')));
    assert!(a.modal.is_none());
    assert_eq!(accepted.lock().unwrap().as_slice(), [false, true]);
}

#[test]
fn notice_messages_drive_notice_board() {
    use crate::tui::notice::{Level, Notice};

    let mut a = app();
    let (tx, rx) = std::sync::mpsc::channel();
    let mut a2 = App::with_channel(Box::new(SampleSource::new()), rx, Lang::Zh);
    // 两条同优先级进行中任务：FIFO，队首先展示
    tx.send(Msg::Notice(
        Notice::progress("create:survival", "survival", "下载中…").with_bytes(10, Some(100)),
    ))
    .unwrap();
    tx.send(Msg::Notice(Notice::progress(
        "java:install",
        "Java 21",
        "探测源…",
    )))
    .unwrap();
    a2.tick();
    assert_eq!(
        a2.notice.active().map(|n| n.key.as_str()),
        Some("create:survival"),
        "队首任务优先展示"
    );
    assert_eq!(a2.notice.queued(), 1);
    // 瞬时提示抢占进行中任务
    tx.send(Msg::Notice(Notice::message(
        "hint",
        "已删除快照",
        "",
        Level::Success,
        true,
    )))
    .unwrap();
    a2.tick();
    assert_eq!(a2.notice.active().map(|n| n.key.as_str()), Some("hint"));
    // 结束任务：转为终态消息（保留展示）
    tx.send(Msg::NoticeFinish {
        key: "create:survival".into(),
        title: "survival".into(),
        level: Level::Success,
        detail: String::new(),
    })
    .unwrap();
    a2.tick();
    // 原 app 也能直接登记
    a.notice.upsert(Notice::progress("server:x", "x", "步骤"));
    assert!(a.notice.is_busy());
}

#[test]
fn click_targets_drive_selection_tabs_and_menu() {
    let mut a = app();
    a.handle_click(ClickTarget::OpenMenu);
    assert!(a.space_menu_open());
    a.handle_click(ClickTarget::Escape);
    assert!(!a.space_menu_open());
    a.handle_click(ClickTarget::Action(Action::Tab(2)));
    assert_eq!(a.tab, Tab::Backups);
    a.handle_click(ClickTarget::SelectRow(0));
    assert_eq!(a.row_selected, 0);
    a.handle_click(ClickTarget::Action(Action::Tab(1)));
    assert_eq!(a.tab, Tab::Servers);
    a.handle_click(ClickTarget::SelectServer(1));
    assert_eq!(a.view.selected, 1);
    assert_eq!(a.pane, Pane::List);
}

#[test]
fn clicking_outside_space_menu_closes_it_without_underlying_action() {
    let mut a = app();
    a.handle_click(ClickTarget::OpenMenu);
    assert!(a.space_menu_open());
    let tab_before = a.tab;
    a.handle_click(ClickTarget::Action(Action::Tab(2)));
    assert!(!a.space_menu_open(), "点击菜单外应关闭菜单");
    assert_eq!(a.tab, tab_before, "关闭菜单不应触发底层页签切换");
    // 点击菜单项则执行并关闭
    a.handle_click(ClickTarget::OpenMenu);
    a.handle_click(ClickTarget::MenuAction(Action::Run(ActionId::ServerStart)));
    assert!(!a.space_menu_open());
    assert!(a.toast.is_some());
}

#[test]
fn double_click_server_row_opens_console_input() {
    let mut a = app();
    a.handle_double_click(ClickTarget::SelectServer(1));
    assert_eq!(a.view.selected, 1);
    assert_eq!(a.pane, Pane::Console);
    assert_eq!(a.mode, Mode::Insert);
}

#[test]
fn click_which_key_chord_and_notice_dismiss() {
    use crate::tui::notice::Notice;

    let mut a = app();
    a.handle_chord(chord(KeyCode::Char(' ')));
    a.handle_chord(chord(KeyCode::Char('V')));
    assert!(!a.which_key().is_empty());
    a.handle_click(ClickTarget::Key(Chord {
        code: KeyCode::Char('c'),
        mods: KeyModifiers::NONE,
    }));
    assert!(a.compact_columns, "点击 which-key 项应触发对应按键动作");

    a.notice.upsert(Notice::progress("dismiss", "x", "step"));
    assert!(a.notice.active().is_some());
    a.handle_click(ClickTarget::DismissNotice);
    assert!(a.notice.active().is_none(), "点击通知面板应关闭当前通知");
}

#[test]
fn space_m_has_no_hidden_mod_menu() {
    let mut a = app();
    a.handle_chord(chord(KeyCode::Char(' ')));
    assert!(a.space_menu_open());
    a.handle_chord(chord(KeyCode::Char('m')));
    assert!(a.prefix.is_empty(), "Space m 不应进入隐藏子菜单");
    assert!(a.which_key().is_empty(), "Space m 不应弹出 which-key");
    assert_eq!(a.tab, Tab::Servers);
}

#[test]
fn space_menu_submenu_click_enters_which_key() {
    let mut a = app();
    a.handle_click(ClickTarget::OpenMenu);
    assert!(a.space_menu_open());
    a.handle_click(ClickTarget::Key(chord(KeyCode::Char('V'))));
    assert!(!a.space_menu_open());
    assert_eq!(a.prefix, vec![keys::SPACE, chord(KeyCode::Char('V'))]);
    assert!(
        a.which_key()
            .iter()
            .any(|(next, _)| *next == chord(KeyCode::Char('t'))),
        "点击菜单中的 V 应进入视图子菜单"
    );
}

#[test]
fn click_modal_enter_and_escape_use_existing_modal_flow() {
    let mut a = app();
    a.apply(Action::Run(ActionId::ServerRemove));
    assert!(matches!(a.modal, Some(Modal::Picker { .. })));
    a.handle_click(ClickTarget::Escape);
    assert!(a.modal.is_none());
    a.apply(Action::Run(ActionId::ServerCreate));
    assert!(matches!(a.modal, Some(Modal::Picker { .. })));
    a.handle_click(ClickTarget::PickerChoose(0));
    // 选择变体后进入版本加载 / 下一阶段，不应仍停在原选择器
    assert!(a.toast.is_some());
}

#[test]
fn click_leaves_insert_mode_when_focusing_other_area() {
    let mut a = app();
    a.apply(Action::FocusInput);
    assert_eq!(a.mode, Mode::Insert);
    a.handle_click(ClickTarget::Action(Action::Tab(2)));
    assert_eq!(a.mode, Mode::Normal);
    assert_eq!(a.tab, Tab::Backups);
}

fn mouse(kind: crossterm::event::MouseEventKind) -> crossterm::event::MouseEvent {
    crossterm::event::MouseEvent {
        kind,
        column: 0,
        row: 0,
        modifiers: KeyModifiers::NONE,
    }
}

#[test]
fn wheel_scrolls_console_when_console_focused() {
    use crossterm::event::MouseEventKind;
    let mut a = app();
    a.pane = Pane::Console;
    a.handle_mouse(mouse(MouseEventKind::ScrollUp));
    assert_eq!(a.console_scroll.from_bottom, 3, "滚轮向上应查看更早的行");
    a.handle_mouse(mouse(MouseEventKind::ScrollDown));
    assert_eq!(a.console_scroll.from_bottom, 0, "滚轮向下回到底部");
}

#[test]
fn wheel_ignored_when_list_focused() {
    use crossterm::event::MouseEventKind;
    let mut a = app();
    // 默认聚焦列表：滚轮不应动任何滚动状态
    a.handle_mouse(mouse(MouseEventKind::ScrollUp));
    assert_eq!(a.console_scroll.from_bottom, 0);
}

#[test]
fn wheel_scrolls_info_modal_body() {
    use crossterm::event::MouseEventKind;
    let mut a = app();
    a.modal = Some(Modal::Info {
        title: "t".into(),
        body: "b".into(),
        scroll: 0,
    });
    a.handle_mouse(mouse(MouseEventKind::ScrollDown));
    // 向下滚应保持 0（不越界）
    match &a.modal {
        Some(Modal::Info { scroll, .. }) => assert_eq!(*scroll, 0),
        _ => panic!("expected info modal"),
    }
    a.handle_mouse(mouse(MouseEventKind::ScrollUp));
    match &a.modal {
        Some(Modal::Info { scroll, .. }) => assert_eq!(*scroll, 3),
        _ => panic!("expected info modal"),
    }
}

#[test]
fn console_append_follows_bottom_when_at_bottom() {
    use crate::tui::model::ConsoleLine;
    let (tx, rx) = std::sync::mpsc::channel();
    let mut a = App::with_channel(Box::new(SampleSource::new()), rx, Lang::Zh);
    let before = a.console.len();
    let server = a.view.current().unwrap().name.clone();
    tx.send(Msg::ConsoleAppend {
        server,
        lines: vec![ConsoleLine {
            time: String::new(),
            level: LogLevel::Info,
            text: "new line".into(),
        }],
    })
    .unwrap();
    a.tick();
    assert_eq!(a.console.len(), before + 1);
    assert_eq!(a.console.last().unwrap().text, "new line");
    assert_eq!(a.console_scroll.from_bottom, 0, "贴底时跟随最新");
}

#[test]
fn console_append_compensates_scroll_when_reading_history() {
    use crate::tui::model::ConsoleLine;
    let (tx, rx) = std::sync::mpsc::channel();
    let mut a = App::with_channel(Box::new(SampleSource::new()), rx, Lang::Zh);
    a.console_scroll.scroll_up(5);
    let server = a.view.current().unwrap().name.clone();
    tx.send(Msg::ConsoleAppend {
        server,
        lines: vec![
            ConsoleLine {
                time: String::new(),
                level: LogLevel::Info,
                text: "a".into(),
            },
            ConsoleLine {
                time: String::new(),
                level: LogLevel::Info,
                text: "b".into(),
            },
        ],
    })
    .unwrap();
    a.tick();
    // 追加 2 行、原偏移 5 → 补偿到 7，保持正在看的历史窗口不动
    assert_eq!(a.console_scroll.from_bottom, 7);
}

#[test]
fn console_input_arrow_keys_edit_in_middle() {
    let mut a = app();
    a.apply(Action::FocusInput);
    for c in "hello".chars() {
        a.handle_chord(chord(KeyCode::Char(c)));
    }
    // 光标左移两次到 l 与 l 之间，再插入 X
    a.handle_chord(chord(KeyCode::Left));
    a.handle_chord(chord(KeyCode::Left));
    a.handle_chord(chord(KeyCode::Char('X')));
    assert_eq!(a.input.text(), "helXlo");
    // Delete 删除光标处字符
    a.handle_chord(chord(KeyCode::Delete));
    assert_eq!(a.input.text(), "helXo");
    // Home / End 移动光标
    a.handle_chord(chord(KeyCode::Home));
    a.handle_chord(chord(KeyCode::Char('>')));
    a.handle_chord(chord(KeyCode::End));
    a.handle_chord(chord(KeyCode::Char('<')));
    assert_eq!(a.input.text(), ">helXo<");
}

#[test]
fn console_history_navigates_with_up_down() {
    let mut a = app();
    a.apply(Action::FocusInput);
    for c in "say hi".chars() {
        a.handle_chord(chord(KeyCode::Char(c)));
    }
    a.handle_chord(chord(KeyCode::Enter));
    for c in "list".chars() {
        a.handle_chord(chord(KeyCode::Char(c)));
    }
    a.handle_chord(chord(KeyCode::Enter));
    // 上一条是 list
    a.handle_chord(chord(KeyCode::Up));
    assert_eq!(a.input.text(), "list");
    // 再上一条是 say hi
    a.handle_chord(chord(KeyCode::Up));
    assert_eq!(a.input.text(), "say hi");
    // 向下回到 list，再向下回到空白
    a.handle_chord(chord(KeyCode::Down));
    assert_eq!(a.input.text(), "list");
    a.handle_chord(chord(KeyCode::Down));
    assert!(a.input.is_empty());
}

/// 后台状态回填：更新视图、清除在途标记，并推进「启动等待」
#[test]
fn status_message_applies_updates_and_resolves_pending_start() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut a = App::with_channel(Box::new(SampleSource::new()), rx, Lang::Zh);
    a.pending_start.insert("survival".to_owned(), false);
    a.status_loading = true;
    tx.send(Msg::Statuses(vec![StatusUpdate {
        name: "survival".to_owned(),
        status: StatusKind::Running,
        uptime: "1m".to_owned(),
    }]))
    .unwrap();
    a.tick();
    assert!(!a.status_loading, "回填后应清除刷新中标记");
    let srv = a
        .view
        .servers
        .iter()
        .find(|s| s.name == "survival")
        .expect("survival");
    assert_eq!(srv.status, StatusKind::Running);
    assert_eq!(srv.uptime, "1m");
    assert!(a.pending_start.is_empty(), "到 Running 后清空启动等待");
    assert!(
        a.toast
            .as_deref()
            .unwrap_or_default()
            .contains("已启动 survival")
    );
}

/// 状态刷新按墙钟节拍触发，且支持异步时走后台请求而非同步阻塞
#[test]
fn tick_prefers_async_status_refresh() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct AsyncSource {
        requested: Arc<AtomicUsize>,
        synced: Arc<AtomicUsize>,
    }
    impl DataSource for AsyncSource {
        fn workspace(&self) -> WorkspaceView {
            WorkspaceView::sample()
        }
        fn console(&self, _s: &str) -> Vec<ConsoleLine> {
            Vec::new()
        }
        fn tab_rows(&self, _t: Tab, _s: Option<&str>) -> Vec<RowItem> {
            Vec::new()
        }
        fn refresh_statuses(&self, _view: &mut WorkspaceView) {
            self.synced.fetch_add(1, Ordering::SeqCst);
        }
        fn request_statuses(&self) -> bool {
            self.requested.fetch_add(1, Ordering::SeqCst);
            true
        }
    }

    let requested = Arc::new(AtomicUsize::new(0));
    let synced = Arc::new(AtomicUsize::new(0));
    let (tx, rx) = std::sync::mpsc::channel();
    let mut a = App::with_channel(
        Box::new(AsyncSource {
            requested: Arc::clone(&requested),
            synced: Arc::clone(&synced),
        }),
        rx,
        Lang::Zh,
    );
    // 把上次刷新时刻拨到间隔之前，确保本次 tick 触发刷新
    a.last_status_refresh = std::time::Instant::now()
        .checked_sub(STATUS_REFRESH_INTERVAL + std::time::Duration::from_millis(1))
        .expect("instant subtraction");
    a.tick();
    assert_eq!(requested.load(Ordering::SeqCst), 1);
    assert_eq!(synced.load(Ordering::SeqCst), 0, "异步源不应走同步刷新");
    assert!(a.status_loading, "发起后台刷新后应在途");
    // 在途期间再次 tick 不重复发起
    a.tick();
    assert_eq!(requested.load(Ordering::SeqCst), 1);
    tx.send(Msg::Statuses(Vec::new())).unwrap();
    a.tick();
    assert!(!a.status_loading, "回填后结束在途状态");
}

/// 控制台轮询按墙钟节流：快速 tick（如滚轮事件触发）不放大请求频率
#[test]
fn console_poll_is_time_throttled() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountSource {
        polls: Arc<AtomicUsize>,
    }
    impl DataSource for CountSource {
        fn workspace(&self) -> WorkspaceView {
            WorkspaceView::sample()
        }
        fn console(&self, _s: &str) -> Vec<ConsoleLine> {
            Vec::new()
        }
        fn tab_rows(&self, _t: Tab, _s: Option<&str>) -> Vec<RowItem> {
            Vec::new()
        }
        fn request_console(&self, _server: Option<&str>) {
            self.polls.fetch_add(1, Ordering::SeqCst);
        }
    }

    let polls = Arc::new(AtomicUsize::new(0));
    let (_tx, rx) = std::sync::mpsc::channel();
    let mut a = App::with_channel(
        Box::new(CountSource {
            polls: Arc::clone(&polls),
        }),
        rx,
        Lang::Zh,
    );
    a.last_console_poll = std::time::Instant::now()
        .checked_sub(CONSOLE_POLL_LOCAL + std::time::Duration::from_millis(1))
        .expect("instant subtraction");
    a.tick();
    assert_eq!(polls.load(Ordering::SeqCst), 1, "到点应发起一次轮询");
    a.tick();
    assert_eq!(polls.load(Ordering::SeqCst), 1, "间隔未到不应重复轮询");
}

fn console_spy_view() -> WorkspaceView {
    use crate::tui::model::ServerView;
    use crate::tui::theme::StatusKind;
    let srv = |name: &str, origin: &str| ServerView {
        name: name.to_owned(),
        status: StatusKind::Stopped,
        version: "1.21.1".to_owned(),
        variant: "vanilla".to_owned(),
        uptime: String::new(),
        memory: "—".to_owned(),
        players: "—".to_owned(),
        origin: origin.to_owned(),
        path: format!("/srv/mcsup/servers/{name}"),
    };
    WorkspaceView {
        name: "main".to_owned(),
        servers: vec![srv("local1", "local"), srv("remote1", "prod-box")],
        selected: 0,
    }
}

type CallLog = std::sync::Arc<std::sync::Mutex<Vec<String>>>;

struct ConsoleSpy {
    view: WorkspaceView,
    console_calls: CallLog,
    poll_calls: CallLog,
}

impl DataSource for ConsoleSpy {
    fn workspace(&self) -> WorkspaceView {
        self.view.clone()
    }
    fn console(&self, server: &str) -> Vec<ConsoleLine> {
        self.console_calls
            .lock()
            .expect("lock")
            .push(server.to_owned());
        vec![ConsoleLine {
            time: String::new(),
            level: LogLevel::Info,
            text: format!("lines for {server}"),
        }]
    }
    fn tab_rows(&self, _t: Tab, _s: Option<&str>) -> Vec<RowItem> {
        Vec::new()
    }
    fn request_console(&self, server: Option<&str>) {
        if let Some(server) = server {
            self.poll_calls
                .lock()
                .expect("lock")
                .push(server.to_owned());
        }
    }
}

fn console_spy(selected: usize) -> (ConsoleSpy, CallLog, CallLog) {
    let console_calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let poll_calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut view = console_spy_view();
    view.selected = selected;
    let spy = ConsoleSpy {
        view,
        console_calls: std::sync::Arc::clone(&console_calls),
        poll_calls: std::sync::Arc::clone(&poll_calls),
    };
    (spy, console_calls, poll_calls)
}

/// 选中远程服务器不连接；回车进入控制台后才加载
#[test]
fn remote_console_connects_only_when_focused() {
    let (spy, console_calls, poll_calls) = console_spy(0);
    let (_tx, rx) = std::sync::mpsc::channel();
    let mut a = App::with_channel(Box::new(spy), rx, Lang::Zh);
    // 初始选中的是本地服务器：照常加载
    assert_eq!(
        *console_calls.lock().expect("lock"),
        vec!["local1".to_owned()]
    );
    assert!(a.console.iter().any(|l| l.text.contains("local1")));

    // 仅移动到远程服务器：不拉取、不轮询，清掉旧服务器内容
    a.apply(Action::MoveDown);
    assert_eq!(a.view.current().expect("current").name, "remote1");
    assert_eq!(
        *console_calls.lock().expect("lock"),
        vec!["local1".to_owned()],
        "选中远程服务器不应拉取控制台"
    );
    assert!(a.console.is_empty(), "选中远程服务器时应清空旧控制台内容");

    // 轮询到点也不应连接远程
    a.last_console_poll = std::time::Instant::now()
        .checked_sub(CONSOLE_POLL_REMOTE + std::time::Duration::from_millis(1))
        .expect("instant subtraction");
    a.tick();
    assert!(
        poll_calls.lock().expect("lock").is_empty(),
        "未聚焦控制台时不应轮询远程服务器"
    );

    // 回车进入控制台：此时才连接并加载
    a.apply(Action::Confirm);
    assert_eq!(a.pane, Pane::Console);
    assert_eq!(
        *console_calls.lock().expect("lock"),
        vec!["local1".to_owned(), "remote1".to_owned()]
    );
    assert!(a.console.iter().any(|l| l.text.contains("remote1")));

    // 返回列表再回车同一台远程：已加载过，不重复连接
    a.apply(Action::Back); // 退出输入模式
    a.apply(Action::Back); // 回到列表
    assert_eq!(a.pane, Pane::List);
    a.apply(Action::Confirm);
    assert_eq!(
        *console_calls.lock().expect("lock"),
        vec!["local1".to_owned(), "remote1".to_owned()],
        "同一台远程服务器不重复连接"
    );
}

/// 聚焦控制台动作（l / o / 打开控制台）同样触发远程连接
#[test]
fn open_console_action_loads_remote() {
    let (spy, console_calls, _poll_calls) = console_spy(0);
    let (_tx, rx) = std::sync::mpsc::channel();
    let mut a = App::with_channel(Box::new(spy), rx, Lang::Zh);
    a.apply(Action::MoveDown);
    a.apply(Action::OpenConsole);
    assert_eq!(a.pane, Pane::Console);
    assert_eq!(
        *console_calls.lock().expect("lock"),
        vec!["local1".to_owned(), "remote1".to_owned()]
    );
    assert!(a.console.iter().any(|l| l.text.contains("remote1")));
}

/// 本地服务器保持原行为：选中即加载、定时轮询照常
#[test]
fn local_console_keeps_loading_on_selection_and_poll() {
    // 初始选中远程服务器：启动时不连接
    let (spy, console_calls, poll_calls) = console_spy(1);
    let (_tx, rx) = std::sync::mpsc::channel();
    let mut a = App::with_channel(Box::new(spy), rx, Lang::Zh);
    assert!(console_calls.lock().expect("lock").is_empty());
    assert!(a.console.is_empty());

    // 选中本地服务器：照常加载
    a.apply(Action::MoveUp);
    assert_eq!(a.view.current().expect("current").name, "local1");
    assert_eq!(
        *console_calls.lock().expect("lock"),
        vec!["local1".to_owned()]
    );
    assert!(a.console.iter().any(|l| l.text.contains("local1")));

    // 本地轮询照常触发
    a.last_console_poll = std::time::Instant::now()
        .checked_sub(CONSOLE_POLL_LOCAL + std::time::Duration::from_millis(1))
        .expect("instant subtraction");
    a.tick();
    assert_eq!(*poll_calls.lock().expect("lock"), vec!["local1".to_owned()]);
}

#[derive(Default)]
struct FlowEvents {
    mod_plans: Vec<(String, String, String)>,
    mod_applies: Vec<String>,
    workspace_removes: Vec<(String, bool)>,
    plugin_calls: Vec<(String, String, String)>,
    remote_disconnects: Vec<String>,
    remote_revokes: Vec<String>,
}

struct FlowSource {
    events: std::sync::Arc<std::sync::Mutex<FlowEvents>>,
}

impl DataSource for FlowSource {
    fn lang(&self) -> Lang {
        Lang::Zh
    }

    fn workspace(&self) -> WorkspaceView {
        WorkspaceView::sample()
    }

    fn console(&self, _server: &str) -> Vec<ConsoleLine> {
        Vec::new()
    }

    fn tab_rows(&self, tab: Tab, _server: Option<&str>) -> Vec<RowItem> {
        let id = match tab {
            Tab::Plugins => "demo-plugin",
            Tab::Remotes => "edge",
            _ => return Vec::new(),
        };
        vec![RowItem {
            title: id.to_owned(),
            detail: String::new(),
            id: Some(id.to_owned()),
        }]
    }

    fn workspace_choices(&self) -> Result<Vec<ChoiceItem>, String> {
        Ok(vec![ChoiceItem {
            id: "main".to_owned(),
            label: "main（当前）".to_owned(),
        }])
    }

    fn workspace_remove(&self, name: &str, purge: bool) -> Result<String, String> {
        self.events
            .lock()
            .expect("lock")
            .workspace_removes
            .push((name.to_owned(), purge));
        Ok(format!("已删除工作区 {name}"))
    }

    fn mod_add_plan(&self, server: &str, project: &str, version: &str) {
        self.events.lock().expect("lock").mod_plans.push((
            server.to_owned(),
            project.to_owned(),
            version.to_owned(),
        ));
    }

    fn mod_add_apply(&self, server: &str) {
        self.events
            .lock()
            .expect("lock")
            .mod_applies
            .push(server.to_owned());
    }

    fn plugin_call(&self, id: &str, op: &str, input: &str) {
        self.events.lock().expect("lock").plugin_calls.push((
            id.to_owned(),
            op.to_owned(),
            input.to_owned(),
        ));
    }

    fn remote_status(&self, name: &str) -> Result<String, String> {
        Ok(format!("remote body: {name}"))
    }

    fn remote_disconnect(&self, name: &str) {
        self.events
            .lock()
            .expect("lock")
            .remote_disconnects
            .push(name.to_owned());
    }

    fn remote_revoke(&self, client: &str) {
        self.events
            .lock()
            .expect("lock")
            .remote_revokes
            .push(client.to_owned());
    }
}

fn flow_app() -> (
    App,
    std::sync::Arc<std::sync::Mutex<FlowEvents>>,
    std::sync::mpsc::Sender<Msg>,
) {
    let events = std::sync::Arc::new(std::sync::Mutex::new(FlowEvents::default()));
    let (tx, rx) = std::sync::mpsc::channel();
    let app = App::with_channel(
        Box::new(FlowSource {
            events: std::sync::Arc::clone(&events),
        }),
        rx,
        Lang::Zh,
    );
    (app, events, tx)
}

#[test]
fn mod_add_form_plans_then_confirms_and_applies() {
    let (mut a, events, tx) = flow_app();
    a.apply(Action::Run(ActionId::ServerModAdd));
    assert!(matches!(
        a.modal,
        Some(Modal::Form {
            purpose: FormPurpose::ModAdd,
            ..
        })
    ));
    a.handle_chord(chord(KeyCode::Enter));
    for c in "fabric-api".chars() {
        a.handle_chord(chord(KeyCode::Char(c)));
    }
    a.handle_chord(chord(KeyCode::Enter));
    a.handle_chord(chord(KeyCode::Char('y')));
    assert!(a.modal.is_none());
    assert_eq!(
        events.lock().expect("lock").mod_plans,
        vec![(
            "survival".to_owned(),
            "fabric-api".to_owned(),
            String::new()
        )]
    );
    assert!(
        a.toast
            .as_deref()
            .unwrap_or_default()
            .contains("正在解析 Mod fabric-api")
    );

    tx.send(Msg::ModAddPlanned {
        server: "survival".to_owned(),
        summary: "安装 Fabric API 1.0".to_owned(),
        error: None,
    })
    .expect("send");
    a.tick();
    assert!(matches!(a.modal, Some(Modal::Confirm { .. })));
    a.handle_chord(chord(KeyCode::Char('y')));
    assert_eq!(
        events.lock().expect("lock").mod_applies,
        vec!["survival".to_owned()]
    );
}

#[test]
fn workspace_remove_requires_mode_and_typed_confirmation() {
    let (mut a, events, _tx) = flow_app();
    a.apply(Action::Run(ActionId::WorkspaceRemove));
    match &a.modal {
        Some(Modal::Picker { purpose, .. }) => {
            assert!(matches!(purpose, PickerPurpose::WorkspaceRemove));
        }
        _ => panic!("expected workspace picker"),
    }
    a.handle_chord(chord(KeyCode::Enter));
    match &a.modal {
        Some(Modal::Picker { purpose, .. }) => {
            assert!(matches!(
                purpose,
                PickerPurpose::WorkspaceRemoveMode { name } if name == "main"
            ));
        }
        _ => panic!("expected remove mode picker"),
    }
    a.handle_chord(chord(KeyCode::Down));
    a.handle_chord(chord(KeyCode::Enter));
    match &a.modal {
        Some(Modal::Confirm { dialog, .. }) => {
            assert_eq!(dialog.expect.as_deref(), Some("main"));
        }
        _ => panic!("expected typed confirm"),
    }
    for c in "main".chars() {
        a.handle_chord(chord(KeyCode::Char(c)));
    }
    a.handle_chord(chord(KeyCode::Enter));
    assert!(a.modal.is_none());
    assert_eq!(
        events.lock().expect("lock").workspace_removes,
        vec![("main".to_owned(), true)]
    );
    assert!(
        a.toast
            .as_deref()
            .unwrap_or_default()
            .contains("已删除工作区 main")
    );
}

#[test]
fn remote_status_disconnect_and_revoke_flow() {
    let (mut a, events, _tx) = flow_app();
    a.apply(Action::Tab(4));
    a.apply(Action::Run(ActionId::RemoteList));
    assert!(
        a.toast
            .as_deref()
            .unwrap_or_default()
            .contains("已刷新远端列表")
    );

    a.apply(Action::Run(ActionId::RemoteStatus));
    match &a.modal {
        Some(Modal::Info { body, .. }) => assert_eq!(body, "remote body: edge"),
        _ => panic!("expected remote info modal"),
    }
    a.handle_chord(chord(KeyCode::Esc));

    a.apply(Action::Run(ActionId::RemoteDisconnect));
    assert!(matches!(a.modal, Some(Modal::Confirm { .. })));
    a.handle_chord(chord(KeyCode::Char('y')));
    assert_eq!(
        events.lock().expect("lock").remote_disconnects,
        vec!["edge".to_owned()]
    );
    assert!(
        a.toast
            .as_deref()
            .unwrap_or_default()
            .contains("正在断开 edge")
    );

    a.apply(Action::Run(ActionId::RemoteRevoke));
    assert!(matches!(
        a.modal,
        Some(Modal::Form {
            purpose: FormPurpose::RemoteRevoke,
            ..
        })
    ));
    a.handle_chord(chord(KeyCode::Enter));
    for c in "client-1".chars() {
        a.handle_chord(chord(KeyCode::Char(c)));
    }
    a.handle_chord(chord(KeyCode::Enter));
    a.handle_chord(chord(KeyCode::Char('y')));
    assert_eq!(
        events.lock().expect("lock").remote_revokes,
        vec!["client-1".to_owned()]
    );
    assert!(
        a.toast
            .as_deref()
            .unwrap_or_default()
            .contains("正在撤销客户端 client-1")
    );
}

#[test]
fn plugin_call_and_external_setup_config_edit_flows() {
    let (mut a, events, _tx) = flow_app();
    a.apply(Action::Tab(5));
    a.apply(Action::Run(ActionId::PluginCall));
    match &a.modal {
        Some(Modal::Form {
            purpose: FormPurpose::PluginCall { id },
            ..
        }) => assert_eq!(id, "demo-plugin"),
        _ => panic!("expected plugin call form"),
    }
    a.handle_chord(chord(KeyCode::Enter));
    for c in "ping".chars() {
        a.handle_chord(chord(KeyCode::Char(c)));
    }
    a.handle_chord(chord(KeyCode::Enter));
    a.handle_chord(chord(KeyCode::Char('y')));
    assert_eq!(
        events.lock().expect("lock").plugin_calls,
        vec![("demo-plugin".to_owned(), "ping".to_owned(), "{}".to_owned())]
    );

    a.apply(Action::Run(ActionId::PluginSetup));
    assert!(matches!(
        a.take_external_request(),
        Some(ExternalAction::PluginSetup(id)) if id == "demo-plugin"
    ));
    a.apply(Action::Run(ActionId::ConfigEdit));
    assert!(matches!(
        a.take_external_request(),
        Some(ExternalAction::ConfigEdit)
    ));
}

#[test]
fn new_page_menu_actions_resolve() {
    use crate::tui::menu::resolve;

    assert!(matches!(
        resolve(Tab::Mods, chord(KeyCode::Char('a'))),
        Some(Action::Run(ActionId::ServerModAdd))
    ));
    assert!(matches!(
        resolve(Tab::Remotes, chord(KeyCode::Char('s'))),
        Some(Action::Run(ActionId::RemoteStatus))
    ));
    assert!(matches!(
        resolve(Tab::Remotes, chord(KeyCode::Char('d'))),
        Some(Action::Run(ActionId::RemoteDisconnect))
    ));
    assert!(matches!(
        resolve(Tab::Remotes, chord(KeyCode::Char('X'))),
        Some(Action::Run(ActionId::RemoteRevoke))
    ));
    assert!(matches!(
        resolve(Tab::Plugins, chord(KeyCode::Char('c'))),
        Some(Action::Run(ActionId::PluginCall))
    ));
    assert!(matches!(
        resolve(Tab::Plugins, chord(KeyCode::Char('S'))),
        Some(Action::Run(ActionId::PluginSetup))
    ));
    assert!(matches!(
        resolve(Tab::Config, chord(KeyCode::Char('e'))),
        Some(Action::Run(ActionId::ConfigEdit))
    ));
    assert!(matches!(
        resolve(Tab::Config, chord(KeyCode::Char('x'))),
        Some(Action::Run(ActionId::WorkspaceRemove))
    ));
}

#[test]
fn search_filters_cycles_visible_servers_and_selects_visible_only() {
    let mut a = app();
    a.apply(Action::EnterSearch);
    assert_eq!(a.mode, Mode::Search);
    for c in "1.20.1".chars() {
        a.handle_chord(chord(KeyCode::Char(c)));
    }
    a.handle_chord(chord(KeyCode::Enter));
    assert_eq!(a.mode, Mode::Normal);
    assert_eq!(a.filter.text(), "1.20.1");
    assert_eq!(a.visible_server_indices(), vec![0, 2, 4]);
    assert_eq!(a.view.selected, 0);

    let ctrl_n = Chord {
        code: KeyCode::Char('n'),
        mods: KeyModifiers::CONTROL,
    };
    let ctrl_p = Chord {
        code: KeyCode::Char('p'),
        mods: KeyModifiers::CONTROL,
    };
    a.handle_chord(ctrl_n);
    assert_eq!(a.view.selected, 2);
    a.handle_chord(ctrl_n);
    assert_eq!(a.view.selected, 4);
    a.handle_chord(ctrl_p);
    assert_eq!(a.view.selected, 2);

    a.apply(Action::SelectAll);
    assert_eq!(a.selection, [0, 2, 4].into_iter().collect());

    a.handle_chord(chord(KeyCode::Esc));
    assert!(a.filter.is_empty());
    assert_eq!(a.visible_server_indices().len(), 6);
}

#[test]
fn help_tab_rejects_search() {
    let mut a = app();
    a.apply(Action::Tab(7));
    a.apply(Action::EnterSearch);
    assert_eq!(a.mode, Mode::Normal);
    assert!(
        a.toast
            .as_deref()
            .is_some_and(|t| t.contains("不可筛选") || t.contains("cannot be filtered"))
    );
}

#[test]
fn page_filter_is_unfocused_until_slash_and_jk_navigates() {
    let mut a = app();
    assert!(!a.filter.focused());
    assert_eq!(a.mode, Mode::Normal);
    a.handle_chord(chord(KeyCode::Char('j')));
    assert_eq!(a.view.current().unwrap().name, "creative");
    assert!(a.filter.is_empty());
    a.handle_chord(chord(KeyCode::Char('/')));
    assert_eq!(a.mode, Mode::Search);
    assert!(a.filter.focused());
    for c in "creative".chars() {
        a.handle_chord(chord(KeyCode::Char(c)));
    }
    assert_eq!(a.filter.text(), "creative");
    assert_eq!(a.visible_server_indices(), vec![1]);
    assert_eq!(a.view.selected, 1);
    a.handle_chord(chord(KeyCode::Enter));
    assert_eq!(a.mode, Mode::Normal);
    assert_eq!(a.filter.text(), "creative");
    a.handle_chord(chord(KeyCode::Esc));
    assert!(a.filter.is_empty());
    assert_eq!(a.visible_server_indices().len(), 6);
}

#[test]
fn page_filter_row_is_clickable_and_focuses_input() {
    let mut a = app();
    let target = clickable_target(&a, ClickTarget::PageFilter);
    a.handle_click(target);
    assert_eq!(a.mode, Mode::Search);
    assert!(a.filter.focused());
}

#[test]
fn picker_filter_row_is_clickable_and_focuses_input() {
    let mut a = app();
    a.apply(Action::Run(ActionId::ServerCreate));
    let target = clickable_target(&a, ClickTarget::PickerFilter);
    a.handle_click(target);
    match &a.modal {
        Some(Modal::Picker { picker, .. }) => assert!(picker.filter().focused()),
        _ => panic!("expected server create picker"),
    }
}

#[test]
fn favorites_pin_toggle_and_jump() {
    let mut a = app();
    a.handle_chord(chord(KeyCode::Char('j')));
    assert_eq!(a.view.current().unwrap().name, "creative");
    a.handle_chord(chord(KeyCode::Char('m')));
    assert!(a.favorites.contains("creative"));
    assert_eq!(a.view.servers[0].name, "creative");
    assert_eq!(a.view.selected, 0);

    a.handle_chord(chord(KeyCode::Char('j')));
    assert_eq!(a.view.current().unwrap().name, "survival");
    a.handle_chord(chord(KeyCode::Char('m')));
    assert!(a.favorites.contains("survival"));
    assert_eq!(a.view.servers[0].name, "creative");
    assert_eq!(a.view.servers[1].name, "survival");

    a.handle_chord(chord(KeyCode::Char('j')));
    assert_eq!(a.view.current().unwrap().name, "atm10");
    a.handle_chord(chord(KeyCode::Char('\'')));
    assert_eq!(a.view.current().unwrap().name, "creative");
    a.handle_chord(chord(KeyCode::Char('\'')));
    assert_eq!(a.view.current().unwrap().name, "survival");
    a.handle_chord(chord(KeyCode::Char('\'')));
    assert_eq!(a.view.current().unwrap().name, "creative");

    a.handle_chord(chord(KeyCode::Char('m')));
    assert!(!a.favorites.contains("creative"));
    assert_eq!(a.view.servers[0].name, "survival");
    assert_eq!(a.view.current().unwrap().name, "creative");
}

#[test]
fn yank_name_and_path_paste_into_console_input() {
    let mut a = app();
    a.handle_chord(chord(KeyCode::Char('y')));
    assert_eq!(a.register, "survival");
    a.handle_chord(chord(KeyCode::Char('p')));
    assert_eq!(a.mode, Mode::Insert);
    assert_eq!(a.pane, Pane::Console);
    assert_eq!(a.input.text(), "survival");

    a.mode = Mode::Normal;
    a.input.clear();
    a.handle_chord(chord(KeyCode::Char('Y')));
    assert_eq!(a.register, "/srv/mcsup/servers/survival");
    a.handle_chord(chord(KeyCode::Char('p')));
    assert_eq!(a.input.text(), "/srv/mcsup/servers/survival");
}

#[test]
fn view_toggles_update_layout_flags() {
    let mut a = app();
    assert!(!a.compact_columns);
    a.apply(Action::ToggleColumns);
    assert!(a.compact_columns);
    a.apply(Action::ToggleColumns);
    assert!(!a.compact_columns);

    a.apply(Action::ToggleMaximize);
    assert!(a.maximized);
    assert!(!a.sidebar_hidden);
    a.apply(Action::ToggleSidebar);
    assert!(a.sidebar_hidden);
    assert!(!a.maximized);
    assert_eq!(a.pane, Pane::Console);
    a.apply(Action::ToggleSidebar);
    assert!(!a.sidebar_hidden);
    assert_eq!(a.pane, Pane::List);
}

#[test]
fn jump_history_backs_and_forwards_across_servers_and_tabs() {
    let mut a = app();
    a.apply(Action::MoveDown);
    a.apply(Action::MoveDown);
    assert_eq!(a.view.selected, 2);
    a.apply(Action::JumpBack);
    assert_eq!(a.view.selected, 1);
    a.apply(Action::JumpBack);
    assert_eq!(a.view.selected, 0);
    a.apply(Action::JumpForward);
    assert_eq!(a.view.selected, 1);
    a.apply(Action::JumpForward);
    assert_eq!(a.view.selected, 2);

    a.apply(Action::Tab(2));
    assert_eq!(a.tab, Tab::Backups);
    a.apply(Action::JumpBack);
    assert_eq!(a.tab, Tab::Servers);
    assert_eq!(a.view.selected, 2);
    a.apply(Action::JumpForward);
    assert_eq!(a.tab, Tab::Backups);
}

type BackupCalls = std::sync::Arc<std::sync::Mutex<Vec<String>>>;

struct BackupSource {
    calls: BackupCalls,
}

impl BackupSource {
    fn new() -> (Self, BackupCalls) {
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        (
            Self {
                calls: std::sync::Arc::clone(&calls),
            },
            calls,
        )
    }
}

impl DataSource for BackupSource {
    fn workspace(&self) -> WorkspaceView {
        WorkspaceView::sample()
    }
    fn console(&self, _server: &str) -> Vec<ConsoleLine> {
        Vec::new()
    }
    fn tab_rows(&self, _tab: Tab, _server: Option<&str>) -> Vec<RowItem> {
        Vec::new()
    }
    fn backup_snapshots(&self, server: &str) -> Result<Vec<SnapshotSummary>, String> {
        Ok(crate::tui::model::sample_backups(server))
    }
    fn backup_create(
        &self,
        server: &str,
        label: Option<&str>,
        kind: mcsup::domain::backup::BackupKind,
    ) {
        self.calls.lock().unwrap().push(format!(
            "create:{server}:{}:{}",
            kind.as_str(),
            label.unwrap_or("")
        ));
    }
    fn backup_update_label(
        &self,
        server: &str,
        snapshot: &str,
        label: Option<&str>,
    ) -> Result<String, String> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("label:{server}:{snapshot}:{}", label.unwrap_or("")));
        Ok("已保存".to_owned())
    }
    fn backup_delete(&self, server: &str, snapshot: &str) {
        self.calls
            .lock()
            .unwrap()
            .push(format!("delete:{server}:{snapshot}"));
    }
    fn backup_verify(&self, server: &str, snapshot: &str) {
        self.calls
            .lock()
            .unwrap()
            .push(format!("verify:{server}:{snapshot}"));
    }
    fn backup_prune(&self, server: &str, retention: RetentionInput) {
        self.calls
            .lock()
            .unwrap()
            .push(format!("prune:{server}:{:?}", retention.keep));
    }
    fn backup_prune_preview(
        &self,
        server: &str,
        _retention: RetentionInput,
    ) -> Result<mcsup::service::PruneOutcome, String> {
        self.calls.lock().unwrap().push(format!("preview:{server}"));
        let removed = crate::tui::model::sample_backups(server)
            .into_iter()
            .filter(|snap| snap.label.as_deref() == Some("失败"))
            .collect();
        Ok(mcsup::service::PruneOutcome {
            removed,
            objects_reclaimed: 1,
            bytes_reclaimed: 12_000,
            dry_run: true,
        })
    }
    fn backup_restore(&self, server: &str, snapshot: &str, target: RestoreTarget) {
        self.calls
            .lock()
            .unwrap()
            .push(format!("restore:{server}:{snapshot}:{target:?}"));
    }
}

fn backup_app() -> (App, BackupCalls) {
    let (source, calls) = BackupSource::new();
    (App::new(Box::new(source)), calls)
}

#[test]
fn backup_create_form_defaults_kind_from_history() {
    let (mut a, _calls) = backup_app();
    a.apply(Action::Tab(2));
    a.apply(Action::Run(ActionId::ServerBackupCreate));
    match a.modal {
        Some(Modal::Form { form, .. }) => {
            assert_eq!(form.fields.len(), 2);
            assert_eq!(form.fields[0].key, "kind");
            assert_eq!(form.fields[0].value, "incremental");
            assert_eq!(form.fields[1].key, "label");
        }
        _ => panic!("备份创建表单未打开"),
    }
}

#[test]
fn backup_page_loads_selected_server_and_copies_snapshot_id() {
    let (mut a, _calls) = backup_app();
    a.apply(Action::Tab(2));
    assert_eq!(a.tab, Tab::Backups);
    assert_eq!(a.backup_server.as_deref(), Some("survival"));
    assert_eq!(a.backup_rows.len(), 3);
    assert_eq!(a.backup_selected, 0);
    a.apply(Action::Run(ActionId::ServerBackupCopyId));
    assert_eq!(a.register, "20260102t093000-a1b2c3");
    assert!(a.toast.as_deref().unwrap_or_default().contains("快照 ID"));
}

#[test]
fn backup_filter_branches_by_focused_pane() {
    let (mut a, _calls) = backup_app();
    a.apply(Action::Tab(2));
    a.filter.set_text("creative");
    assert_eq!(a.visible_backup_server_indices(), vec![1]);
    assert_eq!(a.visible_backup_indices(), vec![0, 1, 2]);
    a.backup_pane = BackupPane::Snapshots;
    assert_eq!(a.visible_backup_server_indices(), vec![0, 1, 2, 3, 4, 5]);
    a.filter.set_text("失败");
    assert_eq!(a.visible_backup_indices(), vec![2]);
}

#[test]
fn backup_restore_rejects_incomplete_and_confirms_in_place() {
    let (mut a, calls) = backup_app();
    a.apply(Action::Tab(2));
    a.backup_selected = 2;
    a.apply(Action::Run(ActionId::ServerBackupRestore));
    assert!(a.modal.is_none());
    assert!(a.toast.as_deref().unwrap_or_default().contains("不能恢复"));
    a.backup_selected = 0;
    a.apply(Action::Run(ActionId::ServerBackupRestore));
    assert!(matches!(a.modal, Some(Modal::Picker { .. })));
    a.handle_chord(chord(KeyCode::Enter));
    assert!(matches!(a.modal, Some(Modal::Confirm { .. })));
    for c in "20260102t093000-a1b2c3".chars() {
        a.handle_chord(chord(KeyCode::Char(c)));
    }
    a.handle_chord(chord(KeyCode::Enter));
    assert!(a.modal.is_none());
    let calls = calls.lock().unwrap();
    assert!(
        calls
            .iter()
            .any(|c| c.starts_with("restore:survival:20260102t093000-a1b2c3:InPlace")),
        "{calls:?}"
    );
}

#[test]
fn backup_prune_form_validates_retention_and_previews_before_confirm() {
    let (mut a, calls) = backup_app();
    a.apply(Action::Tab(2));
    a.open_backup_prune_form("survival");
    assert!(matches!(a.modal, Some(Modal::Form { .. })));
    a.modal = None;
    a.submit_backup_prune(
        "survival",
        &[
            ("keep".to_owned(), "2".to_owned()),
            ("older_than".to_owned(), "7d".to_owned()),
        ],
    );
    assert!(a.toast.as_deref().unwrap_or_default().contains("二选一"));
    assert!(calls.lock().unwrap().is_empty());
    a.submit_backup_prune("survival", &[("keep".to_owned(), "2".to_owned())]);
    assert!(matches!(a.modal, Some(Modal::Confirm { .. })));
    assert_eq!(calls.lock().unwrap().as_slice(), ["preview:survival"]);
    // 预览确认后才真正清理
    a.handle_chord(chord(KeyCode::Char('y')));
    assert!(
        calls
            .lock()
            .unwrap()
            .iter()
            .any(|c| c == "prune:survival:Some(2)")
    );
}

#[test]
fn backup_prune_preselects_old_snapshots_before_latest_full() {
    let (mut a, _calls) = backup_app();
    a.apply(Action::Tab(2));
    a.apply(Action::Run(ActionId::ServerBackupPrune));
    assert_eq!(a.mode, Mode::Select);
    assert_eq!(a.backup_pane, BackupPane::Snapshots);
    assert_eq!(
        a.backup_selection.iter().cloned().collect::<Vec<_>>(),
        vec!["20251231t180000-778899".to_owned()]
    );
    assert_eq!(a.backup_selected, 2);
}

#[test]
fn backup_snapshot_multi_select_keys_extend_toggle_all_and_collapse() {
    let (mut a, _calls) = backup_app();
    a.apply(Action::Tab(2));
    a.backup_pane = BackupPane::Snapshots;
    a.apply(Action::EnterSelect);
    assert_eq!(a.mode, Mode::Select);
    assert!(a.backup_selection.contains("20260102t093000-a1b2c3"));
    a.apply(Action::MoveDown);
    assert!(a.backup_selection.contains("20260101t220000-d4e5f6"));
    assert_eq!(a.backup_selection.len(), 2);
    a.apply(Action::SelectToggle);
    assert!(!a.backup_selection.contains("20260101t220000-d4e5f6"));
    a.apply(Action::SelectAll);
    assert_eq!(a.backup_selection.len(), 3);
    a.apply(Action::SelectCollapse);
    assert_eq!(a.backup_selection.len(), 1);
    assert!(a.backup_selection.contains("20260101t220000-d4e5f6"));
    a.apply(Action::Back);
    assert!(a.backup_selection.is_empty());
    assert_eq!(a.mode, Mode::Normal);
}

#[test]
fn backup_batch_delete_requires_server_name_then_y() {
    let (mut a, calls) = backup_app();
    a.apply(Action::Tab(2));
    a.backup_pane = BackupPane::Snapshots;
    a.backup_selection
        .insert("20260102t093000-a1b2c3".to_owned());
    a.backup_selection
        .insert("20260101t220000-d4e5f6".to_owned());
    a.apply(Action::Run(ActionId::ServerBackupDelete));
    match &a.modal {
        Some(Modal::Confirm { dialog, .. }) => {
            assert_eq!(dialog.expect.as_deref(), Some("survival"));
            assert!(dialog.title.contains("批量删除"));
        }
        _ => panic!("expected typed confirm"),
    }
    for c in "survival".chars() {
        a.handle_chord(chord(KeyCode::Char(c)));
    }
    a.handle_chord(chord(KeyCode::Enter));
    match &a.modal {
        Some(Modal::Confirm { dialog, .. }) => {
            assert!(dialog.expect.is_none());
            assert!(dialog.message.contains("不可撤销"));
        }
        _ => panic!("expected y/n confirmation"),
    }
    a.handle_chord(chord(KeyCode::Char('y')));
    assert!(a.modal.is_none());
    assert!(a.backup_selection.is_empty());
    assert_eq!(a.mode, Mode::Normal);
    let calls = calls.lock().unwrap();
    assert!(
        calls
            .iter()
            .any(|c| c == "delete:survival:20260102t093000-a1b2c3"),
        "{calls:?}"
    );
    assert!(
        calls
            .iter()
            .any(|c| c == "delete:survival:20260101t220000-d4e5f6"),
        "{calls:?}"
    );
}

#[test]
fn backup_label_create_and_verify_wire_to_source() {
    let (mut a, calls) = backup_app();
    a.apply(Action::Tab(2));
    a.apply(Action::Run(ActionId::ServerBackupLabel));
    assert!(matches!(a.modal, Some(Modal::Form { .. })));
    a.modal = None;
    a.submit_backup_label(
        "survival",
        "20260102t093000-a1b2c3",
        &[("label".to_owned(), "发布前".to_owned())],
    );
    a.submit_backup_create(
        "survival",
        &[
            ("kind".to_owned(), "full".to_owned()),
            ("label".to_owned(), "手动".to_owned()),
        ],
    );
    a.apply(Action::Run(ActionId::ServerBackupVerify));
    let calls = calls.lock().unwrap();
    assert!(
        calls.contains(&"label:survival:20260102t093000-a1b2c3:发布前".to_owned()),
        "{calls:?}"
    );
    assert!(
        calls.contains(&"create:survival:full:手动".to_owned()),
        "{calls:?}"
    );
    assert!(
        calls.contains(&"verify:survival:20260102t093000-a1b2c3".to_owned()),
        "{calls:?}"
    );
}

#[test]
fn server_resources_menu_routes_console_backups_and_mods() {
    use crate::tui::model::ServerResource;

    let mut a = app();
    a.handle_chord(chord(KeyCode::Char('v')));
    match &a.modal {
        Some(Modal::ServerResources { server, selected }) => {
            assert_eq!(server, "survival");
            assert_eq!(*selected, 0);
        }
        _ => panic!("expected server resources modal"),
    }
    a.handle_chord(chord(KeyCode::Char('j')));
    match &a.modal {
        Some(Modal::ServerResources { selected, .. }) => assert_eq!(*selected, 1),
        _ => panic!("expected server resources modal"),
    }
    a.handle_chord(chord(KeyCode::Enter));
    assert_eq!(a.tab, Tab::Backups);
    assert_eq!(a.backup_server.as_deref(), Some("survival"));

    a.apply(Action::Tab(1));
    a.handle_chord(chord(KeyCode::Char('v')));
    a.handle_chord(chord(KeyCode::Char('m')));
    assert_eq!(a.tab, Tab::Mods);
    assert_eq!(a.mods_server.as_deref(), Some("survival"));
    a.handle_chord(chord(KeyCode::Esc));
    assert_eq!(a.tab, Tab::Servers);

    a.handle_chord(chord(KeyCode::Char('v')));
    a.handle_click(ClickTarget::ResourceChoose(
        ServerResource::ALL
            .iter()
            .position(|r| *r == ServerResource::Console)
            .unwrap(),
    ));
    assert!(a.modal.is_none());
    assert_eq!(a.pane, Pane::Console);
    assert_eq!(a.mode, Mode::Insert);
}

#[test]
fn server_resources_rejects_multi_server_selection() {
    let mut a = app();
    a.handle_chord(chord(KeyCode::Char('V')));
    a.handle_chord(chord(KeyCode::Char('j')));
    assert_eq!(a.selection.len(), 2);
    a.apply(Action::OpenServerResources);
    assert!(a.modal.is_none());
    assert!(
        a.toast
            .as_deref()
            .unwrap_or_default()
            .contains("单选一台服务器")
    );
}

#[test]
fn mod_page_filter_focuses_on_slash_and_matches_full_fields() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut a = App::with_channel(Box::new(SampleSource::new()), rx, Lang::Zh);
    a.open_mods_for("survival".to_owned());
    let mut foo = mod_row("foo.jar", "Foo");
    foo.mod_id = Some("alpha-mod".to_owned());
    foo.project = Some("mod/foo".to_owned());
    foo.dependencies = vec!["dep-x".to_owned()];
    let mut bar = mod_row("bar.jar", "Bar");
    bar.mc = "1.20".to_owned();
    bar.missing_deps = vec!["dep-y".to_owned()];
    tx.send(Msg::Mods {
        server: "survival".to_owned(),
        rows: vec![foo, bar],
        disabled: Vec::new(),
        uninstalled: Vec::new(),
        error: None,
    })
    .expect("send");
    a.tick();

    assert!(!a.filter.focused());
    a.handle_chord(chord(KeyCode::Char('/')));
    assert!(a.filter.focused());
    for c in "alpha-mod".chars() {
        a.handle_chord(chord(KeyCode::Char(c)));
    }
    assert_eq!(a.visible_row_indices(), vec![0]);
    assert_eq!(a.row_selected, 0);

    a.handle_chord(chord(KeyCode::Esc));
    assert!(a.filter.is_empty());
    a.handle_chord(chord(KeyCode::Char('/')));
    for c in "1.20".chars() {
        a.handle_chord(chord(KeyCode::Char(c)));
    }
    assert_eq!(a.visible_row_indices(), vec![1]);

    a.handle_chord(chord(KeyCode::Esc));
    a.handle_chord(chord(KeyCode::Char('/')));
    for c in "dep-x".chars() {
        a.handle_chord(chord(KeyCode::Char(c)));
    }
    assert_eq!(a.visible_row_indices(), vec![0]);
}

#[test]
fn mod_page_views_filter_rows_and_click_switches_view() {
    use crate::tui::model::ModView;

    let (tx, rx) = std::sync::mpsc::channel();
    let mut a = App::with_channel(Box::new(SampleSource::new()), rx, Lang::Zh);
    a.open_mods_for("survival".to_owned());
    let mut foo = mod_row("foo.jar", "Foo");
    foo.update = Some("2.0".to_owned());
    let mut bar = mod_row("bar.jar", "Bar");
    bar.risk = ModRisk::Review;
    bar.missing_deps = vec!["dep".to_owned()];
    let mut baz = mod_row("baz.jar", "Baz");
    baz.fit = Some(ModFit::Rejected);
    tx.send(Msg::Mods {
        server: "survival".to_owned(),
        rows: vec![foo, bar, baz],
        disabled: vec![mod_row("off.jar", "Off")],
        uninstalled: vec![UninstalledMod {
            file: "broken.jar".to_owned(),
            reason: "invalid zip".to_owned(),
        }],
        error: None,
    })
    .expect("send");
    a.tick();
    assert_eq!(a.tab_rows.len(), 3);

    a.apply(Action::NextModView);
    assert_eq!(a.mods_view, ModView::Disabled);
    assert_eq!(a.tab_rows.len(), 1);
    assert_eq!(a.tab_rows[0].title, "Off");
    a.apply(Action::NextModView);
    assert_eq!(a.mods_view, ModView::Uninstalled);
    assert_eq!(a.tab_rows.len(), 1);
    assert_eq!(a.tab_rows[0].detail, "invalid zip");
    a.apply(Action::NextModView);
    assert_eq!(a.mods_view, ModView::Issues);
    assert_eq!(a.tab_rows.len(), 2);
    a.apply(Action::NextModView);
    assert_eq!(a.mods_view, ModView::Updates);
    assert_eq!(a.tab_rows.len(), 1);
    a.handle_click(ClickTarget::ModView(ModView::Enabled));
    assert_eq!(a.mods_view, ModView::Enabled);
    assert_eq!(a.tab_rows.len(), 3);
}

#[test]
fn mod_homepage_supports_modrinth_and_curseforge() {
    assert_eq!(
        mod_homepage(Some("modrinth"), Some("sodium"), "AANobbMI"),
        Some("https://modrinth.com/mod/sodium".to_owned())
    );
    assert_eq!(
        mod_homepage(Some("curseforge"), Some("jei"), "238222"),
        Some("https://www.curseforge.com/minecraft/mc-mods/jei".to_owned())
    );
    assert_eq!(
        mod_homepage(None, None, "238222"),
        Some("https://www.curseforge.com/minecraft/mc-mods/238222".to_owned())
    );
    assert_eq!(
        mod_homepage(None, Some("sodium"), "AANobbMI"),
        Some("https://modrinth.com/mod/sodium".to_owned())
    );
    assert_eq!(mod_homepage(Some("modrinth"), Some("bad slug"), "x"), None);
}

#[test]
fn mod_page_homepage_shortcut_opens_browser_request() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut a = App::with_channel(Box::new(SampleSource::new()), rx, Lang::Zh);
    a.open_mods_for("survival".to_owned());
    let mut foo = mod_row("foo.jar", "Foo");
    foo.homepage = Some("https://modrinth.com/mod/foo".to_owned());
    tx.send(Msg::Mods {
        server: "survival".to_owned(),
        rows: vec![foo],
        disabled: Vec::new(),
        uninstalled: Vec::new(),
        error: None,
    })
    .expect("send");
    a.tick();
    a.apply(Action::OpenModHomepage);
    match a.take_external_request() {
        Some(ExternalAction::OpenUrl(url)) => {
            assert_eq!(url, "https://modrinth.com/mod/foo");
        }
        _ => panic!("expected OpenUrl external action"),
    }
}

#[test]
fn mod_page_batch_action_uses_fixed_server_and_selected_files() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut a = App::with_channel(Box::new(SampleSource::new()), rx, Lang::Zh);
    a.open_mods_for("survival".to_owned());
    tx.send(Msg::Mods {
        server: "survival".to_owned(),
        rows: vec![mod_row("foo.jar", "Foo"), mod_row("bar.jar", "Bar")],
        disabled: Vec::new(),
        uninstalled: Vec::new(),
        error: None,
    })
    .expect("send");
    a.tick();
    a.handle_chord(chord(KeyCode::Char('V')));
    a.handle_chord(chord(KeyCode::Char('j')));
    assert_eq!(a.mod_selection_count(), 2);
    assert_eq!(
        a.selected_mod_files()
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        vec!["foo.jar", "bar.jar"]
    );

    // 切到另一台服务器也不影响 Mod 页固定上下文
    a.view.selected = a.view.servers.len().saturating_sub(1);
    a.apply(Action::Run(ActionId::ServerModRemove));
    match &a.modal {
        Some(Modal::Confirm { pending, .. }) => match pending {
            Pending::ModRemove { server, files } => {
                assert_eq!(server, "survival");
                assert_eq!(files, &vec!["foo.jar".to_owned(), "bar.jar".to_owned()]);
            }
            _ => panic!("expected mod remove pending"),
        },
        _ => panic!("expected remove confirm"),
    }
    a.handle_chord(chord(KeyCode::Char('y')));
    assert!(
        a.toast
            .as_deref()
            .unwrap_or_default()
            .contains("已移除 2 个 Mod")
    );
    assert_eq!(a.mod_selection_count(), 0);
    assert_eq!(a.mode, Mode::Normal);
}
