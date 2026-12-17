# 远程管理

mcsup 的远程能力：一台机器上的 `mcsup` 可以像管理本地资源一样管理另一台
机器上的工作区、服务器、备份与 Java 运行时。命令完全一致，差异只体现在
资源的**来源**（origin）。

## 目标与非目标

目标：

- 两个命令完成接入：被连接端 `mcsup remote serve`，连接端 `mcsup remote connect`
- 接入后所有管理命令与本地一致，不新增 `--remote`、不引入模式切换
- 远端资源出现在原有列表中，带来源标记
- 列表可按来源过滤：全部 / 仅本地 / 全部远端 / 指定远端
- 默认安全：不开放匿名访问，密钥不写进配置文件

非目标：

- 不提供「本地模式 / 远程模式」切换
- 不做双向配置同步，因此不需要冲突解决
- 不做浏览器 UI（由 `apps/server` 承担）
- 不允许远端执行任意 Shell 命令

## 设计原则

1. **身份路由，不做模式切换**：远端是资源属性，不是全局状态。
2. **只读镜像，无冲突解决**：远端元数据只供读，写操作直连远端（本地缓存
   待实现，见「数据与同步」）。
3. **按需连接，无常驻会话**：本地不跑守护进程，命令按需建连。
4. **离线不阻塞**：远端不可达时本地资源照常工作。
5. **复用既有信任**：优先复用 SSH，不新增凭证体系。
6. **判定留在 service**：远端实现只是 `port` trait 的另一种实现。

## 架构落点

| 能力 | 本地实现 | 远端实现 |
| --- | --- | --- |
| `port::Backend`（执行位置） | `LocalBackend` | `RemoteBackend` |
| `port::WorkspaceRepository` | `storage::JsonStore` | `RemoteWorkspaceRepository` |
| `port::ServerRepository` | 同上 | `RemoteServerRepository` |
| `port::JavaRuntimeRepository` | 同上 | `RemoteJavaRepository` |
| `port::BackupStore` | `LocalBackupStore` | `RemoteBackupStore` |

`service` 只依赖 `port`，因此同一份 `WorkspaceService` / `ServerRegistry` /
`JavaService` / `ServerLifecycleService` 同时服务本地与远端，不出现
`if remote { ... } else { ... }`。

唯一装配分叉在 `apps/cli/src/bootstrap.rs` 的 `open_mcsup()`：没有已配对
远端时 `Mcsup::open(data_dir)`；有远端时把远端实现注入 `McsupBuilder`。
判断只发生一次，命令层不感知来源。

## 可复用的既有设计

- `ProgressSink` / `InstallerOutputSink` / `StageSink` 是同步回调，远端实现
  只需把回调转成一帧发送。
- `CancellationToken` 基于 `Arc<AtomicBool>`，可把连接断开映射为取消。
- `EventSink` 是旁路契约（发不出去不影响业务），天然承载远端进度与状态推送。
- `protocol::Frame` + `PROTOCOL_VERSION` 已是本地 IPC 的帧与版本纪律，远程
  复用同一套，协议演进只维护一处。
- `workspace.toml` marker 记录工作区身份，远端重装或换机后目录仍可恢复。
- `resolve_selector`（精确命中优先、唯一前缀次之、冲突列候选）在 service 层
  解析，跨端语义一致。
- `McsupBuilder` 已有 `server_repository` / `workspace_repository` /
  `java_repository` / `backend` / `backup_store` 注入口，无需新装配机制。
- agent 内部就是 `Mcsup::open(remote_data_dir)`，不是第二套程序。

## 用户视角

### 被连接端（远端主机）

只需要两条命令：一条把 agent 放到后台，一条在需要配对时取码。

`--listen` 只需在**第一次**指定：之后 `serve start` / `serve stop` / 再
`serve start` 都沿用这个地址（存在 `{data_dir}/remote/agent.last-listen`）。
这是为了避免一个具体的坑——配好端口映射的机器上，映射把公网流量转到**本机
网卡地址**，而 agent 若退回只绑回环，外部一律 `Connection refused`，看起来
和「agent 没启动」「防火墙挡了」完全一样。想换地址就再显式传一次 `--listen`。

```
$ mcsup remote serve start --listen 0.0.0.0:7681
mcsup 已在后台监听
  名称    prod-box
  地址    0.0.0.0:7681
  指纹    3f:a1:...:9c
  进程    41207
  日志    ~/.local/share/mcsup/remote/agent.log
  配对码  未生成（按需发放）
          需要配对时运行：mcsup remote code

$ mcsup remote code
配对码  4821-9375
        5 分钟内有效，只能用一次；本命令只显示这一次
```

缺省监听 `127.0.0.1:7681`，只接受本机连接（SSH 引导足够用）。
要让同一网络里的其他机器直连，必须显式 `--listen 0.0.0.0:7681` 并自行
放行防火墙——对外开端口是用户的决定，不该由缺省值代劳。

**配对码按需发放**：`serve start` 之后没有码。码只在 `remote code` 时生成，
落盘为 `{data_dir}/remote/grant.toml`（`0600`，**只存摘要**），兑换一次即删除，
到期自动失效。所以端口长期开着也不存在「一直有一枚可以被猜的码」。

后台进程由单实例锁（`{data_dir}/remote/agent.lock`，内核文件锁）保证唯一；
pid 文件只用于停止与展示。系统服务注册（systemd / launchd）尚未实现——开机
自启与崩溃重启仍需用户自行用服务管理器托管，`serve start` 只覆盖「现在就要用」。

| 命令 | 说明 |
| --- | --- |
| `mcsup remote serve start [--listen <addr>] [--name <n>] [--foreground]` | 后台启动 agent。省略 `--listen` 时**沿用上次显式指定的地址**，从未指定过才用 `127.0.0.1:7681`（只监听本机）；对外直连需显式 `--listen 0.0.0.0:7681`；`--foreground` 留在前台打日志（调试） |
| `mcsup remote serve status` | 离线查看状态：是否运行、地址、指纹、pid、已配对客户端、配对码剩余时间（**不回显码**） |
| `mcsup remote serve stop [--force]` | 按 pid 发 `SIGTERM` 并等实例锁释放；`--force` 强杀（Windows 上恒为强杀，见下）。未运行时幂等成功 |
| `mcsup remote code [--ttl <secs>] [--clear]` | 生成一枚一次性配对码（缺省 300 秒，范围 30–3600）；`--clear` 作废当前码 |
| `mcsup remote revoke <client>` | 离线撤销某个客户端（删除名册记录，立即失效） |

所谓「等实例锁释放」不是等 pid 消失：锁由内核持有（见 `storage::DirLock`），
进程无论正常退出还是被强杀都会释放，因此它是「真的停了」的唯一可靠判据。

Windows 上 `serve stop` **总是**强杀，`--force` 在该平台不改变行为。原因是没有
与 `SIGTERM` 对应的机制：不带 `/F` 的 `taskkill` 只能向窗口投递关闭请求，而
agent 以 `DETACHED_PROCESS` 拉起，无窗口也无控制台，没有可投递的对象，调用会
直接失败。agent 本身也不注册信号处理器，Unix 上 `SIGTERM` 走的同样是默认终止，
所以这在可收尾性上没有损失。

### 连接端（本地主机）

一条命令，两种接入方式：

**推荐：SSH 引导（复用已有 SSH 信任）**

```
$ mcsup remote connect user@host
```

本地经 SSH 在远端执行 `mcsup remote __serve-ssh`，从 stdout 读回 agent 的
地址、证书指纹与配对码，再起一条 `ssh -N -L` 隧道把本地回环端口转到该地址。
用户不需要在远端开端口、不需要抄配对码，也不需要额外分发凭证——能登上这台
机器的 SSH 就是授权。首次连接仍需确认证书指纹（TOFU），SSH 只证明「能连上」，
不证明「agent 是同一台机器上的那个」；确认后交互终端会提示为这台远端命名，
默认取最小的空闲序号 `r1` / `r2` …。

隧道与远端 agent 都是**按命令临时起、随命令结束**：

- 每条需要远端的命令（`remote ping`、`server ls`、`backup create` …）各自
  引导一次，同一进程内的多处使用共用一条会话；
- 远端 agent 监听随机端口，随 SSH 会话结束而退出（本地进程一退出，它持有的
  管道关闭，远端读到 EOF 即收摊），不留常驻进程与孤儿端口；
- 本地 `ssh -N -L` 子进程由入口的退出守卫收掉，不会残留。

**直连 + 配对码**

```
$ mcsup remote connect host:port --code 4821-9375
```

交互终端下省略 `--code` 会提示输入；首次连接会展示证书指纹并要求确认，
随后提示为这台远端命名（默认取最小的空闲序号 `r1` / `r2` …，回车即接受），
最后才要求配对码。非交互（脚本 / 管道）下不进入命名提示，直接取该默认序号；
指纹确认仍需加 `-y`。直连接入要求远端 `remote serve` 常驻并可达
（自管端口 / 防火墙自行处理）。

**尚未实现**

- `mcsup remote connect`（无参数局域网发现）会报用法错误，提示改用
  `host[:port]` 或 `user@host`。

成功后输出同步摘要：

```
已连接 prod-box
  同步 3 个工作区、5 台服务器、4 个 Java 运行时
  指纹 sha256:…（已保存）
```

| 命令 | 说明 |
| --- | --- |
| `mcsup remote connect <host[:port]> [--code <码>] [-y]` | 配对远端（直连） |
| `mcsup remote connect --name <n>` | 指定远端名并跳过交互命名 |
| `mcsup remote connect --read-only` | 以只读权限配对（viewer） |
| `mcsup remote reconnect <name>` | 复用记录重新认证；指纹变化要求重新 connect |
| `mcsup remote list` | 已配对远端、连接状态、角色、agent 版本 |
| `mcsup remote status [<name>]` | 单个远端的详细信息（缺名等价 list） |
| `mcsup remote ping <name>` | 连通性 / 版本 / 能力，供脚本使用 |
| `mcsup remote disconnect <name>` | 删除本地配对、凭证与只读缓存目录（`{data_dir}/remotes/<name>/`），**并通知远端删掉本机那条客户端记录**；对端连不上时本地照常断开、远端记录保留（会提示如何在 serve 端清理）。当前工作区指向该远端时切回本地最后使用的工作区 |

- `--name` 不合法（含 `/`、形如 `.` / `..`、首尾为 `.` / `-`）或是保留字
  （`all` / `local` / `remote`）时**先于任何网络动作**报用法错误（退出码 2）：
  这类错属本地输入，先探测会把真正的错因盖成「连不上」。名字会原样成为
  `{data_dir}/remotes/<name>/` 的目录名，因此不允许路径片段。

`connect` 幂等：重复执行等于重新握手并刷新 token 与指纹。

### 日常：命令完全不变

```
$ mcsup workspace ls
NAME      ORIGIN     CURRENT   PATH
survival  local      yes       /home/me/mc
creative  local
web       prod-box             /srv/mc/web

$ mcsup server ls
NAME   ORIGIN    STATUS
surv   local     running
web    prod-box  stopped

$ mcsup server start web          # 自动路由到 prod-box
$ mcsup backup create web         # 同上
$ mcsup java ls                   # 本地与远端合并
```

`ORIGIN` 列就是「标记为远程」的全部形态：默认可见，不需要额外参数，也不
改变任何命令。

### 按来源过滤

`workspace ls` / `server ls` / `java ls`（以及后续的 `backup ls` 等列表
命令）统一支持 `--origin`：

| 取值 | 含义 |
| --- | --- |
| `all`（缺省） | 本地 + 全部已配对远端 |
| `local` | 仅本地 |
| `remote` | 全部远端，不含本地 |
| `<name>` | 指定远端 |

```
mcsup workspace ls --origin local
mcsup workspace ls --origin prod-box
mcsup server ls --origin remote
mcsup java ls --origin all
```

约定：

- 缺省值可经环境变量 `MCSUP_ORIGIN` 覆盖，优先级 `flag > 环境变量 > all`。
- `all` / `local` / `remote` 是保留字，不能用作远端名；远端名禁止包含 `/`，
  也不能是 `.` / `..` 或首尾为 `.` / `-` 的名字（它会成为缓存目录名）。
- 过滤只影响展示与返回集合，不改变命令语义；过滤后为空是成功（退出码 0）。
- 人类可读输出增加 `ORIGIN` 列；JSON 输出每项增加 `origin` 字段，其余
  形状不变。
- 合并列表读本地缓存，不发网络请求：远端不可达时返回上次的缓存条目并标
  `(offline)`，从未同步成功的来源标 `(never synced)`，本地条目照常返回。
  缓存过期（TTL 30 秒）时另起一个后台进程刷新，前台命令不等它。

### 限定名

资源名在本地与所有远端之间可能重名。解析顺序：

1. `origin/name` 限定名（如 `prod-box/web`、`local/web`）精确命中；
2. 不加限定且全局唯一 → 直接使用；
3. 不唯一 → 报错并列出候选。

```
$ mcsup server start web
error: “web” 存在于多个位置
  local/web
  prod-box/web
提示: 用 local/web 或 prod-box/web 指定
```

工作区名同样支持限定名：`workspace use r1/ws`、`server create --workspace r1/ws`。
`workspace ls` 的 `CURRENT` 只按**本机** current 标注（至多一个 `*`）；对端机器
自己的 current 不参与本机判断，`workspace use` 也不会去改它。

限定名对**所有**接受服务器名的命令生效，包括 `start` / `stop` / `status` /
`send` 这类最终交给 `service` 的命令。入口把 `origin/name` 原样传下去，由
`ServerRegistry::get_sourced` 按来源解析——剥成裸名会丢掉来源，`get` 只认名字，
重名时就命中本地那条，`prod-box/web` 反而操作了本机的 `web`。

按对端 id 寻址的命令（`install` / `props` / `set` / `console` / `logs`）行为
不变，可直接用 `prod-box/web` 精确指定远端那台。

回显与 JSON 的 `name` 一律是裸名：`server status prod-box/web` 的输出里写
`web`，与不限定时一致。发往对端的帧也只带裸名（来源由连接本身确定）。

### 创建落点

创建类命令（`workspace init`、`server create`）按 `--origin` 决定落点：

- `--origin <远端名>` 直接在对端执行；缺省本地。
- **未给 `--origin` 时跟随本机 current**：`workspace use r1/ws` 之后直接
  `server create` 会落到 r1 的 ws。等价写法是 `server create --workspace r1/ws`。
  current 指向的远端不可达时报「来源不可用」，不退回本地。
- `workspace init --origin prod-box --dir /srv/mc/w2` 中的 `--dir` 是**目标
  机器上的路径**，由该机器的 agent 执行同一套 `WorkspaceService::init`。
- `server create --origin prod-box` 在对端完成「登记 + 核心安装」；加
  `--modpack <项目>` 时改为对端读清单、装加载器、铺 overrides
  （`ServerCreateModpack` 一次帧完成），`--version` 是整合包版本。
- `server remove --origin prod-box` 在对端注销。
- `java scan --origin prod-box` 让对端扫描并登记本机 JVM。

### 远端能力覆盖

远端写操作的覆盖范围是「协议已定义的帧」，逐个命令看：

| 命令 | 远端执行方式 |
| --- | --- |
| `workspace init` / `remove` | `WorkspaceInit` / `WorkspaceRemove`，目录动作全在对端 |
| `workspace use` | **本机状态**：只写本地 current 指针（可指向远端），不改对端 current |
| `server create` | 普通变体：`ServerCreate` + `ServerInstall`；`--modpack`：`ServerCreateModpack` |
| `server install` | `ServerInstall`；支持裸名指向唯一远端，缺版本时沿用在册版本 |
| `server props` / `set` | `PropsGet` / `PropsSet`（原文进出）/ `SettingsSet`；判定与持久化在对端 |
| `server console` / `logs` | `LogsFollow` 长轮询 + `SendLine` / `StatusMany`（按对端 id，不按名字） |
| `server start` / `stop` / `restart` / `status` / `send` | 生命周期帧，经 `RoutingSupervisor` 按来源分派；远端条目的核心 / Java / EULA 预检在**对端**执行，客户端不得用本地路径判定（见下「预检在哪里跑」） |
| `server remove` | `ServerRemove`（可选 `--purge` 删盘），判定与删盘在对端；未给 `--origin` 时先解析来源——远端条目不会被当成本地条目（本地有同名则仍本地优先） |
| `server version` | 组合注册表 `get`（不新增帧） |
| `server backup ...` | 备份帧族（含 `BackupLabel` 备注更新；快照元数据 + 清单规模跨线，内容清单与 CAS 在对端） |
| `java scan` / `install` / `uninstall` | `JavaScan` / `JavaInstall` / `JavaUninstall`，下载与登记在对端 |
| `java list` / `server list` / `workspace list` | 读本地缓存（零网络），过期时后台刷新 |
| `server link --origin` | `ServerLink`：符号链接、marker 与入库全在对端 |
| `server create --origin`（交互） | `ServerVariants` / `ServerVersions` 取对端变体与版本，再走普通创建 |

仍只有本地实现的：`server mod`（远端条目在本地直接拒绝，退出码 2——mod 相关
帧尚未定义，见实施阶段）、`modpack` 的独立子命令（尚未提供）。
`server create --origin` 的整合包变体仍要求显式 `--modpack`（清单要在对端读，
远端侧不提供交互式整合包搜索）。

#### 预检在哪里跑

远端条目的**核心存在性 / Java 运行时 / EULA** 三项预检一律在**对端**执行。
客户端不得拿本地拼出的路径做判断：远端工作区记的是对端的真实路径
（如 `/root/ws`），在客户端上并不存在，据此判定必然得到「没有核心」，
把一个能正常运行的远端服务器报成 `NoJar`。

判定因此只写一份——对端收到 `Start` 后跑的就是本机那条 `lifecycle.start`。
客户端侧的「预检」全部属于**本机**语义（本机路径、本机 Java、本机文件），
在远端起不到校验作用，只会误判。

同理，`server remove` 未给 `--origin` 时必须先解析来源再分派；直接落到本地
会让远端条目报 `not found`，而 `server ls` 又明明列着它。

### 离线、断开与撤销

- 远端掉线：合并列表返回该来源的缓存并标 `(offline)`；从未同步过的来源
  标 `(never synced)`。写操作仍直连远端，连不上就明确失败；本地资源完全
  不受影响。
- 连通性探针只有 `remote ls` / `remote ping`：其余命令一律读缓存，因此
  `ls` 的耗时与远端是否可达无关。
- `mcsup remote disconnect <name>` 删除本地配对记录与凭证，并**通知远端删掉本机
  在那台机器名册里的记录**（`ClientSelfRevoke`）。远端服务本身继续运行，跑着的
  服务器不受影响。顺序是「先发帧、再删凭证」——token 是这次请求的唯一凭据。
  对端连不上 / 拒绝时，本地断开照常完成（用户的意图不该被网络状况否决），
  远端会留一条已无对应客户端的记录，命令会明确提示，可在 serve 端
  `remote revoke` 清理。
  当前工作区若正指向该远端，断开后自动切回本地最后使用的工作区（记录已不在时
  退到现存本地里按名称第一个；本地一个都没有则清空选择，后续缺省落点报
  「无当前」）。断开只改本机指针，不访问对端。
- `mcsup remote revoke <client>` 在 serve 端离线删除名册记录，立即失效该
  客户端的 token。
- 未配对或 token 失效：命令报「未授权」（退出码 6），不自动降级到本地。
  该口径对**所有**远端命令一致：对端拒绝经远端仓库（`RepositoryError::Storage`）
  或 supervisor（`SupervisorError::Remote{Unauthorized}`）包装后，判级必须下钻
  到内层 kind，否则会退化成后端失败（5），脚本就分不清「该重新配对」和
  「对端崩了」。

## 数据与同步

读路径是**只读缓存**，写路径直连远端。两者解耦，因此列表命令的耗时与远端
是否可达无关。

### 缓存布局

`{data_dir}/remotes/<name>/`，按远端名分目录（远端名是配对记录的主键，改名
即视为另一台远端）：

```
remotes/<name>/
  workspaces.json   工作区列表（对端 `WorkspaceList` 原样落盘）
  servers.json      服务器列表
  java.json         Java 运行时列表
  statuses.json     服务器运行状态（对端 `StatusMany`）
  state.json        同步元信息：last_sync / last_error
  refresh.lock      刷新互斥锁（跨进程）
```

列表内容直接存 `protocol::remote::wire` 的线格式，读时再转成领域类型——
`domain` 不依赖 serde，缓存格式因此复用协议层类型，不重复定义。

写入一律「临时文件 + rename + fsync（含父目录）」：进程在任意时刻被强杀，
磁盘上要么是旧的完整文件、要么是新的完整文件，不会读到半个 JSON。

### 刷新：TTL + 后台进程

- TTL 30 秒（`backend::remote::cache::TTL`）。
- 读命令发现缓存过期 / 从未同步 / 上次刷新失败时，拉起一个**脱离进程**：
  `mcsup __remote-refresh <name>`（隐藏子命令）。三路标准流全部丢弃，前台
  命令立刻继续，不等它连上。
- 刷新进程先抢 `refresh.lock`：抢不到说明已有刷新在跑，直接退出。锁由文件
  句柄持有，进程退出（含被强杀）内核自动释放，不存在「锁残留导致永不刷新」。
- 刷新是**全有或全无**：四份列表都拿到才整体写盘。半新半旧的缓存比一份旧
  的完整快照更容易误导人。
- 刷新带**代次守卫**：拉数据前记下缓存代次，写回前比对。四帧不是一次原子的
  往返，期间前台的写命令可能已写穿透更新的一份（例如刚 `server remove`），
  此时整轮结果被丢弃，避免把删掉的条目「复活」。
- 失败只写 `last_error`（保留 `last_sync`），来源转为离线，下次读命令再试。
- `remote connect` / `reconnect` 成功时顺手把四份列表写进缓存，接下来的
  `ls` 立刻有内容。

### 写命令

写命令直连远端；成功后回写对应缓存（重新拉一份列表，而不是本地改一条——
创建时间、对端 current 这类字段只有对端说得准）。回写同时把新鲜度前移并
摘掉离线标记：刚刚确实问过对端。回写失败只记 warn：写本身已经成功，缓存
晚一步由下次刷新校正。

### 离线语义

- 保留缓存条目，来源标 `offline`，人类模式渲染成 `origin (offline)`。
- 从未同步成功过：`offline` 为真且额外标 `(never synced)`——「这台机器上
  什么都没有」和「这台机器上次看到的是空」必须能区分开。
- 离线时 `server list` 的状态列渲染 `unknown`：缓存里的运行状态可能早已
  过时，宁可说不知道。
- `--origin` 过滤、写命令路由都不看离线标记：离线是数据新鲜度，不是来源
  身份。

### 不做双向同步

因此没有版本向量、没有冲突合并、没有最后写入获胜。缓存是远端状态的只读
投影，唯一真相源永远在对端。

## 安全

- **身份**：agent 首次 `serve` 生成密钥对与自签证书，打印指纹。
- **首次信任**：TOFU，确认后固定校验指纹；指纹变化必须显式重新配对。
- **传输**：必须 TLS，不提供明文模式。
- **凭证**：token 存操作系统钥匙串（macOS Keychain / Windows Credential
  Manager / Linux Secret Service）；无钥匙串时退到权限 `0600` 的文件。用
  `MCSUP_CREDENTIAL_STORE`（`auto` / `keyring` / `file`）显式选择后端；
  `auto` 真实探测钥匙串是否可用，不可用（headless / 无 Secret Service）时
  退到文件。新配对 token **30 天过期**，旧记录（无过期时间）按不过期兼容；
  过期后重新 `remote connect` 即可。
  **凭证只在首次发帧时解封**：装配远端成员只要名字、地址、指纹，token 由
  `RemoteLink::deferred` 延迟解析——`server ls` 这类只读本地镜像的命令一次
  都不碰钥匙串，后台刷新也只解封它真正要刷的那一台。读钥匙串不是无副作用
  操作：macOS 对未签名二进制的每次访问都会弹确认框，装配期读一次就等于让
  一个列表命令弹好几次；签名发行版点一次「始终允许」后不再弹，本地未签名
  构建每次刷新（缓存 30 秒 TTL）会各弹一次。
- **配对码**：短时有效、单次使用、限速尝试。连续猜错达上限后进入 60 秒
  冷却：**不作废码**，否则任何能连到端口的人猜 5 次就能关掉合法用户的配对
  窗口（窗口轮换后还能继续关），构成远程拒绝服务。
- **发码策略**：两种运行形态共用同一份兑换判定，差别只在谁决定发码。
  **连续**（SSH 引导、`serve start --foreground` 调试）码在进程内存里，屏幕上
  总有当前码；**按需**（`serve start`、`mcsup-agent`）启动不持有任何码，只由
  本机 `remote code` 生成，落盘只存摘要、兑换即删、到期即无。
- **码不出本机**：发码只经本机命令行输出，**不进入网络协议**——已配对的
  viewer 不能为自己或他人造码。
- **暴露面**：缺省只听回环；对外监听必须显式传 `--listen`。TCP 连接数有上限，
  且握手阶段（TLS + `Hello` + 认证）有 10 秒独立超时——连上不发数据的扫描器
  不能占着连接槽位等业务超时。
  按需发码把「可被猜中的时间」从「agent 活多久」压到「管理员主动要码的那几分钟」，
  但它**不改变端口长期开放这件事**：无码时攻击者仍能握手、扫端口、占连接槽位
  （全局 32 条，按来源 IP 的上限尚未实现）。因此跨机接入优先用 SSH 引导
  （不开口）或 VPN / 隧道，直连对外监听只建议在可信内网使用。
- **权限**：默认 operator，可 `--read-only`（viewer）。`Admin` 目前没有
  配对入口，`Manage` 权限的 `Shutdown` / `ClientList` / `ClientRevoke` 帧
  保留但**当前不可达**。
- **撤销**：revoke 立即删除名册记录；已建立的连接在**下一帧**前重查名册，
  被撤销 / 过期的会话随即被拒（不需要等连接自然断开）。
- **自撤销**：`ClientSelfRevoke` 让已认证连接删掉**自己**那条记录，供
  `remote disconnect` 使用。它**不要求 `Manage`**：删自己不改变任何他人的
  可达性，不构成提权；若要求 `Manage`，默认的 `operator` 就断不开自己的机器。
  目标身份只取自已认证会话，帧内没有 selector，因而无法借他人身份退出。
- **审计**：agent 记录调用方、时间、操作、结果。
- **无 Shell**：agent 只暴露带类型的 RPC，不接受任意命令或任意路径拼接。
- **路径**：远端路径由 agent 按自身规则校验，客户端传入的路径不直接拼接
  执行。

## 连不上时的排查顺序

客户端把**失败发生在哪一阶段**分开报，按报错直接对应下一步：

| 报错 | 含义 | 先查什么 |
| --- | --- | --- |
| `resolve <target>` | 域名解析不出来 | 域名拼写、本机 DNS |
| `connect <target> (<addr>)` | TCP 建连失败 | 对端 agent 是否在跑、端口是否放行 |
| `TLS 握手未完成` | **TCP 通了但对端没说 TLS** | 见下 |
| `certificate fingerprint mismatch` | 对端不是原来那台 / 换了证书 | 确认后重新配对 |
| `unauthorized` | token 失效或被撤销 | 重新 `remote connect` |

「TLS 握手未完成」几乎都是环境问题，按命中率从高到低：

1. **端口映射指错了端口**。映射到的是同一台机器上别的服务（网页、SSH、
   Minecraft 本体），它们接受 TCP 后不会说 TLS，于是握手被对端直接关掉。
   核对映射目标端口 = agent `--listen` 的端口。
2. **本机代理 / TUN 接管了连接**。Clash、Surge 一类工具用 fake-ip
   （`198.18.0.0/15`）接管 DNS，任何域名都「连得上」——包括不存在的域名和
   端口 `1`。若连随机端口也显示能连上，就是代理在冒充对端，把它对这条连接的
   分流规则改成直连。
3. **对端只放行了 TCP 没放 TLS**，或中间设备做了 TLS 拦截。

因为握手阶段在发第一帧之前**显式跑完**，这类失败不会再被报成「发送 hello
帧失败」——那会把人引向协议版本与帧格式，与真实原因无关。

## 协议与版本

- 复用 `protocol::Frame`，首帧为 `Hello { protocol_version, agent_version,
  capabilities }`。
- `PROTOCOL_VERSION` 不匹配直接拒绝，不猜测兼容；破坏性变更走新增字段 +
  版本递增。当前 `REMOTE_PROTOCOL_VERSION = 4`（2 新增中间帧
  `Response::Task`；3 把备份帧载荷由完整快照清单改为摘要；4 在备份创建请求与
  快照摘要中携带备份类型 `kind`）。
- 能力协商决定可选能力（backup / file / java / streaming）是否可用。
- 日志 follow 用 `LogsFollow` 长轮询帧承载（断线即取消，无会话状态）。
- **进度通道**：长任务（装核心 / 装 Java / 整合包布置）在终结响应之前回若干
  条 `Response::Task { event }` 中间帧，event 取 `port::TaskEvent`
  （`stage` / `progress` / `output`）。客户端一直读到终结帧为止，把中间帧交给
  **同一个** `port::TaskObserver`——本地与远端因此共用一套阶段文案与渲染，
  新增长任务不需要为远端另写一套进度代码。
- 备份目前不回传逐文件进度：本地与远端执行的是同一份 `BackupService`，两侧
  同样只给出阶段级回显，不存在「本地有、远端没有」的差异。

## 进度回显

进度不是入口各自的实现，而是一条从 `service` 到终端的单向事件流：

```
service ──TaskObserver──▶ 本地：apps/cli/src/progress.rs
                 └──────▶ 远端：transport 写成 Response::Task → 客户端解帧 → 同一个渲染器
```

- 观察者定义在 `port`（`TaskStage` / `TaskEvent` / `TaskObserver`），
  `service` 只发事件，不关心谁在听。
- 阶段文案只有一份（`TaskStage::message`），入口不得另写。
- 传输层把事件写成中间帧并做节流（进度帧 ≥ 128 KiB 或 ≥ 100 ms 才发一条）；
  阶段与安装器输出不节流。
- 客户端 `Client::call_streaming` 读到 `Response::Task` 就交给观察者并继续读；
  终结帧（`Servers` / `Javas` / `ModpackApplied` / `Error`）才是结果。

## 实施阶段

1. `service::Config` 增加 `[remotes.*]` 与当前来源（纯本地，无网络）；
   `remote list` / `connect` / `disconnect` 先接本地配置。
2. `auth`：配对码、token、权限、撤销。`protocol`：`Hello` / `Capabilities`
   / 版本协商。
3. `apps/agent`：`mcsup remote serve`，最简支持 `Hello` / `Ping`。
4. `transport`：同步 TCP/TLS 帧，请求-响应、超时、重连。
5. `RemoteWorkspaceRepository` + `RemoteServerRepository`，打通
   `workspace ls` / `init` / `use` 与 `server create`。
6. `RemoteJavaRepository`，打通 `java ls` / `scan` / `install`。
7. `RemoteBackend`（`SupervisorPort` + `InstallerRunner`）：远端由 agent
   拉起 `mcsup __supervise`。
8. 远端备份：`RemoteBackupPort`（按服务器身份寻址、域类型出入参），
   `BackupService` 按条目来源路由——远端条目整段转发到对端执行（扫描、
   CAS、恢复写盘都在对端），跨线只走元数据帧（`WireSnapshotSummary`：
   元数据（含 `kind`）+ 清单规模，不含 `entries` / `stamps`），CAS 对象与内容清单都留在
   对端——完整清单随文件数线性增长，一页几十份会超出单帧上限；agent 侧复用
   与本地 CLI 同一份 `BackupService`；快照备注更新经 `BackupLabel` 帧在对端落索引。
9. CLI：`remote serve/connect/reconnect/list/status/ping/disconnect/revoke`，
   `--origin` 过滤与 `ORIGIN` 列，创建 / 删除 / 扫描的远端路由，退出码 6。
10. 流式日志 follow 与备份进度（未做）；此时再评估 `transport` 是否切换为
    tonic。

第 1–9 步已完成；SSH 接入已落地（`remote connect user@host`，见「用户视角」）。
第 13 步补齐了长任务进度回显（`Response::Task` 中间帧 + `port::TaskObserver`），
本地与远端共用同一套阶段文案与渲染。
局域网发现、系统服务注册与备份的逐文件进度仍未做。

实施进度、已完成内容与逐阶段待办记在 `docs/remote-progress.md`。

## 未决问题

1. `workspace init` 的远端路径语义：目标机器绝对路径（推荐，复刻本地
   逻辑）还是仅名称。
2. 远端 supervisor 形态：每服务器一个 `mcsup __supervise` 子进程（推荐，
   改动小）还是 agent 内嵌运行时。
3. 无系统钥匙串时的凭证落盘策略是否需要额外加密。

## 术语

| 术语 | 含义 |
| --- | --- |
| origin | 资源来源：`local` 或某个远端名 |
| 被连接端 / serve 端 | 运行 `mcsup remote serve` 的机器 |
| 连接端 / 客户端 | 运行 `mcsup remote connect` 的机器 |
| 只读镜像 | 远端仓库只供读，结果落到本地缓存（`backend::remote::cache`） |
