//! mod 检测编排：本地读取 → 上游补齐 → 风险汇总
//!
//! 只做编排与合并。判定（三态归属、风险等级、区间比较）全在
//! [`domain::mod_`]，读取在 `port::mod_` 的实现（[`modkit`] / Provider）。
//!
//! # 为什么本地优先
//!
//! 上游只能查到**在平台上发布过**的文件。整合包作者自己写、塞进
//! `overrides/mods/` 的 mod 永远查不到——而这类恰好是最需要检查的（作者
//! 可能把仅客户端 mod 一起打包）。因此顺序固定为：
//!
//! 1. 本地读取（永远可用、毫秒级）
//! 2. 本地判不出、且允许联网时，才向上游查
//! 3. 仍判不出 → [`domain::mod_::Risk::Review`]，如实报告「未知」
//!
//! 绝不把「判不出」写成「可以装」。
//!
//! # 与 [`crate::ModpackService`] 的关系
//!
//! 本服务只**报告**，不改开服流程：不删文件、不修改清单、不阻断安装。
//! 是否排除某个 mod 由用户决定。
//!
//! # 哈希
//!
//! 上游按 SHA1 索引。清单里 `mods/*.jar` 自带哈希，但 `overrides/` 里的
//! 文件没有，需要本地算——这一步由调用方决定是否值得（大包会很慢），
//! 因此只在需要联网兜底时才计算。

use crate::fs_error::FsError;
use crate::mod_cache::{
    CachedModFile, FileFingerprint, ModDirCache, ModInspectionCache, relative_key,
};
use domain::mod_::{FitVerdict, ModCapability, ModLoader, Risk, ServerFit, ServerTarget};
use port::mod_::{ModInspectError, ModInspector, ModMetadataSource};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use thiserror::Error;
use tracing::{debug, warn};

/// mod 检测失败
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ModInspectServiceError {
    /// 本地读取失败（文件不可读 / 不是 zip）
    #[error(transparent)]
    Inspect(#[from] ModInspectError),
    /// 目录遍历失败
    #[error(transparent)]
    Fs(#[from] FsError),
    /// 上游查询失败
    ///
    /// 上游不可用**不应**让整次检测失败：本地结论仍然有效。调用方可以
    /// 选择降级（保留 `Unknown`）而不是报错，见
    /// [`ModInspectService::inspect_paths`] 的 `allow_upstream` 参数。
    #[error("upstream metadata lookup failed: {0}")]
    Upstream(String),
}

/// 一条检测结果
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModReport {
    /// 检测结果
    pub capability: ModCapability,
    /// 综合风险（已叠加依赖缺失）
    pub risk: Risk,
    /// 缺失的必需依赖（已在包内其他 mod 中找不到的）
    pub missing_deps: Vec<String>,
    /// 与目标服务端的匹配结论；未指定目标（`mod inspect` 无 `--mc` /
    /// `--server`）时为 `None`——没问就不给结论，别让「没问」看起来像
    /// 「查过了」
    pub fit: Option<ServerFit>,
}

/// 让服务端起不来的原因
///
/// 加载器在解析阶段就终止启动，服务端日志里只剩一行英文报错，用户得自己
/// 把 modid 对上文件名。这里把「为什么起不来」结构化：`start` 的预检与
/// 整合包装完的复核共用同一份结论，两处不会各判一套。
/// 刻意不加 `#[non_exhaustive]`：每个原因都要映射成线上 `kind` 与入口提示，
/// 未知原因不能静默降级成空的阻断说明。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModBlocker {
    /// 缺少必需依赖
    ///
    /// 依赖可能由上游判定跳过、可能写在 `overrides/` 里、也可能本来就该
    /// 用户自己装——补装能解决，因此单独一类。
    MissingDeps {
        /// 缺失的 modid
        mods: Vec<String>,
    },
    /// 文件本身只能在客户端装载
    ClientOnly,
    /// Forge / `NeoForge` 服务端缺加载器桥（Sinytra Connector）
    ///
    /// 一组 Fabric 专用 mod 的唯一问题是目标服务端没有桥：装桥即可，移除
    /// 文件反而是错的处置。按目录聚合成一条，避免每个文件刷一遍同样的说明。
    MissingBridge {
        /// 桥出的加载器（目前恒为 `fabric`）
        loader: String,
        /// 受影响文件的相对路径
        files: Vec<String>,
    },
    /// 与目标服务端不匹配（加载器 / MC 版本 / Java 维度）
    Mismatch {
        /// 维度说明（`[加载器] 只支持 fabric，服务端是 forge` 之类）
        detail: String,
    },
    /// 启动时会自己打开图形窗口，关闭窗口即终止 JVM
    ///
    /// 专用服务端没有可操作的桌面：窗口要么建不起来（`HeadlessException`），
    /// 要么建起来后一直等一个不会到来的关闭请求，就绪标记 `Done (` 永远不
    /// 出现，服务端实际卡死。实测 `missingmodschecker` 属于这一类，它没有
    /// 元数据可判（`mods.toml` 只有 `minecraft` 与 `txnilib`，`side` 全是
    /// `BOTH`），只能靠 [`ModCapability::needs_gui_session`] 的字节码结论。
    ///
    /// 处置只有停用：这类文件的服务端行为由它自己的 UI 逻辑决定，没有可
    /// 补装的提供方，也不是换版本就能好。
    GuiWindow,
}

/// 一条会阻断启动的条目
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModBlocked {
    /// 相对服务端目录的路径（`mods/x.jar`）
    pub file: String,
    /// 阻断原因
    pub blocker: ModBlocker,
}

impl ModReport {
    /// 本条目是否会让服务端起不来
    ///
    /// 判定顺序即处置顺序：缺依赖可以补装，仅客户端只能排除，不匹配只能
    /// 换版本。先报先能修的那一类，用户不会在「换个版本」上白费力气。
    /// 唯一的例外是 [`ModBlocker::GuiWindow`]：它排在最前——这类文件装什么
    /// 依赖都起不来，先让用户看到唯一有效的处置（停用）比先补一轮依赖有用。
    #[must_use]
    pub fn blocker(&self) -> Option<ModBlocker> {
        if self.capability.needs_gui_session() {
            return Some(ModBlocker::GuiWindow);
        }
        if !self.missing_deps.is_empty() {
            return Some(ModBlocker::MissingDeps {
                mods: self.missing_deps.clone(),
            });
        }
        if self.risk == Risk::Blocking {
            return Some(ModBlocker::ClientOnly);
        }
        let fit = self.fit.as_ref()?;
        if fit.verdict != FitVerdict::Rejected {
            return None;
        }
        Some(ModBlocker::Mismatch {
            detail: fit
                .issues
                .first()
                .map_or_else(|| "与服务端不匹配".to_owned(), |issue| issue.detail.clone()),
        })
    }
}

/// 整批检测结果
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModAudit {
    /// 逐个 mod 的结果，按路径排序
    pub mods: Vec<ModReport>,
    /// 上游是否真的被查询过
    pub queried_upstream: bool,
    /// 读不出来的文件（路径 + 原因文本）
    pub unreadable: Vec<(String, String)>,
    /// 这批文件的目标加载器
    ///
    /// `None` 表示分属多个加载器、无法确定：此时依赖闭包只校验与加载器无关
    /// 的依赖，不拿单个加载器的清单去吓人（见 `ModDependency::applies`）。
    pub target_loader: Option<ModLoader>,
    /// 本批文件里检测到的加载器桥（Sinytra Connector 之类）
    ///
    /// 装载桥之后 Forge 服务端也能吃 Fabric mod。判定「要不要补桥」必须先
    /// 排除「桥已经装了」：只看目标变体（`forge`）会把已装桥的服务端继续判成
    /// 缺桥，反复规划补装。调用方把这里的值并进 `ServerTarget` 即可。
    pub bridged_loaders: Vec<ModLoader>,
}

impl ModAudit {
    /// 高风险条目（`Blocking`）
    #[must_use]
    pub fn blocking(&self) -> Vec<&ModReport> {
        self.mods
            .iter()
            .filter(|r| r.risk == Risk::Blocking)
            .collect()
    }

    /// 需人工确认的条目（`Review`）
    #[must_use]
    pub fn review(&self) -> Vec<&ModReport> {
        self.mods
            .iter()
            .filter(|r| r.risk == Risk::Review)
            .collect()
    }

    /// 各风险等级计数
    #[must_use]
    pub fn counts(&self) -> (usize, usize, usize) {
        let mut ok = 0;
        let mut review = 0;
        let mut blocking = 0;
        for m in &self.mods {
            match m.risk {
                Risk::Ok => ok += 1,
                Risk::Review => review += 1,
                Risk::Blocking => blocking += 1,
            }
        }
        (ok, review, blocking)
    }
}

/// 这批文件共同支持的唯一加载器
///
/// 取交集而不是并集：只有「每个 mod 都声明支持」的加载器才可能是这台服务器
/// 真正运行的加载器。没有任何加载器元数据的文件（资源包 / 认不出的 jar）
/// 不参与交集，否则一个坏文件就能把结论拖回「未知」。
///
/// 交集为空或不止一个都返回 `None`：宁可不做依赖校验，也不拿错清单误报。
fn common_loader(mods: &[ModReport]) -> Option<ModLoader> {
    let mut with_loaders = mods.iter().filter(|m| !m.capability.loaders.is_empty());
    let first = with_loaders.next()?;
    let mut common: Vec<ModLoader> = first.capability.loaders.clone();
    for report in with_loaders {
        common.retain(|loader| report.capability.loaders.contains(loader));
        if common.is_empty() {
            return None;
        }
    }
    match common.as_slice() {
        [only] => Some(*only),
        _ => None,
    }
}

/// mod 检测服务
///
/// 手动实现 `Debug`：`dyn` trait 对象不实现 `Debug`，派生会失败。只打
/// 能力名，不打内部字段（`Arc<dyn>` 的地址没有诊断价值）。
pub struct ModInspectService {
    inspector: Arc<dyn ModInspector>,
    upstream: Option<Arc<dyn ModMetadataSource>>,
    cache: Option<Arc<ModInspectionCache>>,
}

impl std::fmt::Debug for ModInspectService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModInspectService")
            .field("upstream", &self.upstream.is_some())
            .field("cache", &self.cache.is_some())
            .finish_non_exhaustive()
    }
}

impl ModInspectService {
    /// 只用本地读取（完全离线）
    #[must_use]
    pub fn local(inspector: Arc<dyn ModInspector>) -> Self {
        Self {
            inspector,
            upstream: None,
            cache: None,
        }
    }

    /// 本地读取 + 上游兜底
    #[must_use]
    pub fn with_upstream(
        inspector: Arc<dyn ModInspector>,
        upstream: Arc<dyn ModMetadataSource>,
    ) -> Self {
        Self {
            inspector,
            upstream: Some(upstream),
            cache: None,
        }
    }

    /// 注入检测缓存：按目录/文件指纹复用未变化文件的读取结果
    #[must_use]
    pub fn with_cache(mut self, cache: Arc<ModInspectionCache>) -> Self {
        self.cache = Some(cache);
        self
    }

    /// 是否有上游能力
    #[must_use]
    pub fn has_upstream(&self) -> bool {
        self.upstream.is_some()
    }

    /// 检测一批 jar
    ///
    /// `allow_upstream = false` 时即使配置了上游也不联网。
    ///
    /// 读不出来的文件**不**中断整批检测：记进 [`ModAudit::unreadable`]
    /// 后继续。一个坏文件不该让用户看不到其余 99 个的结论。
    ///
    /// # Errors
    ///
    /// 只在目录本身无法遍历时返回错误。上游失败会被降级（记日志后继续），
    /// 因为本地结论独立有效。
    pub async fn inspect_paths(
        &self,
        paths: &[PathBuf],
        allow_upstream: bool,
    ) -> Result<ModAudit, ModInspectServiceError> {
        self.inspect_paths_for(paths, allow_upstream, None).await
    }

    /// 检测一批 jar，并显式指定目标服务端的安装条件
    ///
    /// `target` 由调用方给出（`--mc` / `--server`，或 `server mod list` 从
    /// 服务端元数据组装）：加载器同时用作依赖校验的口径，三个维度一起用来
    /// 判定「能不能装到这台服务端」。为 `None` 时不做匹配判定，依赖校验的
    /// 目标加载器从这批文件共同支持的加载器里推断。
    ///
    /// `context` 是参与**依赖闭包**但不进检测结果的文件（已装目录里的 jar）：
    /// 检查一个待装文件时，它声明的依赖如果已经装在 `mods/` 里，就不该报
    /// 「缺失」——加载器解析时看的是整个目录，不是这一个 jar。
    ///
    /// # Errors
    ///
    /// 与 [`Self::inspect_paths`] 相同
    pub async fn inspect_paths_for(
        &self,
        paths: &[PathBuf],
        allow_upstream: bool,
        target: Option<&ServerTarget>,
    ) -> Result<ModAudit, ModInspectServiceError> {
        self.inspect_with_context(paths, &[], allow_upstream, target)
            .await
    }

    /// [`Self::inspect_paths_for`] 的完整形态：额外指定依赖闭包的上下文
    ///
    /// # Errors
    ///
    /// 与 [`Self::inspect_paths`] 相同
    pub async fn inspect_with_context(
        &self,
        paths: &[PathBuf],
        context: &[PathBuf],
        allow_upstream: bool,
        target: Option<&ServerTarget>,
    ) -> Result<ModAudit, ModInspectServiceError> {
        self.inspect_with_context_scoped(None, paths, context, allow_upstream, target)
            .await
    }

    /// 在指定目录作用域内检测一批 jar：未变化的文件复用缓存
    pub(crate) async fn inspect_with_context_in_dir(
        &self,
        dir: &Path,
        paths: &[PathBuf],
        context: &[PathBuf],
        allow_upstream: bool,
        target: Option<&ServerTarget>,
    ) -> Result<ModAudit, ModInspectServiceError> {
        self.inspect_with_context_scoped(Some(dir), paths, context, allow_upstream, target)
            .await
    }

    async fn inspect_with_context_scoped(
        &self,
        scope: Option<&Path>,
        paths: &[PathBuf],
        context: &[PathBuf],
        allow_upstream: bool,
        target: Option<&ServerTarget>,
    ) -> Result<ModAudit, ModInspectServiceError> {
        let mut audit = self.inspect_locally(scope, paths, context, target);

        // 上游兜底：只对本地判不出服务端归属的条目查，联网不是免费的
        if allow_upstream && let Some(upstream) = &self.upstream {
            let pending: Vec<usize> = audit
                .mods
                .iter()
                .enumerate()
                .filter(|(_, r)| r.capability.side.server == domain::mod_::SideSupport::Unknown)
                .map(|(i, _)| i)
                .collect();
            if !pending.is_empty() {
                match self
                    .fill_from_upstream(upstream.as_ref(), paths, &pending, &mut audit)
                    .await
                {
                    Ok(()) => audit.queried_upstream = true,
                    // 上游挂了不影响本地结论：降级为「未知」继续
                    Err(err) => warn!(error = %err, "upstream mod metadata lookup failed"),
                }
            }
        }

        Ok(audit)
    }

    /// 不联网的检测：读取 + 依赖闭包 + 匹配判定，一次成型
    ///
    /// 与异步路径共用同一套判定；同步入口（启动预检，`start` 是同步 API，
    /// 不能起运行时也不该 `block_on`）与列表 / 安装共用它保证口径一致。
    fn inspect_locally(
        &self,
        scope: Option<&Path>,
        paths: &[PathBuf],
        context: &[PathBuf],
        target: Option<&ServerTarget>,
    ) -> ModAudit {
        let mut audit = ModAudit::default();
        let mut dir_cache = self
            .cache
            .as_ref()
            .zip(scope)
            .map(|(cache, dir)| cache.load_dir(dir));
        let mut cache_dirty = dir_cache
            .as_ref()
            .is_some_and(|(cache, valid)| !*valid && !cache.entries.is_empty());

        for path in paths {
            let (result, changed) = inspect_with_cache(
                self.inspector.as_ref(),
                scope,
                dir_cache.as_mut().map(|(cache, _)| cache),
                path,
            );
            cache_dirty |= changed;
            match result {
                Ok(cap) => audit.mods.push(ModReport {
                    capability: cap,
                    risk: Risk::Ok,
                    missing_deps: Vec::new(),
                    fit: None,
                }),
                Err(err) => {
                    warn!(path = %path.display(), error = %err, "mod inspection failed");
                    audit
                        .unreadable
                        .push((path.display().to_string(), err.to_string()));
                }
            }
        }

        // 上下文文件只贡献 modid，不进结果：读不出来就少一个可满足的依赖，
        // 与「文件不在」等价，不必单独报告
        let mut provided: Vec<String> = Vec::new();
        let mut bridged: Vec<ModLoader> = Vec::new();
        for path in context {
            let (result, changed) = inspect_with_cache(
                self.inspector.as_ref(),
                scope,
                dir_cache.as_mut().map(|(cache, _)| cache),
                path,
            );
            cache_dirty |= changed;
            match result {
                Ok(cap) => {
                    provided.extend(cap.provided_ids());
                    if let Some(bridge) = cap.bridges_to {
                        bridged.push(bridge);
                    }
                }
                Err(err) => {
                    debug!(path = %path.display(), error = %err, "context mod unreadable");
                }
            }
        }

        if let (Some(cache), Some(dir), Some((dir_cache, _))) =
            (self.cache.as_ref(), scope, dir_cache.as_mut())
        {
            let live: BTreeSet<String> = paths
                .iter()
                .chain(context)
                .filter_map(|path| relative_key(dir, path))
                .collect();
            let before = dir_cache.entries.len();
            dir_cache.entries.retain(|key, _| live.contains(key));
            if dir_cache.entries.len() != before {
                cache_dirty = true;
            }
            if cache_dirty {
                cache.save_dir(dir, dir_cache);
            }
        }

        // 依赖闭包：先收集包内已有的 modid，再逐个比对
        // 依赖比对应基于「所有 mod 能提供的 modid」，含 provides 别名。
        // 只看 id 会把 balm → balm-fabric 这类别名误报成缺失依赖。
        // `context`（已装目录）同样参与闭包：检查待装文件时，它声明的依赖
        // 已经装在 `mods/` 里就不算缺失。
        // 目标加载器：显式指定优先，否则取这批文件共同支持的唯一加载器
        let loader = target
            .and_then(|t| t.loader)
            .or_else(|| common_loader(&audit.mods));
        // 桥接（Sinytra Connector）：这批文件（含上下文）里若有桥 jar，把桥出的
        // 加载器并入目标。否则 Forge 服务端上的 Fabric mod 会被判成「只支持
        // fabric，服务端是 forge」而误删。
        bridged.extend(audit.mods.iter().filter_map(|r| r.capability.bridges_to));
        audit.bridged_loaders.clone_from(&bridged);
        let effective_target = target.map(|t| t.clone().with_bridged_loaders(bridged));
        apply_dependency_risk(&mut audit.mods, &provided, loader);
        for report in &mut audit.mods {
            // 匹配判定与风险互不覆盖：一个答「是不是服务端的东西」，
            // 一个答「和这台服务端对不对得上」
            report.fit = effective_target
                .as_ref()
                .filter(|t| !t.is_empty())
                .map(|t| report.capability.fit_for(t));
        }

        audit
            .mods
            .sort_by(|a, b| a.capability.path.cmp(&b.capability.path));
        audit.target_loader = loader;
        audit
    }

    /// 本地检测（不查上游）的同步入口：启动预检用
    ///
    /// `start` 是同步 API，被异步与同步两种调用方共用：CLI 在 tokio 运行时
    /// 里调它，嵌入方可能在裸线程里调。任何「起运行时 / `block_on` / 嵌套」
    /// 的方案都会在其中一个场景炸掉，所以预检走的检查必须本身是同步的。
    ///
    /// 单个文件读不出来不中断整批（记进 `unreadable` 继续读其余文件）。
    #[must_use]
    pub fn inspect_paths_for_sync(
        &self,
        paths: &[PathBuf],
        target: Option<&ServerTarget>,
    ) -> ModAudit {
        self.inspect_locally(None, paths, &[], target)
    }

    /// 扫一台服务端的 `mods/` 与 `plugins/`，列出会阻断启动的条目
    ///
    /// `start` 的预检与整合包装完的复核共用这一处：两处各写一份判定，迟早
    /// 分叉成「装完说没事、启动却被拦下」。扫描不联网——开服是本地决策，
    /// 上游挂了不该拦着人。
    ///
    /// 返回的路径相对 `server_dir`（`mods/x.jar`），直接可对回清单与用户
    /// 手上的文件名。
    ///
    /// # Errors
    ///
    /// 目录遍历失败时返回 [`FsError`]；单个文件读不出来不算失败，跳过即可
    /// （一个坏文件不该让其余结论消失）。
    pub fn blockers_in_dir(
        &self,
        server_dir: &Path,
        target: &ServerTarget,
    ) -> Result<Vec<ModBlocked>, FsError> {
        let mut out = Vec::new();
        for sub in ["mods", "plugins"] {
            let dir = server_dir.join(sub);
            if !dir.is_dir() {
                continue;
            }
            let jars = collect_jars(&dir)?;
            let audit = self.inspect_locally(Some(&dir), &jars, &[], Some(target));
            let effective = target
                .clone()
                .with_bridged_loaders(audit.bridged_loaders.clone());
            let mut bridged_files: Vec<String> = Vec::new();
            for report in &audit.mods {
                // 缺桥的 Fabric mod：按目录聚合成一条，不逐个刷同样的说明。
                // 桥只解决加载器一维，`needs_bridge` 已排除 MC / Java 不符。
                let needs_bridge = report.capability.needs_bridge(&effective);
                if needs_bridge {
                    bridged_files.push(relative(server_dir, &report.capability.path));
                }
                let Some(blocker) = report.blocker() else {
                    continue;
                };
                // 加载器不匹配由缺桥汇总统一表达；其余成因（缺依赖 / 仅客户端）
                // 仍按文件报——它们各自需要不同的处置
                if needs_bridge && matches!(blocker, ModBlocker::Mismatch { .. }) {
                    continue;
                }
                out.push(ModBlocked {
                    file: relative(server_dir, &report.capability.path),
                    blocker,
                });
            }
            if !bridged_files.is_empty() {
                out.push(ModBlocked {
                    file: relative(server_dir, sub),
                    blocker: ModBlocker::MissingBridge {
                        loader: ModLoader::Fabric.as_str().to_owned(),
                        files: bridged_files,
                    },
                });
            }
        }
        Ok(out)
    }

    /// 向上游补齐服务端归属
    ///
    /// 需要 SHA1，而 `ModCapability` 不带哈希（领域模型不关心传输细节），
    /// 因此在这里现算。只对确实要查的条目算，不预先给全批算哈希。
    async fn fill_from_upstream(
        &self,
        upstream: &dyn ModMetadataSource,
        paths: &[PathBuf],
        pending: &[usize],
        audit: &mut ModAudit,
    ) -> Result<(), ModInspectServiceError> {
        let mut hashes = Vec::with_capacity(pending.len());
        let mut index_of_hash = Vec::with_capacity(pending.len());
        for &i in pending {
            // pending 的下标对应 audit.mods，与 paths 的顺序不一定一致
            // （读到一半可能有坏文件被剔除），因此按路径回查
            let path = &audit.mods[i].capability.path;
            let sha1 = match sha1_of(Path::new(path)) {
                Ok(h) => h,
                Err(err) => {
                    debug!(path, error = %err, "cannot hash mod file, skip upstream");
                    continue;
                }
            };
            hashes.push(sha1);
            index_of_hash.push(i);
        }
        // paths 与 pending 的对应关系仅用于文档；实际按审计结果里的路径算哈希
        let _ = paths;
        if hashes.is_empty() {
            return Ok(());
        }

        let found = upstream
            .server_support(&hashes)
            .await
            .map_err(|err| ModInspectServiceError::Upstream(err.to_string()))?;

        for side in found {
            let Some(pos) = hashes.iter().position(|h| h == &side.hash) else {
                continue;
            };
            let idx = index_of_hash[pos];
            let cap = &mut audit.mods[idx].capability;
            cap.side.client = side.client;
            cap.side.server = side.server;
            cap.side.confidence = domain::mod_::Confidence::Certain;
            cap.side.evidence.push(domain::mod_::Evidence::new(
                domain::mod_::EvidenceSource::Upstream,
                format!("上游 {upstream_name} 标注", upstream_name = upstream.name()),
            ));
            if let Some(slug) = side.slug {
                cap.side.evidence.push(domain::mod_::Evidence::new(
                    domain::mod_::EvidenceSource::Upstream,
                    format!("上游项目 {slug}"),
                ));
            }
        }
        Ok(())
    }
}

/// 用给定的额外已存在 modid（例如已启用目录）重算依赖缺失与风险
///
/// 判定收敛在这里：列表 / 启动预检 / 停用视图都用同一份依赖闭包与风险升级
/// 口径，不在入口各写一份。
pub(crate) fn apply_dependency_risk(
    reports: &mut [ModReport],
    extra_present: &[String],
    loader: Option<ModLoader>,
) {
    let mut present = extra_present.to_vec();
    present.extend(
        reports
            .iter()
            .flat_map(|report| report.capability.provided_ids()),
    );
    for report in reports {
        report.missing_deps = report.capability.missing_mandatory_deps(&present, loader);
        let mut risk = report.capability.risk();
        if !report.missing_deps.is_empty() {
            // 缺必需依赖：服务端起不来，与「仅客户端」同等严重
            risk = risk.max(Risk::Blocking);
        }
        report.risk = risk;
    }
}

/// 读取一个文件，命中目录缓存时直接复用能力；返回 `(结果, 缓存是否有变化)`
fn inspect_with_cache(
    inspector: &dyn ModInspector,
    scope: Option<&Path>,
    cache: Option<&mut ModDirCache>,
    path: &Path,
) -> (Result<ModCapability, ModInspectError>, bool) {
    let mut changed = false;
    if let (Some(dir), Some(cache)) = (scope, cache.as_deref())
        && let Some(entry) = cache.lookup(dir, path)
    {
        let mut capability = entry.capability.clone();
        capability.path = path.display().to_string();
        return (Ok(capability), false);
    }
    match inspector.inspect(path) {
        Ok(capability) => {
            if let (Some(dir), Some(cache)) = (scope, cache)
                && let Some(key) = relative_key(dir, path)
            {
                if let Some(fingerprint) = FileFingerprint::of(path) {
                    let mut stored = capability.clone();
                    stored.path = path.display().to_string();
                    cache
                        .entries
                        .insert(key, CachedModFile::new(fingerprint, stored));
                    changed = true;
                } else if cache.entries.remove(&key).is_some() {
                    changed = true;
                }
            }
            (Ok(capability), changed)
        }
        Err(err) => {
            if let (Some(dir), Some(cache)) = (scope, cache)
                && let Some(key) = relative_key(dir, path)
                && cache.entries.remove(&key).is_some()
            {
                changed = true;
            }
            (Err(err), changed)
        }
    }
}

/// 算文件的 SHA1（十六进制小写）
///
/// `pub(crate)`：`mod` 编排（`server mod` 的更新检测）要用同一份实现按哈希反查
/// 上游，两处各写一遍必然出现「一边忽略大小写一边不忽略」这类分叉。
pub(crate) fn sha1_of(path: &Path) -> Result<String, std::io::Error> {
    use sha1::{Digest, Sha1};
    let bytes = crate::fs::read(path)?;
    let digest = Sha1::digest(&bytes);
    // sha1 0.11 的 GenericArray 不实现 LowerHex，手动转十六进制
    Ok(digest.iter().fold(String::with_capacity(40), |mut acc, b| {
        use std::fmt::Write as _;
        let _ = write!(acc, "{b:02x}");
        acc
    }))
}

/// 从目录或文件路径收集 jar 列表
///
/// 目录只取**直接子项**里的 `.jar`，不递归：整合包的 `mods/` 就是一层的，
/// 递归会把作者的开发备份、`mods/disabled/` 之类一起算进来。
///
/// # Errors
///
/// 目录不可读时返回 [`FsError`]。
pub fn collect_jars(dir: &Path) -> Result<Vec<PathBuf>, FsError> {
    let mut out = Vec::new();
    let entries = crate::fs::read_dir(dir).map_err(|err| FsError::io(dir, err))?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file()
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("jar"))
        {
            out.push(path);
        }
    }
    out.sort();
    Ok(out)
}

/// 相对服务端目录的展示路径：`mods/x.jar`
///
/// 用户看到的是相对路径——绝对路径既长又会随工作区搬动而变化，报错信息
/// 里的路径应该能直接粘进 `mods/` 下的 ls。
fn relative(server_dir: &Path, path: &str) -> String {
    Path::new(path).strip_prefix(server_dir).map_or_else(
        |_| path.to_owned(),
        // 报告文本用 `/`：能直接粘进 `mods/` 下的 ls 与配置，Windows 的
        // `\` 在这里没有意义。
        |rel| rel.display().to_string().replace('\\', "/"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::mod_::{ModLoader, SideSupport, SideVerdict};

    /// 固定返回预设结果的读取器
    struct FakeInspector(Vec<ModCapability>);

    impl ModInspector for FakeInspector {
        fn inspect(&self, path: &Path) -> Result<ModCapability, ModInspectError> {
            self.0
                .iter()
                .find(|c| c.path == path.display().to_string())
                .cloned()
                .ok_or_else(|| ModInspectError::NotAnArchive {
                    path: path.to_path_buf(),
                })
        }
    }

    /// 固定返回空的上游
    struct EmptyUpstream;

    #[async_trait::async_trait]
    impl ModMetadataSource for EmptyUpstream {
        fn name(&self) -> &'static str {
            "fake"
        }
        async fn server_support(
            &self,
            _hashes: &[String],
        ) -> Result<Vec<port::mod_::UpstreamSide>, port::SourceError> {
            Ok(Vec::new())
        }
    }

    fn cap(path: &str, id: &str, server: SideSupport) -> ModCapability {
        let mut c = ModCapability::empty(path);
        c.id = Some(id.to_owned());
        c.loaders.push(ModLoader::Fabric);
        c.side = SideVerdict::declared(SideSupport::Required, server);
        c
    }

    #[tokio::test]
    async fn blocking_mods_are_reported() {
        let svc = ModInspectService::local(Arc::new(FakeInspector(vec![cap(
            "/a.jar",
            "a",
            SideSupport::Unsupported,
        )])));
        let audit = svc
            .inspect_paths(&[PathBuf::from("/a.jar")], false)
            .await
            .expect("audit");
        assert_eq!(audit.blocking().len(), 1);
        assert_eq!(audit.counts(), (0, 0, 1));
    }

    #[tokio::test]
    async fn unknown_becomes_review() {
        let svc = ModInspectService::local(Arc::new(FakeInspector(vec![cap(
            "/b.jar",
            "b",
            SideSupport::Unknown,
        )])));
        let audit = svc
            .inspect_paths(&[PathBuf::from("/b.jar")], false)
            .await
            .expect("audit");
        assert_eq!(audit.review().len(), 1);
        assert_eq!(audit.counts(), (0, 1, 0));
    }

    /// 没给目标服务端时不做匹配判定：`fit` 必须是 `None`，不能伪装成查过
    #[tokio::test]
    async fn no_target_means_no_fit() {
        let svc = ModInspectService::local(Arc::new(FakeInspector(vec![cap(
            "/a.jar",
            "a",
            SideSupport::Required,
        )])));
        let audit = svc
            .inspect_paths(&[PathBuf::from("/a.jar")], false)
            .await
            .expect("audit");
        assert!(audit.mods[0].fit.is_none());
    }

    /// 目标服务端的加载器与文件不符时给出 rejected，理由随之带出
    #[tokio::test]
    async fn mismatched_loader_is_rejected() {
        let mut a = cap("/a.jar", "a", SideSupport::Required);
        a.loaders = vec![ModLoader::Forge];
        let svc = ModInspectService::local(Arc::new(FakeInspector(vec![a])));
        let target = ServerTarget {
            loader: Some(ModLoader::Fabric),
            mc_version: Some("1.21.1".to_owned()),
            java_major: Some(21),
            bridged_loaders: Vec::new(),
        };
        let audit = svc
            .inspect_paths_for(&[PathBuf::from("/a.jar")], false, Some(&target))
            .await
            .expect("audit");
        let fit = audit.mods[0].fit.as_ref().expect("fit");
        assert_eq!(fit.verdict, FitVerdict::Rejected);
        assert_eq!(fit.loader, domain::mod_::Fit::Mismatch);
        assert!(!fit.issues.is_empty());
        // 匹配结论不覆盖风险：客/服归属照旧
        assert_eq!(audit.mods[0].risk, Risk::Ok);
    }

    /// Forge 服务端目录里有 Sinytra Connector 桥时，Fabric mod 判为可装
    ///
    /// 无此桥时同一条 Fabric mod 会被 `mismatched_loader_is_rejected` 判成
    /// 不匹配；桥的存在改变了目标服务端「能装哪些加载器」，判定收敛在领域层
    /// 的 `loads`，service 只负责把桥从扫描结果里收集出来。
    #[tokio::test]
    async fn connector_bridge_makes_fabric_mod_installable() {
        let mut bridge = cap("/mods/connector.jar", "connector", SideSupport::Required);
        bridge.loaders = Vec::new();
        bridge.bridges_to = Some(ModLoader::Fabric);
        let fabric_mod = cap("/mods/numismatic.jar", "numismatic", SideSupport::Required);
        let svc = ModInspectService::local(Arc::new(FakeInspector(vec![bridge, fabric_mod])));
        let target = ServerTarget {
            loader: Some(ModLoader::Forge),
            mc_version: Some("1.20.1".to_owned()),
            java_major: Some(17),
            bridged_loaders: Vec::new(),
        };
        let audit = svc
            .inspect_paths_for(
                &[
                    PathBuf::from("/mods/connector.jar"),
                    PathBuf::from("/mods/numismatic.jar"),
                ],
                false,
                Some(&target),
            )
            .await
            .expect("audit");
        let fabric = audit
            .mods
            .iter()
            .find(|m| m.capability.id.as_deref() == Some("numismatic"))
            .expect("fabric mod");
        let fit = fabric.fit.as_ref().expect("fit");
        assert_eq!(fit.loader, domain::mod_::Fit::Match);
        assert_eq!(fit.verdict, FitVerdict::Installable);
    }

    /// 整批文件共同支持的唯一加载器被识别为目标加载器
    #[tokio::test]
    async fn target_loader_is_inferred_from_common_support() {
        let mut a = cap("/a.jar", "a", SideSupport::Required);
        a.loaders = vec![ModLoader::Fabric, ModLoader::Quilt];
        let mut b = cap("/b.jar", "b", SideSupport::Required);
        b.loaders = vec![ModLoader::Fabric];
        let svc = ModInspectService::local(Arc::new(FakeInspector(vec![a, b])));
        let audit = svc
            .inspect_paths(&[PathBuf::from("/a.jar"), PathBuf::from("/b.jar")], false)
            .await
            .expect("audit");
        assert_eq!(audit.target_loader, Some(ModLoader::Fabric));
    }

    /// 交集不唯一时目标加载器为未知，不能拿单个加载器的清单误报
    #[tokio::test]
    async fn ambiguous_batch_has_no_target_loader() {
        let mut a = cap("/a.jar", "a", SideSupport::Required);
        a.loaders = vec![ModLoader::Fabric];
        a.depends.push(
            domain::mod_::ModDependency::new("only_in_fabric", "", true)
                .with_loader(ModLoader::Fabric),
        );
        let mut b = cap("/b.jar", "b", SideSupport::Required);
        b.loaders = vec![ModLoader::Forge];
        let svc = ModInspectService::local(Arc::new(FakeInspector(vec![a, b])));
        let audit = svc
            .inspect_paths(&[PathBuf::from("/a.jar"), PathBuf::from("/b.jar")], false)
            .await
            .expect("audit");
        assert_eq!(audit.target_loader, None);
        // 目标未知：带加载器归属的依赖不参与，避免假缺失
        assert!(audit.mods[0].missing_deps.is_empty());
        assert_eq!(audit.mods[0].risk, Risk::Ok);
    }

    /// 显式指定加载器时以它为准，即使整批交集不同
    #[tokio::test]
    async fn explicit_target_wins_over_inference() {
        let mut a = cap("/a.jar", "a", SideSupport::Required);
        a.loaders = vec![ModLoader::Fabric, ModLoader::Quilt];
        a.depends.push(
            domain::mod_::ModDependency::new("quilt_only", "", true).with_loader(ModLoader::Quilt),
        );
        let svc = ModInspectService::local(Arc::new(FakeInspector(vec![a])));
        let target = ServerTarget {
            loader: Some(ModLoader::Quilt),
            ..ServerTarget::none()
        };
        let audit = svc
            .inspect_paths_for(&[PathBuf::from("/a.jar")], false, Some(&target))
            .await
            .expect("audit");
        assert_eq!(audit.target_loader, Some(ModLoader::Quilt));
        assert_eq!(audit.mods[0].missing_deps, vec!["quilt_only"]);
    }

    /// 目标加载器下的依赖缺失仍然升级为 blocking
    #[tokio::test]
    async fn missing_dep_under_target_escalates() {
        let mut a = cap("/a.jar", "a", SideSupport::Required);
        a.loaders = vec![ModLoader::Fabric];
        a.depends.push(
            domain::mod_::ModDependency::new("satin", "", true).with_loader(ModLoader::Fabric),
        );
        let svc = ModInspectService::local(Arc::new(FakeInspector(vec![a])));
        let audit = svc
            .inspect_paths(&[PathBuf::from("/a.jar")], false)
            .await
            .expect("audit");
        assert_eq!(audit.target_loader, Some(ModLoader::Fabric));
        assert_eq!(audit.mods[0].missing_deps, vec!["satin"]);
        assert_eq!(audit.mods[0].risk, Risk::Blocking);
    }

    #[tokio::test]
    async fn missing_mandatory_dep_escalates_to_blocking() {
        let mut a = cap("/a.jar", "a", SideSupport::Required);
        a.depends
            .push(domain::mod_::ModDependency::new("absent", "", true));
        let svc = ModInspectService::local(Arc::new(FakeInspector(vec![a])));
        let audit = svc
            .inspect_paths(&[PathBuf::from("/a.jar")], false)
            .await
            .expect("audit");
        assert_eq!(audit.mods[0].missing_deps, vec!["absent"]);
        assert_eq!(audit.mods[0].risk, Risk::Blocking);
    }

    #[tokio::test]
    async fn satisfied_dep_does_not_escalate() {
        let mut a = cap("/a.jar", "a", SideSupport::Required);
        a.depends
            .push(domain::mod_::ModDependency::new("b", "", true));
        let b = cap("/b.jar", "b", SideSupport::Required);
        let svc = ModInspectService::local(Arc::new(FakeInspector(vec![a, b])));
        let audit = svc
            .inspect_paths(&[PathBuf::from("/a.jar"), PathBuf::from("/b.jar")], false)
            .await
            .expect("audit");
        let a_report = audit
            .mods
            .iter()
            .find(|m| m.capability.id.as_deref() == Some("a"))
            .expect("a");
        assert!(a_report.missing_deps.is_empty());
        assert_eq!(a_report.risk, Risk::Ok);
    }

    /// 上下文里的文件满足依赖：已装的东西不该被判成缺失
    ///
    /// 场景：`mods/` 里已有 `satin`，装一个依赖 `satin` 的 mod。闭包只看
    /// 检测对象本身的话会误报缺失，用户只能 `--force`。
    #[tokio::test]
    async fn context_satisfies_dependencies() {
        let mut a = cap("/staging/a.jar", "a", SideSupport::Required);
        a.depends
            .push(domain::mod_::ModDependency::new("satin", "", true));
        let satin = cap("/mods/satin.jar", "satin", SideSupport::Required);
        let svc = ModInspectService::local(Arc::new(FakeInspector(vec![a, satin.clone()])));
        let audit = svc
            .inspect_with_context(
                &[PathBuf::from("/staging/a.jar")],
                &[PathBuf::from("/mods/satin.jar")],
                false,
                None,
            )
            .await
            .expect("audit");
        // 上下文只贡献 modid，不进结果
        assert_eq!(audit.mods.len(), 1);
        assert!(audit.mods[0].missing_deps.is_empty(), "{:?}", audit.mods[0]);
        assert_eq!(audit.mods[0].risk, Risk::Ok);
    }

    /// 上下文读不出来等价于「文件不在」：不报错，也不满足依赖
    #[tokio::test]
    async fn unreadable_context_does_not_satisfy_dependencies() {
        let mut a = cap("/staging/a.jar", "a", SideSupport::Required);
        a.depends
            .push(domain::mod_::ModDependency::new("satin", "", true));
        // FakeInspector 里没有 /mods/gone.jar，inspect 会失败
        let svc = ModInspectService::local(Arc::new(FakeInspector(vec![a])));
        let audit = svc
            .inspect_with_context(
                &[PathBuf::from("/staging/a.jar")],
                &[PathBuf::from("/mods/gone.jar")],
                false,
                None,
            )
            .await
            .expect("audit");
        assert_eq!(audit.mods.len(), 1);
        assert_eq!(audit.mods[0].missing_deps, vec!["satin"]);
        assert_eq!(audit.mods[0].risk, Risk::Blocking);
        assert!(audit.unreadable.is_empty(), "上下文的坏文件不进结果");
    }

    #[tokio::test]
    async fn unreadable_file_does_not_abort_batch() {
        let svc = ModInspectService::local(Arc::new(FakeInspector(vec![cap(
            "/ok.jar",
            "ok",
            SideSupport::Required,
        )])));
        let audit = svc
            .inspect_paths(
                &[PathBuf::from("/ok.jar"), PathBuf::from("/bad.jar")],
                false,
            )
            .await
            .expect("audit");
        assert_eq!(audit.mods.len(), 1);
        assert_eq!(audit.unreadable.len(), 1);
        assert_eq!(audit.unreadable[0].0, "/bad.jar");
    }

    #[tokio::test]
    async fn upstream_not_queried_when_disallowed() {
        let svc = ModInspectService::with_upstream(
            Arc::new(FakeInspector(vec![cap(
                "/a.jar",
                "a",
                SideSupport::Unknown,
            )])),
            Arc::new(EmptyUpstream),
        );
        let audit = svc
            .inspect_paths(&[PathBuf::from("/a.jar")], false)
            .await
            .expect("audit");
        assert!(!audit.queried_upstream);
    }

    /// 真目录里的 jar 由 `collect_jars` 扫出来，缺桥按目录聚合成一条
    ///
    /// 启动预检走的就是 `blockers_in_dir`：每个 Fabric 专用 mod 各刷一遍
    /// 「只支持 fabric」会把控制台刷满，而它们的处置是同一条——补 Sinytra
    /// Connector。
    #[tokio::test]
    async fn blockers_in_dir_aggregates_missing_bridge() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path().join("mods");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let files: Vec<PathBuf> = ["numismatic.jar", "owo.jar", "connector-extras.jar"]
            .iter()
            .map(|name| dir.join(name))
            .collect();
        for file in &files {
            std::fs::write(file, b"x").expect("write");
        }
        let caps = files
            .iter()
            .enumerate()
            .map(|(index, file)| {
                cap(
                    &file.to_string_lossy(),
                    &format!("m{index}"),
                    SideSupport::Required,
                )
            })
            .collect();
        let svc = ModInspectService::local(Arc::new(FakeInspector(caps)));
        let target = ServerTarget {
            loader: Some(ModLoader::Forge),
            mc_version: Some("1.20.1".to_owned()),
            java_major: Some(17),
            bridged_loaders: Vec::new(),
        };
        let blocked = svc.blockers_in_dir(tmp.path(), &target).expect("blockers");
        assert_eq!(blocked.len(), 1, "{blocked:?}");
        assert_eq!(blocked[0].file, "mods");
        match &blocked[0].blocker {
            ModBlocker::MissingBridge { loader, files } => {
                assert_eq!(loader, "fabric");
                assert_eq!(files.len(), 3, "{files:?}");
            }
            other => panic!("expected missing bridge, got {other:?}"),
        }
    }

    /// 目录里已有桥时不再报缺桥：否则每次启动都提示补一次
    #[tokio::test]
    async fn blockers_in_dir_skips_bridge_when_installed() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path().join("mods");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let fabric = dir.join("numismatic.jar");
        let connector = dir.join("connector.jar");
        std::fs::write(&fabric, b"x").expect("write");
        std::fs::write(&connector, b"x").expect("write");
        let mut bridge = cap(
            &connector.to_string_lossy(),
            "connector",
            SideSupport::Required,
        );
        bridge.loaders = Vec::new();
        bridge.bridges_to = Some(ModLoader::Fabric);
        let caps = vec![
            cap(
                &fabric.to_string_lossy(),
                "numismatic",
                SideSupport::Required,
            ),
            bridge,
        ];
        let svc = ModInspectService::local(Arc::new(FakeInspector(caps)));
        let target = ServerTarget {
            loader: Some(ModLoader::Forge),
            mc_version: Some("1.20.1".to_owned()),
            java_major: Some(17),
            bridged_loaders: Vec::new(),
        };
        let blocked = svc.blockers_in_dir(tmp.path(), &target).expect("blockers");
        assert!(blocked.is_empty(), "{blocked:?}");
    }

    /// 加载器真的不对（不是缺桥）时仍按文件报不匹配
    #[tokio::test]
    async fn blockers_in_dir_keeps_non_bridge_mismatch() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path().join("mods");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let file = dir.join("forge-only.jar");
        std::fs::write(&file, b"x").expect("write");
        let mut forge_only = cap(&file.to_string_lossy(), "forge-only", SideSupport::Required);
        forge_only.loaders = vec![ModLoader::Forge];
        let svc = ModInspectService::local(Arc::new(FakeInspector(vec![forge_only])));
        let target = ServerTarget {
            loader: Some(ModLoader::Fabric),
            mc_version: Some("1.20.1".to_owned()),
            java_major: Some(17),
            bridged_loaders: Vec::new(),
        };
        let blocked = svc.blockers_in_dir(tmp.path(), &target).expect("blockers");
        assert_eq!(blocked.len(), 1, "{blocked:?}");
        assert!(
            matches!(blocked[0].blocker, ModBlocker::Mismatch { .. }),
            "{blocked:?}"
        );
    }

    /// 会弹窗再终止 JVM 的 mod 被单独报出来，其余维度都正常也要拦
    ///
    /// 现场形态：`missingmodschecker` 的元数据只声明 `minecraft` 与 `txnilib`
    /// （`side = BOTH`），客/服维度给不出任何结论，加载器与 MC 版本也都对得
    /// 上。唯一的问题在字节码里，因此这条不能落到 `Mismatch`（那会建议用户
    /// 「换个版本」），必须单独成类并给出停用建议。
    #[tokio::test]
    async fn blockers_in_dir_reports_gui_window_mods() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path().join("mods");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let file = dir.join("missingmodschecker-forge-1.0.2-1.20.1.jar");
        std::fs::write(&file, b"x").expect("write");
        let mut checker = cap(
            &file.to_string_lossy(),
            "missingmodschecker",
            SideSupport::Required,
        );
        checker.loaders = vec![ModLoader::Forge];
        checker.gui_window_halt = true;
        let svc = ModInspectService::local(Arc::new(FakeInspector(vec![checker])));
        let target = ServerTarget {
            loader: Some(ModLoader::Forge),
            mc_version: Some("1.20.1".to_owned()),
            java_major: Some(17),
            bridged_loaders: Vec::new(),
        };
        let blocked = svc.blockers_in_dir(tmp.path(), &target).expect("blockers");
        assert_eq!(blocked.len(), 1, "{blocked:?}");
        assert_eq!(
            blocked[0].file,
            "mods/missingmodschecker-forge-1.0.2-1.20.1.jar"
        );
        assert_eq!(blocked[0].blocker, ModBlocker::GuiWindow);
    }

    /// 只引用窗口 API、不终止 JVM 的 mod 不报
    ///
    /// 实测 `blue_skies`（`JFrame`）、`midnightlib`（`JFileChooser`）在
    /// dedicated server 上正常装载。把它们报成阻断就是纯误报，用户会照着
    /// 提示停用一个能用的 mod。
    #[tokio::test]
    async fn blockers_in_dir_ignores_window_api_without_halt() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path().join("mods");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let blue = dir.join("blue_skies-1.20.1-1.3.31.jar");
        let midnight = dir.join("midnightlib-forge-1.9.2+1.20.1.jar");
        std::fs::write(&blue, b"x").expect("write");
        std::fs::write(&midnight, b"x").expect("write");
        let mut skies = cap(&blue.to_string_lossy(), "blue_skies", SideSupport::Required);
        skies.loaders = vec![ModLoader::Forge];
        let mut lib = cap(
            &midnight.to_string_lossy(),
            "midnightlib",
            SideSupport::Required,
        );
        lib.loaders = vec![ModLoader::Forge];
        let svc = ModInspectService::local(Arc::new(FakeInspector(vec![skies, lib])));
        let target = ServerTarget {
            loader: Some(ModLoader::Forge),
            mc_version: Some("1.20.1".to_owned()),
            java_major: Some(17),
            bridged_loaders: Vec::new(),
        };
        let blocked = svc.blockers_in_dir(tmp.path(), &target).expect("blockers");
        assert!(blocked.is_empty(), "{blocked:?}");
    }

    /// 弹窗信号优先于缺依赖：这类文件补什么依赖都起不来
    #[tokio::test]
    async fn gui_window_takes_precedence_over_missing_deps() {
        let mut checker = cap("/a.jar", "checker", SideSupport::Required);
        checker.gui_window_halt = true;
        let audit = ModInspectService::local(Arc::new(FakeInspector(vec![checker])))
            .inspect_paths(&[PathBuf::from("/a.jar")], false)
            .await
            .expect("audit");
        let blocker = audit.mods[0].blocker().expect("blocker");
        assert_eq!(blocker, ModBlocker::GuiWindow);
    }

    struct CountingInspector {
        inner: FakeInspector,
        calls: std::sync::atomic::AtomicUsize,
    }

    impl CountingInspector {
        fn new(caps: Vec<ModCapability>) -> Self {
            Self {
                inner: FakeInspector(caps),
                calls: std::sync::atomic::AtomicUsize::new(0),
            }
        }

        fn calls(&self) -> usize {
            self.calls.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    impl ModInspector for CountingInspector {
        fn inspect(&self, path: &Path) -> Result<ModCapability, ModInspectError> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.inspect(path)
        }
    }

    #[tokio::test]
    async fn cache_reuses_unchanged_files_across_service_instances() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path().join("mods");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let a = dir.join("a.jar");
        let b = dir.join("b.jar");
        std::fs::write(&a, b"aaaa").expect("write");
        std::fs::write(&b, b"bbbb").expect("write");
        let caps = vec![
            cap(&a.to_string_lossy(), "a", SideSupport::Required),
            cap(&b.to_string_lossy(), "b", SideSupport::Required),
        ];
        let inspector = Arc::new(CountingInspector::new(caps.clone()));
        let root = tmp.path().join("cache");
        let cache = Arc::new(ModInspectionCache::new(&root));
        let svc = ModInspectService::local(Arc::clone(&inspector) as Arc<dyn ModInspector>)
            .with_cache(Arc::clone(&cache));
        let paths = vec![a.clone(), b.clone()];

        let first = svc
            .inspect_with_context_in_dir(&dir, &paths, &[], false, None)
            .await
            .expect("first");
        assert_eq!(first.mods.len(), 2);
        assert_eq!(inspector.calls(), 2);

        let second = svc
            .inspect_with_context_in_dir(&dir, &paths, &[], false, None)
            .await
            .expect("second");
        assert_eq!(second.mods.len(), 2);
        assert_eq!(inspector.calls(), 2, "未变化文件不应重读");

        // 新服务实例 + 新缓存实例从磁盘读回
        let inspector2 = Arc::new(CountingInspector::new(caps));
        let svc2 = ModInspectService::local(Arc::clone(&inspector2) as Arc<dyn ModInspector>)
            .with_cache(Arc::new(ModInspectionCache::new(&root)));
        let third = svc2
            .inspect_with_context_in_dir(&dir, &paths, &[], false, None)
            .await
            .expect("third");
        assert_eq!(third.mods.len(), 2);
        assert_eq!(inspector2.calls(), 0, "磁盘缓存应被复用");
    }

    #[tokio::test]
    async fn cache_reinspects_changed_file_and_recomputes_dependencies() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path().join("mods");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let a = dir.join("a.jar");
        let b = dir.join("b.jar");
        std::fs::write(&a, b"aaaa").expect("write");
        std::fs::write(&b, b"bbbb").expect("write");
        let mut a_cap = cap(&a.to_string_lossy(), "a", SideSupport::Required);
        a_cap
            .depends
            .push(domain::mod_::ModDependency::new("b", "", true));
        let b_cap = cap(&b.to_string_lossy(), "b", SideSupport::Required);
        let inspector = Arc::new(CountingInspector::new(vec![a_cap, b_cap]));
        let cache = Arc::new(ModInspectionCache::new(tmp.path().join("cache")));
        let svc = ModInspectService::local(Arc::clone(&inspector) as Arc<dyn ModInspector>)
            .with_cache(cache);
        let paths = vec![a.clone(), b.clone()];

        let first = svc
            .inspect_with_context_in_dir(&dir, &paths, &[], false, None)
            .await
            .expect("first");
        assert!(first.mods[0].missing_deps.is_empty());
        assert_eq!(inspector.calls(), 2);

        // 只改 b：只重读 b，a 的依赖闭包仍成立
        std::fs::write(&b, b"bbbbbb").expect("rewrite b");
        let second = svc
            .inspect_with_context_in_dir(&dir, &paths, &[], false, None)
            .await
            .expect("second");
        assert_eq!(inspector.calls(), 3, "只应重读变化的 b");
        assert!(second.mods[0].missing_deps.is_empty());

        // 移除 b：a 未变化不重读，但依赖闭包必须重新算出缺失
        let only_a = vec![a.clone()];
        let third = svc
            .inspect_with_context_in_dir(&dir, &only_a, &[], false, None)
            .await
            .expect("third");
        assert_eq!(inspector.calls(), 3, "a 未变化，不应重读");
        assert_eq!(third.mods[0].missing_deps, vec!["b"]);
        assert_eq!(third.mods[0].risk, Risk::Blocking);
    }

    #[test]
    fn blockers_in_dir_reuses_cache() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path().join("mods");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let a = dir.join("a.jar");
        std::fs::write(&a, b"aaaa").expect("write");
        let inspector = Arc::new(CountingInspector::new(vec![cap(
            &a.to_string_lossy(),
            "a",
            SideSupport::Required,
        )]));
        let cache = Arc::new(ModInspectionCache::new(tmp.path().join("cache")));
        let svc = ModInspectService::local(Arc::clone(&inspector) as Arc<dyn ModInspector>)
            .with_cache(cache);
        let target = ServerTarget {
            loader: Some(ModLoader::Fabric),
            mc_version: Some("1.21.1".to_owned()),
            java_major: Some(21),
            bridged_loaders: Vec::new(),
        };

        assert!(
            svc.blockers_in_dir(tmp.path(), &target)
                .expect("first")
                .is_empty()
        );
        assert_eq!(inspector.calls(), 1);
        assert!(
            svc.blockers_in_dir(tmp.path(), &target)
                .expect("second")
                .is_empty()
        );
        assert_eq!(inspector.calls(), 1, "启动预检应复用缓存");
    }

    #[tokio::test]
    async fn cache_preserves_dependencies_across_instances() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path().join("mods");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let a = dir.join("a.jar");
        let b = dir.join("b.jar");
        std::fs::write(&a, b"aaaa").expect("write");
        std::fs::write(&b, b"bbbb").expect("write");
        let mut a_cap = cap(&a.to_string_lossy(), "a", SideSupport::Required);
        a_cap
            .depends
            .push(domain::mod_::ModDependency::new("b", "", true));
        let b_cap = cap(&b.to_string_lossy(), "b", SideSupport::Required);
        let root = tmp.path().join("cache");
        let cache = Arc::new(ModInspectionCache::new(&root));
        let inspector = Arc::new(CountingInspector::new(vec![a_cap, b_cap]));
        let svc = ModInspectService::local(Arc::clone(&inspector) as Arc<dyn ModInspector>)
            .with_cache(cache);
        svc.inspect_with_context_in_dir(&dir, &[a.clone(), b.clone()], &[], false, None)
            .await
            .expect("seed");
        assert_eq!(inspector.calls(), 2);

        let inspector2 = Arc::new(CountingInspector::new(Vec::new()));
        let svc2 = ModInspectService::local(Arc::clone(&inspector2) as Arc<dyn ModInspector>)
            .with_cache(Arc::new(ModInspectionCache::new(&root)));
        let audit = svc2
            .inspect_with_context_in_dir(&dir, std::slice::from_ref(&a), &[], false, None)
            .await
            .expect("cached dependency");
        assert_eq!(inspector2.calls(), 0);
        assert_eq!(audit.mods[0].missing_deps, vec!["b".to_owned()]);
    }

    #[tokio::test]
    async fn corrupt_cache_falls_back_to_full_inspection() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path().join("mods");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let a = dir.join("a.jar");
        std::fs::write(&a, b"aaaa").expect("write");
        let cap_a = cap(&a.to_string_lossy(), "a", SideSupport::Required);
        let root = tmp.path().join("cache");
        let cache = Arc::new(ModInspectionCache::new(&root));
        let inspector = Arc::new(CountingInspector::new(vec![cap_a.clone()]));
        let svc = ModInspectService::local(Arc::clone(&inspector) as Arc<dyn ModInspector>)
            .with_cache(Arc::clone(&cache));
        svc.inspect_with_context_in_dir(&dir, std::slice::from_ref(&a), &[], false, None)
            .await
            .expect("seed");
        assert_eq!(inspector.calls(), 1);

        let cache_file = std::fs::read_dir(&root)
            .expect("cache dir")
            .flatten()
            .map(|entry| entry.path())
            .find(|path| path.extension().is_some_and(|ext| ext == "json"))
            .expect("cache file");
        std::fs::write(&cache_file, b"{broken").expect("corrupt");

        let inspector2 = Arc::new(CountingInspector::new(vec![cap_a]));
        let svc2 = ModInspectService::local(Arc::clone(&inspector2) as Arc<dyn ModInspector>)
            .with_cache(Arc::new(ModInspectionCache::new(&root)));
        let audit = svc2
            .inspect_with_context_in_dir(&dir, &[a], &[], false, None)
            .await
            .expect("fallback");
        assert_eq!(audit.mods.len(), 1);
        assert_eq!(inspector2.calls(), 1, "损坏缓存应回退全量检查");
    }
}
