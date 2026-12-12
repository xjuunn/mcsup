//! 插件依赖：版本要求、依赖图与安装顺序
//!
//! 依赖是**安装期**概念，回答「装 A 之前还要装谁」；跨插件运行期协作走
//! [`crate::plugin::contract`]（`provides` / `consumes`），两者互不替代。
//!
//! 本模块只做判定，不碰 I/O：
//!
//! - 解析并比较 `SemVer` 版本（预发布按 `SemVer` 优先级）；
//! - 解析版本要求（`*` / 精确 / `^` / `~` / 比较 / 通配）；
//! - 给定一张已发现的依赖图，返回「依赖在前、根在后」的安装顺序，并拒绝
//!   缺失依赖、版本不符与环。
//!
//! 发现节点（已安装记录、产物内 `dependencies/`、显式来源）是调用方的 I/O
//! 编排；这里只回答「顺序对不对、缺不缺、版本够不够」。判定集中在此处，
//! 入口不重复实现一套。

use crate::plugin::PluginId;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt;

/// 单个插件最多声明的直接依赖数
pub const MAX_DEPENDENCIES: usize = 16;

/// 解析后的 `SemVer` 版本
///
/// `build` 不参与比较（SemVer 2.0.0 §10），但仍保留以便往返展示。
#[derive(Debug, Clone)]
pub struct Version {
    /// 主版本
    pub major: u64,
    /// 次版本
    pub minor: u64,
    /// 修订号
    pub patch: u64,
    /// 预发布标识
    pub pre: Vec<Identifier>,
    /// 构建元数据（不参与比较）
    pub build: Vec<String>,
}

impl PartialEq for Version {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Version {}

/// 预发布标识：数字段按数值比较，字母段按字典序
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Identifier {
    /// 纯数字标识
    Numeric(u64),
    /// 字母数字标识
    Alpha(String),
}

impl Ord for Identifier {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Numeric(a), Self::Numeric(b)) => a.cmp(b),
            (Self::Numeric(_), Self::Alpha(_)) => Ordering::Less,
            (Self::Alpha(_), Self::Numeric(_)) => Ordering::Greater,
            (Self::Alpha(a), Self::Alpha(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for Identifier {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Version {
    /// 解析严格 `SemVer`（不含 `v` 前缀）
    ///
    /// # Errors
    ///
    /// 形状非法、数字段带前导零或标识字符集不符时返回
    /// [`DependencyError::InvalidVersion`]
    pub fn parse(raw: &str) -> Result<Self, DependencyError> {
        let invalid = |reason: &str| DependencyError::InvalidVersion {
            raw: raw.to_owned(),
            reason: reason.to_owned(),
        };
        let (rest, build) = match raw.split_once('+') {
            Some((rest, build)) => (rest, Some(build)),
            None => (raw, None),
        };
        let (core, pre) = match rest.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (rest, None),
        };
        let mut parts = core.split('.');
        let (Some(major), Some(minor), Some(patch), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(invalid("expected major.minor.patch"));
        };
        let major = parse_numeric(major).ok_or_else(|| invalid("major is not a number"))?;
        let minor = parse_numeric(minor).ok_or_else(|| invalid("minor is not a number"))?;
        let patch = parse_numeric(patch).ok_or_else(|| invalid("patch is not a number"))?;
        let pre = match pre {
            Some(pre) => parse_pre(pre).ok_or_else(|| invalid("invalid pre-release"))?,
            None => Vec::new(),
        };
        let build = match build {
            Some(build) => parse_build(build).ok_or_else(|| invalid("invalid build metadata"))?,
            None => Vec::new(),
        };
        Ok(Self {
            major,
            minor,
            patch,
            pre,
            build,
        })
    }

    /// 去掉预发布与构建后的核心版本，用于 `^` / `~` 上界计算
    fn core(&self) -> Self {
        Self {
            major: self.major,
            minor: self.minor,
            patch: self.patch,
            pre: Vec::new(),
            build: Vec::new(),
        }
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.major
            .cmp(&other.major)
            .then_with(|| self.minor.cmp(&other.minor))
            .then_with(|| self.patch.cmp(&other.patch))
            .then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                // 有预发布标识的版本低于同核心的正式版
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => self.pre.cmp(&other.pre),
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if !self.pre.is_empty() {
            f.write_str("-")?;
            for (index, ident) in self.pre.iter().enumerate() {
                if index > 0 {
                    f.write_str(".")?;
                }
                match ident {
                    Identifier::Numeric(value) => write!(f, "{value}")?,
                    Identifier::Alpha(text) => f.write_str(text)?,
                }
            }
        }
        Ok(())
    }
}

/// 版本要求
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VersionReq {
    /// `*`：任意版本
    Any,
    /// 精确版本
    Exact(Version),
    /// `^x.y.z`：兼容版本
    Caret(Version),
    /// `~x.y.z`：同一次版本
    Tilde(Version),
    /// `>x.y.z`
    Greater(Version),
    /// `>=x.y.z`
    GreaterEq(Version),
    /// `<x.y.z`
    Less(Version),
    /// `<=x.y.z`
    LessEq(Version),
    /// `x`：任意同主版本
    Major(u64),
    /// `x.y`：任意同主次版本
    Minor(u64, u64),
}

impl VersionReq {
    /// 解析版本要求
    ///
    /// 接受：`*`、`1.2.3`、`=1.2.3`、`^1.2`、`~1.2.3`、`>=1.2`、`<2`、
    /// `1.x`、`1.2.x`。裸写 `1` / `1.2` 视为通配（`1.x` / `1.2.x`），
    /// 与「精确」区分，避免 `1.2` 被误解成 `1.2.0`。
    ///
    /// # Errors
    ///
    /// 形状非法、数字段带前导零或操作符后为空时返回
    /// [`DependencyError::InvalidReq`]
    pub fn parse(raw: &str) -> Result<Self, DependencyError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(DependencyError::InvalidReq {
                raw: raw.to_owned(),
                reason: "requirement is empty".to_owned(),
            });
        }
        if trimmed == "*" || trimmed.eq_ignore_ascii_case("x") {
            return Ok(Self::Any);
        }
        let (operator, rest) = split_operator(trimmed);
        let rest = rest.trim();
        let invalid = |reason: &str| DependencyError::InvalidReq {
            raw: raw.to_owned(),
            reason: reason.to_owned(),
        };
        if rest.is_empty() {
            return Err(invalid("operator has no version"));
        }
        let parts: Vec<&str> = rest.split('.').collect();
        if parts.len() > 3 {
            return Err(invalid("too many version components"));
        }
        let wildcard = parts.iter().any(|part| is_wildcard(part));

        match operator {
            Operator::Bare => {
                if wildcard || parts.len() < 3 {
                    return wildcard_req(&parts).ok_or_else(|| invalid("invalid wildcard version"));
                }
                let version = Version::parse(rest)?;
                Ok(Self::Exact(version))
            }
            Operator::Exact => Ok(Self::Exact(Version::parse(rest)?)),
            Operator::Caret => {
                let version = partial_version(&parts).ok_or_else(|| invalid("invalid version"))?;
                Ok(Self::Caret(version))
            }
            Operator::Tilde => {
                let version = partial_version(&parts).ok_or_else(|| invalid("invalid version"))?;
                Ok(Self::Tilde(version))
            }
            Operator::Greater => {
                let version = partial_version(&parts).ok_or_else(|| invalid("invalid version"))?;
                Ok(Self::Greater(version))
            }
            Operator::GreaterEq => {
                let version = partial_version(&parts).ok_or_else(|| invalid("invalid version"))?;
                Ok(Self::GreaterEq(version))
            }
            Operator::Less => {
                let version = partial_version(&parts).ok_or_else(|| invalid("invalid version"))?;
                Ok(Self::Less(version))
            }
            Operator::LessEq => {
                let version = partial_version(&parts).ok_or_else(|| invalid("invalid version"))?;
                Ok(Self::LessEq(version))
            }
        }
    }

    /// 版本是否满足要求
    #[must_use]
    pub fn matches(&self, version: &Version) -> bool {
        match self {
            Self::Any => true,
            Self::Exact(base) => version == base,
            Self::Caret(base) => version >= base && version < &caret_upper(base),
            Self::Tilde(base) => version >= base && version < &tilde_upper(base),
            Self::Greater(base) => version > base,
            Self::GreaterEq(base) => version >= base,
            Self::Less(base) => version < base,
            Self::LessEq(base) => version <= base,
            Self::Major(major) => version.major == *major,
            Self::Minor(major, minor) => version.major == *major && version.minor == *minor,
        }
    }
}

impl fmt::Display for VersionReq {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Any => f.write_str("*"),
            Self::Exact(version) => write!(f, "={version}"),
            Self::Caret(version) => write!(f, "^{version}"),
            Self::Tilde(version) => write!(f, "~{version}"),
            Self::Greater(version) => write!(f, ">{version}"),
            Self::GreaterEq(version) => write!(f, ">={version}"),
            Self::Less(version) => write!(f, "<{version}"),
            Self::LessEq(version) => write!(f, "<={version}"),
            Self::Major(major) => write!(f, "{major}.x"),
            Self::Minor(major, minor) => write!(f, "{major}.{minor}.x"),
        }
    }
}

/// 一条依赖声明
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dependency {
    /// 被依赖插件 id
    pub id: PluginId,
    /// 版本要求
    pub req: VersionReq,
    /// 缺失时是否允许继续（可选依赖）
    pub optional: bool,
}

impl Dependency {
    /// 给定版本是否满足该依赖
    #[must_use]
    pub fn satisfied_by(&self, version: &Version) -> bool {
        self.req.matches(version)
    }
}

/// 依赖图节点：一个可安装或已安装的插件
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphNode {
    /// 插件 id
    pub id: PluginId,
    /// 节点版本
    pub version: Version,
    /// 该节点自身的依赖
    pub deps: Vec<Dependency>,
    /// 是否已安装（已安装的节点在计划里标记为复用）
    pub installed: bool,
}

/// 计划中一步的动作
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepAction {
    /// 需要安装
    Install,
    /// 已安装且版本满足，复用
    Reuse,
}

/// 安装计划中的一步
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanStep {
    /// 插件 id
    pub id: PluginId,
    /// 版本
    pub version: Version,
    /// 动作
    pub action: StepAction,
}

/// 依赖图解析失败
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ResolveError {
    /// 必需依赖没有可用节点
    #[error("dependency {id} required by {required_by} has no available source")]
    Missing {
        /// 缺失的插件
        id: PluginId,
        /// 声明它的插件
        required_by: PluginId,
    },
    /// 可用节点版本不满足要求
    #[error("{id} {available} does not satisfy {req} required by {required_by}")]
    VersionConflict {
        /// 被依赖插件
        id: PluginId,
        /// 声明它的插件
        required_by: PluginId,
        /// 版本要求
        req: String,
        /// 可用版本
        available: String,
    },
    /// 依赖成环
    #[error("dependency cycle: {}", display_cycle(.ids))]
    Cycle {
        /// 环上的插件（首尾相同）
        ids: Vec<PluginId>,
    },
    /// 同一 id 出现两个节点
    #[error("duplicate dependency node: {id}")]
    Duplicate {
        /// 重复的插件
        id: PluginId,
    },
}

fn display_cycle(ids: &[PluginId]) -> String {
    ids.iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(" -> ")
}

/// 解析后的版本要求文本非法
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DependencyError {
    /// 版本非法
    #[error("invalid version {raw:?}: {reason}")]
    InvalidVersion {
        /// 原始值
        raw: String,
        /// 原因
        reason: String,
    },
    /// 版本要求非法
    #[error("invalid version requirement {raw:?}: {reason}")]
    InvalidReq {
        /// 原始值
        raw: String,
        /// 原因
        reason: String,
    },
}

/// 计算安装顺序：依赖在前，根在最后
///
/// 只遍历从 `root` 可达的节点；图中多余节点被忽略。环、缺失的必需依赖、
/// 版本不符与重复 id 都返回错误。可选依赖缺失时跳过。
///
/// # Errors
///
/// 见 [`ResolveError`]
pub fn plan(root: &PluginId, nodes: &[GraphNode]) -> Result<Vec<PlanStep>, ResolveError> {
    let mut map: BTreeMap<PluginId, &GraphNode> = BTreeMap::new();
    for node in nodes {
        if map.insert(node.id.clone(), node).is_some() {
            return Err(ResolveError::Duplicate {
                id: node.id.clone(),
            });
        }
    }
    if !map.contains_key(root) {
        return Err(ResolveError::Missing {
            id: root.clone(),
            required_by: root.clone(),
        });
    }
    let mut state: BTreeMap<PluginId, Visit> = BTreeMap::new();
    let mut stack: Vec<PluginId> = Vec::new();
    let mut order: Vec<&GraphNode> = Vec::new();
    visit(root, &map, &mut state, &mut stack, &mut order)?;
    Ok(order
        .into_iter()
        .map(|node| PlanStep {
            id: node.id.clone(),
            version: node.version.clone(),
            action: if node.installed {
                StepAction::Reuse
            } else {
                StepAction::Install
            },
        })
        .collect())
}

/// DFS 访问状态
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Visit {
    /// 正在访问（在栈上）
    Active,
    /// 已完成
    Done,
}

fn visit<'a>(
    id: &PluginId,
    map: &BTreeMap<PluginId, &'a GraphNode>,
    state: &mut BTreeMap<PluginId, Visit>,
    stack: &mut Vec<PluginId>,
    order: &mut Vec<&'a GraphNode>,
) -> Result<(), ResolveError> {
    match state.get(id) {
        Some(Visit::Done) => return Ok(()),
        Some(Visit::Active) => {
            let start = stack.iter().position(|item| item == id).unwrap_or(0);
            let mut cycle = stack.get(start..).unwrap_or(&[]).to_vec();
            cycle.push(id.clone());
            return Err(ResolveError::Cycle { ids: cycle });
        }
        None => {}
    }
    state.insert(id.clone(), Visit::Active);
    stack.push(id.clone());
    let Some(node) = map.get(id) else {
        return Err(ResolveError::Missing {
            id: id.clone(),
            required_by: id.clone(),
        });
    };
    for dep in &node.deps {
        match map.get(&dep.id) {
            Some(child) => {
                if !dep.req.matches(&child.version) {
                    return Err(ResolveError::VersionConflict {
                        id: dep.id.clone(),
                        required_by: node.id.clone(),
                        req: dep.req.to_string(),
                        available: child.version.to_string(),
                    });
                }
                visit(&child.id, map, state, stack, order)?;
            }
            None => {
                if !dep.optional {
                    return Err(ResolveError::Missing {
                        id: dep.id.clone(),
                        required_by: node.id.clone(),
                    });
                }
            }
        }
    }
    stack.pop();
    state.insert(id.clone(), Visit::Done);
    order.push(node);
    Ok(())
}

/// 一条未满足的安装期依赖
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Unsatisfied {
    /// 依赖没有安装
    Missing {
        /// 依赖的插件
        id: PluginId,
        /// 版本要求
        req: VersionReq,
    },
    /// 依赖已安装但版本不满足要求
    VersionMismatch {
        /// 依赖的插件
        id: PluginId,
        /// 版本要求
        req: VersionReq,
        /// 已安装版本
        installed: Version,
    },
}

impl fmt::Display for Unsatisfied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing { id, req } => write!(f, "missing dependency {id} ({req})"),
            Self::VersionMismatch { id, req, installed } => {
                write!(f, "dependency {id} needs {req}, installed {installed}")
            }
        }
    }
}

/// 检查已安装版本是否满足全部必需依赖
///
/// 可选依赖缺失或版本不符都不算问题：它的语义就是「有就用、没有也行」。
/// 返回顺序与 `requires` 一致，便于报告按声明顺序展示。
#[must_use]
pub fn unsatisfied(
    requires: &[Dependency],
    installed: &BTreeMap<PluginId, Version>,
) -> Vec<Unsatisfied> {
    let mut issues = Vec::new();
    for dep in requires {
        if dep.optional {
            continue;
        }
        match installed.get(&dep.id) {
            Some(version) if dep.satisfied_by(version) => {}
            Some(version) => issues.push(Unsatisfied::VersionMismatch {
                id: dep.id.clone(),
                req: dep.req.clone(),
                installed: version.clone(),
            }),
            None => issues.push(Unsatisfied::Missing {
                id: dep.id.clone(),
                req: dep.req.clone(),
            }),
        }
    }
    issues
}

/// 版本要求里的操作符
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Operator {
    Bare,
    Exact,
    Caret,
    Tilde,
    Greater,
    GreaterEq,
    Less,
    LessEq,
}

fn split_operator(raw: &str) -> (Operator, &str) {
    if let Some(rest) = raw.strip_prefix(">=") {
        (Operator::GreaterEq, rest)
    } else if let Some(rest) = raw.strip_prefix("<=") {
        (Operator::LessEq, rest)
    } else if let Some(rest) = raw.strip_prefix('>') {
        (Operator::Greater, rest)
    } else if let Some(rest) = raw.strip_prefix('<') {
        (Operator::Less, rest)
    } else if let Some(rest) = raw.strip_prefix('^') {
        (Operator::Caret, rest)
    } else if let Some(rest) = raw.strip_prefix('~') {
        (Operator::Tilde, rest)
    } else if let Some(rest) = raw.strip_prefix('=') {
        (Operator::Exact, rest)
    } else {
        (Operator::Bare, raw)
    }
}

fn is_wildcard(part: &str) -> bool {
    part == "*" || part.eq_ignore_ascii_case("x")
}

/// 通配版本：`1` / `1.x` → `Major`，`1.2` / `1.2.x` → `Minor`
fn wildcard_req(parts: &[&str]) -> Option<VersionReq> {
    let major = parts.first().and_then(|part| parse_numeric(part))?;
    match parts.get(1) {
        None => Some(VersionReq::Major(major)),
        Some(part) if is_wildcard(part) => Some(VersionReq::Major(major)),
        Some(part) => {
            let minor = parse_numeric(part)?;
            match parts.get(2) {
                None => Some(VersionReq::Minor(major, minor)),
                Some(part) if is_wildcard(part) => Some(VersionReq::Minor(major, minor)),
                Some(_) => None,
            }
        }
    }
}

/// 部分版本：缺失段补 0，允许通配段（也补 0）
fn partial_version(parts: &[&str]) -> Option<Version> {
    let mut values = [0_u64; 3];
    for (index, part) in parts.iter().take(3).enumerate() {
        if is_wildcard(part) {
            continue;
        }
        values[index] = parse_numeric(part)?;
    }
    Some(Version {
        major: values[0],
        minor: values[1],
        patch: values[2],
        pre: Vec::new(),
        build: Vec::new(),
    })
}

fn caret_upper(base: &Version) -> Version {
    let core = base.core();
    if core.major > 0 {
        Version {
            major: core.major + 1,
            minor: 0,
            patch: 0,
            pre: Vec::new(),
            build: Vec::new(),
        }
    } else if core.minor > 0 {
        Version {
            major: 0,
            minor: core.minor + 1,
            patch: 0,
            pre: Vec::new(),
            build: Vec::new(),
        }
    } else {
        Version {
            major: 0,
            minor: 0,
            patch: core.patch + 1,
            pre: Vec::new(),
            build: Vec::new(),
        }
    }
}

fn tilde_upper(base: &Version) -> Version {
    Version {
        major: base.major,
        minor: base.minor + 1,
        patch: 0,
        pre: Vec::new(),
        build: Vec::new(),
    }
}

fn parse_numeric(part: &str) -> Option<u64> {
    if part.is_empty()
        || !part.bytes().all(|byte| byte.is_ascii_digit())
        || (part.len() > 1 && part.starts_with('0'))
    {
        return None;
    }
    part.parse::<u64>().ok()
}

fn parse_pre(raw: &str) -> Option<Vec<Identifier>> {
    if raw.is_empty() {
        return None;
    }
    let mut identifiers = Vec::new();
    for part in raw.split('.') {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return None;
        }
        if part.bytes().all(|b| b.is_ascii_digit()) {
            identifiers.push(Identifier::Numeric(parse_numeric(part)?));
        } else {
            identifiers.push(Identifier::Alpha(part.to_owned()));
        }
    }
    Some(identifiers)
}

fn parse_build(raw: &str) -> Option<Vec<String>> {
    if raw.is_empty() {
        return None;
    }
    let mut identifiers = Vec::new();
    for part in raw.split('.') {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return None;
        }
        identifiers.push(part.to_owned());
    }
    Some(identifiers)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(raw: &str) -> PluginId {
        PluginId::parse(raw).expect("id")
    }

    fn version(raw: &str) -> Version {
        Version::parse(raw).expect("version")
    }

    fn node(raw: &str, version_raw: &str, deps: &[(&str, &str)], installed: bool) -> GraphNode {
        GraphNode {
            id: id(raw),
            version: version(version_raw),
            deps: deps
                .iter()
                .map(|(dep_id, req)| Dependency {
                    id: id(dep_id),
                    req: VersionReq::parse(req).expect("req"),
                    optional: false,
                })
                .collect(),
            installed,
        }
    }

    #[test]
    fn version_parses_and_orders_by_semver_precedence() {
        assert_eq!(
            version("1.2.3"),
            Version {
                major: 1,
                minor: 2,
                patch: 3,
                pre: Vec::new(),
                build: Vec::new(),
            }
        );
        assert!(version("1.0.0-alpha") < version("1.0.0"));
        assert!(version("1.0.0-alpha") < version("1.0.0-alpha.1"));
        assert!(version("1.0.0-alpha.1") < version("1.0.0-alpha.beta"));
        assert!(version("1.0.0-alpha.beta") < version("1.0.0-beta"));
        assert!(version("1.0.0-beta.2") < version("1.0.0-beta.11"));
        assert!(version("1.0.0-beta.11") < version("1.0.0-rc.1"));
        assert!(version("1.0.0-rc.1") < version("1.0.0"));
        // build 不参与比较
        assert_eq!(version("1.0.0+a"), version("1.0.0+b"));
        assert_eq!(version("1.0.0+a"), version("1.0.0"));
    }

    #[test]
    fn version_rejects_invalid_shapes() {
        for raw in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "v1.2.3",
            "01.2.3",
            "1.02.3",
            "1.2.03",
            "1.2.x",
            "1.2.3-",
            "1.2.3+",
            "1.2.3-a..b",
        ] {
            assert!(Version::parse(raw).is_err(), "{raw}");
        }
    }

    #[test]
    fn version_req_parses_and_matches() {
        let cases = [
            ("*", "0.0.1", true),
            ("*", "9.9.9", true),
            ("1.2.3", "1.2.3", true),
            ("1.2.3", "1.2.4", false),
            ("=1.2.3", "1.2.3", true),
            ("^1.2.3", "1.9.0", true),
            ("^1.2.3", "2.0.0", false),
            ("^0.2.3", "0.2.9", true),
            ("^0.2.3", "0.3.0", false),
            ("^0.0.3", "0.0.3", true),
            ("^0.0.3", "0.0.4", false),
            ("~1.2.3", "1.2.9", true),
            ("~1.2.3", "1.3.0", false),
            (">=1.2.0", "1.2.0", true),
            (">=1.2.0", "1.1.9", false),
            (">1.2.0", "1.2.0", false),
            ("<2.0.0", "1.9.9", true),
            ("<=2.0.0", "2.0.0", true),
            ("1.x", "1.9.9", true),
            ("1.x", "2.0.0", false),
            ("1.2.x", "1.2.9", true),
            ("1.2.x", "1.3.0", false),
            ("1", "1.5.0", true),
            ("1.2", "1.2.7", true),
            ("1.2", "1.3.0", false),
        ];
        for (req_raw, version_raw, expected) in cases {
            let req = VersionReq::parse(req_raw).expect(req_raw);
            assert_eq!(
                req.matches(&version(version_raw)),
                expected,
                "{req_raw} vs {version_raw}"
            );
        }
    }

    #[test]
    fn version_req_rejects_invalid() {
        for raw in ["", ">=", "^", "~", "1.2.3.4", "^1.2.3.4", "abc"] {
            assert!(VersionReq::parse(raw).is_err(), "{raw}");
        }
    }

    #[test]
    fn plan_orders_dependencies_before_root() {
        let nodes = vec![
            node("app", "1.0.0", &[("bridge", "^0.3")], false),
            node("bridge", "0.3.1", &[("corelib", "1.x")], false),
            node("corelib", "1.4.0", &[], true),
        ];
        let steps = plan(&id("app"), &nodes).expect("plan");
        let order: Vec<&str> = steps.iter().map(|step| step.id.as_str()).collect();
        assert_eq!(order, ["corelib", "bridge", "app"]);
        assert_eq!(steps[0].action, StepAction::Reuse);
        assert_eq!(steps[1].action, StepAction::Install);
        assert_eq!(steps[2].action, StepAction::Install);
    }

    #[test]
    fn plan_detects_missing_required_dependency() {
        let nodes = vec![node("app", "1.0.0", &[("bridge", "^1")], false)];
        let err = plan(&id("app"), &nodes).expect_err("missing");
        assert!(matches!(err, ResolveError::Missing { .. }), "{err:?}");
    }

    #[test]
    fn plan_allows_missing_optional_dependency() {
        let mut app = node("app", "1.0.0", &[], false);
        app.deps.push(Dependency {
            id: id("optional"),
            req: VersionReq::parse("^1").expect("req"),
            optional: true,
        });
        let steps = plan(&id("app"), &[app]).expect("plan");
        assert_eq!(steps.len(), 1);
    }

    #[test]
    fn plan_rejects_version_conflict() {
        let nodes = vec![
            node("app", "1.0.0", &[("bridge", "^1")], false),
            node("bridge", "0.3.0", &[], false),
        ];
        let err = plan(&id("app"), &nodes).expect_err("conflict");
        assert!(
            matches!(err, ResolveError::VersionConflict { .. }),
            "{err:?}"
        );
    }

    #[test]
    fn plan_detects_cycles() {
        let nodes = vec![
            node("aa", "1.0.0", &[("bb", "^1")], false),
            node("bb", "1.0.0", &[("aa", "^1")], false),
        ];
        let err = plan(&id("aa"), &nodes).expect_err("cycle");
        match err {
            ResolveError::Cycle { ids } => {
                assert_eq!(ids.first(), ids.last());
                assert!(ids.len() >= 3);
            }
            other => panic!("expected cycle, got {other:?}"),
        }
    }

    #[test]
    fn plan_rejects_duplicate_nodes() {
        let nodes = vec![
            node("aa", "1.0.0", &[], false),
            node("aa", "1.0.1", &[], false),
        ];
        let err = plan(&id("aa"), &nodes).expect_err("duplicate");
        assert!(matches!(err, ResolveError::Duplicate { .. }), "{err:?}");
    }

    #[test]
    fn plan_ignores_unreachable_nodes() {
        let nodes = vec![
            node("app", "1.0.0", &[], false),
            node("orphan", "1.0.0", &[("missing", "^1")], false),
        ];
        let steps = plan(&id("app"), &nodes).expect("plan");
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].id.as_str(), "app");
    }

    #[test]
    fn unsatisfied_reports_missing_and_version_mismatch() {
        let requires = vec![
            Dependency {
                id: id("bridge"),
                req: VersionReq::parse("^1.2").expect("req"),
                optional: false,
            },
            Dependency {
                id: id("corelib"),
                req: VersionReq::parse("^2").expect("req"),
                optional: false,
            },
            Dependency {
                id: id("audit-log"),
                req: VersionReq::parse("^3").expect("req"),
                optional: true,
            },
        ];
        let installed = BTreeMap::from([
            (id("bridge"), version("1.9.0")),
            (id("corelib"), version("1.4.0")),
        ]);
        let issues = unsatisfied(&requires, &installed);
        assert_eq!(issues.len(), 1);
        assert!(matches!(
            &issues[0],
            Unsatisfied::VersionMismatch { id: mismatch, installed, .. }
                if mismatch.as_str() == "corelib" && installed == &version("1.4.0")
        ));

        // 缺失的必需依赖单独报 Missing；可选依赖不出现
        let issues = unsatisfied(&requires[..1], &BTreeMap::new());
        assert_eq!(issues.len(), 1);
        assert!(matches!(&issues[0], Unsatisfied::Missing { .. }));
        let optional_only = unsatisfied(&requires[2..], &BTreeMap::new());
        assert!(optional_only.is_empty());
    }
}
