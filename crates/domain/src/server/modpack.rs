//! Modrinth 整合包（`.mrpack`）清单模型与判定
//!
//! `.mrpack` 是一个 zip，根目录的 `modrinth.index.json` 描述这份整合包：
//! 它依赖哪个 Minecraft 版本、哪个加载器版本，以及每个要落地的文件从哪下载、
//! 是不是服务端需要。本模块只解析这份清单并做**服务端视角**的判定，不做
//! 任何 IO 或网络。
//!
//! 规范见 <https://docs.modrinth.com/modpacks/format>。
//!
//! # 为什么清单解析在领域层
//!
//! 「哪些文件要装到服务端」「用哪个加载器」「这份整合包能不能开服」三个判定
//! 都在这里。入口与 Provider 只负责把清单字节搬过来；判定一旦分散，CLI 与
//! 未来的 API / MCP 就会各写一份，进而分叉。
//!
//! # 与服务端目录的关系
//!
//! 清单里的 `path` 是**相对整合包根**的路径（如 `mods/a.jar`、
//! `config/x.toml`）。服务端目录与整合包根同构，因此这里只做路径安全校验，
//! 不重新映射目录。

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;

use thiserror::Error;

/// 清单文件名（`.mrpack` 根目录）
pub const INDEX_FILE: &str = "modrinth.index.json";

/// 清单格式版本（本项目只支持 1）
const SUPPORTED_FORMAT: u32 = 1;

/// 被禁用文件的统一后缀
///
/// Forge / `NeoForge` / Fabric 都按后缀跳过：改名的 `x.jar.disabled` 与
/// `x.jar.txt` 一样不会被加载，装了等于没装。
const DISABLED_SUFFIX: &str = ".disabled";

/// 服务端进程不读取的目录（小写比较）
///
/// 资源包与光影由客户端加载，服务端没有对应代码路径。清单里经常把它们标成
/// `server: required`（作者用客户端视角填的），按声明装会白下几十到几百 MiB。
const SERVER_IRRELEVANT_DIRS: [&str; 2] = ["resourcepacks/", "shaderpacks/"];

/// 一个文件的环境标记（`required` / `optional` / `unsupported`）
///
/// 反序列化在 `provider::modrinth::mrpack`（领域层不引入 serde，见模块文档）。
/// 刻意不加 `#[non_exhaustive]`：`Unsupported` 与其余两档处置相反，未知档
/// 不能静默归入任一侧。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvSupport {
    /// 该侧必须安装
    Required,
    /// 该侧可选（本项目按「装」处理：整合包作者通常希望前后端一致）
    Optional,
    /// 该侧不支持
    Unsupported,
}

/// 文件在两个侧上的支持情况
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileEnv {
    /// 客户端
    pub client: EnvSupport,
    /// 服务端
    pub server: EnvSupport,
}

impl FileEnv {
    /// 服务端是否需要安装这个文件
    ///
    /// `Required` 与 `Optional` 都装：`Optional` 表示「服务端可以不装」，但
    /// 整合包作者把它列进清单通常是因为它对服务端有益（如优化 mod），装上是
    /// 更符合预期的默认；`Unsupported` 明确表示服务端不该有它，必须跳过。
    #[must_use]
    pub const fn installs_on_server(self) -> bool {
        !matches!(self.server, EnvSupport::Unsupported)
    }
}

/// 清单里的一个待落地文件
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModpackFile {
    /// 相对整合包根的路径（如 `mods/a.jar`）
    pub path: String,
    /// 下载地址（按顺序尝试；空表示该文件由 overrides/ 提供，不联网）
    pub downloads: Vec<String>,
    /// 字节数
    pub size: u64,
    /// 可用校验和（sha1 / sha512）
    pub hashes: ModpackHashes,
    /// 环境标记
    pub env: Option<FileEnv>,
    /// 上游项目 ID（能从下载地址解析时）
    ///
    /// 清单不直接给项目 / 版本 ID，但 Modrinth 的下载地址是
    /// `https://cdn.modrinth.com/data/{project}/versions/{version}/{file}`，
    /// 两个 ID 都在里面。解析出来存下来，后续补依赖、查更新都能直接按 ID
    /// 定位，不必拿 modid 去搜索——搜索是猜，会挑错项目（实测 `satin`
    /// 搜出来首位是 `satin-free-wakes`）。
    pub project_id: Option<String>,
    /// 上游版本 ID（同上，从下载地址解析）
    pub version_id: Option<String>,
}

impl ModpackFile {
    /// 按清单条目构造，顺带解析下载地址里的项目 / 版本 ID
    ///
    /// ID 一律由这里推导，调用方不必各写一遍：解析规则只有一份，才不会出现
    /// 「某条路径忘了填 ID，后续拿 modid 去搜索猜错项目」。
    #[must_use]
    pub fn new(
        path: String,
        downloads: Vec<String>,
        size: u64,
        hashes: ModpackHashes,
        env: Option<FileEnv>,
    ) -> Self {
        let ids = downloads.iter().find_map(|url| modrinth_ids_from_url(url));
        let (project_id, version_id) = match ids {
            Some((project, version)) => (Some(project), Some(version)),
            None => (None, None),
        };
        Self {
            path,
            downloads,
            size,
            hashes,
            env,
            project_id,
            version_id,
        }
    }

    /// 是否落在 `mods/`（或 `plugins/`）下的 jar
    ///
    /// 只有这类文件能提供 modid，也只有它们值得按 modid 索引。
    #[must_use]
    pub fn is_plugin_jar(&self) -> bool {
        let lowered = self.path.to_ascii_lowercase();
        (lowered.starts_with("mods/") || lowered.starts_with("plugins/"))
            && Path::new(&self.path)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("jar"))
            && !self.path.ends_with(DISABLED_SUFFIX)
    }

    /// 服务端是否需要这个文件
    #[must_use]
    pub fn installs_on_server(&self) -> bool {
        self.env.is_none_or(FileEnv::installs_on_server)
    }

    /// 服务端进程是否真的会读取这个文件
    ///
    /// 与 [`Self::installs_on_server`] 是两个不同的问题：后者问「清单声明的环境
    /// 要不要装到服务端」，这里问「服务端跑起来会不会读它」。清单只声明
    /// `client` / `server` 两个轴的**支持情况**，并不描述文件在服务端有没有用处，
    /// 因此仅客户端素材常被整合包作者一并标成 `server: required`（实测某整合包
    /// 113 个文件全部声明 `required`，其中 80% 的字节服务端永远用不到）。
    ///
    /// 以下两类装了也永远不生效：
    ///
    /// - `resourcepacks/`、`shaderpacks/`：资源包与光影由**客户端**加载，
    ///   服务端进程没有任何读取它们的代码路径
    /// - `*.disabled`：加载器按后缀跳过，等同于没装
    ///
    /// 只做这两条**确定性**判定，不猜「这个 mod 是不是仅客户端」——那需要上游
    /// 元数据（见 `ModpackSource::client_only_hashes`），猜错会装出一个起不来的
    /// 服务端，或删掉本该在的文件。
    #[must_use]
    pub fn is_server_loadable(&self) -> bool {
        if self.path.ends_with(DISABLED_SUFFIX) {
            return false;
        }
        let lowered = self.path.to_ascii_lowercase();
        !SERVER_IRRELEVANT_DIRS
            .iter()
            .any(|dir| lowered.starts_with(dir))
    }

    /// 是否有可下载地址
    #[must_use]
    pub fn has_download(&self) -> bool {
        !self.downloads.is_empty()
    }
}

/// 从 Modrinth 下载地址里解析 `(项目 ID, 版本 ID)`
///
/// 地址形如 `https://cdn.modrinth.com/data/{project}/versions/{version}/{file}`。
/// 不是这个形状（第三方站、自有镜像、overrides 里的相对路径）一律返回
/// `None`——解析不出来就是不知道，不编造。
#[must_use]
pub fn modrinth_ids_from_url(url: &str) -> Option<(String, String)> {
    let rest = url
        .strip_prefix("https://cdn.modrinth.com/data/")
        .or_else(|| url.strip_prefix("http://cdn.modrinth.com/data/"))?;
    let mut parts = rest.split('/');
    let project = parts.next().filter(|part| !part.is_empty())?;
    if parts.next()? != "versions" {
        return None;
    }
    let version = parts.next().filter(|part| !part.is_empty())?;
    Some((project.to_owned(), version.to_owned()))
}

/// 清单里的哈希表
///
/// Modrinth 每个文件都同时给 sha1 与 sha512。本项目下载器只认 sha1 / sha256，
/// 因此只保留 sha1；sha512 留着供后续按哈希反查使用。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModpackHashes {
    /// sha1（十六进制）
    pub sha1: Option<String>,
    /// sha512（十六进制）
    pub sha512: Option<String>,
}

impl ModpackHashes {
    /// 取可用于下载校验的 sha1
    ///
    /// 只有格式合法（40 位十六进制）才算数：上游给空串或残缺值时应当跳过
    /// 校验，而不是拿一个永远对不上的值把下载判失败。
    #[must_use]
    pub fn sha1_checksum(&self) -> Option<crate::server::artifact::Checksum> {
        let raw = self.sha1.as_deref()?;
        if raw.len() != 40 || !raw.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        Some(crate::server::artifact::Checksum::new(
            crate::server::artifact::ChecksumAlgorithm::Sha1,
            raw,
        ))
    }
}

/// 整合包依赖的软件（`dependencies` 字段）
///
/// 上游用 `{name: version}` 的扁平对象表示，键是 `minecraft` /
/// `fabric-loader` / `forge` / `neoforge` / `quilt-loader`。这里按已知键归一
/// 成枚举，未知键保留原样（未来格式新增依赖不影响开服，只是不参与选 loader）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModpackDependencies {
    /// 原始依赖表（保留未知键）
    pub raw: BTreeMap<String, String>,
}

impl ModpackDependencies {
    /// Minecraft 版本
    #[must_use]
    pub fn minecraft(&self) -> Option<&str> {
        self.raw.get("minecraft").map(String::as_str)
    }

    /// 加载器与它的版本：`(加载器名, 版本)`
    ///
    /// 返回的名字与 `Modrinth` 的 loader facet 同名（`fabric` / `forge` /
    /// `neoforge` / `quilt`），可直接用于按版本过滤。
    #[must_use]
    pub fn loader(&self) -> Option<(&'static str, &str)> {
        const KEYS: [(&str, &str); 4] = [
            ("fabric-loader", "fabric"),
            ("neoforge", "neoforge"),
            ("forge", "forge"),
            ("quilt-loader", "quilt"),
        ];
        for (key, name) in KEYS {
            if let Some(version) = self.raw.get(key) {
                return Some((name, version.as_str()));
            }
        }
        None
    }
}

/// 解析后的整合包清单
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModpackIndex {
    /// 格式版本
    pub format_version: u32,
    /// 游戏（本项目只支持 `minecraft`）
    pub game: String,
    /// 整合包版本号（作者口径，如 `14.1.1`）
    pub version_id: String,
    /// 整合包名
    pub name: String,
    /// 依赖的软件版本
    pub dependencies: ModpackDependencies,
    /// 待落地文件
    pub files: Vec<ModpackFile>,
}

impl ModpackIndex {
    /// 服务端需要安装的文件（已过滤 `server: unsupported`）
    #[must_use]
    pub fn server_files(&self) -> Vec<&ModpackFile> {
        self.files
            .iter()
            .filter(|file| file.installs_on_server())
            .collect()
    }

    /// 服务端需要、且有下载地址的文件
    #[must_use]
    pub fn downloadable_server_files(&self) -> Vec<&ModpackFile> {
        self.server_files()
            .into_iter()
            .filter(|file| file.has_download())
            .collect()
    }

    /// 服务端需要、有下载地址、且服务端进程真的会读取的文件
    ///
    /// 下载只看这一步：判定见 [`ModpackFile::is_server_loadable`]。装到服务端
    /// 目录的文件集合仍是 [`Self::server_files`]，这里只负责不白下字节。
    #[must_use]
    pub fn fetchable_server_files(&self) -> Vec<&ModpackFile> {
        self.downloadable_server_files()
            .into_iter()
            .filter(|file| file.is_server_loadable())
            .collect()
    }

    /// 该整合包要求的 Minecraft 版本
    ///
    /// # Errors
    ///
    /// 清单没有声明 `minecraft` 依赖时返回 [`ModpackError::MissingMinecraft`]
    pub fn minecraft_version(&self) -> Result<&str, ModpackError> {
        self.dependencies
            .minecraft()
            .ok_or(ModpackError::MissingMinecraft)
    }

    /// 该整合包要求的主加载器
    ///
    /// 返回 `None` 表示这是原版整合包（只有数据包 / 资源包），应由原版核心承载。
    #[must_use]
    pub fn loader(&self) -> Option<(&'static str, &str)> {
        self.dependencies.loader()
    }
}

/// 整合包成员的依赖关系图
///
/// 用来回答一个问题：**服务端到底要装哪些成员**。输入是三份上游事实
/// （谁属于哪个项目、谁声明了哪些必需依赖、哪个项目被标成仅客户端），
/// 输出是「真正会装」的成员集合。
///
/// # 为什么需要不动点
///
/// 只做一次「谁被依赖」的统计是错的，因为**被跳过的成员不该为别人提供
/// 依赖保护**。反例来自真实整合包：`sodium` 被 `indium` / `iris` /
/// `reeses` 依赖，而这三个自己都是仅客户端、都会被跳过。一次统计会把
/// `sodium` 判成「有人依赖」而留下，服务端照样起不来。跳出这一步的
/// 依赖关系不复存在，必须先删掉跳过者，再看剩下的人需要什么。
///
/// 反过来，留下的成员需要的库即使自己被标成仅客户端也必须装（`satin`
/// 一类提供 API 的项目常被标 `unsupported`，却是别的 mod 的硬依赖）。
/// 因此从「服务端可用」的成员出发，沿必需依赖反复扩张到不再有新成员，
/// 就是最终要装的集合。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackMemberGraph {
    /// 文件哈希 → 该文件所属的项目 ID
    pub project_of: BTreeMap<String, String>,
    /// 文件哈希 → 该文件声明为必需依赖的项目 ID
    pub requires: BTreeMap<String, Vec<String>>,
    /// 上游把整个项目标成仅客户端的文件哈希
    pub client_only: BTreeSet<String>,
    /// 清单把文件的 `env.server` 声明为 `unsupported` 的哈希
    ///
    /// 与 [`Self::client_only`] 是两条独立来源：前者来自整合包清单，后者来自
    /// 上游项目元数据。两者都可能丢掉别的成员硬依赖的库——实测整合包把
    /// `athena` / `fusion` 标成 `server: unsupported`，而 `CobbleFurnies` /
    /// `rechiseled` 的 `fabric.mod.json` 硬依赖它们，服务端会以
    /// `HARD_DEP_NO_CANDIDATE` 起不来。因此 env 丢弃同样要参与不动点。
    pub env_unsupported: BTreeSet<String>,
}

impl PackMemberGraph {
    /// 该成员是否被自身事实丢弃（不看依赖能否把它拉回来）
    ///
    /// 两条来源：上游把项目标成仅客户端、清单声明 `env.server: unsupported`。
    #[must_use]
    pub fn dropped(&self, hash: &str) -> bool {
        self.client_only.contains(hash) || self.env_unsupported.contains(hash)
    }

    /// 服务端真正会安装的成员（文件哈希）
    ///
    /// 起点是「没被任何事实丢弃」的成员——它们无论如何都要装；然后反复把
    /// 「被已装成员必需依赖、且自己能提供该项目」的成员并进来，直到集合不再
    /// 变大。被自身事实丢弃、但被别人需要的成员由这一步回捞；回捞不到的就是
    /// 真的该跳过。
    #[must_use]
    pub fn retained(&self) -> BTreeSet<String> {
        let mut kept: BTreeSet<String> = self
            .project_of
            .keys()
            .filter(|hash| !self.dropped(hash))
            .cloned()
            .collect();
        loop {
            // 只有「会装」的成员声明的必需依赖才提供保护
            let mut needed: BTreeSet<&str> = BTreeSet::new();
            for hash in &kept {
                if let Some(requires) = self.requires.get(hash) {
                    needed.extend(requires.iter().map(String::as_str));
                }
            }
            let mut grew = false;
            for hash in self.project_of.keys() {
                if kept.contains(hash) || !self.dropped(hash) {
                    continue;
                }
                if let Some(project) = self.project_of.get(hash)
                    && needed.contains(project.as_str())
                {
                    kept.insert(hash.clone());
                    grew = true;
                }
            }
            if !grew {
                break;
            }
        }
        kept
    }

    /// 被自身事实丢弃、但被会装成员的必需依赖拉回的文件哈希
    ///
    /// 判定口径与 [`Self::retained`] 一致：`retained` 里那些本会被跳过的
    /// 条目。用于区分「无条件要装」与「靠依赖保住」。
    #[must_use]
    pub fn depended_on(&self) -> BTreeSet<String> {
        self.retained()
            .into_iter()
            .filter(|hash| self.dropped(hash))
            .collect()
    }

    /// 某个清单成员是否要装到服务端
    ///
    /// `retained` 先由 [`Self::retained`] 算好传进来，避免逐文件重算不动点。
    /// `env_allows` 是该文件自己的 `env.server` 声明结果。
    ///
    /// 前置条件：清单的 env 事实必须先用 [`Self::absorb_manifest_env`] 并进
    /// 这张图。两条丢弃事实（上游仅客户端、清单 env 不支持）都只能被
    /// 「会装成员的必需依赖」救回来；图里查不到的哈希（上游没收录、清单没给
    /// sha1）无法参与依赖判定，按清单声明处置——判不出来宁可多装，不能删掉
    /// 真正的服务端 mod。
    #[must_use]
    pub fn installs(
        &self,
        retained: &BTreeSet<String>,
        hash: Option<&str>,
        env_allows: bool,
    ) -> bool {
        let Some(hash) = hash else {
            return env_allows;
        };
        if self.dropped(hash) {
            return retained.contains(hash);
        }
        if self.project_of.contains_key(hash) {
            return true;
        }
        env_allows
    }

    /// 把清单声明的 `env.server: unsupported` 并进丢弃事实
    ///
    /// 上游 API 不知道整合包作者把哪个文件声明成服务端不支持，这条事实只能
    /// 从清单来。它必须和上游的 `server_side` 进同一张图：两者都会丢掉别的
    /// 成员硬依赖的库，都要由依赖不动点决定能不能救回来。
    ///
    /// 同一个 sha1 可能对应多个清单路径（同一个 jar 在两个目录各放一份）。
    /// 只有**全部**路径都声明不支持才算丢弃——任意一处声明服务端可用，这份
    /// 字节就得装，不能因为另一处声明被连带删掉。
    pub fn absorb_manifest_env(&mut self, index: &ModpackIndex) {
        let mut any_allowed: BTreeMap<&str, bool> = BTreeMap::new();
        for file in &index.files {
            let Some(hash) = file.hashes.sha1.as_deref() else {
                continue;
            };
            *any_allowed.entry(hash).or_insert(false) |= file.installs_on_server();
        }
        for (hash, allowed) in any_allowed {
            if !allowed {
                self.env_unsupported.insert(hash.to_owned());
            }
        }
    }

    /// 用落盘 jar 自报的依赖事实复核「被救援」的边是否真实
    ///
    /// [`Self::retained`] 的救援边来自上游声明（Modrinth 版本元数据里的
    /// `dependencies[].required`）。声明可能与 jar 实际不符：实测 Aged 把
    /// `modmenu` / `mcqoy` 判成被别的成员「必需」，而这些 jar 的
    /// `fabric.mod.json` 根本没有对应的 `depends`。下载前无 jar 可核，只能
    /// 先信声明；下载后用 jar 的 `depends` 终审，就能撤回这些假边。
    ///
    /// 判定只信 jar 自己：从「无条件会装」（没被自身事实丢弃）的成员出发，
    /// 只有当某个被丢弃成员的 modid（含别名）真的补上了某个已装成员**尚无
    /// 供给**的必需依赖，才把它救回来；否则撤回。这与 [`Self::retained`] 的
    /// 不动点同一口径，只是把「上游项目 ID」换成 jar 的「modid」。
    ///
    /// 与项目 ID 不同，同一个 modid 可能被多个 jar 提供（别名、Jar-in-Jar
    /// 内嵌，例如 `modmenu` 内嵌了 `fabric-api` 的若干模块）。因此不能只看
    /// 「有没有人需要」：已被别的已装成员满足的需求，不构成对某个被丢弃成员
    /// 的理由，否则会把仅仅因为内嵌了公共库的客户端 mod 一直留在服务端。
    ///
    /// `facts` 必须覆盖 [`Self::retained`] 里的**全部**哈希——任何一个 jar
    /// 读不出来都返回 `None`，调用方退回原行为（宁可多装，不能误删）。
    #[must_use]
    pub fn retained_from_jars(&self, facts: &MemberFacts) -> Option<BTreeSet<String>> {
        let retained = self.retained();
        // 事实不齐：放弃复核
        if !retained.iter().all(|hash| facts.covers(hash)) {
            return None;
        }
        // 无条件会装的那批；被丢弃的靠 jar 边重新判断
        let mut kept: BTreeSet<String> = retained
            .iter()
            .filter(|hash| !self.dropped(hash))
            .cloned()
            .collect();
        loop {
            // 已装成员的必需依赖（需求）与它们已能提供的 modid（供给）。
            // 只有「需求中尚无供给」的那部分，才需要被丢弃成员来补。
            let mut needed: BTreeSet<String> = BTreeSet::new();
            let mut satisfied: BTreeSet<String> = BTreeSet::new();
            for hash in &kept {
                if let Some(provides) = facts.provides.get(hash) {
                    satisfied.extend(provides.iter().map(|id| id.to_ascii_lowercase()));
                }
                if let Some(requires) = facts.requires.get(hash) {
                    needed.extend(requires.iter().map(|id| id.to_ascii_lowercase()));
                }
            }
            let mut grew = false;
            for hash in &retained {
                if kept.contains(hash) || !self.dropped(hash) {
                    continue;
                }
                let Some(provides) = facts.provides.get(hash) else {
                    continue;
                };
                let satisfies_unmet = provides.iter().any(|id| {
                    let id = id.to_ascii_lowercase();
                    needed.contains(&id) && !satisfied.contains(&id)
                });
                if satisfies_unmet {
                    kept.insert(hash.clone());
                    // 立刻记入供给，避免同一轮里另一个提供同一 modid 的成员
                    // 被重复救回
                    satisfied.extend(provides.iter().map(|id| id.to_ascii_lowercase()));
                    grew = true;
                }
            }
            if !grew {
                break;
            }
        }
        Some(kept)
    }
}

/// 落盘 jar 自报的依赖事实，用于复核救援边（见
/// [`PackMemberGraph::retained_from_jars`]）
///
/// 键是文件哈希，与 [`PackMemberGraph::project_of`] 同键。`provides` 是该
/// jar 能提供的 modid（自身 id + `provides` 别名），`requires` 是它声明为
/// 必需、且在服务端生效的依赖 modid。两者都是**jar 自己的说法**，与上游
/// 项目 ID 无关——加载器解析期只读这里的数据。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemberFacts {
    /// 文件哈希 → 该 jar 能提供的 modid（自身 id + `provides` 别名）
    pub provides: BTreeMap<String, Vec<String>>,
    /// 文件哈希 → 该 jar 声明为必需、且在服务端生效的依赖 modid
    pub requires: BTreeMap<String, Vec<String>>,
}

impl MemberFacts {
    /// 记录一个 jar 的事实
    pub fn insert(
        &mut self,
        hash: impl Into<String>,
        provides: Vec<String>,
        requires: Vec<String>,
    ) {
        let hash = hash.into();
        self.provides.insert(hash.clone(), provides);
        self.requires.insert(hash, requires);
    }

    /// 该哈希两侧事实是否都已记录（jar 读得出来才算）
    #[must_use]
    pub fn covers(&self, hash: &str) -> bool {
        self.provides.contains_key(hash) && self.requires.contains_key(hash)
    }
}

/// 整合包清单解析 / 校验失败
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum ModpackError {
    /// 清单不是合法 JSON 或字段类型不符
    #[error("invalid modpack index: {0}")]
    Parse(String),
    /// 不支持的文件名 / 路径（绝对路径、`..` 穿越、空路径）
    #[error("unsafe file path in modpack index: {0:?}")]
    UnsafePath(String),
    /// 格式版本不受支持
    #[error("unsupported modpack format version {0}")]
    UnsupportedFormat(u32),
    /// `game` 不是 `minecraft`
    #[error("unsupported modpack game: {0}")]
    UnsupportedGame(String),
    /// 清单没有声明 Minecraft 版本
    #[error("modpack index does not declare a minecraft dependency")]
    MissingMinecraft,
}

impl ModpackIndex {
    /// 组装并校验清单
    ///
    /// 反序列化在 Provider 侧（`provider::modrinth::mrpack`），这里只做**领域
    /// 校验**：格式版本、游戏、每个文件的路径。路径校验是必须的——清单来自
    /// 远端，`path` 直接参与本地落盘，`../` 会写到服务端目录外。
    ///
    /// # Errors
    ///
    /// 格式版本不支持、游戏不是 minecraft、或任一文件路径不安全时返回
    /// [`ModpackError`]
    pub fn new(
        format_version: u32,
        game: impl Into<String>,
        version_id: impl Into<String>,
        name: impl Into<String>,
        dependencies: ModpackDependencies,
        files: Vec<ModpackFile>,
    ) -> Result<Self, ModpackError> {
        if format_version != SUPPORTED_FORMAT {
            return Err(ModpackError::UnsupportedFormat(format_version));
        }
        let game = game.into();
        if game != "minecraft" {
            return Err(ModpackError::UnsupportedGame(game));
        }
        for file in &files {
            validate_relative_path(&file.path)?;
        }
        Ok(Self {
            format_version,
            game,
            version_id: version_id.into(),
            name: name.into(),
            dependencies,
            files,
        })
    }
}

impl fmt::Display for ModpackIndex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.name, self.version_id)
    }
}

/// 校验归档内相对路径可以安全落地
///
/// 拒绝：绝对路径、盘符（含 `:`）、`..` 段、空路径、只剩分隔符的路径。允许子目录
/// （`config/x.toml`）——整合包本来就要铺一层配置。
///
/// 清单里的路径与 `overrides/` 里的成员名来自外部归档，解压适配层落盘前也要
/// 用它：安全检查必须是同一套规则。
///
/// # Errors
///
/// 路径不安全时返回 [`ModpackError::UnsafePath`]
pub fn validate_relative_path(raw: &str) -> Result<(), ModpackError> {
    if raw.is_empty() {
        return Err(ModpackError::UnsafePath(raw.to_owned()));
    }
    // 盘符（`C:/x`）在 Unix 上不会被识别成 `Component::Prefix`，而它是绝对
    // 路径的等价物：直接按字符拒绝，跨平台口径一致
    if raw.contains(':') {
        return Err(ModpackError::UnsafePath(raw.to_owned()));
    }
    let path = Path::new(raw);
    if path.is_absolute() {
        return Err(ModpackError::UnsafePath(raw.to_owned()));
    }
    let mut seen = false;
    for component in path.components() {
        use std::path::Component;
        match component {
            Component::Normal(_) => seen = true,
            // `.` 可以忽略，`..` 与根 / 前缀一律拒绝
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(ModpackError::UnsafePath(raw.to_owned()));
            }
        }
    }
    if !seen {
        return Err(ModpackError::UnsafePath(raw.to_owned()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deps(pairs: &[(&str, &str)]) -> ModpackDependencies {
        ModpackDependencies {
            raw: pairs
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect(),
        }
    }

    fn file(path: &str, downloads: &[&str], env: Option<FileEnv>) -> ModpackFile {
        ModpackFile::new(
            path.to_owned(),
            downloads.iter().map(|url| (*url).to_owned()).collect(),
            1,
            ModpackHashes::default(),
            env,
        )
    }

    fn index(files: Vec<ModpackFile>, dependencies: ModpackDependencies) -> ModpackIndex {
        ModpackIndex::new(1, "minecraft", "1.0.0", "Pack", dependencies, files).expect("校验通过")
    }

    #[test]
    fn builds_index_and_reads_dependencies() {
        let index = index(
            Vec::new(),
            deps(&[("minecraft", "1.21.1"), ("fabric-loader", "0.16.0")]),
        );
        assert_eq!(index.format_version, 1);
        assert_eq!(index.game, "minecraft");
        assert_eq!(index.version_id, "1.0.0");
        assert_eq!(index.name, "Pack");
        assert_eq!(index.minecraft_version(), Ok("1.21.1"));
        assert_eq!(index.loader(), Some(("fabric", "0.16.0")));
        assert_eq!(index.to_string(), "Pack 1.0.0");
    }

    #[test]
    fn loader_detection_prefers_known_keys_and_keeps_unknown() {
        for (key, expected) in [
            ("fabric-loader", "fabric"),
            ("quilt-loader", "quilt"),
            ("forge", "forge"),
            ("neoforge", "neoforge"),
        ] {
            let index = index(Vec::new(), deps(&[("minecraft", "1.21.1"), (key, "9.9")]));
            assert_eq!(index.loader(), Some((expected, "9.9")), "{key}");
        }
        // 只有未知依赖：没有加载器（原版整合包），但原始键仍保留
        let index = index(
            Vec::new(),
            deps(&[("minecraft", "1.21.1"), ("some-future-loader", "1")]),
        );
        assert_eq!(index.loader(), None);
        assert_eq!(
            index
                .dependencies
                .raw
                .get("some-future-loader")
                .map(String::as_str),
            Some("1")
        );
    }

    #[test]
    fn missing_minecraft_is_reported() {
        let index = index(Vec::new(), deps(&[("fabric-loader", "0.16.0")]));
        assert_eq!(
            index.minecraft_version(),
            Err(ModpackError::MissingMinecraft)
        );
    }

    #[test]
    fn rejects_unsupported_format_and_game() {
        assert_eq!(
            ModpackIndex::new(2, "minecraft", "1", "P", deps(&[]), Vec::new()),
            Err(ModpackError::UnsupportedFormat(2))
        );
        assert_eq!(
            ModpackIndex::new(1, "other", "1", "P", deps(&[]), Vec::new()),
            Err(ModpackError::UnsupportedGame("other".to_owned()))
        );
    }

    #[test]
    fn rejects_unsafe_paths() {
        for path in ["../evil.jar", "/etc/passwd", "a/../../b", ".", "", "C:/x"] {
            let result = ModpackIndex::new(
                1,
                "minecraft",
                "1",
                "P",
                deps(&[]),
                vec![file(path, &["https://x/y.jar"], None)],
            );
            assert!(
                matches!(result, Err(ModpackError::UnsafePath(_))),
                "{path:?} 应被拒绝: {result:?}"
            );
        }
    }

    #[test]
    fn allows_curdir_and_nested_relative_paths() {
        for path in ["a/./b.jar", "config/sub/x.toml", "mods/a.jar"] {
            let result = ModpackIndex::new(
                1,
                "minecraft",
                "1",
                "P",
                deps(&[]),
                vec![file(path, &["https://x/y"], None)],
            );
            assert!(result.is_ok(), "{path:?} 应允许: {result:?}");
        }
    }

    #[test]
    fn server_file_filtering_respects_env_and_downloads() {
        let required = Some(FileEnv {
            client: EnvSupport::Required,
            server: EnvSupport::Required,
        });
        let server_unsupported = Some(FileEnv {
            client: EnvSupport::Required,
            server: EnvSupport::Unsupported,
        });
        let server_optional = Some(FileEnv {
            client: EnvSupport::Unsupported,
            server: EnvSupport::Optional,
        });
        let index = index(
            vec![
                file("mods/a.jar", &["https://x/a.jar"], required),
                file("mods/b.jar", &["https://x/b.jar"], server_unsupported),
                file("mods/c.jar", &["https://x/c.jar"], server_optional),
                file("mods/d.jar", &[], required),
                file("mods/e.jar", &["https://x/e.jar"], None),
            ],
            deps(&[("minecraft", "1.21.1")]),
        );
        // 服务端要装：a（required）、c（optional）、d（required 但无下载）、e（无 env 默认装）
        let server: Vec<&str> = index
            .server_files()
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        assert_eq!(
            server,
            vec!["mods/a.jar", "mods/c.jar", "mods/d.jar", "mods/e.jar"]
        );
        // 可下载的只有三份（d 由 overrides/ 提供，不联网）
        let downloadable: Vec<&str> = index
            .downloadable_server_files()
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        assert_eq!(downloadable, vec!["mods/a.jar", "mods/c.jar", "mods/e.jar"]);
    }

    #[test]
    fn env_filtering_without_env_installs() {
        let file = file("mods/x.jar", &["https://x"], None);
        assert!(file.installs_on_server());
    }

    /// 服务端永远不读的文件不下载，但**仍然算要装的**——
    /// 装的集合与下载的集合是两个问题，混起来会让「清单里有这个文件」
    /// 与「下过这个文件」互相污染。
    #[test]
    fn server_irrelevant_files_are_not_downloaded() {
        let required = Some(FileEnv {
            client: EnvSupport::Required,
            server: EnvSupport::Required,
        });
        let index = index(
            vec![
                file("mods/a.jar", &["https://x/a.jar"], required),
                file("resourcepacks/pack.zip", &["https://x/p.zip"], required),
                file("shaderpacks/s.zip", &["https://x/s.zip"], required),
                file("mods/off.jar.disabled", &["https://x/o.jar"], required),
            ],
            deps(&[("minecraft", "1.21.1")]),
        );
        // 四份都要装进服务端目录
        assert_eq!(index.server_files().len(), 4);
        assert_eq!(index.downloadable_server_files().len(), 4);
        // 只有 mods/a.jar 值得下
        let fetch: Vec<&str> = index
            .fetchable_server_files()
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        assert_eq!(fetch, vec!["mods/a.jar"]);
    }

    /// 目录名大小写不敏感：清单来自外部，`ResourcePacks/` 同样不该下
    #[test]
    fn server_irrelevant_dirs_match_case_insensitively() {
        for path in [
            "resourcepacks/a.zip",
            "ResourcePacks/a.zip",
            "SHADERPACKS/a.zip",
            "mods/a.jar.disabled",
        ] {
            let file = file(path, &["https://x"], None);
            assert!(!file.is_server_loadable(), "{path:?} 不该下载");
        }
        // 名字里含关键词但不在该目录下的正常 mod 不能被误伤
        for path in [
            "mods/resourcepacks.jar",
            "config/resourcepacks.toml",
            "mods/a.jar",
        ] {
            let file = file(path, &["https://x"], None);
            assert!(file.is_server_loadable(), "{path:?} 应该下载");
        }
    }

    #[test]
    fn sha1_checksum_requires_valid_hex() {
        let good = ModpackHashes {
            sha1: Some("a".repeat(40)),
            sha512: None,
        };
        assert!(good.sha1_checksum().is_some());

        for bad in [None, Some(String::new()), Some("xyz".to_owned())] {
            let hashes = ModpackHashes {
                sha1: bad,
                sha512: None,
            };
            assert!(hashes.sha1_checksum().is_none());
        }
    }

    /// 建一张成员依赖图：`(哈希, 项目ID, 必需依赖的项目ID, 是否仅客户端)`
    fn graph(members: &[(&str, &str, &[&str], bool)]) -> PackMemberGraph {
        let mut out = PackMemberGraph::default();
        for (hash, project, requires, client_only) in members {
            out.project_of
                .insert((*hash).to_owned(), (*project).to_owned());
            out.requires.insert(
                (*hash).to_owned(),
                requires.iter().map(|id| (*id).to_owned()).collect(),
            );
            if *client_only {
                out.client_only.insert((*hash).to_owned());
            }
        }
        out
    }

    /// 同上，但把条目标成「清单 env 声明服务端不支持」而非「上游仅客户端」
    fn env_graph(members: &[(&str, &str, &[&str], bool)]) -> PackMemberGraph {
        let mut out = graph(members);
        for (hash, _project, _requires, env_dropped) in members {
            if *env_dropped {
                out.client_only.remove(*hash);
                out.env_unsupported.insert((*hash).to_owned());
            }
        }
        out
    }

    fn names<'a>(set: impl IntoIterator<Item = &'a String>) -> Vec<&'a str> {
        set.into_iter().map(String::as_str).collect()
    }

    #[test]
    fn only_client_member_without_dependents_is_skipped() {
        let g = graph(&[
            ("h-api", "fabric-api", &[], false),
            ("h-etf", "etf", &[], true),
        ]);
        assert!(g.depended_on().is_empty());
        assert_eq!(names(&g.retained()), vec!["h-api"]);
    }

    #[test]
    fn library_needed_by_server_member_is_kept() {
        // satin 一类：自己被标仅客户端，却是 environmentz 的硬依赖
        let g = graph(&[
            ("h-env", "environmentz", &["satin"], false),
            ("h-satin", "satin", &[], true),
        ]);
        assert_eq!(names(&g.depended_on()), vec!["h-satin"]);
        assert_eq!(names(&g.retained()), vec!["h-env", "h-satin"]);
    }

    #[test]
    fn dependency_of_a_skipped_member_protects_nothing() {
        // 真实反例：indium 依赖 sodium，而 indium 自己被跳过，
        // 于是 sodium 也不该留下
        let g = graph(&[
            ("h-fabric-api", "fabric-api", &[], false),
            ("h-indium", "indium", &["sodium"], true),
            ("h-sodium", "sodium", &["fabric-api"], true),
        ]);
        assert!(g.depended_on().is_empty());
        assert_eq!(names(&g.retained()), vec!["h-fabric-api"]);
    }

    #[test]
    fn closure_follows_chained_dependencies_to_a_fixed_point() {
        // a（服务端可用）→ b（仅客户端）→ c（仅客户端）
        let g = graph(&[
            ("h-a", "a", &["b"], false),
            ("h-b", "b", &["c"], true),
            ("h-c", "c", &[], true),
            ("h-orphan", "orphan", &[], true),
        ]);
        assert_eq!(names(&g.retained()), vec!["h-a", "h-b", "h-c"]);
        assert_eq!(names(&g.depended_on()), vec!["h-b", "h-c"]);
    }

    /// 清单 env 丢弃的库同样要被依赖救回来
    ///
    /// 现场：cobbleverse 的 `athena` / `fusion` 在清单里是
    /// `env.server: unsupported`，而 `CobbleFurnies` / `rechiseled` 硬依赖
    /// 它们。env 这一层不看依赖图，只按声明过滤就会拆掉服务端的必需件。
    #[test]
    fn library_dropped_by_env_is_kept_by_dependents() {
        let g = env_graph(&[
            ("h-furnies", "cobblefurnies", &["athena"], false),
            ("h-athena", "athena", &[], true),
            ("h-sodium-extra", "sodium-extra", &[], true),
        ]);
        assert_eq!(names(&g.depended_on()), vec!["h-athena"]);
        assert_eq!(names(&g.retained()), vec!["h-athena", "h-furnies"]);
    }

    /// env 丢弃与上游仅客户端两条事实可以叠在同一个成员上，判定口径一致
    #[test]
    fn env_and_upstream_drops_share_one_closure() {
        let mut g = env_graph(&[
            ("h-mod", "mod", &["lib"], false),
            ("h-lib", "lib", &[], true),
            ("h-pure", "pure", &[], true),
        ]);
        g.client_only.insert("h-lib".to_owned());
        assert_eq!(names(&g.retained()), vec!["h-lib", "h-mod"]);
        assert_eq!(names(&g.depended_on()), vec!["h-lib"]);
    }

    /// 逐文件判定：装着装、跳过该跳过，图里查不到时按清单声明
    #[test]
    fn installs_combines_env_declaration_with_the_graph() {
        let g = env_graph(&[
            ("h-mod", "mod", &["lib"], false),
            ("h-lib", "lib", &[], true),
            ("h-pure", "pure", &[], true),
        ]);
        let retained = g.retained();
        // 服务端可用成员：装
        assert!(g.installs(&retained, Some("h-mod"), true));
        // 被依赖救回来的库：装
        assert!(g.installs(&retained, Some("h-lib"), false));
        // 没人依赖、清单说服务端不支持：跳过
        assert!(!g.installs(&retained, Some("h-pure"), false));
        // 图里没有（上游查不到 / 清单没给哈希）：按清单声明
        assert!(g.installs(&retained, Some("h-unknown"), true));
        assert!(!g.installs(&retained, Some("h-unknown"), false));
        assert!(g.installs(&retained, None, true));
    }

    /// 清单 env 声明并入丢弃事实：同哈希多路径时全不支持才算丢弃
    #[test]
    fn absorb_manifest_env_only_drops_hashes_with_no_server_side_path() {
        let server_unsupported = FileEnv {
            client: EnvSupport::Required,
            server: EnvSupport::Unsupported,
        };
        let required = FileEnv {
            client: EnvSupport::Required,
            server: EnvSupport::Required,
        };
        let hashed = |path: &str, sha1: &str, env: FileEnv| {
            ModpackFile::new(
                path.to_owned(),
                vec![format!("https://x/{path}")],
                1,
                ModpackHashes {
                    sha1: Some(sha1.to_owned()),
                    sha512: None,
                },
                Some(env),
            )
        };
        let index = index(
            vec![
                // 同一个 jar 两个路径：一处声明不支持、一处声明可用 → 不丢弃
                hashed("mods/dup.jar", "aaa", server_unsupported),
                hashed("mods/dup-copy.jar", "aaa", required),
                hashed("mods/client.jar", "bbb", server_unsupported),
                // 没有 sha1：无法并入图，由逐文件 `env_allows` 决定
                file("mods/no-hash.jar", &[], Some(server_unsupported)),
            ],
            deps(&[("minecraft", "1.21.1")]),
        );

        let mut g = PackMemberGraph::default();
        g.absorb_manifest_env(&index);
        assert_eq!(names(&g.env_unsupported), vec!["bbb"]);

        let retained = g.retained();
        assert!(g.installs(&retained, Some("aaa"), true), "另一处路径可用");
        assert!(!g.installs(&retained, Some("bbb"), false));
        assert!(g.installs(&retained, None, true));
        assert!(!g.installs(&retained, None, false));
    }

    #[test]
    fn dependency_on_a_project_outside_the_pack_changes_nothing() {
        // 整合包里没有 fabric-api（由加载器或用户另行提供），不该凭空留下东西
        let g = graph(&[("h-x", "x", &["fabric-api"], true)]);
        assert!(g.retained().is_empty());
    }

    /// 建一份 jar 事实：`(哈希, 提供的 modid, 必需的 modid)`
    fn facts(entries: &[(&str, &[&str], &[&str])]) -> MemberFacts {
        let mut out = MemberFacts::default();
        for (hash, provides, requires) in entries {
            out.insert(
                (*hash).to_owned(),
                provides.iter().map(|id| (*id).to_owned()).collect(),
                requires.iter().map(|id| (*id).to_owned()).collect(),
            );
        }
        out
    }

    /// 真救援：jar 的 `depends` 确实声明了被丢弃成员 → 保留
    #[test]
    fn retained_from_jars_keeps_a_real_rescue() {
        // 上游称 a 必需 b；b 的两份事实都证明 a 硬依赖 b
        let g = graph(&[("h-a", "a", &["b"], false), ("h-b", "b", &[], true)]);
        let f = facts(&[("h-a", &["a"], &["b"]), ("h-b", &["b"], &[])]);
        assert_eq!(
            names(&g.retained_from_jars(&f).expect("齐全")),
            vec!["h-a", "h-b"]
        );
    }

    /// 假救援：上游称 a 必需 b，而 a 的 jar 根本没声明 b → 撤回 b
    #[test]
    fn retained_from_jars_drops_a_false_rescue() {
        let g = graph(&[("h-a", "a", &["b"], false), ("h-b", "b", &[], true)]);
        let f = facts(&[("h-a", &["a"], &[]), ("h-b", &["b"], &[])]);
        assert_eq!(names(&g.retained_from_jars(&f).expect("齐全")), vec!["h-a"]);
    }

    /// 别名：依赖方用别名引用，被救援成员通过 `provides` 命中
    #[test]
    fn retained_from_jars_matches_aliases_case_insensitively() {
        let g = graph(&[("h-a", "a", &["b"], false), ("h-b", "b", &[], true)]);
        let f = facts(&[
            ("h-a", &["a"], &["B-ALIAS"]),
            ("h-b", &["b", "b-alias"], &[]),
        ]);
        assert_eq!(
            names(&g.retained_from_jars(&f).expect("齐全")),
            vec!["h-a", "h-b"]
        );
    }

    /// 有 jar 读不出来（事实不全）→ 返回 None，调用方退回原行为
    #[test]
    fn retained_from_jars_returns_none_when_any_jar_is_unreadable() {
        let g = graph(&[("h-a", "a", &["b"], false), ("h-b", "b", &[], true)]);
        // 缺 h-b 的事实
        let f = facts(&[("h-a", &["a"], &["b"])]);
        assert!(g.retained_from_jars(&f).is_none());
    }

    /// 链式救援：jar 边 A→B→C 要一路扩张到不动点
    #[test]
    fn retained_from_jars_follows_chained_jar_dependencies() {
        let g = graph(&[
            ("h-a", "a", &["b"], false),
            ("h-b", "b", &["c"], true),
            ("h-c", "c", &[], true),
            ("h-orphan", "orphan", &[], true),
        ]);
        let f = facts(&[
            ("h-a", &["a"], &["b"]),
            ("h-b", &["b"], &["c"]),
            ("h-c", &["c"], &[]),
            ("h-orphan", &["orphan"], &[]),
        ]);
        assert_eq!(
            names(&g.retained_from_jars(&f).expect("齐全")),
            vec!["h-a", "h-b", "h-c"]
        );
    }

    /// 被「也会被撤回的成员」声明依赖，不构成保护
    #[test]
    fn retained_from_jars_ignores_edges_from_dropped_members() {
        // b 被丢弃且没人真的依赖它（a 的 jar 不声明 b），b 又依赖 c：
        // c 不该因为 b 的声明被留下
        let g = graph(&[
            ("h-a", "a", &[], false),
            ("h-b", "b", &["c"], true),
            ("h-c", "c", &[], true),
        ]);
        let f = facts(&[
            ("h-a", &["a"], &[]),
            ("h-b", &["b"], &["c"]),
            ("h-c", &["c"], &[]),
        ]);
        assert_eq!(names(&g.retained_from_jars(&f).expect("齐全")), vec!["h-a"]);
    }

    /// 冗余供给：被丢弃成员提供了某个必需 modid，但别的已装成员已经提供，
    /// 不算救援。真实场景：`modmenu` 内嵌 fabric-api 模块，而 `fabric-api`
    /// 本身已装——不能因为这份重复供给把客户端 mod 留在服务端。
    #[test]
    fn retained_from_jars_does_not_rescue_a_redundant_provider() {
        let g = graph(&[
            ("h-app", "app", &["b"], false),
            ("h-api", "fabric-api", &[], false),
            ("h-b", "b", &[], true),
        ]);
        let f = facts(&[
            ("h-app", &["app"], &["fabric-api-base"]),
            ("h-api", &["fabric-api", "fabric-api-base"], &[]),
            ("h-b", &["b", "fabric-api-base"], &[]),
        ]);
        assert_eq!(
            names(&g.retained_from_jars(&f).expect("齐全")),
            vec!["h-api", "h-app"],
            "必需依赖已由已装成员满足，不应再救回重复提供者"
        );
    }

    /// 唯一供给：同样的必需 modid 没有别的已装成员提供时仍要救回
    #[test]
    fn retained_from_jars_rescues_an_unmet_provider() {
        let g = graph(&[("h-app", "app", &["b"], false), ("h-b", "b", &[], true)]);
        let f = facts(&[
            ("h-app", &["app"], &["unique-lib"]),
            ("h-b", &["b", "unique-lib"], &[]),
        ]);
        assert_eq!(
            names(&g.retained_from_jars(&f).expect("齐全")),
            vec!["h-app", "h-b"]
        );
    }
}
