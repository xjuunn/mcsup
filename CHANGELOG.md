# 变更记录

格式参考 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，
版本号遵循 [语义化版本](https://semver.org/lang/zh-CN/)。

## [未发布]

### 新增

- `protocol::action`：动作目录。每个可执行操作登记稳定标识、所需权限、风险等级
  与断线重试安全性；远端帧的 `required_permission` / `is_retry_safe` /
  `operation` 改为从目录取，`Request::spec` 的 `match` 无兜底分支，新增帧漏
  登记即编译失败。目录覆盖全部远端帧与本地写操作（起停重启、改配置、`server
  mod` 的安装 / 更新 / 停用 / 移除 / 修复），标识一经发布禁止改名。
- 门面 `kit` feature：`crates/mcsup/src/kit` 提供任务级接口（`Mcsup::kit`）。
  任务按领域分挂在访问器上——`kit.servers()`（建服、整合包开服、整合包装已有
  服务器、装核心、起停重启查状态、删服）、`kit.backups()`（建、列、校验、恢复、
  删除、保留策略清理）、`kit.content()`（安装、更新、移除）、`kit.java()`
  （安装、列出运行时）、`kit.workspaces()`（工作目录初始化）；`Kit` 本身只
  持有默认策略与 `core()` 逃生口，`KitConfig` 仍在五个领域间共享。
  `servers().create` 一次完成取回清单（整合包）、建目录、入库、装核心与
  （可选）起服；`servers().install_modpack` 把整合包装到已有服务器，是建服
  中途失败后的重试入口；`content().install` / `content().update` 的 `dry_run`
  只出计划。配置分三层（单次覆盖 > `KitConfig` > 默认值），默认不代接受
  EULA、不自动起服、不默认安装 Java 大版本。
- `crates/mcsup/examples/kit.rs`：kit 全流程使用示例（随 `kit` feature 编译）。
- `Mcsup::has_external_supervisor`：装配时记录宿主是否注入了 supervisor /
  backend，任务级接口据此决定 `supervisor_exe` 是否必填。
- `apps/bench`：CAS 读写、目录扫描、快照清单编解码的 criterion 基准。
- `fuzz/`：`parse_rel_path`、`parse_snapshot_id`、`parse_content_hash` 三个
  fuzz 目标，以及 CI 的 `fuzz`（G7）与 `coverage`（G5）job。
- `service::ConfigDocumentError`：整份配置文本的解析错误改为结构化类型。
- `domain::server::launch::installer_args_files`：Forge / NeoForge 启动参数文件
  的布局判定收敛到领域层，`service` 与 `runtime` 共用。
- `RetentionInput`：保留策略的冲突判定进领域层。
- `BackupErrorKind::RestoreCancelled`：恢复过程可被协作取消。
- `CredentialError::LockBusy`：凭证库并发访问不再互相覆盖。
- 插件系统：常驻宿主进程按需拉起插件子进程，走带帧的 JSON 管道协议
  （`welcome` / `call` / `result` / `event` / `chunk` / `shutdown`），`op` 输入
  按 descriptor 的 schema 校验、超时取 descriptor 声明的 `timeout_ms`。能力
  授权、撤销列表、审计三件套决定插件能做什么；中高风险能力未确认时记录落
  `pending_approval` 且 `enabled=false`。
- `service::plugin` 与 CLI 的 `plugin` 子命令族：安装 / 升级 / 版本切换 / 回滚 /
  卸载 / 启停 / 状态 / 日志 / 调用 / 配置 / 授权 / 封禁 / 隔离 / `verify` /
  `doctor` / `revocations`。安装来源覆盖本地目录、URL 与 GitHub 仓库归档
  （裸链接直装），摘要不匹配即拒绝。
- `mcsup-plugin publish`（TypeScript SDK）：一条命令把产物发布成用户可直接装
  的 GitHub 来源。构建后用临时索引（`GIT_INDEX_FILE` / `GIT_WORK_TREE` /
  `GIT_DIR`）把 `<out>` 写成只含产物的一次提交，再推到 `origin/dist`，不切
  分支、不动工作区与暂存区；`--branch` / `--remote` / `--message` /
  `--no-build` / `--dry-run`。用户装
  `mcsup plugin install https://github.com/<owner>/<repo>/tree/dist` 即可。
- descriptor `schema 3` 的 `bind.servers`：插件声明从哪些配置路径读服务器名，
  服务器 `start` / `stop` / `restart` 时先启停插件，多台服务器中任一在运行就
  保持插件；没有服务器使用时由常驻看门狗收掉，控制台内、游戏内与崩溃停止
  都走同一条收尾路径。
- descriptor `schema 4` 的 `setup.fields[].when`：安装向导可按已填答案条件提问，
  `path` + `includes`（字符串列表包含）或 `equals`（值相等）二选一，只能依赖
  排在前面的 setup 字段。用于「选了哪个平台才问谁的凭据」：没选 `qq` 就不问
  QQ AppID/ClientSecret，条件不成立的字段既不提问也不计入 `missing`。
  `DESCRIPTOR_SCHEMA_VERSION` 随之升到 4（仍接受 1 / 2 / 3 的旧产物）。
  TypeScript SDK 同步支持 `SetupFieldSpec.when`，在构建期校验 `path` 非空、
  `includes` / `equals` 只能声明其一。
- 安装向导的交互式 setup 字段支持一次登录回填多个配置项：宿主经
  `MCSUP_SETUP_FIELDS` 列出允许路径，插件以 JSON 对象写入密钥文件；二维码等
  界面经 `MCSUP_SETUP_UI_FILE` 事件交给宿主居中渲染，插件不必处理终端宽度与
  深色主题。未设置这些变量的旧宿主保持单字符串协议。
  TypeScript SDK 的 `SetupInteractiveContext` 增加 `fields`，处理函数可返回
  `string` 或路径 → 值的对象。
- TypeScript 插件 SDK（`sdks/typescript`，包名 `mcsup-plugin`）：握手、op 调用、
  流式返回、事件订阅、配置与密钥、`ctx.contract.call` 与严格帧解码层，附
  conformance 用例与宿主实现互校。
- `docs/plugins.md`：插件契约主文档（manifest / descriptor、能力风险与授权、
  帧协议与限额、安装流水线与回滚、CLI 契约）；`docs/plugins-testing.md` 给出
  可映射到测试的用例编号。
- TypeScript SDK 的 `Builder.config(schema)`：把 config schema 绑到 op 片段上，
  `run` 里的 `ctx.config` 才有推导类型（`docs/sdk-design.md` §6.1）。
- 插件可读取宿主界面语言：`welcome` 新增 `locale`（`zh` / `en`，旧宿主缺失时
  按 `en`），TypeScript SDK 以 `ctx.locale` / `ctx.hostVersion` 暴露，并提供
  `pickLocale(ctx.locale, zh, en)`。
- TypeScript SDK 的 `ctx.storage` 便捷门面（声明 `storage:kv` 时出现）：
  `json` / `text` / `counter` / `cursor` / `cache` 直接落在统一 KV 上，底层仍
  是 `ctx["storage:kv"]`；工具集补 `kvText`。

### 变更

- 公共 API 与 feature 兼容规则写入 `docs/embedding.md` 的「API 兼容与版本
  策略」：稳定承诺只覆盖 `mcsup` 门面，同一 major（0.x 同一 minor）内优先
  只增不改、破坏性变更走 `#[deprecated]` 包装与 CHANGELOG 迁移说明，feature
  只增不删，MSRV 不抬高；`AGENTS.md`、`CONTRIBUTING.md` 与开发流程完成标准
  同步加入对应检查项。
- 补齐门面 `backend` feature 级联：`backend` 的远端公共 API 签名引用
  `protocol` / `transport` / `runtime` / `backup` 类型，只启用 `backend` 时
  下游现在可经门面命名它们；`kit` 同步级联 `plugin`，`docs/embedding.md` 的
  Feature 矩阵按实际清单更新。存量未 `#[non_exhaustive]` / 含公共字段或第三方
  类型的公开 API 明确为「兼容冻结」，只在下一个破坏窗口调整。
- 新增 `scripts/check-api-contract.sh` 与 `scripts/check-semver.sh`：前者对比
  最近发布 tag 校验门面 feature 名、`default` 与 workspace MSRV 并检查破坏性
  变更的版本边界，已接入 `scripts/check.sh` 的 `api-contract` 步骤；后者运行
  `cargo semver-checks` 校验 `mcsup` 自身声明的公共项（支持 `--baseline`）。
  CI `api` job 已纳入 `required`，与 `publish.yml` 预检接入两项检查，并先执行
  `check-architecture.sh` 与全量编译；semver 工具改用预编译安装动作以缩短 CI。
  新增 `crates/mcsup/tests/facade_surface.rs` 在 feature powerset 下验证
  `backend` / `kit` / `remote` 单 feature 公共签名类型可命名。
- `provider::curseforge` 重导出 `ModSearch`，命令搜索公开类型不再只能经内部
  模块路径命名；`testkit` 的故障 builder 从 glob 重导出改为显式导出四个
  supervisor 函数。
- `scripts/check-api-contract.sh` 增加 feature 级联扩张检测：相对基线移除级联
  条目允许，新增条目按破坏性变更拦截，仅放行登记的 `backend` 兼容修复精确集合；
  新增 `scripts/test-api-contract.sh` 用临时仓库覆盖 11 个通过与失败用例，并
  接入 `scripts/check.sh` 的 `api-contract` 步骤。
- 补齐 `crates/mcsup/tests/facade_surface.rs`：在 feature powerset 下覆盖全部
  feature 根模块与 `backend` / `kit` / `remote` 公共签名类型；同步 Feature 矩阵、
  组合 feature 校验说明、CI 默认 job 与门禁步骤列表等 API 兼容文档。
- 收紧门面 `kit` 级联：移除已被 `bootstrap` 传递拉入的重复 `plugin` 条目，
  依赖闭包保持不变。
- 契约检查基线改为当前分支可达的最新 `v*` tag（`git tag --merged HEAD`），
  `check-api-contract.sh` 拦截当前版本低于基线的回归；`check-semver.sh` 同步
  基线选择，避免引用未合入分支上的 tag。`check-api-contract.sh` 同时校验
  `Cargo.toml` / `clippy.toml` / `test.yml` 三处 MSRV 一致。
- `RemoteBackupPort::update_label` 增加默认实现：旧后端无需补实现即可保持源码
  兼容，调用未实现该方法的实现时返回 `RemoteBackupError::Invalid`。
- TUI 全局模态弹窗统一按键：普通确认与多选确认使用 `y` 确认、`n` 取消当前操作、
  `Esc` 关闭弹窗并取消全部操作，需要输入文本确认等特殊场景才用 `Enter` 确认；表单
  保存改为 `y`，移除 `Ctrl+S` 确认/保存；Checklist 仅用空格切换勾选（`a` 全选、
  `A`/`N` 全不选），不再用 `h`/`l`/`x` 切换。
- TUI 已停用 Mod 启用前检查缺失的已停用依赖（递归）与已停用依赖方，存在时弹出默认
  全选的多选确认：`y` 只启用目标 Mod 与勾选项，`n` 放弃启用且不做任何操作，`Esc`
  关闭弹窗；取消勾选的 Mod 保持停用。
- TUI 远端连接支持 SSH 目标 `user@host`：复用本机 SSH 免交互登录建立隧道，配对码可
  留空并直接使用 SSH 握手提供的配对码，按 `RemoteVia::Ssh` 保存记录。
- TUI 支持删除远端工作区：按工作区选择器的来源路由到对应远端成员执行注销或连同
  磁盘目录删除，并刷新镜像缓存。
- TUI 工作区初始化支持选择来源（本地或已配对远端），远端经对端 `WorkspaceInit`
  初始化并填写对端目录路径；`server link` 表单增加目标工作区选择，可按远端工作区
  经对端 `ServerLink` 注册目录。
- TUI 远端工作区初始化 / 目录链接 / 删除改为后台任务执行，完成后经消息通道回填
  提示并刷新工作区，避免阻塞事件循环。
- TUI 服务设置按目标服务器来源路由：远端服务器经对端 `SettingsSet` 保存设置
  （远端暂不支持清空设置时明确报错）；远端服务器进入 Mod 页时明确提示协议未覆盖
  远端 Mod 管理，不再误调用本地 Mod 服务。
- TUI 建服 / 安装整合包先选择目标工作区（本地与远端工作区统一列出；当前工作区
  置顶）；Modrinth 整合包搜索支持分页（每页 20 条），结果末尾提供上一页 / 下一页
  导航项并支持 `PgUp` / `PgDn` 与 `[` / `]` 翻页，分页列表首尾不循环。选择远端
  工作区时，普通服务器与 Modrinth 整合包直接通过对端协议在远端创建并安装。
- 交互式 setup 可回填的路径从「交互式字段」放宽到「交互式字段 + 未作为 setup
  字段提问的 config 字符串叶子」：扫码登录顺带返回的服务端基址等值直接写入
  配置，不会作为 setup 字段单独提问，能自动获取的值不再要求用户手填；普通
  setup 字段仍在向导里提问，插件不能借一次登录跳过。终端二维码改用纠错等级
  L、静默区缩到 2 模块，不再铺满整屏白底；画不出时回退成可点开的链接。
- 插件安装的 GitHub 来源改为**仓库归档直装**，`--git` 与仓库根的
  `mcsup-plugin.json` 索引一并移除：用户粘一个裸链接
  （`https://github.com/<owner>/<repo>`，可带 `/tree/<ref>` 指定产物分支）即可，
  安装器把引用解析成 commit（`api.github.com` 优先，`commits/<ref>.atom` 兜底）
  后下载 `codeload.github.com/.../zip/<commit>`，不再要求本机装 git，作者也不
  必维护索引与 Release 资产——产物提交进仓库就是发布。`--ref` 现在只配 GitHub
  链接，作用是钉住分支 / tag / commit。
- 安装记录里的 GitHub 来源存**用户请求的引用**而不是解析出来的 commit：存
  commit 会丢掉分支名，作者把产物放 `dist` 分支时 `update` 就跟不动了。
- `plugin remove` 默认连配置与数据一起删：产物、记录、日志与
  `plugin-data/<id>/`（配置、密钥、键值）同时消失，卸载不再在盘上留一份过期
  配置。要重装后接着用同一份配置与键值走 `--keep-data`，`--keep-secrets` 连
  密钥一起留（隐含 `--keep-data`）。`--purge` 随之取消——它已是默认行为。
- `plugin remove` 不再要求先手动 `disable`：启用中的插件在一次确认里「禁用并
  移除」。交互下问一次（启用中问「禁用并移除」，已停用问「移除」），默认答
  「否」；无法弹出确认框（管道 / `--output json`）时必须显式 `--yes`，否则
  按用法错误退出 2，不因「没人回答」就当同意删数据。
- `plugin install` / `update` 完成不再提示「绑定的服务器都没在运行，已跳过
  启动」：绑定插件的生命周期归服务器，装完不启动、等 `server start` 拉起是
  常态。显式 `plugin start` / `restart` / `setup` 被挡下时仍会说明原因。
- 下载分段阈值下调：`MIN_SEGMENTED_SIZE` 由 8 MiB 降到 2 MiB，单段由 2 MiB
  降到 1 MiB。跨境 CDN 单连接只有 20–45 KiB/s，5–8 MiB 的中等文件原本只能
  单流、构成下载尾部最慢的一段；现在至少切 4 段并发拉取。
- 整合包布置跳过 overrides 里的 `saves/` 存档：存档是客户端世界，不是服务端
  部署目标，随包携带时常是最大单项。其余 overrides 的解压总量上限由 1 GiB
  提到 4 GiB；超限时按单文件 / 总量给出体积与处置建议，不再只报一句
  `exceeds the extraction limit`。
- 发布形态：内层 crate 的 package 名统一为 `mcsup-*`，用 `[lib] name` 保留
  单词库名；发布顺序、版本锁步与 `scripts/bump-version.sh` 一并覆盖内层
  互依的 `version` 字面量。发布 workflow 改为按依赖拓扑序单 job 执行。
- 公开枚举默认加 `#[non_exhaustive]`；处置型枚举（`StopOutcome`、
  `RestoreTarget`、`UpdateDecision`、`Risk`、`Origin` 等）保持封闭，新增
  变体必须逐处更新线上词表与入口映射。
- CLI 的 `remote connect` / `reconnect` / `disconnect` 增加网络阶段回显。
- 远端协议错误词表新增 `failure` / `cancelled`（加性变更，不升协议版本）。
- 远端备份帧的载荷由完整快照清单改为摘要（`WireSnapshotSummary`：元数据 +
  清单规模）：完整清单随文件数线性增长，一页 20 份 5000 文件的快照达 14 MB，
  超出单帧上限。`REMOTE_PROTOCOL_VERSION` 升到 3。
- 备份 mtime 精度由秒改为纳秒，避免同秒同大小改写命中复用。
- CLI 的 JSON 输出（doctor / workspace doctor / settings）固定英文文案，
  不随 `--lang` 或平台 locale 变化。

- CLI 的远端装配改经 `McsupBuilder`，不再手拼第二套组合根。
- 库侧不再读取 `MCSUP_CREDENTIAL_STORE` 环境变量：改由入口调用
  `CredentialVault::open_with`。
- 库侧错误文案改为英文短语 + `kind()`，中文本地化由入口负责。
- `apps/agent` 补齐参数解析测试。

### 修复

- 大整合包安装报 `Too many open files`：macOS 的登录会话把 `RLIMIT_NOFILE` 软上限
  压到 256，而一次安装的在途连接峰值远超此数；配额耗尽时 `connect` 与 DNS 解析
  都会失败，报成 `Too many open files` 或伪装的 DNS 错误。组合根在构造任何客户端
  之前把软上限抬到硬上限（失败静默退回原配额）；`provider::http` 同时增加进程级
  连接闸门，服务器安装、Java 运行时与 Modrinth CDN 共用同一份配额（随
  `download-inflight`，缺省 256），响应体读完才归还。
- 整合包布置「快下完了却整段卡死」：低于分段阈值的文件只能单流，而批量并发（缺省
  24）就是这类文件**总连接数**的上限，256 的在途名额大半闲置。跨境单连接被压到约
  4 KiB/s 且频繁整段停滞时，整批吞吐被钉在 `24 × 单连接速率 ≈ 90 KB/s`，24 条连接
  同时静默即进度条完全冻住（实测 370 MB / 91.77 KB/s、ETA 不再变化）。`MIN_SEGMENTED_SIZE`
  由 512 KiB 降到 64 KiB、分片下限由 64 KiB 降到 32 KiB：这一档的文件也分段，各片
  各占一条连接，在途总数才顶得到上限、慢连接看门狗也才对它们生效。实测真实整合包
  64 KiB–2 MiB 的尾部一批从单流 127 KiB/s、最长 25 s 无进展，变为 491–545 KiB/s、
  最长仅 3 s。
- 插件配置的「默认值打底」会给非必填对象凭空造出片段：`qq` / `telegram` 这类
  可选平台的子字段有默认值，于是 `config get` 与写配置的校验都会带上一个缺
  凭据的片段，任何 `config set` 都被 `config.qq.appId: required field is missing`
  拒绝——只用 Telegram 的插件因此装不上。现在 `defaults()` 只展开父级
  `required` 列出的对象与显式声明了 `default` 的对象，可选片段保持缺席。
- 安装记录的来源文本「写得进去、读不出来」：provider 曾写
  `git:<url>@<commit>`，CLI 却按 `git:<url>|<rev>` 解析，于是所有 git 来源的
  `plugin update` 都报 `git sources require --ref`。格式定义收口到
  `domain::plugin::source::PluginSource` 的 `Display` / `parse_record`，写入与
  读取共用同一份代码；旧记录仍能识别（GitHub 裸仓库映射成 GitHub 来源，其余
  报「旧 git 来源不再支持，请重装」）。
- 插件下载的阻塞 HTTP 客户端没装 rustls crypto provider：`rustls-no-provider`
  下 reqwest 会在内部线程直接 panic（`No rustls crypto provider is configured`）。
  `--url` 与 GitHub 归档两条路都走这段代码，现在统一在构造客户端前装一次。
- `plugin install` / `plugin update` 的向导被用户取消后仍留下禁用记录：取消现
  等价于没有安装。全新安装删记录与产物、保留 `plugin-data`（不含密钥）与日
  志；升级恢复安装前记录并重启原本在跑的旧版本。取消静默退出（130），不再
  打印 `读取输入: Operation was canceled`。

- 插件宿主跟随当前构建：`ensure()` 连上宿主后先做一次 `identity` 控制握手，把
  宿主启动时记下的构建标识（版本 / 可执行文件路径 / 大小 / mtime）与当前可执行
  文件比对，不一致就顶掉旧宿主、拉起当前构建，并按绑定门禁恢复它原先在跑的插件
  （绑定服务器都停着的不恢复）。此前只判断「端点连得上」：宿主是常驻进程，重新
  编译 / `cargo install` / 升级安装包之后，旧进程继续执行启动时那份镜像里的
  代码，升级后所有插件操作都静默落在旧代码上——表现为「服务器停了插件不停」这
  类已经修好的缺陷又出现，而命令行侧看不出任何异常。三类不一致分别报
  `VersionMismatch` / `DifferentExe` / `BinaryReplaced`，元数据缺失一律判一致
  （不误杀宿主）；认不出 `identity` 的宿主按旧构建处理。
- `docs/plugins.md` §4.7 的生命周期描述按实现改正：宿主不空闲自退，只在收到
  `shutdown` 帧时退出，空闲回收只作用于非 resident 插件的会话。
- manifest 的 `schema` 改为范围校验（`1..=MANIFEST_SCHEMA_VERSION`），与
  descriptor 一致。此前是相等校验：宿主把 `MANIFEST_SCHEMA_VERSION` 升到 2、
  新增一个字段，所有 `schema: 1` 的已发布插件会被新宿主一并拒装。现在旧产物
  继续装得上，新增字段按默认值退化成「未声明」。`UnsupportedSchema` 的错误
  文案同时改为 `host supports 1..=N`。
- descriptor 的校验只在必要时做一次：按「路径 + 大小 + mtime」缓存校验结果，
  调用入口不再每次 `call` / `stream` 都重新读盘并解析一份 ≤256 KiB 的 JSON；
  启动插件前先校验一次，产物不合法在启动这一步报可读错误，而不是拉起进程后
  每个 op 各自 `internal` 失败一次。产物被换掉（升级换版本目录、原地重写）时
  指纹变化，缓存自动失效。
- TypeScript SDK 的 descriptor / schema 限值改由生成契约提供：`MAX_SCHEMA_DEPTH`
  等 12 个常量随 `contracts/v1.ts` 从 `domain::plugin::descriptor` 生成，
  `src/validate.ts` 不再手抄一份。此前宿主改一个限值，SDK 会在构建期放行、
  等安装期才被拒。
- `docs/sdk-design.md` 的示例按真实 API 改正：Builder 片段回填到
  `queries` / `actions` / `streams`（不是不存在的 `ops`）、`ctx.sessionId`
  取代不存在的 `ctx.state`、`ctx.log.info(...)` 取代 `ctx.log(...)`、
  生命周期键 `onStart` 取代 `start`、`ctx["console:read"]` 取代 `ctx.console`。
  改正后的片段已按 SDK 类型实测通过。
- `docs/plugins.md` 的常量表按实现更新：`DESCRIPTOR_SCHEMA_VERSION` 早已因
  `setup`（2）与 `bind`（3）升到 3，文档仍写 1；manifest 的 `schema` 行改写成
  范围语义；§14.3 补「schema 范围接受 + 未知顶层字段拒绝 + 收紧校验视同破坏性
  变更」三条演进规则。
- TypeScript SDK 的构建产物自带运行时依赖：`mcsup-plugin build` 把生产依赖整棵
  vendor 进 `<out>/node_modules`——`dependencies` 声明的包、`mcsup-plugin` 自身、
  能解析到的 `peerDependencies`（如 `zod`）及其传递依赖，`devDependencies` 不进
  产物。此前产物只有 `dist/` 与启动器，装到宿主目录后 `import "mcsup-plugin"`
  解析不到任何东西，进程以 `ERR_MODULE_NOT_FOUND` 退出，宿主只看到
  `handshake_timeout`。拷入时把符号链接展开成实体文件（`fs.cpSync` 的
  `dereference` 在 Node 24 上对文件链接不生效），宿主的产物校验会拒绝链接。
- TypeScript SDK 的 `ctx.config` 不再丢类型：op 片段按 `config` schema 推导
  `ctx.config`，Builder 用 `.config(schema)` 绑定（必须是 `definePlugin` 的同一个
  schema 对象，绑错在装配时报错）。此前 `config` 已声明、`run` 里 `ctx.config`
  仍是 `unknown`（`TS18046`），只能手写断言。
- 未声明 `.output()` 的 op 不再必然运行期失败：descriptor 仍落空 object 占位
  （`docs/plugins.md` §11.2 要求该字段必填），但运行期跳过输出校验，返回
  `undefined` 回 `{}`；流式 op 的分块校验同此。此前任何返回对象都被判成
  `internal: op … returned an invalid output: ✖ Unrecognized key`。
- 插件安装失败不再留下无人引用的版本目录：目录存在但记录不指向该版本时（上次
  升级在该版本上启动失败）先删再装，同一版本不再永远报 already exists；
  `restore_after_failed_start` 回滚后也删掉起不来的版本目录，`update` 不再留下
  「装着装不回来、回滚又没目标」的版本。
- `plugin grant` / `plugin revoke` / `plugin status` 等命令的 id 与能力名解析
  错误不再中英各来一行：文案随 `--lang` 只出一种语言，可用能力清单与保留名提示
  同样本地化，退出码仍是 2。
- 撤销列表的权限检查结果不再被丢弃：`load_revocation_list` 把
  `check_permissions` 的错误传播出去，权限过宽的撤销列表不再照常加载。
- 批量下载的进度记账改为按单文件高水位：分段重试退款、换源或「分段回退单流」
  从 0 重来时，重传的字节不再重复计入，进度条不再显示超过总量的数字
  （实测 `88.93 MiB/88.41 MiB`），速度也不会虚高。单文件以清单声明大小封顶。
- 整合包第二阶段（清单哈希过期后回源重下）不再向整包进度条汇报，避免位置
  从整包口径被改写成单文件口径而倒退。
- 整合包布置的进度文案不再预写文件数：仅客户端模组要等上游元数据返回后才剔除，
  提前报数会与结束后的实际数量不一致。
- 远端帧改为两阶段解码：先校验版本再解帧体，未知 `op` 的新版本帧不再被
  误报成 JSON 非法；出站帧同样受 8 MiB 上限约束，避免写出半帧。
- 远端日志尾部与增量读取增加行数 / 字节双上限，格式正确的请求无法再让
  agent 把任意大的日志读进内存；回复在封帧前按序列化字节裁剪（保留最新行），
  避免 `MAX_LOG_TAIL_BYTES` 与 `MAX_FRAME_BYTES` 同为 8 MiB、JSON 转义后必然
  超出出站上限。
- 安装器输出缓冲有上限：未换行的长行按 4 KiB 分段交出，原始输出只保留末尾
  256 KiB，刷屏的安装器不再让 agent 常驻数 GB。
- CAS 去重命中现在校验对象大小，截断对象报 `Corrupt` 而不是继续复用；
  对象落盘后同步父目录，掉电不再出现「文件在、目录项不在」。
- `.mrpack` overrides 解压增加单文件 256 MiB 与总量 1 GiB 上限，超限删除
  半成品并报错。
- HTTP 客户端限制重定向：只跟随 HTTP(S)、禁止 HTTPS 降级到 HTTP、最多 5 跳，
  并在发起请求前校验 URL scheme。
- Java 归档下载改用上游声明的哈希校验（`checksum` / `sha256_hash`），按摘要
  长度识别 SHA-256 / SHA-1，识别不出时退回只校验大小。
- `storage::load_state` 对非 Java 集合也拿 `JAVA_STATE_VERSION` 比对，导致
  工作区状态恒被判为损坏。
- `restore --to` 失败时会在目标路径留下半个目录；改为暂存后 rename。
- CAS 读取与 snapshot 会话落盘缺少 fsync / 原子替换，掉电可能得到空文件。
- IPC 客户端与服务端缺少收发超时，对端不响应时无限等待。
- `rel_dir` 写入未校验，越界路径可把服务器目录指到工作区外。
- `async-executor` 升级到 1.14.1（1.14.0 已 yanked）。
- 整合包下载并发缺省值调高：单连接被 Fastly CDN 限速在约 45 KiB/s、聚合吞吐随
  在途连接数近似线性增长，旧的缺省（批量 8 / 分段 24 / 在途 48）把 109 文件 /
  594 MiB 的整合包压在约 1.4 MiB/s；新缺省（批量 24 / 分段 128 / 在途 256）实测
  约 8 MiB/s，「取回整合包」单文件由 24 段约 1.0 MiB/s 提到 128 段约 7.5 MiB/s。
  同时已知大小且低于分段阈值的小文件不再先发 HEAD 探测。
- 整合包布置按体积降序下载（大文件优先，LPT 调度）：改掉此前按清单原始顺序
  下载时大文件拖尾、在途连接数一路衰减导致的「越下越慢」，同时缩短整批完成时间。
- 插件写路径改独立写线程 + `ack` 确认：Windows 命名管道不支持写超时，原先一次
  阻塞写会把整个会话卡死。
- 插件帧上限 1 MiB → 24 MiB，且先序列化再判超限：原来超限时半帧已经写出，对端
  只能看到损坏的帧；`result` 帧超限改发 `limit_exceeded` 错误帧。
- 插件安装 / 版本切换 / 卸载改用内核文件锁（`plugins/.<id>.install.lock`）：原先
  「文件存在即加锁」，崩溃后最长锁死一小时，且 `update --to` 与 `remove` 根本
  不吃锁，可与安装并发互相删目录。锁文件永不删除——删掉会让等待者与新来者各持
  一把锁。
- 插件升级：启动（含握手）成功前不再动旧版本目录，失败自动切回旧版本并重新拉起；
  `--prune` 只清更旧目录，始终保留回滚目标；停机后的非启动类失败也会删掉孤儿
  目录并恢复旧进程。
- 插件版本切换不再无条件写 `stopped`：已停用的插件切版本后既 `enable` 不了、又能
  绕过待审批门禁；现在按 `enabled` 与待授权能力重算，且拒绝切到当前版本（否则会
  覆盖真正的回滚目标）。
- 插件记录读取只把 `NotFound` 当「没装过」：记录损坏 / IO 错误原先降级成全新安装，
  会清零授权、停掉运行中的进程并删掉旧版本目录。
- 插件卸载改为先删产物 / 数据 / 密钥、最后删记录：反序时一次删除失败就留下无法
  清理的孤儿（重装同版本永远 `AlreadyExists`，密钥残留还会被重装的同名插件继承）。
- `plugin verify <id>` 改用安装记录的目录树摘要比对：原先拿旁路 `.sha256` 比目录树，
  被改过的产物也报「校验通过」。
- 插件 `update` 按记录来源升级时校验产物 id，本地来源规范成绝对路径；git 来源的
  记录格式改 `git:<url>|<rev>`（原 `@` 会把 `git@host:org/repo` 这类 URL 拆坏，
  SSH 装的插件永远升级不了）。
- `plugin logs` 对不存在的插件不再静默成功（`--follow` 原本永久空转）；`plugin
  stop --grace` 超 3600 秒按用法错误拒绝，不再静默夹紧到 300 秒。
- 崩溃残留的安装临时目录按名字里的创建时刻清理（超过一小时），解包期间的目录
  不会被误删。
- 插件宿主看门狗以 `(插件 id, session_id)` 为观察单位，撤销判定下沉到宿主内部：
  插件崩溃重启、配置热更后不再漏判；控制台内与游戏内停机也会收掉绑定插件。
- `plugin update` / `plugin install` 不再重复重启插件：服务层已在新版本启动成功后
  才算成功，CLI 只在没有会话时补启动。
- TypeScript 插件 SDK 严格解码每个帧字段并补齐 `console:read.tail`、KV / secret、
  `server:lifecycle.stop` 三态、backup / content / java 包装、分页四键与
  `ctx.contract.call`；成功流不再多发空的 `chunk` 结束帧。
- `url` 升到 2.5.9（2.5.8 的 `Url::origin()` 在嵌套 `blob:` URL 上栈溢出，
  RUSTSEC-2026-0592）。
- 插件宿主不再继承拉起它的那个 CLI 的控制台（Windows 上脱离终端 + 新进程组），
  插件进程也自取一个无窗口控制台（`CREATE_NO_WINDOW`）。控制台是继承来的：
  拉起宿主的终端（含无窗口的伪控制台）销毁后，常驻宿主手里留着一个死掉的
  控制台句柄，此后它再拉起 `cmd.exe`（`.cmd` 入口）会在控制台初始化阶段直接
  失败，退出码 `0xC0000142`（`STATUS_DLL_INIT_FAILED`），且插件日志一行都不长。
- 插件启动失败的原因文本补上 NTSTATUS 符号名与成因（`STATUS_DLL_INIT_FAILED`、
  `STATUS_DLL_NOT_FOUND`、`STATUS_INVALID_IMAGE_FORMAT`、`STATUS_STACK_BUFFER_OVERRUN`
  等），不再只有一串十六进制退出码。
- `plugin start` / `plugin restart` 先判本机状态：插件被拉黑、隔离、停用或还有
  待授权能力时直接报出真实原因与应执行的命令，不再被「绑定的服务器都没在运行」
  盖成一次 exit 0 的「已跳过启动」。
