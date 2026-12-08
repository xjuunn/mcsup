use crate::bootstrap;
use crate::config::ConfigFile;
use crate::diagnostic::AppDiagnostic;
use crate::locale::Lang;
use crate::output::Printer;
use crate::progress::TaskSpinner;
use crate::prompts;
use anyhow::{Context, Result};
use comfy_table::{Cell, Color};
use mcsup::domain::server::status::ServerStatus;
use mcsup::domain::server::version::{ServerVariant, VersionId};
use mcsup::domain::workspace::{WorkspaceId, WorkspaceName};
use mcsup::port::ServerJarSource;
use mcsup::protocol::cli::{CreateRow, RemoveJson, ServerRow};
use mcsup::service::{
    InitOutcome, ServerRegistry, ServerRegistryError, WorkspaceError, WorkspaceService,
    absolute_path, resolve_selector,
};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::install::{download_jar, pick_version};

/// 表格状态列着色用，不进 JSON（JSON 行类型在 `protocol::cli`）
#[derive(Serialize)]
struct ServerRowView<'a> {
    #[serde(flatten)]
    row: ServerRow<'a>,
    /// 是否进程尚存
    #[serde(skip)]
    running: bool,
}

pub(crate) fn open_registry() -> Result<Arc<ServerRegistry>> {
    bootstrap::open_registry_with_remotes()
}

/// 已注册服务器名，用于安装向导的动态选项
///
/// 读不到列表（未初始化、远端不可达）时返回空：向导会退回手动输入，
/// 而不是让整个安装失败。
#[must_use]
pub(crate) fn server_names() -> Vec<String> {
    open_registry()
        .and_then(|reg| reg.list().map_err(anyhow::Error::from))
        .map(|servers| {
            servers
                .iter()
                .map(|srv| srv.meta.name.as_str().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// 缺省工作区选择器：flag > `MCSUP_WORKSPACE` 环境变量 > 当前工作区
///
/// 环境变量在入口统一解析成显式选择器传给 service，service 只认一种口径。
#[must_use]
pub(crate) fn workspace_selector(flag: Option<&str>) -> Option<String> {
    flag.map(str::to_owned).or_else(|| {
        std::env::var("MCSUP_WORKSPACE")
            .ok()
            .filter(|s| !s.trim().is_empty())
    })
}

fn workspace_names() -> Result<HashMap<WorkspaceId, String>> {
    // 远端服务器的工作区名也要能解析：只查本地会把远端条目显示成 UID
    Ok(bootstrap::workspace_service_with_remotes()?
        .list_sourced()?
        .into_iter()
        .map(|sourced| (sourced.value.id, sourced.value.name.as_str().to_owned()))
        .collect())
}

/// 缺必填服务器名：交互下从已注册服务器中选择；否则报用法错误（退出码 2）
///
/// 全局交互约定：必填参数缺失只在 human + TTY 下补参，非交互 / JSON 下不等待
/// 输入。`--yes` 不跳过这里——它只跳过确认式提问。
pub(crate) fn require_server_name(
    name: Option<&str>,
    command: &str,
    printer: Printer,
) -> Result<String> {
    if let Some(name) = name {
        return super::origin::resolve_server_name(name, printer);
    }
    if !printer.is_interactive() {
        return Err(AppDiagnostic::usage(
            crate::i18n::pick(
                printer.lang(),
                format!("{command} 缺少服务器名称"),
                format!("{command} requires a server name"),
            ),
            Some(crate::i18n::pick(
                printer.lang(),
                format!("非交互模式：mcsup {command} <名称>"),
                format!("non-interactive: mcsup {command} <name>"),
            )),
        )
        .into());
    }
    let reg = open_registry()?;
    let servers = reg.list().context(crate::i18n::pick(
        printer.lang(),
        "列出服务器失败",
        "failed to list servers",
    ))?;
    if servers.is_empty() {
        return Err(anyhow::anyhow!(crate::i18n::pick(
            printer.lang(),
            "尚无服务器，先运行 mcsup server create 创建",
            "no servers yet; run `mcsup server create` first"
        )));
    }
    let names: Vec<String> = servers
        .iter()
        .map(|srv| srv.meta.name.as_str().to_owned())
        .collect();
    let picked = prompts::select_filter(
        printer.lang(),
        &crate::i18n::pick(printer.lang(), "选择服务器", "select a server"),
        &names,
    )?;
    Ok(picked)
}

/// 缺必填文本参数（如 `server send` 的命令体）：交互下输入，否则用法错误
pub(crate) fn require_text(
    value: Option<String>,
    missing_message: &str,
    usage_hint: &str,
    printer: Printer,
) -> Result<String> {
    if let Some(value) = value {
        return Ok(value);
    }
    if !printer.is_interactive() {
        return Err(AppDiagnostic::usage(missing_message, Some(usage_hint.to_owned())).into());
    }
    prompts::input_text(
        printer.lang(),
        &crate::i18n::pick(printer.lang(), "输入内容", "input"),
        "",
        &crate::i18n::pick(
            printer.lang(),
            "回车提交；Ctrl+C 取消",
            "enter submits; Ctrl+C cancels",
        ),
    )
}

#[allow(clippy::too_many_lines)] // 一张表 + 一次状态合并，拆开只会更难读
pub(crate) fn list(filter: &mcsup::service::OriginFilter, printer: Printer) -> Result<()> {
    let reg = bootstrap::open_registry_with_remotes()?;
    let all = reg.list_sourced().context(crate::i18n::pick(
        printer.lang(),
        "列出服务器失败",
        "failed to list servers",
    ))?;
    let all: Vec<_> = all
        .into_iter()
        .filter(|sourced| filter.matches(&sourced.origin))
        .collect();
    let ws_names = workspace_names()?;
    // 远端条目的状态读缓存，本地条目才实时探测：一次 `statuses()` 会给每台
    // 远端各发一次 RPC，离线远端上正好把「列表秒出」又还回去。
    let members = bootstrap::remote_members(&ConfigFile::locate(None).load()?);
    let cached = crate::remote_cache::cached_statuses(&members);
    // 只探本地：远端状态从缓存读，离线远端不该在这里付建连代价
    let local_names: std::collections::HashSet<String> = all
        .iter()
        .filter(|sourced| sourced.origin.is_local())
        .map(|sourced| sourced.value.meta.name.as_str().to_owned())
        .collect();
    let statuses = super::lifecycle::lifecycle_service()?.statuses_for(&local_names)?;
    let rows: Vec<ServerRowView<'_>> = all
        .iter()
        .map(|sourced| {
            let srv = &sourced.value;
            let is_remote = matches!(sourced.origin, mcsup::port::Origin::Remote(_));
            // 单台探测失败记 unknown，不拖死整个列表
            let probe = if is_remote {
                None
            } else {
                statuses.get(srv.meta.name.as_str())
            };
            let cached_view = if is_remote {
                cached.get(srv.meta.name.as_str()).and_then(Option::as_ref)
            } else {
                None
            };
            let view = probe
                .and_then(|p| p.as_ref().ok())
                .and_then(Option::as_ref)
                .or(cached_view);
            let unreachable = probe.is_some_and(Result::is_err);
            ServerRowView {
                row: ServerRow {
                    origin: super::origin::label(&sourced.origin),
                    name: srv.meta.name.as_str(),
                    workspace: ws_names
                        .get(&srv.meta.workspace_id)
                        .cloned()
                        .unwrap_or_else(|| srv.meta.workspace_id.as_str().to_owned()),
                    version: srv.meta.version.as_str(),
                    variant: srv.meta.variant.as_str(),
                    path: srv.dir.display().to_string(),
                    jar: srv.meta.jar.as_ref().map(|j| j.path.display().to_string()),
                    linked: srv.linked,
                    status: if unreachable {
                        "unknown".to_owned()
                    } else if is_remote && sourced.offline {
                        // 离线远端连旧状态都可能是错的：明确说「不知道」
                        "unknown".to_owned()
                    } else {
                        view.map_or_else(
                            || ServerStatus::Stopped.as_str().to_owned(),
                            |s| s.status.as_str().to_owned(),
                        )
                    },
                    offline: sourced.offline,
                    never_synced: matches!(sourced.origin, mcsup::port::Origin::Remote(ref name) if crate::remote_cache::never_synced(name)),
                },
                running: view.is_some_and(|s| s.status.is_alive()),
            }
        })
        .collect();
    let lang = printer.lang();
    printer.print_rows(
        &rows,
        crate::i18n::text(
            lang,
            "尚无服务器，先运行 mcsup server create",
            "no servers yet; run `mcsup server create` first",
        ),
        || {
            let mut table = crate::output::compact_table();
            table.set_header([
                crate::i18n::text(lang, "名称", "name"),
                crate::i18n::text(lang, "来源", "origin"),
                crate::i18n::text(lang, "工作区", "workspace"),
                crate::i18n::text(lang, "版本", "version"),
                crate::i18n::text(lang, "变体", "variant"),
                crate::i18n::text(lang, "状态", "status"),
                crate::i18n::text(lang, "路径", "path"),
            ]);
            for (sourced, row) in all.iter().zip(&rows) {
                let status = if row.running {
                    Cell::new(crate::i18n::text(lang, "运行中", "running")).fg(Color::Green)
                } else {
                    Cell::new(&row.row.status)
                };
                table.add_row([
                    Cell::new(row.row.name),
                    // `(offline)` 只出现在人类可读的表格里，JSON 的 origin 保持纯标识符
                    Cell::new(super::origin::label_marked(
                        &sourced.origin,
                        row.row.offline,
                        row.row.never_synced,
                    )),
                    Cell::new(&row.row.workspace),
                    Cell::new(row.row.version),
                    Cell::new(row.row.variant),
                    status,
                    Cell::new(&row.row.path),
                ]);
            }
            table
        },
    )
}

/// `server create` 的入参：必填项都是 `Option`，缺哪项补哪项
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct CreateArgs<'a> {
    /// 服务器名（位置参数）
    pub(crate) name: Option<&'a str>,
    /// 目标来源：`local`（缺省）或远端名
    pub(crate) origin: Option<&'a str>,
    /// 服务端版本（`--version`，接受 `latest` / `lts` / `latest-snapshot`）
    pub(crate) version: Option<&'a str>,
    /// 服务端变体（`--variant`）
    pub(crate) variant: Option<&'a str>,
    /// 目标工作区（`--workspace`，名称或路径都接受）
    pub(crate) workspace: Option<&'a str>,
    /// 与 `--workspace` 配合：要新建的工作区名称
    pub(crate) workspace_name: Option<&'a str>,
    /// 与 `--workspace` 配合：要新建的工作区目录
    pub(crate) workspace_dir: Option<&'a Path>,
    /// 整合包项目 ID / slug（`--modpack`，隐含整合包流程）
    pub(crate) modpack: Option<&'a str>,
    /// 整合包来源（`--source`，仅本地整合包创建使用）
    pub(crate) source: Option<&'a str>,
}

/// 空选择器等价于「未指定工作区」
fn non_empty_selector(selector: String) -> Option<String> {
    (!selector.is_empty()).then_some(selector)
}

/// `--variant` 是否指向整合包变体（含 `modrinth` / `curseforge` 短名）
pub(super) fn is_modpack_flag(raw: &str) -> bool {
    matches!(
        raw.to_ascii_lowercase().as_str(),
        "modrinth-modpack" | "modrinth" | "curseforge-modpack" | "curseforge"
    )
}

/// `--variant` 是否指向 `CurseForge` 整合包（含 `curseforge` 短名）
///
/// 远端整合包协议不携带来源，目前只支持 Modrinth；入口据此提前拒绝。
pub(super) fn is_curseforge_modpack_flag(raw: &str) -> bool {
    matches!(
        raw.to_ascii_lowercase().as_str(),
        "curseforge-modpack" | "curseforge"
    )
}

/// 远端整合包暂不携带来源，`--source` 只在本地创建时可用
fn remote_source_unsupported(printer: Printer) -> anyhow::Error {
    AppDiagnostic::usage(
        crate::i18n::pick(
            printer.lang(),
            "--source 仅用于本地整合包创建，远端暂只支持 Modrinth".to_owned(),
            "--source is only supported for local modpack creation; remotes still only support Modrinth".to_owned(),
        ),
        None,
    )
    .into()
}

/// `server create`：非交互走参数直通（缺必选参数 → 退出码 2），
/// 交互且缺参进入向导（工作区兜底 → 名称 → 变体 → 版本 → 下载）
///
/// # Errors
///
/// 用法错误（2）、工作区 / 服务器冲突（3 / 4）、来源未支持、下载失败时返回错误
#[allow(clippy::too_many_lines)]
pub(crate) async fn create(args: CreateArgs<'_>, printer: Printer) -> Result<()> {
    let CreateArgs {
        name,
        origin,
        version,
        variant,
        workspace,
        workspace_name,
        workspace_dir,
        modpack,
        source,
    } = args;
    let origin = origin
        .map(mcsup::port::Origin::parse)
        .transpose()
        .map_err(|err| {
            AppDiagnostic::usage(
                crate::i18n::pick(
                    printer.lang(),
                    format!("--origin 取值非法: {}", origin.unwrap_or("")),
                    format!("invalid --origin value: {}", origin.unwrap_or("")),
                ),
                Some(err.to_string()),
            )
        })?;
    // 远端落点：远端只做「登记 + 核心安装由对端负责」，本地向导不参与
    if let Some(origin) = &origin
        && !origin.is_local()
    {
        if source.is_some() {
            return Err(remote_source_unsupported(printer));
        }
        let workspace =
            super::server_remote::remote_workspace_for_origin(origin, workspace, printer)?;
        return super::server_remote::create_remote(
            origin,
            name,
            version,
            variant,
            workspace.as_deref(),
            modpack,
            printer,
        );
    }
    // 未显式 `--origin` 时，`--workspace` 或本机 current 指向远端 → 同样走远端创建
    if origin.is_none()
        && let Some((target_origin, target_ws)) =
            super::server_remote::remote_create_target(workspace, workspace_name, workspace_dir)?
    {
        if source.is_some() {
            return Err(remote_source_unsupported(printer));
        }
        return super::server_remote::create_remote(
            &target_origin,
            name,
            version,
            variant,
            Some(&target_ws),
            modpack,
            printer,
        );
    }
    let interactive = printer.is_interactive();
    // `--modpack` 隐含整合包变体；但与显式给出的、非整合包的 `--variant`
    // 同时出现是矛盾输入（文档承诺退出码 2），必须报错而不是静默覆盖。
    if let (Some(raw), Some(pack)) = (variant, modpack)
        && !is_modpack_flag(raw)
    {
        return Err(AppDiagnostic::usage(
            crate::i18n::pick(
                printer.lang(),
                "server create: --modpack 与 --variant 不能同时指定".to_owned(),
                "server create: --modpack and --variant are mutually exclusive".to_owned(),
            ),
            Some(crate::i18n::pick(
                printer.lang(),
                format!("--modpack {pack} 已隐含整合包变体，去掉 --variant {raw}"),
                format!(
                    "--modpack {pack} already implies the modpack variant; drop --variant {raw}"
                ),
            )),
        )
        .into());
    }
    // `--source` 同样选定整合包流程，与非整合包的 `--variant` 互斥。
    if let (Some(raw), Some(_source)) = (variant, source)
        && !is_modpack_flag(raw)
    {
        return Err(AppDiagnostic::usage(
            crate::i18n::pick(
                printer.lang(),
                "server create: --source 与 --variant 不能同时指定".to_owned(),
                "server create: --source and --variant are mutually exclusive".to_owned(),
            ),
            Some(crate::i18n::pick(
                printer.lang(),
                format!("--source 已选定整合包流程，去掉 --variant {raw}"),
                format!("--source already selects the modpack flow; drop --variant {raw}"),
            )),
        )
        .into());
    }
    // 来源决定隐含的整合包标记；`--modpack` 未指定来源时默认 Modrinth
    let implied = match source {
        Some(source) if source.eq_ignore_ascii_case("curseforge") => Some("curseforge-modpack"),
        Some(_) => Some("modrinth-modpack"),
        None if modpack.is_some() => Some("modrinth-modpack"),
        None => None,
    };
    let variant = implied.or(variant);

    // 1. 用法闸（先于落库与联网，快速失败）
    if name.is_none() && !interactive {
        return Err(AppDiagnostic::usage(
            crate::i18n::pick(
                printer.lang(),
                "server create 缺少服务器名称",
                "server create requires a server name",
            ),
            Some(crate::i18n::pick(
                printer.lang(),
                "非交互模式：mcsup server create <name> --version <VER>",
                "non-interactive: mcsup server create <name> --version <VER>",
            )),
        )
        .into());
    }
    // 整合包变体的 `--version` 是整合包版本 ID，可省略（取最新正式版），
    // 因此不套用「非交互必须给版本」的闸门
    let modpack_mode = variant.is_some_and(is_modpack_flag);
    if version.is_none() && !interactive && !modpack_mode {
        return Err(AppDiagnostic::usage(
            crate::i18n::pick(
                printer.lang(),
                "server create 缺少 --version",
                "server create requires --version",
            ),
            Some(crate::i18n::pick(
                printer.lang(),
                "非交互模式必填；交互终端下可省略后从版本列表选择",
                "required when non-interactive; in a terminal it is picked from a list",
            )),
        )
        .into());
    }

    // 版本别名：`lts` 等价于 `latest`；显式版本原样保留（含 `latest-snapshot`）
    let version = version.map(crate::commands::install::normalize_version_alias);

    // 2. 变体能力：flag / 非交互默认先解析（显式未支持 → 退出码 2）
    let available = bootstrap::available_variants()?;
    let variant = match variant {
        Some(raw) => Some(resolve_flag_variant(raw, &available, printer.lang())?),
        None if !interactive => Some(default_variant(&available, printer.lang())?),
        None => None,
    };

    // 3. 工作区：--workspace 接受名称或路径；配合 --workspace-name / --workspace-dir
    //    时不存在就新建。无当前且交互 → 复用 init 向导
    // 向导被取消 / 未就绪时返回 `None`：已给出提示，静默中止
    let Some(selector) = pick_create_workspace(
        workspace,
        workspace_name,
        workspace_dir,
        interactive,
        printer,
    )?
    else {
        return Ok(());
    };
    let selector = non_empty_selector(selector);

    let reg = open_registry()?;

    // 交互预检只查本地注册表：名称那一格是「早提示」，不该为一台离线远端
    // 付建连等待（远端读是实时查询，见 docs/remote.md）。全局查重仍由
    // `reg.create` 在登记时做——唯一判定点不搬家。
    let local_reg = bootstrap::open_registry()?;

    // 4-6. 名称 / 变体 / 版本：给定即用，缺哪项补哪项
    let inputs = finish_create_inputs(
        &local_reg, &available, name, variant, version, modpack, source, printer,
    )
    .await?;
    let CreateInputs {
        name,
        variant,
        version_id,
        source,
        modpack,
    } = inputs;

    // Java 版本要求不在此预取：下载核心时 `install_jar` 会随元数据一并回写，
    // 预取会重复打一遍 manifest/details 网络请求
    //
    // 登记前要查全量名称（含已配对远端），离线远端会等一次建连超时：这步
    // 可能明显可见，挂 spinner 而不是让终端静止。
    let srv = {
        let _spinner = TaskSpinner::new(
            crate::i18n::pick(printer.lang(), "登记服务器", "registering server"),
            printer.is_human(),
        );
        reg.create(
            selector.as_deref(),
            &name,
            &version_id,
            variant.clone(),
            None,
        )
        .with_context(|| {
            crate::i18n::pick(
                printer.lang(),
                format!("创建服务器 {name} 失败"),
                format!("failed to create server {name}"),
            )
        })?
    };

    // 7. 布置服务端（核心 / 整合包），失败保留已注册结果
    setup_server(
        &name,
        &srv.dir,
        &version_id,
        source,
        &variant,
        modpack,
        printer,
    )
    .await?;
    report_created(&srv, printer)
}

/// 创建服务器之后的服务端布置
///
/// - 整合包：装加载器核心 → 铺 overrides → 下载清单文件
/// - 其余变体：下载核心 JAR
///
/// 失败时给出一条「已创建、可重试」的提示并把错误原样返回：服务器已经落库，
/// 不存在「回滚到没创建」的语义，重试入口是 `server install`。
///
/// # Errors
///
/// 核心下载失败、整合包取回 / 布置失败，或变体既非整合包又没有核心来源时返回错误
async fn setup_server(
    name: &str,
    dir: &Path,
    version_id: &VersionId,
    source: Option<Arc<dyn ServerJarSource>>,
    variant: &ServerVariant,
    modpack: Option<super::modpack::PickedModpack>,
    printer: Printer,
) -> Result<()> {
    let outcome = match (modpack, source) {
        (Some(modpack), _) => super::modpack::install_modpack(name, dir, &modpack, printer).await,
        (None, Some(source)) => download_jar(name, version_id, source, variant.clone(), printer)
            .await
            .map(|_| ()),
        // 变体既不是整合包、又没有核心来源：前面已按能力校验过，走到这里说明
        // 注册表与变体集合不一致，如实报错而不是静默成功
        (None, None) => Err(anyhow::anyhow!(
            "{}",
            crate::i18n::pick(
                printer.lang(),
                format!("变体 {} 没有可用的服务端来源", variant.as_str()),
                format!("variant {} has no server source", variant.as_str()),
            )
        )),
    };
    if let Err(err) = outcome {
        printer.print_warning(&crate::i18n::pick(
            printer.lang(),
            format!("服务器已创建但服务端布置失败，可执行 mcsup server install {name} 重试"),
            format!(
                "server created but the server setup failed; run `mcsup server install {name}` to retry"
            ),
        ));
        return Err(err);
    }
    Ok(())
}

/// `server create` 的名称 / 变体 / 版本补齐：参数给定则跳过对应步骤
/// `server create` 补齐后的输入
struct CreateInputs {
    name: String,
    variant: ServerVariant,
    version_id: VersionId,
    /// 核心来源；整合包由清单自行装加载器，因此为 `None`
    source: Option<Arc<dyn ServerJarSource>>,
    /// 已选整合包；非整合包变体为 `None`
    modpack: Option<super::modpack::PickedModpack>,
}

#[allow(clippy::too_many_arguments)]
async fn finish_create_inputs(
    local_reg: &ServerRegistry,
    available: &[ServerVariant],
    name: Option<&str>,
    variant: Option<ServerVariant>,
    version: Option<&str>,
    modpack: Option<&str>,
    source: Option<&str>,
    printer: Printer,
) -> Result<CreateInputs> {
    // 1. 先选服务端类型：类型决定下一步是「整合包版本」还是「服务端版本」，
    //    也决定默认服务器名能否取自整合包
    let variant = match variant {
        Some(variant) => variant,
        None => pick_variant(available, 1, printer)?,
    };

    // 2. 版本 / 整合包：整合包的 MC 版本由清单声明，`pick_modpack` 先读清单
    //    再返回可落库的版本
    if bootstrap::is_modpack(&variant) {
        // 交互选中 `curseforge` 时没有 `--source`，从变体补出缺省来源
        let source = source.or_else(|| bootstrap::modpack_source(&variant));
        // 交互时给这一步一个序号；非交互由 `pick_modpack` 按 `--modpack` 直取
        if printer.is_interactive() {
            prompts::step(
                printer,
                2,
                3,
                &crate::i18n::pick(printer.lang(), "整合包版本", "modpack version"),
            );
        }
        let picked = super::modpack::pick_modpack(modpack, version, source, printer).await?;
        // 3. 名称最后：默认取「整合包标题 + 版本号」，用户可改
        let default_name = default_server_name(&picked.title, &picked.version_number);
        let name = resolve_create_name(name, &default_name, local_reg, printer)?;
        return Ok(CreateInputs {
            name,
            // 落库用清单加载器对应的变体（fabric / forge / ...），而不是
            // `modrinth-modpack`：后者只是「走整合包流程」的标记，没有核心来源
            variant: picked.variant.clone(),
            version_id: VersionId::new(picked.minecraft.clone()),
            source: None,
            modpack: Some(picked),
        });
    }

    let source = bootstrap::source_for(&variant, printer.lang())?;
    let version_id = if let Some(version) = version {
        VersionId::new(version)
    } else {
        prompts::step(
            printer,
            2,
            3,
            &crate::i18n::pick(printer.lang(), "服务端版本", "server version"),
        );
        pick_version(source.as_ref(), &variant, printer).await?
    };

    // 3. 名称最后（无整合包时默认仍是 `server`）
    let name = resolve_create_name(name, "server", local_reg, printer)?;
    Ok(CreateInputs {
        name,
        variant,
        version_id,
        source: Some(source),
        modpack: None,
    })
}

/// 第 3 步：服务器名称。给定即用；缺省时按 `default` 交互输入并查重
fn resolve_create_name(
    name: Option<&str>,
    default: &str,
    local_reg: &ServerRegistry,
    printer: Printer,
) -> Result<String> {
    let Some(name) = name else {
        prompts::step(
            printer,
            3,
            3,
            &crate::i18n::pick(printer.lang(), "服务器名称", "server name"),
        );
        return prompt_unique_name(local_reg, default, printer);
    };
    Ok(name.to_owned())
}

/// 从整合包推导默认服务器名：标题 + 简洁版本，收敛成合法名称
fn default_server_name(title: &str, version: &str) -> String {
    let base = prompts::sanitize_name(title);
    match short_version(version) {
        Some(token) => {
            let token = prompts::sanitize_name(token);
            // 版本片段与标题相同或不可用时，不重复拼接
            if token == base || token == "server" {
                base
            } else {
                prompts::sanitize_name(&format!("{base}-{token}"))
            }
        }
        None => base,
    }
}

/// 从整合包版本串里取一个简洁版本（如 `v2.9.3`）
///
/// `CurseForge` 的 `version_number` 是文件名（`RLCraft 1.12.2 - Release
/// v2.9.3.zip`），整段拼进服务器名会带上 `.zip` 与冗长描述。这里去掉归档
/// 后缀，取最后一个含数字的空白分隔片段，得到可读版本；取不到时返回 `None`
/// （调用方只用标题）。
fn short_version(version: &str) -> Option<&str> {
    let trimmed = version.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let end = [".zip", ".jar", ".mrpack", ".rar", ".7z"]
        .iter()
        .find_map(|ext| lower.strip_suffix(ext).map(str::len))
        .unwrap_or(trimmed.len());
    trimmed[..end]
        .split_whitespace()
        .rev()
        .find(|token| token.chars().any(|c| c.is_ascii_digit()))
}

/// `server create` 的结果输出：human 一行 + 后续提示，JSON 单个对象
fn report_created(srv: &mcsup::service::RegisteredServer, printer: Printer) -> Result<()> {
    printer.print_outcome(
        &crate::i18n::pick(
            printer.lang(),
            format!(
                "已创建: {} {} → {}",
                srv.meta.name,
                srv.meta.version,
                srv.dir.display()
            ),
            format!(
                "created: {} {} → {}",
                srv.meta.name,
                srv.meta.version,
                srv.dir.display()
            ),
        ),
        &CreateRow {
            name: srv.meta.name.as_str(),
            version: srv.meta.version.as_str(),
            variant: srv.meta.variant.as_str(),
            path: srv.dir.display().to_string(),
            linked: None,
        },
    )?;
    printer.print_section(&crate::i18n::pick(
        printer.lang(),
        format!("完成。运行 mcsup server start {} 启动", srv.meta.name),
        format!(
            "done. run `mcsup server start {}` to start it",
            srv.meta.name
        ),
    ));
    Ok(())
}

/// 显式 `--variant`：名字归一 + 能力校验；未知 / 未支持都判用法错误（退出码 2）
///
/// 两级判定，顺序不能反：
///
/// 1. **名字合法**（[`ServerVariant::from_id`]）：空串、控制字符、路径分隔符
///    直接拒。内置名在这里归一成内置项，其余名字成为第三方变体。
/// 2. **有来源**（`available`）：名字合法但组合根没注册对应来源时，才报
///    「暂未支持」。
///
/// 第 1 步**不能**用 [`ServerVariant::parse`] 只认内置集合：第三方宿主注册了
/// `Custom` 变体的来源后，CLI 必须能通过 `--variant` 指名它，否则那个变体
/// 在 CLI 里永远无法创建——注册表说了支持，入口却拒绝。
pub(super) fn resolve_flag_variant(
    raw: &str,
    available: &[ServerVariant],
    lang: Lang,
) -> Result<ServerVariant> {
    // 用户向的短名：`--variant modrinth` / `--variant curseforge` 等价于对应
    // 整合包变体。存储与展示仍用完整机器名，别名只降低输入成本，不改变持久化口径。
    let raw = if raw.eq_ignore_ascii_case("modrinth") {
        ServerVariant::ModrinthModpack.as_str()
    } else if raw.eq_ignore_ascii_case("curseforge") {
        ServerVariant::CurseForgeModpack.as_str()
    } else {
        raw
    };
    let parsed = ServerVariant::from_id(raw).map_err(|_| {
        anyhow::Error::from(AppDiagnostic::usage(
            crate::i18n::pick(
                lang,
                format!("未知变体: {raw}"),
                format!("unknown variant: {raw}"),
            ),
            Some(crate::i18n::pick(
                lang,
                format!("可用变体：{}", bootstrap::join_variants(available, lang)),
                format!(
                    "available variants: {}",
                    bootstrap::join_variants(available, lang)
                ),
            )),
        ))
    })?;
    if !available.contains(&parsed) {
        return Err(AppDiagnostic::usage(
            crate::i18n::pick(
                lang,
                format!("暂未支持变体 {raw}"),
                format!("variant not supported yet: {raw}"),
            ),
            Some(crate::i18n::pick(
                lang,
                format!("当前可用：{}", bootstrap::join_variants(available, lang)),
                format!(
                    "currently available: {}",
                    bootstrap::join_variants(available, lang)
                ),
            )),
        )
        .into());
    }
    Ok(parsed)
}

/// 非交互缺省变体：优先 vanilla（历史缺省值），否则取首个可用
fn default_variant(available: &[ServerVariant], lang: Lang) -> Result<ServerVariant> {
    available
        .iter()
        .find(|variant| **variant == ServerVariant::Vanilla)
        .or_else(|| available.first())
        .cloned()
        .ok_or_else(|| {
            anyhow::anyhow!(crate::i18n::pick(
                lang,
                "没有可用的服务端来源（provider 未注册）".to_owned(),
                "no server jar source available (no provider registered)".to_owned(),
            ))
        })
}

/// 交互变体选择：仅列可用；单可用项免提问（不打步骤回显）
///
/// `step` 由调用方给出：本地创建把类型放在第 1 步，远端创建放在第 2 步。
pub(super) fn pick_variant(
    available: &[ServerVariant],
    step: usize,
    printer: Printer,
) -> Result<ServerVariant> {
    if let [only] = available {
        return Ok(only.clone());
    }
    let lang = printer.lang();
    let title = crate::i18n::pick(lang, "服务端类型", "server type");
    prompts::step(printer, step, 3, &title);
    // 标签由 `bootstrap::variant_label` 统一给出，候选与变体一一对应；说明
    // 只影响渲染，不参与过滤与提交值
    let choices: Vec<prompts::ScopedChoice> = available
        .iter()
        .map(|variant| {
            let choice = prompts::ScopedChoice::new(bootstrap::variant_label(variant), false);
            match bootstrap::variant_note(variant, lang) {
                Some(note) => choice.with_suffix(note),
                None => choice,
            }
        })
        .collect();
    // 变体没有「扩展候选」这一层，范围提示永不渲染
    let picked = prompts::select_filter_scoped(
        lang,
        &title,
        &choices,
        prompts::ScopeHint::none(),
        // 只剩一个来源没必要再选一次：调用方在上面已按单可用项直接返回
        prompts::Single::Skip,
    )?;
    bootstrap::variant_from_label(&picked, available)
        .ok_or_else(|| anyhow::anyhow!("无效变体: {picked}"))
}

/// 名称重输：语法由 prompts 校验，重复（本地已有）时警示后重问
///
/// 只查本地注册表：这格是交互预检，候选列表与提示必须立刻出现，不能为一台
/// 离线远端付建连等待。远端 / 全局重名由登记阶段（`ServerRegistry::create`）
/// 兜底——那里才是名称唯一性的判定点。
///
/// `default` 是回车时采用的候选（整合包流程传整合包标题 + 版本号）。
fn prompt_unique_name(
    local_reg: &ServerRegistry,
    default: &str,
    printer: Printer,
) -> Result<String> {
    loop {
        let candidate = prompts::input_name(
            printer.lang(),
            &crate::i18n::pick(printer.lang(), "服务器名称", "server name"),
            default,
        )?;
        match local_reg.get(&candidate) {
            Err(ServerRegistryError::NotFound(_)) => return Ok(candidate),
            Err(err) => return Err(err.into()),
            Ok(_) => printer.print_warning(&crate::i18n::pick(
                printer.lang(),
                format!("名称 {candidate} 已存在，换一个"),
                format!("name {candidate} is taken; pick another"),
            )),
        }
    }
}

/// 工作区就绪：显式选择器早校验；无当前且交互 → 复用 `workspace init` 向导
///
/// 返回 `false` 表示向导未完成（取消 / 未注册），调用方应静默中止（已出提示）。
fn ensure_workspace(selector: Option<&str>, interactive: bool, printer: Printer) -> Result<bool> {
    let store = bootstrap::open_store()?;
    let svc = WorkspaceService::new(store.clone(), store);
    if let Some(sel) = selector {
        svc.resolve(sel)?;
        return Ok(true);
    }
    match svc.current_workspace() {
        Ok(_) => Ok(true),
        Err(WorkspaceError::NoCurrent) if interactive => {
            printer.print_section(&crate::i18n::pick(
                printer.lang(),
                "尚未有工作区，先创建工作区",
                "no workspace yet; create one first",
            ));
            super::workspace::init(&svc, None, None, printer)?;
            if svc.current_workspace().is_ok() {
                Ok(true)
            } else {
                printer.print_section(&crate::i18n::pick(
                    printer.lang(),
                    "工作区未就绪，创建中止（可重新执行 mcsup workspace init / use 后再创建）",
                    "workspace is not ready; aborting (rerun mcsup workspace init / use and retry)",
                ));
                Ok(false)
            }
        }
        Err(err) => Err(err.into()),
    }
}

/// `server create` 的工作区就绪：返回 `None` 表示已提示并中止
fn pick_create_workspace(
    workspace: Option<&str>,
    workspace_name: Option<&str>,
    workspace_dir: Option<&Path>,
    interactive: bool,
    printer: Printer,
) -> Result<Option<String>> {
    match resolve_create_workspace(
        workspace,
        workspace_name,
        workspace_dir,
        interactive,
        printer,
    )? {
        Some(CreateWorkspace::Aborted) => Ok(None),
        Some(CreateWorkspace::Ready { selector, created }) => {
            if created && !ensure_workspace(selector.as_deref(), interactive, printer)? {
                return Ok(None);
            }
            Ok(Some(selector.unwrap_or_default()))
        }
        None => {
            if !ensure_workspace(None, interactive, printer)? {
                return Ok(None);
            }
            // 空串代表「按当前工作区落点」，避免再包一层 Option
            Ok(Some(String::new()))
        }
    }
}

/// `server create` 的工作区解析结果
#[derive(Debug, Clone, PartialEq, Eq)]
enum CreateWorkspace {
    /// 解析完成：`selector` 为空时按当前工作区落点
    Ready {
        /// 传给注册表的选择器（工作区名称）
        selector: Option<String>,
        /// 是否本次新建的（需要再做一次就绪校验）
        created: bool,
    },
    /// 交互向导被取消 / 工作区未就绪
    Aborted,
}

/// `server create` 的工作区解析：名称 / 路径都能定位，不存在就新建
///
/// 规则（用户口径）：
///
/// - `--workspace <名或路径>` 命中已有工作区 → 直接用
/// - 没命中，但给了 `--workspace-dir` / `--workspace-name` → 新建并落进去
/// - 名称命中但路径不一致（或路径命中但名称不一致）→ 用法错误，不静默接管
/// - 非交互下既没命中也没有目录参数 → 用法错误（2），不等待输入
///
/// 返回 `Ok(None)` 表示没给 `--workspace`，按当前工作区处理；
/// [`CreateWorkspace::Ready`] 给出选择器（工作区名称）。
fn resolve_create_workspace(
    workspace: Option<&str>,
    workspace_name: Option<&str>,
    workspace_dir: Option<&Path>,
    interactive: bool,
    printer: Printer,
) -> Result<Option<CreateWorkspace>> {
    // 没给 --workspace 也没给新建参数：完全走既有口径（环境变量 > 当前工作区）
    if workspace.is_none() && workspace_name.is_none() && workspace_dir.is_none() {
        return Ok(None);
    }
    let store = bootstrap::open_store()?;
    let svc = WorkspaceService::new(store.clone(), store);
    let all = svc.list()?;

    // `--workspace-name` 单独给出时也要查名称：名称已注册到别的路径就是矛盾
    // 输入（文档承诺退出码 2），不能等到落库时才以「已存在」的 4 报出来。
    let by_name = match workspace.or(workspace_name) {
        Some(sel) => match resolve_selector(&all, sel) {
            Ok(ws) => Some(ws),
            // `--workspace-name` 的常规意图就是新建，未命中不报错
            Err(WorkspaceError::NotFound(_)) => None,
            Err(err) => return Err(err.into()),
        },
        None => None,
    };
    let by_dir = match workspace_dir {
        Some(dir) => {
            let dir = absolute_path(dir);
            all.iter().find(|ws| ws.path == dir).cloned()
        }
        None => None,
    };

    check_workspace_identity(by_name.as_ref(), by_dir.as_ref(), workspace_dir, printer)?;

    if let Some(ws) = by_name.or(by_dir) {
        if let Some(name) = workspace_name
            && name != ws.name.as_str()
        {
            return Err(AppDiagnostic::usage(
                crate::i18n::pick(
                    printer.lang(),
                    format!(
                        "工作区 {} 已存在，与 --workspace-name {name} 不一致",
                        ws.name.as_str()
                    ),
                    format!(
                        "workspace {} already exists and does not match --workspace-name {name}",
                        ws.name.as_str()
                    ),
                ),
                Some(crate::i18n::pick(
                    printer.lang(),
                    "要用已有工作区就只传 --workspace / --workspace-dir；要新建就换一个名称",
                    "to reuse a workspace pass only --workspace / --workspace-dir; to create one pick another name",
                )),
            )
            .into());
        }
        return Ok(Some(CreateWorkspace::Ready {
            selector: Some(ws.name.as_str().to_owned()),
            created: false,
        }));
    }

    // `--workspace <名> --workspace-dir <路径>` 未命中时，把 `--workspace` 当作名称
    let name = if workspace_name.is_some() {
        workspace_name
    } else if workspace_dir.is_some() {
        workspace.filter(|sel| !sel.contains(['/', '\\']))
    } else {
        None
    };

    // 未命中已有工作区：没有目录 / 名称只能交互建，否则按显式参数新建
    if workspace_dir.is_none() && name.is_none() {
        if !interactive {
            return Err(AppDiagnostic::usage(
                crate::i18n::pick(
                    printer.lang(),
                    format!("工作区 {} 不存在", workspace.unwrap_or("(未指定)")),
                    format!(
                        "workspace {} does not exist",
                        workspace.unwrap_or("(unspecified)")
                    ),
                ),
                Some(crate::i18n::pick(
                    printer.lang(),
                    "非交互模式：带 --workspace-dir <路径> 新建，或先运行 mcsup workspace init",
                    "non-interactive: pass --workspace-dir <path> to create it, or run mcsup workspace init first",
                )),
            )
            .into());
        }
        printer.print_section(&crate::i18n::pick(
            printer.lang(),
            "尚未有可用的工作区，先创建工作区",
            "no workspace yet; create one first",
        ));
        super::workspace::init(&svc, None, None, printer)?;
        return Ok(if let Ok(ws) = svc.current_workspace() {
            Some(CreateWorkspace::Ready {
                selector: Some(ws.name.as_str().to_owned()),
                created: true,
            })
        } else {
            printer.print_section(&crate::i18n::pick(
                printer.lang(),
                "工作区未就绪，创建中止（可重新执行 mcsup workspace init / use 后再创建）",
                "workspace is not ready; aborting (rerun mcsup workspace init / use and retry)",
            ));
            Some(CreateWorkspace::Aborted)
        });
    }

    create_workspace(&svc, workspace_dir, workspace, name, printer)
}

/// 新建并注册工作区，返回按名称定位的选择器
fn create_workspace(
    svc: &WorkspaceService,
    workspace_dir: Option<&Path>,
    workspace: Option<&str>,
    name: Option<&str>,
    printer: Printer,
) -> Result<Option<CreateWorkspace>> {
    let dir = resolve_new_workspace_dir(printer.lang(), workspace_dir, workspace, name)?;
    let ws = match svc.init(&dir, name)? {
        InitOutcome::Created(ws)
        | InitOutcome::Recovered(ws)
        | InitOutcome::MarkerRestored(ws)
        | InitOutcome::AlreadyRegistered(ws) => ws,
    };
    printer.print_section(&crate::i18n::pick(
        printer.lang(),
        format!("已就绪工作区 {} ({})", ws.name.as_str(), ws.path.display()),
        format!(
            "workspace ready: {} ({})",
            ws.name.as_str(),
            ws.path.display()
        ),
    ));
    Ok(Some(CreateWorkspace::Ready {
        selector: Some(ws.name.as_str().to_owned()),
        created: true,
    }))
}

/// 名称与路径必须指向同一个已注册工作区，否则是用户笔误，直接报用法错误
fn check_workspace_identity(
    by_name: Option<&mcsup::domain::workspace::Workspace>,
    by_dir: Option<&mcsup::domain::workspace::Workspace>,
    workspace_dir: Option<&Path>,
    printer: Printer,
) -> Result<()> {
    if let Some(name_hit) = by_name
        && let Some(dir) = workspace_dir
        && !same_path(&name_hit.path, dir)
    {
        return Err(AppDiagnostic::usage(
            crate::i18n::pick(
                printer.lang(),
                format!(
                    "工作区 {} 已注册在 {}，与 --workspace-dir {} 不一致",
                    name_hit.name.as_str(),
                    name_hit.path.display(),
                    absolute_path(dir).display()
                ),
                format!(
                    "workspace {} is registered at {}, which does not match --workspace-dir {}",
                    name_hit.name.as_str(),
                    name_hit.path.display(),
                    absolute_path(dir).display()
                ),
            ),
            Some(crate::i18n::pick(
                printer.lang(),
                "名称与路径必须指向同一个工作区；只保留其中一个再重试",
                "the name and the path must point to the same workspace; keep only one and retry",
            )),
        )
        .into());
    }
    if let (Some(name_hit), Some(dir_hit)) = (by_name, by_dir)
        && name_hit.id != dir_hit.id
    {
        return Err(AppDiagnostic::usage(
            crate::i18n::pick(
                printer.lang(),
                format!(
                    "工作区名称与路径指向不同工作区：{} 在 {}，而 --workspace-dir 指向 {}",
                    name_hit.name.as_str(),
                    name_hit.path.display(),
                    dir_hit.path.display()
                ),
                format!(
                    "the workspace name and --workspace-dir point to different workspaces: {} at {}, but --workspace-dir is {}",
                    name_hit.name.as_str(),
                    name_hit.path.display(),
                    dir_hit.path.display()
                ),
            ),
            Some(crate::i18n::pick(
                printer.lang(),
                "名称与路径必须指向同一个工作区；只保留其中一个再重试",
                "the name and the path must point to the same workspace; keep only one and retry",
            )),
        )
        .into());
    }
    Ok(())
}

/// 两个目录是否指向同一位置（都尽量取物理路径比较）
fn same_path(left: &Path, right: &Path) -> bool {
    let normalize =
        |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| absolute_path(path));
    normalize(left) == normalize(right)
}

/// 新建工作区的目录：`--workspace-dir` > `--workspace` 本身是路径 > 数据目录/名称
fn resolve_new_workspace_dir(
    lang: Lang,
    workspace_dir: Option<&Path>,
    workspace: Option<&str>,
    workspace_name: Option<&str>,
) -> Result<PathBuf> {
    if let Some(dir) = workspace_dir {
        return Ok(absolute_path(dir));
    }
    if let Some(sel) = workspace
        && sel.contains(['/', '\\'])
    {
        return Ok(absolute_path(Path::new(sel)));
    }
    let name = workspace_name.or(workspace).ok_or_else(|| {
        AppDiagnostic::usage(
            crate::i18n::pick(
                lang,
                "新建工作区缺少名称或目录",
                "creating a workspace needs a name or a directory",
            ),
            Some(crate::i18n::pick(
                lang,
                "用 --workspace-dir <路径> 或 --workspace-name <名称> 指定",
                "pass --workspace-dir <path> or --workspace-name <name>",
            )),
        )
    })?;
    // 名称非法时交给 service 的 WorkspaceName::parse 报错，口径只留一份
    let _ = WorkspaceName::parse(name)?;
    Ok(crate::config::platform_data_dir()
        .join("workspaces")
        .join(name))
}

pub(crate) fn link(
    path: &Path,
    name: Option<&str>,
    workspace: Option<&str>,
    origin: Option<&str>,
    printer: Printer,
) -> Result<()> {
    let origin = origin
        .map(mcsup::port::Origin::parse)
        .transpose()
        .map_err(|err| {
            AppDiagnostic::usage(
                crate::i18n::pick(
                    printer.lang(),
                    format!("--origin 取值非法: {}", origin.unwrap_or("")),
                    format!("invalid --origin value: {}", origin.unwrap_or("")),
                ),
                Some(err.to_string()),
            )
        })?;
    if let Some(origin) = &origin
        && !origin.is_local()
    {
        let workspace =
            super::server_remote::remote_workspace_for_origin(origin, workspace, printer)?;
        return super::server_remote::link_remote(
            origin,
            path,
            name,
            workspace.as_deref(),
            printer,
        );
    }
    if origin.is_none()
        && let Some((target_origin, target_ws)) =
            super::server_remote::remote_create_target(workspace, None, None)?
    {
        return super::server_remote::link_remote(
            &target_origin,
            path,
            name,
            Some(&target_ws),
            printer,
        );
    }
    let reg = open_registry()?;
    let selector = workspace_selector(workspace);
    let out = reg.link(path, name, selector.as_deref()).with_context(|| {
        crate::i18n::pick(
            printer.lang(),
            format!("注册服务器目录 {} 失败", path.display()),
            format!("failed to register server directory {}", path.display()),
        )
    })?;
    // 工作区内目录走就地注册（linked=false），外部目录才建符号链接
    printer.print_outcome(
        &if out.server.linked {
            crate::i18n::pick(
                printer.lang(),
                format!(
                    "已链接: {} → {}（目标 {}）",
                    out.server.meta.name,
                    out.server.dir.display(),
                    out.target.display()
                ),
                format!(
                    "linked: {} → {} (target {})",
                    out.server.meta.name,
                    out.server.dir.display(),
                    out.target.display()
                ),
            )
        } else {
            crate::i18n::pick(
                printer.lang(),
                format!(
                    "已注册工作区内目录: {} → {}（未建符号链接）",
                    out.server.meta.name,
                    out.server.dir.display()
                ),
                format!(
                    "registered an in-workspace directory: {} → {} (no symlink)",
                    out.server.meta.name,
                    out.server.dir.display()
                ),
            )
        },
        &CreateRow {
            name: out.server.meta.name.as_str(),
            version: out.server.meta.version.as_str(),
            variant: out.server.meta.variant.as_str(),
            path: out.server.dir.display().to_string(),
            linked: Some(out.server.linked),
        },
    )
}

pub(crate) fn remove(name: &str, purge: bool, printer: Printer) -> Result<()> {
    let reg = open_registry()?;
    // 先看一眼：链接服务器 + purge 会被 service 拒绝，这里提前给出更友好的确认
    let srv = reg.get(name).with_context(|| {
        crate::i18n::pick(
            printer.lang(),
            format!("服务器 {name} 不存在"),
            format!("server {name} does not exist"),
        )
    })?;
    if purge && srv.linked {
        printer.print_warning(&crate::i18n::pick(
            printer.lang(),
            format!("{name} 是链接服务器，--purge 会拒绝执行（目标在工作区外，无法安全删除）"),
            format!(
                "{name} is a linked server; --purge will be refused (its target is outside the workspace and cannot be deleted safely)"
            ),
        ));
        // 仍传给 service，由其拒绝并给出统一错误
    }
    // 删了不可恢复：可交互时问一句，默认不删；`--purge` 是显式指令，不再问；
    // `--yes` 对「是否删盘」「手输名称」两个确认都答「是」
    let purge = if purge || !printer.is_interactive() {
        purge
    } else {
        // 普通注销不删目录，先问「是否连磁盘数据一起删」；回答是后再按删盘的前置校验
        // 拦一次（与 --purge 同一道闸），用户此时尚未确认名称
        let confirmed = prompts::confirm_or_yes(
            printer,
            &crate::i18n::pick(
                printer.lang(),
                format!("删除 {name} ({}) 的磁盘数据?", srv.dir.display()),
                format!(
                    "also delete the on-disk data of {name} ({})?",
                    srv.dir.display()
                ),
            ),
            false,
        )
        .context(crate::i18n::pick(
            printer.lang(),
            "已取消注销",
            "unregister cancelled",
        ))?;
        if confirmed {
            let cwd = std::env::current_dir().context(crate::i18n::pick(
                printer.lang(),
                "获取当前工作目录失败",
                "cannot read the current directory",
            ))?;
            super::lifecycle::lifecycle_service()?.ensure_server_purgeable(name, &cwd)?;
            // 同意删盘后再上一道闸：红色警示 + 手输服务器名称，防误删存档与备份
            printer.print_warning(&crate::i18n::pick(
                printer.lang(),
                format!(
                    "警告: 将永久删除 {name} ({}) 中的所有存档、备份等文件，此操作无法恢复",
                    srv.dir.display()
                ),
                format!(
                    "warning: this permanently deletes every world, backup and file under {name} ({}); it cannot be undone",
                    srv.dir.display()
                ),
            ));
            if !printer.assumes_yes() {
                prompts::confirm_by_name(
                    printer.lang(),
                    &crate::i18n::pick(
                        printer.lang(),
                        format!("输入服务器名称 {name} 以确认删除"),
                        format!("type the server name {name} to confirm deletion"),
                    ),
                    name,
                )?;
            }
        }
        confirmed
    };
    // 终端的工作目录：service 据此拒绝「删掉调用方所在目录」
    let cwd = std::env::current_dir().context(crate::i18n::pick(
        printer.lang(),
        "获取当前工作目录失败",
        "cannot read the current directory",
    ))?;
    if purge {
        // 删盘前置条件先过一次：`--purge` 是显式指令，条件不满足直接报错，
        // 不必等 service 在删除那一刻才拒
        super::lifecycle::lifecycle_service()?.ensure_server_purgeable(name, &cwd)?;
        // 链接服务器不会真删目录，不必退出来
        if !srv.linked {
            super::chdir_out_of(&srv.dir);
        }
    }
    // 删除经 lifecycle 编排：运行中拒绝（存档保护）、cwd 在目录内拒绝，
    // 判定收敛在 service
    let out = super::lifecycle::lifecycle_service()?.remove_server(name, purge, &cwd)?;
    report_removed(&out, purge, printer)
}

/// `server remove` 的结果输出：按「删盘 / 链接 / 请求删盘但目录不在 / 仅注销」分文案
fn report_removed(
    out: &mcsup::service::ServerRemoveOutcome,
    purge: bool,
    printer: Printer,
) -> Result<()> {
    let srv = &out.server;
    let disk_purged = out.disk_purged();
    let human = if disk_purged {
        crate::i18n::pick(
            printer.lang(),
            format!("已删除并注销: {}", srv.meta.name),
            format!("deleted and unregistered: {}", srv.meta.name),
        )
    } else if srv.linked {
        crate::i18n::pick(
            printer.lang(),
            format!("已移除链接并注销: {}（目标目录保留）", srv.meta.name),
            format!(
                "link removed and unregistered: {} (target directory kept)",
                srv.meta.name
            ),
        )
    } else if purge {
        // 请求了删盘但目录本就不在：不能说「已删除」，用户会以为删掉了存档
        crate::i18n::pick(
            printer.lang(),
            format!("已注销（磁盘数据本就不存在）: {}", srv.meta.name),
            format!("unregistered (no on-disk data existed): {}", srv.meta.name),
        )
    } else {
        crate::i18n::pick(
            printer.lang(),
            format!("已注销（磁盘数据保留）: {}", srv.meta.name),
            format!("unregistered (on-disk data kept): {}", srv.meta.name),
        )
    };
    printer.print_outcome(
        &human,
        &RemoveJson {
            name: srv.meta.name.as_str().to_owned(),
            path: srv.dir.display().to_string(),
            purged: purge,
            disk_purged,
            linked: srv.linked,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use mcsup::domain::server::meta::ServerName;

    /// 整合包默认名：标题 + 简洁版本，收敛为合法名称
    #[test]
    fn default_server_name_uses_title_and_short_version() {
        // CurseForge 的 version_number 是文件名：去 .zip、取最后一段带数字的版本，
        // 不重复标题
        assert_eq!(
            default_server_name("RLCraft", "RLCraft 1.12.2 - Release v2.9.3.zip"),
            "RLCraft-v2-9-3"
        );
        assert_eq!(
            default_server_name("Better MC [FORGE] BMC4", "BMC4 [FORGE] 1.20.1 v63 HF.zip"),
            "Better-MC-FORGE-BMC4-v63"
        );
        // Modrinth 的干净版本号原样保留
        assert_eq!(
            default_server_name("Fabulously Optimized", "14.1.1"),
            "Fabulously-Optimized-14-1-1"
        );
        // 版本为空 / 无数字片段 → 只用标题
        assert_eq!(default_server_name("RLCraft", ""), "RLCraft");
        assert_eq!(default_server_name("RLCraft", "Release"), "RLCraft");
        // 全非法标题 → server
        assert_eq!(default_server_name("[]", ""), "server");
        // 结果必然能通过 domain 名称校验
        assert!(ServerName::parse(&default_server_name("Prominence™ II", "2.0")).is_ok());
    }

    /// 新建工作区目录：显式目录优先；`--workspace` 是路径时按路径；
    /// 否则落在数据目录下的 workspaces/<名称>
    #[test]
    fn new_workspace_dir_prefers_explicit_dir_then_path_then_name() {
        let explicit = Path::new("/tmp/ws-explicit");
        assert_eq!(
            resolve_new_workspace_dir(Lang::Zh, Some(explicit), Some("other"), Some("named"))
                .expect("explicit"),
            absolute_path(explicit)
        );
        assert_eq!(
            resolve_new_workspace_dir(Lang::Zh, None, Some("/tmp/ws-path"), None).expect("path"),
            absolute_path(Path::new("/tmp/ws-path"))
        );
        assert_eq!(
            resolve_new_workspace_dir(Lang::Zh, None, None, Some("named")).expect("name"),
            crate::config::platform_data_dir()
                .join("workspaces")
                .join("named")
        );
    }

    /// 无目录、无名称时无法推导新建位置，必须报用法错误（2）
    #[test]
    fn new_workspace_dir_without_input_is_usage_error() {
        let err = resolve_new_workspace_dir(Lang::Zh, None, None, None).expect_err("缺名称/目录");
        assert_eq!(crate::output::exit_code_of(&err), 2);
    }

    #[test]
    fn resolve_flag_variant_gates_by_capability_with_usage_exit() {
        let available = vec![ServerVariant::Vanilla];
        assert_eq!(
            resolve_flag_variant("vanilla", &available, Lang::Zh).expect("可用变体"),
            ServerVariant::Vanilla
        );

        // 名字非法（含路径分隔符）→ 用法错误（2），并列出可用变体（help 经
        // miette 渲染携带）
        let unknown = resolve_flag_variant("../evil", &available, Lang::Zh).expect_err("未知变体");
        assert_eq!(crate::output::exit_code_of(&unknown), 2);
        let msg = unknown.to_string();
        assert!(msg.contains("未知变体"), "{msg}");
        let rendered = format!(
            "{:?}",
            miette::Report::new(unknown.downcast::<AppDiagnostic>().expect("usage 诊断"))
        );
        assert!(rendered.contains("vanilla"), "{rendered}");

        // 名字合法但未注册 provider → 同判用法错误（2），文案区分。
        // `paper` 是内置名，`paperx` 是合法第三方名：两者都走这一分支
        for raw in ["paper", "paperx"] {
            let unsupported = resolve_flag_variant(raw, &available, Lang::Zh).expect_err("未支持");
            assert_eq!(crate::output::exit_code_of(&unsupported), 2);
            let msg = unsupported.to_string();
            assert!(msg.contains("暂未支持"), "{msg}");
            let rendered = format!(
                "{:?}",
                miette::Report::new(unsupported.downcast::<AppDiagnostic>().expect("usage 诊断"))
            );
            assert!(rendered.contains("vanilla"), "{rendered}");
        }
    }

    /// 第三方变体：名字合法且已注册来源时可以通过 `--variant` 指定
    ///
    /// 这是 `Custom` 变体在设计上的唯一用途——宿主注册了来源，入口就必须能
    /// 指名它。用 `parse`（只认内置名）做第一级判定时这里会失败。
    #[test]
    fn resolve_flag_variant_accepts_registered_custom_variant() {
        let custom = ServerVariant::from_id("acme-server").expect("合法第三方名");
        let available = vec![ServerVariant::Vanilla, custom.clone()];
        assert_eq!(
            resolve_flag_variant("acme-server", &available, Lang::Zh).expect("已注册"),
            custom
        );
    }

    /// 空名与首尾空白都在领域层被拒（`VariantId` 不隐式 trim）
    ///
    /// 静默 trim 会让 `--variant " paper"` 与 `paper` 变成同一个变体的两种写法，
    /// 存储里读回来就分不清用户原本敲了什么。内部空格不受影响。
    #[test]
    fn resolve_flag_variant_does_not_trim_names() {
        let available = vec![ServerVariant::Vanilla];
        for raw in ["", " ", "\t", "vanilla ", " vanilla"] {
            let err = resolve_flag_variant(raw, &available, Lang::Zh).expect_err("应被拒");
            assert!(err.to_string().contains("未知变体"), "{raw:?}: {err}");
        }
        // 内部空格是名字的一部分，不是首尾空白
        let err = resolve_flag_variant("acme server", &available, Lang::Zh).expect_err("未注册");
        assert!(err.to_string().contains("暂未支持"), "{err}");
    }

    #[test]
    fn default_variant_prefers_vanilla_then_first_available() {
        assert_eq!(
            default_variant(&[ServerVariant::Vanilla, ServerVariant::Paper], Lang::Zh)
                .expect("默认"),
            ServerVariant::Vanilla
        );
        assert_eq!(
            default_variant(&[ServerVariant::Paper, ServerVariant::Fabric], Lang::Zh)
                .expect("首个"),
            ServerVariant::Paper
        );
        assert!(
            default_variant(&[], Lang::Zh)
                .expect_err("空能力集必须报错")
                .to_string()
                .contains("provider")
        );
    }

    /// `--variant modrinth` 是整合包的短名别名，存储仍用 `modrinth-modpack`
    #[test]
    fn modrinth_alias_resolves_to_modpack_variant() {
        let available = vec![ServerVariant::Vanilla, ServerVariant::ModrinthModpack];
        for raw in ["modrinth", "MODRINTH", "modrinth-modpack"] {
            assert_eq!(
                resolve_flag_variant(raw, &available, Lang::Zh).expect(raw),
                ServerVariant::ModrinthModpack
            );
        }
        // 未注册时别名同样走「暂未支持」，不静默失败
        assert!(resolve_flag_variant("modrinth", &[], Lang::Zh).is_err());
    }

    /// `--variant curseforge` 是 `CurseForge` 整合包的短名别名
    #[test]
    fn curseforge_alias_resolves_to_modpack_variant() {
        let available = vec![ServerVariant::Vanilla, ServerVariant::CurseForgeModpack];
        for raw in ["curseforge", "CURSEFORGE", "curseforge-modpack"] {
            assert_eq!(
                resolve_flag_variant(raw, &available, Lang::Zh).expect(raw),
                ServerVariant::CurseForgeModpack
            );
        }
        assert!(is_modpack_flag("curseforge"));
        assert!(is_curseforge_modpack_flag("curseforge"));
        assert!(!is_curseforge_modpack_flag("modrinth"));
    }

    /// 展示标签由 `bootstrap::variant_label` 统一给出，并能回映变体
    #[test]
    fn variant_label_round_trips_and_unknown_is_none() {
        let available = vec![ServerVariant::Vanilla, ServerVariant::Fabric];
        let fabric = bootstrap::variant_label(&ServerVariant::Fabric);
        assert_eq!(
            bootstrap::variant_from_label(&fabric, &available),
            Some(ServerVariant::Fabric)
        );
        assert_eq!(
            bootstrap::variant_from_label("fabric", &available),
            Some(ServerVariant::Fabric),
            "展示标签就是名字本身，`as_str` 直接命中"
        );
        assert_eq!(bootstrap::variant_from_label("paper", &available), None);
    }
}
