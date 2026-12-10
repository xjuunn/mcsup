//! 发布版本号解析与比较
//!
//! `mcsup update` 要把当前编译版本与 GitHub 最新 Release 的 tag 比大小。版本串
//! 只有两个来源：编译期的 `CARGO_PKG_VERSION`（如 `0.1.0`）与 Release tag
//! （如 `v0.2.0`、`v0.2.0-rc1`）。这里实现够用的语义化比较：数字段逐段比、
//! 预发布版本低于同号的正式版，不引入 `semver` 依赖只为两三个版本串服务。

use std::cmp::Ordering;

/// 解析后的发布版本
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseVersion {
    core: Vec<u64>,
    pre: Option<Vec<String>>,
}

impl ReleaseVersion {
    /// 解析 `v1.2.3` / `1.2.3` / `1.2.3-rc1` / `1.2.3+build.5`
    ///
    /// 返回 `None` 表示版本串无法识别（空串、非数字段）。
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        if raw.is_empty() {
            return None;
        }
        let raw = raw.strip_prefix(['v', 'V']).unwrap_or(raw);
        // 构建元数据不参与比较
        let raw = raw.split('+').next().unwrap_or(raw);
        let (core, pre) = match raw.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (raw, None),
        };
        let core = core
            .split('.')
            .map(str::parse::<u64>)
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        if core.is_empty() {
            return None;
        }
        let pre = pre
            .filter(|pre| !pre.is_empty())
            .map(|pre| pre.split('.').map(str::to_owned).collect::<Vec<_>>());
        Some(Self { core, pre })
    }

    /// 是否预发布（带 `-rc1` 这类后缀）
    #[must_use]
    pub fn is_prerelease(&self) -> bool {
        self.pre.is_some()
    }

    fn cmp_core(&self, other: &Self) -> Ordering {
        let len = self.core.len().max(other.core.len());
        for index in 0..len {
            let left = self.core.get(index).copied().unwrap_or(0);
            let right = other.core.get(index).copied().unwrap_or(0);
            match left.cmp(&right) {
                Ordering::Equal => {}
                ord => return ord,
            }
        }
        Ordering::Equal
    }
}

impl Ord for ReleaseVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        match self.cmp_core(other) {
            Ordering::Equal => match (&self.pre, &other.pre) {
                (None, None) => Ordering::Equal,
                // 同号时正式版高于预发布版
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(left), Some(right)) => cmp_prerelease(left, right),
            },
            ord => ord,
        }
    }
}

impl PartialOrd for ReleaseVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn cmp_prerelease(left: &[String], right: &[String]) -> Ordering {
    let len = left.len().min(right.len());
    for index in 0..len {
        let ord = cmp_identifier(&left[index], &right[index]);
        if ord != Ordering::Equal {
            return ord;
        }
    }
    left.len().cmp(&right.len())
}

fn cmp_identifier(left: &str, right: &str) -> Ordering {
    match (left.parse::<u64>(), right.parse::<u64>()) {
        (Ok(a), Ok(b)) => a.cmp(&b),
        // 数字标识低于字母标识
        (Ok(_), Err(_)) => Ordering::Less,
        (Err(_), Ok(_)) => Ordering::Greater,
        (Err(_), Err(_)) => left.cmp(right),
    }
}

/// 最新版本是否比当前版本更新
///
/// 任一版本串无法解析时返回 `false`：宁可不升级，也不拿一个错误的比较结果去
/// 替换正在运行的二进制。
#[must_use]
pub fn is_newer(latest: &str, current: &str) -> bool {
    match (
        ReleaseVersion::parse(latest),
        ReleaseVersion::parse(current),
    ) {
        (Some(latest), Some(current)) => latest > current,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_prefix_and_metadata() {
        assert!(ReleaseVersion::parse("v1.2.3").is_some());
        assert!(ReleaseVersion::parse("V1.2.3+build.5").is_some());
        assert!(ReleaseVersion::parse("").is_none());
        assert!(ReleaseVersion::parse("nope").is_none());
    }

    #[test]
    fn prerelease_flag() {
        let rc = ReleaseVersion::parse("1.0.0-rc1").expect("parse prerelease");
        assert!(rc.is_prerelease());
        let stable = ReleaseVersion::parse("1.0.0").expect("parse stable");
        assert!(!stable.is_prerelease());
    }

    #[test]
    fn newer_detection() {
        assert!(is_newer("v0.2.0", "0.1.0"));
        assert!(!is_newer("v0.1.0", "0.1.0"));
        assert!(!is_newer("v0.1.0", "0.2.0"));
        assert!(is_newer("1.2.10", "1.2.9"));
        assert!(is_newer("v1.0.0", "1.0.0-rc1"));
        assert!(!is_newer("v1.0.0-rc1", "1.0.0"));
        assert!(!is_newer("garbage", "0.1.0"));
    }
}
