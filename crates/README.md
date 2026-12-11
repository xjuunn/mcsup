# crates

MCSUP 的 Rust 库层。第三方通常只依赖门面 `mcsup`；其余 crate 是门面背后的分层
实现，只有需要单独使用某一层时才直接依赖。

内层 crate 的 package 名统一带 `mcsup-` 前缀，门面包是 `mcsup`；`[lib] name`
保留单词名，因此源码里写 `use domain::...` 而不是 `use mcsup_domain::...`。

## 基本用法

大多数嵌入场景用 `kit`：它级联打开 `bootstrap`，一次得到组合根 `Mcsup` 和任务级
接口 `Kit`。

建服需要一个工作区落点；示例先初始化工作目录，再把它显式交给 `create`。

```toml
[dependencies]
mcsup = { version = "0.1", default-features = false, features = ["kit"] }
tokio = { version = "1", features = ["macros", "rt"] }
```

```rust
use std::path::Path;

use mcsup::{
    bootstrap::Mcsup,
    kit::{CreateServer, InstallMod, KitConfig, ListBackups},
};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mcsup = Mcsup::open(Path::new("./mcsup-data"))?;
    let kit = mcsup.kit(KitConfig::default());

    // workspaces：ensure
    let workspace = kit
        .workspaces()
        .ensure(Path::new("./mcsup-data/workspace"), None)?;

    // servers：create / install_modpack / install_core / start / stop / restart / status / remove
    let created = kit
        .servers()
        .create(
            CreateServer::new("survival")
                .version("1.21.4")
                .workspace(workspace.name.as_str()),
        )
        .await?;
    let status = kit.servers().status("survival")?;

    // backups：create / list / restore / verify / delete / prune
    let backups = kit.backups().list("survival", ListBackups::default())?;

    // content：install / update / remove
    let installed = kit
        .content()
        .install("survival", "fabric-api", InstallMod::default())
        .await?;

    // java：install / runtimes
    let runtimes = kit.java().runtimes()?;

    println!(
        "{} {} {} {} {}",
        created.core.server.meta.name,
        status.is_some(),
        backups.total,
        installed.plan.file,
        runtimes.len()
    );
    Ok(())
}
```

注释列出同一句柄的其余方法；完整流程见 `mcsup/examples/kit.rs`。

只想要装配好的服务、不需要任务级封装时，把 feature 换成 `bootstrap`：

```toml
mcsup = { version = "0.1", default-features = false, features = ["bootstrap"] }
```

被连接端（agent）用 `remote`：

```toml
mcsup = { version = "0.1", default-features = false, features = ["remote"] }
```

`default = []`，不选 feature 不会拉入任何内层 crate。更完整的嵌入说明见
[docs/embedding.md](../docs/embedding.md)，可运行示例见
[`mcsup/examples/kit.rs`](mcsup/examples/kit.rs)。

## 常用任务

以下示例假设数据目录为 `./mcsup-data`，服务器名为 `survival`。

### 安装服务器

`Servers::create` 一步完成登记、下载核心和落盘。它必须落在某个工作区：
`workspace_dir` 会在需要时初始化工作目录。中途失败时记录会保留，可用
`install_core` 重试。

```rust
use std::path::Path;

use mcsup::{
    bootstrap::Mcsup,
    kit::{CreateServer, KitConfig},
};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mcsup = Mcsup::open(Path::new("./mcsup-data"))?;
    let kit = mcsup.kit(KitConfig::default());

    let created = kit
        .servers()
        .create(
            CreateServer::new("survival")
                .version("1.21.4")
                .workspace_dir("./mcsup-data/workspace"),
        )
        .await?;
    println!(
        "installed {} {}",
        created.core.server.meta.name, created.core.server.meta.version
    );
    Ok(())
}
```

### 启动与停止

默认 `LocalSupervisor` 通过 `mcsup __supervise` 拉起 JVM，因此要让它能找到
`mcsup` 可执行文件；宿主注入自己的 `SupervisorPort` 时不需要这两项配置。

```rust
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use mcsup::{
    bootstrap::Mcsup,
    kit::{KitConfig, StartServer, StopServer},
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mcsup = Mcsup::open(Path::new("./mcsup-data"))?;
    let kit = mcsup.kit(KitConfig {
        accept_eula: true,
        supervisor_exe: Some(PathBuf::from("mcsup")),
        supervisor_args: vec![OsString::from("__supervise")],
        ..KitConfig::default()
    });

    let started = kit.servers().start("survival", StartServer::default())?;
    println!("supervisor pid: {}", started.supervisor_pid);

    kit.servers().stop("survival", StopServer::default())?;
    Ok(())
}
```

### 检查 Java 版本

`runtimes()` 首次会扫描本机；扫描要逐个执行 `java -version`，可能耗时数秒。

```rust
use std::path::Path;

use mcsup::{bootstrap::Mcsup, domain::java::JavaMajor, kit::KitConfig};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mcsup = Mcsup::open(Path::new("./mcsup-data"))?;
    let runtimes = mcsup.kit(KitConfig::default()).java().runtimes()?;

    for runtime in &runtimes {
        println!(
            "Java {} ({}) at {}",
            runtime.major,
            runtime.version,
            runtime.path.display()
        );
    }

    let wanted = JavaMajor::parse(21)?;
    println!(
        "Java 21 available: {}",
        runtimes.iter().any(|runtime| runtime.major == wanted)
    );
    Ok(())
}
```

## crate 一览

| package | lib | 作用 | 建议 |
| --- | --- | --- | --- |
| `mcsup` | `mcsup` | 门面：按 feature 级联重导出内层，提供 `bootstrap` / `kit` / `remote` 组合接口 | 第三方唯一入口 |
| `mcsup-domain` | `domain` | 领域模型与规则：服务器、工作目录、Java、备份、mod、插件、自更新等；不依赖任何内层 crate | 直接用领域类型/判定时 |
| `mcsup-port` | `port` | 能力 trait：`Backend`、`BackupStore`、`ArtifactDownloader`、`SupervisorPort`、`ReleaseSource` 等 | 替换默认实现时 |
| `mcsup-protocol` | `protocol` | 机器契约：supervisor IPC、CLI JSON 行、remote 帧、权限表，契约的唯一真相来源 | 对接 IPC / JSON / Remote 时 |
| `mcsup-auth` | `auth` | 认证与授权：配对码、token、角色权限、撤销、凭证存储（系统钥匙串或 0600 文件） | 自己实现认证或凭证时 |
| `mcsup-service` | `service` | 业务编排：生命周期、备份、mod / 整合包、Java、安装、自更新；不依赖具体实现层 | 需要默认业务编排时 |
| `mcsup-backend` | `backend` | 执行位置聚合：`LocalBackend`（进程 / 安装）、`LocalBackupStore`（扫描 / CAS / 快照）与 `RemoteBackend`（远端执行 / 镜像适配） | 需要本地或远端执行实现时 |
| `mcsup-runtime` | `runtime` | Minecraft / JVM 进程运行：supervisor、IPC、控制台、日志、进程树清理 | 需要默认 supervisor 时 |
| `mcsup-file` | `file` | 文件系统与传输：下载、解压、校验、NBT / 文件内容检查 | 需要文件能力时 |
| `mcsup-backup` | `backup` | 备份实现：内容寻址存储（CAS）、快照索引、扫描与恢复 | 需要默认备份实现时 |
| `mcsup-java` | `java` | 本机 Java 扫描：候选目录、`java -version` 解析、版本与发行商识别 | 需要本机 Java 探测时 |
| `mcsup-provider` | `provider` | 第三方资源适配：Mojang、Paper、Fabric、Forge、NeoForge、Modrinth、CurseForge、Adoptium、镜像与插件来源 | 需要默认下载源时 |
| `mcsup-storage` | `storage` | 元数据存储：workspace / server / java 一条记录一个 JSON 文件，含目录锁 | 需要默认存储时 |
| `mcsup-modkit` | `modkit` | mod jar 读取与解析：加载器识别、容错元数据、字节码与客户端类检查 | 需要解析 mod 包时 |
| `mcsup-transport` | `transport` | 远端传输：TLS、自签身份、帧收发与握手 | 实现或对接 Remote 时 |
| `mcsup-plugin` | `plugin` | 插件宿主运行时：进程、端点、帧、会话、心跳、能力分发 | 需要宿主运行时 |
| `mcsup-testkit` | `testkit` | 测试基础设施：契约夹具、故障注入、假实现、断言；`publish = false` | 仅 dev-dependency |

依赖方向单向向下：

```
apps → service → port → domain
                     ↑
            实现层实现 port 并依赖 domain
```

`domain` 不依赖任何内层 crate，`service` 不依赖具体实现层。`auth` 不依赖其他
内层 crate；`protocol` 依赖 `domain` / `port` / `auth`。完整模型见
[docs/architecture.md](../docs/architecture.md)。`apps/` 是并行入口，不发布到
crates.io，也不被这些库依赖。

## 版本与发布

- 所有包共用 `[workspace.package].version`，由 `scripts/bump-version.sh` 锁步推进。
- 发布顺序由 `scripts/publish-crates.sh` 从 `cargo metadata` 的依赖图自动计算，
  被依赖者先发，门面 `mcsup` 最后；实际顺序以
  `sh scripts/publish-crates.sh --list` 为准。
- 发布流程见 [docs/embedding.md](../docs/embedding.md) 与
  [`.github/workflows/publish.yml`](../.github/workflows/publish.yml)。

## 本地开发

```console
cargo build --workspace
cargo test --workspace
sh scripts/check.sh
```

MSRV 1.89；仓库固定工具链见 [`rust-toolchain.toml`](../rust-toolchain.toml)。
