//! `mcsup update` 的 GitHub Release 数据源
//!
//! 只做两件事：查 `releases/latest` 拿 tag 与资产清单，再取同发布的
//! `SHA256SUMS` 把每个资产的 SHA-256 补上。真正的下载与落盘由 service 经
//! [`port::ArtifactDownloader`] 完成，这里不碰文件系统。

use crate::http::{build_client, get_json, get_text};
use port::{ReleaseAsset, ReleaseManifest, ReleaseSource, SourceError};
use reqwest::Client;
use serde::Deserialize;
use std::collections::HashMap;
use url::Url;

/// 官方仓库
const DEFAULT_REPO: &str = "xjuunn/mcsup";
/// GitHub API 根地址
const API_ROOT: &str = "https://api.github.com";
/// 存放全部资产哈希的清单文件名
const SUMS_ASSET: &str = "SHA256SUMS";

/// 以 GitHub Releases 为数据源的发布查询
#[derive(Debug)]
pub struct GithubReleaseSource {
    client: Client,
    repo: String,
}

impl GithubReleaseSource {
    /// 查询官方仓库
    ///
    /// # Errors
    ///
    /// HTTP 客户端初始化失败时返回 [`SourceError::Init`]
    pub fn new() -> Result<Self, SourceError> {
        Self::with_repo(DEFAULT_REPO)
    }

    /// 查询指定 `owner/repo`（测试与自建分发用）
    ///
    /// # Errors
    ///
    /// HTTP 客户端初始化失败时返回 [`SourceError::Init`]
    pub fn with_repo(repo: impl Into<String>) -> Result<Self, SourceError> {
        Ok(Self {
            client: build_client()?,
            repo: repo.into(),
        })
    }
}

#[derive(Debug, Deserialize)]
struct ReleaseJson {
    tag_name: String,
    #[serde(default)]
    assets: Vec<AssetJson>,
}

#[derive(Debug, Deserialize)]
struct AssetJson {
    name: String,
    browser_download_url: String,
    size: u64,
}

#[async_trait::async_trait]
impl ReleaseSource for GithubReleaseSource {
    async fn latest(&self) -> Result<ReleaseManifest, SourceError> {
        let url = format!("{API_ROOT}/repos/{}/releases/latest", self.repo);
        let release: ReleaseJson = get_json(&self.client, &url, None).await?;
        let sums_url = release
            .assets
            .iter()
            .find(|asset| asset.name == SUMS_ASSET)
            .map(|asset| asset.browser_download_url.clone());
        let sums = match sums_url {
            Some(url) => Some(get_text(&self.client, &url, None).await?),
            None => None,
        };
        let checksums = parse_sums(sums.as_deref());
        let assets = release
            .assets
            .into_iter()
            .filter_map(|asset| {
                let url = Url::parse(&asset.browser_download_url).ok()?;
                let sha256 = checksums.get(&asset.name).cloned();
                Some(ReleaseAsset {
                    name: asset.name,
                    url,
                    sha256,
                    size: Some(asset.size),
                })
            })
            .collect();
        Ok(ReleaseManifest {
            tag: release.tag_name,
            assets,
        })
    }
}

/// 解析 `sha256sum` 输出：`<hash>  <name>`，兼容二进制模式的 `*` 前缀
fn parse_sums(text: Option<&str>) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Some(text) = text else {
        return map;
    };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let (Some(hash), Some(name)) = (parts.next(), parts.next()) else {
            continue;
        };
        let name = name.trim_start_matches('*');
        map.insert(name.to_owned(), hash.to_ascii_lowercase());
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sha256sums() {
        let map = parse_sums(Some(
            "ABC  mcsup_0.2.0_linux_amd64\nDEF *mcsup_0.2.0_windows_amd64\n\n",
        ));
        assert_eq!(
            map.get("mcsup_0.2.0_linux_amd64").map(String::as_str),
            Some("abc")
        );
        assert_eq!(
            map.get("mcsup_0.2.0_windows_amd64").map(String::as_str),
            Some("def")
        );
    }

    #[test]
    fn empty_sums() {
        assert!(parse_sums(None).is_empty());
    }
}
