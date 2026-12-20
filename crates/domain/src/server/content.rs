//! 服务端内容资源：Mod / 资源包 / 数据包 / 光影 / 插件 / 整合包
//!
//! 本模块只承载**领域口径**：资源分几类、每类落到服务端目录的哪里、候选版本
//! 如何在给定加载器与游戏版本下挑选。搜索与下载属于 Provider / Service，
//! 这里不做任何网络或 IO。
//!
//! # 为什么类型与目录口径放在领域层
//!
//! CLI、API、MCP 三个入口都要回答「这个项目是什么资源」「装到哪」「选哪个
//! 版本」。判定一旦写在入口就会分叉——这是本项目最常见的架构腐化方式。因此
//! 分类与挑选规则只在这里实现一次，入口只负责展示与参数适配。

use std::fmt;
use std::path::PathBuf;

use thiserror::Error;

/// 内容资源类别
///
/// 覆盖本项目要下载的全部资源。Modrinth 的 `project_type` 只有 `mod` /
/// `modpack` / `resourcepack` / `shader` 四类（`datapack` 与 `plugin` 是同一
/// 个 mod 项目的额外用途，见 [`ProviderHint`]），因此这里的分类是**面向安装
/// 落点**的口径，而不是照抄上游字段。
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[non_exhaustive]
pub enum ContentKind {
    /// 模组（`mods/`）
    Mod,
    /// 插件（服务端，`plugins/`）
    Plugin,
    /// 资源包（`resourcepacks/`）
    ResourcePack,
    /// 数据包（存档外的 `datapacks/`）
    DataPack,
    /// 光影（客户端，`shaderpacks/`）
    Shader,
    /// 整合包（安装后展开为整个服务端）
    Modpack,
}

impl ContentKind {
    /// 全部类别（按安装落点排序）
    pub const ALL: [Self; 6] = [
        Self::Mod,
        Self::Plugin,
        Self::ResourcePack,
        Self::DataPack,
        Self::Shader,
        Self::Modpack,
    ];

    /// 稳定机器名（用于 CLI 参数、facet 取值与展示）
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Mod => "mod",
            Self::Plugin => "plugin",
            Self::ResourcePack => "resourcepack",
            Self::DataPack => "datapack",
            Self::Shader => "shader",
            Self::Modpack => "modpack",
        }
    }

    /// 由机器名解析
    ///
    /// 只接受 [`Self::ALL`] 中的名字；大小写不敏感，便于 CLI 输入。
    ///
    /// # Errors
    ///
    /// 名字不在已知集合时返回 [`UnknownContentKind`]
    pub fn parse(raw: &str) -> Result<Self, UnknownContentKind> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.as_str().eq_ignore_ascii_case(raw))
            .ok_or_else(|| UnknownContentKind(raw.to_owned()))
    }

    /// 安装落点：相对**服务端目录**的路径
    ///
    /// 只回答「相对哪里」，不判断目录是否存在，也不创建目录——IO 属于
    /// Service / File。
    #[must_use]
    pub fn install_dir(self) -> PathBuf {
        PathBuf::from(match self {
            Self::Mod | Self::Modpack => "mods",
            Self::Plugin => "plugins",
            Self::ResourcePack => "resourcepacks",
            Self::DataPack => "datapacks",
            Self::Shader => "shaderpacks",
        })
    }

    /// 是否为服务端运行时可加载的内容
    ///
    /// 光影是纯客户端资源，装在服务端目录没有效果；安装入口据此拒绝，而不是
    /// 默默放进去一个永远不会被读取的文件。
    #[must_use]
    pub const fn is_server_usable(self) -> bool {
        !matches!(self, Self::Shader)
    }

    /// 该类内容所需的加载器口径
    ///
    /// 数据包不依赖模组加载器（原版即可），因此返回 [`LoaderScope::Any`] 表示
    /// 「不按加载器过滤」；其余类别由服务端变体给出对应的加载器名。
    #[must_use]
    pub fn loader_scope(self) -> LoaderScope {
        match self {
            Self::DataPack => LoaderScope::Any,
            Self::Mod | Self::Modpack | Self::Plugin | Self::ResourcePack | Self::Shader => {
                LoaderScope::Variant
            }
        }
    }
}

impl fmt::Display for ContentKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 按加载器过滤的口径
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LoaderScope {
    /// 不按加载器过滤（数据包、以及原版服务端的资源包 / 光影）
    Any,
    /// 用服务端变体对应的加载器名字过滤
    Variant,
}

/// 无法解析的内容类别
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("unknown content kind: {0}")]
pub struct UnknownContentKind(pub String);

impl ProviderHint {
    /// 由上游 `project_type` 与 `all_project_types` 推断安装类别
    ///
    /// 上游没有独立的 `datapack` / `plugin` 项目类型：同一份 jar 可以既是
    /// mod 又可当插件（`all_project_types` 里会同时出现）。因此推断按「安装
    /// 时想把它放到哪」决定，默认取 `project_type` 本身；调用方明确要求时用
    /// [`ContentKind`] 覆盖。
    #[must_use]
    pub fn guess_kind(project_type: &str) -> Option<ContentKind> {
        ContentKind::parse(project_type).ok()
    }
}

/// 占位：`ProviderHint` 只在文档与未来扩展中使用
///
/// 目前分类直接走 [`ContentKind::parse`]；保留这个类型让「上游字段 → 类别」
/// 的映射有一个明确的落点，后续接入 `CurseForge` 等来源时在此扩展。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderHint;

impl fmt::Display for LoaderScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Any => "any",
            Self::Variant => "variant",
        })
    }
}

/// 下载候选：一次「按条件挑版本」的描述
///
/// 由 Service 从服务端元数据构造，交给 Provider 解析成具体的版本与文件。
/// 这里放的是**挑选条件**，不是上游版本对象——领域层不依赖 Provider 的模型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentRequest {
    /// 要装的内容类别
    pub kind: ContentKind,
    /// 服务端加载器（`fabric` / `forge` / `paper` …）
    ///
    /// `None` 表示无加载器概念（如数据包），或调用方未提供。
    pub loader: Option<String>,
    /// 服务端 Minecraft 版本（如 `1.21.1`）
    pub game_version: Option<String>,
    /// 只要正式版
    pub release_only: bool,
}

impl ContentRequest {
    /// 构造一个仅带类别的请求
    #[must_use]
    pub fn new(kind: ContentKind) -> Self {
        Self {
            kind,
            loader: None,
            game_version: None,
            release_only: true,
        }
    }

    /// 指定加载器
    #[must_use]
    pub fn loader(mut self, loader: impl Into<String>) -> Self {
        self.loader = Some(loader.into());
        self
    }

    /// 指定游戏版本
    #[must_use]
    pub fn game_version(mut self, version: impl Into<String>) -> Self {
        self.game_version = Some(version.into());
        self
    }

    /// 允许测试版 / 内测版
    #[must_use]
    pub fn allow_prerelease(mut self) -> Self {
        self.release_only = false;
        self
    }

    /// 实际参与过滤的加载器名
    ///
    /// 数据包不看加载器；其余类别在 `loader` 为空时也不过滤（原版服务端装
    /// 资源包 / 光影时没有加载器）。
    #[must_use]
    pub fn loader_filter(&self) -> Option<&str> {
        match self.kind.loader_scope() {
            LoaderScope::Any => None,
            LoaderScope::Variant => self.loader.as_deref().filter(|l| !l.is_empty()),
        }
    }
}

/// 一个可下载候选项（已按适配度打分，供 Service 选择）
///
/// 不含字节，只含「选谁、为什么」：Provider 把上游版本映射成它，领域规则对它
/// 排序，Service 据此下载。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentCandidate {
    /// 上游版本 ID（下载与幂等判定用）
    pub version_id: String,
    /// 版本号（展示用）
    pub version_number: String,
    /// 发布渠道（`release` / `beta` / `alpha`）
    pub channel: String,
    /// 是否精选
    pub featured: bool,
    /// 该版本支持的加载器
    pub loaders: Vec<String>,
    /// 该版本支持的游戏版本
    pub game_versions: Vec<String>,
    /// 发布时间（ISO-8601）
    pub date_published: String,
    /// 与请求的适配度（由 [`rank_candidates`] 填充）
    pub score: i32,
}

/// 候选适配度打分
///
/// 分值越高越合适。判定口径（与 Modrinth 网页的默认行为一致）：
///
/// 1. 加载器匹配 `+100`，不匹配但候选声明了加载器 `-50`（硬性不合，仅作兜底）
/// 2. 游戏版本精确匹配 `+50`
/// 3. 正式版 `+20`，测试版 `+5`，内测版 `0`
///
/// **`featured` 不参与打分**：它只是作者在网页上「置顶推荐」的标记，与版本
/// 新旧无关。把它当加分项会让一个一年前被作者精选过的旧版本压过最新版，
/// 于是「检查更新」会建议降级（实测：Cobblemon `1.6.1` 精选、`1.8.4F` 非精选）。
/// 同分时由 [`rank_candidates`] 按发布时间排序，这才是「谁更新」的依据。
///
/// 只打分不筛选：把「为什么选它」留给调用方展示，也让 `release_only` 这类
/// 硬条件集中在 [`rank_candidates`] 里一次处理。
#[must_use]
pub fn score_candidate(candidate: &ContentCandidate, request: &ContentRequest) -> i32 {
    let mut score = 0;
    if let Some(loader) = request.loader_filter() {
        if candidate.loaders.iter().any(|l| l == loader) {
            score += 100;
        } else if !candidate.loaders.is_empty() {
            score -= 50;
        }
    }
    if let Some(version) = request.game_version.as_deref()
        && candidate.game_versions.iter().any(|v| v == version)
    {
        score += 50;
    }
    score += match candidate.channel.as_str() {
        "release" => 20,
        "beta" => 5,
        _ => 0,
    };
    score
}

/// 按请求给候选打分并排序
///
/// `release_only` 时候选会被过滤成只剩正式版——这是硬条件，不是加分项，
/// 因此不放在 [`score_candidate`] 里。
///
/// 排序：分数降序；同分时发布时间晚者在前（ISO-8601 字符串可直接比较）；
/// 再同则保持输入顺序（稳定排序），便于测试复现。
#[must_use]
pub fn rank_candidates(
    candidates: impl IntoIterator<Item = ContentCandidate>,
    request: &ContentRequest,
) -> Vec<ContentCandidate> {
    let mut scored: Vec<ContentCandidate> = candidates
        .into_iter()
        .filter(|candidate| !request.release_only || candidate.channel == "release")
        .map(|mut candidate| {
            candidate.score = score_candidate(&candidate, request);
            candidate
        })
        .collect();
    scored.sort_by(|left, right| {
        right
            .score
            .cmp(&left.score)
            .then_with(|| right.date_published.cmp(&left.date_published))
    });
    scored
}

/// 由上游身份生成内容项目主页 URL（支持 `Modrinth` / `CurseForge`）
#[must_use]
pub fn content_homepage(
    source: Option<&str>,
    slug: Option<&str>,
    project_id: &str,
) -> Option<String> {
    let key = slug
        .map(str::trim)
        .filter(|slug| !slug.is_empty())
        .unwrap_or_else(|| project_id.trim());
    if key.is_empty()
        || !key
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
    {
        return None;
    }
    let source = source.unwrap_or_else(|| {
        if !project_id.trim().is_empty() && project_id.trim().chars().all(|ch| ch.is_ascii_digit())
        {
            "curseforge"
        } else {
            "modrinth"
        }
    });
    match source {
        "modrinth" => Some(format!("https://modrinth.com/mod/{key}")),
        "curseforge" => Some(format!(
            "https://www.curseforge.com/minecraft/mc-mods/{key}"
        )),
        _ => None,
    }
}

/// 一次「这个文件属于哪个项目的哪个版本」的回答
///
/// 由来源**按文件哈希反查**得到，用于两件必须分开的事：
///
/// - 已装内容识别：`mods/` 里的 jar 叫什么、属于哪个项目
/// - 更新判定：当前版本 ID 与按服务端条件挑出的最新候选比较（[`decide_update`]）
///
/// 与 `port::content::ContentProject` 的分工：那个描述「可检索的项目」，这个
/// 描述「已落盘的一个文件」。因此 `title` / `slug` / `kind` 都可以缺失——上游
/// 批量接口不保证返回全部字段，缺失时调用方按「未知」呈现，不得据空值推断结论。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ContentIdentity {
    /// 反查时使用的文件哈希（原样回填，便于调用方按哈希回查结果）
    pub hash: String,
    /// 来源名（`modrinth` / `curseforge` 等）
    pub source: Option<String>,
    /// 项目 ID
    pub project_id: String,
    /// 可读标识（可能缺失）
    pub slug: Option<String>,
    /// 项目标题（可能缺失）
    pub title: Option<String>,
    /// 版本 ID
    pub version_id: String,
    /// 版本号（展示用）
    pub version_number: String,
    /// 已装版本的发布通道：`release` / `beta` / `alpha`
    ///
    /// 更新判定需要它：装了测试版就要知道「候选里只有更旧的正式版」不算更新。
    pub channel: String,
    /// 已装版本的发布时间（ISO-8601）
    ///
    /// 候选集不含已装版本时（例如已装的是测试版、而请求只收正式版），
    /// 靠它判断候选是不是真的更新，避免把降级当成更新。
    pub date_published: String,
    /// 面向安装的类别；上游类型认不出时为 `None`
    pub kind: Option<ContentKind>,
}

/// 「已装版本 vs 候选版本」的判定结果
///
/// 刻意不加 `#[non_exhaustive]`：`Available` 与 `UpToDate` 处置相反，未知
/// 判定不能静默当成「已是最新」而跳过更新。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateDecision {
    /// 按当前条件已是最优版本
    UpToDate,
    /// 按当前条件应换到该候选
    Available {
        /// 候选版本 ID
        version_id: String,
        /// 候选版本号（展示用）
        version_number: String,
    },
}

/// 判断已装的某个版本是否需要更新
///
/// `ranked` 必须是**已按 [`rank_candidates`] 排好序**的候选（第一个即最优）。
///
/// 判定分两种情况：
///
/// - **已装版本在候选集里**：条件覆盖了它，最优候选不是它就是有更新。
/// - **已装版本不在候选集里**：条件把它排除在外（典型：装了测试版，而请求只收
///   正式版），此时必须比较发布时间——最优候选可能比已装的**更旧**。
///   实测场景：JEI 装了 `19.70.0.460`（beta），正式版最新只到 `19.64.0.455`，
///   不比时间就会建议降级。
///
/// 这里刻意**不**比较版本号大小：上游版本号不保证可比较（`1.2.3-beta+build7`、
/// `mc1.21-2.0` 这类命名普遍存在），「谁更新」只有按服务端条件重新挑选才能回答。
/// 因此语义是「按当前条件应装的版本变了」，而不是「有更高的版本号」。
#[must_use]
pub fn decide_update(current: &ContentIdentity, ranked: &[ContentCandidate]) -> UpdateDecision {
    let Some(best) = ranked.first() else {
        return UpdateDecision::UpToDate;
    };
    if best.version_id == current.version_id {
        return UpdateDecision::UpToDate;
    }
    let current_is_ranked = ranked
        .iter()
        .any(|candidate| candidate.version_id == current.version_id);
    // 仅当条件把已装版本排除在外时，才需要防止「换成更旧的版本」
    if !current_is_ranked
        && !best.date_published.is_empty()
        && !current.date_published.is_empty()
        && best.date_published <= current.date_published
    {
        return UpdateDecision::UpToDate;
    }
    UpdateDecision::Available {
        version_id: best.version_id.clone(),
        version_number: best.version_number.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(id: &str, channel: &str, loaders: &[&str], games: &[&str]) -> ContentCandidate {
        ContentCandidate {
            version_id: id.to_owned(),
            version_number: id.to_owned(),
            channel: channel.to_owned(),
            featured: false,
            loaders: loaders.iter().map(|s| (*s).to_owned()).collect(),
            game_versions: games.iter().map(|s| (*s).to_owned()).collect(),
            date_published: format!("2024-01-0{}T00:00:00Z", id.len()),
            score: 0,
        }
    }

    #[test]
    fn content_kind_round_trips() {
        for kind in ContentKind::ALL {
            assert_eq!(ContentKind::parse(kind.as_str()), Ok(kind));
            assert_eq!(kind.to_string(), kind.as_str());
        }
    }

    #[test]
    fn content_kind_parse_is_case_insensitive_and_rejects_unknown() {
        assert_eq!(ContentKind::parse("MOD"), Ok(ContentKind::Mod));
        assert_eq!(
            ContentKind::parse("TexturePack"),
            Err(UnknownContentKind("TexturePack".to_owned()))
        );
    }

    #[test]
    fn install_dirs_are_server_relative() {
        assert_eq!(ContentKind::Mod.install_dir(), PathBuf::from("mods"));
        assert_eq!(ContentKind::Plugin.install_dir(), PathBuf::from("plugins"));
        assert_eq!(
            ContentKind::ResourcePack.install_dir(),
            PathBuf::from("resourcepacks")
        );
        assert_eq!(
            ContentKind::DataPack.install_dir(),
            PathBuf::from("datapacks")
        );
        assert_eq!(
            ContentKind::Shader.install_dir(),
            PathBuf::from("shaderpacks")
        );
        // 整合包安装的是整个服务端：文件先落到 mods/ 再展开由 Service 负责
        assert_eq!(ContentKind::Modpack.install_dir(), PathBuf::from("mods"));
    }

    #[test]
    fn shader_is_not_server_usable() {
        assert!(!ContentKind::Shader.is_server_usable());
        for kind in [
            ContentKind::Mod,
            ContentKind::Plugin,
            ContentKind::ResourcePack,
            ContentKind::DataPack,
            ContentKind::Modpack,
        ] {
            assert!(kind.is_server_usable(), "{kind}");
        }
    }

    #[test]
    fn datapack_ignores_loader() {
        let request = ContentRequest::new(ContentKind::DataPack).loader("fabric");
        assert_eq!(request.loader_filter(), None);
        let request = ContentRequest::new(ContentKind::Mod).loader("fabric");
        assert_eq!(request.loader_filter(), Some("fabric"));
        // 空加载器不等于「匹配空串」：不做过滤
        let request = ContentRequest::new(ContentKind::Mod).loader("");
        assert_eq!(request.loader_filter(), None);
    }

    #[test]
    fn scoring_prefers_loader_match() {
        let request = ContentRequest::new(ContentKind::Mod)
            .loader("fabric")
            .game_version("1.21.1");
        let fabric = candidate("fabric", "release", &["fabric"], &["1.21.1"]);
        let forge = candidate("forge", "release", &["forge"], &["1.21.1"]);
        assert!(score_candidate(&fabric, &request) > score_candidate(&forge, &request));
    }

    #[test]
    fn scoring_prefers_game_version_match() {
        let request = ContentRequest::new(ContentKind::Mod)
            .loader("fabric")
            .game_version("1.21.1");
        let matching = candidate("a", "release", &["fabric"], &["1.21.1"]);
        let other = candidate("b", "release", &["fabric"], &["1.20.1"]);
        assert!(score_candidate(&matching, &request) > score_candidate(&other, &request));
    }

    #[test]
    fn release_only_filters_prerelease() {
        let request = ContentRequest::new(ContentKind::Mod);
        let ranked = rank_candidates(
            [
                candidate("r", "release", &["fabric"], &["1.21.1"]),
                candidate("b", "beta", &["fabric"], &["1.21.1"]),
            ],
            &request,
        );
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].version_id, "r");
    }

    #[test]
    fn allow_prerelease_keeps_them_and_release_still_wins() {
        let request = ContentRequest::new(ContentKind::Mod).allow_prerelease();
        let ranked = rank_candidates(
            [
                candidate("b", "beta", &["fabric"], &["1.21.1"]),
                candidate("r", "release", &["fabric"], &["1.21.1"]),
            ],
            &request,
        );
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].version_id, "r");
    }

    #[test]
    fn ties_break_by_publish_date_desc() {
        let request = ContentRequest::new(ContentKind::Mod);
        let mut older = candidate("a", "release", &["fabric"], &["1.21.1"]);
        older.date_published = "2023-01-01T00:00:00Z".to_owned();
        let mut newer = candidate("b", "release", &["fabric"], &["1.21.1"]);
        newer.date_published = "2024-01-01T00:00:00Z".to_owned();
        // 版本号长度不同会改变构造出的日期，这里用显式日期覆盖
        let ranked = rank_candidates([older, newer], &request);
        assert_eq!(ranked[0].version_id, "b");
    }

    #[test]
    fn empty_candidates_rank_to_empty() {
        let request = ContentRequest::new(ContentKind::Mod);
        assert!(rank_candidates(Vec::new(), &request).is_empty());
    }

    /// 精选（`featured`）不影响排序：作者置顶的旧版本不能盖过更新的版本
    ///
    /// 实测场景：Cobblemon 的 `1.6.1` 是作者精选、`1.8.4F` 不是，一旦把精选
    /// 算作加分项，「检查更新」就会从 `1.8.4F` 建议降级到 `1.6.1`。
    #[test]
    fn featured_flag_does_not_outrank_a_newer_release() {
        let request = ContentRequest::new(ContentKind::Mod)
            .loader("fabric")
            .game_version("1.21.1");

        let mut old_featured = candidate("old", "release", &["fabric"], &["1.21.1"]);
        old_featured.featured = true;
        old_featured.date_published = "2025-01-26T00:03:08Z".to_owned();
        let mut new_plain = candidate("new", "release", &["fabric"], &["1.21.1"]);
        new_plain.featured = false;
        new_plain.date_published = "2026-10-27T10:10:48Z".to_owned();

        let ranked = rank_candidates([old_featured, new_plain], &request);
        assert_eq!(
            ranked[0].version_id, "new",
            "精选标记不能让旧版本变成「最优候选」"
        );
        assert_eq!(
            decide_update(
                &installed("old", "release", "2025-01-26T00:03:08Z"),
                &ranked
            ),
            UpdateDecision::Available {
                version_id: "new".to_owned(),
                version_number: "new".to_owned(),
            }
        );
    }

    #[test]
    fn guess_kind_maps_upstream_project_type() {
        assert_eq!(ProviderHint::guess_kind("mod"), Some(ContentKind::Mod));
        assert_eq!(
            ProviderHint::guess_kind("modpack"),
            Some(ContentKind::Modpack)
        );
        assert_eq!(
            ProviderHint::guess_kind("shader"),
            Some(ContentKind::Shader)
        );
        assert_eq!(ProviderHint::guess_kind("weird"), None);
    }

    /// 构造「已装版本」：ID 与版本号相同，时间由调用方给
    fn installed(id: &str, channel: &str, date: &str) -> ContentIdentity {
        ContentIdentity {
            hash: "h".to_owned(),
            source: None,
            project_id: "P".to_owned(),
            slug: None,
            title: None,
            version_id: id.to_owned(),
            version_number: id.to_owned(),
            channel: channel.to_owned(),
            date_published: date.to_owned(),
            kind: Some(ContentKind::Mod),
        }
    }

    /// 已装的就是最优候选：不报更新
    #[test]
    fn update_decision_up_to_date_when_ids_match() {
        let request = ContentRequest::new(ContentKind::Mod).loader("fabric");
        let mut v2 = candidate("V2", "release", &["fabric"], &["1.21.1"]);
        v2.date_published = "2024-01-02T00:00:00Z".to_owned();
        let mut v1 = candidate("V1", "release", &["fabric"], &["1.21.1"]);
        v1.date_published = "2024-01-01T00:00:00Z".to_owned();
        let ranked = rank_candidates([v2, v1], &request);
        assert_eq!(
            decide_update(&installed("V2", "release", "2024-01-02T00:00:00Z"), &ranked),
            UpdateDecision::UpToDate
        );
    }

    /// 最优候选不是已装版本：报可更新，并指向候选的版本 ID
    #[test]
    fn update_decision_reports_best_candidate() {
        let request = ContentRequest::new(ContentKind::Mod).loader("fabric");
        let mut older = candidate("OLD", "release", &["fabric"], &["1.21.1"]);
        older.date_published = "2023-01-01T00:00:00Z".to_owned();
        let mut newer = candidate("NEW", "release", &["fabric"], &["1.21.1"]);
        newer.date_published = "2024-01-01T00:00:00Z".to_owned();
        let ranked = rank_candidates([older, newer], &request);
        assert_eq!(
            decide_update(
                &installed("OLD", "release", "2023-01-01T00:00:00Z"),
                &ranked
            ),
            UpdateDecision::Available {
                version_id: "NEW".to_owned(),
                version_number: "NEW".to_owned(),
            }
        );
    }

    /// 装了测试版、候选里只剩更旧的正式版：不能报「有更新」（那是降级）
    ///
    /// 实测场景：JEI 装了 `19.70.0.460`（beta），正式版最新只到 `19.64.0.455`。
    #[test]
    fn update_decision_never_proposes_an_older_release() {
        let request = ContentRequest::new(ContentKind::Mod)
            .loader("fabric")
            .game_version("1.21.1");
        let mut release = candidate("19.64.0.455", "release", &["fabric"], &["1.21.1"]);
        release.date_published = "2026-10-16T08:32:37Z".to_owned();
        let ranked = rank_candidates([release], &request);

        assert_eq!(
            decide_update(
                &installed("19.70.0.460", "beta", "2026-10-25T14:13:45Z"),
                &ranked
            ),
            UpdateDecision::UpToDate,
            "比已装版本旧的正式版不能被当成更新"
        );
    }

    /// 装了测试版、候选里有更新的正式版：仍然要报更新
    #[test]
    fn update_decision_still_upgrades_beta_to_a_newer_release() {
        let request = ContentRequest::new(ContentKind::Mod)
            .loader("fabric")
            .game_version("1.21.1");
        let mut release = candidate("20.0.0", "release", &["fabric"], &["1.21.1"]);
        release.date_published = "2026-11-01T00:00:00Z".to_owned();
        let ranked = rank_candidates([release], &request);

        assert_eq!(
            decide_update(
                &installed("19.70.0.460", "beta", "2026-10-25T14:13:45Z"),
                &ranked
            ),
            UpdateDecision::Available {
                version_id: "20.0.0".to_owned(),
                version_number: "20.0.0".to_owned(),
            }
        );
    }

    /// 没有候选（如项目已下架）：不能说「有更新」，也不能说「已最新」是空话
    #[test]
    fn update_decision_without_candidates_is_up_to_date() {
        assert_eq!(
            decide_update(&installed("V1", "release", "2024-01-01T00:00:00Z"), &[]),
            UpdateDecision::UpToDate
        );
    }
}
