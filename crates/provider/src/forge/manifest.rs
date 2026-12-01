//! Forge 官方 Maven 元数据模型
//!
//! 只声明本项目用到的字段；上游新增字段不影响解析。端点清单（均已实测可达）：
//!
//! - `GET {files}/net/minecraftforge/forge/maven-metadata.json`
//!   —— MC 版本 → build 列表，**主选**。key 是纯 MC 版本号（如 `1.21.1`），
//!   value 是该 MC 下的完整 `MC-Forge` 串数组。
//! - `GET {files}/net/minecraftforge/forge/promotions_slim.json`
//!   —— 官方推荐的 `latest` / `recommended` 版本，用于挑选默认 build。
//!
//! 两处都由 `files.minecraftforge.net` 提供；镜像只需替换根地址。
//!
//! # 顺序陷阱
//!
//! `maven-metadata.json` 的数组按「旧版本在前」排列，**末项才是最新 build**，
//! 与 Fabric Meta 的「新版本在前」相反。任何选取逻辑都必须显式取末项，不能
//! 假设首项最新。

use serde::Deserialize;
use std::collections::BTreeMap;

/// `maven-metadata.json` 的结构：MC 版本 → 该版本下的 build 串列表
///
/// 例如 `{"1.21.1": ["1.21.1-52.0.0", ..., "1.21.1-52.1.20"]}`。
/// `BTreeMap` 保证遍历顺序稳定（版本号字典序），便于测试与展示。
pub(crate) type MavenMetadata = BTreeMap<String, Vec<String>>;

/// `promotions_slim.json` 的响应
#[derive(Debug, Deserialize)]
pub(crate) struct Promotions {
    /// `promos` 表：key 形如 `1.21.1-latest` / `1.21.1-recommended`
    #[serde(default)]
    pub(crate) promos: BTreeMap<String, String>,
}

impl Promotions {
    /// 某 MC 版本官方推荐的**短 forge 版本**（如 `52.1.20`）
    ///
    /// `recommended` 视为生产可用版本，`latest` 是尝鲜版；两者都没有时返回
    /// `None`，由调用方退回 maven-metadata 的末项。
    ///
    /// **返回上游原值，不拼 `{mc}-` 前缀**：拼出来的串只是「看起来像 build」
    /// 的自造标识，旧版 Forge 的 build 末尾还带一段后缀
    /// （`1.7.10-10.13.4.1614-1.7.10`），自造串永远不可能与它对上。
    /// 调用方用 [`super::client::select_build`] 在真实列表里做前缀匹配。
    #[must_use]
    pub(crate) fn preferred(&self, mc: &str) -> Option<&str> {
        self.promos
            .get(&format!("{mc}-recommended"))
            .or_else(|| self.promos.get(&format!("{mc}-latest")))
            .map(String::as_str)
    }
}

/// 一个 Forge build 的 Maven 坐标
///
/// build 串取自上游 `maven-metadata.json` 的**原文**（如 `1.21.1-52.0.1`、
/// `1.7.10-10.13.4.1614-1.7.10`），据此拼出 Maven 路径与文件名。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ForgeBuild<'a> {
    /// 完整串，如 `1.21.1-52.0.1`
    pub(crate) full: &'a str,
}

impl ForgeBuild<'_> {
    /// 是否为合法 build 串（会被拼进 URL 与文件名，必须严查）
    ///
    /// 真正要成立的不变式只有一条：**它是一个安全的单一路径段**。校验的是
    /// 「能不能原样落进 URL / 目录 / 文件名」，而不是「像不像版本号」：
    ///
    /// - `1.21.1-52.0.1`、`1.7.10-10.13.4.1614-1.7.10`、`1.9-12.16.1.1938-1.9.0`
    ///   都是上游真实存在的形态，段数各不相同，任何「段数 / 字符集」假设都会
    ///   在某条老版本上失效。
    /// - `../`、盘符、冒号、控制字符、Windows 设备名必须挡住。
    ///
    /// 复用 `domain::path` 的跨平台路径段判定，与元数据落盘同一把尺子；
    /// build 串还会进 URL 与安装器命令行，因此额外拒绝空白。
    #[must_use]
    pub(crate) fn is_valid(&self) -> bool {
        crate::shared::is_safe_path_segment(self.full)
    }

    /// Maven 相对路径：`net/minecraftforge/forge/{full}`
    #[must_use]
    pub(crate) fn maven_dir(&self) -> String {
        format!("net/minecraftforge/forge/{}", self.full)
    }

    /// installer JAR 文件名：`forge-{full}-installer.jar`
    #[must_use]
    pub(crate) fn installer_file(&self) -> String {
        format!("forge-{}-installer.jar", self.full)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn promos(pairs: &[(&str, &str)]) -> Promotions {
        Promotions {
            promos: pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
        }
    }

    /// 上游给的是**短版本**，这里必须原样返回，不能拼成自造的完整串
    #[test]
    fn promotions_prefers_recommended_over_latest() {
        let p = promos(&[
            ("1.21.1-latest", "52.1.20"),
            ("1.21.1-recommended", "52.0.1"),
        ]);
        assert_eq!(p.preferred("1.21.1"), Some("52.0.1"));
    }

    #[test]
    fn promotions_falls_back_to_latest() {
        let p = promos(&[("1.21.1-latest", "52.1.20")]);
        assert_eq!(p.preferred("1.21.1"), Some("52.1.20"));
    }

    #[test]
    fn promotions_missing_returns_none() {
        let p = promos(&[]);
        assert_eq!(p.preferred("1.21.1"), None);
    }

    /// 真实 build 串形态千差万别，全部来自上游，都必须通过
    ///
    /// 回归：早期实现要求「恰好两段 `{mc}-{forge}`」，把下面这些全都判成非法，
    /// 而它们正是 `1.7.2` / `1.7.10` / `1.8.9` / `1.9` / `1.9.4` / `1.10` 的
    /// 唯一 build。
    #[test]
    fn build_validity_accepts_every_real_upstream_shape() {
        for good in [
            "1.21.1-52.0.1",
            "1.16.5-36.2.39",
            "1.12.2-14.23.5.2864",
            "1.7.2-10.12.2.1161-mc172",
            "1.7.10_pre4-10.12.2.1149-prerelease",
            "1.7.10-10.13.4.1614-1.7.10",
            "1.8.9-11.15.1.2318-1.8.9",
            "1.9-12.16.1.1938-1.9.0",
            "1.9.4-12.17.0.2317-1.9.4",
            "1.10-12.18.0.2000-1.10.0",
            "1.6.4-9.11.1.965",
        ] {
            assert!(ForgeBuild { full: good }.is_valid(), "应接受 {good}");
        }
    }

    /// build 串会被拼进 URL 与文件名：任何能跳出单一路径段的形态一律非法
    #[test]
    fn build_validity_rejects_path_injection() {
        for bad in [
            "",
            "1.21.1-../../evil",
            "1.21.1-52.0.1/../..",
            "../1.21.1-52.0.1",
            "1.21.1-52 0.1",
            "1.21.1-52.0.1\t",
            "1.21.1-52\\0.1",
            "1.21.1:52.0.1",
            "1.21.1-52.0.1/",
            ".",
            "..",
        ] {
            assert!(!ForgeBuild { full: bad }.is_valid(), "应拒绝 {bad:?}");
        }
    }

    #[test]
    fn build_maven_paths_are_consistent() {
        let b = ForgeBuild {
            full: "1.21.1-52.0.1",
        };
        assert_eq!(b.maven_dir(), "net/minecraftforge/forge/1.21.1-52.0.1");
        assert_eq!(b.installer_file(), "forge-1.21.1-52.0.1-installer.jar");
    }

    #[test]
    fn maven_metadata_deserializes_mc_keyed_map() {
        let raw = r#"{"1.21.1":["1.21.1-52.0.0","1.21.1-52.1.20"],"1.20.1":["1.20.1-47.0.0"]}"#;
        let meta: MavenMetadata = serde_json::from_str(raw).expect("parse");
        assert_eq!(meta.len(), 2);
        assert_eq!(
            meta.get("1.21.1").map(Vec::as_slice),
            Some(["1.21.1-52.0.0".to_owned(), "1.21.1-52.1.20".to_owned()].as_slice())
        );
    }

    #[test]
    fn promotions_deserialize_ignores_extra_keys() {
        let raw = r#"{"homepage":"x","promos":{"1.21.1-latest":"52.1.20"}}"#;
        let p: Promotions = serde_json::from_str(raw).expect("parse");
        assert_eq!(p.promos.len(), 1);
        assert_eq!(p.preferred("1.21.1"), Some("52.1.20"));
    }

    #[test]
    fn empty_promos_is_accepted() {
        let p: Promotions = serde_json::from_str("{}").expect("parse");
        assert!(p.promos.is_empty());
    }

    #[test]
    fn btreemap_keeps_versions_sorted() {
        let meta: MavenMetadata =
            serde_json::from_str(r#"{"1.20.1":[],"1.21.1":[],"1.19.2":[]}"#).expect("parse");
        let keys: Vec<_> = meta.keys().map(String::as_str).collect();
        assert_eq!(keys, ["1.19.2", "1.20.1", "1.21.1"]);
        let _: BTreeMap<String, String> = BTreeMap::new();
    }
}
