//! 自更新编排：查最新 → 比版本 → 下载 → 校验 → 原地替换
//!
//! 判定（是否有新版本、平台对应哪个资产）与落盘顺序都在这里；查询与下载分别
//! 经 [`port::ReleaseSource`] / [`port::ArtifactDownloader`] 交给实现层，
//! service 不依赖任何具体 provider。

use domain::selfupdate;
use domain::server::artifact::{Checksum, ChecksumAlgorithm};
use port::{
    ArtifactDownloader, CancellationToken, DownloadRequest, ProgressSink, ReleaseAsset,
    ReleaseSource,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use thiserror::Error;

/// 一次检查/执行更新的结果
#[derive(Debug, Clone)]
pub enum UpdateOutcome {
    /// 已是最新
    UpToDate {
        /// 当前版本
        current: String,
    },
    /// 有新版本（`--check` 或仅查询时）
    Available {
        /// 当前版本
        current: String,
        /// 最新版本（已去掉 `v` 前缀）
        latest: String,
        /// 本平台资产名
        asset: String,
        /// 下载地址
        url: String,
    },
    /// 已替换为新版本
    Updated {
        /// 升级前版本
        from: String,
        /// 升级后版本
        to: String,
        /// 被替换的可执行文件
        path: PathBuf,
    },
}

/// 自更新失败
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum SelfUpdateError {
    /// 查询发布信息失败
    #[error(transparent)]
    Source(#[from] port::SourceError),
    /// 下载或校验失败
    #[error(transparent)]
    Download(#[from] port::DownloadError),
    /// 最新 Release 里没有本平台的二进制
    #[error("this platform has no published binary: {0}")]
    NoAsset(String),
    /// 发布缺少该资产的 SHA-256
    #[error("release asset {0} is missing a SHA256 checksum")]
    MissingChecksum(String),
    /// 运行在未发布二进制的平台
    #[error("unsupported platform {os}/{arch}")]
    UnsupportedPlatform {
        /// 操作系统
        os: &'static str,
        /// 架构
        arch: &'static str,
    },
    /// 取不到运行中的可执行文件路径
    #[error("cannot locate the running executable: {0}")]
    CurrentExe(#[source] std::io::Error),
    /// 目标目录不可写（例如系统包安装到 root 拥有的目录）
    #[error("permission denied writing {path}: {source}; try `sudo mcsup update` or reinstall")]
    Permission {
        /// 目标路径
        path: PathBuf,
        /// 底层错误
        #[source]
        source: std::io::Error,
    },
    /// 替换可执行文件失败
    #[error("failed to replace {path}: {source}")]
    Replace {
        /// 目标路径
        path: PathBuf,
        /// 底层错误
        #[source]
        source: std::io::Error,
    },
    /// 其它 IO 失败（读取属性、设置权限）
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// 自更新服务
pub struct SelfUpdateService {
    source: Arc<dyn ReleaseSource>,
    downloader: Arc<dyn ArtifactDownloader>,
    current_version: String,
    exe: PathBuf,
}

impl std::fmt::Debug for SelfUpdateService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SelfUpdateService")
            .field("current_version", &self.current_version)
            .field("exe", &self.exe)
            .finish_non_exhaustive()
    }
}

impl SelfUpdateService {
    /// 用编译版本与运行中的可执行文件构造
    ///
    /// # Errors
    ///
    /// 取不到 `current_exe()` 时返回 [`SelfUpdateError::CurrentExe`]
    pub fn new(
        source: Arc<dyn ReleaseSource>,
        downloader: Arc<dyn ArtifactDownloader>,
    ) -> Result<Self, SelfUpdateError> {
        let exe = std::env::current_exe().map_err(SelfUpdateError::CurrentExe)?;
        Ok(Self {
            source,
            downloader,
            current_version: env!("CARGO_PKG_VERSION").to_owned(),
            exe,
        })
    }

    /// 当前版本
    #[must_use]
    pub fn current_version(&self) -> &str {
        &self.current_version
    }

    /// 检查或执行更新
    ///
    /// `check` 为真时只报告是否有新版本，不下载、不替换。
    ///
    /// # Errors
    ///
    /// 查询、下载、校验或替换失败时返回 [`SelfUpdateError`]
    pub async fn run(
        &self,
        check: bool,
        progress: Option<&dyn ProgressSink>,
    ) -> Result<UpdateOutcome, SelfUpdateError> {
        let manifest = self.source.latest().await?;
        if !selfupdate::is_newer(&manifest.tag, &self.current_version) {
            return Ok(UpdateOutcome::UpToDate {
                current: self.current_version.clone(),
            });
        }
        let latest = manifest.tag.trim_start_matches(['v', 'V']).to_owned();
        let name = asset_name(&latest)?;
        let asset = manifest
            .asset(&name)
            .ok_or_else(|| SelfUpdateError::NoAsset(name.clone()))?
            .clone();
        if check {
            return Ok(UpdateOutcome::Available {
                current: self.current_version.clone(),
                latest,
                asset: asset.name,
                url: asset.url.to_string(),
            });
        }
        let sha256 = asset
            .sha256
            .clone()
            .ok_or_else(|| SelfUpdateError::MissingChecksum(asset.name.clone()))?;
        self.download_and_replace(&asset, &sha256, progress).await?;
        Ok(UpdateOutcome::Updated {
            from: self.current_version.clone(),
            to: latest,
            path: self.exe.clone(),
        })
    }

    async fn download_and_replace(
        &self,
        asset: &ReleaseAsset,
        sha256: &str,
        progress: Option<&dyn ProgressSink>,
    ) -> Result<(), SelfUpdateError> {
        let parent = self
            .exe
            .parent()
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        let staged = parent.join(format!(".mcsup-update-{}", std::process::id()));
        let request = DownloadRequest {
            location: asset.url.clone(),
            destination: staged,
            expected: Some(Checksum::new(ChecksumAlgorithm::Sha256, sha256)),
            expected_size: asset.size,
            mirrors: Vec::new(),
        };
        let cancel = CancellationToken::new();
        let downloaded = self
            .downloader
            .download(&request, progress, &cancel)
            .await?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&downloaded.path)?.permissions();
            perms.set_mode(perms.mode() | 0o755);
            std::fs::set_permissions(&downloaded.path, perms)?;
        }

        self.replace(&downloaded.path)
    }

    fn replace(&self, staged: &Path) -> Result<(), SelfUpdateError> {
        // 清理上一次 Windows 更新遗留的 `.old`（运行中的旧文件删不掉，留到下次）
        let stale = old_path(&self.exe);
        let _ = std::fs::remove_file(&stale);

        #[cfg(windows)]
        {
            std::fs::rename(&self.exe, &stale).map_err(|err| classify(&self.exe, err))?;
            std::fs::rename(staged, &self.exe).map_err(|err| SelfUpdateError::Replace {
                path: self.exe.clone(),
                source: err,
            })?;
        }
        #[cfg(not(windows))]
        {
            std::fs::rename(staged, &self.exe).map_err(|err| classify(&self.exe, err))?;
        }
        Ok(())
    }
}

fn classify(path: &Path, source: std::io::Error) -> SelfUpdateError {
    if source.kind() == std::io::ErrorKind::PermissionDenied {
        SelfUpdateError::Permission {
            path: path.to_path_buf(),
            source,
        }
    } else {
        SelfUpdateError::Replace {
            path: path.to_path_buf(),
            source,
        }
    }
}

fn old_path(exe: &Path) -> PathBuf {
    let mut name = exe
        .file_name()
        .map_or_else(std::ffi::OsString::new, std::ffi::OsString::from);
    name.push(".old");
    exe.with_file_name(name)
}

fn asset_name(version: &str) -> Result<String, SelfUpdateError> {
    let os = match std::env::consts::OS {
        "linux" => "linux",
        "macos" => "macos",
        "windows" => "windows",
        other => {
            return Err(SelfUpdateError::UnsupportedPlatform {
                os: other,
                arch: std::env::consts::ARCH,
            });
        }
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => {
            return Err(SelfUpdateError::UnsupportedPlatform { os, arch: other });
        }
    };
    Ok(format!("mcsup_{version}_{os}_{arch}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_name_matches_release_layout() {
        // 当前测试机也是发布矩阵里的平台之一
        if let Ok(name) = asset_name("0.2.0") {
            assert!(name.starts_with("mcsup_0.2.0_"));
        }
    }

    #[test]
    fn old_path_appends_suffix() {
        let path = old_path(Path::new("/usr/local/bin/mcsup"));
        assert_eq!(path, PathBuf::from("/usr/local/bin/mcsup.old"));
    }
}
