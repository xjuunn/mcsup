//! 发布元数据端口：自更新查询最新 Release
//!
//! `mcsup update` 需要「最新版本号 + 本平台二进制下载地址 + 校验和」。查询来自
//! 哪个托管方、响应长什么样，属于实现层（provider）；service 只依赖这里的端口。

use crate::SourceError;
use url::Url;

/// Release 里的一个下载资产
#[derive(Debug, Clone)]
pub struct ReleaseAsset {
    /// 资产文件名（如 `mcsup_0.2.0_linux_amd64`）
    pub name: String,
    /// 下载地址
    pub url: Url,
    /// SHA-256 十六进制；来自同发布的 `SHA256SUMS`，缺失时为 `None`
    pub sha256: Option<String>,
    /// 资产字节数，用于进度显示
    pub size: Option<u64>,
}

/// 最新发布
#[derive(Debug, Clone)]
pub struct ReleaseManifest {
    /// Release 的 tag（如 `v0.2.0`）
    pub tag: String,
    /// 该 Release 的全部资产
    pub assets: Vec<ReleaseAsset>,
}

impl ReleaseManifest {
    /// 按文件名取资产
    #[must_use]
    pub fn asset(&self, name: &str) -> Option<&ReleaseAsset> {
        self.assets.iter().find(|asset| asset.name == name)
    }
}

/// 查询最新发布
#[async_trait::async_trait]
pub trait ReleaseSource: Send + Sync {
    /// 取最新发布
    ///
    /// # Errors
    ///
    /// 网络失败、限流、响应无法解析或仓库没有发布时返回 [`SourceError`]
    async fn latest(&self) -> Result<ReleaseManifest, SourceError>;
}
