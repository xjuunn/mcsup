//! 整合包归档格式分派
//!
//! 整合包有两种归档格式，按根目录的清单文件区分：
//!
//! - `.mrpack`：根目录有 `modrinth.index.json`
//! - `CurseForge` 整合包：根目录有 `manifest.json`
//!
//! 两者都是 zip，清单解析与 overrides 解压各自有实现（[`MrpackExtractor`] /
//! [`CurseForgeExtractor`]）。本模块只做一次格式探测，再委托给对应实现，让
//! `ModpackService` 仍然只持有一个 `port::ModpackExtractor`，不必按来源名挑
//! 解析器。
//!
//! 探测与解析各打开一次 zip：多读一次中央目录是毫秒级，换来「格式判定只有
//! 一处」比把探测结果透传到两个方法更不容易分叉。

use crate::curseforge::CurseForgeExtractor;
use crate::modrinth::MrpackExtractor;
use domain::server::modpack::ModpackIndex;
use port::modpack::{ModpackExtractError, ModpackExtractor};
use std::path::Path;

/// `.mrpack` 的清单文件名
const MRPACK_INDEX: &str = "modrinth.index.json";
/// `CurseForge` 整合包的清单文件名
const CF_MANIFEST: &str = "manifest.json";

/// 按归档内容选择解析器
#[derive(Debug, Default)]
pub struct ArchiveExtractor {
    mrpack: MrpackExtractor,
    curseforge: CurseForgeExtractor,
}

impl ArchiveExtractor {
    /// 新建
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl ModpackExtractor for ArchiveExtractor {
    fn read_index(&self, archive: &Path) -> Result<ModpackIndex, ModpackExtractError> {
        match format_of(archive)? {
            Format::Mrpack => self.mrpack.read_index(archive),
            Format::CurseForge => self.curseforge.read_index(archive),
        }
    }

    fn extract_overrides(&self, archive: &Path, dest: &Path) -> Result<(), ModpackExtractError> {
        match format_of(archive)? {
            Format::Mrpack => self.mrpack.extract_overrides(archive, dest),
            Format::CurseForge => self.curseforge.extract_overrides(archive, dest),
        }
    }
}

/// 归档格式
enum Format {
    /// Modrinth `.mrpack`
    Mrpack,
    /// `CurseForge` 整合包
    CurseForge,
}

/// 按根目录清单文件判断格式
fn format_of(archive: &Path) -> Result<Format, ModpackExtractError> {
    let mut zip = crate::archive::open_archive(archive)?;
    if zip.by_name(MRPACK_INDEX).is_ok() {
        return Ok(Format::Mrpack);
    }
    if zip.by_name(CF_MANIFEST).is_ok() {
        return Ok(Format::CurseForge);
    }
    Err(ModpackExtractError::Extract(format!(
        "modpack archive has neither {MRPACK_INDEX} nor {CF_MANIFEST}"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn archive_with(entries: &[(&str, &[u8])]) -> tempfile::NamedTempFile {
        let mut file = tempfile::NamedTempFile::new().expect("temp file");
        let mut zip = zip::ZipWriter::new(file.reopen().expect("reopen"));
        let options = zip::write::SimpleFileOptions::default();
        for (name, body) in entries {
            zip.start_file(*name, options).expect("entry");
            zip.write_all(body).expect("write");
        }
        zip.finish().expect("finish");
        file.flush().expect("flush");
        file
    }

    #[test]
    fn detects_mrpack() {
        let file = archive_with(&[(MRPACK_INDEX, b"{}")]);
        assert!(matches!(
            format_of(file.path()).expect("format"),
            Format::Mrpack
        ));
    }

    #[test]
    fn detects_curseforge() {
        let file = archive_with(&[(CF_MANIFEST, b"{}")]);
        assert!(matches!(
            format_of(file.path()).expect("format"),
            Format::CurseForge
        ));
    }

    #[test]
    fn rejects_unknown_archive() {
        let file = archive_with(&[("readme.txt", b"hello")]);
        assert!(format_of(file.path()).is_err());
    }
}
