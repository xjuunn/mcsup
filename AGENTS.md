# MCSUP 项目开发总规范

MCSUP 是 Minecraft Server 基础设施管理平台，使用 Rust Cargo Workspace 构建。

项目完整范围和各架构层职责见 `docs/architecture.md`。

本文件只保留每次开发都必须知道的内容，按需查阅 `docs/`，不要一次性全部读入。

# 最高优先级原则

开发过程中必须始终遵守以下原则。

## 1. 正确性优先

首先保证：

1. 行为正确
2. 数据安全
3. 状态一致
4. 错误可恢复
5. 测试覆盖
6. 再考虑性能优化
7. 最后考虑代码简洁性

禁止为了代码看起来简单而牺牲正确性。

## 2. 架构边界优先

任何新代码必须首先判断属于哪个架构层。不要因为当前实现方便，
就把代码放进错误的模块。

依赖只能单向向下：

```
入口 (apps/*) → service → port → domain
                                      ↑
   backend / runtime / storage / file / backup / java / provider / modkit
```

`domain` 不依赖任何模块。`service` 不依赖入口，实现层不互相依赖。完整依赖
模型见 `docs/architecture.md` 的核心依赖方向一节。

## 3. 判定逻辑收敛到领域层

项目有三个入口：CLI（含 TUI）、API（REST）、MCP。它们是消费者，不是实现者。
Web 暂不在本仓库，后续作为独立项目通过 API 接入。

业务逻辑只能写在 `domain` / `service`。所有判定必须收敛到领域层，
例如 `ServerStatus::transition`；入口只负责把领域错误映射成各自的
退出码 / HTTP 状态码 / UI 提示。

```
禁止 → 把判定逻辑写在 CLI，然后在 API 里重写一份
禁止 → Local 和 Remote 各写一套
```

判定逻辑一旦分散就会分叉，这是本项目最常见的架构腐化。

## 4. Thin Entry Point

以下模块只能负责入口和协议适配，禁止承载核心业务逻辑：

```
apps/cli    apps/server    apps/agent    apps/mcp
```

## 5. 禁止擅自操作 Git

禁止 → git add / commit / push / stash / reset / restore / checkout / clean
允许 → git status / diff / log
允许 → 报告状态，由用户决定下一步

任务完成不等于可以提交。发现暂存内容有问题时指出问题，不要修正。

任务的边界是「提交」而不是「合入」：已提交即一个任务结束。

worktree 的建立与复用：

- 当前没有独立的 worktree → 从 master 新建，禁止在主工作区改动代码。
- 当前 worktree 已有提交 → 该任务已结束，删除它，下一个任务重新从 master 新建。
- 当前 worktree 尚未提交 → 继续在其中做，不管这次的改动是不是新功能；
  一个 worktree 可以承载多次改动，提交一次即关闭。

## 开工前必须执行的判定（不可跳过）

改任何文件之前，先跑并读结果：

```
git rev-parse --show-toplevel
git worktree list
git status --short --branch
```

判定规则：`--show-toplevel` 的输出若等于 `git worktree list` 的**第一条**（主工作区），
则当前就在主工作区上，**必须先 `git worktree add` 建出独立 worktree 再动手**。

这不是建议而是硬性前置条件：判定的结果要写进回复里（例如「当前在 worktree
`.../mcsup-xxx`，分支 `feat/xxx`」），没有这句就等于没判定。主工作区路径是
`C:\Space\Projects\mcsup`，它永远不是可以开工的地方。

以下说法一律不成立，出现即为违规：

```
「这次改动很小，先在主工作区做」        → 不存在大小例外
「先把改动做出来，最后再挪去 worktree」  → 挪的过程已污染 master
「没找到现成 worktree，先直接改」        → 没找到就新建，这是唯一动作
「只改了文档 / 只改一行」              → 修改即写工作区，与行数无关
```

在主工作区看到自己的改动即为违规，**立即停止并如实报告**，不要试图用 `git
stash` / `git checkout` 掩盖——如实说明哪几个文件被动了，由用户处置。

完成后，若改动了代码，运行一次 `scripts/check.sh`，测试必须完全通过，然后提交；只改文档等非代码内容不需要跑门禁。合入 master 时不再重复运行门禁——待合入提交就是已通过门禁的同一份代码；仅当合入冲突并产生新的代码改动时，才重跑 `scripts/check.sh`。提交信息规范见
`docs/development-workflow.md` 的「提交信息规范」：标题写系统做了什么，
用项目已有的技术词，禁止拟人化与情绪化用词（如「定罪」「甩锅」「终于」）。

合入 master 必须单独取得用户同意。提交不等于同意合入，用户同意过上一个任务
也不等于同意这个任务：

```
禁止 → 提交后顺手合入 master
禁止 → 把「同意提交」当成「同意合入」
禁止 → 合入后再补发通知，让用户失去拒绝的机会
```

合入前如有冲突，先解决冲突；解决冲突改动了代码时才重跑门禁，无冲突的合入不重跑。

已提交的任务必须调用 `dev-tools` 的 `send_notification` 通知用户：

- title 写当前 worktree 的功能名
- 内容写为什么通知：已完成、需要用户确认、受阻待决策
- title 与内容都要简短

通知是完成标准的一部分，不依赖用户是否在盯着对话。调用失败时在回复中说明。

通知必须是任务的最后一个动作，且发生在合入之前。用户被通知吸引回来时，
agent 已经停止，由用户决定是否合入：

```
禁止 → 发通知后再跑 check、再改文件、再调其他工具
禁止 → 提前发通知，把真正的收尾工作留在后面
禁止 → 抢在用户决定前把 worktree 合入 master
```

发送前先把所有工作做完：代码改完、门禁跑完、提交完成、Git 状态已确认。
若发送通知后又必须做事，事后再发一次，说明这是最新状态。

用户同意合入后，完成合入必须先回到主工作区再操作，并在合入成功后立即删除该
worktree 与其构建缓存：

```
git -C <主工作区> merge <分支>
sh scripts/clean-worktrees.sh --yes   # 删除已合入 worktree，并清扫其构建缓存
git branch -d <分支>
```

`clean-worktrees.sh --yes` 只删「无未提交改动且已全部合入」的 worktree，并清扫
`.git/mcsup-build/<目录名>` 下对应的构建缓存（单个约 1–9 GB，`git worktree
remove` 不会带走）。`.githooks/post-merge` 还会在每次合入后自动清扫已删除
worktree 遗留的孤儿缓存作为兜底；钩子未安装（`core.hooksPath` 未指向 `.githooks`）
时手动跑一次 `clean-worktrees.sh --yes` 即可。

留在已合入的 worktree 里不删会持续占用磁盘。删除要独立于合入单独做，且必须在
合入成功之后：

```
禁止 → 合入后把 worktree 留着「下次接着用」        → 已提交即结束，不复用
禁止 → 合入失败 / 有冲突时仍然删除 worktree        → 先解决冲突再合入
禁止 → 为省空间在合入前删除 worktree                → 合入需要它
```

若本任务本身是在 worktree 内完成，则合入与删除由主工作区一侧执行：
在主工作区用 `git -C` 路由，不能在被删的 worktree 里删除自己。
删除前确认 `git status` 无未提交改动，有则如实报告，不强行删除。

## 6. 开发工具（MCP）

`apps/dev` 提供本机开发工具，经 MCP stdio 接入客户端。优先用它而不是自己拼命令：

| 场景 | 工具 |
| --- | --- |
| 跑质量门禁 | `run_check`（可指定 `steps`，如 `["fmt","clippy"]`；子集通过不等于门禁通过，提交前必须跑全量） |
| 编译报错 | `get_build_diagnostics`（结构化错误，比读原始输出准确） |
| 提交前自查 | `get_diff` |
| 需要用户确认 | `wait_for_user`（阻塞等待，用户写回复文件即返回） |
| 排查平台问题 | `read_system_log` |
| 任务结束 / 需要提醒 | `send_notification` |
| 定位产物 | `open_path` |

路径参数一律相对工程根。新增工具的做法见 `apps/dev/README.md`。

## 7. AI 写作规范

简洁、直接、必要。不要前言后语，不加表情符号。保留原有条文和术语，不擅自改写。

回复直击重点，不铺陈。结论先行，细节按需展开。

## 8. AI 协助开发

本项目由人写代码、AI 协助。收到用户提问时先读 `docs/ai-collaboration.md`，
按其中的类型分派执行。规则只在该文件维护，此处不复制。

## 9. CLI 耗时操作必须回显

CLI 中任何可能超过数百毫秒的步骤（网络请求、扫描、下载、解压、数据库迁移）
必须有实时进度回显，禁止静默等待。用户看不到输出会认为程序卡死。

回显要求：

- 风格统一：spinner 或进度条，单行刷新，不刷屏
- 多阶段任务每阶段切换文案，让用户知道当前在做什么
- JSON 输出模式（`--output json`）下隐藏进度，stdout 保持纯数据
- 实现放在 `apps/cli/src/progress.rs`，复用 `TaskSpinner` / `BarSink`

# 命名与目录结构

`crates` 中的库名（源码里的 crate 名）一律使用单个单词：

```
domain port backend service runtime provider storage backup file java
modkit protocol transport api auth
```

发布到 crates.io 的内层 package 名必须带 `mcsup-` 前缀，并通过 `[lib] name`
保留单词库名：

```toml
[package]
name = "mcsup-domain"        # package 名：crates.io 全局唯一
[lib]
name = "domain"              # 库名：源码仍写 use domain::
```

单词 package 名在 crates.io 已被占用，这是发布后无法更改的契约。`testkit`
只作 dev-dependency，可保持 `publish = false`。

`domain` 是领域层，包含领域模型和领域规则。禁止命名为 `core`。

`core` 是 Rust 内置 crate。任何 crate 依赖名为 `core` 的包之后，内置 `core`
会在该 crate 内被永久遮蔽。这个错误只在下游 crate 出现，因此问题会被推迟到
第一个下游 crate 编写时才暴露，且排查方向容易错误。

机理、完整禁止列表和原因见 `docs/architecture.md` 的 Workspace 架构一节。

`mod` 无法作为 crate 名称，Mod / Modpack 管理 crate 命名为 `modkit`。

`apps/` 下的包同样使用单词名，不带 `mcsup-` 前缀。它们不发布到
crates.io，不受全局命名空间约束。

可执行文件名是另一回事，必须带 `mcsup` 或 `mcsup-` 前缀，通过 `[[bin]]` 指定：

```toml
[package]
name = "cli"                 # package 名：单词名

[[bin]]
name = "mcsup"               # bin 名：用户命令
```

原因是 bin 名会进入用户 PATH，而 PATH 是全局扁平命名空间：

```
$ mcsup server start          # 用户敲 mcsup 就能 tab 补出整个家族
$ mcsup-agent --listen ...    # 看到 server / agent 无法猜到和 Minecraft 有关
```

`cargo install` 装的是 bin 名而非 package 名，所以前缀不影响安装体验。

三个标识符各有不同的唯一性范围：

| 标识符 | 唯一性范围 | 约束 |
| --- | --- | --- |
| 目录名 | 仓库内 | 单词名 |
| 库名（`[lib] name`） | Cargo workspace 内 | 单词名 |
| package 名 | crates.io / workspace 内 | 内层 `mcsup-*`，apps 单词名 |
| bin 名 | 用户 PATH | `mcsup` 或 `mcsup-*` |

完整目录结构见 `docs/architecture.md`。

当前与目标都是多 crate + `mcsup` 门面：`mcsup` 按 feature 级联重导出内层
crate，是第三方依赖的唯一入口与发布主体。内层 package 已统一命名
`mcsup-*` 并用 `[lib] name` 保留单词库名；按
`mcsup-domain → mcsup-auth → mcsup-port → mcsup-protocol → 实现层 →
mcsup-service / mcsup-backend → mcsup` 顺序发布，版本以
`workspace.version` 锁步。门面 feature、级联与发布条件见
`docs/embedding.md` 的分发形态一节。

# 代码归属与依赖方向

新代码的归属：

| 职责 | 归属 |
| --- | --- |
| 领域模型 / 领域规则 | `domain` |
| 能力 trait / Port | `port` |
| 业务编排 | `service` |
| Local / Remote 执行位置抽象 | `backend` |
| 运行 Minecraft / Process / JVM | `runtime` |
| Java | `java` |
| 外部 API / 下载 / 第三方资源 | `provider` |
| 数据库 / 元数据 | `storage` |
| 文件系统 / 文件传输 | `file` |
| Backup / CAS / Snapshot / Restore | `backup` |
| Mod / Modpack | `modkit` |
| RPC Message | `protocol` |
| RPC / gRPC | `transport` |
| REST DTO / OpenAPI | `api` |
| Authentication / Authorization | `auth` |
| CLI | `apps/cli` |
| HTTP / REST / WebSocket Server | `apps/server` |
| Remote Agent | `apps/agent` |
| TUI（CLI 入口的一部分） | `apps/cli` |
| MCP | `apps/mcp` |
| Browser UI（独立项目，不在本仓库） | 通过 `apps/server` 的 API 接入 |
| 开发工具 | `apps/dev` |
| Benchmark | `apps/bench` |
| 测试基础设施（dev-only） | `crates/testkit` |

依赖方向：

```
apps → service → port → domain
                     ↑
            实现层实现 port 并依赖 domain
```

`domain` 不得依赖本仓库任何其他模块。`apps` 是并行入口，不允许互相
Cargo 依赖。`service` 不直接依赖任何具体实现模块，实现层之间也不互相依赖
（`backend` 作为执行位置聚合器是唯一例外，见 `docs/architecture.md`）。

Local / Remote 必须共享同一套业务逻辑，差异只体现在 Backend 实现里。
Backend 只回答「在哪里执行」，不回答「能不能执行」——后者属于领域层判定。

上表名称即 crate / 模块名，归属不随形态变化。多 crate 以 `mcsup` 为门面：
门面按 feature 级联重导出内层（`file` / `provider` → `port` → `domain`），
第三方经门面按 feature 选能力；`apps/cli` 已改走门面，装配统一经门面
`bootstrap` 组合根（`McsupBuilder`），CLI 不再手工拼装服务。
方案、代价与发布条件见 `docs/embedding.md`。

以下行为禁止：

```
为了方便 → 把业务逻辑放 CLI
为了方便 → HTTP Handler 直接访问数据库
为了方便 → 前端直接访问内部 API
为了方便 → Local / Remote 写两套业务逻辑
为了方便 → Agent 复制 Service
为了方便 → 创建全局状态
为了方便 → Arc<Mutex<Everything>>
为了方便 → unwrap()
为了方便 → clone 大量数据
```

# 公共 API 与 feature 兼容

`mcsup` 门面是唯一稳定承诺面；内层 crate 随门面锁步发布，不单独承诺稳定。
非 pub 实现与私有模块可自由重构，但经门面可达的公共项属于公共 API。

- 公共 API 与 feature 变更遵守 `docs/embedding.md` 的「API 兼容与版本策略」。
- 优先只增不改：需要扩展的函数用选项结构体 + `#[non_exhaustive]`；
  需要宿主实现的 trait 新增方法给默认实现；新 API 不暴露第三方类型。
- 存量公开类型（已发布、未标 `#[non_exhaustive]` 或带公共字段 / 第三方类型）
  按「存量类型的兼容冻结」处理：不改字段、不补属性、不删变体；需要调整只
  发生在升 minor / major 的破坏窗口。
- 破坏性变更先加 `#[deprecated]` 薄包装，至少跨一个 minor 周期；删除只能在
  major（0.x 时 minor），并写 CHANGELOG 迁移说明。
- 同一 major（0.x 同一 minor）内：封闭处置型枚举不加变体、MSRV 不抬高、
  feature 只增不删（旧名留别名）、`default` 保持为空；每个 feature 单独启用
  时其公共 API 引用的类型必须都能经门面命名。
- 版本经 `scripts/bump-version.sh` 锁步推进；feature / 级联 / MSRV 契约检查
  `scripts/check-api-contract.sh` 在本地门禁，semver 检查
  `scripts/check-semver.sh` 放在 CI 与发布流程。

# 详细规范索引

| 文件 | 内容 | 何时读 |
| --- | --- | --- |
| `docs/architecture.md` | 项目范围；目录结构；各架构层职责、边界和领域模型；Domain Event、状态机；依赖模型 | 判断某段代码属于哪个层、某个类型该放在哪个模块时 |
| `docs/embedding.md` | 第三方启动器集成方式；Port/Adapter 能力注入；公开 API 约束；API 兼容与版本策略；Feature 契约；CLI 机器契约；crates.io 分发形态和 Feature 矩阵 | 设计库对外接口、改动公开 API 或 feature、实现能力注入、处理发布与打包时 |
| `docs/development-workflow.md` | 开发流程、代码质量门禁、完成标准、任务交付流程、提交信息规范 | 规划一次开发任务、判断任务是否完成、规范提交信息时 |
| `docs/tui.md` | TUI 设计：模式、键位、页面菜单、鼠标点击能力要求（新功能必须接入点击并适配界面）、快捷键架构 | 设计、实现或调整 TUI 键位与交互时 |
| `docs/principles.md` | 最终开发原则、Agent 最终行为准则 | 判断某个设计取舍是否合理时 |
| `docs/rust-standards.md` | 设计模式、Rust 开发规范、错误处理、日志、代码风格 | 写实现代码、定义错误类型、打日志时 |
| `docs/testing.md` | 四层测试架构、七道门禁、`testkit`、AI 测试硬性约束、测试矩阵、测试优先级、性能测试 | 设计测试、评估测试覆盖时 |
| `docs/concurrency-performance.md` | 并发设计、性能原则、资源生命周期、Cancellation、Timeout、网络设计 | 涉及并发、性能、IO、任务取消时 |
| `docs/reliability-security.md` | 安全、路径安全、数据库设计、配置设计、API Compatibility、向后兼容、可观测性 | 处理用户输入、密钥、配置、协议兼容时 |
| `docs/code-design.md` | God Object、God Trait、依赖管理、跨平台 | 设计模块接口、引入依赖、处理平台差异时 |
| `docs/engineering-discipline.md` | 创建模块的时机、无意义重构、发现架构问题时的处理、架构修改规则 | 新建模块、改动已有代码、遇到设计缺陷时 |
| `docs/ai-collaboration.md` | AI 协助开发细则：方案类 / 代码类 / 审查类的对应流程 | 收到用户提问时 |
| `docs/cli-commands.md` | CLI 子命令设计：`workspace`；`server` 及其 `backup` / `mod`；`modpack` / `java` / `remote` 用法表 | 设计或查询子命令时 |
| `docs/remote.md` | 远程管理：身份路由、`remote serve` / `connect`、来源过滤、只读镜像缓存、安全与实施阶段 | 设计或实现远程连接、来源过滤、agent 与 transport 时 |
| `docs/remote-progress.md` | 远程管理实施记录：各阶段完成情况、已确认的设计取舍、逐阶段待办 | 继续做远程功能、确认做到哪一步时 |
| `docs/workspace.md` | 平台与工作目录布局、命名、身份与移动、init 判空与恢复、统一注册表语义 | 设计存储布局、实现 workspace / init、改动 create 落点、处理路径身份时 |
| `docs/plugins.md` | 平台插件：分层落位、运行模型、帧协议、能力模型、manifest / descriptor、契约组合、Web 投影、SDK、安装与市场审核、阶段与验收 | 设计或实现插件、宿主、SDK、插件界面时 |
| `docs/plugins-testing.md` | 插件测试规范：测试分层与所有权、用例 ID、需求追踪矩阵、conformance 格式、fixture 行为、覆盖率门禁、里程碑验收 | 实现或验收插件、宿主、SDK、Web 投影，或补测试用例时 |
| `docs/sdk-design.md` | 插件 SDK 风格规约：单一内核与三层架构、Builder / Hooks 边界、类型安全支点、多语言策略、禁止项 | 设计或实现任何语言的插件 SDK、新增 Builder / Hook / 预设时 |

新增代码时的判断顺序：

```
1. 先读本文件的一 ~ 三
2. 用「代码归属与依赖方向」的归属表确定它属于哪个模块
3. 再按上表读取对应 docs/ 文件的细则
4. 改动了代码后执行 scripts/check.sh
```

# 代码质量门禁

改动代码后执行；只改文档等非代码内容不需要：

```
scripts/check.sh
```

它依次运行 architecture / api-contract / fmt / fmt (fuzz) / check / clippy / test /
e2e / doc / sdk / feature powerset / deny。fmt 只检查不修改；deny 缺 cargo-deny 时
静默跳过；其余任一失败即中止并报出步骤名。

本地提交由 `.githooks/pre-commit` 先对本次提交的 Rust 文件运行 `cargo fmt`
并重新暂存；有代码改动时再执行 `scripts/check.sh`。CI 相反：格式化未通过直接报错，不自动
格式化。提交前检查表见 `docs/development-workflow.md`。
