//! 数据源辅助函数：计划摘要、安装编排、状态采集等

use super::{
    Arc, ArtifactOrigin, AtomicU64, CancellationToken, ChoiceItem, ConsoleLine, Duration,
    FileCoreInspector, FixJava, InstallerContext, JavaMajor, JavaPackageType, Lang, Level,
    LogLevel, Mcsup, ModFixPlan, ModpackInstallOptions, Msg, Ordering, PathBuf, PluginRecord,
    PluginSource, PluginState, ProgressSink, RowItem, Sender, ServerInstaller, ServerJarSource,
    ServerSettingsService, ServerStatus, ServerVariant, SettingKey, SnapshotStatus, StatusKind,
    TaskObserver, TaskStage, UpdatePlan, VersionId, pick,
};
use mcsup::backend::remote::{RemoteMember, RemoteMembers};
use mcsup::port::Origin;
use mcsup::service::ModBlocker;

/// 建服目标位置：本地（可指定工作区）或已配对远端上的指定工作区
pub(super) enum CreateLocation {
    /// 本地工作区；`None` = 当前工作区
    Local { workspace: Option<String> },
    /// 远端成员与远端上的工作区名
    Remote {
        member: RemoteMember,
        workspace: String,
    },
}

/// 解析建服工作区选择器到实际执行位置
///
/// 选择器来自 TUI 工作区列表（`origin/name` 限定名）；未选择时走本地当前工作区。
pub(super) fn resolve_create_location(
    mc: &Mcsup,
    members: &RemoteMembers,
    selector: Option<&str>,
    lang: Lang,
) -> Result<CreateLocation, String> {
    let Some(selector) = selector else {
        return Ok(CreateLocation::Local { workspace: None });
    };
    let sourced = mc
        .workspaces
        .resolve_sourced(selector)
        .map_err(|err| err.to_string())?;
    let workspace = sourced.value.name.as_str().to_owned();
    match sourced.origin {
        Origin::Local => Ok(CreateLocation::Local {
            workspace: Some(workspace),
        }),
        Origin::Remote(name) => {
            let member = members.get(&name).cloned().ok_or_else(|| {
                pick(
                    lang,
                    format!("远端 {name} 未配对或不可用"),
                    format!("remote {name} is not paired or unavailable"),
                )
            })?;
            Ok(CreateLocation::Remote { member, workspace })
        }
    }
}

/// 在远端工作区登记服务器并安装核心（阻塞；由后台任务调用）
#[allow(clippy::too_many_arguments)]
pub(super) fn create_remote_and_install(
    member: &RemoteMember,
    workspace: &str,
    name: &str,
    version: &str,
    variant: &str,
    observer: &dyn TaskObserver,
    tx: &Sender<Msg>,
    lang: Lang,
) -> Result<String, String> {
    let meta = member
        .servers
        .create(Some(workspace), name, version, variant, None)
        .map_err(|err| err.to_string())?;
    let _ = tx.send(Msg::WorkspaceReload);
    match member
        .servers
        .install_with(meta.name.as_str(), version, observer)
    {
        Ok(updated) => Ok(pick(
            lang,
            format!(
                "已在远端 {} 创建服务器 {}（{} {}）",
                member.name, updated.name, updated.variant, updated.version
            ),
            format!(
                "created server {} on remote {} ({} {})",
                updated.name, member.name, updated.variant, updated.version
            ),
        )),
        Err(err) => Err(pick(
            lang,
            format!(
                "已在远端 {} 登记 {}，但核心安装失败：{err}（可重试 `server install`）",
                member.name, meta.name
            ),
            format!(
                "registered {} on remote {}, but core install failed: {err} (retry with `server install`)",
                meta.name, member.name
            ),
        )),
    }
}

/// 在远端工作区按整合包创建服务器（阻塞；由后台任务调用）
#[allow(clippy::too_many_arguments)]
pub(super) fn create_remote_modpack_and_install(
    member: &RemoteMember,
    workspace: &str,
    name: &str,
    source: &str,
    project: &str,
    version: &str,
    observer: &dyn TaskObserver,
    tx: &Sender<Msg>,
    lang: Lang,
) -> Result<String, String> {
    if source != "modrinth" {
        return Err(pick(
            lang,
            "远端整合包暂只支持 Modrinth",
            "remote modpacks currently only support Modrinth",
        ));
    }
    let result = member
        .servers
        .create_modpack(Some(workspace), name, project, Some(version), observer)
        .map_err(|err| err.to_string())?;
    let _ = tx.send(Msg::WorkspaceReload);
    Ok(pick(
        lang,
        format!(
            "已在远端 {} 创建整合包服务器 {}（{} 个文件）",
            member.name, result.meta.name, result.files
        ),
        format!(
            "created modpack server {} on remote {} ({} files)",
            result.meta.name, member.name, result.files
        ),
    ))
}

/// 插件安装来源：用户输入（GitHub 链接 / URL / 本地路径）→ 产物来源
pub(super) fn origin_from_input(raw: &str, lang: Lang) -> Result<ArtifactOrigin, String> {
    let parsed = PluginSource::parse_input(raw).map_err(|err| err.to_string())?;
    origin_from_parsed(parsed, true, lang)
}

/// 插件安装来源：记录里的来源文本 → 产物来源
pub(super) fn origin_from_record(raw: Option<&str>, lang: Lang) -> Result<ArtifactOrigin, String> {
    let raw = raw.ok_or_else(|| {
        pick(
            lang,
            "该插件没有记录安装来源，请重新安装",
            "this plugin has no recorded source; reinstall it",
        )
    })?;
    let parsed = PluginSource::parse_record(raw).map_err(|err| err.to_string())?;
    origin_from_parsed(parsed, false, lang)
}

/// 领域来源转端口来源；新输入的相对本地路径按当前目录补成绝对路径
pub(super) fn origin_from_parsed(
    parsed: PluginSource,
    absolutize: bool,
    lang: Lang,
) -> Result<ArtifactOrigin, String> {
    Ok(match parsed {
        PluginSource::Local(path) => {
            let path = PathBuf::from(path);
            let path = if absolutize && !path.is_absolute() {
                std::env::current_dir()
                    .map_err(|err| {
                        pick(
                            lang,
                            format!("无法确定当前工作目录：{err}"),
                            format!("cannot determine the current directory: {err}"),
                        )
                    })?
                    .join(path)
            } else {
                path
            };
            ArtifactOrigin::Local(path)
        }
        PluginSource::Url(url) => ArtifactOrigin::Url(url),
        PluginSource::Github { owner, repo, rev } => ArtifactOrigin::Github { owner, repo, rev },
    })
}

/// 安装 / 升级后仍需确认的能力（带展示说明）
pub(super) fn pending_capabilities(record: &PluginRecord, lang: Lang) -> Vec<ChoiceItem> {
    record
        .declared_capabilities()
        .into_iter()
        .filter(|cap| cap.risk().needs_approval() && !record.approved.contains(cap))
        .map(|cap| {
            let (zh, en) = crate::commands::plugin::capability_summary(cap);
            let summary = pick(lang, zh, en);
            ChoiceItem {
                id: cap.as_str().to_owned(),
                label: pick(
                    lang,
                    format!("{}（{summary}）", cap.as_str()),
                    format!("{} ({summary})", cap.as_str()),
                ),
            }
        })
        .collect()
}

/// 修复计划摘要（确认浮层展示）
pub(super) fn summarize_fix_plan(plan: &ModFixPlan, from_log: bool, lang: Lang) -> String {
    let mut lines = Vec::new();
    if from_log {
        lines.push(pick(
            lang,
            "来源：启动日志归因",
            "source: startup log attribution",
        ));
    }
    if !plan.installs.is_empty() {
        let titles: Vec<String> = plan
            .installs
            .iter()
            .map(|item| item.title.clone())
            .collect();
        lines.push(pick(
            lang,
            format!(
                "补装 {} 项：{}",
                plan.installs.len(),
                preview_list(&titles, lang)
            ),
            format!(
                "install {} item(s): {}",
                plan.installs.len(),
                preview_list(&titles, lang)
            ),
        ));
    }
    if !plan.removals.is_empty() {
        let files: Vec<String> = plan
            .removals
            .iter()
            .map(|item| item.file.display().to_string())
            .collect();
        lines.push(pick(
            lang,
            format!(
                "移除 {} 项：{}",
                plan.removals.len(),
                preview_list(&files, lang)
            ),
            format!(
                "remove {} item(s): {}",
                plan.removals.len(),
                preview_list(&files, lang)
            ),
        ));
    }
    if let Some(java) = &plan.java {
        lines.push(pick(
            lang,
            format!("切换 Java 到 {}（未安装时会先安装）", java.required),
            format!(
                "switch Java to {} (installed first if missing)",
                java.required
            ),
        ));
    }
    if !plan.unresolved.is_empty() {
        lines.push(pick(
            lang,
            format!(
                "无法自动修复的依赖：{}",
                preview_list(&plan.unresolved, lang)
            ),
            format!(
                "dependencies that cannot be auto-fixed: {}",
                preview_list(&plan.unresolved, lang)
            ),
        ));
    }
    lines.join("\n")
}

/// 列表预览：最多展示前 5 项，其余折叠成「等 N 项」
pub(super) fn preview_list(items: &[String], lang: Lang) -> String {
    const LIMIT: usize = 5;
    let sep = pick(lang, "、", ", ");
    if items.len() <= LIMIT {
        items.join(&sep)
    } else {
        pick(
            lang,
            format!("{} 等 {} 项", items[..LIMIT].join(&sep), items.len()),
            format!("{} and {} more", items[..LIMIT].join(&sep), items.len()),
        )
    }
}

/// 更新计划摘要（确认浮层 / 过时列表展示）
pub(super) fn summarize_update_plan(
    plan: &UpdatePlan,
    lang: Lang,
    zh_label: &str,
    en_label: &str,
) -> String {
    let items: Vec<String> = plan
        .items
        .iter()
        .map(|item| {
            pick(
                lang,
                format!(
                    "{}（{} → {}）",
                    item.file, item.from_version, item.to_version
                ),
                format!(
                    "{} ({} → {})",
                    item.file, item.from_version, item.to_version
                ),
            )
        })
        .collect();
    let mut lines = vec![pick(
        lang,
        format!(
            "{zh_label} {} 项：{}",
            plan.items.len(),
            preview_list(&items, lang)
        ),
        format!(
            "{en_label} {} item(s): {}",
            plan.items.len(),
            preview_list(&items, lang)
        ),
    )];
    if !plan.skipped.is_empty() {
        lines.push(pick(
            lang,
            format!("跳过 {} 项（无法判断是否有更新）", plan.skipped.len()),
            format!(
                "skipped {} item(s) (cannot tell whether an update exists)",
                plan.skipped.len()
            ),
        ));
    }
    lines.join("\n")
}

/// 执行修复计划里的 Java 切换：缺运行时先安装，再绑定服务端属性
pub(super) async fn apply_fix_java(
    mc: &Mcsup,
    server: &str,
    java: Option<&FixJava>,
    cancel: &CancellationToken,
) -> Result<(), String> {
    let Some(java) = java else {
        return Ok(());
    };
    let java_svc = mc.java.clone();
    let runtimes =
        tokio::task::spawn_blocking(move || java_svc.list_or_scan(&mut || {}, &mut |_| {}))
            .await
            .map_err(|err| err.to_string())?
            .map_err(|err| err.to_string())?;
    let majors: Vec<JavaMajor> = runtimes.iter().map(|runtime| runtime.major).collect();
    let choice = mcsup::domain::java::select_java_major(java.required, &majors);
    if !choice.installed {
        mc.java
            .install(choice.major, JavaPackageType::Jdk, None, None, cancel)
            .await
            .map_err(|err| err.to_string())?;
    }
    let settings = ServerSettingsService::new(Arc::clone(&mc.registry), mc.java.clone());
    settings
        .set(
            server,
            SettingKey::JavaVersion,
            &choice.major.to_string(),
            &mut || {},
            &mut |_| {},
        )
        .map_err(|err| err.to_string())?;
    Ok(())
}

/// 登记服务器并下载 / 布置核心（后台任务）
///
/// 复用 CLI 同一套组合根（`bootstrap`）与 service：登记走 `registry.create`，
/// 核心走 `lifecycle.install_jar_checked`。失败时服务器可能已登记（与 CLI 口径
/// 一致：不回滚，可用 `server install` 重试），提示里如实说明。
#[allow(clippy::too_many_arguments)]
pub(super) async fn create_and_install(
    mc: &Mcsup,
    workspace: Option<&str>,
    name: &str,
    version: &str,
    variant: &str,
    observer: Option<&dyn TaskObserver>,
    tx: &Sender<Msg>,
    lang: Lang,
) -> Result<String, String> {
    let variant = ServerVariant::parse(variant).map_err(|err| err.to_string())?;
    let version = if version.eq_ignore_ascii_case("lts") {
        "latest".to_owned()
    } else {
        version.trim().to_owned()
    };
    let version_id = VersionId::new(version);

    // 1. 登记（选定工作区；`None` 为当前工作区）
    mc.registry
        .create(workspace, name, &version_id, variant.clone(), None)
        .map_err(|err| err.to_string())?;
    // 登记完成即刻通知界面重读列表：新行在安装期间就出现，列表项可显示加载态
    let _ = tx.send(Msg::WorkspaceReload);

    // 2. 布置核心：来源 / 下载器 / 安装器与 CLI 同一份组合根
    let source = crate::bootstrap::source_for(&variant, lang).map_err(|err| err.to_string())?;
    match install_core(mc, name, &version_id, source, variant.clone(), observer).await {
        Ok(()) => Ok(pick(
            lang,
            format!("已创建服务器 {name}（{variant} {version_id}）"),
            format!("created server {name} ({variant} {version_id})"),
        )),
        Err(err) => Err(pick(
            lang,
            format!("已登记 {name}，但核心安装失败：{err}（可重试 `server install`）"),
            format!(
                "registered {name}, but core install failed: {err} (retry with `server install`)"
            ),
        )),
    }
}

/// 整合包暂存目录序号：同进程多次创建之间互不覆盖
static MODPACK_STAGE_SEQ: AtomicU64 = AtomicU64::new(0);

/// 用整合包新建服务器（后台任务）
///
/// 与 CLI `server create --modpack` 同序：先取回清单拿 MC 版本与加载器（此时
/// 只为元数据、不补全成员），登记服务器，再装固定版本的加载器核心、铺
/// overrides、按清单下载文件。暂存目录用本次任务私有的临时目录，结束后清理，
/// 不复用全局 `modpack-staging`，避免与同时在跑的 CLI 互相删除。
#[allow(clippy::too_many_arguments, clippy::too_many_lines)] // 后台任务参数多，打包成结构体反而更绕
pub(super) async fn create_modpack_and_install(
    mc: &Mcsup,
    workspace: Option<&str>,
    name: &str,
    source: &str,
    project: &str,
    version: &str,
    observer: Option<&dyn TaskObserver>,
    tx: &Sender<Msg>,
    lang: Lang,
) -> Result<String, String> {
    // 同进程可能先后 / 并发创建多个整合包，暂存目录按序号区分，避免互相清理
    let seq = MODPACK_STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
    let staged =
        std::env::temp_dir().join(format!("mcsup-tui-modpack-{}-{seq}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staged);
    let cancel = CancellationToken::new();

    let setup = async {
        let prepared = mc
            .modpack
            .prepare(
                project,
                ModpackInstallOptions::new(&staged)
                    .source(source)
                    .version(version)
                    .metadata_only(),
                &cancel,
            )
            .await
            .map_err(|err| err.to_string())?;
        let minecraft = prepared
            .minecraft_version()
            .map_err(|err| err.to_string())?
            .to_owned();
        let variant = prepared.require_loader().map_err(|err| err.to_string())?;
        let version_id = VersionId::new(minecraft);
        let srv = mc
            .registry
            .create(workspace, name, &version_id, variant.clone(), None)
            .map_err(|err| err.to_string())?;
        // 登记完成即刻通知界面重读列表：新行在安装期间出现，可显示加载态
        let _ = tx.send(Msg::WorkspaceReload);
        Ok::<_, String>((prepared, version_id, variant, srv))
    }
    .await;
    let (prepared, version_id, variant, srv) = match setup {
        Ok(setup) => setup,
        Err(err) => {
            let _ = std::fs::remove_dir_all(&staged);
            return Err(err);
        }
    };

    let install = async {
        // 清单写明了加载器版本就固定它，否则退回默认来源
        let core = match prepared.index.loader() {
            Some((_loader, pinned)) => crate::bootstrap::source_for_pinned(&variant, pinned, lang),
            None => crate::bootstrap::source_for(&variant, lang),
        }
        .map_err(|err| err.to_string())?;
        stage(observer, TaskStage::Extracting);
        install_core(mc, name, &version_id, core, variant.clone(), observer).await?;

        // 复用第一步取回的归档，整包只下一次
        stage(observer, TaskStage::Applying);
        let prepared = mc
            .modpack
            .prepare(
                project,
                ModpackInstallOptions::new(&srv.dir)
                    .source(source)
                    .version(version)
                    .archive(&prepared.archive_path),
                &cancel,
            )
            .await
            .map_err(|err| err.to_string())?;
        // 进度接到右下角看板：整合包按清单批量下载，进度按整包口径收敛
        let progress = observer.map(|o| o as &dyn ProgressSink);
        let applied = mc
            .modpack
            .apply(&prepared, &srv.dir, progress, &cancel)
            .await
            .map_err(|err| err.to_string())?;
        let blocked_files: Vec<String> = applied
            .blocked
            .iter()
            .filter(|entry| {
                !matches!(
                    &entry.blocker,
                    ModBlocker::MissingDeps { .. } | ModBlocker::MissingBridge { .. }
                )
            })
            .map(|entry| entry.file.clone())
            .collect();
        let disabled = if blocked_files.is_empty() {
            0
        } else {
            mc.mods.disable(name, &blocked_files).map_or_else(
                |err| {
                    tracing::warn!(
                        server = name,
                        error = %err,
                        "failed to auto-disable blocked mods"
                    );
                    0
                },
                |done| done.moved.len(),
            )
        };
        Ok::<_, String>((applied.file_count, disabled))
    }
    .await;

    let _ = std::fs::remove_dir_all(&staged);
    let _ = std::fs::remove_dir_all(srv.dir.join("modpack-staging"));

    match install {
        Ok((files, disabled)) => Ok(if disabled > 0 {
            pick(
                lang,
                format!(
                    "已创建整合包服务器 {name}（{files} 个文件，已停用 {disabled} 个不兼容 Mod）"
                ),
                format!(
                    "created modpack server {name} ({files} files, disabled {disabled} incompatible mod(s))"
                ),
            )
        } else {
            pick(
                lang,
                format!("已创建整合包服务器 {name}（{files} 个文件）"),
                format!("created modpack server {name} ({files} files)"),
            )
        }),
        Err(err) => Err(pick(
            lang,
            format!("已登记 {name}，但整合包布置失败：{err}（可重试 `server install`）"),
            format!(
                "registered {name}, but modpack setup failed: {err} (retry with `server install`)"
            ),
        )),
    }
}

/// 安装服务端核心（来源 + 下载器 + 安装器）
///
/// 普通变体与整合包共用：整合包把清单声明的加载器版本固定成来源后走同一条
/// 安装路径，安装器运行与 Java 选择因此只有一份实现。
pub(super) async fn install_core(
    mc: &Mcsup,
    name: &str,
    version_id: &VersionId,
    source: Arc<dyn ServerJarSource>,
    variant: ServerVariant,
    observer: Option<&dyn TaskObserver>,
) -> Result<(), String> {
    let downloader = Arc::new(crate::bootstrap::build_downloader().map_err(|err| err.to_string())?);
    let installer = ServerInstaller::new(source, downloader);
    let inspector = FileCoreInspector::new();
    let installer_ctx = if variant.needs_installer() {
        let java_bin = mc
            .lifecycle
            .installer_java_bin(name, &mut || {}, &mut |_| {})
            .map_err(|err| err.to_string())?;
        Some(InstallerContext {
            java_bin,
            runner: Arc::new(mcsup::runtime::LocalInstallerRunner::new()),
        })
    } else {
        None
    };
    let cancel = CancellationToken::new();
    mc.lifecycle
        .install_jar_checked(
            name,
            version_id,
            &installer,
            &inspector,
            installer_ctx.as_ref(),
            observer,
            &cancel,
        )
        .await
        .map_err(|err| err.to_string())?;
    Ok(())
}

/// 向观察者发一个阶段标记（整合包编排里 `install_core` / `apply` 不自带阶段）
pub(super) fn stage(observer: Option<&dyn TaskObserver>, stage: TaskStage) {
    if let Some(observer) = observer {
        observer.on_stage(stage);
    }
}

/// 任务收尾：按结果向角落看板发终态（成功 / 失败），让角落给出结论再消失
///
/// 若任务从未登记（极少见：在首个阶段事件前就失败）也补一条终态消息，保证失败
/// 不会因为「看板里没有这条」而被静默吞掉。
pub(super) fn finish_task(tx: &Sender<Msg>, key: &str, title: &str, message: &str, ok: bool) {
    let level = if ok { Level::Success } else { Level::Error };
    let _ = tx.send(Msg::NoticeFinish {
        key: key.to_owned(),
        title: title.to_owned(),
        level,
        detail: message.to_owned(),
    });
}

/// 一行原始日志 → TUI 控制台行（级别按关键字粗识别）
pub(super) fn to_console_line(line: String) -> ConsoleLine {
    ConsoleLine {
        time: String::new(),
        level: LogLevel::parse(&line),
        text: line,
    }
}

/// 采集各服务器的实时状态（键与 `ServerView::name` 一致）
///
/// 本地实时探测；远端状态读本地缓存，避免打开 TUI 时为远端建连/读钥匙串。
pub(super) fn live_statuses(mc: &Mcsup) -> std::collections::HashMap<String, (StatusKind, String)> {
    let sourced = mc.registry.list_sourced().unwrap_or_default();
    let local_names: std::collections::HashSet<String> = sourced
        .iter()
        .filter(|item| item.origin.is_local())
        .map(|item| item.value.meta.name.as_str().to_owned())
        .collect();
    let local_statuses = mc.lifecycle.statuses_for(&local_names).ok();
    let mut remote_statuses: std::collections::HashMap<
        String,
        Option<mcsup::port::SupervisorStatus>,
    > = std::collections::HashMap::new();
    for item in &sourced {
        if let Origin::Remote(name) = &item.origin {
            for (bare, status) in crate::remote_cache::cache_for(name).decoded_statuses() {
                remote_statuses.entry(bare).or_insert(status);
            }
        }
    }
    let mut out = std::collections::HashMap::with_capacity(sourced.len());
    for item in &sourced {
        let origin = &item.origin;
        let bare = item.value.meta.name.as_str();
        let key = if origin.is_local() {
            bare.to_owned()
        } else {
            origin.qualify(bare)
        };
        let live = if origin.is_local() {
            local_statuses
                .as_ref()
                .and_then(|m| m.get(bare))
                .and_then(|r| r.as_ref().ok())
                .and_then(|o| o.as_ref())
        } else {
            remote_statuses.get(bare).and_then(|status| status.as_ref())
        };
        let (status, uptime) = match live {
            Some(st) => (
                map_status(st.status),
                st.uptime.map(fmt_dur).unwrap_or_default(),
            ),
            None => (StatusKind::Stopped, String::new()),
        };
        out.insert(key, (status, uptime));
    }
    out
}

pub(super) fn map_status(status: ServerStatus) -> StatusKind {
    match status {
        ServerStatus::Running => StatusKind::Running,
        ServerStatus::Starting => StatusKind::Starting,
        ServerStatus::Stopping => StatusKind::Stopping,
        ServerStatus::Crashed => StatusKind::Crashed,
        _ => StatusKind::Stopped,
    }
}

pub(super) fn fmt_dur(d: Duration) -> String {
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

pub(super) fn err_row(title: &str, err: &dyn std::fmt::Display) -> Vec<RowItem> {
    vec![RowItem::new(title, err.to_string())]
}

pub(super) fn snapshot_status(status: SnapshotStatus, lang: Lang) -> &'static str {
    match status {
        SnapshotStatus::Complete => crate::i18n::text(lang, "完成", "complete"),
        SnapshotStatus::InProgress => crate::i18n::text(lang, "写入中", "writing"),
        SnapshotStatus::Failed => crate::i18n::text(lang, "失败", "failed"),
        _ => crate::i18n::text(lang, "未知", "unknown"),
    }
}

pub(super) fn plugin_state_label(state: PluginState, lang: Lang) -> &'static str {
    match state {
        PluginState::PendingApproval => crate::i18n::text(lang, "待确认能力", "pending approval"),
        PluginState::Disabled => crate::i18n::text(lang, "已停用", "disabled"),
        PluginState::Starting => crate::i18n::text(lang, "启动中", "starting"),
        PluginState::Running => crate::i18n::text(lang, "运行中", "running"),
        PluginState::Degraded => crate::i18n::text(lang, "降级", "degraded"),
        PluginState::Stopping => crate::i18n::text(lang, "停止中", "stopping"),
        PluginState::Stopped => crate::i18n::text(lang, "已停止", "stopped"),
        PluginState::Failed => crate::i18n::text(lang, "失败", "failed"),
        PluginState::Updating => crate::i18n::text(lang, "更新中", "updating"),
        _ => crate::i18n::text(lang, "未知", "unknown"),
    }
}
