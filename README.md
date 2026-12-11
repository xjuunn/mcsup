# MCSUP

MCSUP 是 Minecraft 服务器管理工具。用一套命令完成建站、启停、备份、Mod 与整合包安装、Java 运行时管理，以及把多台远程主机纳入同一套操作。它可以直接作为命令行工具使用，也可以作为 Rust 库嵌入启动器，或通过 JSON 输出接入任意语言。

## 安装

安装脚本会识别系统与架构，下载对应二进制，校验 `SHA256SUMS`。Windows 默认安装到 `%LOCALAPPDATA%\Programs\mcsup` 并写入用户 `PATH`；Linux 与 macOS 默认安装到 `/usr/local/bin`（可写时）或 `~/.local/bin`，不在 `PATH` 时给出提示。

### Windows

使用 PowerShell 安装：

```powershell
irm https://raw.githubusercontent.com/xjuunn/mcsup/master/install.ps1 | iex
```

也可以双击 `.msi` 安装，安装程序会把 `mcsup` 加入 `PATH`。

### Linux

使用安装脚本安装：

```console
curl -fsSL https://raw.githubusercontent.com/xjuunn/mcsup/master/install.sh | sh
```

也可以下载安装包（amd64 / arm64）：

```console
# Debian / Ubuntu
sudo dpkg -i mcsup_<version>_linux_amd64.deb

# Fedora / RHEL
sudo rpm -i mcsup_<version>_linux_amd64.rpm
```

### macOS

使用安装脚本安装：

```console
curl -fsSL https://raw.githubusercontent.com/xjuunn/mcsup/master/install.sh | sh
```

也可以下载 `.pkg`（amd64 / arm64）：

```console
sudo installer -pkg mcsup_<version>_macos_arm64.pkg -target /
```

### 固定版本与安装目录

Windows：

```powershell
$env:MCSUP_VERSION = '0.1.1'
$env:MCSUP_INSTALL_DIR = "$env:LOCALAPPDATA\Programs\mcsup"
irm https://raw.githubusercontent.com/xjuunn/mcsup/master/install.ps1 | iex
```

Linux / macOS：

```console
curl -fsSL https://raw.githubusercontent.com/xjuunn/mcsup/master/install.sh | MCSUP_VERSION=0.1.1 sh
curl -fsSL https://raw.githubusercontent.com/xjuunn/mcsup/master/install.sh | MCSUP_INSTALL_DIR="$HOME/.local/bin" sh
```

### 从源码安装

全平台需要 Rust 1.89 或更高版本：

```console
# 直接从仓库安装
cargo install --git https://github.com/xjuunn/mcsup cli

# 或克隆后从本地源码安装
git clone https://github.com/xjuunn/mcsup
cd mcsup
cargo install --path apps/cli
```

安装后命令为 `mcsup`。已安装的版本可以用 `mcsup update` 从 GitHub Releases 获取并替换为最新版本。

## 快速开始

```console
# 创建并注册工作区，服务器都放在工作区里
mcsup workspace init --dir ./mc

# 新建服务器：交互式，按提示依次选择服务端类型、版本和名称
mcsup server create

# 也可以一次给全参数
mcsup server create server01 --version 26.4 --variant vanilla

# 启动
mcsup server start server01

# 查看状态、进入控制台、跟踪日志
mcsup server status server01
mcsup server console server01
mcsup server logs server01 --follow

# 停机
mcsup server stop server01
```

交互式建站时名称同样输入 `server01`，下文示例沿用该名称。必填参数可以省略：在交互终端下缺什么就问什么；在脚本或 `--output json` 下缺失参数会直接以退出码 2 结束，不会等待输入。

## 命令总览

```
mcsup
├── workspace   工作区：init / list / use / remove / doctor
├── server      服务器：生命周期、属性、备份、Mod
├── java        本机 JVM 运行时：list / scan / install / uninstall
├── remote      远程主机：serve / connect / list / status / ping / ...
├── mod         检测任意 mod jar：inspect
├── config      平台配置：show / set / unset / edit
├── doctor      环境自检
├── update      升级 mcsup 自身
└── completions 生成 shell 补全
```

每一级子命令都提供两字母以上的简写，例如 `mcsup srv up server01` 等价于 `mcsup server start server01`。`mcsup <命令> --help` 会列出可用别名和参数。

## 工作区

工作区是服务器的容器，服务器只能建在已注册的工作区里。`workspace init` 创建一个空目录并注册，`workspace use` 切换当前工作区，后续 `server create` 默认落到这里。

```console
mcsup workspace init --dir ~/servers
mcsup workspace list
mcsup workspace use servers
```

跨工作区操作时用 `--workspace <名称>` 指定，不必先切换。

## 服务器

```console
mcsup server list
mcsup server create <name> [--version <ver>] [--variant <variant>]
mcsup server install <name> [--version <ver>]
mcsup server start|stop|restart <name>
mcsup server status <name>
mcsup server console <name>
mcsup server send <name> "<command>"
mcsup server logs <name> [--tail <n>] [--follow]
mcsup server props <name> [key=value ...]
mcsup server set <name> <key> <value>
mcsup server link <path>
mcsup server remove <name> [--purge]
mcsup server version <name>
```

- `create` 支持 `vanilla`、`paper`、`purpur`、`fabric`、`forge`、`neoforge`、`quilt` 等变体；省略 `--variant` / `--version` 时在交互终端里选择。
- `install` 为已有服务器安装或更换核心，失败后可用它重试。
- `console` 交互附加到服务器控制台，`send` 注入单条命令。
- `props` 读写 `server.properties`，`set` 设置服务属性：

| 键 | 值 | 说明 |
| --- | --- | --- |
| `java-version` | 大版本号 | 绑定本服务器使用的 Java |
| `ram` | 如 `2G` / `4096M` | 堆内存上限 |
| `autostart` | `true` / `false` | 机器启动时自动拉起 |
| `backup-scope` | 如 `world,mods` 或 `all` | 备份范围 |

- `link` 把工作区外的服务器目录注册进来；`remove` 默认只注销登记，加 `--purge` 才删除磁盘数据。

## 备份

备份按工作区共享存储，相同内容只保留一份，多台服务器、多份快照之间自动复用。

```console
mcsup server backup create <name> [--label <text>] [--scope world,mods]
mcsup server backup list <name> [--page <n>] [--page-size <n>]
mcsup server backup restore <name> <id> [--to <new-name>]
mcsup server backup verify <name> <id>
mcsup server backup delete <name> <id>
mcsup server backup prune <name> --keep <n> [--dry-run]
```

运行中的服务器备份时不会停服，会先暂停存档写入再恢复。`restore` 原地恢复要求服务器已停止；加 `--to` 可恢复到一台新服务器。

## Mod 与整合包

```console
mcsup server mod list <name>
mcsup server mod add <name> <project> [--version <id>]
mcsup server mod update <name>
mcsup server mod outdated <name>
mcsup server mod remove <name> <file>
mcsup server mod fix <name>
mcsup mod inspect <path>...
```

- `mod add` 接受项目 ID、slug 或 `https://modrinth.com/...` 链接；不给参数时进入交互搜索，只显示能在当前服务器运行的项目。
- `mod fix` 根据本地检查补齐缺失依赖或移出无法装载的文件，移出的文件放进 `.mcsup-trash/`，可随时取回。
- `mod inspect` 检测任意 jar 的加载器、适用版本、客户端 / 服务端归属和风险，不依赖已安装的服务器。

整合包是 `server create` 的一种变体：

```console
mcsup server create atm --modpack all-the-mods-10
mcsup server create atm --source curseforge --modpack <project-id>
```

建站时按整合包清单选择加载器与 Minecraft 版本，安装清单内的文件并处理 overrides。建好后与普通服务器一样用 `mcsup server ...` 运维。

## Java

```console
mcsup java list
mcsup java scan
mcsup java install 21
mcsup server set server01 java-version 21
```

JVM 运行时安装在平台数据目录，不属于任何工作区。每台服务器可绑定不同的大版本，不设全局默认。

## 远程管理

被控端启动服务并生成配对码：

```console
mcsup remote serve start
mcsup remote code
```

连接端用地址与配对码接入：

```console
mcsup remote connect <host[:port]> --code <code> --name r1
mcsup remote list
```

接入后 `workspace`、`server`、`java`、`backup` 等命令不变，远端资源以 `ORIGIN` 列出现在原有列表中。用 `--origin local` / `--origin <name>` 过滤来源；远端与本地重名时用 `origin/name` 限定。

## 配置与诊断

```console
mcsup doctor
mcsup config show
mcsup config set download-concurrency 16
mcsup config set download-sources https://mirror.example/
mcsup update --check
mcsup completions zsh
```

`doctor` 完全离线地检查数据目录、配置、Java 与下载源，不做网络请求。

## 机器接口：JSON

非 Rust 项目通过 `--output json` 调用本地 `mcsup`。stdout 只输出数据，stderr 只输出日志；列表命令输出单行 JSON 数组，单结果命令输出单行 JSON 对象，`--follow` 输出 JSONL（一行一个对象）。

```console
# 列出服务器
mcsup server list --output json

# 取出所有服务器名
mcsup server list --output json | jq -r '.[].name'

# 查询单台服务器状态
mcsup server status server01 --output json

# 实时跟随日志，每行一个 JSON 对象
mcsup server logs server01 --follow --output json
```

`server list` 的返回示例（实际为单行）：

```json
[{"origin":"local","name":"server01","workspace":"mc","version":"26.4","variant":"vanilla","path":"/srv/mc/servers/server01","jar":"server.jar","linked":false,"status":"stopped","offline":false,"never_synced":false}]
```

`server status` 的返回示例：

```json
{"name":"server01","version":"26.4","variant":"vanilla","running":true,"status":"running","pid":12345,"uptime_secs":42,"exit_code":null}
```

脚本通过退出码判断结果，分类稳定且与界面语言无关：

| 退出码 | 含义 |
| --- | --- |
| `0` | 成功 |
| `1` | 通用失败 |
| `2` | 用法错误（参数缺失或非法） |
| `3` | 目标不存在（服务器、工作区、快照等） |
| `4` | 状态冲突（例如运行中执行不允许的操作） |
| `5` | 后端失败（下载、进程、存储等） |
| `6` | 未授权（凭证失效或权限不足） |
| `130` | 用户主动取消 |

非交互环境下不等待确认：需要确认的操作加 `--yes`，接受 EULA 用 `--accept-eula`。

## 作为 Rust 库使用

启动器等 Rust 项目可以直接依赖 `mcsup`，复用与 CLI 相同的业务逻辑，而不必拉起子进程。按能力选择 feature，`default = []` 不会带入未选择的功能。

```toml
[dependencies]
mcsup = { version = "0.1", default-features = false, features = ["kit"] }
```

`kit` 提供任务级接口：一次调用完成「建服 + 装核心」「备份」「装 Mod」等多步编排。

```rust
use mcsup::bootstrap::Mcsup;
use mcsup::kit::{CreateServer, KitConfig, StartServer};
use std::path::Path;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let core = Mcsup::open(Path::new("./mcsup-data"))?;
    let kit = core.kit(KitConfig {
        accept_eula: true,
        supervisor_exe: Some("/path/to/mcsup".into()),
        ..KitConfig::default()
    });

    kit.servers()
        .create(CreateServer::new("server01").version("26.4"))
        .await?;
    kit.servers().start("server01", StartServer::default())?;

    Ok(())
}
```

- 需要更细的控制时，`features = ["bootstrap"]` 暴露各服务与 `McsupBuilder`。
- 启动服务器需要 supervisor：设置 `supervisor_exe` 指向 `mcsup` 可执行文件，或用 `McsupBuilder::supervisor` 注入宿主自己的进程管理，MCSUP 不接管进程所有权。
- 库不读配置文件和环境变量，数据目录由调用方传入；实例由调用方持有，没有全局状态。

完整示例见 `crates/mcsup/examples/kit.rs`。

## 许可

MIT，见 [LICENSE](LICENSE)。
