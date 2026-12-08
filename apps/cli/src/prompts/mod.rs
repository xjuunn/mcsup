//! 共享交互组件
//!
//! `workspace init` / `server create` / `server remove` / `server set` 等
//! 入口共用这里的步骤提示、选择器与校验重输。组件只做 UI 与输入校验，
//! 业务判定仍在 service / domain；调用方必须先经
//! `printer.is_interactive()` 守卫，非交互（JSON / 非 TTY）绝不进入提示分支。

use crate::locale::Lang;
use crate::output::Printer;
use anyhow::{Context, Result};
use inquire::autocompletion::Replacement;
use inquire::validator::{ErrorMessage, Validation};
use inquire::{
    Autocomplete, Confirm, CustomUserError, MultiSelect, Password, PasswordDisplayMode, Select,
    Text,
};
use mcsup::domain::workspace::WorkspaceName;
use mcsup::port::RemoteName;
use mcsup::service::{MARKER_FILE, NOISE_ENTRIES, absolute_path};
use std::path::{Path, PathBuf};

mod pager;
mod scoped;

pub(crate) use pager::{NEXT as NEXT_PAGE, PREV as PREV_PAGE, with_pagers};
pub(crate) use scoped::{
    Backable, EnterMode, ScopeHint, ScopedChoice, Single, select_filter_backable,
    select_filter_scoped,
};

/// 交互文案的二元取用：`zh` / `en` 都是已渲染好的字符串
///
/// 交互组件自己不知道语言，统一由调用方把 [`Printer::lang`] 传进来。
/// 校验错误、帮助行、选项标签都必须走这里，否则 `--lang en` 只翻译了
/// clap 帮助和错误，提示框仍是中文。
fn l(lang: Lang, zh: impl Into<String>, en: impl Into<String>) -> String {
    match lang {
        Lang::Zh => zh.into(),
        Lang::En => en.into(),
    }
}

/// 空输入的校验文案（可过滤选择的两个组件共用）
#[must_use]
pub(crate) fn err_empty_input(lang: Lang) -> String {
    l(
        lang,
        "请输入关键字或从建议中选择",
        "type a keyword or pick a suggestion",
    )
}

/// 空结果 / 过滤无匹配时的提示（可过滤选择的两个组件共用）
#[must_use]
pub(crate) fn err_no_matches(lang: Lang, esc_help: &str) -> String {
    l(
        lang,
        format!("没有匹配结果；按 Esc {esc_help}"),
        format!("no matches; Esc {esc_help}"),
    )
}

/// 非候选全名的校验文案（同上）
#[must_use]
pub(crate) fn err_not_a_choice(lang: Lang) -> String {
    l(
        lang,
        "请从建议中选择一个选项",
        "pick one of the suggestions",
    )
}

/// 步骤标题：`[n/N] 标题`（多阶段任务的统一回显风格）
pub(crate) fn step(printer: Printer, step: usize, total: usize, title: &str) {
    printer.print_section(&format!("[{step}/{total}] {title}"));
}

/// 统一交互外观：所有提示共用一套符号与配色
///
/// - 待答：`?` 青
/// - 已答：`✔` 绿
/// - 帮助：`[…]` 暗灰
/// - 错误：`✖` 红
/// - 光标：`❯`；勾选框：`■` / `□`
///
/// 从 [`RenderConfig::default`] 出发而不是 `empty()`：保留 `NO_COLOR`
/// 判定，只覆盖符号与强调色。
pub(crate) fn init_render_config() {
    use inquire::ui::{Color, ErrorMessageRenderConfig, RenderConfig, StyleSheet, Styled};
    let config = RenderConfig::default()
        .with_prompt_prefix(Styled::new("?").with_fg(Color::LightCyan))
        .with_answered_prompt_prefix(Styled::new("✔").with_fg(Color::LightGreen))
        .with_help_message(StyleSheet::new().with_fg(Color::DarkGrey))
        .with_error_message(
            ErrorMessageRenderConfig::default_colored().with_prefix(Styled::new("✖")),
        )
        .with_highlighted_option_prefix(Styled::new("❯").with_fg(Color::LightCyan))
        .with_selected_checkbox(Styled::new("■").with_fg(Color::LightCyan))
        .with_unselected_checkbox(Styled::new("□").with_fg(Color::DarkGrey))
        .with_answer(StyleSheet::new().with_fg(Color::LightCyan));
    inquire::set_global_render_config(config);
}

/// 通用确认（默认值随调用方）
///
/// # Errors
///
/// 读取终端输入失败时返回底层错误
pub(crate) fn confirm_yes(lang: Lang, message: &str, default: bool) -> Result<bool> {
    // 长耗时步骤期间按下的回车会留在缓冲里，先排空再提问
    crate::input::discard_pending_input();
    Confirm::new(message)
        .with_default(default)
        .prompt()
        .context(l(lang, "读取确认输入", "reading confirmation"))
}

/// 带 `--yes` 语义的确认：全局 `--yes` 下直接返回 `true`，否则才提问
///
/// `--yes` 只跳过确认式提问（是 / 否），不跳过名称、版本这类必填参数的选择：
/// 后者由调用方在确认之外单独走补参交互。
///
/// # Errors
///
/// 读取终端输入失败时返回底层错误
pub(crate) fn confirm_or_yes(printer: Printer, message: &str, default: bool) -> Result<bool> {
    if printer.assumes_yes() {
        return Ok(true);
    }
    if !printer.is_interactive() {
        return Ok(default);
    }
    confirm_yes(printer.lang(), message, default)
}

/// 危险操作的第二道闸：逐字输入目标名称确认
///
/// # Errors
///
/// 读取终端输入失败时返回底层错误
pub(crate) fn confirm_by_name(lang: Lang, message: &str, expected: &str) -> Result<()> {
    let expected = expected.to_owned();
    let _: String = Text::new(message)
        .with_validator(move |input: &str| Ok(name_matches(lang, input, &expected)))
        .prompt()
        .context(l(lang, "已取消", "cancelled"))?;
    Ok(())
}

/// 名称逐字匹配（`confirm_by_name` 的校验内核）
#[must_use]
pub(crate) fn name_matches(lang: Lang, input: &str, expected: &str) -> Validation {
    if input.trim() == expected {
        Validation::Valid
    } else {
        Validation::Invalid(ErrorMessage::Custom(l(
            lang,
            "名称不匹配，请重新输入（Ctrl+C 取消）",
            "name does not match; try again (Ctrl+C to cancel)",
        )))
    }
}

/// `workspace init` 无 `--dir` 时的目录位置三选项
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WorkspaceLocation {
    /// 数据目录 `{data_dir}/mcsup/workspaces/<名称>`（名称确定后才合成路径）
    DataDir,
    /// 当前工作目录
    CurrentDir,
    /// 自定义目录（已按入库口径绝对化）
    Custom(PathBuf),
}

#[derive(Debug, Clone, Copy)]
enum LocationKind {
    Data,
    Current,
    Custom,
}

#[derive(Debug, Clone)]
struct LocationChoice {
    label: String,
    kind: LocationKind,
}

impl std::fmt::Display for LocationChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

/// 目录位置三选项；自定义路径走带校验的输入，交互下重输而不是终止
///
/// # Errors
///
/// 读取终端输入失败时返回底层错误
pub(crate) fn pick_workspace_location(lang: Lang) -> Result<WorkspaceLocation> {
    let data_root = crate::config::platform_data_dir().join("workspaces");
    let cwd = std::env::current_dir().context(l(
        lang,
        "获取当前工作目录失败",
        "cannot read the current directory",
    ))?;
    let choices = vec![
        LocationChoice {
            label: l(
                lang,
                format!("mcsup 数据目录 ({}/<名称>)", data_root.display()),
                format!("mcsup data directory ({}/<name>)", data_root.display()),
            ),
            kind: LocationKind::Data,
        },
        LocationChoice {
            label: l(
                lang,
                format!("当前目录 ({})", cwd.display()),
                format!("current directory ({})", cwd.display()),
            ),
            kind: LocationKind::Current,
        },
        LocationChoice {
            label: l(lang, "自定义目录", "custom directory"),
            kind: LocationKind::Custom,
        },
    ];
    let picked = Select::new(&l(lang, "工作区目录", "workspace location"), choices)
        .prompt()
        .context(l(lang, "读取目录选择", "reading the location choice"))?;
    match picked.kind {
        LocationKind::Data => Ok(WorkspaceLocation::DataDir),
        LocationKind::Current => Ok(WorkspaceLocation::CurrentDir),
        LocationKind::Custom => Ok(WorkspaceLocation::Custom(input_custom_path(lang)?)),
    }
}

fn input_custom_path(lang: Lang) -> Result<PathBuf> {
    let input: String = Text::new(&l(lang, "自定义目录", "custom directory"))
        .with_default(".")
        .with_help_message(&l(
            lang,
            "回车接受默认值；不存在的目录会自动创建",
            "enter accepts the default; a missing directory is created",
        ))
        .with_validator(move |input: &str| Ok(validate_dir_input(lang, input)))
        .prompt()
        .context(l(lang, "读取自定义目录", "reading the custom directory"))?;
    Ok(absolute_path(Path::new(input.trim())))
}

/// 目录输入校验：`dir_issue` 判据映射为 inquire 校验（非空且非工作区 /
/// 指向文件 / 最近存在的祖先不是目录 → 重输）
#[must_use]
pub(crate) fn validate_dir_input(lang: Lang, input: &str) -> Validation {
    match dir_issue(lang, Path::new(input.trim())) {
        None => Validation::Valid,
        Some(message) => Validation::Invalid(ErrorMessage::Custom(message)),
    }
}

/// 目录不可用的原因；`None` 表示可以交给 `workspace init`
///
/// - 不存在：最近存在的祖先必须是目录（`file/sub` 必然建不出来）
/// - 是文件：不可用
/// - 非空且缺 `workspace.toml`：既不是工作区也不是空目录，拒绝覆盖
/// - 非空但有 marker：中断恢复场景，放行（由 service 补注册）
/// - 仅噪声文件（`.DS_Store` 等）：按空目录放行，口径与 service 判空一致
#[must_use]
pub(crate) fn dir_issue(lang: Lang, raw: &Path) -> Option<String> {
    let abs = absolute_path(raw);
    if !abs.exists() {
        return match nearest_existing(&abs) {
            Some(existing) if existing.is_dir() => None,
            Some(existing) => Some(l(
                lang,
                format!("{} 不是目录", existing.display()),
                format!("{} is not a directory", existing.display()),
            )),
            None => None,
        };
    }
    if !abs.is_dir() {
        return Some(l(
            lang,
            format!("{} 是一个文件", abs.display()),
            format!("{} is a file", abs.display()),
        ));
    }
    match std::fs::read_dir(&abs) {
        Err(err) => Some(l(
            lang,
            format!("无法读取 {}: {err}", abs.display()),
            format!("cannot read {}: {err}", abs.display()),
        )),
        Ok(entries) => {
            let foreign = entries.flatten().any(|entry| {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                !NOISE_ENTRIES.contains(&name.as_ref())
            });
            if foreign && !abs.join(MARKER_FILE).exists() {
                return Some(l(
                    lang,
                    format!("{} 非空且不是工作区（缺少 {MARKER_FILE}）", abs.display()),
                    format!(
                        "{} is not empty and is not a workspace (missing {MARKER_FILE})",
                        abs.display()
                    ),
                ));
            }
            None
        }
    }
}

/// 自身或最近存在的祖先
fn nearest_existing(path: &Path) -> Option<PathBuf> {
    let mut current = path;
    loop {
        if current.exists() {
            return Some(current.to_path_buf());
        }
        current = current.parent()?;
    }
}

/// 名称输入：回车取默认值，非法即时重输
///
/// # Errors
///
/// 读取终端输入失败时返回底层错误
pub(crate) fn input_name(lang: Lang, label: &str, default: &str) -> Result<String> {
    let input: String = text_input(
        label,
        default,
        &l(
            lang,
            "字母、数字、-、_，最长 64；回车取默认值",
            "letters, digits, - or _, up to 64; enter keeps the default",
        ),
    )
    .with_validator(move |input: &str| Ok(validate_name(lang, input)))
    .prompt()
    .context(l(lang, "读取名称输入", "reading the name"))?;
    let trimmed = input.trim();
    if trimmed.is_empty() {
        Ok(default.to_owned())
    } else {
        Ok(trimmed.to_owned())
    }
}

/// 名称校验：空 = 取默认；其余按 domain 规则
#[must_use]
pub(crate) fn validate_name(lang: Lang, input: &str) -> Validation {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Validation::Valid;
    }
    match WorkspaceName::parse(trimmed) {
        Ok(_) => Validation::Valid,
        Err(_) => Validation::Invalid(ErrorMessage::Custom(l(
            lang,
            "名称只能包含字母、数字、-、_，最长 64 字符",
            "names may only contain letters, digits, - or _, up to 64 characters",
        ))),
    }
}

/// 把任意文本收敛成合法的服务器 / 工作区名（`[A-Za-z0-9_-]`，≤64 字节）
///
/// 用于从整合包标题 + 版本号推导默认服务器名：非法字符折叠为单个 `-`，
/// 去掉首尾的 `-`，超长截断到 64 字节。结果为空时退回 `server`。
#[must_use]
pub(crate) fn sanitize_name(raw: &str) -> String {
    const MAX: usize = 64;
    let mut out = String::with_capacity(raw.len());
    let mut last_dash = false;
    for ch in raw.chars() {
        let mapped = if ch.is_ascii_alphanumeric() || ch == '_' {
            ch
        } else {
            '-'
        };
        if mapped == '-' {
            // 连续的非法字符只留一个 `-`；开头的 `-` 直接丢弃
            if last_dash || out.is_empty() {
                continue;
            }
            last_dash = true;
        } else {
            last_dash = false;
        }
        out.push(mapped);
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.len() > MAX {
        out.truncate(MAX);
        while out.ends_with('-') {
            out.pop();
        }
    }
    if out.is_empty() {
        "server".to_owned()
    } else {
        out
    }
}

/// 远端名输入：回车取默认值，非法即时重输
///
/// 与工作区 / 服务器名不同，远端名允许 `.`，且禁用 `all` / `local` / `remote`
/// 这三个 `--origin` 保留字，因此单独按 [`RemoteName`] 的规则校验。
///
/// # Errors
///
/// 读取终端输入失败时返回底层错误
pub(crate) fn input_remote_name(lang: Lang, label: &str, default: &str) -> Result<String> {
    let input: String = text_input(
        label,
        default,
        &l(
            lang,
            "字母、数字、-、_、.，最长 64；不能是 all / local / remote；回车取默认值",
            "letters, digits, - or _, or ., up to 64; not all/local/remote; enter keeps the default",
        ),
    )
    .with_validator(move |input: &str| Ok(validate_remote_name(lang, input)))
    .prompt()
    .context(l(lang, "读取名称输入", "reading the name"))?;
    let trimmed = input.trim();
    if trimmed.is_empty() {
        Ok(default.to_owned())
    } else {
        Ok(trimmed.to_owned())
    }
}

/// 远端名校验：空 = 取默认；其余按 [`RemoteName`] 规则
#[must_use]
pub(crate) fn validate_remote_name(lang: Lang, input: &str) -> Validation {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Validation::Valid;
    }
    match RemoteName::parse(trimmed) {
        Ok(_) => Validation::Valid,
        Err(_) => Validation::Invalid(ErrorMessage::Custom(l(
            lang,
            "名称需为 1–64 个字母、数字、-、_ 或 .，且不能是 all / local / remote",
            "names must be 1-64 letters, digits, -, _ or ., and not all/local/remote",
        ))),
    }
}

/// 通用文本输入：回车取默认值（默认值常为该项当前值）
///
/// # Errors
///
/// 读取终端输入失败时返回底层错误
pub(crate) fn input_text(lang: Lang, label: &str, default: &str, help: &str) -> Result<String> {
    // 长耗时步骤期间按下的回车会留在缓冲里，先排空再提问：否则用户还没看到
    // 问题，缓冲里的回车就已经把默认值提交了
    crate::input::discard_pending_input();
    let input: String =
        text_input(label, default, help)
            .prompt()
            .context(l(lang, "读取输入", "reading input"))?;
    let trimmed = input.trim();
    if trimmed.is_empty() {
        Ok(default.to_owned())
    } else {
        Ok(trimmed.to_owned())
    }
}

/// 构造文本输入框：空默认值 / 空帮助行不设置
///
/// inquire 会把默认值渲染成 `()`、帮助行渲染成 `[]`；传空串就会留下
/// 一对空括号。调用方不必各自判断，统一在这里过滤。
fn text_input<'a>(label: &'a str, default: &'a str, help: &'a str) -> Text<'a, 'static> {
    let mut prompt = Text::new(label);
    if !default.is_empty() {
        prompt = prompt.with_default(default);
    }
    if !help.is_empty() {
        prompt = prompt.with_help_message(help);
    }
    prompt
}

/// 布尔选择（`server set autostart` 等）：默认项置顶，回车即取默认
///
/// # Errors
///
/// 读取终端输入失败时返回底层错误
pub(crate) fn select_bool(lang: Lang, label: &str, default: bool) -> Result<bool> {
    select_bool_with_help(lang, label, default, "")
}

/// 带帮助行的布尔选择（安装向导用）
///
/// # Errors
///
/// 读取终端输入失败时返回底层错误
pub(crate) fn select_bool_with_help(
    lang: Lang,
    label: &str,
    default: bool,
    help: &str,
) -> Result<bool> {
    crate::input::discard_pending_input();
    let (yes, no) = match lang {
        Lang::Zh => ("是", "否"),
        Lang::En => ("Yes", "No"),
    };
    let choices = vec![yes, no];
    let mut prompt = Select::new(label, choices).with_starting_cursor(usize::from(!default));
    if !help.is_empty() {
        prompt = prompt.with_help_message(help);
    }
    let picked = prompt
        .prompt()
        .context(l(lang, "读取选择", "reading the choice"))?;
    Ok(picked == yes)
}

/// 从固定取值中选择（安装向导的枚举字段）
///
/// # Errors
///
/// 读取终端输入失败时返回底层错误
pub(crate) fn select_choice(
    lang: Lang,
    label: &str,
    choices: &[String],
    default: Option<&str>,
    help: &str,
) -> Result<String> {
    crate::input::discard_pending_input();
    let mut prompt = Select::new(label, choices.to_vec());
    if let Some(index) = default.and_then(|value| choices.iter().position(|item| item == value)) {
        prompt = prompt.with_starting_cursor(index);
    }
    if !help.is_empty() {
        prompt = prompt.with_help_message(help);
    }
    prompt
        .prompt()
        .context(l(lang, "读取选择", "reading the choice"))
}

/// 多选列表：空格切换、回车确认；返回按候选顺序排列的勾选值
///
/// 勾选框用 `■` / `□`，当前项用 `❯`；`checked` 决定初始勾选状态。
///
/// # Errors
///
/// 读取终端输入失败时返回底层错误
pub(crate) fn select_many(
    lang: Lang,
    label: &str,
    help: &str,
    choices: &[String],
    checked: &[String],
    required: bool,
) -> Result<Vec<String>> {
    crate::input::discard_pending_input();
    let defaults = choices
        .iter()
        .enumerate()
        .filter(|(_, choice)| checked.iter().any(|item| item == *choice))
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    let mut prompt = MultiSelect::new(label, choices.to_vec());
    if !defaults.is_empty() {
        prompt = prompt.with_default(&defaults);
    }
    if !help.is_empty() {
        prompt = prompt.with_help_message(help);
    }
    if required {
        prompt = prompt.with_validator(
            move |selected: &[inquire::list_option::ListOption<&String>]| {
                if selected.is_empty() {
                    Ok(Validation::Invalid(ErrorMessage::Custom(l(
                        lang,
                        "至少选择一项",
                        "select at least one option",
                    ))))
                } else {
                    Ok(Validation::Valid)
                }
            },
        );
    }
    let picked = prompt
        .prompt()
        .context(l(lang, "读取选择", "reading the choice"))?;
    Ok(picked)
}

/// 遮蔽输入（安装向导的密钥字段）：不回显、不进入命令历史
///
/// # Errors
///
/// 读取终端输入失败时返回底层错误
pub(crate) fn input_secret(lang: Lang, label: &str, help: &str) -> Result<String> {
    crate::input::discard_pending_input();
    let mut prompt = Password::new(label)
        .without_confirmation()
        // inquire 默认 Hidden：一个字符都不显示，用户会以为键盘没反应。
        // Masked 让每输入一个字符显示一个 `*`，长度可见但内容不可见。
        .with_display_mode(PasswordDisplayMode::Masked);
    if !help.is_empty() {
        prompt = prompt.with_help_message(help);
    }
    let input = prompt
        .prompt()
        .context(l(lang, "读取输入", "reading input"))?;
    Ok(input.trim().to_owned())
}

/// 提示是否被 Esc / Ctrl+C 取消：交互循环据此静默退出而非报错
#[must_use]
pub(crate) fn is_cancelled(err: &anyhow::Error) -> bool {
    matches!(
        err.root_cause().downcast_ref::<inquire::InquireError>(),
        Some(
            inquire::InquireError::OperationCanceled | inquire::InquireError::OperationInterrupted
        )
    )
}

/// 目录名可作默认工作区名时返回它；不合法由调用方退回序号
#[must_use]
pub(crate) fn default_name_for_dir(dir: &Path) -> Option<String> {
    let file = dir.file_name()?.to_str()?;
    WorkspaceName::parse(file).ok()?;
    Some(file.to_owned())
}

/// 可过滤名称选择：仅一个选项直接返回；否则输入关键字、从建议中选
///
/// # Errors
///
/// 无可选项、读取终端输入失败或结果无法归一到候选名时返回错误
pub(crate) fn select_filter(lang: Lang, label: &str, options: &[String]) -> Result<String> {
    match options {
        [] => {
            return Err(anyhow::anyhow!(l(
                lang,
                "没有可选项",
                "no options available"
            )));
        }
        [only] => return Ok((*only).clone()),
        _ => {}
    }
    let choices = options.to_vec();
    let validator_choices = choices.clone();
    let input: String = Text::new(label)
        .with_help_message(&l(
            lang,
            "输入关键字过滤；从建议中选择后回车",
            "type to filter; pick a suggestion and press enter",
        ))
        .with_autocomplete(FilterComplete { choices })
        .with_validator(move |input: &str| Ok(validate_choice(lang, input, &validator_choices)))
        .prompt()
        .context(l(lang, "读取选择", "reading the choice"))?;
    canonical_choice(input.trim(), options)
        .cloned()
        .ok_or_else(|| {
            anyhow::anyhow!(l(
                lang,
                format!("无效选择: {input}"),
                format!("invalid choice: {input}")
            ))
        })
}

/// 大小写不敏感的关键字过滤（空关键字 = 全部候选）
pub(crate) fn filter_choices<'a>(choices: &'a [String], input: &str) -> Vec<&'a String> {
    let key = input.trim().to_lowercase();
    if key.is_empty() {
        return choices.iter().collect();
    }
    choices
        .iter()
        .filter(|choice| choice.to_lowercase().contains(&key))
        .collect()
}

/// 大小写不敏感的全名匹配（把用户输入归一到候选名；部分匹配不算）
pub(crate) fn canonical_choice<'a>(input: &str, choices: &'a [String]) -> Option<&'a String> {
    choices
        .iter()
        .find(|choice| choice.eq_ignore_ascii_case(input))
}

/// 选择校验：必须是某个候选的全名（大小写不敏感），空输入无效
#[must_use]
pub(crate) fn validate_choice(lang: Lang, input: &str, choices: &[String]) -> Validation {
    let input = input.trim();
    if input.is_empty() {
        return Validation::Invalid(ErrorMessage::Custom(err_empty_input(lang)));
    }
    if canonical_choice(input, choices).is_some() {
        Validation::Valid
    } else {
        Validation::Invalid(ErrorMessage::Custom(err_not_a_choice(lang)))
    }
}

/// 输入关键字 → 过滤后的建议列表
#[derive(Debug, Clone)]
struct FilterComplete {
    choices: Vec<String>,
}

impl Autocomplete for FilterComplete {
    fn get_suggestions(&mut self, input: &str) -> Result<Vec<String>, CustomUserError> {
        Ok(filter_choices(&self.choices, input)
            .into_iter()
            .take(10)
            .cloned()
            .collect())
    }

    fn get_completion(
        &mut self,
        input: &str,
        highlighted_suggestion: Option<String>,
    ) -> Result<Replacement, CustomUserError> {
        // 用户显式高亮的建议优先；不合法的高亮一律拒绝
        if let Some(highlighted) = highlighted_suggestion {
            return if self.choices.contains(&highlighted) {
                Ok(Some(highlighted))
            } else {
                Ok(None)
            };
        }
        let input = input.trim();
        if input.is_empty() {
            return Ok(None);
        }
        // 输入已是全名 → 归一后采纳
        if let Some(exact) = canonical_choice(input, &self.choices) {
            return Ok(Some(exact.clone()));
        }
        // 单一匹配 → 自动补全
        if let [only] = filter_choices(&self.choices, input)[..] {
            return Ok(Some((*only).clone()));
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn default_name_prefers_valid_dirname() {
        assert_eq!(
            default_name_for_dir(Path::new("/tmp/my-ws")).as_deref(),
            Some("my-ws")
        );
        assert_eq!(
            default_name_for_dir(Path::new("/tmp/ws_1")).as_deref(),
            Some("ws_1")
        );
        assert!(default_name_for_dir(Path::new("/tmp/带空格")).is_none());
        assert!(default_name_for_dir(Path::new("/tmp/a b")).is_none());
        assert!(default_name_for_dir(Path::new("/")).is_none());
        assert_eq!(
            default_name_for_dir(Path::new("relative-name")).as_deref(),
            Some("relative-name")
        );
    }

    #[test]
    fn sanitize_name_folds_invalid_chars_and_truncates() {
        // 空格、方括号、冒号等非法字符折叠成单个 `-`
        assert_eq!(
            sanitize_name("Better MC [FORGE] BMC4-v63 HF"),
            "Better-MC-FORGE-BMC4-v63-HF"
        );
        // 非 ASCII（商标符号）同样折叠
        assert_eq!(
            sanitize_name("Prominence™ II: Hasturian Era"),
            "Prominence-II-Hasturian-Era"
        );
        // 下划线保留，首尾与连续的 `-` 去掉
        assert_eq!(sanitize_name("__a__"), "__a__");
        assert_eq!(sanitize_name("  --x--  "), "x");
        // 空 / 全非法 → 退回 server
        assert_eq!(sanitize_name("   "), "server");
        assert_eq!(sanitize_name("[]"), "server");
        // 超长截断到不超过 64 字节，且不留尾部 `-`
        let long = sanitize_name(&"a ".repeat(80));
        assert!(long.len() <= 64, "{long}");
        assert!(!long.ends_with('-'));
        // 结果必然能通过 domain 名称校验
        assert!(matches!(validate_name(Lang::Zh, &long), Validation::Valid));
    }

    #[test]
    fn name_validation_follows_domain_rules() {
        assert!(matches!(
            validate_name(Lang::Zh, "ws-01"),
            Validation::Valid
        ));
        assert!(matches!(validate_name(Lang::Zh, "ws_1"), Validation::Valid));
        assert!(matches!(validate_name(Lang::Zh, "  "), Validation::Valid));
        assert!(matches!(
            validate_name(Lang::Zh, "bad name"),
            Validation::Invalid(_)
        ));
        assert!(matches!(
            validate_name(Lang::Zh, "a/b"),
            Validation::Invalid(_)
        ));
        assert!(matches!(
            validate_name(Lang::Zh, &"x".repeat(64)),
            Validation::Valid
        ));
        assert!(matches!(
            validate_name(Lang::Zh, &"x".repeat(65)),
            Validation::Invalid(_)
        ));
    }

    #[test]
    fn remote_name_validation_follows_port_rules() {
        assert!(matches!(
            validate_remote_name(Lang::Zh, "prod-box.local"),
            Validation::Valid
        ));
        assert!(matches!(
            validate_remote_name(Lang::Zh, "  "),
            Validation::Valid
        ));
        assert!(matches!(
            validate_remote_name(Lang::Zh, "all"),
            Validation::Invalid(_)
        ));
        assert!(matches!(
            validate_remote_name(Lang::Zh, "local"),
            Validation::Invalid(_)
        ));
        assert!(matches!(
            validate_remote_name(Lang::Zh, "bad name"),
            Validation::Invalid(_)
        ));
        assert!(matches!(
            validate_remote_name(Lang::Zh, "a/b"),
            Validation::Invalid(_)
        ));
    }

    #[test]
    fn dir_issue_accepts_fresh_noise_and_workspace_dirs() {
        let tmp = tempdir().expect("tempdir");
        let fresh = tmp.path().join("fresh");
        assert!(dir_issue(Lang::Zh, &fresh).is_none(), "不存在的目录可创建");

        fs::create_dir(&fresh).expect("mkdir");
        assert!(dir_issue(Lang::Zh, &fresh).is_none(), "空目录可作工作区");

        fs::write(fresh.join(".DS_Store"), "").expect("noise");
        assert!(dir_issue(Lang::Zh, &fresh).is_none(), "噪声文件按空处理");

        fs::write(fresh.join(MARKER_FILE), "schema = 1").expect("marker");
        fs::write(fresh.join("world"), "data").expect("content");
        assert!(
            dir_issue(Lang::Zh, &fresh).is_none(),
            "有 marker 走中断恢复"
        );

        assert!(dir_issue(Lang::Zh, &tmp.path().join("new/deep")).is_none());
    }

    #[test]
    fn dir_issue_rejects_files_and_foreign_dirs() {
        let tmp = tempdir().expect("tempdir");
        let file = tmp.path().join("f.txt");
        fs::write(&file, "x").expect("file");
        let issue = dir_issue(Lang::Zh, &file).expect("文件应不可用");
        assert!(issue.contains("文件"), "{issue}");

        let under_file = file.join("sub");
        let issue = dir_issue(Lang::Zh, &under_file).expect("文件之下应不可用");
        assert!(issue.contains("不是目录"), "{issue}");

        let foreign = tmp.path().join("foreign");
        fs::create_dir(&foreign).expect("mkdir");
        fs::write(foreign.join("data.txt"), "x").expect("content");
        let issue = dir_issue(Lang::Zh, &foreign).expect("非空目录应不可用");
        assert!(issue.contains("非空"), "{issue}");
    }

    #[test]
    fn validate_dir_input_maps_issue_to_validation() {
        let tmp = tempdir().expect("tempdir");
        let file = tmp.path().join("f.txt");
        fs::write(&file, "x").expect("file");
        assert!(matches!(
            validate_dir_input(Lang::Zh, file.to_str().expect("utf8")),
            Validation::Invalid(_)
        ));
        let fresh = tmp.path().join("fresh-ok");
        assert!(matches!(
            validate_dir_input(Lang::Zh, fresh.to_str().expect("utf8")),
            Validation::Valid
        ));
    }

    #[test]
    fn name_matches_requires_exact_trimmed_input() {
        assert!(matches!(
            name_matches(Lang::Zh, "ws-01", "ws-01"),
            Validation::Valid
        ));
        assert!(matches!(
            name_matches(Lang::Zh, "  ws-01  ", "ws-01"),
            Validation::Valid
        ));
        assert!(matches!(
            name_matches(Lang::Zh, "ws-02", "ws-01"),
            Validation::Invalid(_)
        ));
        assert!(matches!(
            name_matches(Lang::Zh, "", "ws-01"),
            Validation::Invalid(_)
        ));
    }

    fn owned(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    #[test]
    fn filter_and_canonical_match_case_insensitively() {
        let opts = owned(&["Survival-1", "creative"]);
        assert_eq!(filter_choices(&opts, "surv"), vec![&opts[0]]);
        assert_eq!(filter_choices(&opts, "  SURV "), vec![&opts[0]]);
        assert_eq!(filter_choices(&opts, ""), vec![&opts[0], &opts[1]]);
        assert!(filter_choices(&opts, "zzz").is_empty());

        assert_eq!(canonical_choice("SURVIVAL-1", &opts), Some(&opts[0]));
        assert_eq!(canonical_choice("surv", &opts), None);
        assert_eq!(canonical_choice("survival", &opts), None);
    }

    #[test]
    fn choice_validation_requires_full_name() {
        let opts = owned(&["a", "b"]);
        assert!(matches!(
            validate_choice(Lang::Zh, "a", &opts),
            Validation::Valid
        ));
        assert!(matches!(
            validate_choice(Lang::Zh, "A", &opts),
            Validation::Valid
        ));
        assert!(matches!(
            validate_choice(Lang::Zh, "", &opts),
            Validation::Invalid(_)
        ));
        assert!(matches!(
            validate_choice(Lang::Zh, "  ", &opts),
            Validation::Invalid(_)
        ));
        assert!(matches!(
            validate_choice(Lang::Zh, "ab", &opts),
            Validation::Invalid(_)
        ));
    }

    /// 空默认值 / 空帮助行不落到 inquire，避免渲染出 `()` / `[]`
    #[test]
    fn text_input_skips_empty_default_and_help() {
        let prompt = text_input("搜索整合包", "", "");
        assert!(prompt.default.is_none());
        assert!(prompt.help_message.is_none());

        let prompt = text_input("名称", "test1", "help");
        assert_eq!(prompt.default, Some("test1"));
        assert_eq!(prompt.help_message, Some("help"));
    }

    /// 空结果提示按语言渲染，Esc 说明由调用方按语义给出
    #[test]
    fn no_matches_message_localizes() {
        assert_eq!(
            err_no_matches(Lang::Zh, "返回上一步"),
            "没有匹配结果；按 Esc 返回上一步"
        );
        assert_eq!(
            err_no_matches(Lang::En, "goes back"),
            "no matches; Esc goes back"
        );
    }

    /// 补全语义：显式高亮 > 输入全名 > 单一匹配；非法输入不替换
    #[test]
    fn autocomplete_resolves_suggestions_to_completion() {
        let opts = owned(&["Survival-1", "creative"]);
        let mut ac = FilterComplete {
            choices: opts.clone(),
        };

        let suggestions = Autocomplete::get_suggestions(&mut ac, "surv").expect("suggestions");
        assert_eq!(suggestions, vec!["Survival-1".to_owned()]);

        // 单一匹配 → 自动补全
        let completion = Autocomplete::get_completion(&mut ac, "surv", None).expect("completion");
        assert_eq!(completion, Some("Survival-1".to_owned()));

        // 输入已是全名 → 归一采纳（大小写不敏感）
        let completion =
            Autocomplete::get_completion(&mut ac, "CREATIVE", None).expect("completion");
        assert_eq!(completion, Some("creative".to_owned()));

        // 高亮是合法选项 → 显式选择优先
        let completion = Autocomplete::get_completion(&mut ac, "", Some("creative".to_owned()))
            .expect("completion");
        assert_eq!(completion, Some("creative".to_owned()));

        // 高亮不合法 → 拒绝
        let completion =
            Autocomplete::get_completion(&mut ac, "", Some("evil".to_owned())).expect("completion");
        assert_eq!(completion, None);

        // 多匹配且无高亮 → 交由校验拒绝部分匹配
        let completion = Autocomplete::get_completion(&mut ac, "r", None).expect("completion");
        assert_eq!(completion, None);

        // 空输入无高亮 → 不替换
        let completion = Autocomplete::get_completion(&mut ac, "", None).expect("completion");
        assert_eq!(completion, None);
    }
}
