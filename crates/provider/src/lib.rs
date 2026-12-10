mod archive;
mod calendar;
pub mod curseforge;
pub mod fabric;
pub mod forge;
pub mod http;
pub mod java;
pub mod leaf;
pub mod mirror;
pub mod modpack;
pub mod modrinth;
pub mod mojang;
pub mod neoforge;
pub mod papermc;
pub mod plugin;
mod plugin_github;
pub mod plugin_net;
pub mod plugin_revoke;
pub mod plugin_revoke_file;
mod private_file;
pub mod purpur;
pub mod quilt;
pub mod selfupdate;
mod shared;
pub mod sponge;
pub mod sys;

use domain::server::version::ServerVariant;
use port::ServerJarSource;
use std::sync::Arc;

/// 在已装配的来源里挑出该变体，并把加载器版本固定下来
///
/// 整合包清单与外部宿主都可能要求固定加载器版本（如
/// `{"forge":"10.13.4.1614"}`）。每个来源把「加载器版本」映射成自己的
/// `Picks::Fixed` 口径各不相同：`Forge` 认短版本或完整 build 串、`Fabric` 认
/// loader 版本、`Quilt` 认 loader 版本号、`NeoForge` 认完整 build。这份映射
/// 属于 provider，调用方只传一个版本串。
///
/// **必须从已装配的来源派生**，不能在这里新造一个：`ServerJarSource::pinned`
/// 沿用原来源的镜像地址与 HTTP 客户端，宿主用 `McsupBuilder::jar_sources`
/// 注入过镜像时，新造来源会悄悄退回官方地址。
///
/// 返回 `None` 表示没有承载该变体的来源，或该变体没有「固定版本」的概念
/// （原版 / Paper …）；调用方应退回按默认口径使用原来源。
pub fn pinned_jar_source(
    sources: &[Arc<dyn ServerJarSource>],
    variant: &ServerVariant,
    loader_version: &str,
) -> Option<Arc<dyn ServerJarSource>> {
    sources
        .iter()
        .find(|source| source.variant() == *variant)
        .and_then(|source| source.pinned(loader_version))
}

#[cfg(test)]
mod pinned_tests {
    use super::*;

    fn sources() -> Vec<Arc<dyn ServerJarSource>> {
        vec![
            Arc::new(forge::ForgeSource::new().expect("forge")),
            Arc::new(fabric::FabricSource::new().expect("fabric")),
            Arc::new(quilt::QuiltSource::new().expect("quilt")),
            Arc::new(neoforge::NeoForgeSource::new().expect("neoforge")),
        ]
    }

    #[test]
    fn pins_loader_variants_from_assembled_sources() {
        let sources = sources();
        for variant in [
            ServerVariant::Forge,
            ServerVariant::Fabric,
            ServerVariant::Quilt,
            ServerVariant::NeoForge,
        ] {
            let source = pinned_jar_source(&sources, &variant, "1.0.0")
                .unwrap_or_else(|| panic!("{variant:?} 应支持固定版本"));
            assert_eq!(source.variant(), variant);
            assert_eq!(source.name(), sources_first_name(&sources, &variant));
        }
    }

    fn sources_first_name(
        sources: &[Arc<dyn ServerJarSource>],
        variant: &ServerVariant,
    ) -> &'static str {
        sources
            .iter()
            .find(|source| source.variant() == *variant)
            .map(|source| source.name())
            .expect("有该变体")
    }

    #[test]
    fn variants_without_loader_versions_are_not_pinned() {
        let sources = sources();
        for variant in [ServerVariant::Vanilla, ServerVariant::Paper] {
            assert!(
                pinned_jar_source(&sources, &variant, "1.0.0").is_none(),
                "{variant:?} 不应凭空构造固定版本来源"
            );
        }
    }

    #[test]
    fn missing_variant_is_not_pinned() {
        let sources = sources();
        assert!(pinned_jar_source(&sources, &ServerVariant::Leaf, "1.0.0").is_none());
    }
}
