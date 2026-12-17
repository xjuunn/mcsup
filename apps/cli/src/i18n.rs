//! 结构化错误 → 面向用户的提示文本
//!
//! `domain` / `service` 的错误只携带判定与参数（`kind()`），文案在这里集中渲染。
//! 判定与语言无关，同一份 `kind()` 按 [`Lang`] 出不同文案。
//!
//! 语言由 [`crate::locale`] 解析（`--lang` > `MCSUP_LANG` > 平台 locale），
//! 显式传入而非全局状态：入口拿到的 `Lang` 一路往下传，测试可以直接断言两种语言。
//!
//! 各错误的 `Display` 仍是英文短句，只用于日志与调试，不是用户口径。

use crate::locale::Lang;
use mcsup::service::{
    BackupErrorKind, BusyOp, CheckKind, InstallJarErrorKind, LifecycleErrorKind,
    ServerRegistryErrorKind, SettingsErrorKind, WorkspaceErrorKind,
};
use std::time::Duration;

/// 二元短文案：没有参数要插时才用这个，避免为零散界面词各建一个函数
#[must_use]
pub(crate) const fn text(lang: Lang, zh: &'static str, en: &'static str) -> &'static str {
    match lang {
        Lang::Zh => zh,
        Lang::En => en,
    }
}

/// 静态双语文本：可放进 `const` / `static` 数据表（如键位、命令、页签说明）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BiText {
    zh: &'static str,
    en: &'static str,
}

impl BiText {
    /// 构造
    #[must_use]
    pub(crate) const fn new(zh: &'static str, en: &'static str) -> Self {
        Self { zh, en }
    }

    /// 按当前语言取文案
    #[must_use]
    pub(crate) const fn get(self, lang: Lang) -> &'static str {
        match lang {
            Lang::Zh => self.zh,
            Lang::En => self.en,
        }
    }
}

/// 构造 [`BiText`] 的简写，供数据表直接内联
#[must_use]
pub(crate) const fn bi(zh: &'static str, en: &'static str) -> BiText {
    BiText::new(zh, en)
}

/// 二元长文案：两侧已渲染好（含插值）时用这个
///
/// 参数用 `impl Into<String>`：`&'static str` 与 `format!` 都在同一处调用，
/// 调用点不必为纯字面量补 `.to_owned()`。
#[must_use]
pub(crate) fn pick(lang: Lang, zh: impl Into<String>, en: impl Into<String>) -> String {
    match lang {
        Lang::Zh => zh.into(),
        Lang::En => en.into(),
    }
}

/// 任务阶段文案（进度回显 / TUI 角落看板）
#[must_use]
pub(crate) fn task_stage(stage: mcsup::port::TaskStage, lang: Lang) -> &'static str {
    use mcsup::port::TaskStage as S;
    match lang {
        Lang::Zh => stage.message(),
        Lang::En => match stage {
            S::Probing => "probing sources…",
            S::Listing => "listing versions…",
            S::Resolving => "resolving download URL…",
            S::Downloading => "downloading…",
            S::DownloadingInstaller => "downloading installer…",
            S::Installing => "running installer…",
            S::Extracting => "extracting and registering…",
            S::Finalizing => "registering server core…",
            S::Scanning => "scanning files…",
            S::Writing => "writing data…",
            S::Verifying => "verifying data…",
            S::Restoring => "restoring snapshot…",
            S::Applying => "applying modpack…",
            _ => "working…",
        },
    }
}

/// 平台配置键的一行说明
#[must_use]
pub(crate) fn config_key_desc(key: mcsup::service::ConfigKey, lang: Lang) -> String {
    use mcsup::service::ConfigKey as K;
    match lang {
        Lang::Zh => key.describe().to_owned(),
        Lang::En => match key {
            K::DataDir => "platform data directory (workspaces / java / db live here)".to_owned(),
            K::DownloadConcurrency => {
                "parallel download concurrency (default 24, range 1-64)".to_owned()
            }
            K::DownloadSources => {
                "comma-separated mod mirror prefixes (official source only by default)".to_owned()
            }
            K::DownloadInflight => {
                "maximum in-flight download connections (default 256, range 1-512)".to_owned()
            }
            _ => key.describe().to_owned(),
        },
    }
}

/// 整合包 overrides 解压超过体积上限的提示
///
/// 单文件超限与总量超限要分开说：前者是「某个大文件不该进服务端」，后者是
/// 「整包配置 / 资源包太大」，处置方向不同。`saves/` 已由解压器跳过，因此
/// 总量超限的提示里不再建议删存档。
#[must_use]
pub(crate) fn modpack_extract_limit(
    kind: mcsup::port::modpack::ExtractLimitKind,
    file: &str,
    file_size: u64,
    written: u64,
    limit: u64,
    lang: Lang,
) -> String {
    use mcsup::port::modpack::ExtractLimitKind as K;

    fn mb(bytes: u64) -> String {
        // 整数运算换算，避免 `u64 as f64` 的精度损失（clippy 默认拒绝）
        // 与 `output::human_bytes` 同口径：10 进制（`1 MB = 1000² B`）
        const MB: u64 = 1_000 * 1_000;
        let whole = bytes / MB;
        let tenths = (bytes % MB) * 10 / MB;
        format!("{whole}.{tenths} MB")
    }

    let (scope_zh, scope_en) = match kind {
        K::File => ("单个文件", "a single file"),
        K::Total => ("全部 overrides 合计", "the total overrides"),
    };
    let (advice_zh, advice_en) = match kind {
        K::File => (
            "它不是整合包的 mod 本体；确认是否必要，或换用不含该文件的整合包版本",
            "it is not a mod; confirm it is needed or use a pack version without it",
        ),
        K::Total => (
            "saves/ 存档已自动跳过；若仍超限，请换用体积更小的整合包版本",
            "saves/ is skipped automatically; use a smaller pack version if this persists",
        ),
    };

    pick(
        lang,
        format!(
            "整合包解压失败：{scope_zh}超过 {} 上限（{file} 为 {}，累计已写 {}）。{advice_zh}",
            mb(limit),
            mb(file_size),
            mb(written),
        ),
        format!(
            "modpack extraction failed: {scope_en} exceeds the {} limit \
             ({file} is {}, {} written). {advice_en}",
            mb(limit),
            mb(file_size),
            mb(written),
        ),
    )
}

/// 平台自检发现的问题描述（`doctor`）
#[must_use]
pub(crate) fn platform_check(check: &mcsup::service::PlatformCheck, lang: Lang) -> String {
    use mcsup::service::PlatformCheck as C;
    match (lang, check) {
        (Lang::Zh, C::DataDirMissing { .. }) => "平台数据目录尚未创建".to_owned(),
        (Lang::En, C::DataDirMissing { .. }) => {
            "the platform data directory does not exist yet".to_owned()
        }
        (Lang::Zh, C::DataDirNotWritable { reason, .. }) => {
            format!("平台数据目录不可写（{reason}）")
        }
        (Lang::En, C::DataDirNotWritable { reason, .. }) => {
            format!("the platform data directory is not writable ({reason})")
        }
        (Lang::Zh, C::ConfigInvalid { .. }) => "配置文件无法解析".to_owned(),
        (Lang::En, C::ConfigInvalid { .. }) => "the config file cannot be parsed".to_owned(),
        (Lang::Zh, C::NoJava) => "没有可用的 Java 运行时".to_owned(),
        (Lang::En, C::NoJava) => "no usable Java runtime".to_owned(),
        (Lang::Zh, C::NoJavaScanned) => "已扫描过本机但未发现 Java".to_owned(),
        (Lang::En, C::NoJavaScanned) => "the host was scanned but no Java was found".to_owned(),
        (Lang::Zh, C::JavaMissing { .. }) => "登记的 Java 运行时已不在磁盘上".to_owned(),
        (Lang::En, C::JavaMissing { .. }) => {
            "a registered Java runtime is missing from disk".to_owned()
        }
        (Lang::Zh, C::NoJarSource) => "没有可用的服务端下载源".to_owned(),
        (Lang::En, C::NoJarSource) => "no usable server jar source".to_owned(),
        // `PlatformCheck` 是 `#[non_exhaustive]`：新增项回落类型名，至少不 panic
        (_, other) => other.as_str().to_owned(),
    }
}

/// 平台自检问题的定位信息（`doctor` 人类输出第二行）
#[must_use]
pub(crate) fn platform_location(check: &mcsup::service::PlatformCheck, lang: Lang) -> String {
    use mcsup::service::PlatformCheck as C;
    match check {
        C::DataDirMissing { path } | C::DataDirNotWritable { path, .. } => {
            path.display().to_string()
        }
        C::ConfigInvalid { path, .. } => path.display().to_string(),
        C::NoJava => match lang {
            Lang::Zh => "运行 `mcsup java install` 或安装系统 Java".to_owned(),
            Lang::En => "run `mcsup java install`, or install a system Java".to_owned(),
        },
        C::NoJavaScanned => "`mcsup java scan`".to_owned(),
        C::JavaMissing { path, version } => format!("{version} → {}", path.display()),
        C::NoJarSource => match lang {
            Lang::Zh => "内置来源装配失败".to_owned(),
            Lang::En => "the built-in sources failed to assemble".to_owned(),
        },
        other => other.as_str().to_owned(),
    }
}

/// 平台自检问题的修复建议（`doctor`）
#[must_use]
pub(crate) fn platform_fix(check: &mcsup::service::PlatformCheck, lang: Lang) -> String {
    use mcsup::service::PlatformCheck as C;
    match (lang, check) {
        (Lang::Zh, C::DataDirMissing { .. }) => {
            "首次运行任一命令时会自动创建；也可先建好目录".to_owned()
        }
        (Lang::En, C::DataDirMissing { .. }) => {
            "any command creates it on first run; you can also create it now".to_owned()
        }
        (Lang::Zh, C::DataDirNotWritable { path, .. }) => format!(
            "检查 {} 的权限，或 `mcsup config set data-dir <可写目录>`",
            path.display()
        ),
        (Lang::En, C::DataDirNotWritable { path, .. }) => format!(
            "check the permissions of {}, or `mcsup config set data-dir <writable dir>`",
            path.display()
        ),
        (Lang::Zh, C::ConfigInvalid { path, .. }) => {
            format!(
                "`mcsup config edit` 修正 {}，或删除后回到缺省",
                path.display()
            )
        }
        (Lang::En, C::ConfigInvalid { path, .. }) => format!(
            "`mcsup config edit` to fix {}, or delete it to fall back to defaults",
            path.display()
        ),
        (Lang::Zh, C::NoJava | C::NoJavaScanned) => {
            "`mcsup java install 21` 下载一个 JVM".to_owned()
        }
        (Lang::En, C::NoJava | C::NoJavaScanned) => {
            "`mcsup java install 21` to download a JVM".to_owned()
        }
        (Lang::Zh, C::JavaMissing { .. }) => {
            "`mcsup java scan` 重新登记，或 `mcsup java uninstall --dir <路径>` 清理".to_owned()
        }
        (Lang::En, C::JavaMissing { .. }) => {
            "`mcsup java scan` to re-register, or `mcsup java uninstall --dir <path>` to clean up"
                .to_owned()
        }
        (Lang::Zh, C::NoJarSource) => "重新安装 mcsup（内置来源装配失败）".to_owned(),
        (Lang::En, C::NoJarSource) => {
            "reinstall mcsup (the built-in sources failed to assemble)".to_owned()
        }
        (_, other) => other.as_str().to_owned(),
    }
}

/// 生命周期错误提示
#[must_use]
pub(crate) fn lifecycle(kind: &LifecycleErrorKind<'_>, lang: Lang) -> String {
    if !lang.is_zh() {
        return lifecycle_en(kind);
    }
    match kind {
        LifecycleErrorKind::NoJar { name } => {
            format!("服务器 {name} 未安装核心，可执行 mcsup server install {name}")
        }
        LifecycleErrorKind::EulaRequired => {
            "EULA 未同意（需 eula=true），可加 --accept-eula 重试".to_owned()
        }
        LifecycleErrorKind::NoJava => {
            "未发现可用 Java 运行时，可执行 mcsup java install 安装".to_owned()
        }
        LifecycleErrorKind::UnknownJavaMajor { name, major } => format!(
            "服务器 {name} 绑定的 Java 大版本 {major} 无已注册运行时，可执行 mcsup java install {major} 安装"
        ),
        LifecycleErrorKind::AlreadyRunning => "服务器已在运行".to_owned(),
        LifecycleErrorKind::NotRunning => "服务器未在运行".to_owned(),
        LifecycleErrorKind::Busy { name, op } => match op {
            BusyOp::Remove | BusyOp::InstallJar => format!(
                "服务器 {name} 正在运行（{}），请先 mcsup server stop {name}",
                busy_op(*op, lang)
            ),
            BusyOp::WorkspaceRemove => {
                format!("工作区内有服务器在运行（{name}），请先 mcsup server stop {name}")
            }
            _ => format!("服务器 {name} 正在运行，请先 mcsup server stop {name}"),
        },
        LifecycleErrorKind::StopTimedOut { waited } => format!(
            "停机超时（已等待 {}），可加 --force 强杀",
            fmt_duration(*waited)
        ),
        LifecycleErrorKind::ModsBlocked { name, issues } => {
            let mut text = format!(
                "启动中止：服务器 {name} 的 mods 目录存在会导致加载器解析失败的问题，可执行 mcsup server mod fix {name} 自动修复，或逐条处置后重试（--skip-mod-check 可跳过检查）"
            );
            for issue in *issues {
                text.push_str("\n  ↳ ");
                text.push_str(issue);
            }
            text
        }
        // non_exhaustive：新增判定在补文案前沿用英文措辞，不漏掉提示
        _ => lifecycle_en(kind),
    }
}

fn lifecycle_en(kind: &LifecycleErrorKind<'_>) -> String {
    match kind {
        LifecycleErrorKind::NoJar { name } => {
            format!("server {name} has no core jar; run `mcsup server install {name}`")
        }
        LifecycleErrorKind::EulaRequired => {
            "the Mojang EULA is not accepted; retry with --accept-eula".to_owned()
        }
        LifecycleErrorKind::NoJava => {
            "no usable Java runtime found; run `mcsup java install`".to_owned()
        }
        LifecycleErrorKind::UnknownJavaMajor { name, major } => format!(
            "server {name} is pinned to Java {major}, which is not registered; run `mcsup java install {major}`"
        ),
        LifecycleErrorKind::AlreadyRunning => "the server is already running".to_owned(),
        LifecycleErrorKind::NotRunning => "the server is not running".to_owned(),
        LifecycleErrorKind::Busy { name, op } => match op {
            BusyOp::WorkspaceRemove => format!(
                "a server in this workspace is still running ({name}); run `mcsup server stop {name}` first"
            ),
            other => format!(
                "server {name} is running; refusing to {} — run `mcsup server stop {name}` first",
                busy_op_en(*other)
            ),
        },
        LifecycleErrorKind::StopTimedOut { waited } => format!(
            "stop timed out after {}; add --force to kill it",
            fmt_duration(*waited)
        ),
        LifecycleErrorKind::ModsBlocked { name, issues } => {
            let mut text = format!(
                "start aborted: the mods directory of server {name} has entries that will fail loader resolution; run `mcsup server mod fix {name}` to auto-fix, or resolve each item below (--skip-mod-check bypasses the check)"
            );
            for issue in *issues {
                text.push_str("\n  ↳ ");
                text.push_str(issue);
            }
            text
        }
        _ => "operation failed".to_owned(),
    }
}

/// 运行中被拒绝的操作
#[must_use]
pub(crate) fn busy_op(op: BusyOp, lang: Lang) -> &'static str {
    if !lang.is_zh() {
        return busy_op_en(op);
    }
    match op {
        BusyOp::Remove => "删除",
        BusyOp::InstallJar => "更换核心",
        BusyOp::WorkspaceRemove => "注销工作区",
        _ => "该操作",
    }
}

fn busy_op_en(op: BusyOp) -> &'static str {
    match op {
        BusyOp::Remove => "remove it",
        BusyOp::InstallJar => "replace its core",
        BusyOp::WorkspaceRemove => "remove the workspace",
        _ => "proceed",
    }
}

/// 核心安装错误提示
#[must_use]
pub(crate) fn install_jar(kind: &InstallJarErrorKind<'_>, lang: Lang) -> String {
    match kind {
        InstallJarErrorKind::Inspect => match lang {
            Lang::Zh => "无法检查世界或目标核心的兼容性".to_owned(),
            Lang::En => "failed to inspect the world or the target core".to_owned(),
        },
        InstallJarErrorKind::Downgrade {
            world,
            target,
            world_version,
            target_version,
        } => match lang {
            Lang::Zh => format!(
                "世界由 {world_version}（DataVersion {world}）创建，目标版本 {target_version}（DataVersion {target}）更低；Minecraft 不支持降级世界。请改用 {world_version} 或更高版本，或备份并移走世界目录后重试"
            ),
            Lang::En => format!(
                "the world was created by {world_version} (DataVersion {world}), which is newer than the target {target_version} (DataVersion {target}); Minecraft cannot downgrade a world. Use {world_version} or newer, or back up and move the world directory away before retrying"
            ),
        },
        // non_exhaustive：新增判定在补文案前沿用英文措辞
        _ => "failed to install the core".to_owned(),
    }
}

/// `server.properties` 写入错误提示
///
/// 键非法时要说清「为什么」：Java `Properties` 里这些字符是语法，写下去服务端
/// 读到的键与我们写的不同，只报「非法」用户无从改起。
#[must_use]
pub(crate) fn property_set(
    err: &mcsup::domain::server::error::PropertySetError,
    lang: Lang,
) -> String {
    use mcsup::domain::server::error::PropertySetError as Props;
    match err {
        Props::Key(invalid) => match lang {
            Lang::Zh => format!(
                "属性键非法: {:?}\n键不能含 = : # ! \\ 或空格、制表符（Java properties 里这些是分隔符 / 注释前缀 / 转义符）",
                invalid.raw
            ),
            Lang::En => format!(
                "invalid property key: {:?}\nkeys must not contain = : # ! \\ or whitespace (they are separators, comment prefixes or escapes in Java properties)",
                invalid.raw
            ),
        },
        Props::Value(invalid) => match lang {
            Lang::Zh => format!("属性 {} 的值不能含换行: {:?}", invalid.key, invalid.value),
            Lang::En => format!(
                "the value of {} must not contain a newline: {:?}",
                invalid.key, invalid.value
            ),
        },
        // non_exhaustive：新增判定在补文案前沿用英文措辞
        _ => match lang {
            Lang::Zh => "属性写入失败".to_owned(),
            Lang::En => "failed to write the property".to_owned(),
        },
    }
}

/// `server set` 的值非法提示
#[must_use]
pub(crate) fn setting_invalid(
    invalid: &mcsup::domain::server::settings::InvalidSettingValue,
    lang: Lang,
) -> String {
    let hint = match lang {
        Lang::Zh => {
            "ram 取 MiB 整数（如 2048），java-version 取大版本号（如 21），autostart 取 true / false，backup-scope 取逗号分隔的顶层项"
        }
        Lang::En => {
            "ram takes MiB as an integer (e.g. 2048), java-version a major number (e.g. 21), autostart true / false, backup-scope comma-separated top-level entries"
        }
    };
    match lang {
        Lang::Zh => format!("{} 的值非法：{}\n{hint}", invalid.key, invalid.raw),
        Lang::En => format!("invalid value for {}: {}\n{hint}", invalid.key, invalid.raw),
    }
}

/// 服务属性错误提示
#[must_use]
pub(crate) fn settings(kind: &SettingsErrorKind<'_>, lang: Lang) -> String {
    match kind {
        SettingsErrorKind::UnknownJavaMajor { major, .. } => match lang {
            Lang::Zh => {
                format!("未注册的大版本 Java {major}，可执行 mcsup java install {major} 安装")
            }
            Lang::En => format!("Java {major} is not registered; run `mcsup java install {major}`"),
        },
        SettingsErrorKind::InvalidValue { key, raw } => {
            // 键已经是对的，只需说明该键要什么格式：重复列一遍「可用键」
            // 会让用户以为键填错了
            let hint = match lang {
                Lang::Zh => {
                    "ram 取 MiB 整数（如 2048），java-version 取大版本号（如 21），autostart 取 true / false，backup-scope 取逗号分隔的顶层项"
                }
                Lang::En => {
                    "ram takes MiB as an integer (e.g. 2048), java-version a major number (e.g. 21), autostart true / false, backup-scope comma-separated top-level entries"
                }
            };
            match lang {
                Lang::Zh => format!("{key} 的值非法：{raw}\n{hint}"),
                Lang::En => format!("invalid value for {key}: {raw}\n{hint}"),
            }
        }
        _ => "failed to update server settings".to_owned(),
    }
}

/// 备份错误提示
#[must_use]
pub(crate) fn backup(kind: &BackupErrorKind<'_>, lang: Lang) -> String {
    match kind {
        BackupErrorKind::SnapshotNotFound { id } => pick(
            lang,
            format!("快照 {id} 不存在，可用 mcsup server backup ls <name> 查看"),
            format!("snapshot {id} does not exist; run `mcsup server backup ls <name>`"),
        ),
        BackupErrorKind::NotRestorable { id, status } => pick(
            lang,
            format!("快照 {id} 不可恢复（状态: {status}），只能从完整快照恢复"),
            format!("snapshot {id} is not restorable (status: {status})"),
        ),
        BackupErrorKind::RestoreWhileRunning { name } => pick(
            lang,
            format!("服务器 {name} 正在运行，原地恢复前需先 mcsup server stop {name}"),
            format!(
                "server {name} is running; run `mcsup server stop {name}` before restoring in place"
            ),
        ),
        BackupErrorKind::TargetExists { name } => pick(
            lang,
            format!("目标服务器 {name} 已存在，请换一个 --to 名称"),
            format!("target server {name} already exists; choose another --to name"),
        ),
        BackupErrorKind::EmptyScope => pick(
            lang,
            "备份范围内没有任何文件，无可备份内容".to_owned(),
            "nothing to back up in the configured scope".to_owned(),
        ),
        BackupErrorKind::VerifyFailed { id, broken } => pick(
            lang,
            format!("快照 {id} 校验失败：{} 个对象损坏或缺失", broken.len()),
            format!(
                "snapshot {id} is broken: {} corrupt or missing object(s)",
                broken.len()
            ),
        ),
        BackupErrorKind::InvalidLabel { raw } => pick(
            lang,
            format!("快照标签非法: {raw}（不能包含控制字符或换行，长度有上限）"),
            format!("invalid snapshot label: {raw}"),
        ),
        BackupErrorKind::ConflictingRetention => pick(
            lang,
            "--keep 与 --older-than 只能二选一".to_owned(),
            "--keep and --older-than are mutually exclusive".to_owned(),
        ),
        BackupErrorKind::IncrementalWithoutParent => pick(
            lang,
            "没有可用的完整备份作为基线，无法创建增量备份；请先创建全量备份或使用 --kind full".to_owned(),
            "incremental backup needs a complete parent snapshot; create a full backup first or use --kind full".to_owned(),
        ),
        BackupErrorKind::ConflictingBackupKind => pick(
            lang,
            "--no-reuse 与 --kind incremental 冲突；全量请用 --kind full 或去掉 --kind".to_owned(),
            "--no-reuse conflicts with --kind incremental; use --kind full or omit --kind".to_owned(),
        ),
        _ => "backup operation failed".to_owned(),
    }
}

/// doctor 发现的问题描述
#[must_use]
pub(crate) fn check(kind: &CheckKind, lang: Lang) -> String {
    if !lang.is_zh() {
        return check_en(kind);
    }
    match kind {
        CheckKind::NoCurrentWorkspace => "没有任何当前工作区".to_owned(),
        CheckKind::WorkspaceDirMissing { .. } => "工作目录在磁盘上不存在".to_owned(),
        CheckKind::WorkspaceMarkerMissing { .. } => {
            "工作目录缺少 workspace.toml，身份无法确认".to_owned()
        }
        CheckKind::WorkspaceMarkerMismatch { .. } => {
            "workspace.toml 的身份与注册记录不一致".to_owned()
        }
        CheckKind::ServersDirUnreadable { reason, .. } => {
            format!("servers/ 无法列举（{reason}），该工作区的服务器盘点不可信")
        }
        CheckKind::DanglingLink { .. } => "符号链接指向的目标不存在".to_owned(),
        CheckKind::OnDiskNotRegistered { .. } => "磁盘上有未登记的服务器目录".to_owned(),
        CheckKind::RegisteredButMissing { .. } => "服务器已登记但磁盘上找不到".to_owned(),
        CheckKind::RelDirNotDirectChild { .. } => {
            "服务器记录的目录不是 servers/ 的直接子目录".to_owned()
        }
        CheckKind::OrphanServerRecord { .. } => "服务器记录指向的工作区已不存在".to_owned(),
        _ => check_en(kind),
    }
}

fn check_en(kind: &CheckKind) -> String {
    match kind {
        CheckKind::NoCurrentWorkspace => "no current workspace".to_owned(),
        CheckKind::WorkspaceDirMissing { .. } => "the workspace directory is missing".to_owned(),
        CheckKind::WorkspaceMarkerMissing { .. } => {
            "the workspace directory has no workspace.toml, so its identity is unknown".to_owned()
        }
        CheckKind::WorkspaceMarkerMismatch { .. } => {
            "workspace.toml does not match the registry record".to_owned()
        }
        CheckKind::ServersDirUnreadable { reason, .. } => format!(
            "servers/ cannot be listed ({reason}); the server inventory of this workspace is unreliable"
        ),
        CheckKind::DanglingLink { .. } => "a symlink points to a missing target".to_owned(),
        CheckKind::OnDiskNotRegistered { .. } => {
            "a server directory on disk is not registered".to_owned()
        }
        CheckKind::RegisteredButMissing { .. } => {
            "a registered server cannot be found on disk".to_owned()
        }
        CheckKind::RelDirNotDirectChild { .. } => {
            "a server record points outside the direct children of servers/".to_owned()
        }
        CheckKind::OrphanServerRecord { .. } => {
            "a server record points to a workspace that no longer exists".to_owned()
        }
        _ => "unknown finding".to_owned(),
    }
}

/// doctor 发现问题的定位行
#[must_use]
pub(crate) fn check_location(kind: &CheckKind, lang: Lang) -> String {
    if matches!(kind, CheckKind::NoCurrentWorkspace) {
        return match lang {
            Lang::Zh => "运行 mcsup workspace use <name> 指定当前工作区".to_owned(),
            Lang::En => "run `mcsup workspace use <name>` to pick a workspace".to_owned(),
        };
    }
    kind.locate()
}

/// doctor 发现问题的修复建议：只给动作，doctor 本身不写任何东西
#[must_use]
pub(crate) fn check_fix(kind: &CheckKind, lang: Lang) -> String {
    if !lang.is_zh() {
        return check_fix_en(kind);
    }
    match kind {
        CheckKind::NoCurrentWorkspace => "`mcsup workspace use <name>`".to_owned(),
        CheckKind::WorkspaceDirMissing { .. } => {
            "把目录移回原位，或 `mcsup workspace remove <name>` 注销".to_owned()
        }
        CheckKind::WorkspaceMarkerMissing { path } => format!(
            "确认目录归属后重建 workspace.toml（id 需与记录一致），或注销后重新 `workspace init {}`",
            path.display()
        ),
        CheckKind::WorkspaceMarkerMismatch { .. } => {
            "该目录已不是这条记录的工作区：确认后注销记录，或恢复原 marker".to_owned()
        }
        CheckKind::ServersDirUnreadable { .. } => "检查目录权限".to_owned(),
        CheckKind::DanglingLink { path } => format!(
            "`mcsup server remove <name>` 移除链接，或恢复目标后重试（链接：{}）",
            path.display()
        ),
        CheckKind::OnDiskNotRegistered { path } => format!(
            "`mcsup server link {}` 重新登记，或删除该目录",
            path.display()
        ),
        CheckKind::RegisteredButMissing { name, .. } => {
            format!("`mcsup server remove {name}`，或把目录恢复到原位")
        }
        CheckKind::RelDirNotDirectChild { name, .. } => {
            format!("`mcsup server remove {name}` 后重新 `server link`")
        }
        CheckKind::OrphanServerRecord { name, .. } => {
            format!("`mcsup server remove {name}` 清理孤儿记录")
        }
        _ => check_fix_en(kind),
    }
}

fn check_fix_en(kind: &CheckKind) -> String {
    match kind {
        CheckKind::NoCurrentWorkspace => "`mcsup workspace use <name>`".to_owned(),
        CheckKind::WorkspaceDirMissing { .. } => {
            "move the directory back, or unregister it with `mcsup workspace remove <name>`".to_owned()
        }
        CheckKind::WorkspaceMarkerMissing { path } => format!(
            "rebuild workspace.toml once the ownership is confirmed (id must match the record), or unregister and run `workspace init {}` again",
            path.display()
        ),
        CheckKind::WorkspaceMarkerMismatch { .. } => {
            "this directory is no longer the workspace of this record: unregister the record, or restore the original marker".to_owned()
        }
        CheckKind::ServersDirUnreadable { .. } => "check directory permissions".to_owned(),
        CheckKind::DanglingLink { path } => format!(
            "run `mcsup server remove <name>` to drop the link, or restore the target and retry (link: {})",
            path.display()
        ),
        CheckKind::OnDiskNotRegistered { path } => format!(
            "run `mcsup server link {}` to register it again, or delete the directory",
            path.display()
        ),
        CheckKind::RegisteredButMissing { name, .. } => {
            format!("run `mcsup server remove {name}`, or restore the directory to its original place")
        }
        CheckKind::RelDirNotDirectChild { name, .. } => {
            format!("run `mcsup server remove {name}` and then `server link` again")
        }
        CheckKind::OrphanServerRecord { name, .. } => {
            format!("run `mcsup server remove {name}` to clear the orphan record")
        }
        _ => "inspect and fix the finding manually".to_owned(),
    }
}

/// 服务器注册表错误提示
#[must_use]
pub(crate) fn registry(kind: &ServerRegistryErrorKind<'_>, lang: Lang) -> String {
    match kind {
        ServerRegistryErrorKind::AlreadyExists { name } => match lang {
            Lang::Zh => format!("服务器 {name} 已存在"),
            Lang::En => format!("server {name} already exists"),
        },
        ServerRegistryErrorKind::NotFound { name } => match lang {
            Lang::Zh => format!("服务器 {name} 不存在"),
            Lang::En => format!("server {name} not found"),
        },
        ServerRegistryErrorKind::TargetInsideWorkspace { path } => match lang {
            Lang::Zh => format!(
                "目标位于某个工作区的 servers/ 内，不能链接：{}",
                path.display()
            ),
            Lang::En => format!(
                "the target is inside a workspace servers/ directory and cannot be linked: {}",
                path.display()
            ),
        },
        ServerRegistryErrorKind::WorkspaceMismatch { owner, selected } => match lang {
            Lang::Zh => format!("该目录属于工作区 `{owner}`，但 --workspace 解析到 `{selected}`"),
            Lang::En => format!(
                "the target belongs to workspace `{owner}`, but --workspace resolved to `{selected}`"
            ),
        },
        _ => "server registry operation failed".to_owned(),
    }
}

/// 工作区错误提示
#[must_use]
/// 传输层失败的可读文案
///
/// 只翻译**能给出处置建议**的那几类；其余返回 `None`，由调用方沿用库侧的
/// 英文 `Display`（含底层 IO 原因，比一句笼统的「连接失败」有用）。
///
/// `Protocol` 里混着两种完全不同的情况：握手阶段被对端关掉（环境问题：端口
/// 映射指错、代理拦截、对端不是 mcsup-agent），以及帧内容不合协议（版本不
/// 匹配）。前者给排查方向，后者只说「对端没按协议说话」——把两者都翻成
/// 「连接失败」就等于什么都没说。
pub(crate) fn transport(err: &mcsup::transport::TransportError, lang: Lang) -> Option<String> {
    use mcsup::transport::TransportError as T;
    match err {
        T::Unauthorized(_) => Some(match lang {
            Lang::Zh => "未授权：凭证已失效或权限不足，请重新配对".to_owned(),
            Lang::En => "unauthorized: the credential is no longer valid, pair again".to_owned(),
        }),
        T::FingerprintMismatch { expected, actual } => Some(match lang {
            Lang::Zh => format!(
                "证书指纹不匹配：本地记录 {expected}，对端出示 {actual}。\
                 对端重装过或有人中途拦截，确认后重新配对"
            ),
            Lang::En => format!(
                "certificate fingerprint mismatch: expected {expected}, got {actual}; \
                 the peer was reinstalled or something is intercepting the connection"
            ),
        }),
        T::Protocol(message) if message.contains("TLS handshake") => Some(match lang {
            Lang::Zh => "TLS 握手未完成：端口能连上，但对端没有回应 TLS。\
                 请确认端口映射指向的确实是 mcsup-agent 的监听端口，\
                 并检查本机是否有代理 / TUN 接管了这条连接"
                .to_owned(),
            Lang::En => "the TLS handshake did not complete: the port accepts TCP but \
                 nothing answered TLS; check that the mapped port really points at \
                 mcsup-agent and that no local proxy is intercepting the connection"
                .to_owned(),
        }),
        // 其余沿用库侧英文 Display：它带着底层 IO 原因，比笼统的
        // 「连接失败」更能定位问题
        //
        // `#[non_exhaustive]`：将来新增的变体同样沿用英文 Display
        _ => None,
    }
}

pub(crate) fn workspace(kind: &WorkspaceErrorKind<'_>, lang: Lang) -> String {
    match kind {
        WorkspaceErrorKind::NotEmpty { path } => match lang {
            Lang::Zh => format!("目录非空：{}", path.display()),
            Lang::En => format!("directory is not empty: {}", path.display()),
        },
        WorkspaceErrorKind::NotAWorkspace { path } => match lang {
            Lang::Zh => format!("不是工作区（缺少 workspace.toml）：{}", path.display()),
            Lang::En => format!(
                "not a workspace (missing workspace.toml): {}",
                path.display()
            ),
        },
        WorkspaceErrorKind::AlreadyExists { name } => match lang {
            Lang::Zh => format!("已存在：{name}"),
            Lang::En => format!("already exists: {name}"),
        },
        WorkspaceErrorKind::NotFound { name } => match lang {
            Lang::Zh => format!("工作区不存在：{name}"),
            Lang::En => format!("workspace not found: {name}"),
        },
        WorkspaceErrorKind::Ambiguous {
            selector,
            candidates,
        } => match lang {
            Lang::Zh => format!(
                "工作区选择器 {selector:?} 匹配到多个候选：{}",
                candidates.join(", ")
            ),
            Lang::En => format!(
                "ambiguous workspace selector {selector:?}; candidates: {}",
                candidates.join(", ")
            ),
        },
        WorkspaceErrorKind::CwdInsideTarget { cwd, target } => match lang {
            Lang::Zh => format!(
                "当前工作目录在待删目录内（{} 位于 {}），先 cd 出去再重试",
                cwd.display(),
                target.display()
            ),
            Lang::En => format!(
                "current working directory {} is inside {}; move out of it first",
                cwd.display(),
                target.display()
            ),
        },
        WorkspaceErrorKind::NoCurrent => match lang {
            Lang::Zh => {
                "尚无当前工作区，先执行 mcsup workspace init 或 mcsup workspace use".to_owned()
            }
            Lang::En => {
                "no current workspace; run `mcsup workspace init` or `mcsup workspace use` first"
                    .to_owned()
            }
        },
        WorkspaceErrorKind::CurrentOriginUnavailable { origin } => match lang {
            Lang::Zh => format!(
                "当前工作区位于 {origin}，但该来源当前不可用；请检查远端连接或用 mcsup workspace use 切换"
            ),
            Lang::En => format!(
                "the current workspace is on {origin}, which is unavailable; check the remote or switch with `mcsup workspace use`"
            ),
        },
        _ => "workspace operation failed".to_owned(),
    }
}

/// 时长：`30s` / `1m30s`
fn fmt_duration(waited: Duration) -> String {
    let secs = waited.as_secs();
    if secs < 60 {
        format!("{secs}s")
    } else {
        format!("{}m{}s", secs / 60, secs % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mcsup::domain::java::JavaMajor;
    use mcsup::domain::server::world::DataVersion;
    use mcsup::service::{
        InstallJarError, LifecycleError, ServerRegistryError, SettingsError, WorkspaceError,
    };

    #[test]
    fn lifecycle_variants_render_chinese() {
        let no_jar = LifecycleError::NoJar {
            name: "alpha".to_owned(),
        };
        assert_eq!(
            lifecycle(&no_jar.kind().expect("kind"), Lang::Zh),
            "服务器 alpha 未安装核心，可执行 mcsup server install alpha"
        );
        assert_eq!(
            lifecycle(
                &LifecycleError::EulaRequired.kind().expect("kind"),
                Lang::Zh
            ),
            "EULA 未同意（需 eula=true），可加 --accept-eula 重试"
        );
        assert_eq!(
            lifecycle(
                &LifecycleError::AlreadyRunning.kind().expect("kind"),
                Lang::Zh
            ),
            "服务器已在运行"
        );
        let timeout = LifecycleError::StopTimedOut {
            waited: Duration::from_secs(90),
        };
        assert_eq!(
            lifecycle(&timeout.kind().expect("kind"), Lang::Zh),
            "停机超时（已等待 1m30s），可加 --force 强杀"
        );
    }

    /// 同一份判定在英文下必须给出英文，且不残留中文
    #[test]
    fn lifecycle_variants_render_english() {
        let no_jar = LifecycleError::NoJar {
            name: "alpha".to_owned(),
        };
        let text = lifecycle(&no_jar.kind().expect("kind"), Lang::En);
        assert!(text.contains("alpha"), "{text}");
        assert!(text.contains("no core jar"), "{text}");
        assert!(!text.contains("服务器"), "{text}");

        let busy = LifecycleError::Busy {
            name: "alpha".to_owned(),
            op: BusyOp::Remove,
        };
        let text = lifecycle(&busy.kind().expect("kind"), Lang::En);
        assert!(text.contains("is running"), "{text}");
        assert!(text.contains("remove it"), "{text}");
        assert!(!text.contains("正在运行"), "{text}");
    }

    /// 运行中被拒：删除 / 换核心按操作名，工作区级拦截点名区内第一台活着的服务器
    #[test]
    fn busy_renders_per_operation() {
        let remove = LifecycleError::Busy {
            name: "alpha".to_owned(),
            op: BusyOp::Remove,
        };
        assert_eq!(
            lifecycle(&remove.kind().expect("kind"), Lang::Zh),
            "服务器 alpha 正在运行（删除），请先 mcsup server stop alpha"
        );
        let install = LifecycleError::Busy {
            name: "alpha".to_owned(),
            op: BusyOp::InstallJar,
        };
        assert_eq!(
            lifecycle(&install.kind().expect("kind"), Lang::Zh),
            "服务器 alpha 正在运行（更换核心），请先 mcsup server stop alpha"
        );
        let ws = LifecycleError::Busy {
            name: "alpha".to_owned(),
            op: BusyOp::WorkspaceRemove,
        };
        assert_eq!(
            lifecycle(&ws.kind().expect("kind"), Lang::Zh),
            "工作区内有服务器在运行（alpha），请先 mcsup server stop alpha"
        );
    }

    fn downgrade() -> InstallJarError {
        InstallJarError::Downgrade {
            world: DataVersion::new(4786),
            target: DataVersion::new(4554),
            world_version: "26.1".to_owned(),
            target_version: "1.21.9".to_owned(),
        }
    }

    #[test]
    fn install_jar_downgrade_renders_both_languages() {
        let err = downgrade();
        let zh = install_jar(&err.kind().expect("kind"), Lang::Zh);
        assert!(zh.contains("世界由 26.1"), "{zh}");
        assert!(zh.contains("Minecraft 不支持降级世界"), "{zh}");

        let en = install_jar(&err.kind().expect("kind"), Lang::En);
        assert!(en.contains("cannot downgrade a world"), "{en}");
        assert!(!en.contains("世界"), "{en}");

        assert_eq!(
            install_jar(&InstallJarErrorKind::Inspect, Lang::Zh),
            "无法检查世界或目标核心的兼容性"
        );
        assert_eq!(
            install_jar(&InstallJarErrorKind::Inspect, Lang::En),
            "failed to inspect the world or the target core"
        );
    }

    #[test]
    fn settings_unknown_major_renders_both_languages() {
        let err = SettingsError::UnknownJavaMajor {
            name: "alpha".to_owned(),
            major: JavaMajor::parse(17).expect("17"),
        };
        assert_eq!(
            settings(&err.kind().expect("kind"), Lang::Zh),
            "未注册的大版本 Java 17，可执行 mcsup java install 17 安装"
        );
        assert_eq!(
            settings(&err.kind().expect("kind"), Lang::En),
            "Java 17 is not registered; run `mcsup java install 17`"
        );
    }

    /// 握手失败的文案必须给出排查方向，而不是笼统的「连接失败」
    #[test]
    fn transport_handshake_message_points_at_the_environment() {
        let err = mcsup::transport::TransportError::Protocol(
            "TLS handshake with host:1 was closed by the peer".to_owned(),
        );
        let zh = transport(&err, Lang::Zh).expect("必须给出中文文案");
        assert!(zh.contains("TLS"), "{zh}");
        assert!(zh.contains("端口映射"), "{zh}");
        let en = transport(&err, Lang::En).expect("必须给出英文文案");
        assert!(en.contains("TLS"), "{en}");
    }

    /// 纯 IO 失败不翻译：底层原因（超时 / 拒绝连接）比笼统文案有用
    #[test]
    fn transport_io_failure_keeps_library_wording() {
        let err = mcsup::transport::TransportError::Io {
            context: "connect host:1".to_owned(),
            source: std::io::Error::new(std::io::ErrorKind::TimedOut, "timed out"),
        };
        assert!(transport(&err, Lang::Zh).is_none());
        assert!(transport(&err, Lang::En).is_none());
    }

    /// 未授权与指纹不匹配要分别给出各自的处置
    #[test]
    fn transport_auth_failures_are_distinguished() {
        let unauthorized = mcsup::transport::TransportError::Unauthorized("expired".to_owned());
        assert!(
            transport(&unauthorized, Lang::Zh)
                .unwrap()
                .contains("重新配对")
        );

        let mismatch = mcsup::transport::TransportError::FingerprintMismatch {
            expected: "sha256:aa".to_owned(),
            actual: "sha256:bb".to_owned(),
        };
        let zh = transport(&mismatch, Lang::Zh).unwrap();
        assert!(zh.contains("sha256:aa") && zh.contains("sha256:bb"), "{zh}");
    }

    #[test]
    fn registry_renders_both_languages() {
        let err = ServerRegistryError::NotFound("alpha".to_owned());
        assert_eq!(
            registry(&err.kind().expect("kind"), Lang::Zh),
            "服务器 alpha 不存在"
        );
        assert_eq!(
            registry(&err.kind().expect("kind"), Lang::En),
            "server alpha not found"
        );
    }

    #[test]
    fn workspace_renders_both_languages() {
        let err = WorkspaceError::NoCurrent;
        assert_eq!(
            workspace(&err.kind().expect("kind"), Lang::Zh),
            "尚无当前工作区，先执行 mcsup workspace init 或 mcsup workspace use"
        );
        assert_eq!(
            workspace(&err.kind().expect("kind"), Lang::En),
            "no current workspace; run `mcsup workspace init` or `mcsup workspace use` first"
        );
        let missing = WorkspaceError::NotFound("ws".to_owned());
        assert_eq!(
            workspace(&missing.kind().expect("kind"), Lang::Zh),
            "工作区不存在：ws"
        );
        // 包装变体不下钻：返回 None 让入口沿错误链继续找
        let wrapped = WorkspaceError::AlreadyExists("ws".to_owned());
        assert!(matches!(
            wrapped.kind(),
            Some(WorkspaceErrorKind::AlreadyExists { .. })
        ));
    }

    #[test]
    fn check_renders_both_languages() {
        let kind = CheckKind::NoCurrentWorkspace;
        assert_eq!(check(&kind, Lang::Zh), "没有任何当前工作区");
        assert_eq!(check(&kind, Lang::En), "no current workspace");
        assert_eq!(check_fix(&kind, Lang::Zh), "`mcsup workspace use <name>`");
        assert_eq!(
            check_location(&kind, Lang::En),
            "run `mcsup workspace use <name>` to pick a workspace"
        );
    }
}
