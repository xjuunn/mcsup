//! 对真实形态 jar 的端到端检测
//!
//! fixture 里的 jar 都是手工构造的最小归档，形态取自实测的真实 mod
//! （例如 `broken_json.jar` 复刻 Debugify 在 description 里写裸换行的
//! 真实缺陷）。判定规则的正确性由 `modkit` 单元测试保证，这里验证
//! 「从字节到结论」这条链路。

// 测试用 expect 是刻意的：失败即说明 fixture 或读取链路坏了
#![allow(clippy::expect_used)]

use domain::mod_::{Confidence, ModLoader, Risk, SideSupport};
use modkit::ZipModInspector;
use port::mod_::ModInspector;
use std::path::PathBuf;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn inspect(name: &str) -> domain::mod_::ModCapability {
    ZipModInspector::new()
        .inspect(&fixture(name))
        .expect("fixture 应当可读")
}

#[test]
fn explicit_client_environment_is_review_for_server() {
    let cap = inspect("client_explicit.jar");
    assert_eq!(cap.id.as_deref(), Some("optifine_like"));
    assert_eq!(cap.loaders, vec![ModLoader::Fabric]);
    assert_eq!(cap.side.server, SideSupport::Unsupported);
    assert_eq!(cap.side.confidence, Confidence::Certain);
    // 加载器在专用服务端会整个跳过它，不可能让启动失败 → 待确认，不判死
    assert!(cap.loader_skips_on_server);
    assert_eq!(cap.risk(), Risk::Review);
}

#[test]
fn explicit_server_environment_is_ok() {
    let cap = inspect("server_explicit.jar");
    assert_eq!(cap.side.server, SideSupport::Required);
    assert_eq!(cap.risk(), Risk::Ok);
    // >=1.21 <1.22
    assert!(cap.mc_versions.contains("1.21.1"));
    assert!(!cap.mc_versions.contains("1.22"));
}

#[test]
fn both_environment_records_dependencies() {
    let cap = inspect("both.jar");
    assert_eq!(cap.side.server, SideSupport::Unknown);
    // 判不出服务端归属 → review，不是 ok
    assert_eq!(cap.risk(), Risk::Review);
    // 依赖要读全，cobblemon 是必需且非内置（该 fixture 是 Fabric 形态）
    let missing = cap.missing_mandatory_deps(&[], Some(ModLoader::Fabric));
    assert_eq!(missing, vec!["cobblemon"]);
    assert!(cap.java_required.is_none());
}

#[test]
fn broken_json_still_yields_metadata() {
    // Debugify 的真实形态：description 里有裸换行
    let cap = inspect("broken_json.jar");
    assert_eq!(cap.id.as_deref(), Some("debugify"));
    assert!(cap.mc_versions.contains("1.21.1"));
}

/// Forge 的 `[[mods]] side` 只作证据，不下「不可用于服务端」的结论
///
/// 该字段在 Forge 的 `ModInfo` 里没有对应常量，加载器既不据它筛选也不据它
/// 校验依赖（真正被读的是 `[[dependencies.x]] side`）。实测
/// `CreativeCore_FORGE_v2.9.4_mc1.19.2.jar` 写着 `side="CLIENT"` 却在
/// dedicated server 上正常装载。因此结论停在「客户端必需 + 服务端未知」，
/// 风险是 `Review`（交给人工确认），不是 `Blocking`。
#[test]
fn forge_client_side_is_recorded_but_not_blocking() {
    // Forge 的 `[[mods]] side="CLIENT"` 装载器并不读，实测有大量服务端可用
    // 的 mod 这么写。只当证据留着，不据此判死。
    let cap = inspect("forge_client.jar");
    assert_eq!(cap.id.as_deref(), Some("sodiumlike"));
    assert_eq!(cap.loaders, vec![ModLoader::Forge]);
    assert_eq!(cap.side.client, SideSupport::Required);
    assert_eq!(cap.side.server, SideSupport::Unknown);
    assert_eq!(cap.risk(), Risk::Review);
    assert!(
        cap.side
            .evidence
            .iter()
            .any(|e| e.detail.contains("装载器不读该字段")),
        "应当留下「加载器不读该字段」的证据：{:?}",
        cap.side.evidence
    );
}

#[test]
fn bukkit_plugin_is_server_only() {
    let cap = inspect("bukkit_plugin.jar");
    assert_eq!(cap.loaders, vec![ModLoader::Bukkit]);
    assert_eq!(cap.side.server, SideSupport::Required);
    assert_eq!(cap.side.client, SideSupport::Unsupported);
    assert_eq!(cap.risk(), Risk::Ok);
}

/// `api-version` 是插件唯一的版本线索，必须当成 MC 下界
///
/// 不当成区间的话，插件在「能否装到这台服务端」里永远只能给出「判不出」，
/// 而 `api-version: 1.21` 明明已经说明了它跑在 1.21 及以上。
#[test]
fn bukkit_api_version_becomes_mc_lower_bound() {
    let cap = inspect("bukkit_plugin.jar");
    assert_eq!(cap.mc_versions.min.as_deref(), Some("1.21"));
    assert_eq!(cap.mc_versions.max, None);
    assert!(cap.mc_versions.contains("1.21.1"));
    assert!(!cap.mc_versions.contains("1.20.6"));
}

#[test]
fn resource_pack_is_recognized_as_such() {
    let cap = inspect("resource_pack.jar");
    assert_eq!(cap.loaders, vec![ModLoader::ResourcePack]);
}

#[test]
fn unknown_archive_is_review_not_ok() {
    let cap = inspect("unknown.jar");
    assert!(cap.loaders.is_empty());
    assert_eq!(cap.risk(), Risk::Review);
}

#[test]
fn java_version_comes_from_bytecode() {
    // fixture 里 class 头写的是 0x41 = 65（class major），换算成 Java 21
    let cap = inspect("client_explicit.jar");
    assert_eq!(cap.java_compiled, Some(21));
    // 元数据声明 >=21 也读到了
    assert_eq!(cap.java_required, Some(21));
}

#[test]
fn non_zip_file_is_rejected() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("not-a-jar.jar");
    std::fs::write(&path, b"this is not a zip").expect("write");
    let err = ZipModInspector::new()
        .inspect(&path)
        .expect_err("must fail");
    assert!(matches!(
        err,
        port::mod_::ModInspectError::NotAnArchive { .. }
    ));
}

#[test]
fn mods_toml_header_comment_still_yields_modid() {
    // ForgeMDK 模板把块头和 modId 都写成带尾注释的形态
    // （`[[mods]] #mandatory`）。块头用全等判断会整块跳过，modid 读不出来，
    // 依赖它的 mod 全被误报缺依赖。
    let cap = inspect("forge_mods_toml_comment.jar");
    assert_eq!(cap.id.as_deref(), Some("jeilike"));
    assert_eq!(cap.loaders, vec![ModLoader::Forge]);
    assert!(cap.provided_ids().iter().any(|id| id == "jeilike"));
    // version 写的是 `${file.jarVersion}`，由 MANIFEST 的
    // Implementation-Version 替换，不能把占位符原样展示给用户
    assert_eq!(cap.version.as_deref(), Some("15.20.0.127"));
}

#[test]
fn forge_jarjar_nested_jar_counts_as_provided() {
    // Forge 的 JarJar 放 META-INF/jarjar/，与 Fabric 的 META-INF/jars/ 不同。
    // 只认后者会把已满足的依赖误报成缺失（实测 PuzzlesLib 把
    // puzzlesaccessapi 打在 META-INF/jarjar/ 内）。
    let cap = inspect("forge_jarjar.jar");
    assert_eq!(cap.id.as_deref(), Some("puzzleslib"));
    assert_eq!(cap.nested_jars, 1);
    assert!(
        cap.provided_ids().iter().any(|id| id == "puzzlesaccessapi"),
        "JarJar 内层 modid 应当算本 jar 提供，实际为 {:?}",
        cap.provided_ids()
    );
    // 依赖本身还在（供上层校验），但提供方已在自己身上找到
    assert!(cap.depends.iter().any(|d| d.id == "puzzlesaccessapi"));
}

/// 类名清单用于崩溃归因：必须是内部名且不带 `.class` 后缀
#[test]
fn class_names_lists_internal_names() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("plain.jar");
    write_jar(
        &path,
        &["a/b/Outer.class", "a/b/Outer$Inner.class", "readme.txt"],
    );

    let names = ZipModInspector::new()
        .class_names(&path)
        .expect("readable")
        .expect("本实现支持按类名检索");
    assert_eq!(names, vec!["a/b/Outer", "a/b/Outer$Inner"]);
}

/// 壳 jar 的内层实现也要收：崩溃帧落在 `META-INF/jars/` 里的实现上时，
/// 归因仍要指回外层文件（移除外层，内层随之消失）
#[test]
fn class_names_includes_nested_jars() {
    let dir = tempfile::tempdir().expect("tempdir");
    let inner = dir.path().join("inner.jar");
    write_jar(&inner, &["com/inner/Impl.class"]);

    let outer = dir.path().join("shell.jar");
    let file = std::fs::File::create(&outer).expect("create");
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default();
    zip.start_file("com/shell/Shell.class", options)
        .expect("start");
    std::io::Write::write_all(&mut zip, &[0u8]).expect("write");
    zip.start_file("META-INF/jars/inner.jar", options)
        .expect("start");
    let inner_bytes = std::fs::read(&inner).expect("read inner");
    std::io::Write::write_all(&mut zip, &inner_bytes).expect("write");
    zip.finish().expect("finish");

    let names = ZipModInspector::new()
        .class_names(&outer)
        .expect("readable")
        .expect("supports class listing");
    assert!(names.contains(&"com/shell/Shell".to_owned()), "{names:?}");
    assert!(names.contains(&"com/inner/Impl".to_owned()), "{names:?}");
}

/// 构造最小 jar：每个条目一个字面量字节，只为验证「读出名字」这条链路
fn write_jar(path: &std::path::Path, entries: &[&str]) {
    let file = std::fs::File::create(path).expect("create");
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default();
    for entry in entries {
        zip.start_file(*entry, options).expect("start");
        std::io::Write::write_all(&mut zip, &[0u8]).expect("write");
    }
    zip.finish().expect("finish");
}
