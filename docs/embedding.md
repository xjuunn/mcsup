# 外部嵌入与分发设计

第三方启动器集成方式，以及作为 Rust 库发布到 crates.io 的分发形态。

本文记录已实施的**门面架构**：多 crate 保留，`mcsup` 作为门面在
`crates/mcsup` 内按 feature 重导出内层 crate。`docs/architecture.md` 的
Workspace 架构一节与本方案一致；`scripts/check-architecture.sh` 校验成员、
命名、apps 互依赖与门面 feature ↔ `pub use` 对应。

## 目标

同时满足两个目标，且不能互相妥协：

1. MCSUP 自己有功能完整的 CLI。
2. 第三方启动器（Modrinth App、PrismLauncher、HMCL 等）能直接嵌入 MCSUP
   的代码，从而获得服务器管理能力，而不 fork MCSUP。

结论是**双轨**：CLI 和第三方集成共享同一套领域逻辑，两个出口不重复实现。

## 库优先

CLI 不是主入口，库才是主入口。CLI 只是库的一个消费者。

理由：CLI 形态对第三方最不友好（要 spawn 进程、要解析输出、要管生命周期），
而第三方要的是调用能力。如果先把逻辑写在 CLI 里，之后抽库等于重写。

CLI 模块内部因此分两层：命令语义和渲染分离。第三方 Rust 用户可以复用
命令语义，只换自己的渲染层，行为兼容性由结构保证。

## Layer 结构与依赖方向

多 crate + 门面：能力层保持独立 crate（`crates/<name>`），`mcsup` 按
feature 重导出。分层如下：

```
crates/mcsup/               门面 package mcsup（唯一入口与发布主体）
│                           src/lib.rs：feature → pub use 重导出
├── 已落地（内层 crate + 门面同名 feature）：
│   ├── domain/             领域模型、值对象、状态机、领域错误（无依赖）
│   ├── auth/               认证与授权：配对码 / token / 角色 / 凭证存储
│   ├── port/               能力 trait（29 个，随能力分组在 `port::backup` /
│   │                       `port::content` / `port::modpack` / `port::task` /
│   │                       `port::origin` / `port::backend` 与 `lib.rs`），
│   │                       依赖 domain
│   ├── protocol/           消息和结果类型（唯一契约来源，依赖 domain / port / auth）
│   ├── service/            用例编排：start / stop / status / backup / content / modpack
│   ├── file/               文件系统和文件传输
│   ├── java/               Java 检测与版本管理（实现 port）
│   ├── provider/           外部资源和第三方 API
│   ├── storage/            元数据持久化（实现 port::ServerRepository）
│   ├── runtime/            Minecraft / JVM 进程运行（实现 port，依赖 protocol）
│   ├── backup/             CAS / Snapshot / Restore（实现 port::ContentStore 等）
│   ├── transport/          RPC 通信：TLS + 长度前缀帧（client / server / handler）
│   ├── backend/            Local 执行位置与备份数据（实现 port::Backend 与
│   │                       port::BackupStore；唯一允许组合实现层的 crate）
│   ├── modkit/             Mod / Modpack 管理
│   └── plugin/             插件宿主与运行时（契约、进程、控制、审计）
└── 待建（同样建 crate 并在门面加 feature）：
    └── api/                REST DTO / OpenAPI（apps/server 使用；不在本仓库）

apps/cli 不是门面内模块：CLI 命令语义与渲染在 `apps/cli`，通过门面
`bootstrap` 组合根取服务，不额外建 `cli` crate。
```

依赖方向：入口只依赖 `service`；`service` 只依赖 `port` 和 `domain`；
实现层依赖 `port`（实现其 trait）和 `domain`。所有依赖最终指向 `domain`，
`domain` 不指向任何模块，实现层之间不互相依赖：

```
  apps → service → port → domain
                            ↑
                            │ 实现
      backend / runtime / java / storage / file / backup /
      provider / modkit / plugin / transport / api / auth
```

硬规则：

- `domain` 不依赖本仓库任何其他模块，也不依赖任何 IO / 并发 / 存储类
  crate。允许纯过程的依赖（如 `thiserror` 派生错误类型），因为它不引入
  平台能力，也不让领域类型泄漏实现细节。
- `port` 只定义 trait 与契约类型，实现交给调用方或 `service` 的组合根。
- `service` 不得依赖任何具体实现模块（runtime / storage / java / …）。
  它只通过 `port` 的 trait 工作。
- CLI 不得绕过 `service` 直接调用实现层。
- 错误分类必须类型化：跨层的「种类」用枚举（如 `port::RemoteFailureKind`），
  不在协议线上按字符串比较。

分层在多 crate 形态下由 Cargo manifest 直接表达（实现层只声明 domain / port
等依赖）。`scripts/check-architecture.sh` 校验包命名、app 互依赖、
`domain` 不依赖其他 workspace 包、门面 feature ↔ `pub use` 对应，以及
crate 级与模块级依赖方向（实现层之间不互相依赖）。

## Port / Adapter

启动器已经拥有实例管理和进程管理。让启动器能管理服务器，价值最低的部分是
进程启停——它自己做得更成熟。

启动器真正缺的是：世界备份、跨机器远程管理、版本生态管理、崩溃诊断、
自动更新调度。这些才是 MCSUP 的价值所在。

推论：**启动器会主动注入自己的进程管理**。MCSUP 不和宿主抢进程所有权，
而是通过 port 把控制权交出去。

已实施（`crates/mcsup/src/bootstrap.rs`，feature = "bootstrap"）：门面
提供 `McsupBuilder` + `Mcsup` 组合根，注入面与当初设计一致——
`supervisor` / `downloader` / `scanner` / `java_registry` / `extractor` /
`store`（具体连接）/ `server_repository` + `workspace_repository`（按
trait 换仓库实现）/ `jar_sources`，每个字段都是 `Option`，不注入就用
内置实现。CLI 与库侧共用同一个组合根（`apps/cli` 已改走
`mcsup::bootstrap`），不再各拼一套。事件注入已落地（`McsupBuilder::events`
接收 `Arc<dyn port::EventSink>`，缺省 `NoopEventSink`）；待补：同步入口
（`start_blocking`）。

默认 supervisor 约束：`LocalSupervisor` 经 mcsup CLI 的 `__supervise`
子命令拉起子进程，`server start` 必须在 `StartOptions::supervisor_exe`
传入 mcsup CLI 路径（CLI 传 `current_exe()`，成立）；第三方宿主没有
这个子命令，应注入自己的 `SupervisorPort`。exe 缺失在 spawn 前报
指名错误，不留 5 秒超时的模糊失败。

```rust
pub struct McsupBuilder { /* 每个字段都是 Option */ }

impl McsupBuilder {
    pub fn supervisor(self, s: Arc<dyn SupervisorPort>) -> Self;
    pub fn downloader(self, d: Arc<dyn ArtifactDownloader>) -> Self;
    pub fn scanner(self, s: Arc<dyn JavaScanner>) -> Self;
    pub fn extractor(self, e: Arc<dyn ArchiveExtractor>) -> Self;
    pub fn java_registry(self, r: Arc<dyn JavaSourceRegistryPort>) -> Self;
    pub fn store(self, s: Arc<JsonStore>) -> Self;
    pub fn server_repository(self, r: Arc<dyn ServerRepository>) -> Self;
    pub fn workspace_repository(self, r: Arc<dyn WorkspaceRepository>) -> Self;
    pub fn jar_sources(self, s: Vec<Arc<dyn ServerJarSource>>) -> Self;
    // 下载源三件套：目录表（纯数据）、探测器、选择记录
    pub fn mirror_catalog(self, c: Arc<domain::mirror::Catalog>) -> Self;
    pub fn source_probe(self, p: Arc<dyn SourceProbe>) -> Self;
    pub fn route_store(self, s: Arc<dyn SourceRouteStore>) -> Self;
    pub fn build(self, data_dir: &Path) -> Result<Mcsup, BootstrapError>;
}
```

每个字段都是 `Option`：不注入就用内置实现，注入是为了让宿主接管。

`downloader` 与「下载源三件套」是两个层次，不要混用：前者接管**字节怎么传**
（传输实现、续传、校验策略），后者决定**从哪个入口传**。不注入 `downloader`
时，组合根把内置 `FileDownloader` 交给 `RoutingDownloader` 装饰——所以宿主
注入自己的下载器时，选源能力仍然生效；要整体接管（含选源），注入
`mirror_catalog` 换成只剩官方源的表，路由层就自动不装（没有镜像可选时不做
无谓装饰）。

公开 API 还必须提供同步入口。大量启动器使用同步模型（Qt 主线程、Swing），
只给 async API 会把采用门槛抬高一个数量级：

```rust
impl Mcsup {
    pub fn start_blocking(&self, spec: ServerSpec) -> Result<ServerHandle, McsupError>;
    pub async fn start(&self, spec: ServerSpec) -> Result<ServerHandle, McsupError>;
}
```

## 公开 API 约束

以下约束针对 crates.io 发布后的稳定性承诺：

- 公开 API 不出现 tokio 类型（`mpsc::Receiver` 等）。控制台流用
  `futures_core::Stream`，避免与宿主 tokio 版本冲突。
- 无全局状态、无 lazy_static、无 once_cell 单例。实例由调用方持有。
- 库不读配置文件、不读环境变量。配置由 app 层传入。
- 库不 spawn 不可取消的后台任务。长驻进程有 handle，调用方能停能查。
- 公开枚举默认加 `#[non_exhaustive]`。例外是「处置型」枚举（状态转移结果、
  恢复目标、更新判定等）：每个变体都要在线上词表、入口提示或退出码各有一处
  映射，静默兜底会把未知状态误报成已知结论，这类枚举保持封闭，新增变体由
  编译期强制逐处审视。
- 需要宿主实现的 trait 不加 sealed。
- 不使用 glob 重导出（`pub use crate::runtime::*` 会把内部结构变成公共 API）。

## API 兼容与版本策略

同一 major 版本内（1.0 之前为同一 minor）更新 `mcsup`，下游项目应当只需更新版本，
源码保持编译通过，最多出现弃用警告。公共 API 与 feature 都按语义化版本处理。

### 稳定承诺边界

| 层级 | 范围 | 承诺 |
| --- | --- | --- |
| 稳定契约 | `mcsup` 门面：`bootstrap` / `McsupBuilder` / `Mcsup`、`kit` 五个领域访问器、`protocol` 类型、`domain` 公共数据模型 | 严格 semver；破坏性变更只在 major（0.x 时 minor） |
| 高级实现 | 门面重导出的内层模块公共项（`runtime` / `storage` / `java` / `provider` / `backup` / `modkit` / `transport` / `backend` / `file`） | 随门面 semver；不承诺内层 package 的独立版本兼容，不推荐下游直接依赖 `mcsup-*`；非 pub 实现与私有模块可自由重构 |
| 实验 | 文档标注为 unstable 的新领域或演化中能力 | 文档标注不稳定；变更仍遵守同一版本规则，稳定前不写入示例与对外承诺 |

crates.io 要求内层 crate 随门面发布，不等于对内层单独做稳定承诺。下游只依赖
`mcsup`，由门面 feature 锁步带出内层版本；直接依赖 `mcsup-*` 属于高级用法。

### 兼容优先的 API 形态

以下规则约束**新声明**的公共 API；存量类型按下一节「存量类型的兼容冻结」处理：

- 新函数需要扩展时用选项结构体（`#[non_exhaustive]` + `Default` / Builder）承接
  新增字段，禁止追加位置参数；选项结构体字段用 `Option` 表示「本次不覆盖」。
- 新公开枚举、新公开结构体默认加 `#[non_exhaustive]`。封闭的「处置型」枚举在同一
  major（0.x 同一 minor）内不得新增变体——下游可能穷举匹配，新增即编译破坏；需提前
  改为 `#[non_exhaustive]` 或留到 major。
- 需要宿主实现的 trait 新增方法必须给默认实现，且保持不 sealed；内部 trait 可 sealed。
- 新公共 API 不暴露第三方类型，不使用 glob 重导出，不改变已公开模块路径（要移动必须
  通过弃用包装或留到 major）。
- `protocol` 只新增字段不删除旧字段，变更走 `schema` 与 `PROTOCOL_VERSION`；CLI JSON
  行类型形状由快照测试钉住；REST 保持 `/api/v1`。
- 纯新增（新函数、新类型、新 feature）属于兼容变更。

### 存量类型的兼容冻结

给已经发布、未标 `#[non_exhaustive]` 的公开结构体 / 枚举补属性**本身是破坏性变更**：
下游正在用结构体字面量构造它、或对枚举做穷举 `match`，补属性会直接让这些代码编译失败。
同理，给已公开的公共字段结构体加字段、清理公共签名里的第三方类型（`url::Url` /
`serde_json::Value` 等）都是破坏性变更。不能以「符合新规范」为由在普通版本顺手做，
否则与「同一 major 内下游无需改代码」直接冲突。

存量类型一律冻结：

- 不改字段、不删字段、不加枚举变体；确需扩展时新增平行类型、新方法或新 options
  结构体，旧类型保持原样。
- 必须补 `#[non_exhaustive]` / 替换第三方类型时，归入下一个破坏窗口（0.x 升 minor、
  >=1.0 升 major），并在 CHANGELOG 写明迁移方式。
- 新声明的类型不得再沿用旧做法（公开字段、无 `non_exhaustive`、第三方类型入签名）。
- `cargo semver-checks` 在 CI 与发布前守住 `mcsup` 自身声明项的存量签名，
  不要再手工维护类型名单；重导出的内层 crate 项不会穿透 rustdoc 检查，内层
  公共 API 由评审确认。现有内层 crate 相对 `v0.1.0` 的字段新增等破坏性漂移
  也归入破坏窗口集中处理。

### 破坏性变更流程

默认顺序是兼容改造，而不是直接换签名：

1. 新增新 API；旧 API 保留为纯转发的薄包装，标
   `#[deprecated(since = "...", note = "use ...")]`。
2. CHANGELOG 的「变更」或「升级注意」写明迁移方式与替代用法。
3. 删除时机：0.x 至少在下一个 minor 之后；1.0 后只能在下一个 major 删除。
4. 确实无法兼容包装时：0.x 破坏性变更升 minor，1.0 后破坏性变更升 major；版本经
   `scripts/bump-version.sh` 锁步推进，禁止单独改内层 crate 版本。
5. 行为变化（编译兼容但语义改变）同样写进 CHANGELOG，不当作内部重构静默发布。

### Feature 契约

feature 名、feature 级联、feature 暴露的 API 范围都是公共 API 的一部分：

- 只增不改：新增 feature 是兼容变更；删除或重命名 feature 只能在 major（0.x 时
  minor），旧名保留为别名（如 `old = ["new"]`）一个周期。新 feature 不会自动出现在
  下游已显式列出的 feature 列表中，不需要下游改 `Cargo.toml`。
- 收紧 feature 级联（少拉依赖）兼容；扩大级联视为破坏性变更，因为它破坏「选了
  哪些 feature 就只拉哪些依赖」的承诺。唯一例外是修正「某个 feature 暴露的公共
  API 引用了它未拉入、下游无法命名的类型」这类缺陷：补齐必需级联属于兼容修复，
  需在 `scripts/check-api-contract.sh` 的 `KNOWN_CASCADE_FIXES` 登记精确的
  旧 → 新集合并在 CHANGELOG 写明。现有 `facade_allow` 与 feature powerset 检查
  保证每项 feature 的依赖闭包真实且各组合可编译。
- 已有 API 不得被移到更小的 feature 后面；新增 gate 只能用于新增 API。
- 每个 feature 单独启用时必须能命名其自身公共 API 引用的全部类型；门面
  `crates/mcsup/tests/facade_surface.rs` 在 feature powerset 下覆盖各 feature
  根模块以及 `backend` / `kit` / `remote` 的签名类型。
- `default = []` 是契约，1.0 后不得新增默认 feature。
- 变更 feature 名、级联或暴露面时同步更新本节「Feature 矩阵」与 CHANGELOG。

### MSRV 与依赖

- MSRV 声明在 `workspace.package.rust-version`、`clippy.toml` 的 `msrv` 与
  `test.yml` 的 `MSRV` 三处（当前 1.89），属于兼容契约：同一 major（0.x 同一
  minor）内不得抬高。需要抬高时按破坏性变更处理并同步三处；本地
  `scripts/check-api-contract.sh` 也会校验三处一致。
- 新 API 不暴露第三方类型；存量签名中的第三方类型按「存量类型的兼容冻结」清理
  前不得新增。依赖升级不要求下游对齐 tokio / serde 等版本；依赖变更按常规
  `deny` 门禁与 CHANGELOG 处理。

### 自动检查与发布前提

- `sh scripts/check-api-contract.sh`：对比基线（默认当前分支可达的最新 `v*`
  tag）的门面 feature 名、级联扩张（仅放行已登记的兼容修复）、`default` 是否仍为
  空、MSRV 是否抬高；检测到破坏性契约变更时要求版本按 0.x 升 minor / >=1.0 升
  major 推进，当前版本低于基线直接失败。脚本不编译，已接入本地
  `scripts/check.sh` 的 `api-contract` 步骤、CI 与发布预检；
  `scripts/test-api-contract.sh` 用临时 git 仓库覆盖各类通过与失败路径。
- `sh scripts/check-semver.sh`：以当前分支可达的最新发布 tag 为基线运行
  `cargo semver-checks check-release --all-features --baseline-rev <tag> --package mcsup`，
  检查 `mcsup` 自身声明的 `bootstrap` / `kit` / `remote` 等公共项。跨 crate
  重导出的内层项不穿透 rustdoc 检查，内层 API 改动需评审（必要时手工运行
  `cargo semver-checks ... --workspace` 核对）。失败按破坏性变更处理（补弃用包装
  或升版本），工具未覆盖的边角由评审确认。检查放在 CI 的 `api` job 与
  `publish.yml` 预检，不加入本地 `scripts/check.sh`，保持日常开发速度。
- `scripts/check-architecture.sh` 的 `facade_allow` 与 feature powerset 检查继续
  保留，保证各 feature 依赖闭包真实且所有单项组合可编译。
- `crates/mcsup/examples/kit.rs` 是最小下游用法冒烟测试；
  `crates/mcsup/tests/facade_surface.rs` 在单 feature 组合下验证各 feature 根模块
  与 `backend` / `kit` / `remote` 公共签名类型可经门面命名。
- 本地提交前仍按下方检查表自查；CI 结果以手动触发 `test.yml` 的 `api` job 为准。

### 0.x 与 1.0

- 当前为 0.x：破坏性变更升 minor，patch 只放修复与兼容新增；仍优先走弃用包装。
- 发布 1.0 前一次性收口：审 `McsupBuilder` / `Mcsup` / `kit` 五个访问器及
  `protocol` 公共类型，把可扩展签名调整为 Options / Builder，按「存量类型的
  兼容冻结」在升 minor / major 的破坏窗口补齐 `#[non_exhaustive]` 与第三方类型
  替换，并确认 semver 检查与 feature 契约检查已接入。
- 1.0 后严格 semver：破坏性变更只允许在 major，且必须经过弃用周期与迁移说明。

### 明确不做

- 不默认维护并行主版本；只有大重设计才评估双版本线。
- 不对每个内层 crate 单独承诺稳定，不为内层重复维护兼容层。
- 不为「可能变化」预建实验 feature 或抽象层。
- 不做手工公共 API 快照比对；semver 检查与真实示例编译已覆盖。

### 公共 API / feature 变更检查表

```
[ ] 是否能只新增不改？旧 API 是否能用弃用包装转发？
[ ] 新声明的枚举 / 结构体是否遵守 non_exhaustive / 封闭枚举规则？
[ ] 是否误改了存量类型（补属性、加字段、替换第三方类型）？应留到破坏窗口
[ ] feature 名、级联、暴露面是否只增不改？default 是否仍为空？
[ ] feature 单独启用时其公共 API 引用的类型是否都能命名？
[ ] MSRV 是否未变？版本号是否按 0.x minor / 1.x major 规则推进？
[ ] CHANGELOG 是否写明迁移方式与升级注意？
[ ] 本地 scripts/check.sh 与 CI 的 semver / feature 契约检查是否通过？
```

## 任务级接口（kit）

门面除了「装配」（`Mcsup`），还提供「一次调用完成一条任务」（`Kit`）。
它解决的是采用门槛：第三方要的是「起一台服」「备份一次」，而不是先读懂
注册表、安装器、Java 选择、`save-off` 时序。

任务按领域挂在访问器上，`Kit` 本身只有策略与逃生口：

```rust
use std::path::Path;
use mcsup::bootstrap::Mcsup;
use mcsup::kit::{CreateServer, InstallMod, KitConfig};

# async fn demo() -> Result<(), Box<dyn std::error::Error>> {
let core = Mcsup::open(Path::new("/srv/mcsup"))?;
let kit = core.kit(KitConfig { accept_eula: true, ram_mib: Some(4096), ..Default::default() });

kit.servers().create(CreateServer::new("survival").version("1.21.4")).await?; // 建目录 + 入库 + 装核心 +（可选）起服
kit.content().install("survival", "fabric-api", InstallMod::default()).await?; // 计划 → 下载 → 检查 → 原子换入
# Ok(()) }
```

完整可运行的调用顺序见 `crates/mcsup/examples/kit.rs`。接口按访问器分组：

| 访问器 | 方法 | 说明 |
| --- | --- | --- |
| `kit.servers()` | `create` | 建服；`CreateServer::modpack` 按清单决定 MC 版本与加载器 |
| | `install_modpack` | 整合包装已有服务器（取回 → 装加载器核心 → 铺 overrides → 下载清单文件；建服中途失败后的重试入口） |
| | `install_core` | 装 / 换核心（变体取注册表记录） |
| | `start` / `stop` / `restart` / `status` | 生命周期与实时状态 |
| | `remove` | 删服（`purge` 才删盘，缺省只注销） |
| `kit.backups()` | `create` / `list` / `verify` / `restore` / `delete` / `prune` | 备份全流程与保留策略清理 |
| `kit.content()` | `install` / `update` / `remove` | 内容安装、检查更新、移除 |
| `kit.java()` | `install` / `runtimes` | 装托管运行时、列出本机可用运行时 |
| `kit.workspaces()` | `ensure` | 工作目录初始化 / 复用 |

`content().install` / `content().update` 保留两阶段语义：`dry_run` 只返回计划。
整合包建服的显式 `variant` 必须与整合包模式一致，否则返回
`KitError::ConflictingVariant`；`java().install` 的大版本既不来自单次调用也不
来自 `KitConfig::java_major` 时返回 `KitError::MissingJavaMajor`——不猜版本。

三层配置，`Option` 表示「这次不覆盖」：

```
单次调用显式设置 > KitConfig（实例级默认）> KitConfig::default()
```

`KitConfig` 的默认值是保守的：不代接受 EULA、不自动起服、不跳过 mod 预检、
不默认安装 Java 大版本。需要「建完起服」时显式打开 `accept_eula` /
`start_after_create`，库不替调用方做法律与安全决定。

边界：

- 判定仍在 `domain` / `service`。kit 只决定调用顺序与默认值，不写第二套规则。
- `Kit::core()` 回到底层组合根；没被 kit 包住的操作照旧直接调 service。
- 长任务接受 `RunOptions`（`port::TaskObserver` + `CancellationToken`），
  进度与取消不因走 kit 而消失；`dry_run` 保留两阶段语义。
- 同步 / 异步与 service 保持一致：`servers().create` / `content().install` 是
  async（要联网），`backups().create` / 起停 / 查状态是阻塞调用，异步宿主自行
  `spawn_blocking`。

新增一条任务的做法：选项类型与 `impl <领域句柄>` 放
`crates/mcsup/src/kit/<领域>.rs`，在 `kit/mod.rs` 重导出并为句柄加一个访问器；
选项字段全用 `Option`，在私有 `resolve` 里与 `KitConfig` 合并（纯计算，可单测）。
新领域才需要新的句柄与 `kit/` 下的新文件，现有领域里加方法不碰别的文件。
新增内层 crate 时不需要改动这里。

## 对外契约

机器接口（CLI JSON、API 的 REST 与 WebSocket、MCP）共享同一套类型，来自
`protocol` 模块。TUI 直接经 `service` 工作，不另立契约；Web 作为独立项目消费
REST / WebSocket。

已实施：CLI `--output json` 的全部行类型收敛在
`crates/protocol/src/cli.rs`（`protocol::cli`），`apps/cli` 不再自定义
DTO；行类型字段名已用测试钉住形状。未来的 REST / 桌面端直接复用
`protocol::cli` 这批类型。

JSON 输出格式、REST body、WebSocket 消息都是这批类型的 serde 形式。
改一处，所有入口同步。破坏性变更走新增字段 + `schema` 版本号，
不改旧字段。

动作目录（`protocol::action`）同样属于机器契约：动作标识、所需权限、风险等级
与断线重试安全性集中登记，远端帧从它取元数据。嵌入方按标识枚举可用操作，
不要自行维护权限表。

`protocol` 是唯一真相来源，禁止各入口自行定义 DTO。

## CLI 契约

CLI 既是人类工具，也是第三方（非 Rust）的编程接口。两者必须并存。

- `--output json` 显式开关，不用 TTY 自动检测。
- stdout 只出数据，stderr 只出日志。
- 退出码稳定映射：0 成功 / 1 通用失败 / 2 用法错误 / 3 未找到 /
  4 状态冲突 / 5 后端失败 / 6 未授权（token 失效、权限不足、证书指纹变化）/
  130 用户取消。判定来源是 `port::ErrorCategory` 的七个取值（见
  `docs/rust-standards.md` 的「分类与文案分开」）：分类由各层错误自己给出，
  CLI 只在 `apps/cli/src/output/error.rs` 把分类翻成数字，一处定死。
- 130 = 128 + `SIGINT`：只由「Ctrl-C 协作取消」这一条来路产生，表示清理已走完
  （中间文件、暂存目录都已收尾）而不是半途被杀。入口对 130 **不渲染错误消息**
  ——用户自己按的 Ctrl-C 不是错误，再打一行红字只是噪音。它与「后端失败 5」
  严格区分：脚本据此判断是「用户主动放弃」还是「系统出错」。
- `--follow` 输出 JSONL（一行一个事件对象），用于实时日志和状态推送。
- `server send <id> <command>` 支持把宿主输入接到服务器 stdin。
- 无交互：不依赖 TTY 输入，不等待确认，需要确认的走显式 `--yes`。
- 交互兜底：参数优先级 `flag > MCSUP_WORKSPACE 环境变量 > 交互提示 / 默认值`；
  必选参数缺失只在 human 输出 + TTY 下进交互补齐，`--output json` 或非 TTY
  下不等待输入，stderr 提示用法并以退出码 2 结束；专用确认开关（如
  `--accept-eula`）与 `--yes` 同此规则。
- `-y` / `--yes` 只作用于**确认式提问**：是 / 否选择、危险操作二次确认一律按
  「是」处理；它不参与必填参数的补参（名称、版本、变体、快照 id 等），缺这些
  参数时仍按上一条进交互或退出 2。这样 `--yes` 不会让机器在不给参数的情况下
  随机挑一个值，也不会改变 stdout 的数据形状。
- 幂等：同样命令重复执行结果可预期。
- 语言无关：`--output json` 的 stdout、错误分类与退出码不随界面语言变化，
  同一输入在任何 locale 下逐字节相同。面向人的文案跟随 `--lang` >
  `MCSUP_LANG` > 平台 locale，详见 `docs/cli-commands.md` 的界面语言一节。
  解析器禁止把语言信息写进 stdout 数据。

这些必须在实现前定死。事后从"人类可用"改成"机器可用"要重写输出层。

## 分发形态

### 发布单元

门面 `mcsup` 是唯一入口与发布主体；它 feature 拉入的每个内层 crate 必须
随之发布（crates.io 不接受 path-only / `publish = false` 依赖）：

```
crates.io
├── mcsup                  门面 lib，feature 选择能力
└── mcsup-domain 等         内层 package；[lib] name 仍是单词名

仓库
├── crates/mcsup/           门面；依赖内层 mcsup-* 包
└── apps/cli/ ...           bin，装出 mcsup / mcsup-agent / mcsup-server
```

内层 package 统一命名为 `mcsup-<目录名>`，同时用 `[lib] name = "<目录名>"`
保留源码里的单词 crate 名（`use domain::` 不变）。crates.io 只认 package 名，
因此 `mcsup-domain` 可发布，而本地编译与依赖键仍写作 `domain`。

发布顺序由脚本从 `cargo metadata` 的依赖图自动计算（被依赖者先发），例如：

```
mcsup-domain → mcsup-auth → mcsup-port → mcsup-protocol
             → mcsup-file / mcsup-java / mcsup-provider / mcsup-storage
             → mcsup-backup / mcsup-modkit / mcsup-runtime / mcsup-transport
             → mcsup-service / mcsup-backend → mcsup
```

必须覆盖门面能 feature 拉入的**每一个**内层 crate：漏一个，门面发布时
crates.io 找不到该依赖，整个版本发不出去。`backend` 排在实现层之后，
因为它是唯一允许组合具体实现的 crate。清单不再手写，避免再次漏掉 `modkit`
这类 crate。

本地发布入口：

```
macOS / Linux:  sh scripts/publish-crates.sh
Windows:        在 Git Bash 中运行 sh scripts/publish-crates.sh
```

Windows 也可以从 cmd / PowerShell 直接调用 Git 自带的 sh：

```
"C:\Program Files\Git\bin\sh.exe" scripts/publish-crates.sh
```

不传包名时脚本发布所有可发布 crate；`--check` 只打印决策，`--list` 只打印
拓扑序。脚本只依赖 sh、cargo、curl 与常规文本工具，不需要 Python；
包清单和发布顺序都由 `cargo metadata` 自动推导。

脚本跳过已发布的同版本、在本地版本更高时按新版本发布。本机遇到 crates.io
限流会按 `Retry-After` / 恢复时间等待后重试（新 crate 突发 5 个、之后每 10 分钟
1 个；新版本突发 30 个、之后每 1 分钟 1 个）。远程 `.github/workflows/publish.yml`
使用 `--no-wait-on-rate-limit`：被 429 立即失败，不消耗 Actions 时长；重新运行
同一 workflow 会自动跳过已发布版本，继续发剩下的 crate。

`apps/` 不发布到 crates.io。它们通过 `--path` 或 `--git` 安装：

```
cargo install --path apps/cli        → mcsup.exe
cargo install --git <repo> cli       → mcsup.exe
```

Cargo 禁止同一 workspace 内出现同名 package，所以发布库叫 `mcsup` 时，
`apps/` 下的包不能用这个名字。但由于 apps 的 package 名本就是单词名
（`cli` / `agent` / `server`），不构成冲突。

### 为什么是多 crate + 门面

保留多 crate 而不并成单 package 的原因：

- 增量编译与构建并行：crate 边界即缓存边界，改 `file` 不重编 `domain`。
- 内层可被独立依赖与演进（如只想用 `domain` 做校验的第三方）。
- 门面把多包成本收口：第三方只面对 `mcsup`，feature 级联保证「开什么得
  什么」且类型同源，不必手拼多个 crate 的版本组合。

发布时接受的代价：

- 单词名 `domain` / `port` / `service` / `file` / `provider` 在 crates.io
  均被占用（实测 2026-10）；内层 package 已统一改名 `mcsup-*`（已验证可用）。
- 发布顺序：叶子契约 → 实现层 → 编排 / backend → 门面，见上一节。
- 版本锁步：内层与门面共用 `workspace.version` 一起 bump，避免同名类型
  跨版本不兼容；内层互依的 `version` 字面量由 `scripts/bump-version.sh`
  与根版本一并推进。
- 内层随门面锁步发布；经门面可达的公共项受门面 semver 约束，非 pub 实现与
  私有模块可自由重构。稳定承诺边界见「API 兼容与版本策略」一节。

### Feature 矩阵

`default = []`，强制显式选择。不设默认是因为默认 feature 会让
"只选部分能力"名存实亡：写了 `features = ["file"]` 仍会带上默认的
`service` + `provider`，除非调用方记得写 `default-features = false`，
而大部分调用方不会记得。

已实施（`crates/mcsup/Cargo.toml`，feature 切可选依赖并按名重导出）：

```
domain   = ["dep:domain"]
port     = ["dep:port", "domain"]
protocol = ["dep:protocol", "auth", "port"]
service  = ["dep:service", "port"]
backup   = ["dep:backup", "port"]
backend  = ["dep:backend", "backup", "port", "protocol", "runtime", "transport"]
file     = ["dep:file", "port"]
java     = ["dep:java", "port"]
modkit   = ["dep:modkit", "port"]
plugin   = ["dep:plugin", "port", "protocol"]
provider = ["dep:provider", "port"]
storage  = ["dep:storage", "port", "auth"]  # 密钥静态加密要机器密钥
runtime  = ["dep:runtime", "port", "protocol"]
transport = ["dep:transport", "protocol"]
auth     = ["dep:auth"]
bootstrap = [
    "dep:storage", "dep:service", "dep:backup", "dep:backend", "dep:file",
    "dep:java", "dep:modkit", "plugin", "dep:provider", "dep:runtime",
    "dep:tracing", "port", "protocol", "transport", "dep:thiserror",
]
kit      = ["bootstrap"]  # 任务级接口：只加编排，不额外拉内层 crate
remote    = [
    "bootstrap", "transport", "runtime", "auth", "service", "protocol",
    "plugin", "dep:thiserror", "dep:tracing", "dep:tokio", "dep:serde",
    "dep:serde_json",
]
```

`backend` 级联 `protocol` / `transport` / `runtime` / `backup` 是因为其远端公共
API 的签名直接出现这些类型，只拉 `dep:backend` 时下游无法命名它们。

级联规则：feature 引用同级 feature，被引用者带出其可选依赖——只要
`mcsup::port` 可命名，`mcsup::domain` 必可命名。每新增一个内层 crate，
同步四处：内层 manifest 的 package 名（`mcsup-*`）与 `[lib] name`、门面
可选依赖（依赖键保持单词名，写 `package = "mcsup-*"` + `version` + `path`）、
feature 级联、`lib.rs` 的 `pub use`。内层互依同样使用
`package = "mcsup-*", version, path`；`scripts/bump-version.sh` 负责同步
根版本与这些 version 字面量。

feature 名、级联与暴露面属于公共 API，变更规则见「API 兼容与版本策略」的
Feature 契约一节。

组合 feature 现有三个：`bootstrap`（默认组合根，见下）、`kit`（任务级接口）、
`remote`（被连接端）。三者都在 `facade_allow` 登记允许集合，
`check-architecture.sh` 第 9 节会校验其依赖闭包；`feature_bundles` 只跳过
`default`，不会跳过组合 feature。`minimal` / `full` 尚未声明，新增时同样要入表。

feature 语义必须机器校验。如果 `file` 硬依赖 `provider`，那
`features = ["file"]` 会把 `reqwest` 拉进来，这个 feature 就是假的。

该检查已由 `scripts/check-architecture.sh` 第 9 节实现：`cargo tree -p
mcsup --no-default-features --features <f>` 实际拉入的内层 crate 集合等于
`facade_allow` 允许集合；新增内层 crate 或 feature 时同步该表。

### CLI 与库的解耦

Cargo 不会为依赖构建 bin target。第三方写 `mcsup = { version = "0.1" }`
时，`[[bin]]` 不会被编译，无论里面写了什么。

所以"不需要安装 CLI 功能"是自动的。真正要 gate 的只有 CLI 的库代码
（参数解析、渲染），目的是不让 `clap` 进入依赖图。

## 第三方集成形态

### Rust 第三方

```toml
[dependencies]
mcsup = { version = "0.1", default-features = false, features = ["bootstrap"] }
```

### 非 Rust 第三方（Prism / HMCL / ATLauncher）

两个阶段：

- 早期：`mcsup --output json` + `--follow`（JSONL 实时事件）。
  不需要常驻进程，无生命周期负担。
- 成熟：`mcsup-server` 在 127.0.0.1 暴露同一套 `protocol`，
  覆盖实时推送和远程机器。

两种粒度不同：Rust 第三方是 feature 粒度，非 Rust 是二进制粒度
（跑的是 `mcsup.exe`，无法只装 backup）。粒度差异必须提前说明，
不能让第三方误以为 feature 对所有消费者都生效。

## 明确不做

- **FFI / JNI**：panic 穿越 C ABI 是 UB；结构体成员变更即 ABI 破坏；
  每个消费者要自己配链接器和交叉编译。成本高于省下的一个子进程。
  等有明确的大启动器要求 in-process 时再评估。
- **glob 重导出**：见公开 API 约束一节。
- **默认 feature**：见分发形态一节。
- **入口内业务逻辑**：CLI / API / MCP 的判定逻辑一律收敛到
  `domain::ServerStatus::transition`，入口只做错误码映射。规则见
  `AGENTS.md` 的判定逻辑收敛一节。

## 落地顺序

依赖拓扑序，每步结束都是可用状态。已落地：全部内层 crate（domain、port、
protocol、auth、service、file、java、provider、storage、runtime、backup、
backend、transport、modkit、plugin）与门面 feature 同步、apps/cli（workspace /
java / server create·install·link·remove 与生命周期
start·stop·restart·status·console·send·logs 已接通，`workspace doctor` 体检已接通，
其余命令为桩）、
门面 `bootstrap` 组合根（`McsupBuilder`，CLI 已改走）、CLI JSON 行类型
收敛（`protocol::cli`，apps/cli 全部命令已切换）、门面 `kit` 任务级接口
（`servers` / `backups` / `content` / `java` / `workspaces` 五个领域句柄；默认
策略与边界见上一节）。
后续按序：

```
1  cli         库侧命令语义 + 渲染 + JSON（渲染入薄层，语义下沉门面）
2  sidecar     protocol 的 HTTP 绑定
```

第 1 步做完，CLI 库侧语义完整；第 2 步后非 Rust 第三方已有网络编程接口。
