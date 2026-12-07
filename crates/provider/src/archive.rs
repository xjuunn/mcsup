//! 整合包归档的通用解压工具
//!
//! `.mrpack` 与 `CurseForge` 整合包都是 zip，overrides 的解压安全规则必须
//! 只有一份：路径穿越、客户端存档跳过、单文件与总量上限。本模块提供这些
//! 与格式无关的底层操作，各格式模块只负责决定「解哪一段前缀」。
//!
//! 放在 `provider` 的顶层而不是某个格式模块里：两个格式都要用，任一方持有
//! 都会让另一方产生跨格式模块依赖。

use port::modpack::ModpackExtractError;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use zip::ZipArchive;

/// 单个 override 成员的解压上限：256 MiB
///
/// overrides 是配置与少量资源，不是 mod 本体（mod 走清单下载）。声明大小
/// 先校验一次，解压时再按字节截断，防止 zip 声明的 size 与实际流不一致。
pub(crate) const OVERRIDE_FILE_LIMIT: u64 = 256 * 1024 * 1024;

/// 全部 override 成员的解压总量上限：4 GiB
///
/// 曾经是 1 GiB，但真实整合包把客户端存档、资源包一并打进 `overrides/`
/// 时很容易越过——实测一个随包携带的 GTA 5 存档就有 949 MiB，加上 72 MiB
/// 配置后总量约 1025 MiB，直接顶到旧上限，安装中止且只报一句
/// `exceeds the extraction limit`，用户无从判断哪一部分太大。
/// `saves/` 已单独跳过（见 [`is_client_save`]），这条上限继续兜住其余成员
/// 的 zip 炸弹式膨胀；4 GiB 对正经整合包的配置与资源包足够宽裕。
pub(crate) const OVERRIDE_TOTAL_LIMIT: u64 = 4 * 1024 * 1024 * 1024;

/// 成员是否是客户端存档（`saves/` 下）
///
/// 存档是客户端世界的布置结果，不是服务端的部署目标：整份 `saves/` 铺到
/// 服务端既无意义，又常是 overrides 里最大的单项（GTA 5 存档 949 MiB，
/// 占一个整合包 overrides 的 93%）。跳过，不写盘也不计入总量。
pub(crate) fn is_client_save(relative: &str) -> bool {
    relative == "saves" || relative.starts_with("saves/")
}

/// 构造超限错误：按「单文件」还是「总量」给出触发的限制种类与对应上限
fn limit_exceeded(
    relative: &str,
    file_size: u64,
    written: u64,
    allowed: u64,
) -> ModpackExtractError {
    use port::modpack::ExtractLimitKind;
    // `allowed = min(file_limit, remaining)`：只有当剩余额度不小于单文件
    // 上限时，超限才可能是单文件本身太大；否则是总量先到顶。
    let (kind, limit) = if allowed >= OVERRIDE_FILE_LIMIT {
        (ExtractLimitKind::File, OVERRIDE_FILE_LIMIT)
    } else {
        (ExtractLimitKind::Total, OVERRIDE_TOTAL_LIMIT)
    };
    ModpackExtractError::LimitExceeded {
        kind,
        file: relative.to_owned(),
        file_size,
        written,
        limit,
    }
}

/// 打开归档并给出统一的错误文本
pub(crate) fn open_archive(archive: &Path) -> Result<ZipArchive<File>, ModpackExtractError> {
    let file = File::open(archive)
        .map_err(|err| ModpackExtractError::Extract(format!("open archive: {err}")))?;
    ZipArchive::new(file)
        .map_err(|err| ModpackExtractError::Extract(format!("read archive: {err}")))
}

/// 解开一个成员到 `dest`，去掉 `prefix` 这一层
///
/// `skip_existing` 用于「server-overrides 优先」的第二遍：同名文件已由
/// 服务端专属覆盖写好后不再改写。
pub(crate) fn extract_entry(
    zip: &mut ZipArchive<File>,
    index: usize,
    dest: &Path,
    prefix: &str,
    skip_existing: bool,
    written_total: &mut u64,
) -> Result<(), ModpackExtractError> {
    let mut entry = zip
        .by_index(index)
        .map_err(|err| ModpackExtractError::Extract(format!("read archive entry: {err}")))?;
    let name = entry
        .name()
        .map_err(|err| ModpackExtractError::Extract(format!("read archive entry name: {err}")))?
        .into_owned();
    let Some(relative) = name.strip_prefix(prefix) else {
        return Ok(());
    };
    if relative.is_empty() || entry.is_dir() {
        return Ok(());
    }
    // 外部归档的成员名：与清单路径用同一套安全规则
    domain::server::modpack::validate_relative_path(relative)
        .map_err(ModpackExtractError::Index)?;
    // 存档是客户端世界的布置结果，不是服务端的部署目标：跳过，不写盘
    // 也不计入总量（见 [`is_client_save`]）。
    if is_client_save(relative) {
        return Ok(());
    }
    let target = dest.join(relative);
    if skip_existing && target.exists() {
        return Ok(());
    }

    let remaining = OVERRIDE_TOTAL_LIMIT.saturating_sub(*written_total);
    let allowed = OVERRIDE_FILE_LIMIT.min(remaining);
    if allowed == 0 || entry.size() > allowed {
        return Err(limit_exceeded(
            relative,
            entry.size(),
            *written_total,
            allowed,
        ));
    }

    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| ModpackExtractError::Extract(err.to_string()))?;
    }
    let mut out = File::create(&target).map_err(|err| {
        ModpackExtractError::Extract(format!("create {}: {err}", target.display()))
    })?;
    let copied = std::io::copy(&mut (&mut entry).take(allowed + 1), &mut out).map_err(|err| {
        ModpackExtractError::Extract(format!("write {}: {err}", target.display()))
    })?;
    if copied > allowed {
        drop(out);
        let _ = std::fs::remove_file(&target);
        return Err(limit_exceeded(relative, copied, *written_total, allowed));
    }
    *written_total = (*written_total).saturating_add(copied);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use port::modpack::ExtractLimitKind;

    /// 只有 `saves/`（含其下所有层级）算客户端存档，其它目录不受影响
    #[test]
    fn only_saves_subtree_is_treated_as_client_save() {
        assert!(is_client_save("saves"));
        assert!(is_client_save("saves/GTA 5/region/r.4.4.mca"));
        assert!(!is_client_save("config/saves.toml"));
        assert!(!is_client_save("saves_backup/x.mca"));
        assert!(!is_client_save("mods/a.jar"));
    }

    /// 超限分类：剩余额度充足时归单文件，剩余不足时归总量
    #[test]
    fn limit_exceeded_classifies_file_vs_total() {
        // 剩余额度 >= 单文件上限：文件本身超过 256 MiB → File
        let file = limit_exceeded(
            "config/big.bin",
            OVERRIDE_FILE_LIMIT + 1,
            0,
            OVERRIDE_FILE_LIMIT,
        );
        match file {
            ModpackExtractError::LimitExceeded { kind, limit, .. } => {
                assert_eq!(kind, ExtractLimitKind::File);
                assert_eq!(limit, OVERRIDE_FILE_LIMIT);
            }
            other => panic!("expected LimitExceeded, got {other:?}"),
        }

        // 剩余额度小于单文件上限：总量先到顶 → Total
        let remaining = OVERRIDE_FILE_LIMIT / 2;
        let total = limit_exceeded("config/x.yml", 10, 0, remaining);
        match total {
            ModpackExtractError::LimitExceeded { kind, limit, .. } => {
                assert_eq!(kind, ExtractLimitKind::Total);
                assert_eq!(limit, OVERRIDE_TOTAL_LIMIT);
            }
            other => panic!("expected LimitExceeded, got {other:?}"),
        }
    }
}
