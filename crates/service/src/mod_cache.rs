//! Mod 检测结果缓存：按目录保存文件指纹与读取结论
//!
//! `mods/` 目录仍然是唯一权威。本缓存只保存**派生数据**，用于避免每次列
//! 表 / 启动预检 / 安装复核都重新读取全部 jar：
//!
//! - 以目录为作用域，按相对文件名记录文件指纹（大小 + 修改时间）
//! - 指纹未变的文件复用 [`ModCapability`]、上游识别身份与主页
//! - 指纹变化 / 新增的文件才重新读取；已删除的文件在下次扫描时自动剔除
//! - 缓存缺失、损坏、版本不符或文件指纹不可得时回退全量检查
//!
//! 缓存落在 `{data_dir}/cache/mod-inspect/`，可随时删除；它不参与「某个
//! 文件是否可安装」的判定，判定始终基于读取到的能力重新计算。

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use domain::mod_::ModCapability;
use domain::server::content::ContentIdentity;
use sha1::{Digest, Sha1};
use tracing::warn;

/// 缓存文件格式版本；结构或判定字段变化时递增，旧缓存自动失效
const CACHE_VERSION: u32 = 1;

/// 文件内容是否变化的轻量指纹
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct FileFingerprint {
    /// 文件字节数
    pub(crate) size: u64,
    /// 修改时间（Unix 纳秒；取不到时视为无法判断变化）
    pub(crate) modified_ns: u64,
}

impl FileFingerprint {
    /// 读取文件元数据生成指纹；元数据或修改时间不可得时返回 `None`
    pub(crate) fn of(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        let modified = meta.modified().ok()?;
        let nanos = modified
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_nanos();
        let modified_ns = u64::try_from(nanos).ok()?;
        Some(Self {
            size: meta.len(),
            modified_ns,
        })
    }
}

/// 单个 mod 文件的缓存条目
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct CachedModFile {
    /// 生成该条目时的文件指纹
    pub(crate) fingerprint: FileFingerprint,
    /// 本地读取的原始能力（与目标服务端无关，目标变化时重新判定即可）
    pub(crate) capability: ModCapability,
    /// 上游按哈希识别出的身份；`None` 表示未识别或未查询
    #[serde(default)]
    pub(crate) identity: Option<ContentIdentity>,
    /// 已解析出的项目主页（含上游检索结果；`None` 表示确实没有）
    #[serde(default)]
    pub(crate) homepage: Option<String>,
    /// 是否已完成一次上游识别 / 主页解析（含「查不到」的否定结果）
    #[serde(default)]
    pub(crate) upstream_checked: bool,
    /// 上次上游查询使用的来源名（`None` = 默认来源）
    #[serde(default)]
    pub(crate) upstream_source: Option<String>,
}

impl CachedModFile {
    /// 新建条目：新读到的文件不继承旧身份，等下次上游解析再补
    pub(crate) fn new(fingerprint: FileFingerprint, capability: ModCapability) -> Self {
        Self {
            fingerprint,
            capability,
            identity: None,
            homepage: None,
            upstream_checked: false,
            upstream_source: None,
        }
    }
}

/// 一个目录的缓存内容
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct ModDirCache {
    /// 缓存格式版本
    version: u32,
    /// 作用域目录（防止哈希碰撞或目录移动后误用）
    dir: String,
    /// 相对文件名 → 文件条目
    #[serde(default)]
    pub(crate) entries: BTreeMap<String, CachedModFile>,
}

impl ModDirCache {
    fn empty(dir: &Path) -> Self {
        Self {
            version: CACHE_VERSION,
            dir: dir.to_string_lossy().into_owned(),
            entries: BTreeMap::new(),
        }
    }

    /// 查找与当前文件指纹匹配的条目
    pub(crate) fn lookup(&self, dir: &Path, path: &Path) -> Option<&CachedModFile> {
        let key = relative_key(dir, path)?;
        let entry = self.entries.get(&key)?;
        (FileFingerprint::of(path)? == entry.fingerprint).then_some(entry)
    }

    /// 按目录与路径取得可写条目
    pub(crate) fn entry_mut(&mut self, dir: &Path, path: &Path) -> Option<&mut CachedModFile> {
        let key = relative_key(dir, path)?;
        self.entries.get_mut(&key)
    }
}

/// 文件在缓存作用域内的键（相对路径，统一使用 `/`）
pub(crate) fn relative_key(dir: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(dir).ok()?;
    if rel.as_os_str().is_empty() {
        return None;
    }
    Some(rel.to_string_lossy().replace('\\', "/"))
}

/// Mod 检测缓存：进程内共享 + 落盘到 `{root}/<目录哈希>.json`
#[derive(Debug)]
pub struct ModInspectionCache {
    root: Option<PathBuf>,
    dirs: Mutex<HashMap<PathBuf, ModDirCache>>,
}

impl ModInspectionCache {
    /// 以指定缓存目录创建（目录惰性创建，可随时整体删除）
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: Some(root.into()),
            dirs: Mutex::new(HashMap::new()),
        }
    }

    /// 读取目录缓存；返回 `(缓存, 是否有效命中)`
    pub(crate) fn load_dir(&self, dir: &Path) -> (ModDirCache, bool) {
        let key = dir.to_path_buf();
        {
            let dirs = self.dirs.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(cache) = dirs.get(&key) {
                return (cache.clone(), true);
            }
        }
        let Some(root) = &self.root else {
            return (ModDirCache::empty(dir), false);
        };
        let path = cache_path(root, dir);
        let dir_text = dir.to_string_lossy();
        let (cache, valid) = match crate::fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<ModDirCache>(&text) {
                Ok(cache) if cache.version == CACHE_VERSION && cache.dir == dir_text.as_ref() => {
                    (cache, true)
                }
                Ok(cache) => {
                    warn!(
                        path = %path.display(),
                        version = cache.version,
                        "ignoring incompatible mod inspection cache"
                    );
                    (ModDirCache::empty(dir), false)
                }
                Err(err) => {
                    warn!(path = %path.display(), error = %err, "ignoring corrupt mod inspection cache");
                    (ModDirCache::empty(dir), false)
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                (ModDirCache::empty(dir), false)
            }
            Err(err) => {
                warn!(path = %path.display(), error = %err, "cannot read mod inspection cache");
                (ModDirCache::empty(dir), false)
            }
        };
        if valid {
            let mut dirs = self.dirs.lock().unwrap_or_else(PoisonError::into_inner);
            dirs.insert(key, cache.clone());
        }
        (cache, valid)
    }

    /// 保存目录缓存（内存 + 原子落盘；写失败只告警，不影响主流程）
    pub(crate) fn save_dir(&self, dir: &Path, cache: &ModDirCache) {
        let key = dir.to_path_buf();
        {
            let mut dirs = self.dirs.lock().unwrap_or_else(PoisonError::into_inner);
            dirs.insert(key, cache.clone());
        }
        let Some(root) = &self.root else {
            return;
        };
        if let Err(err) = crate::fs::create_dir_all(root) {
            warn!(path = %root.display(), error = %err, "cannot create mod inspection cache directory");
            return;
        }
        let path = cache_path(root, dir);
        let text = match serde_json::to_string_pretty(cache) {
            Ok(text) => text,
            Err(err) => {
                warn!(path = %path.display(), error = %err, "cannot serialize mod inspection cache");
                return;
            }
        };
        if let Err(err) = crate::atomic::write_atomic(&path, &text) {
            warn!(path = %path.display(), error = %err, "cannot write mod inspection cache");
        }
    }

    /// 安装完成后把新文件的能力直接写入缓存，下一次列表无需再读该 jar
    pub(crate) fn record_capability(&self, dir: &Path, path: &Path, mut capability: ModCapability) {
        let Some(fingerprint) = FileFingerprint::of(path) else {
            return;
        };
        let Some(key) = relative_key(dir, path) else {
            return;
        };
        capability.path = path.display().to_string();
        let (mut cache, _) = self.load_dir(dir);
        cache
            .entries
            .insert(key, CachedModFile::new(fingerprint, capability));
        self.save_dir(dir, &cache);
    }
}

/// 目录缓存文件路径：目录路径的 SHA1 作为文件名，目录本身记在文件内校验
fn cache_path(root: &Path, dir: &Path) -> PathBuf {
    let mut hasher = Sha1::new();
    hasher.update(dir.to_string_lossy().as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(40);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    root.join(format!("{hex}.json"))
}
