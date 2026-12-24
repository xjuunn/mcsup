//! 门面 feature 的公共 API 编译冒烟测试。
//!
//! 这些断言只看「类型能否经门面命名/引用」，不执行业务逻辑。集成测试在
//! feature powerset 的单项组合下编译，因此能发现某个 feature 暴露的公共
//! 签名引用了它没有级联拉入、下游无法命名的类型（例如 `backend` 的远端
//! API 需要同时可命名 `protocol` / `transport` / `runtime` 的类型）。

#[cfg(feature = "backend")]
#[test]
fn backend_feature_exposes_signature_types() {
    use mcsup::{backend, protocol, runtime, transport};

    let _ = core::any::type_name::<backend::remote::RemoteLink>();
    let _ = core::any::type_name::<backend::remote::RemoteCache>();
    let _ = core::any::type_name::<backend::remote::RemoteBackups>();
    let _ = core::any::type_name::<transport::Fingerprint>();
    let _ = core::any::type_name::<protocol::remote::wire::WireWorkspace>();
    let _ = core::any::type_name::<runtime::MinecraftLaunch>();
}

#[cfg(feature = "kit")]
#[test]
fn kit_feature_exposes_task_types() {
    let _ = core::any::type_name::<mcsup::bootstrap::Mcsup>();
    let _ = core::any::type_name::<mcsup::kit::Kit<'static>>();
    let _ = core::any::type_name::<mcsup::kit::KitConfig>();
    let _ = core::any::type_name::<mcsup::kit::CreateServer>();
    let _ = core::any::type_name::<mcsup::kit::InstallMod>();
}

#[cfg(feature = "remote")]
#[test]
fn remote_feature_exposes_agent_types() {
    let _ = core::any::type_name::<mcsup::remote::Agent>();
    let _ = core::any::type_name::<mcsup::remote::AgentError>();
    let _ = core::any::type_name::<mcsup::remote::SshHandshake>();
    let _ = core::any::type_name::<mcsup::remote::SuperviseSpec>();
}

#[test]
fn enabled_feature_roots_are_nameable() {
    #[cfg(feature = "auth")]
    {
        use mcsup::auth;
        let _ = core::any::type_name::<auth::MachineKey>();
    }
    #[cfg(feature = "domain")]
    {
        use mcsup::domain;
        let _ = core::any::type_name::<domain::server::status::ServerStatus>();
    }
    #[cfg(feature = "port")]
    {
        use mcsup::port;
        let _ = core::any::type_name::<port::ReleaseAsset>();
    }
    #[cfg(feature = "protocol")]
    {
        use mcsup::protocol;
        let _ = core::any::type_name::<protocol::Request>();
    }
    #[cfg(feature = "service")]
    {
        use mcsup::service;
        let _ = core::any::type_name::<service::DoctorService>();
    }
    #[cfg(feature = "backup")]
    {
        use mcsup::backup;
        let _ = core::any::type_name::<backup::CasStore>();
    }
    #[cfg(feature = "file")]
    {
        use mcsup::file;
        let _ = core::any::type_name::<file::CommandExtractor>();
    }
    #[cfg(feature = "java")]
    {
        use mcsup::java;
        let _ = core::any::type_name::<java::HostJavaScanner>();
    }
    #[cfg(feature = "modkit")]
    {
        use mcsup::modkit;
        let _ = core::any::type_name::<modkit::ZipModInspector>();
    }
    #[cfg(feature = "plugin")]
    {
        use mcsup::plugin;
        let _ = core::any::type_name::<plugin::PluginHost>();
        let _ = core::any::type_name::<plugin::HostServices>();
        let _ = core::any::type_name::<plugin::HostControl>();
        let _ = core::any::type_name::<plugin::ControlClient>();
        let _ = core::any::type_name::<plugin::HostStaleness>();
    }
    #[cfg(feature = "provider")]
    {
        use mcsup::provider;
        let _ = core::any::type_name::<provider::curseforge::ModSearch>();
    }
    #[cfg(feature = "storage")]
    {
        use mcsup::storage;
        let _ = core::any::type_name::<storage::JsonStore>();
    }
    #[cfg(feature = "runtime")]
    {
        use mcsup::runtime;
        let _ = core::any::type_name::<runtime::MinecraftLaunch>();
    }
    #[cfg(feature = "transport")]
    {
        use mcsup::transport;
        let _ = core::any::type_name::<transport::Fingerprint>();
    }
    #[cfg(feature = "bootstrap")]
    {
        let _ = core::any::type_name::<mcsup::bootstrap::Mcsup>();
        let _ = core::any::type_name::<mcsup::bootstrap::McsupBuilder>();
        let _ = core::any::type_name::<mcsup::bootstrap::BootstrapError>();
    }
}
