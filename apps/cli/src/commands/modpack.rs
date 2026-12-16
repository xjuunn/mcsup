//! `server create --variant modrinth-modpack` 的整合包选择与布置
//!
//! 这个模块只服务「按整合包建服务端」这一条路径，因此不对外暴露子命令。
//! 流程：
//!
//! 1. 打开即展示整合包默认列表（上游按下载量排序），输入框与列表同屏；
//!    输入关键字回车即按关键词远端搜索
//! 2. 展示所选整合包的详情（标题、作者、加载器、MC 版本、下载量、简介、来源页）
//! 3. 选版本（默认只列正式版）
//! 4. 返回清单里的 MC 版本与版本 ID，交给 `server create` 落库
//! 5. 创建后由 [`install_modpack`] 完成「取回 → 装加载器 → 铺 overrides → 装文件」
//!
//! # 回显
//!
//! 搜索、取详情、下载都是网络操作：每一步都有 spinner，下载阶段切进度条。
//! `--output json` 下全部隐藏。

use crate::bootstrap;
use crate::diagnostic::AppDiagnostic;
use crate::output::Printer;
use crate::progress::{BarSink, TaskSpinner};
use crate::prompts::{
    Backable, EnterMode, ScopeHint, ScopedChoice, Single, next_page, prev_page,
    select_filter_backable, with_pagers,
};
use anyhow::{Context, Result};
use mcsup::domain::server::variant::ServerVariant;
use mcsup::port::CancellationToken;
use mcsup::port::modpack::{ModpackDetail, ModpackQuery, ModpackSource, ModpackVersion};
use mcsup::service::ModpackInstallOptions;
use std::path::Path;

use super::mod_review::file_name;

/// 已选定的整合包
#[derive(Debug, Clone)]
pub(crate) struct PickedModpack {
    /// 整合包来源名（`install_modpack` 据此回到同一来源）
    pub source: &'static str,
    /// 项目 ID
    pub project_id: String,
    /// 项目标题
    pub title: String,
    /// 版本 ID
    pub version_id: String,
    /// 版本号
    pub version_number: String,
    /// 清单声明的 MC 版本
    pub minecraft: String,
    /// 清单加载器对应的服务端变体
    ///
    /// 注册表存这个而不是 `modrinth-modpack`：之后 `server install` 要按变体
    /// 找核心来源，`modrinth-modpack` 本身没有可下载的核心。
    pub variant: ServerVariant,
    /// 已取回的本地 `.mrpack` 路径；`None` 表示暂存已被清理，布置时重新下载
    ///
    /// `server create` 为拿 MC 版本必须先把包取回来一次。把它留着传给布置
    /// 阶段，整包就只下一次；丢掉它等于在慢链路上白等一遍。
    pub archive: Option<std::path::PathBuf>,
}

/// 每页整合包数量
const PAGE_SIZE: u32 = 20;

/// 向导状态
///
/// 显式状态机而非嵌套循环：每一步只回答「按 Esc 回到哪」，返回路径因此是
/// 可见的、可测试的，不会因为嵌套层次变深而漏掉某个返回分支。
#[derive(Debug, Clone, PartialEq, Eq)]
enum Wizard {
    /// 浏览一页结果；`keyword` 为空即上游默认推荐列表
    Results { keyword: Option<String>, page: u32 },
    /// 已选定整合包：详情与版本列表在同一屏（Esc 回到结果页）
    Modpack {
        id: String,
        keyword: Option<String>,
        page: u32,
    },
}

/// 向导起点：直接展示来源的默认列表
///
/// 上游在**没有关键词**时返回自己的默认列表（Modrinth 按下载量排序），
/// 输入框与列表同屏：不输关键字就是推荐列表，输入后回车转成搜索结果。
fn initial_state() -> Wizard {
    Wizard::Results {
        keyword: None,
        page: 0,
    }
}

/// 选择整合包：浏览 / 搜索 → 结果 → 详情并选版本
///
/// 交互路径由 [`Wizard`] 驱动，Esc 逐级返回；`--modpack` 给出项目时跳过
/// 搜索与详情，直接选版本。非交互模式必须用 `--modpack` 指定项目，否则
/// 没有任何可自动选择的信息。
///
/// `version_hint` 来自 `--version`：给出时只按它挑版本，不进入交互选择
/// （脚本场景需要可复现）。
///
/// # Errors
///
/// 上游失败、没有整合包、没有版本，或用户在搜索步取消时返回错误
pub(crate) async fn pick_modpack(
    project_hint: Option<&str>,
    version_hint: Option<&str>,
    source_hint: Option<&str>,
    printer: Printer,
) -> Result<PickedModpack> {
    let service = bootstrap::modpack_service()?;
    // 来源只在这里解析一次：搜索、详情、版本、布置都沿用它，避免中途换源。
    let source = service.select_source(source_hint).map_err(|err| {
        if let Some(name) = source_hint {
            anyhow::Error::from(AppDiagnostic::usage(
                crate::i18n::pick(
                    printer.lang(),
                    format!("未知整合包来源: {name}"),
                    format!("unknown modpack source: {name}"),
                ),
                Some(crate::i18n::pick(
                    printer.lang(),
                    format!("可用来源: {}", service.source_names().join(", ")),
                    format!("available sources: {}", service.source_names().join(", ")),
                )),
            ))
        } else {
            anyhow::Error::from(err)
        }
    })?;
    if let Some(project) = project_hint {
        return pick_by_project(&service, source.as_ref(), project, version_hint, printer).await;
    }
    if !printer.is_interactive() {
        // 缺必选参数：用法错误（2），与 clap 的参数判定同级
        return Err(AppDiagnostic::usage(
            crate::i18n::pick(
                printer.lang(),
                "非交互模式请用 --modpack 指定整合包".to_owned(),
                "use --modpack to pick a modpack in non-interactive mode".to_owned(),
            ),
            Some(crate::i18n::pick(
                printer.lang(),
                "mcsup server create <name> --modpack <ID> [--source curseforge]".to_owned(),
                "mcsup server create <name> --modpack <ID> [--source curseforge]".to_owned(),
            )),
        )
        .into());
    }
    run_wizard(&service, source.as_ref(), version_hint, printer).await
}

/// 显式给了 `--modpack`：跳过搜索，直接取详情与版本
async fn pick_by_project(
    service: &mcsup::service::ModpackService,
    source: &dyn ModpackSource,
    project: &str,
    version_hint: Option<&str>,
    printer: Printer,
) -> Result<PickedModpack> {
    // 详情与版本一起取回、取完再打印：分两次取会让详情先上屏，随后才出现
    // 版本选择，看起来闪一下。
    let lang = printer.lang();
    let spinner = TaskSpinner::new(
        crate::i18n::pick(
            lang,
            format!("获取 {project} 详情与版本"),
            format!("fetching details and versions of {project}"),
        ),
        printer.is_human(),
    );
    let (detail, versions) = tokio::join!(source.detail(project), source.versions(project));
    spinner.finish();
    let detail = detail.context(crate::i18n::pick(
        lang,
        "获取整合包详情失败",
        "failed to fetch modpack details",
    ))?;
    let versions = versions.context(crate::i18n::pick(
        lang,
        "获取整合包版本失败",
        "failed to fetch modpack versions",
    ))?;
    print_detail(&detail, printer)?;
    let title = detail.summary.title.clone();
    let version = match version_hint {
        Some(hint) => versions
            .into_iter()
            .find(|version| version.id == hint || version.version_number == hint)
            .ok_or_else(|| version_missing(printer.lang(), project, hint))?,
        None if printer.is_interactive() => {
            // 选版本 → 确认 → （否认则回到选版本）：确认之前不下载任何东西
            loop {
                let picked = pick_version(&versions, printer)?;
                if confirm_install(printer.lang(), &title, &picked)? {
                    break picked;
                }
            }
        }
        None => versions
            .iter()
            .find(|version| version.is_release())
            .or_else(|| versions.first())
            .cloned()
            .ok_or_else(|| no_available_version(printer.lang()))?,
    };
    finish_pick(service, source, project, &title, version, printer).await
}

/// 交互向导主循环：状态转移全部集中在这里
async fn run_wizard(
    service: &mcsup::service::ModpackService,
    source: &dyn ModpackSource,
    version_hint: Option<&str>,
    printer: Printer,
) -> Result<PickedModpack> {
    let mut state = initial_state();
    loop {
        state = match state {
            Wizard::Results { keyword, page } => {
                match browse_results(source, keyword.as_deref(), page, printer).await? {
                    // 搜索结果页按 Esc：回到推荐列表，而不是退出整个命令
                    Browse::Back if keyword.is_some() => Wizard::Results {
                        keyword: None,
                        page: 0,
                    },
                    // 推荐列表本身再按 Esc：没有上一层可选，取消本次创建
                    Browse::Back => return Err(AppDiagnostic::cancelled().into()),
                    Browse::Search(next) => Wizard::Results {
                        keyword: Some(next),
                        page: 0,
                    },
                    Browse::Page(next) => Wizard::Results {
                        keyword,
                        page: next,
                    },
                    Browse::Pick(id) => Wizard::Modpack { id, keyword, page },
                }
            }
            Wizard::Modpack { id, keyword, page } => {
                // 详情与版本同屏：两者一起取回、一起呈现，打印完详情紧接着就是
                // 版本选择；先打印再取版本会让简介和版本列表分两次出现。
                let lang = printer.lang();
                let spinner = TaskSpinner::new(
                    crate::i18n::pick(
                        lang,
                        format!("获取 {id} 详情与版本"),
                        format!("fetching details and versions of {id}"),
                    ),
                    printer.is_human(),
                );
                let (detail, versions) = tokio::join!(source.detail(&id), source.versions(&id));
                spinner.finish();
                let detail = detail.context(crate::i18n::pick(
                    lang,
                    "获取整合包详情失败",
                    "failed to fetch modpack details",
                ))?;
                let versions = versions.context(crate::i18n::pick(
                    lang,
                    "获取整合包版本失败",
                    "failed to fetch modpack versions",
                ))?;
                print_detail(&detail, printer)?;
                let title = detail.summary.title.clone();

                // `--version` 已指定则直接取；否则逐版选择（Esc 回结果页）。
                // 选完必须确认：否认就回到同一个整合包的版本选择，Esc 才返回。
                let picked = if let Some(hint) = version_hint {
                    versions
                        .into_iter()
                        .find(|version| version.id == hint || version.version_number == hint)
                        .ok_or_else(|| version_missing(printer.lang(), &id, hint))?
                } else {
                    let mut chosen = None;
                    loop {
                        let Some(version) = pick_version_backable(printer.lang(), &versions)?
                        else {
                            break;
                        };
                        if confirm_install(printer.lang(), &title, &version)? {
                            chosen = Some(version);
                            break;
                        }
                    }
                    let Some(version) = chosen else {
                        state = Wizard::Results { keyword, page };
                        continue;
                    };
                    version
                };
                return finish_pick(service, source, &id, &title, picked, printer).await;
            }
        };
    }
}

/// 浏览一页结果后用户的去向
enum Browse {
    /// Esc：搜索结果页回到推荐列表；推荐列表本身由调用方决定是否取消
    Back,
    /// 输入了关键词：按它重新搜索第一页
    Search(String),
    /// 翻到第 `page` 页
    Page(u32),
    /// 选中某个整合包
    Pick(String),
}

/// 拉取并展示一页结果，返回用户去向
async fn browse_results(
    source: &dyn ModpackSource,
    keyword: Option<&str>,
    page: u32,
    printer: Printer,
) -> Result<Browse> {
    let offset = page.saturating_mul(PAGE_SIZE);
    let mut query = ModpackQuery::new().page(offset, PAGE_SIZE);
    if let Some(keyword) = keyword {
        query = query.keyword(keyword);
    }
    let lang = printer.lang();
    let spinner = TaskSpinner::new(
        crate::i18n::pick(
            lang,
            match keyword {
                Some(keyword) => format!("搜索整合包「{keyword}」"),
                None => "浏览整合包".to_owned(),
            },
            match keyword {
                Some(keyword) => format!("searching modpacks \"{keyword}\""),
                None => "browsing modpacks".to_owned(),
            },
        ),
        printer.is_human(),
    );
    let search = source.search(&query).await;
    spinner.finish();
    let search = search.context(crate::i18n::pick(
        lang,
        "搜索整合包失败",
        "modpack search failed",
    ))?;

    let hits: Vec<ScopedChoice> = search
        .hits
        .iter()
        .map(|hit| {
            ScopedChoice::new(format!("{} · {}", hit.title, hit.id), false)
                .with_prefix(hit.id.clone())
                .with_display(hit.title.clone())
        })
        .collect();
    let choices = with_pagers(hits, search.offset, search.total, page, lang);

    // 0 条也要进入选择器：空列表 + Esc 返回上一级，而不是让整个命令退出。
    let label = results_label(lang, keyword, search.total, page);
    // 搜索结果页的 Esc 回到推荐列表；推荐列表本身按 Esc 取消本次创建。
    let esc_help = if keyword.is_some() {
        crate::i18n::pick(
            printer.lang(),
            "返回推荐列表",
            "goes back to recommendations",
        )
    } else {
        crate::i18n::pick(printer.lang(), "取消", "cancels")
    };
    // 列表只是推荐 / 上一页结果：回车不拿它做局部校验，而是按输入远端搜索
    match select_filter_backable(
        printer.lang(),
        &label,
        &choices,
        no_scope(),
        &esc_help,
        EnterMode::Search,
        // 结果页只是入口列表：唯一命中时直接进详情，不额外消耗一次回车
        Single::Skip,
    )? {
        Backable::Back => Ok(Browse::Back),
        Backable::Search(keyword) => Ok(Browse::Search(keyword)),
        Backable::Picked(picked) if picked == next_page(lang) => {
            Ok(Browse::Page(page.saturating_add(1)))
        }
        Backable::Picked(picked) if picked == prev_page(lang) => {
            Ok(Browse::Page(page.saturating_sub(1)))
        }
        Backable::Picked(picked) => extract_id(&picked).map(Browse::Pick).ok_or_else(|| {
            anyhow::anyhow!(crate::i18n::pick(
                lang,
                format!("无效选择: {picked}"),
                format!("invalid choice: {picked}"),
            ))
        }),
    }
}

/// 结果页标题：0 条时说明没有匹配，其余显示页码与总数
///
/// 标题同时是输入行的前缀：有关键词时带上它，让用户一眼看到当前列表
/// 是按什么搜出来的；写「搜索」而不是「选择」，提示这一行是搜索框。
fn results_label(
    lang: crate::locale::Lang,
    keyword: Option<&str>,
    total: u64,
    page: u32,
) -> String {
    if total == 0 {
        return match keyword {
            Some(keyword) => crate::i18n::pick(
                lang,
                format!("搜索整合包「{keyword}」 · 没有匹配结果"),
                format!("search modpacks \"{keyword}\" · no matches"),
            ),
            None => crate::i18n::pick(
                lang,
                "搜索整合包 · 没有可用的整合包".to_owned(),
                "search modpacks · no modpacks available".to_owned(),
            ),
        };
    }
    match keyword {
        Some(keyword) => crate::i18n::pick(
            lang,
            format!(
                "搜索整合包「{keyword}」 · 第 {} 页 · 共 {total} 个结果",
                page + 1
            ),
            format!(
                "search modpacks \"{keyword}\" · page {} · {total} result(s)",
                page + 1
            ),
        ),
        None => crate::i18n::pick(
            lang,
            format!("搜索整合包 · 第 {} 页 · 共 {total} 个", page + 1),
            format!("search modpacks · page {} · {total} total", page + 1),
        ),
    }
}

/// 无范围切换时的占位提示
const fn no_scope() -> ScopeHint {
    ScopeHint {
        show_all: "",
        show_default: "",
    }
}

/// 取回清单拿到 MC 版本，组装 [`PickedModpack`]
///
/// 清单里的 MC 版本只有下载并解析后才拿得到，而注册表需要在创建时就知道它，
/// 因此这里先做一次「取回 + 读清单」；真正的布置发生在 `server create` 落库
/// 之后，用同一份版本重新取回（本地缓存命中时不重复下载）。
async fn finish_pick(
    service: &mcsup::service::ModpackService,
    source: &dyn ModpackSource,
    project: &str,
    title: &str,
    version: ModpackVersion,
    printer: Printer,
) -> Result<PickedModpack> {
    // 取回 `.mrpack` 是网络下载：版本选定后到「服务器已创建」之间若没有回显，
    // 用户会以为卡死。spinner 覆盖解析与建连，首字节到达后接管为进度条。
    //
    // 模组包名 + 版本很长，放进进度条前缀会挤占/换行；spinner 阶段照常显示，
    // 进度条接管时移到上一行，栏内只保留固定短标签。
    let lang = printer.lang();
    let detail = crate::i18n::pick(
        lang,
        format!("取回整合包 {title} {}", version.version_number),
        format!("fetching modpack {title} {}", version.version_number),
    );
    let spinner = TaskSpinner::new(detail.clone(), printer.is_human());
    let sink = BarSink::new(spinner.handle(), crate::i18n::pick(lang, "取回", "fetch"))
        .with_detail(detail);
    let prepared = service
        .prepare(
            project,
            ModpackInstallOptions::new(std::env::temp_dir().as_path())
                .source(source.name())
                .version(&version.id)
                // 只为拿 MC 版本 / 加载器：CurseForge 的成员补全留到真正布置时
                .metadata_only()
                .progress(&sink),
            &CancellationToken::new(),
        )
        .await
        .context(crate::i18n::pick(
            lang,
            "读取整合包清单失败",
            "failed to read the modpack manifest",
        ))?;
    spinner.finish();
    let minecraft = prepared
        .minecraft_version()
        .map_err(|err| anyhow::anyhow!(err.to_string()))?
        .to_owned();
    let variant = prepared
        .require_loader()
        .map_err(|err| anyhow::anyhow!(err.to_string()))?;
    // 归档留着给布置阶段复用：丢掉它就要为同一个 `.mrpack` 再付一次整包下载。
    // 暂存目录在系统临时目录下，布置完成后由 install_modpack 清理。
    let archive = prepared.archive_path.clone();
    Ok(PickedModpack {
        source: source.name(),
        project_id: prepared.resolved.project_id,
        title: title.to_owned(),
        version_id: prepared.resolved.version_id,
        version_number: prepared.resolved.version_number,
        minecraft,
        variant,
        archive: Some(archive),
    })
}

/// 从 `标题 · ID` 里取回 ID
///
/// ID 由本模块拼在最后，因此从**最后一个**分隔符切；标题里出现同样
/// 分隔符也不会切错。拿不到就返回 `None`，由调用方报无效选择。
fn extract_id(label: &str) -> Option<String> {
    let (_, id) = label.rsplit_once(" · ")?;
    (!id.is_empty()).then(|| id.to_owned())
}

/// 整合包详情的 JSON 形状
#[derive(serde::Serialize)]
struct DetailJson<'a> {
    id: &'a str,
    slug: Option<&'a str>,
    title: &'a str,
    author: Option<&'a str>,
    loaders: &'a [String],
    game_versions: &'a [String],
    downloads: u64,
    license: Option<&'a str>,
    page_url: &'a str,
    source: &'a str,
}

/// 详情字段：标签 + 值，顺序即展示顺序
///
/// 可选字段（slug / 作者 / 许可证）缺省时不占行。
fn detail_rows(lang: crate::locale::Lang, detail: &ModpackDetail) -> Vec<(&'static str, String)> {
    let summary = &detail.summary;
    let mut rows = vec![
        (
            crate::i18n::text(lang, "标题", "title"),
            summary.title.clone(),
        ),
        ("ID", summary.id.clone()),
    ];
    if let Some(slug) = summary.slug.as_deref() {
        rows.push(("slug", slug.to_owned()));
    }
    if let Some(author) = summary.author.as_deref() {
        rows.push((crate::i18n::text(lang, "作者", "author"), author.to_owned()));
    }
    rows.push((
        crate::i18n::text(lang, "加载器", "loaders"),
        summary.loaders.join(", "),
    ));
    rows.push((
        crate::i18n::text(lang, "游戏版本", "game versions"),
        join_versions(lang, &summary.game_versions),
    ));
    rows.push((
        crate::i18n::text(lang, "下载量", "downloads"),
        summary.downloads.to_string(),
    ));
    if let Some(license) = summary.license.as_deref() {
        rows.push((
            crate::i18n::text(lang, "许可证", "license"),
            license.to_owned(),
        ));
    }
    rows.push((
        crate::i18n::text(lang, "来源", "source"),
        detail.source_name.to_owned(),
    ));
    rows.push((
        crate::i18n::text(lang, "页面", "page"),
        detail.page_url.clone(),
    ));
    rows.push((
        crate::i18n::text(lang, "简介", "description"),
        summary.description.clone(),
    ));
    rows
}

/// 展示整合包详情
///
/// 人类可读模式按「标签列 + 值列」对齐输出，不画表格边框：版本选择紧接在
/// 同一屏出现，边框只会挤占宽度。
fn print_detail(detail: &ModpackDetail, printer: Printer) -> Result<()> {
    if printer.is_human() {
        printer.print_section(&crate::output::render_fields(&detail_rows(
            printer.lang(),
            detail,
        )));
        return Ok(());
    }
    let summary = &detail.summary;
    // JSON：输出详情对象，供脚本读取
    let payload = DetailJson {
        id: &summary.id,
        slug: summary.slug.as_deref(),
        title: &summary.title,
        author: summary.author.as_deref(),
        loaders: &summary.loaders,
        game_versions: &summary.game_versions,
        downloads: summary.downloads,
        license: summary.license.as_deref(),
        page_url: &detail.page_url,
        source: detail.source_name,
    };
    printer.print_outcome("", &payload)
}

/// 版本列表里展示的版本号上限（防止终端刷屏）
const VERSION_SHOW_LIMIT: usize = 60;

/// 候选版本：正式版优先，正式版不存在时用全部；带服务端归档的排前面
///
/// 顺序会直接影响默认选中项：最新正式版可能只有客户端包，排到有服务端
/// 归档的版本之后，避免非交互建站默认装错。
fn version_pool(versions: &[ModpackVersion]) -> Vec<&ModpackVersion> {
    let releases: Vec<&ModpackVersion> = versions.iter().filter(|v| v.is_release()).collect();
    let mut pool: Vec<&ModpackVersion> = if releases.is_empty() {
        versions.iter().collect()
    } else {
        releases
    };
    pool.sort_by_key(|version| !version.has_server_file);
    pool
}

/// 「整合包没有这个版本」：资源不存在（3）
///
/// 用户给了错的版本号，重试同一个请求不会成功，因此不能落通用失败 1。
fn version_missing(lang: crate::locale::Lang, project: &str, hint: &str) -> AppDiagnostic {
    AppDiagnostic::not_found(
        crate::i18n::pick(
            lang,
            format!("整合包 {project} 没有版本 {hint}"),
            format!("modpack {project} has no version {hint}"),
        ),
        Some(crate::i18n::pick(
            lang,
            "去掉 --version 查看全部可用版本".to_owned(),
            "drop --version to list the available versions".to_owned(),
        )),
    )
}

/// 「该整合包没有可用版本」：资源不存在（3）
///
/// 两个选版本入口共用一份，避免像原来那样各自 `bail!` 一次——那种写法没有
/// `kind()` 也没有 `category()`，会静默退化成通用失败 1。
fn no_available_version(lang: crate::locale::Lang) -> AppDiagnostic {
    AppDiagnostic::not_found(
        crate::i18n::pick(lang, "该整合包没有可用版本", "no versions available"),
        Some(crate::i18n::pick(
            lang,
            "换一个整合包，或稍后再试".to_owned(),
            "try another modpack or retry later".to_owned(),
        )),
    )
}

/// 选版本：默认只列正式版，选不到再放开测试版
///
/// 即使只有一个候选也照常提问：这一步之后就要下载几百 MB，不能让用户
/// 「没看见版本号就开始装」。
fn pick_version(versions: &[ModpackVersion], printer: Printer) -> Result<ModpackVersion> {
    let lang = printer.lang();
    if versions.is_empty() {
        return Err(no_available_version(lang).into());
    }
    let pool = version_pool(versions);
    let shown: Vec<&ModpackVersion> = pool.iter().take(VERSION_SHOW_LIMIT).copied().collect();
    let choices: Vec<ScopedChoice> = shown
        .iter()
        .map(|version| ScopedChoice::new(version_label(lang, version), false))
        .collect();
    let picked = crate::prompts::select_filter_scoped(
        lang,
        &crate::i18n::pick(lang, "选择整合包版本", "choose a modpack version"),
        &choices,
        no_scope(),
        // 只有一版也要选：选中之后就要下载，不能让用户没看见版本号就开始
        Single::Ask,
    )?;
    shown
        .into_iter()
        .find(|version| version_label(lang, version) == picked)
        .cloned()
        .ok_or_else(|| {
            anyhow::anyhow!(crate::i18n::pick(
                lang,
                format!("无效选择: {picked}"),
                format!("invalid choice: {picked}"),
            ))
        })
}

/// 安装前确认：整合包动辄几百 MB，选中版本后必须再确认一次才下载
///
/// 默认「是」（用户已经选到这一步，回车即继续）；返回 `false` 表示回到
/// 版本选择，不下载任何东西。
fn confirm_install(
    lang: crate::locale::Lang,
    title: &str,
    version: &ModpackVersion,
) -> Result<bool> {
    crate::prompts::confirm_yes(
        lang,
        &crate::i18n::pick(
            lang,
            format!(
                "用 {} {} 创建服务端并下载整合包？",
                title, version.version_number
            ),
            format!(
                "create the server from {} {} and download the modpack?",
                title, version.version_number
            ),
        ),
        true,
    )
}

/// 版本列表里的一行展示
fn version_label(lang: crate::locale::Lang, version: &ModpackVersion) -> String {
    let mut label = format!(
        "{} · {} · MC {} · {}",
        version.version_number,
        version.channel,
        join_versions(lang, &version.game_versions),
        version.loaders.join(",")
    );
    if version.has_server_file {
        label.push_str(&crate::i18n::pick(lang, " · 服务端", " · server"));
    }
    label
}

/// 交互选版本，Esc 返回 `None` 表示回到详情页
///
/// 与 [`pick_version`] 同一套候选口径（优先正式版、最多展示
/// [`VERSION_SHOW_LIMIT`] 项），区别只在 Esc 的语义。单候选也照常提问：
/// 选中之后就要下载，用户必须先看到自己要装的是哪个版本。
fn pick_version_backable(
    lang: crate::locale::Lang,
    versions: &[ModpackVersion],
) -> Result<Option<ModpackVersion>> {
    if versions.is_empty() {
        return Err(no_available_version(lang).into());
    }
    let pool = version_pool(versions);
    let shown: Vec<&ModpackVersion> = pool.iter().take(VERSION_SHOW_LIMIT).copied().collect();
    let choices: Vec<ScopedChoice> = shown
        .iter()
        .map(|version| ScopedChoice::new(version_label(lang, version), false))
        .collect();
    let esc_help = crate::i18n::pick(lang, "返回上一步", "goes back");
    match select_filter_backable(
        lang,
        &crate::i18n::pick(lang, "选择整合包版本", "choose a modpack version"),
        &choices,
        no_scope(),
        &esc_help,
        EnterMode::Choice,
        Single::Ask,
    )? {
        Backable::Back => Ok(None),
        // 版本候选就是全部可选值，不存在「按关键词去远端搜」这一步
        Backable::Search(_) => Err(anyhow::anyhow!(crate::i18n::pick(
            lang,
            "版本选择不接受搜索关键词",
            "version selection does not accept a search keyword",
        ))),
        Backable::Picked(picked) => shown
            .into_iter()
            .find(|version| version_label(lang, version) == picked)
            .cloned()
            .map(Some)
            .ok_or_else(|| {
                anyhow::anyhow!(crate::i18n::pick(
                    lang,
                    format!("无效选择: {picked}"),
                    format!("invalid choice: {picked}"),
                ))
            }),
    }
}

/// 版本列表压缩展示：超过 6 个用 `…` 收尾
fn join_versions(lang: crate::locale::Lang, versions: &[String]) -> String {
    const SHOW: usize = 6;
    if versions.len() <= SHOW {
        return versions.join(", ");
    }
    crate::i18n::pick(
        lang,
        format!("{} 等 {} 个", versions[..SHOW].join(", "), versions.len()),
        format!(
            "{} and {} more",
            versions[..SHOW].join(", "),
            versions.len()
        ),
    )
}

/// 整合包核心的来源：清单若有加载器版本就固定它
///
/// 装一个「最新 forge」而清单要的是 1.7.10 的某个 build，模组与之不匹配时
/// 会直接启动失败。清单没写版本时退回默认口径（拿最新 build 好过拒绝安装）。
fn core_source_for_modpack(
    prepared: &mcsup::service::ModpackPrepared,
    variant: &ServerVariant,
    lang: crate::locale::Lang,
) -> Result<std::sync::Arc<dyn mcsup::port::ServerJarSource>> {
    match prepared.index.loader() {
        Some((_loader, version)) => bootstrap::source_for_pinned(variant, version, lang),
        None => bootstrap::source_for(variant, lang),
    }
}

/// 把整合包布置到服务端目录
///
/// 顺序：装加载器核心 → 铺 overrides → 下载清单文件。核心安装复用
/// `download_jar`（与 `server install` 同一套流程），因此 Forge / `NeoForge`
/// 的安装器运行、Java 选择都不会出现两套逻辑。
///
/// # Errors
///
/// 取回失败、清单非法、核心安装失败、文件下载失败时返回错误
#[allow(clippy::too_many_lines)] // 取回、装核心、铺文件、复核按流程顺序写在一起更易核对
pub(crate) async fn install_modpack(
    name: &str,
    server_dir: &Path,
    picked: &PickedModpack,
    printer: Printer,
) -> Result<()> {
    let service = bootstrap::modpack_service()?;
    let source = service.select_source(Some(picked.source))?;

    // 1. 取回并读清单（此时才拿到 loader 版本）
    //
    // 归档已在选包阶段取回时（`archive`）不再联网：同一个 `.mrpack` 下两遍
    // 在国际链路上是分钟级浪费。spinner 文案随之区分，用户能看出没重下。
    let reuse = picked.archive.as_ref().is_some_and(|path| path.is_file());
    let spinner = TaskSpinner::new(
        crate::i18n::pick(
            printer.lang(),
            if reuse {
                format!("读取整合包 {} {}", picked.title, picked.version_number)
            } else {
                format!("取回整合包 {} {}", picked.title, picked.version_number)
            },
            if reuse {
                format!("reading modpack {} {}", picked.title, picked.version_number)
            } else {
                format!(
                    "fetching modpack {} {}",
                    picked.title, picked.version_number
                )
            },
        ),
        printer.is_human(),
    );
    let mut options = ModpackInstallOptions::new(server_dir)
        .source(picked.source)
        .version(&picked.version_id);
    if let Some(archive) = picked.archive.as_deref() {
        options = options.archive(archive);
    }
    let prepared = service
        .prepare(&picked.project_id, options, &CancellationToken::new())
        .await
        .context(crate::i18n::pick(
            printer.lang(),
            "取回整合包失败",
            "failed to fetch the modpack",
        ))?;
    spinner.finish();

    // 2. 装加载器核心：清单声明的 loader 决定变体
    let variant = prepared
        .require_loader()
        .map_err(|err| anyhow::anyhow!(err.to_string()))?;
    let core_source = core_source_for_modpack(&prepared, &variant, printer.lang())?;
    let version_id = mcsup::domain::server::version::VersionId::new(
        prepared
            .minecraft_version()
            .map_err(|err| anyhow::anyhow!(err.to_string()))?,
    );
    super::install::download_jar(name, &version_id, core_source, variant, printer).await?;

    // 3. 铺 overrides + 下载清单文件
    //
    // 进度条画的是整包口径：总长 = 清单文件字节总和（service 层聚合，
    // 见 `ModpackService::apply`），每个文件的下载增量汇入同一个计数器，
    // 不会出现「一个文件下载完进度条就归零」的观感。
    //
    // 文案里不写文件数：清单里的仅客户端模组要等 `apply` 询问上游元数据后
    // 才会剔除（实测一个 30 项的清单实际落盘 28 个），在这里先报一个数字就会
    // 与结果不符。实际数量由结束后的输出给出。
    let lang = printer.lang();
    let detail = crate::i18n::pick(
        lang,
        format!("布置整合包 {name}"),
        format!("applying modpack to {name}"),
    );
    let spinner = TaskSpinner::new(detail.clone(), printer.is_human());
    let sink = BarSink::new(spinner.handle(), crate::i18n::pick(lang, "布置", "apply"))
        .with_detail(detail);
    let cancel = CancellationToken::new();
    let result = service
        .apply(&prepared, server_dir, Some(&sink), &cancel)
        .await;
    spinner.finish();
    let applied = result?;

    // 4. 暂存目录（.mrpack）用完即删
    //
    //    只删本流程自己的暂存目录，不按 `archive_path.parent()` 推断：归档
    //    可能由调用方从别处传入，删它的父目录会连带删掉用户文件。
    let _ = std::fs::remove_dir_all(server_dir.join("modpack-staging"));

    let payload = ModpackInstallJson {
        source: source.name(),
        project_id: &picked.project_id,
        version_id: &picked.version_id,
        version_number: &picked.version_number,
        minecraft: &picked.minecraft,
        loader: prepared
            .index
            .loader()
            .map(|(loader, version)| format!("{loader} {version}")),
        files: applied.file_count,
        downloaded_bytes: applied.downloaded_bytes,
        reused: applied.reused,
        skipped_client_only: applied.skipped_client_only,
        skipped_client_only_files: &applied.skipped_client_only_files,
        skipped_bytes: applied.skipped_bytes,
        stale_hashes: applied.stale_hashes.len(),
        blocked: applied.blocked.len(),
        path: server_dir.display().to_string(),
    };
    let mut note = skipped_note(printer.lang(), applied.skipped_client_only);
    note.push_str(&skipped_bytes_note(printer.lang(), applied.skipped_bytes));
    note.push_str(&stale_note(printer.lang(), applied.stale_hashes.len()));
    let human = crate::i18n::pick(
        printer.lang(),
        format!(
            "已按整合包 {} {} 布置服务端：{} 个文件，下载 {}{note}",
            picked.title,
            picked.version_number,
            applied.file_count,
            crate::output::human_bytes(applied.downloaded_bytes)
        ),
        format!(
            "applied modpack {} {}: {} files, downloaded {}{note}",
            picked.title,
            picked.version_number,
            applied.file_count,
            crate::output::human_bytes(applied.downloaded_bytes)
        ),
    );
    printer.print_outcome(&human, &payload)?;
    print_skipped_summary(printer, &applied);

    // 5. 装完复核：声明说能装，不等于装完真能跑
    //
    //    清单的 env 与上游的 server_side 都是声明，与实际不符是常态。结论在
    //    `apply` 里已经算好（与 `server start` 的预检同一份扫描），这里只负责
    //    摆出表格、收一个选择。放在「已布置」之后：用户先看到装完了，再看
    //    下一步要处置什么。
    super::mod_review::review_local(name, &applied.blocked, printer).await
}

/// 远端布置结果的回显：与本地同一 JSON 形状，文案标注目标机器
///
/// 帧只回统计量（项目 / 版本 / 文件数 / 字节数），展示口径因此完全一致；
/// 差异只有「在 <远端>」，用户能一眼看出东西装在哪儿。
pub(crate) fn report_remote_applied(
    result: &mcsup::backend::remote::RemoteModpackResult,
    path: String,
    origin: &str,
    printer: Printer,
) -> Result<()> {
    let lang = printer.lang();
    let payload = ModpackInstallJson {
        source: "modrinth",
        project_id: &result.project_id,
        version_id: &result.version_id,
        version_number: &result.version_number,
        minecraft: &result.minecraft,
        loader: result.loader.clone(),
        files: result.files,
        downloaded_bytes: result.downloaded_bytes,
        reused: result.reused,
        skipped_client_only: result.skipped_client_only,
        skipped_client_only_files: &result.skipped_client_only_files,
        skipped_bytes: result.skipped_bytes,
        stale_hashes: result.stale_hashes,
        blocked: result.blocked.len(),
        path,
    };
    let mut note = skipped_note(lang, result.skipped_client_only);
    note.push_str(&skipped_bytes_note(lang, result.skipped_bytes));
    note.push_str(&stale_note(lang, result.stale_hashes));
    let human = crate::i18n::pick(
        lang,
        format!(
            "已在 {origin} 按整合包 {} {} 布置服务端：{} 个文件，下载 {}{note}",
            result.project_id,
            result.version_number,
            result.files,
            crate::output::human_bytes(result.downloaded_bytes)
        ),
        format!(
            "applied modpack {} {} on {origin}: {} files, downloaded {}{note}",
            result.project_id,
            result.version_number,
            result.files,
            crate::output::human_bytes(result.downloaded_bytes)
        ),
    );
    printer.print_outcome(&human, &payload)?;
    print_skipped_files(printer, &result.skipped_client_only_files);
    // 文件在对端，客户端没有执行权：只摆表和说清去哪儿停用，不假装已处理
    super::mod_review::report_remote(&result.blocked, origin, printer);
    Ok(())
}

/// 「跳过服务端不需要的文件」的提示后缀；没跳过时为空串
///
/// 上游元数据或清单声明与清单装法不一致时，文件数会比清单声明的少。
/// 不解释一句，用户会以为安装漏了文件。
fn skipped_note(lang: crate::locale::Lang, skipped: usize) -> String {
    if skipped == 0 {
        return String::new();
    }
    crate::i18n::pick(
        lang,
        format!("，跳过 {skipped} 个服务端不需要的文件"),
        format!(", skipped {skipped} file(s) the server does not need"),
    )
}

/// human 模式下列出被跳过的文件；JSON 模式数据已在 payload 里
///
/// 数量只说「跳过了」，用户没法知道跳过的是不是非删不可的。逐行列文件名，
/// 与 `server mod list` 的「文件」列同口径（去 `mods/` 前缀）。
/// 列表前先给一行标题：裸列文件名看不出这是被跳过的，容易被当成装好的 mod。
fn print_skipped_files(printer: Printer, files: &[String]) {
    if !printer.is_human() || files.is_empty() {
        return;
    }
    crate::output::print_line(&crate::i18n::pick(
        printer.lang(),
        "服务端不需要的文件：",
        "files the server does not need:",
    ));
    for path in files {
        crate::output::print_line(&format!("  - {}", file_name(path)));
    }
}

/// human 模式下列出被跳过的文件：声明跳过的与按 jar 复核撤回的分开呈现
///
/// 撤回项已在合并后的 [`ModpackApplied::skipped_client_only_files`] 里，若与
/// 声明跳过的一起按「服务端不需要」平铺，就看不到「为什么撤回」。这里把撤回
/// 的部分单列并带理由，其余按原样列出，避免同一文件列两遍。
fn print_skipped_summary(printer: Printer, applied: &mcsup::service::ModpackApplied) {
    let withdrawn_files: std::collections::BTreeSet<&str> = applied
        .withdrawn_rescues
        .iter()
        .map(|rescue| rescue.file.as_str())
        .collect();
    let declared_skipped: Vec<String> = applied
        .skipped_client_only_files
        .iter()
        .filter(|file| !withdrawn_files.contains(file.as_str()))
        .cloned()
        .collect();
    print_skipped_files(printer, &declared_skipped);
    print_withdrawn_rescues(printer, &applied.withdrawn_rescues);
}

/// human 模式下列出「下载后按 jar `depends` 复核撤回」的假救援，并说明理由
///
/// 这类文件被上游 / 清单声明成「被别人必需」，因而在下载前被救回、落盘；读
/// jar 才发现没有任何会装的 jar 在 `depends` 里真的声明它，于是撤回删除。
/// 逐条列理由：反射式运行期依赖可能不在 `depends`，用户可据此手动补装。
fn print_withdrawn_rescues(printer: Printer, rescues: &[mcsup::service::WithdrawnRescue]) {
    if !printer.is_human() || rescues.is_empty() {
        return;
    }
    crate::output::print_line(&crate::i18n::pick(
        printer.lang(),
        "按 jar 依赖复核撤回（上游依赖声明不实，服务端不需要）：",
        "withdrawn after verifying jar dependencies (upstream dependency claim not backed by the jar):",
    ));
    for rescue in rescues {
        let reason = if rescue.claimants.is_empty() {
            crate::i18n::pick(
                printer.lang(),
                "上游称有成员必需它，但没有任何 jar 在 depends 里声明".to_owned(),
                "upstream claims a member requires it, but no jar declares it in depends"
                    .to_owned(),
            )
        } else {
            crate::i18n::pick(
                printer.lang(),
                format!(
                    "上游称 {} 必需它，但这些 jar 的 depends 都没有声明",
                    rescue.claimants.join("、")
                ),
                format!(
                    "upstream claims {} requires it, but none of their jars declare it in depends",
                    rescue.claimants.join(", ")
                ),
            )
        };
        crate::output::print_line(&crate::i18n::pick(
            printer.lang(),
            format!("  - {}（{reason}）", file_name(&rescue.file)),
            format!("  - {} ({reason})", file_name(&rescue.file)),
        ));
    }
}

/// 「清单哈希已过期但按上游权威哈希接受」的提示后缀；没有时为空串
///
/// 整合包里的哈希是打包时的快照，上游文件被重新上传后就会对不上。这类文件
/// 已按上游当前哈希校验通过并安装，但仍应提示，便于用户知道清单与上游漂移。
fn stale_note(lang: crate::locale::Lang, stale: usize) -> String {
    if stale == 0 {
        return String::new();
    }
    crate::i18n::pick(
        lang,
        format!("，{stale} 个文件的清单哈希已过期，已按上游当前哈希校验后安装"),
        format!(
            ", {stale} file(s) had stale manifest hashes; accepted after verifying against the upstream hash"
        ),
    )
}

/// 「服务端不读取的文件未下载」的提示后缀；没有时为空串
///
/// 资源包、光影、`*.disabled` 装了也不生效，为它们付传输时间是纯浪费。
/// 不说一句，用户会以为清单里的这些文件被漏掉了。
fn skipped_bytes_note(lang: crate::locale::Lang, bytes: u64) -> String {
    if bytes == 0 {
        return String::new();
    }
    let size = crate::output::human_bytes(bytes);
    crate::i18n::pick(
        lang,
        format!("，服务端不读取的资源包 / 光影 / 已禁用文件省下 {size}"),
        format!(
            ", saved {size} by not fetching resource packs / shaders / disabled files the server never reads"
        ),
    )
}

/// 整合包布置结果的 JSON 形状
#[derive(serde::Serialize)]
struct ModpackInstallJson<'a> {
    source: &'a str,
    project_id: &'a str,
    version_id: &'a str,
    version_number: &'a str,
    minecraft: &'a str,
    loader: Option<String>,
    files: usize,
    downloaded_bytes: u64,
    reused: usize,
    /// 按上游元数据或清单声明判定服务端不需要、已跳过的文件数
    skipped_client_only: usize,
    /// 被跳过文件的清单路径（与 `skipped_client_only` 数量一一对应）
    skipped_client_only_files: &'a [String],
    /// 服务端不读取而未下载的字节数
    skipped_bytes: u64,
    /// 清单哈希过期、但按上游权威哈希接受的文件数
    stale_hashes: usize,
    /// 装完复核出的、会让服务端起不来的条目数
    blocked: usize,
    path: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 「没有可用版本」与「没有这个版本」都是资源不存在（3）
    ///
    /// 回归：这两处曾用 `anyhow::bail!` / `anyhow::anyhow!` 造错，既没有
    /// `kind()` 也没有 `category()`，退出码一路退化成通用失败 1。
    #[test]
    fn missing_versions_are_not_found() {
        use mcsup::port::ErrorCategory;
        assert_eq!(
            no_available_version(crate::locale::Lang::Zh).category(),
            ErrorCategory::NotFound
        );
        assert_eq!(
            version_missing(crate::locale::Lang::Zh, "proj", "9.9").category(),
            ErrorCategory::NotFound
        );
    }

    /// 实际走 `pick_version` 的空列表分支，确认它真的用上了上面的分类
    #[test]
    fn pick_version_rejects_empty_list_with_not_found() {
        let printer = Printer::new(crate::output::OutputFormat::Human, crate::locale::Lang::Zh);
        let err = pick_version(&[], printer).expect_err("空版本列表必须报错");
        assert_eq!(crate::output::exit_code_of(&err), 3, "{err}");
    }

    #[test]
    fn extract_id_reads_trailing_id() {
        assert_eq!(
            extract_id("Fabulously Optimized · 1KVo5zza").as_deref(),
            Some("1KVo5zza")
        );
        assert_eq!(extract_id("no id here"), None);
        assert_eq!(extract_id("bad · "), None);
    }

    fn hit(id: &str, title: &str) -> ScopedChoice {
        ScopedChoice::new(format!("{title} · {id}"), false)
            .with_prefix(id)
            .with_display(title)
    }

    /// 翻页项的文案、出现条件与排列顺序由 [`crate::prompts::with_pagers`] 自己
    /// 测试（它在两个向导之间共用）；这里不再重复一份。
    #[test]
    fn wizard_starts_on_default_list() {
        assert_eq!(
            initial_state(),
            Wizard::Results {
                keyword: None,
                page: 0,
            },
            "首屏应是默认列表（无关键词过滤、第一页）"
        );
    }

    /// 空结果标题说明原因；有关键词时带上关键词
    #[test]
    fn results_label_explains_empty_search() {
        assert_eq!(
            results_label(crate::locale::Lang::Zh, Some("音乐"), 0, 0),
            "搜索整合包「音乐」 · 没有匹配结果"
        );
        assert_eq!(
            results_label(crate::locale::Lang::Zh, None, 0, 0),
            "搜索整合包 · 没有可用的整合包"
        );
        assert_eq!(
            results_label(crate::locale::Lang::Zh, Some("fab"), 42, 2),
            "搜索整合包「fab」 · 第 3 页 · 共 42 个结果"
        );
        assert_eq!(
            results_label(crate::locale::Lang::Zh, None, 42, 2),
            "搜索整合包 · 第 3 页 · 共 42 个"
        );
    }

    #[test]
    fn hit_choice_renders_id_first_and_submits_full_label() {
        let choice = hit("l9m9tuPN", "Zombie Invade 100 Days");
        assert_eq!(choice.prefix.as_deref(), Some("l9m9tuPN"));
        assert_eq!(choice.display.as_deref(), Some("Zombie Invade 100 Days"));
        assert_eq!(extract_id(&choice.label).as_deref(), Some("l9m9tuPN"));
    }

    fn modpack_version(id: &str, release: bool, server: bool) -> ModpackVersion {
        ModpackVersion {
            id: id.to_owned(),
            version_number: id.to_owned(),
            name: id.to_owned(),
            channel: if release { "release" } else { "beta" }.to_owned(),
            loaders: vec!["forge".to_owned()],
            game_versions: vec!["1.20.1".to_owned()],
            published: String::new(),
            downloads: 0,
            changelog: None,
            has_server_file: server,
        }
    }

    #[test]
    fn version_pool_prefers_server_capable_release() {
        let versions = vec![
            modpack_version("2.3-Fix", true, false),
            modpack_version("2.3", true, true),
            modpack_version("2.2", true, true),
        ];
        let pool = version_pool(&versions);
        assert_eq!(pool[0].version_number, "2.3");
        assert!(version_label(crate::locale::Lang::Zh, pool[0]).contains("服务端"));
        assert!(!version_label(crate::locale::Lang::Zh, pool[2]).contains("服务端"));
    }

    #[test]
    fn join_versions_truncates_long_lists() {
        let short = vec!["1.21.1".to_owned()];
        assert_eq!(join_versions(crate::locale::Lang::Zh, &short), "1.21.1");
        let long: Vec<String> = (0..10).map(|i| format!("1.{i}")).collect();
        let joined = join_versions(crate::locale::Lang::Zh, &long);
        assert!(joined.contains("等 10 个"), "{joined}");
    }

    fn modpack_detail(all_optional: bool) -> ModpackDetail {
        use mcsup::port::modpack::ModpackSummary;
        ModpackDetail {
            summary: ModpackSummary {
                id: "l9m9tuPN".to_owned(),
                slug: all_optional.then(|| "zombie-invade-100-days".to_owned()),
                title: "Zombie Invade 100 Days".to_owned(),
                description: "僵尸入侵 100 天".to_owned(),
                author: all_optional.then(|| "Forge Labs".to_owned()),
                loaders: vec!["forge".to_owned()],
                game_versions: vec!["1.19.2".to_owned(), "1.20.1".to_owned()],
                downloads: 15_413_875,
                follows: 0,
                icon_url: None,
                license: all_optional.then(|| "LicenseRef-All-Rights-Reserved".to_owned()),
                updated: None,
            },
            body: String::new(),
            gallery: Vec::new(),
            page_url: "https://modrinth.com/modpack/zombie-invade-100-days".to_owned(),
            source_name: "Modrinth",
        }
    }

    /// 可选字段缺省时不占行，剩余行顺序不变
    ///
    /// 对齐口径由 [`crate::output::render_fields`] 自己的测试保证，这里只
    /// 关心「哪些行会出现」。
    #[test]
    fn detail_rows_skip_missing_optional_fields() {
        let rows = detail_rows(crate::locale::Lang::Zh, &modpack_detail(false));
        let labels: Vec<&str> = rows.iter().map(|(label, _)| *label).collect();
        assert!(!labels.contains(&"slug"), "{labels:?}");
        assert!(!labels.contains(&"作者"), "{labels:?}");
        assert!(!labels.contains(&"许可证"), "{labels:?}");
        assert_eq!(labels.last().copied(), Some("简介"), "简介是最后一行");
        assert_eq!(labels.first().copied(), Some("标题"));
        assert_eq!(labels.len(), 8);
    }

    /// 没跳过时不留尾巴；有跳过时中英文都要说明原因
    #[test]
    fn skipped_note_explains_missing_mods() {
        use crate::locale::Lang;
        assert_eq!(skipped_note(Lang::Zh, 0), "", "没跳过时不应追加说明");
        assert_eq!(skipped_note(Lang::En, 0), "");
        assert_eq!(
            skipped_note(Lang::Zh, 3),
            "，跳过 3 个服务端不需要的文件",
            "中文提示要带上数量"
        );
        assert_eq!(
            skipped_note(Lang::En, 3),
            ", skipped 3 file(s) the server does not need",
            "英文提示要带上数量"
        );
    }
}
