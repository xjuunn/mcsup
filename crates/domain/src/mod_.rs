//! 模组 jar 的能力判定模型
//!
//! 一个 mod jar 能回答的问题分三档可靠度，判定规则全部收敛在这里：
//!
//! - **确定**：加载器类型、依赖关系、Java 编译版本（class 文件头字节）
//! - **高**：目标 MC 版本区间（元数据声明）、显式 `side` 声明
//! - **推断**：客户端 / 服务端归属。这一档**永远给三态**，判不出就是
//!   [`SideSupport::Unknown`]，不允许为了「好看」猜成 required
//!
//! # 为什么客/服判定必须三态
//!
//! 实测 Fabric 生态里 `environment` 字段几乎全是 `*`（某整合包 14 个 mod
//! 全为 `*`），这个字段实际不携带信息。同时整合包作者常把仅客户端 mod 在
//! 清单里标成 `server: required`。若把「判不出」压成二元结论，就会重演
//! 「装上客户端 mod 导致开服崩溃」这个本模块要解决的问题。
//!
//! 因此 [`SideSupport`] 有四档而不是两档，[`Risk`] 把 `Unknown` 单列为
//! `Review` 而不是 `Ok`。
//!
//! # 模块名
//!
//! `mod` 是 Rust 关键字，文件与模块名统一用 `mod_`，对外经 [`crate::mod_`]
//! 暴露。

mod crash;

pub use crash::{CrashAttribution, CrashSuspect, attribute_crash};

use std::fmt;

/// 加载器 / 生态归属
///
/// 由归档内的元数据文件判定，不是用户输入。同一 jar 可能同时支持多种
/// （Forge + `NeoForge` 双支持 mod 会在 `META-INF/` 下同时放两份 toml）。
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[non_exhaustive]
pub enum ModLoader {
    /// `fabric.mod.json`
    Fabric,
    /// `quilt.mod.json`
    Quilt,
    /// `META-INF/mods.toml`
    Forge,
    /// `META-INF/neoforge.mods.toml`
    NeoForge,
    /// `mcmod.info`（1.12 及更早）
    LegacyForge,
    /// `litemod.json`
    LiteLoader,
    /// `plugin.yml` / `paper-plugin.yml`
    Bukkit,
    /// 只含 `assets/` + `pack.mcmeta`：资源包
    ResourcePack,
    /// 只含 `data/` + `pack.mcmeta`：数据包
    DataPack,
}

impl ModLoader {
    /// 稳定机器名（CLI 参数与 JSON 字段）
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fabric => "fabric",
            Self::Quilt => "quilt",
            Self::Forge => "forge",
            Self::NeoForge => "neoforge",
            Self::LegacyForge => "legacy-forge",
            Self::LiteLoader => "liteloader",
            Self::Bukkit => "bukkit",
            Self::ResourcePack => "resourcepack",
            Self::DataPack => "datapack",
        }
    }

    /// 从用户输入的加载器名解析（`--loader`）
    ///
    /// 接受 [`Self::as_str`] 的稳定名，外加几个口语别名：`paper` / `spigot`
    /// 归到 Bukkit（服务端插件），`neoforge.mods.toml` 的旧写法 `neo` 也认。
    /// 解析不了返回 `None`，由入口报用法错误而不是猜一个。
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        let key = raw.trim().to_ascii_lowercase().replace('_', "-");
        Some(match key.as_str() {
            "fabric" => Self::Fabric,
            "quilt" => Self::Quilt,
            "forge" => Self::Forge,
            "neo" | "neoforge" => Self::NeoForge,
            "legacy-forge" | "legacyforge" => Self::LegacyForge,
            "liteloader" => Self::LiteLoader,
            "bukkit" | "paper" | "spigot" | "purpur" => Self::Bukkit,
            "resourcepack" | "resource-pack" => Self::ResourcePack,
            "datapack" | "data-pack" => Self::DataPack,
            _ => return None,
        })
    }

    /// 该加载器是否是「模组加载器」（区别于插件 / 资源包）
    #[must_use]
    pub const fn is_mod_loader(self) -> bool {
        matches!(
            self,
            Self::Fabric
                | Self::Quilt
                | Self::Forge
                | Self::NeoForge
                | Self::LegacyForge
                | Self::LiteLoader
        )
    }
}

impl fmt::Display for ModLoader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 某一侧的支持情况
///
/// 四档而非两档：`Unknown` 是「判不出」，与 `Optional`（声明为可选）
/// 是完全不同的两件事，不能合并。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub enum SideSupport {
    /// 该侧必需
    Required,
    /// 该侧可选（装上无害）
    Optional,
    /// 该侧明确不支持
    Unsupported,
    /// 判不出：元数据未声明，或声明了但不携带信息
    #[default]
    Unknown,
}

impl SideSupport {
    /// 稳定机器名
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Required => "required",
            Self::Optional => "optional",
            Self::Unsupported => "unsupported",
            Self::Unknown => "unknown",
        }
    }

    /// 该侧是否装上无害
    ///
    /// `Unknown` 返回 `true`：判不出时宁可多装（误删真正的服务端模组
    /// 比多装一个的风险更高），由 [`Risk::Review`] 提示人工确认。
    #[must_use]
    pub const fn installable(self) -> bool {
        !matches!(self, Self::Unsupported)
    }
}

impl fmt::Display for SideSupport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 结论的可靠度
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Default,
    serde::Serialize,
    serde::Deserialize,
)]
#[non_exhaustive]
pub enum Confidence {
    /// 元数据显式声明
    Certain,
    /// 强信号（如入口点缺失某侧且只有另一侧）
    High,
    /// 弱信号（启发式）
    Medium,
    /// 不足以支撑结论
    Low,
    /// 无任何信号
    #[default]
    None,
}

impl Confidence {
    /// 稳定机器名
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Certain => "certain",
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
            Self::None => "none",
        }
    }
}

impl fmt::Display for Confidence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 一条判定依据的来源
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub enum EvidenceSource {
    /// 加载器元数据文件（`fabric.mod.json` / `mods.toml` / ...）
    Manifest,
    /// 归档清单（文件路径、MANIFEST.MF）
    Archive,
    /// mixin 配置的 `client` / `server` 分段
    MixinConfig,
    /// 字节码常量池
    Bytecode,
    /// 上游 API（Modrinth）
    Upstream,
    /// 整合包清单的 `env` 字段
    ModpackIndex,
}

impl EvidenceSource {
    /// 稳定机器名
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Manifest => "manifest",
            Self::Archive => "archive",
            Self::MixinConfig => "mixin-config",
            Self::Bytecode => "bytecode",
            Self::Upstream => "upstream",
            Self::ModpackIndex => "modpack-index",
        }
    }
}

impl fmt::Display for EvidenceSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 一条判定依据
///
/// 报告里的每个结论都要能追溯到具体依据：用户不接受「工具说它是客户端
/// mod」这种没有理由的结论。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Evidence {
    /// 依据来源
    pub source: EvidenceSource,
    /// 人话说明（面向用户，不做机器解析）
    pub detail: String,
}

impl Evidence {
    /// 构造一条依据
    #[must_use]
    pub fn new(source: EvidenceSource, detail: impl Into<String>) -> Self {
        Self {
            source,
            detail: detail.into(),
        }
    }
}

/// 客 / 服归属的完整结论
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct SideVerdict {
    /// 客户端侧
    pub client: SideSupport,
    /// 服务端侧
    pub server: SideSupport,
    /// 结论可靠度
    pub confidence: Confidence,
    /// 支撑依据
    pub evidence: Vec<Evidence>,
}

impl SideVerdict {
    /// 两侧都判不出
    #[must_use]
    pub fn unknown() -> Self {
        Self::default()
    }

    /// 由显式声明构造（元数据直接说了 client / server / both）
    #[must_use]
    pub fn declared(client: SideSupport, server: SideSupport) -> Self {
        Self {
            client,
            server,
            confidence: Confidence::Certain,
            evidence: Vec::new(),
        }
    }

    /// 追加一条依据
    #[must_use]
    pub fn with_evidence(mut self, evidence: Evidence) -> Self {
        self.evidence.push(evidence);
        self
    }

    /// 是否为「仅客户端」
    #[must_use]
    pub fn is_client_only(&self) -> bool {
        self.server == SideSupport::Unsupported
    }
}

/// 一个 MC 版本区间
///
/// 元数据里的写法五花八门（`1.21.1`、`>=1.21 <1.22`、`~1.21.1`、
/// `[1.21,1.22)`），统一解析成下界 + 上界。`None` 表示该端不设限。
///
/// # 为什么不用 semver 库
///
/// Minecraft 版本号不是 semver：`1.21` 与 `1.21.1` 是**不同的两个版本**，
/// 而 semver 认为 `1.21.0 == 1.21`。用 semver 比较会把 `1.21` 判成
/// 满足 `>=1.21.1`，进而把不兼容的 mod 判成兼容。
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct VersionRange {
    /// 原始写法（原样回显，便于用户核对）
    pub raw: String,
    /// 下界（含）
    pub min: Option<String>,
    /// 上界（不含）
    pub max: Option<String>,
}

impl VersionRange {
    /// 不设限
    #[must_use]
    pub fn any() -> Self {
        Self::default()
    }

    /// 单一版本
    #[must_use]
    pub fn exact(version: impl Into<String>) -> Self {
        let v = version.into();
        Self {
            raw: v.clone(),
            min: Some(v),
            max: None,
        }
    }

    /// 是否不设限
    #[must_use]
    pub fn is_any(&self) -> bool {
        self.min.is_none() && self.max.is_none()
    }

    /// 给定 MC 版本是否落在区间内
    ///
    /// 用 Minecraft 自己的比较口径（见 [`compare_mc_version`]），不套 semver。
    #[must_use]
    pub fn contains(&self, mc: &str) -> bool {
        if let Some(min) = &self.min
            && compare_mc_version(mc, min) == std::cmp::Ordering::Less
        {
            return false;
        }
        if let Some(max) = &self.max
            && compare_mc_version(mc, max) != std::cmp::Ordering::Less
        {
            return false;
        }
        true
    }
}

/// 由 class 文件大版本号换算 Java 大版本
///
/// class 文件头的 major 与 Java 版本的关系是常量偏移：`major - 44`。
/// 例如 52 → Java 8，61 → Java 17，65 → Java 21。
///
/// 直接展示 class major（65）对用户没有意义：用户说的是「需要 Java 21」。
///
/// # 为什么放在领域层
///
/// 这是「这个 mod 需要什么 Java」的判定，属于领域知识，不是读取细节。
/// [`ModCapability::java_compiled`] 的语义就是 Java 大版本，读取方必须
/// 经由此函数换算后再填入。
#[must_use]
pub const fn java_version_from_class_major(major: u32) -> Option<u32> {
    // 45 = Java 1.1 起的起点；低于它的不是有效 class 版本
    if major < 45 {
        return None;
    }
    Some(major - 44)
}

/// 按 Minecraft 版本口径比较两个版本号
///
/// 规则：按 `.` 切分成数字段逐段比较，缺失段补 0 参与比较**但不等价**。
/// 具体说 `1.21` < `1.21.1`（缺的段当 0，`0 < 1`），而 `1.21` 与
/// `1.21.0` 视为相等——这与 Mojang 的实际发版习惯一致。
///
/// 含 `-pre` / `-rc` 等后缀的版本按「去掉后缀比较数字部分、同数字时正式版
/// 更大」处理：`1.21-pre1` < `1.21`。
#[must_use]
pub fn compare_mc_version(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;

    fn split(raw: &str) -> (Vec<u64>, bool) {
        // 后缀（-pre1 / -rc2 / -snapshot）标记为预发布
        let (numeric, has_suffix) = match raw.split_once('-') {
            Some((head, _)) => (head, true),
            None => (raw, false),
        };
        let parts = numeric
            .split('.')
            .map(|seg| seg.parse::<u64>().unwrap_or(0))
            .collect();
        (parts, has_suffix)
    }

    let (an, apre) = split(a);
    let (bn, bpre) = split(b);
    let len = an.len().max(bn.len());
    for i in 0..len {
        let av = an.get(i).copied().unwrap_or(0);
        let bv = bn.get(i).copied().unwrap_or(0);
        match av.cmp(&bv) {
            Ordering::Equal => {}
            other => return other,
        }
    }
    // 数字部分相同：正式版 > 预发布
    match (apre, bpre) {
        (false, true) => Ordering::Greater,
        (true, false) => Ordering::Less,
        _ => Ordering::Equal,
    }
}

/// 一条依赖在哪一侧生效
///
/// 对应 Forge / `NeoForge` 的 `[[dependencies.x]] side=` 字段。加载器在
/// 校验依赖前先按当前 dist 过滤：`IFMLLoadingPlugin` 的
/// `IModInfo.DependencySide.isCorrectSide()` 在 dedicated server 上对
/// `CLIENT` 返回 false，那条依赖整个不参与校验。
///
/// 实测：`embeddiumplus` 把 `embeddium` / `textrues_embeddium_options` 都
/// 声明成 `side="CLIENT"`，装到服务端照常启动；不读这个字段就会把它们
/// 报成「缺少必需依赖」，进而误判成服务端起不来。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub enum DepSide {
    /// 两侧都生效（缺省值：没写 `side` 的依赖就是这个）
    #[default]
    Both,
    /// 只在客户端校验
    Client,
    /// 只在服务端校验
    Server,
}

impl DepSide {
    /// 稳定机器名
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Both => "both",
            Self::Client => "client",
            Self::Server => "server",
        }
    }

    /// 从 `mods.toml` 的写法解析；认不出按 [`Self::Both`]
    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_uppercase().as_str() {
            "CLIENT" => Self::Client,
            "SERVER" => Self::Server,
            _ => Self::Both,
        }
    }

    /// 在服务端上是否参与校验
    ///
    /// 只有 `Client` 被排除：`Both` 与 `Server` 都在服务端生效。
    #[must_use]
    pub const fn applies_to_server(self) -> bool {
        !matches!(self, Self::Client)
    }
}

impl fmt::Display for DepSide {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 一条依赖声明
///
/// 依赖**按声明它的加载器归类**：一个 jar 可以同时带 `fabric.mod.json` 与
/// `quilt.mod.json`，两份清单的依赖各自只在自己的加载器下生效。把不同加载器
/// 的依赖合并成一张表会造出假缺失——实测 `lukis-*` 系列在 Quilt 清单里写
/// `quilt_resource_loader`（且带 `unless` 豁免），Fabric 服务端根本没有这个
/// 概念，合并后就会误判成「不可用于服务端」。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModDependency {
    /// 依赖的 modid（`minecraft` / `java` / `fabric-api` / ...）
    pub id: String,
    /// 版本要求原文（可能为空）
    pub version_range: String,
    /// 是否必需（`false` = recommends / suggests）
    pub mandatory: bool,
    /// 声明这条依赖的加载器；`None` 表示与加载器无关
    pub loader: Option<ModLoader>,
    /// 这条依赖在哪一侧生效（Forge / `NeoForge` 的 `side`）
    pub side: DepSide,
    /// 条件豁免：`present` 中任一 modid 存在时，本依赖不再必需
    ///
    /// 对应 Quilt 的 `unless` / `unless_any`：`{"id": "quilt_resource_loader",
    /// "unless": "fabric-resource-loader-v0"}` 在 Fabric 服务端由 fabric-api
    /// 满足，不应报缺失。
    pub unless: Vec<String>,
}

impl ModDependency {
    /// 构造一条不带加载器归属、无豁免的依赖
    #[must_use]
    pub fn new(id: impl Into<String>, version_range: impl Into<String>, mandatory: bool) -> Self {
        Self {
            id: id.into(),
            version_range: version_range.into(),
            mandatory,
            loader: None,
            side: DepSide::Both,
            unless: Vec::new(),
        }
    }

    /// 标注声明它的加载器
    #[must_use]
    pub fn with_loader(mut self, loader: ModLoader) -> Self {
        self.loader = Some(loader);
        self
    }

    /// 标注这条依赖生效的一侧
    #[must_use]
    pub fn with_side(mut self, side: DepSide) -> Self {
        self.side = side;
        self
    }

    /// 设定条件豁免（任一存在即不需本依赖）
    #[must_use]
    pub fn unless_any(mut self, ids: impl IntoIterator<Item = String>) -> Self {
        self.unless.extend(ids);
        self
    }

    /// 在给定「已存在 modid」集合与目标加载器下，本依赖是否成立
    ///
    /// `target` 为 `None`（未确定目标加载器）时，带加载器归属的依赖一律**不**
    /// 参与判定：没有目标就无从说它该被哪个加载器满足，报出来只会是噪声。
    ///
    /// 判定口径是**服务端**：本方法只用来回答「这台服务端起不起来吗」，
    /// 因此 `side="CLIENT"` 的依赖不参与（见 [`DepSide::applies_to_server`]）。
    #[must_use]
    pub fn applies(&self, present: &[String], target: Option<ModLoader>) -> bool {
        if !self.mandatory || !self.side.applies_to_server() || is_builtin_dep(&self.id) {
            return false;
        }
        match (self.loader, target) {
            (Some(loader), Some(target)) if loader != target => return false,
            (Some(_), None) => return false,
            _ => {}
        }
        if self.unless.iter().any(|id| present_has(present, id)) {
            return false;
        }
        !present_has(present, &self.id)
    }
}

/// 已存在集合里是否含某个 modid（大小写不敏感）
fn present_has(present: &[String], id: &str) -> bool {
    present.iter().any(|have| have.eq_ignore_ascii_case(id))
}

/// 判断某个 modid 是否由给定 id 集合提供（大小写不敏感）
#[must_use]
pub fn id_is_provided(provided: &[String], id: &str) -> bool {
    present_has(provided, id)
}

/// 判断依赖列表是否命中给定提供 id 集合（大小写不敏感）
#[must_use]
pub fn depends_on_any(dependencies: &[String], provided: &[String]) -> bool {
    dependencies.iter().any(|dep| present_has(provided, dep))
}

/// 风险等级
///
/// 判定规则在本模块（[`Risk::of`]），入口只负责渲染。三档对应三种处置：
/// `Blocking` 直接建议排除，`Review` 默认仍装但提示人工确认，`Ok` 无需关注。
/// 刻意不加 `#[non_exhaustive]`：新增等级必须同时决定默认处置与入口退出码，
/// 静默兜底会让「未判定的风险」看起来像已检查。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Risk {
    /// 无风险
    Ok,
    /// 需要人工确认（判不出客/服归属，或存在非致命疑点）
    Review,
    /// 明确不可用于服务端
    Blocking,
}

impl Risk {
    /// 稳定机器名
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Review => "review",
            Self::Blocking => "blocking",
        }
    }

    /// 由客/服结论推出风险
    ///
    /// `Unsupported` → `Blocking`；`Unknown` → `Review`；其余 `Ok`。
    /// 「判不出」绝不落到 `Ok`：那会让用户以为检查过了。
    #[must_use]
    pub fn of(side: &SideVerdict) -> Self {
        match side.server {
            SideSupport::Unsupported => Self::Blocking,
            SideSupport::Unknown => Self::Review,
            SideSupport::Required | SideSupport::Optional => Self::Ok,
        }
    }

    /// 取两个风险里更严重的
    #[must_use]
    pub fn max(self, other: Self) -> Self {
        if other > self { other } else { self }
    }
}

impl fmt::Display for Risk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 一个 mod jar 的完整检测结果
///
/// 多个布尔字段是彼此独立的检测事实（库身份、窗口阻断、入口客户端访问、加载器
/// 服务端跳过），不是状态机，不合并成枚举。
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModCapability {
    /// 归档路径（展示用，判定不依赖它）
    pub path: String,
    /// modid（元数据给出时）
    pub id: Option<String>,
    /// 显示名
    pub name: Option<String>,
    /// 元数据声明的项目主页 URL
    pub homepage: Option<String>,
    /// mod 自身版本
    pub version: Option<String>,
    /// 加载器归属（可能多个）
    pub loaders: Vec<ModLoader>,
    /// 目标 MC 版本区间
    ///
    /// 这是**收敛后**的一格：由 [`Self::set_mc_range`] 按加载器分别记录，
    /// 这里给出的是「按已声明加载器的优先顺序」能用的那一份。展示用它，
    /// 判定不要用它——判定要按目标加载器取值，见 [`Self::mc_range_for`]。
    pub mc_versions: VersionRange,
    /// 各加载器各自声明的 MC 区间
    ///
    /// 同一个 jar 可以同时带多份清单，各写各的区间：实测
    /// `Cell-Forge-1.19.2.jar` 的 `fabric.mod.json` 写 `~1.20`，
    /// 而 `META-INF/mods.toml` 写 `[1.19.2]`。合成一格必然错一半——
    /// 装在 Forge 服务端上会拿 Fabric 的区间去判，把能跑的 mod 判成不符。
    pub mc_ranges: Vec<(ModLoader, VersionRange)>,
    /// 元数据声明的 Java 大版本
    pub java_required: Option<u32>,
    /// 字节码实测的 Java 大版本（取所有 class 的最大值）
    pub java_compiled: Option<u32>,
    /// 客 / 服结论
    pub side: SideVerdict,
    /// 必需与可选依赖
    pub depends: Vec<ModDependency>,
    /// 声明不兼容的 modid
    pub breaks: Vec<String>,
    /// 内嵌的嵌套 jar 数量（`META-INF/jars/`）
    pub nested_jars: usize,
    /// 本 mod 同时提供的别名 modid
    ///
    /// Fabric 的 `provides` 字段：一个 jar 可以用多个 modid 被依赖。实测
    /// `balm` 声明 `provides: ["balm-fabric"]`，而依赖方写的是
    /// `balm-fabric`——不读这个字段就会把已满足的依赖误报成缺失。
    pub provides: Vec<String>,
    /// 上游声明的「库」身份（Fabric `custom.badges` 含 `library`）
    ///
    /// API 库的 `environment: "client"` 是误标的高发区：库本身带 `client`
    /// 入口（给客户端提供 API），但服务端也要装载它来满足依赖方的声明
    /// （实测 `satin`——shader 库，`environment: "client"`，`server_side`
    /// 上游标 `unsupported`，却是一众服务端 mod 的必需依赖）。装上服务端
    /// 后加载器正常装载，`client` 入口不会被调用。库身份把这类误标从
    /// 「明确不可用」降级为「待确认」，最终裁决留给实测启动。
    pub is_library: bool,
    /// 本 jar 是让宿主加载器额外装载其它加载器 mod 的桥
    ///
    /// 目前唯一实例是 Sinytra Connector：装在 Forge 服务端，让 Forge 同时
    /// 装载 Fabric mod（`bridges_to = Some(Fabric)`）。它自己没有任何模组
    /// 元数据（只是个 transformation service / mod locator），字节码又引用
    /// 客户端类，会被「裸 jar」启发式误判成仅客户端。单独成字段，让领域判定
    /// 据此把它当作服务端基础设施，并把 `bridges_to` 并入目标服务端可装载的
    /// 加载器集合（见 [`ServerTarget::bridged_loaders`]）。
    pub bridges_to: Option<ModLoader>,
    /// 同一个 class 里既有顶层窗口容器、又调用 `Runtime.halt`
    ///
    /// 只记**事实**：某个 class 引用了 `JFrame` / `JDialog` / `JWindow` /
    /// `awt.Frame` / `awt.Window` 之一，且常量池里有 `Runtime` 与 `halt`。
    /// 是否算「服务端缺图形会话就起不来」由 [`Self::needs_gui_session`] 判定。
    ///
    /// 为什么要单独记：专用服务端没有可操作的桌面，这类 mod 打开窗口后要么
    /// 永远等一个不会到来的关闭请求（就绪标记 `Done (` 永远不出现），要么
    /// 窗口一关就把 JVM 一起带走。实测 `missingmodschecker`：
    /// `MissingModsWindow` 里 `setVisible(true)` 之后 `Runtime.halt(0)`，
    /// 服务端卡在启动阶段。
    ///
    /// 只引用窗口 API 不算：实测 `blue_skies`（`JFrame`）、`midnightlib`
    /// （`JFileChooser`）都在 dedicated server 上正常装载。
    pub gui_window_halt: bool,
    /// 入口类的构造 / 静态初始化链无条件引用客户端专属类
    ///
    /// 只记**事实**：从 `@Mod` 入口类的 `<init>` / `<clinit>` 出发，沿同 jar
    /// 内调用追踪，某一跳直接引用 `net/minecraft/client/` 等客户端专属类，
    /// 且整条路径上没有 dist 判断（`FMLEnvironment` / `DistExecutor` / `Dist`）。
    ///
    /// 为什么单独成字段：专用服务端上这类引用会在类加载时被 Forge 的
    /// `RuntimeDistCleaner` 拒绝，抛 `ExceptionInInitializerError`，服务端连
    /// 就绪标记 `Done (` 都到不了。实测 `ReplayMod-1.0.8.jar`：
    /// `ReplayMod.<clinit>` 调 `MCVer.getMinecraft()`，后者
    /// `invokestatic Minecraft.m_91087_()`，`mods.toml` 不写任何 side。
    ///
    /// 与 [`Self::gui_window_halt`] 的区别：那个是「能起来但卡住 / 被杀」，
    /// 这个是「根本起不来」。必须是入口初始化链，客户端专用类自己的
    /// `<clinit>` 不算——专用服务端从不加载它们。
    pub init_client_access: bool,
    /// 加载器会在专用服务端整个跳过本 jar（Fabric / Quilt 的
    /// `environment: "client"`）
    ///
    /// 只记事实：`fabric.mod.json` 把 `environment` 声明为 `client`。Fabric /
    /// Quilt 加载器在专用服务端根本不装载这类 jar，连全局 mixin 也不应用
    /// （实测 Aged 的 30 个 `environment:"client"` 文件、`particular` 的全局
    /// mixin、`tipsmod` 的 client 段 mixin 都如此，服务端启动正常）。
    ///
    /// 是否据此放过由 [`Self::risk`] 判定：加载器不装载它，就不可能在启动
    /// 阶段崩溃，因此 `environment:"client"` 从 `Blocking` 降为 `Review`。
    /// 这与 [`Self::is_library`] 不同——后者按「依赖方可能需要装载它」降级，
    /// 前者按「加载器不会装载它」降级，两者可叠加。真正的 `ClientOnly`
    /// 留给「jar 没声明 client、上游却标仅客户端」：那种服务端会装载，
    /// 才可能因客户端类初始化而崩。
    pub loader_skips_on_server: bool,
}

/// 「不施加版本限制」的共享区间
///
/// [`ModCapability::mc_range_for`] 在「目标加载器被本 jar 声明、却没单独记录
/// `minecraft` 区间」时返回对它的引用。用一次性静态避免每次临时构造，也让
/// 返回值保持 `&VersionRange` 而不是 `Cow`。
fn no_constraint_range() -> &'static VersionRange {
    static RANGE: std::sync::OnceLock<VersionRange> = std::sync::OnceLock::new();
    RANGE.get_or_init(VersionRange::any)
}

impl ModCapability {
    /// 空结果：只有路径，其余待填
    #[must_use]
    pub fn empty(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            id: None,
            name: None,
            homepage: None,
            version: None,
            loaders: Vec::new(),
            mc_versions: VersionRange::any(),
            mc_ranges: Vec::new(),
            java_required: None,
            java_compiled: None,
            side: SideVerdict::unknown(),
            depends: Vec::new(),
            breaks: Vec::new(),
            nested_jars: 0,
            provides: Vec::new(),
            is_library: false,
            bridges_to: None,
            gui_window_halt: false,
            init_client_access: false,
            loader_skips_on_server: false,
        }
    }

    /// 记录某个加载器声明的 MC 区间
    ///
    /// 同一加载器重复声明时后者生效（同一份清单里 `[[dependencies.*]]` 只会
    /// 出现一个 `minecraft` 块，重复即为上游自相矛盾，取最后一条）。
    /// 记录后重算收敛值 [`Self::mc_versions`]，让「只声明了一个加载器区间」
    /// 的常见情形照旧可用。
    pub fn set_mc_range(&mut self, loader: ModLoader, range: VersionRange) {
        match self.mc_ranges.iter_mut().find(|(l, _)| *l == loader) {
            Some(slot) => slot.1 = range,
            None => self.mc_ranges.push((loader, range)),
        }
        self.mc_versions = self.collapse_mc_range();
    }

    /// 取 `target` 加载器可用的 MC 区间
    ///
    /// 三种情况：
    ///
    /// - 目标加载器有自己那份区间 → 用它；
    /// - 目标加载器是本 jar 声明的加载器之一、却没单独记录 `minecraft` 区间
    ///   → 该加载器侧「没有版本依赖」= 不施加版本限制，返回「不设限」；
    /// - 目标加载器不在本 jar 的加载器集里 → 回落到收敛值。这种 jar 拿去问
    ///   别的加载器，本来就是加载器维度不匹配，不该再叠一条假的 MC 不符。
    ///
    /// 后两种不能合并：只写 `mods.toml` 的 jar 拿去问 Fabric 服务端要回落，
    /// 但双加载器 jar（Forge + `NeoForge`）装到 Forge 上、Forge 侧没写版本
    /// 约束时，必须返回「不设限」而不是拿 `NeoForge` 侧的区间来误判。
    #[must_use]
    pub fn mc_range_for(&self, target: Option<ModLoader>) -> &VersionRange {
        let Some(target) = target else {
            return &self.mc_versions;
        };
        if let Some((_, range)) = self.mc_ranges.iter().find(|(l, _)| *l == target) {
            return range;
        }
        if self.loaders.contains(&target) {
            return no_constraint_range();
        }
        &self.mc_versions
    }

    /// 收敛值：按 [`Self::loaders`] 的顺序取第一份有记录的区间
    fn collapse_mc_range(&self) -> VersionRange {
        for loader in &self.loaders {
            if let Some((_, range)) = self.mc_ranges.iter().find(|(l, _)| l == loader) {
                return range.clone();
            }
        }
        self.mc_ranges
            .first()
            .map_or_else(VersionRange::any, |(_, range)| range.clone())
    }

    /// 综合风险等级
    ///
    /// 客/服结论是主判据；此外「必需依赖缺失」由调用方用
    /// [`Self::missing_mandatory_deps`] 另行判定并叠加。
    ///
    /// 库身份是唯一的例外通道：`environment: "client"` 的库几乎都是清单
    /// 误标（见 [`Self::is_library`]），按「明确不可用」处置会把用户锁死
    /// ——依赖方要它，搜索列表不收它，装上又拦它。降级为「待确认」：
    /// 该验证的验证流程一个不少，只是不替用户下死刑。
    #[must_use]
    pub fn risk(&self) -> Risk {
        // 加载器桥（Sinytra Connector）是服务端基础设施：没有模组元数据、
        // 字节码引用客户端类，都会把它推到「判不出」甚至「仅客户端」。但它
        // 必须在两侧装载，且无害——单独放行，不参与客/服启发式。
        if self.bridges_to.is_some() {
            return Risk::Ok;
        }
        // 打开图形窗口后终止 JVM：专用服务端没有可操作的桌面，这类文件
        // 起不来。判定依据是字节码里的「顶层窗口 + Runtime.halt」组合，
        // 属于启发式（能证明代码里有这条路，不能证明每次启动都走它），
        // 因此把下限抬到「待确认」而不是直接判死；确定的阻断由启动预检按
        // [`Self::needs_gui_session`] 单独给出。已经有更重的结论（明确
        // 仅客户端）时保持原判。
        let base = Risk::of(&self.side);
        let base = if self.gui_window_halt {
            base.max(Risk::Review)
        } else {
            base
        };
        // 没有任何模组加载器元数据：可能是资源包 / 数据包 / 损坏文件，
        // 也可能只是我们认不出。判不出就降级为待确认，而不是放行。
        if self.loaders.is_empty() && base == Risk::Ok {
            return Risk::Review;
        }
        // 上游声明自己只是库 + 清单判「仅客户端」：按误标对待，不拦死
        if self.is_library && base == Risk::Blocking {
            return Risk::Review;
        }
        // 加载器会在专用服务端整个跳过（Fabric / Quilt 的
        // `environment:"client"`）：不装载就不会在启动阶段崩，把「声明仅
        // 客户端」从「明确不可用」降为「待确认」。真正的 `ClientOnly` 留给
        // 「jar 没声明 client、上游却标仅客户端」——那种服务端会装载。
        if self.loader_skips_on_server && base == Risk::Blocking {
            return Risk::Review;
        }
        base
    }

    /// 本 mod 能提供的全部 modid（自身 id + 别名）
    ///
    /// 依赖比对应基于这个集合，而不是只看 `id`。
    #[must_use]
    pub fn provided_ids(&self) -> Vec<String> {
        let mut out: Vec<String> = self.provides.clone();
        if let Some(id) = &self.id
            && !out.iter().any(|p| p.eq_ignore_ascii_case(id))
        {
            out.push(id.clone());
        }
        out
    }

    /// 在给定已有 modid 集合下，列出缺失的必需依赖
    ///
    /// 只比对本 mod 声明的依赖与「整批文件能提供的 modid」：
    ///
    /// - 内置项（`minecraft` / `java` / 各加载器自身）不参与比对，它们由服务端
    ///   与加载器提供，不在 `mods/` 里
    /// - 依赖按声明它的加载器归类，`target` 决定采信哪一份清单（见
    ///   [`ModDependency::applies`]）；未确定目标加载器时不拿带归属的依赖吓人
    /// - 命中 `unless` 豁免的依赖不算缺失
    #[must_use]
    pub fn missing_mandatory_deps(
        &self,
        present: &[String],
        target: Option<ModLoader>,
    ) -> Vec<String> {
        self.depends
            .iter()
            .filter(|dep| dep.applies(present, target))
            .map(|dep| dep.id.clone())
            .collect()
    }
}

/// 加载器与游戏自身提供的依赖，不要求在 `mods/` 里存在
fn is_builtin_dep(id: &str) -> bool {
    matches!(
        id.to_ascii_lowercase().as_str(),
        "minecraft"
            | "java"
            | "fabricloader"
            | "fabric-loader"
            | "fabric-api"
            | "forge"
            | "neoforge"
            | "quilt_loader"
            | "quiltloader"
            | "quilted_fabric_api"
            | "minecraftforge"
    )
}

/// 安装一个 jar 之前应当如何处置
///
/// 判定只在 `domain` 一处收敛：若入口各自决定「`Blocking` 到底拦不拦」，CLI
/// 与 API 迟早给出两种结论。`--force` 的含义也由这里的 `allow_blocking` 定义，
/// 不是各命令自己解释。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum InstallVerdict {
    /// 可以直接落盘
    Allow,
    /// 可以落盘，但必须把风险提示给用户
    Review,
    /// 拒绝落盘（除非用户显式允许）
    Refuse,
}

impl InstallVerdict {
    /// 由风险等级与「用户是否已显式允许装 `Blocking`」推出处置
    ///
    /// `Blocking` + 允许 → 仍然只降级成 [`Self::Review`]：装了也要留提示，
    /// 不能让 `--force` 把「明确不可用于服务端」这件事从输出里抹掉。
    #[must_use]
    pub fn of(risk: Risk, allow_blocking: bool) -> Self {
        match risk {
            Risk::Ok => Self::Allow,
            Risk::Review => Self::Review,
            Risk::Blocking if allow_blocking => Self::Review,
            Risk::Blocking => Self::Refuse,
        }
    }

    /// 是否允许落盘
    #[must_use]
    pub fn is_allowed(self) -> bool {
        !matches!(self, Self::Refuse)
    }
}

/// 目标服务端的安装条件
///
/// 三个字段都是 `Option`，`None` 表示这一维**不参与判定**——`mod inspect`
/// 检查任意 jar 时并不知道要装到哪台服务端。两件事必须分开：
///
/// - 字段为 `None`：这一维没问
/// - [`Fit::Unknown`]：问了，但文件没给出可判定的证据
///
/// 混为一谈会把「没问」渲染成「有问题」，用户看到一片「待确认」就再也不看
/// 这一列了。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ServerTarget {
    /// 目标加载器（由服务端变体换算）
    pub loader: Option<ModLoader>,
    /// 目标 MC 版本（服务端实际跑的版本）
    pub mc_version: Option<String>,
    /// 目标 Java 大版本（服务端实际会用的那个）
    pub java_major: Option<u32>,
    /// 目标服务端额外能装载的加载器（由桥接 mod 提供）
    ///
    /// 例如 Forge 服务端装了 Sinytra Connector 后也接受 Fabric mod。这里
    /// 由上一轮扫描在目录里发现桥接 jar 时填入，正常按变体换算的 `loader`
    /// 不含它——变体只有 forge/fabric 两个可选值，不知道目录里装了桥。
    pub bridged_loaders: Vec<ModLoader>,
}

impl ServerTarget {
    /// 什么都不问
    #[must_use]
    pub fn none() -> Self {
        Self::default()
    }

    /// 并入一组桥接加载器
    #[must_use]
    pub fn with_bridged_loaders(mut self, bridged: Vec<ModLoader>) -> Self {
        self.bridged_loaders = bridged;
        self
    }

    /// 是否一维都没问
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.loader.is_none() && self.mc_version.is_none() && self.java_major.is_none()
    }
}

/// 单个维度的匹配结论
///
/// 与 [`SideSupport`] 同样不压缩成二元：`Unknown` 是「判不出」，不是
/// 「不匹配」。把判不出当成不匹配会让工具开始骗人。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Fit {
    /// 满足
    Match,
    /// 明确不满足
    Mismatch,
    /// 判不出
    #[default]
    Unknown,
}

impl Fit {
    /// 稳定机器名
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Match => "match",
            Self::Mismatch => "mismatch",
            Self::Unknown => "unknown",
        }
    }
}

impl fmt::Display for Fit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 参与匹配判定的维度
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum FitDimension {
    /// 加载器
    Loader,
    /// MC 版本
    McVersion,
    /// Java 大版本
    Java,
}

impl FitDimension {
    /// 稳定机器名
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Loader => "loader",
            Self::McVersion => "mc_version",
            Self::Java => "java",
        }
    }
}

impl fmt::Display for FitDimension {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 一条匹配说明
///
/// `Mismatch` 与「有信息量的 `Unknown`」各一条：用户要的是「为什么不行」和
/// 「差什么才能判」，不是三个字母的枚举。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FitIssue {
    /// 哪个维度
    pub dimension: FitDimension,
    /// 人话说明
    pub detail: String,
}

impl FitIssue {
    /// 构造一条
    #[must_use]
    pub fn new(dimension: FitDimension, detail: impl Into<String>) -> Self {
        Self {
            dimension,
            detail: detail.into(),
        }
    }
}

/// 「这个文件能不能装到这台服务端」的总结论
///
/// 刻意不加 `#[non_exhaustive]`：三档分别对应「装」「判不出」「拒装」，
/// 未知档不能静默并入任一处置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FitVerdict {
    /// 三个维度都满足
    Installable,
    /// 没有不匹配，但有维度判不出
    Unclear,
    /// 至少一个维度明确不满足
    Rejected,
}

impl FitVerdict {
    /// 稳定机器名
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Installable => "installable",
            Self::Unclear => "unclear",
            Self::Rejected => "rejected",
        }
    }
}

impl fmt::Display for FitVerdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 文件与目标服务端的匹配结论
///
/// # 与 [`Risk`] 的分工
///
/// `Risk` 回答「这个 jar 本身是不是服务端的东西」（客/服归属、依赖闭包），
/// 与装到哪台服务端无关；`ServerFit` 回答「它和这台服务端对不对得上」
/// （加载器、MC 版本、Java）。同一份文件在不同服务端上的 `Fit` 不同，
/// 但 `Risk` 不变——两者合并成一个数就没法分别展示，也无法解释。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerFit {
    /// 加载器维度
    pub loader: Fit,
    /// MC 版本维度
    pub mc_version: Fit,
    /// Java 维度
    pub java: Fit,
    /// 总结论
    pub verdict: FitVerdict,
    /// 逐条说明（不匹配的必有一条；判不出的看情况给）
    pub issues: Vec<FitIssue>,
}

impl ModCapability {
    /// 判定本文件能否装到 `target` 描述的服务端
    ///
    /// 判定口径：
    ///
    /// - **加载器**：文件声明的加载器里有目标加载器即满足。`Quilt` 运行时
    ///   保留 Fabric 兼容层，因此 `Quilt` 目标接受 Fabric mod；反向不成立。
    ///   1.12.2 及更早的 Forge 读 `mcmod.info`（`LegacyForge`），与 1.13+ 的
    ///   `mods.toml` 是同一加载器的两代元数据，故按目标 MC 版本放行。
    ///   其余跨加载器兼容（`NeoForge` 1.20.1 的 Forge 血统等）版本相关，
    ///   不能一概而论，宁可不判。
    /// - **MC 版本**：文件声明的区间是否含目标版本。**没声明区间算满足**：
    ///   加载器对「没有 `minecraft` 依赖」的处理就是不施加版本限制，数据包类
    ///   mod 普遍如此。只有声明了区间且目标不在区间内才判不匹配。
    /// - **Java**：按 class 文件头实测的最大版本比。**只可能给出不匹配**：
    ///   没扫到 class（数据包、扫描预算用尽）说明不了任何问题，不该因此
    ///   把结论降成「待确认」，否则每个数据包都会变成待确认。
    #[must_use]
    pub fn fit_for(&self, target: &ServerTarget) -> ServerFit {
        let mut issues = Vec::new();

        let (loader, loader_issues) = self.fit_loader(target);
        issues.extend(loader_issues);

        let mc_version = match &target.mc_version {
            None => Fit::Unknown,
            // 没声明区间不等于判不出：加载器对「没有 minecraft 依赖」的处理是
            // 不施加版本限制，Fabric / Forge 都会照常装载。数据包类 mod 普遍
            // 如此（它们只带资源，本来就不绑定版本）。把这种情况降成待确认，
            // 一台正常服务端里会有几十个条目永远停在「待确认」，这一列就没人
            // 看了——与「只扫到部分 class 就把整列作废」是同一个错误。
            //
            // 取值按**目标加载器**那份区间：同一 jar 的多份清单各写各的，
            // 拿别的加载器的区间来判会把能跑的 mod 判成不符。
            Some(_) if self.mc_range_for(target.loader).is_any() => Fit::Match,
            Some(mc) => {
                let range = self.mc_range_for(target.loader);
                if range.contains(mc) {
                    Fit::Match
                } else {
                    issues.push(FitIssue::new(
                        FitDimension::McVersion,
                        format!("声明区间 {}，服务端是 {mc}", range.raw),
                    ));
                    Fit::Mismatch
                }
            }
        };

        let java = match (target.java_major, self.java_compiled) {
            (Some(want), Some(compiled)) => {
                if compiled <= want {
                    Fit::Match
                } else {
                    issues.push(FitIssue::new(
                        FitDimension::Java,
                        format!("需要 Java {compiled}，服务端用 Java {want}"),
                    ));
                    Fit::Mismatch
                }
            }
            _ => Fit::Unknown,
        };

        // 只有「问了且判不出」的维度才可能让结论变成待确认：没问不等于有
        // 问题。MC 维度问了就不会是 `Unknown`（未声明区间按「不施加限制」
        // 处理），所以这里只剩加载器一种可能。
        let unresolved = target.loader.is_some() && loader == Fit::Unknown;
        let verdict =
            if loader == Fit::Mismatch || mc_version == Fit::Mismatch || java == Fit::Mismatch {
                FitVerdict::Rejected
            } else if unresolved {
                FitVerdict::Unclear
            } else {
                FitVerdict::Installable
            };

        ServerFit {
            loader,
            mc_version,
            java,
            verdict,
            issues,
        }
    }

    /// 目标服务端是否只差一个加载器桥就能装载本文件
    ///
    /// 用于「Forge / `NeoForge` 服务端缺 Sinytra Connector」这一种情况：文件本身
    /// 是服务端可用的，MC 版本与 Java 也都对得上，唯一不满足的是加载器——
    /// 此时补桥能解决，移除文件反而会把能跑的内容删掉。
    ///
    /// 判定口径与 [`Self::fit_for`] 一致，只是把「加载器不匹配」单独拎出来：
    /// 桥只桥加载器这一维，MC 或 Java 不符时补桥仍然起不来，不能算「只差
    /// 一个桥」。已经装桥（`target.bridged_loaders` 含 Fabric）时也不成立。
    #[must_use]
    pub fn needs_bridge(&self, target: &ServerTarget) -> bool {
        let Some(want) = target.loader else {
            return false;
        };
        if !matches!(want, ModLoader::Forge | ModLoader::NeoForge) {
            return false;
        }
        if target.bridged_loaders.contains(&ModLoader::Fabric) {
            return false;
        }
        if self.loaders.is_empty() || !self.loaders.iter().all(|l| *l == ModLoader::Fabric) {
            return false;
        }
        let fit = self.fit_for(target);
        fit.loader == Fit::Mismatch && fit.mc_version != Fit::Mismatch && fit.java != Fit::Mismatch
    }

    /// 装到专用服务端上会因为「要图形窗口」而起不来
    ///
    /// 事实由 [`Self::gui_window_halt`] 记录，这里的判定只回答一个问题：
    /// **这个目标服务端有没有可用的图形会话**。专用服务端永远没有——JVM 在
    /// 无桌面会话里 `setVisible(true)` 抛 `HeadlessException`，或者窗口建起来
    /// 等一个永远不会到来的关闭请求，随后的 `halt` 把整个服务端带走。
    ///
    /// 判定放在领域层而不是扫描层：`gui_window_halt` 是「代码里有什么」，
    /// 「这台服务端缺不缺图形会话」是部署形态的判断。以后若有桌面环境的
    /// 服务端形态（本地单人「开服并进游戏」一类），只需在这里补一个条件，
    /// 不用改扫描与入口。
    ///
    /// 桥单独放行：Sinytra Connector 内嵌 Fabric 客户端 API，字节码里窗口
    /// 相关引用是它自身的库成分，不是「会弹窗」的证据。
    #[must_use]
    pub fn needs_gui_session(&self) -> bool {
        self.gui_window_halt && self.bridges_to.is_none()
    }

    /// 加载器维度：目标服务端能否载入本文件声明的加载器之一
    ///
    /// 「能装」「缺 MC 版本待确认」「确实不匹配」三种结论必须分开：第二种若
    /// 按不匹配处置，`mod inspect --loader forge` 不配 `--mc` 就查不了其余
    /// 维度；第三种要附可行动的说明。独立成方法也让 [`Self::fit_for`] 的
    /// 三个维度各自成段，而不是在一个 match 里叠三层分支。
    fn fit_loader(&self, target: &ServerTarget) -> (Fit, Vec<FitIssue>) {
        let Some(want) = target.loader else {
            return (Fit::Unknown, Vec::new());
        };
        let mc = target.mc_version.as_deref();
        if self.loaders.is_empty() {
            return (
                Fit::Unknown,
                vec![FitIssue::new(
                    FitDimension::Loader,
                    format!("jar 内没有可识别的加载器元数据，判不出是否支持 {want}"),
                )],
            );
        }
        if self
            .loaders
            .iter()
            .any(|have| loads(want, *have, &target.bridged_loaders, mc))
        {
            return (Fit::Match, Vec::new());
        }
        // 只支持 mcmod.info，而目标 MC 未知：判不出 1.12.2 的门槛是否满足。
        // 报「待确认」而不是拒绝——按拒绝处置会把 `--loader forge` 不配
        // `--mc` 的查询锁死。
        if self
            .loaders
            .iter()
            .any(|have| legacy_forge_needs_mc(want, *have, mc))
        {
            return (
                Fit::Unknown,
                vec![FitIssue::new(
                    FitDimension::Loader,
                    "只支持 legacy-forge（mcmod.info），未给出服务端 MC 版本，判不出是否适用"
                        .to_owned(),
                )],
            );
        }
        (
            Fit::Mismatch,
            vec![FitIssue::new(
                FitDimension::Loader,
                self.unsupported_loader_detail(want, target),
            )],
        )
    }

    /// 加载器不匹配时的说明：先报双方是谁，再按可行动的出路补一句
    fn unsupported_loader_detail(&self, want: ModLoader, target: &ServerTarget) -> String {
        let have: Vec<&str> = self.loaders.iter().map(|l| l.as_str()).collect();
        let mut detail = format!("只支持 {}，服务端是 {want}", have.join(" / "));
        // mcmod.info 是 1.12.2 及更早的元数据格式，1.13+ 的 Forge 只读
        // mods.toml。只报「只支持 legacy-forge」用户不知道是版本太旧还是
        // 加载器装错，补一句门槛。
        if self.loaders.iter().all(|l| *l == ModLoader::LegacyForge) && want == ModLoader::Forge {
            detail.push_str("（mcmod.info 只在 MC 1.12.2 及更早的 Forge 上生效）");
        }
        // Fabric 专用 mod 装在 Forge / NeoForge 上只能靠 Sinytra Connector
        // 桥。没检测到桥时点明出路，否则用户看到的只是一句「加载器不匹配」，
        // 不知道还能补个桥把 mod 跑起来。
        if self.loaders.iter().all(|l| *l == ModLoader::Fabric)
            && matches!(want, ModLoader::Forge | ModLoader::NeoForge)
            && !target.bridged_loaders.contains(&ModLoader::Fabric)
        {
            detail.push_str("（Forge / NeoForge 装载 Fabric mod 需 Sinytra Connector 桥）");
        }
        detail
    }
}

/// `mcmod.info` 覆盖的最后一个 MC 版本
///
/// Forge 1.13 起改用 `META-INF/mods.toml`，1.12.2 及更早才读 `mcmod.info`。
/// 同一加载器的两代元数据格式只在后者覆盖的版本上互通，因此这条放行必须
/// 带上目标 MC 版本——不能写成「Forge 永远接受 `LegacyForge`」。
const LEGACY_FORGE_LAST_MC: &str = "1.12.2";

/// `target` 加载器能否载入 `have` 声明的 mod
///
/// `bridged` 是目标服务端通过桥（Sinytra Connector）额外支持的加载器：装了
/// 桥的 Forge 服务端能装 Fabric mod，反过来同理。桥只开通一条方向明确的
/// 通道，不改变其它加载器之间的兼容关系。
///
/// `mc_version` 只参与 `LegacyForge` 的判定：`mcmod.info` 与 `mods.toml` 是
/// Forge 的两代元数据，前者只在 1.12.2 及更早被读取；目标 MC 未知时返回
/// `false`，由调用方按「判不出」处置。
fn loads(
    target: ModLoader,
    have: ModLoader,
    bridged: &[ModLoader],
    mc_version: Option<&str>,
) -> bool {
    if target == have {
        return true;
    }
    // Quilt Loader 保留 Fabric 兼容层；反向不成立。
    // NeoForge 与 Forge 的兼容性随版本变化（1.20.1 是同一血统，1.20.2 起
    // 分道扬镳），无法用「加载器」这一维表达，因此不猜。
    if matches!((target, have), (ModLoader::Quilt, ModLoader::Fabric)) {
        return true;
    }
    if matches!((target, have), (ModLoader::Forge, ModLoader::LegacyForge)) {
        return mc_version.is_some_and(legacy_forge_mc);
    }
    bridged.contains(&have)
}

/// 目标 MC 是否落在 `mcmod.info` 生效的版本段（≤ 1.12.2）
///
/// 空串是「没问」，不是版本号，不能按 `0` 判成更早的版本。
fn legacy_forge_mc(mc: &str) -> bool {
    !mc.is_empty() && compare_mc_version(mc, LEGACY_FORGE_LAST_MC) != std::cmp::Ordering::Greater
}

/// 只差目标 MC 版本就能判定是否放行 `mcmod.info` 的 mod
///
/// 与 [`loads`] 互补：`loads` 判「能装」，这里判「判不出」。分开是因为
/// 调用方要把后者呈现成 `Fit::Unknown`（待确认），而不是不匹配。
fn legacy_forge_needs_mc(target: ModLoader, have: ModLoader, mc_version: Option<&str>) -> bool {
    matches!((target, have), (ModLoader::Forge, ModLoader::LegacyForge))
        && mc_version.is_none_or(str::is_empty)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_verdict_refuses_blocking_unless_allowed() {
        assert_eq!(InstallVerdict::of(Risk::Ok, false), InstallVerdict::Allow);
        assert_eq!(
            InstallVerdict::of(Risk::Review, false),
            InstallVerdict::Review
        );
        assert_eq!(
            InstallVerdict::of(Risk::Blocking, false),
            InstallVerdict::Refuse
        );
        // 强制放行不等于「无风险」：仍然要给用户看到提示
        assert_eq!(
            InstallVerdict::of(Risk::Blocking, true),
            InstallVerdict::Review
        );
        assert!(!InstallVerdict::of(Risk::Blocking, false).is_allowed());
        assert!(InstallVerdict::of(Risk::Blocking, true).is_allowed());
    }

    #[test]
    fn mc_version_ordering_treats_missing_segment_as_zero() {
        use std::cmp::Ordering;
        assert_eq!(compare_mc_version("1.21", "1.21.1"), Ordering::Less);
        assert_eq!(compare_mc_version("1.21.1", "1.21"), Ordering::Greater);
        assert_eq!(compare_mc_version("1.21", "1.21.0"), Ordering::Equal);
        assert_eq!(compare_mc_version("1.20.5", "1.21"), Ordering::Less);
        assert_eq!(compare_mc_version("1.9", "1.10"), Ordering::Less);
    }

    #[test]
    fn prerelease_is_less_than_release() {
        use std::cmp::Ordering;
        assert_eq!(compare_mc_version("1.21-pre1", "1.21"), Ordering::Less);
        assert_eq!(compare_mc_version("1.21", "1.21-pre1"), Ordering::Greater);
        assert_eq!(compare_mc_version("1.21-rc1", "1.21"), Ordering::Less);
    }

    #[test]
    fn range_contains_uses_mc_ordering() {
        let exact = VersionRange::exact("1.21.1");
        assert!(exact.contains("1.21.1"));
        // 关键回归：1.21 不等于 1.21.1
        assert!(!exact.contains("1.21"));

        let ranged = VersionRange {
            raw: ">=1.21 <1.22".to_owned(),
            min: Some("1.21".to_owned()),
            max: Some("1.22".to_owned()),
        };
        assert!(ranged.contains("1.21"));
        assert!(ranged.contains("1.21.1"));
        assert!(!ranged.contains("1.22"));
        assert!(!ranged.contains("1.20.6"));
    }

    #[test]
    fn any_range_contains_everything() {
        assert!(VersionRange::any().contains("1.21.1"));
        assert!(VersionRange::any().is_any());
    }

    #[test]
    fn client_only_maps_to_blocking() {
        let side = SideVerdict::declared(SideSupport::Required, SideSupport::Unsupported);
        assert_eq!(Risk::of(&side), Risk::Blocking);
    }

    /// 库身份让「仅客户端」降级为「待确认」：satin 现场的基础
    ///
    /// 实测：satin `environment: "client"`，却是一众服务端 mod 的必需依赖，
    /// 服务端装载正常。不降级的话，依赖方要它、搜索不收它、装上又拦它，
    /// 用户被三面锁死。
    #[test]
    fn library_client_only_is_review_not_blocking() {
        let mut cap = ModCapability::empty("satin.jar");
        cap.side = SideVerdict::declared(SideSupport::Required, SideSupport::Unsupported);
        cap.is_library = true;
        assert_eq!(cap.risk(), Risk::Review);
    }

    /// 库身份只降级「仅客户端」，其它 Blocking 源头不受影响
    ///
    /// 库身份不是免死金牌：字节码判出的强客户端（非 Fabric 生态）与「无任何
    /// 元数据」不该因为 badges 有 library 就放行。
    #[test]
    fn library_without_metadata_stays_review_but_nonlibrary_blocking_unchanged() {
        // 非 library 的仅客户端仍是 Blocking
        let mut cap = ModCapability::empty("iris.jar");
        cap.side = SideVerdict::declared(SideSupport::Required, SideSupport::Unsupported);
        assert_eq!(cap.risk(), Risk::Blocking);

        // library + 无加载器元数据：本来就因「无元数据」是 Review
        let mut bare = ModCapability::empty("bare.jar");
        bare.is_library = true;
        assert_eq!(bare.risk(), Risk::Review);
    }

    /// `environment:"client"` 是加载器会在服务端整个跳过的事实 → 降为 Review
    ///
    /// 实测：这类 jar 在专用服务端根本不装载（连全局 mixin 都不应用），
    /// 不可能让启动失败。真正的 `Blocking` 留给「jar 没声明 client、
    /// 上游却标仅客户端」——那种服务端会装载它。
    #[test]
    fn loader_skipped_client_env_is_review_not_blocking() {
        let mut skipped = ModCapability::empty("optifine_like.jar");
        skipped.loaders = vec![ModLoader::Fabric];
        skipped.side = SideVerdict::declared(SideSupport::Required, SideSupport::Unsupported);
        skipped.loader_skips_on_server = true;
        assert_eq!(skipped.risk(), Risk::Review);

        // 同一个「仅客户端」结论，没有该事实时仍是 Blocking
        let mut plain = ModCapability::empty("plain.jar");
        plain.side = SideVerdict::declared(SideSupport::Required, SideSupport::Unsupported);
        assert_eq!(plain.risk(), Risk::Blocking);
    }

    /// library 的双端正常结论不变化
    #[test]
    fn library_dual_side_stays_ok() {
        let mut cap = ModCapability::empty("lib.jar");
        cap.loaders = vec![ModLoader::Fabric];
        cap.side = SideVerdict::declared(SideSupport::Required, SideSupport::Required);
        cap.is_library = true;
        assert_eq!(cap.risk(), Risk::Ok);
    }

    #[test]
    fn unknown_server_side_is_review_not_ok() {
        // 这是本模块存在的理由：判不出不能算「没问题」
        let side = SideVerdict::declared(SideSupport::Required, SideSupport::Unknown);
        assert_eq!(Risk::of(&side), Risk::Review);
    }

    #[test]
    fn both_sides_required_is_ok() {
        let side = SideVerdict::declared(SideSupport::Required, SideSupport::Required);
        assert_eq!(Risk::of(&side), Risk::Ok);
    }

    #[test]
    fn unknown_side_is_installable() {
        // 判不出时宁可多装
        assert!(SideSupport::Unknown.installable());
        assert!(SideSupport::Optional.installable());
        assert!(!SideSupport::Unsupported.installable());
    }

    /// 依赖按加载器归类：只采信目标加载器那份清单
    ///
    /// 实测形态：`lukis-*` 同时带 fabric 与 quilt 清单，Quilt 侧声明
    /// `quilt_resource_loader`。Fabric 服务端不该因为这份清单报缺失。
    #[test]
    fn dependency_only_counts_for_target_loader() {
        let mut cap = ModCapability::empty("a.jar");
        cap.loaders = vec![ModLoader::Fabric, ModLoader::Quilt];
        cap.depends = vec![
            ModDependency::new("fabric-api", "", true).with_loader(ModLoader::Fabric),
            ModDependency::new("quilt_resource_loader", "", true).with_loader(ModLoader::Quilt),
        ];
        // fabric-api 是内置项，真正参与比对的是 quilt 那条
        assert_eq!(
            cap.missing_mandatory_deps(&[], Some(ModLoader::Quilt)),
            vec!["quilt_resource_loader"]
        );
        // Fabric 口径下不该拿 Quilt 的依赖算账
        assert!(
            cap.missing_mandatory_deps(&[], Some(ModLoader::Fabric))
                .is_empty()
        );
        // 目标未确定：带加载器归属的依赖一律不参与，避免制造假缺失
        assert!(cap.missing_mandatory_deps(&[], None).is_empty());
    }

    /// `unless` 命中时依赖不再必需（Quilt 的条件豁免）
    #[test]
    fn unless_suppresses_dependency() {
        let mut cap = ModCapability::empty("a.jar");
        cap.depends = vec![
            ModDependency::new("quilt_resource_loader", "*", true)
                .with_loader(ModLoader::Quilt)
                .unless_any(vec!["fabric-resource-loader-v0".to_owned()]),
        ];
        // 豁免项存在 → 不缺
        let present = vec!["fabric-resource-loader-v0".to_owned()];
        assert!(
            cap.missing_mandatory_deps(&present, Some(ModLoader::Quilt))
                .is_empty()
        );
        // 豁免项不存在 → 如实报缺失
        assert_eq!(
            cap.missing_mandatory_deps(&[], Some(ModLoader::Quilt)),
            vec!["quilt_resource_loader"]
        );
    }

    /// 与加载器无关的依赖（`loader = None`）在任何口径下都参与校验
    #[test]
    fn loader_agnostic_dependency_always_checked() {
        let mut cap = ModCapability::empty("a.jar");
        cap.depends = vec![ModDependency::new("cobblemon", "", true)];
        assert_eq!(cap.missing_mandatory_deps(&[], None), vec!["cobblemon"]);
        assert_eq!(
            cap.missing_mandatory_deps(&[], Some(ModLoader::Fabric)),
            vec!["cobblemon"]
        );
    }

    #[test]
    fn missing_deps_ignore_builtins() {
        let mut cap = ModCapability::empty("a.jar");
        cap.depends = vec![
            ModDependency::new("minecraft", "1.21.1", true),
            ModDependency::new("fabric-api", "", true),
            ModDependency::new("cobblemon", "", true),
            ModDependency::new("sodium", "", false),
        ];
        let missing = cap.missing_mandatory_deps(&[], None);
        // minecraft / fabric-api 是内置的，sodium 是可选的
        assert_eq!(missing, vec!["cobblemon"]);
    }

    #[test]
    fn provides_alias_satisfies_dependency() {
        // 实测形态：balm 声明 provides: ["balm-fabric"]，waystones 依赖 balm-fabric
        let mut balm = ModCapability::empty("balm.jar");
        balm.id = Some("balm".to_owned());
        balm.provides = vec!["balm-fabric".to_owned()];
        assert_eq!(balm.provided_ids(), vec!["balm-fabric", "balm"]);

        let mut waystones = ModCapability::empty("waystones.jar");
        waystones.id = Some("waystones".to_owned());
        waystones.depends = vec![ModDependency::new("balm-fabric", "*", true)];
        let present = balm.provided_ids();
        assert!(waystones.missing_mandatory_deps(&present, None).is_empty());
    }

    #[test]
    fn provided_ids_dedupes_own_id() {
        let mut c = ModCapability::empty("a.jar");
        c.id = Some("a".to_owned());
        c.provides = vec!["a".to_owned(), "b".to_owned()];
        assert_eq!(c.provided_ids(), vec!["a", "b"]);
    }

    #[test]
    fn missing_deps_match_case_insensitively() {
        let mut cap = ModCapability::empty("a.jar");
        cap.depends = vec![ModDependency::new("Cobblemon", "", true)];
        assert!(
            cap.missing_mandatory_deps(&["cobblemon".to_owned()], None)
                .is_empty()
        );
    }

    #[test]
    fn no_loader_metadata_is_at_least_review() {
        let mut cap = ModCapability::empty("a.jar");
        cap.side = SideVerdict::declared(SideSupport::Required, SideSupport::Required);
        // 认得两侧都必需，但认不出加载器 → 仍需确认
        assert_eq!(cap.risk(), Risk::Review);
    }

    /// `side="CLIENT"` 的依赖在服务端不参与校验
    ///
    /// Forge 装载器校验依赖前按 dist 过滤：dedicated server 上
    /// `DependencySide.CLIENT` 整条跳过。实测 embeddiumplus 的四个依赖块全写
    /// `side="CLIENT"`，服务端照常启动。
    #[test]
    fn client_side_dependency_is_inactive_on_server() {
        let dep = ModDependency::new("embeddium", "[0.3,)", true)
            .with_loader(ModLoader::Forge)
            .with_side(DepSide::Client);
        assert!(!dep.applies(&[], Some(ModLoader::Forge)));

        // BOTH / SERVER 照旧参与
        let both = ModDependency::new("embeddium", "[0.3,)", true).with_loader(ModLoader::Forge);
        assert!(both.applies(&[], Some(ModLoader::Forge)));
        let server = ModDependency::new("x", "", true)
            .with_loader(ModLoader::Forge)
            .with_side(DepSide::Server);
        assert!(server.applies(&[], Some(ModLoader::Forge)));
    }

    /// 缺省 `side` 是 BOTH：老数据与 Fabric 清单都不写这一格
    #[test]
    fn dependency_side_defaults_to_both() {
        let dep = ModDependency::new("x", "", true);
        assert_eq!(dep.side, DepSide::Both);
        assert_eq!(DepSide::default(), DepSide::Both);
        assert_eq!(DepSide::parse("client"), DepSide::Client);
        assert_eq!(DepSide::parse("SERVER"), DepSide::Server);
        // 认不出的写法按 BOTH，不猜成「仅客户端」
        assert_eq!(DepSide::parse("sideways"), DepSide::Both);
    }

    /// 同一 jar 的多份清单各写各的 MC 区间：判定按目标加载器取值
    ///
    /// 实测 `Cell-Forge-1.19.2.jar`：`fabric.mod.json` 写 `~1.20`，
    /// `META-INF/mods.toml` 写 `[1.19.2]`。合成一格必然错一半。
    #[test]
    fn mc_range_is_resolved_per_target_loader() {
        let mut c = ModCapability::empty("/cell.jar");
        c.loaders = vec![ModLoader::Fabric, ModLoader::Forge];
        c.set_mc_range(ModLoader::Fabric, exact_range("1.20"));
        c.set_mc_range(ModLoader::Forge, exact_range("1.19.2"));

        let forge = target(ModLoader::Forge, "1.19.2", None);
        assert_eq!(c.fit_for(&forge).mc_version, Fit::Match);
        assert_eq!(c.fit_for(&forge).verdict, FitVerdict::Installable);

        // 换成 Fabric 目标就按 Fabric 那份判
        let fabric = target(ModLoader::Fabric, "1.19.2", None);
        assert_eq!(c.fit_for(&fabric).mc_version, Fit::Mismatch);
    }

    /// 没有目标加载器对应的那份区间时，回落到收敛值，不凭空判不符
    #[test]
    fn mc_range_falls_back_when_target_loader_has_none() {
        let mut c = ModCapability::empty("/x.jar");
        c.loaders = vec![ModLoader::Forge];
        c.set_mc_range(ModLoader::Forge, exact_range("1.19.2"));
        assert!(c.mc_range_for(Some(ModLoader::NeoForge)).contains("1.19.2"));
        assert!(c.mc_range_for(None).contains("1.19.2"));
    }

    /// 多加载器 jar 只给某个加载器写了版本约束：其余加载器侧不设限
    ///
    /// 实测 `blended-compat` / `improved-village-placement`：Forge `mods.toml`
    /// 无 `minecraft` 约束，仅 `NeoForge` 侧写 `[1.21,)`。装到 Forge 1.20.1
    /// 上必须是「不设限」，而不是拿 `NeoForge` 的 `[1.21,)` 误判不符。
    #[test]
    fn multi_loader_jar_without_range_on_target_is_unconstrained() {
        let mut c = ModCapability::empty("/x.jar");
        c.loaders = vec![ModLoader::Fabric, ModLoader::NeoForge, ModLoader::Forge];
        c.set_mc_range(
            ModLoader::NeoForge,
            VersionRange {
                raw: "[1.21,)".to_owned(),
                min: Some("1.21".to_owned()),
                max: None,
            },
        );

        let forge = target(ModLoader::Forge, "1.20.1", None);
        assert!(c.mc_range_for(Some(ModLoader::Forge)).is_any());
        assert_eq!(c.fit_for(&forge).mc_version, Fit::Match);
        assert_eq!(c.fit_for(&forge).verdict, FitVerdict::Installable);

        // NeoForge 侧那份 [1.21,) 仍然生效：NeoForge 1.20.1 上判不匹配
        let neo = target(ModLoader::NeoForge, "1.20.1", None);
        assert_eq!(c.fit_for(&neo).mc_version, Fit::Mismatch);
    }

    #[test]
    fn class_major_maps_to_java_version() {
        assert_eq!(java_version_from_class_major(52), Some(8));
        assert_eq!(java_version_from_class_major(55), Some(11));
        assert_eq!(java_version_from_class_major(61), Some(17));
        assert_eq!(java_version_from_class_major(65), Some(21));
        // 无效版本号
        assert_eq!(java_version_from_class_major(44), None);
        assert_eq!(java_version_from_class_major(0), None);
    }

    #[test]
    fn risk_max_picks_worse() {
        assert_eq!(Risk::Ok.max(Risk::Blocking), Risk::Blocking);
        assert_eq!(Risk::Review.max(Risk::Ok), Risk::Review);
        assert_eq!(Risk::Ok.max(Risk::Ok), Risk::Ok);
    }

    /// 构造一个只填了匹配判定相关字段的文件
    fn cap(loaders: &[ModLoader], mc: &str, java: Option<u32>) -> ModCapability {
        let mut cap = ModCapability::empty("/x.jar");
        cap.loaders = loaders.to_vec();
        // 走 set_mc_range 而不直接写 mc_versions：mc_range_for 现在区分
        // 「加载器有区间」与「没写区间 = 不设限」，直接写收敛值会绕过前者。
        if !mc.is_empty()
            && let Some(first) = loaders.first()
        {
            cap.set_mc_range(*first, exact_range(mc));
        }
        cap.java_compiled = java;
        cap
    }

    /// 单个版本的区间：`[v, 下一 patch)`
    ///
    /// 与 `modkit::parse_mc_range` 对裸版本号的口径一致。不能用
    /// [`VersionRange::exact`]：它只设下界，等于「v 及以上」，判不出上界。
    fn exact_range(v: &str) -> VersionRange {
        let mut parts: Vec<String> = v.split('.').map(ToOwned::to_owned).collect();
        if let Some(last) = parts.last_mut() {
            let bumped = last.parse::<u64>().unwrap_or(0) + 1;
            *last = bumped.to_string();
        }
        VersionRange {
            raw: v.to_owned(),
            min: Some(v.to_owned()),
            max: Some(parts.join(".")),
        }
    }

    fn target(loader: ModLoader, mc: &str, java: Option<u32>) -> ServerTarget {
        ServerTarget {
            loader: Some(loader),
            mc_version: Some(mc.to_owned()),
            java_major: java,
            bridged_loaders: Vec::new(),
        }
    }

    /// 目标 + 桥接加载器（Sinytra Connector 场景）
    fn target_bridged(loader: ModLoader, bridged: &[ModLoader]) -> ServerTarget {
        ServerTarget {
            loader: Some(loader),
            mc_version: None,
            java_major: None,
            bridged_loaders: bridged.to_vec(),
        }
    }

    #[test]
    fn fit_accepts_matching_loader_and_version() {
        let fit = cap(&[ModLoader::Fabric], "1.21.1", Some(21)).fit_for(&target(
            ModLoader::Fabric,
            "1.21.1",
            Some(21),
        ));
        assert_eq!(fit.loader, Fit::Match);
        assert_eq!(fit.mc_version, Fit::Match);
        assert_eq!(fit.java, Fit::Match);
        assert_eq!(fit.verdict, FitVerdict::Installable);
        assert!(fit.issues.is_empty());
    }

    #[test]
    fn fit_rejects_foreign_loader_with_reason() {
        let fit = cap(&[ModLoader::Forge], "1.21.1", None).fit_for(&target(
            ModLoader::Fabric,
            "1.21.1",
            None,
        ));
        assert_eq!(fit.loader, Fit::Mismatch);
        assert_eq!(fit.verdict, FitVerdict::Rejected);
        // 理由要能直接回答「为什么不行」
        assert!(
            fit.issues
                .iter()
                .any(|i| i.dimension == FitDimension::Loader
                    && i.detail.contains("forge")
                    && i.detail.contains("fabric")),
            "{:?}",
            fit.issues
        );
    }

    /// Quilt 运行时能载入 Fabric mod，反过来不行
    #[test]
    fn quilt_target_loads_fabric_mod_but_not_the_reverse() {
        let fabric_mod = cap(&[ModLoader::Fabric], "1.21.1", None);
        assert_eq!(
            fabric_mod
                .fit_for(&target(ModLoader::Quilt, "1.21.1", None))
                .loader,
            Fit::Match
        );
        let quilt_mod = cap(&[ModLoader::Quilt], "1.21.1", None);
        assert_eq!(
            quilt_mod
                .fit_for(&target(ModLoader::Fabric, "1.21.1", None))
                .loader,
            Fit::Mismatch
        );
    }

    /// Sinytra Connector：Forge 服务端装了桥后，Fabric mod 不再判不匹配
    #[test]
    fn connector_bridge_accepts_fabric_mod_on_forge() {
        let fabric_mod = cap(&[ModLoader::Fabric], "", None);
        assert_eq!(
            fabric_mod
                .fit_for(&target_bridged(ModLoader::Forge, &[ModLoader::Fabric]))
                .loader,
            Fit::Match
        );
        assert_eq!(
            fabric_mod
                .fit_for(&target_bridged(ModLoader::Forge, &[ModLoader::Fabric]))
                .verdict,
            FitVerdict::Installable
        );
    }

    /// 桥只开一条通道：Quilt mod 不会因 Forge 装了 Connector 而被放行
    #[test]
    fn bridge_does_not_accept_unrelated_loaders() {
        let quilt_mod = cap(&[ModLoader::Quilt], "", None);
        assert_eq!(
            quilt_mod
                .fit_for(&target_bridged(ModLoader::Forge, &[ModLoader::Fabric]))
                .loader,
            Fit::Mismatch
        );
    }

    /// 桥是方向无关的机制：未来若有 Fabric→Forge 的桥，同样生效
    #[test]
    fn bridge_supports_reverse_direction() {
        let forge_mod = cap(&[ModLoader::Forge], "", None);
        assert_eq!(
            forge_mod
                .fit_for(&target_bridged(ModLoader::Fabric, &[ModLoader::Forge]))
                .loader,
            Fit::Match
        );
    }

    /// 没桥时 Fabric mod 在 Forge 服务端仍然不匹配（回归：桥不能改变默认口径）
    #[test]
    fn fabric_mod_on_forge_without_bridge_still_mismatches() {
        let fabric_mod = cap(&[ModLoader::Fabric], "", None);
        assert_eq!(
            fabric_mod
                .fit_for(&target(ModLoader::Forge, "", None))
                .loader,
            Fit::Mismatch
        );
    }

    /// 只差加载器一维时，补桥是可行的处置
    #[test]
    fn fabric_mod_on_forge_without_bridge_needs_bridge() {
        let fabric_mod = cap(&[ModLoader::Fabric], "1.20.1", Some(17));
        assert!(fabric_mod.needs_bridge(&target(ModLoader::Forge, "1.20.1", Some(17))));
        assert!(fabric_mod.needs_bridge(&target(ModLoader::NeoForge, "1.20.1", Some(17))));
    }

    /// 装了桥就不再需要（否则会重复规划补装）
    #[test]
    fn bridged_target_no_longer_needs_bridge() {
        let fabric_mod = cap(&[ModLoader::Fabric], "", None);
        assert!(!fabric_mod.needs_bridge(&target_bridged(ModLoader::Forge, &[ModLoader::Fabric])));
    }

    /// 桥只解决加载器：MC 版本也对不上时不算「缺桥」
    #[test]
    fn mc_mismatch_is_not_a_missing_bridge() {
        let fabric_mod = cap(&[ModLoader::Fabric], "1.21.1", None);
        assert!(!fabric_mod.needs_bridge(&target(ModLoader::Forge, "1.20.1", None)));
    }

    /// 非 Fabric 专用、目标不是 Forge 系、或根本没声明加载器时都不成立
    #[test]
    fn needs_bridge_only_for_fabric_mods_on_forge_family() {
        let forge_mod = cap(&[ModLoader::Forge], "", None);
        assert!(!forge_mod.needs_bridge(&target(ModLoader::Fabric, "", None)));
        let fabric_mod = cap(&[ModLoader::Fabric], "", None);
        assert!(!fabric_mod.needs_bridge(&target(ModLoader::Fabric, "", None)));
        let unknown = ModCapability::empty("x.jar");
        assert!(!unknown.needs_bridge(&target(ModLoader::Forge, "", None)));
    }

    /// Fabric 专用 mod 在 Forge 上没桥时，原因点明需要 Sinytra Connector
    ///
    /// 光报「只支持 fabric，服务端是 forge」用户不知道还能补个桥；点明出路
    /// 才是可行动的原因说明。
    #[test]
    fn fabric_only_mod_on_forge_without_bridge_names_connector() {
        let fabric_mod = cap(&[ModLoader::Fabric], "", None);
        let fit = fabric_mod.fit_for(&target(ModLoader::Forge, "1.20.1", None));
        assert_eq!(fit.loader, Fit::Mismatch);
        assert!(
            fit.issues
                .iter()
                .any(|i| i.dimension == FitDimension::Loader && i.detail.contains("Sinytra")),
            "{:?}",
            fit.issues
        );
    }

    /// 1.12.2 的 Forge 读 `mcmod.info`：同一加载器的旧元数据必须放行
    ///
    /// 回归：`loads()` 只认 `Forge == Forge`，把 1.12.2 整合包里所有用
    /// `mcmod.info` 的 mod 判成「只支持 legacy-forge」，启动预检全拦。
    #[test]
    fn legacy_forge_mod_is_installable_on_forge_1_12_2() {
        let fit = cap(&[ModLoader::LegacyForge], "1.12.2", None).fit_for(&target(
            ModLoader::Forge,
            "1.12.2",
            None,
        ));
        assert_eq!(fit.loader, Fit::Match);
        assert_eq!(fit.verdict, FitVerdict::Installable);
    }

    /// 放行的门槛是 MC 版本：1.13+ 的 Forge 只读 `mods.toml`
    #[test]
    fn legacy_forge_mod_is_rejected_on_forge_1_13_and_names_mcmod() {
        let fit = cap(&[ModLoader::LegacyForge], "1.12.2", None).fit_for(&target(
            ModLoader::Forge,
            "1.13",
            None,
        ));
        assert_eq!(fit.loader, Fit::Mismatch);
        assert_eq!(fit.verdict, FitVerdict::Rejected);
        assert!(
            fit.issues
                .iter()
                .any(|i| i.dimension == FitDimension::Loader && i.detail.contains("mcmod.info")),
            "{:?}",
            fit.issues
        );
    }

    /// 目标 MC 未知时不下结论：`--loader forge` 不配 `--mc` 仍能查其余维度
    #[test]
    fn legacy_forge_mod_on_forge_without_mc_is_unclear() {
        let fit = cap(&[ModLoader::LegacyForge], "1.12.2", None).fit_for(&ServerTarget {
            loader: Some(ModLoader::Forge),
            mc_version: None,
            java_major: None,
            bridged_loaders: Vec::new(),
        });
        assert_eq!(fit.loader, Fit::Unknown);
        assert_eq!(fit.verdict, FitVerdict::Unclear);
    }

    /// `mcmod.info` 不影响 NeoForge：它是 1.20.2 起独立的分支
    #[test]
    fn legacy_forge_mod_is_rejected_on_neoforge() {
        let fit = cap(&[ModLoader::LegacyForge], "1.12.2", None).fit_for(&target(
            ModLoader::NeoForge,
            "1.21.1",
            None,
        ));
        assert_eq!(fit.loader, Fit::Mismatch);
        assert_eq!(fit.verdict, FitVerdict::Rejected);
    }

    /// 桥接 jar 自己没有加载器元数据、字节码又疑似客户端，仍视为服务端基础设施
    #[test]
    fn bridge_jar_risk_is_ok_despite_no_metadata() {
        let mut cap = ModCapability::empty("connector.jar");
        cap.bridges_to = Some(ModLoader::Fabric);
        // 刻意不给 loaders / side，模拟「裸 jar + 客户端类引用」的最坏情形
        assert_eq!(cap.risk(), Risk::Ok);
    }

    /// 打开窗口后终止 JVM 的 mod 停在「待确认」，并且判定为缺图形会话
    ///
    /// 风险只到 `Review` 而不是 `Blocking`：字节码只证明「代码里有这条路」，
    /// 不证明每次启动都走它。启动预检另按 [`ModCapability::needs_gui_session`]
    /// 给出确定的阻断说明——那里知道目标服务端是专用服务端。
    #[test]
    fn gui_window_halt_is_review_and_needs_gui_session() {
        let mut cap = ModCapability::empty("checker.jar");
        cap.loaders = vec![ModLoader::Forge];
        cap.side = SideVerdict::declared(SideSupport::Required, SideSupport::Required);
        cap.gui_window_halt = true;
        assert_eq!(cap.risk(), Risk::Review);
        assert!(cap.needs_gui_session());
        // 「待确认」不等于拦死：安装判定只提示，不拒绝
        assert_eq!(
            InstallVerdict::of(cap.risk(), false),
            InstallVerdict::Review
        );
    }

    /// 没有该信号的普通 mod 不受影响
    ///
    /// 显式给客/服结论：`cap` 辅助函数只填加载器与 MC 区间，客/服维度是
    /// `Unknown`，风险本就该是 `Review`——与本条要验证的信号无关。
    #[test]
    fn mod_without_gui_signal_needs_no_gui_session() {
        let mut mod_ = cap(&[ModLoader::Forge], "1.20.1", Some(17));
        mod_.side = SideVerdict::declared(SideSupport::Required, SideSupport::Required);
        assert!(!mod_.needs_gui_session());
        assert_eq!(mod_.risk(), Risk::Ok);
    }

    /// 客/服判不出时，没有窗口信号也不改变原有口径
    ///
    /// 风险仍由 `Unknown` 决定（`Review`），窗口信号不存在时不多加任何影响。
    #[test]
    fn unknown_side_without_gui_signal_keeps_review() {
        let mod_ = cap(&[ModLoader::Forge], "1.20.1", Some(17));
        assert!(!mod_.needs_gui_session());
        assert_eq!(mod_.risk(), Risk::Review);
    }

    /// 桥自身的窗口类引用不算「要图形会话」
    #[test]
    fn bridge_with_window_halt_is_not_gui_blocking() {
        let mut bridge = ModCapability::empty("connector.jar");
        bridge.bridges_to = Some(ModLoader::Fabric);
        bridge.gui_window_halt = true;
        assert!(!bridge.needs_gui_session());
        assert_eq!(bridge.risk(), Risk::Ok);
    }

    #[test]
    fn fit_rejects_out_of_range_mc_version() {
        let fit = cap(&[ModLoader::Fabric], "1.20.1", None).fit_for(&target(
            ModLoader::Fabric,
            "1.21.1",
            None,
        ));
        assert_eq!(fit.mc_version, Fit::Mismatch);
        assert_eq!(fit.verdict, FitVerdict::Rejected);
        assert!(
            fit.issues
                .iter()
                .any(|i| i.dimension == FitDimension::McVersion && i.detail.contains("1.20.1")),
            "{:?}",
            fit.issues
        );
    }

    #[test]
    fn fit_rejects_mod_needing_newer_java() {
        let fit = cap(&[ModLoader::Fabric], "1.21.1", Some(21)).fit_for(&target(
            ModLoader::Fabric,
            "1.21.1",
            Some(17),
        ));
        assert_eq!(fit.java, Fit::Mismatch);
        assert_eq!(fit.verdict, FitVerdict::Rejected);
    }

    /// 未声明 MC 区间不是「判不出」，而是「不施加版本限制」
    ///
    /// 数据包类 mod（`depends` 里根本没有 `minecraft`）占一台正常服务端的
    /// 很大一块。把它们全判成待确认，等于让这一列永远给不出结论。
    #[test]
    fn undeclared_mc_range_means_no_constraint() {
        let fit =
            cap(&[ModLoader::Fabric], "", None).fit_for(&target(ModLoader::Fabric, "1.21.1", None));
        assert_eq!(fit.mc_version, Fit::Match);
        assert_eq!(fit.verdict, FitVerdict::Installable);
        assert!(fit.issues.is_empty(), "{:?}", fit.issues);
    }

    /// 声明了区间但不含目标版本，仍然是不匹配
    #[test]
    fn declared_range_without_target_is_mismatch() {
        let fit = cap(&[ModLoader::Fabric], "1.20.1", None).fit_for(&target(
            ModLoader::Fabric,
            "1.21.1",
            None,
        ));
        assert_eq!(fit.mc_version, Fit::Mismatch);
        assert_eq!(fit.verdict, FitVerdict::Rejected);
    }

    /// 没问的维度不参与结论：只问加载器时，MC / Java 未知不该拖成待确认
    #[test]
    fn unasked_dimensions_do_not_downgrade_verdict() {
        let fit = cap(&[ModLoader::Fabric], "", None).fit_for(&ServerTarget {
            loader: Some(ModLoader::Fabric),
            mc_version: None,
            java_major: None,
            bridged_loaders: Vec::new(),
        });
        assert_eq!(fit.mc_version, Fit::Unknown);
        assert_eq!(fit.java, Fit::Unknown);
        assert_eq!(fit.verdict, FitVerdict::Installable);
    }

    /// 没扫到 class（数据包、预算用尽）说明不了 Java 要求，不能算不匹配
    #[test]
    fn missing_bytecode_never_rejects() {
        let fit = cap(&[ModLoader::DataPack], "1.21.1", None).fit_for(&target(
            ModLoader::DataPack,
            "1.21.1",
            Some(21),
        ));
        assert_eq!(fit.java, Fit::Unknown);
        assert_eq!(fit.verdict, FitVerdict::Installable);
    }

    /// 空目标：一维都没问
    #[test]
    fn empty_target_asks_nothing() {
        let fit = cap(&[ModLoader::Fabric], "1.21.1", Some(21)).fit_for(&ServerTarget::none());
        assert!(ServerTarget::none().is_empty());
        assert_eq!(fit.verdict, FitVerdict::Installable);
        assert!(fit.issues.is_empty());
    }
}
