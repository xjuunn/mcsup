# TUI 设计（`mcsup tui`）

本文件是 TUI 的**权威设计**：模式、键位、`:` 命令、leader 菜单、交互约定与
快捷键架构。代码落点在 `apps/cli/src/tui/`。

> **变更同步（硬性）**：任何对 TUI 键位、模式、`:` 命令、leader 菜单、组件或
> 交互的调整，必须同步更新本文件；反之，改本文件后实现必须跟上。键位以
> `tui/keys.rs` 的绑定表为准，本文件与之保持一致，二者不一致视为缺陷。

## 设计原则（参考 Helix）

| Helix 概念 | mcsup 落地 |
| --- | --- |
| 模式化（Normal / Insert / Select） | Normal 导航操作、Insert 输入、Select 多选服务器、Command `:` |
| 选择先行 | 先选中服务器（可多选），`Space` 动作作用于选区 |
| 不依赖 Ctrl | 主键位不用 Ctrl；`Ctrl+d/u` 半页、`Ctrl+o/i` 跳转历史作为可选加速 |
| `Space` leader + which-key | 按前缀弹候选，逐层收窄，状态栏实时预览 |
| `g` 两段 goto、`G` 到底 | `g g` 顶、`G` 底；`g` 前缀统一跳转 |
| 计数前缀 | `3 j` 下移 3 行 |
| `:` 命令模式 + 补全 | 全量 CLI 命令 + TUI 本地命令，逐段模糊补全 |
| 多选区 | Select 模式选多台服务器，批量操作 |
| jumplist / 搜索 | `Ctrl-o`/`Ctrl-i`；`/` 搜索 + `n`/`N` |

## 模式

| 模式 | 进入 | 行为 | 退出 |
| --- | --- | --- | --- |
| Normal | 默认 | 导航、选择、leader、命令、搜索 | `Esc` 到顶层 / `q` |
| Insert | 控制台 `i`/`Enter`；`:set` 值编辑 | 字符进输入缓冲，`Enter` 提交 | `Esc` |
| Select | `v` | 服务器列表多选，动作作用于全部选中 | `Esc` 清空 |
| Command | `:` | 命令行，逐段补全 | `Esc` / 执行后 |
| Search | `/` | 过滤当前面板 | `Enter` 确认，`Esc` 取消 |
| Leader pending | `Space` / `g` | 等待下一键，超时 1.5s 或 `Esc` 取消 | 选完执行 |
| Overlay | `?` / 危险操作 | 模态：帮助、which-key、确认 | `Esc` / `y`·`n` |

## 页签

顶部页签栏，每个页签一个领域，快捷键 `1`–`8` 直达或 `Tab`/`Shift+Tab`/`[` `]` 循环：

| # | 页签 | 内容 |
| --- | --- | --- |
| 1 | 服务器 | 服务器列表 + 控制台（列表/控制台分栏，`h`/`l` 切焦点） |
| 2 | 备份 | 选中服务器的快照列表 |
| 3 | Mod | 选中服务器的 Mod 列表 |
| 4 | Java | 已注册 Java 运行时 |
| 5 | 远端 | 已配对远端 |
| 6 | 插件 | 已安装插件 |
| 7 | 配置 | 平台配置 |
| 8 | 帮助 | 键位概览 |

## 全局键位

| 键 | 作用 |
| --- | --- |
| `:` | 命令模式 |
| `Space` | leader（which-key） |
| `?` | 帮助浮层 |
| `Esc` | 回退一级：浮层→Insert→Select→Normal；清 pending 前缀 |
| `Tab` / `Shift+Tab` / `[` `]` | 下一 / 上一页签（窄屏页签栏自动滚动保持当前页签可见，两端显示 `‹`/`›`） |
| `1`…`8` | 直达第 N 个页签 |
| `h` / `l` | 聚焦列表 / 控制台（Servers 页） |
| `/` | 搜索当前面板；`n`/`N` 下一个/上一个命中 |
| `q` | 关闭当前浮层/面板；顶层再按退出 |
| `Ctrl+C` | 强制退出（Insert 里先清空输入） |
| `Ctrl+o` / `Ctrl+i` | 跳转历史后退 / 前进（可选） |
| 计数 `1-9` | 前缀修饰下一个动作 |

## Normal 模式

| 键 | 作用 |
| --- | --- |
| `h j k l` / `←↓↑→` | 左/下/上/右（j/k 列表移动，h/l 切面板） |
| `Ctrl+d` / `Ctrl+u` | 下/上翻半页 |
| `g g` / `G` | 到顶 / 到底 |
| `{` / `}` | 上一组 / 下一组 |
| `v` | 进入 Select |
| `%` | 全选当前列表 |
| `y` | 复制服务器名；`Y` 复制路径；`p` 粘贴到控制台输入 |
| `m` | 收藏当前服务器；`'` 跳到收藏 |
| `Enter` | 打开选中项 |
| `o` | 为选中服务器打开控制台面板 |
| `i` | 聚焦控制台输入（Insert） |
| `g s` / `g b` / `g p` / `g j` / `g r` | 跳到 服务器/备份/插件/Java/远端 选择器 |
| `Space` | leader |

## Select 模式（多选）

| 键 | 作用 |
| --- | --- |
| `j` / `k` | 移动并扩展选择 |
| `x` | 切换当前项选中 |
| `%` | 全选 |
| `;` / `,` | 收起为单项 |
| `Space …` | 对全部选中批量执行 |
| `Esc` | 清空回 Normal |

## `Space` leader 菜单（which-key）

顶层 `Space`（高频动作平铺，其余进子菜单）：

| 键 | 动作 | 键 | 动作 |
| --- | --- | --- | --- |
| `s` | 启动选中 | `b` | 备份（create） |
| `x` | 停止选中 | `e` | 编辑 `server.properties` |
| `R` | 重启选中 | `d` | 删除（输入名确认） |
| `c` | 打开控制台 | `Space` | 命令面板（最近命令） |
| `l` | 查看日志 | `?` | 键位帮助 |
| `f` | 过滤/查找选择器 | `S` | 服务设置（表单） |
| `N` | 新建服务器（表单） | `q` | 退出 |

子菜单（`Space` + 组键 → 二级键）：

| 组 | 前缀 | 二级动作 |
| --- | --- | --- |
| Backup | `Space B` | `c` create · `l` list · `r` restore · `d` delete · `v` verify · `p` prune |
| Mod | `Space m` | `l` list · `a` add · `r` remove · `D` disable · `u` update · `o` outdated · `f` fix |
| Java | `Space j` | `l` list · `s` scan · `i` install · `u` uninstall |
| Remote | `Space r` | `l` list · `c` connect · `C` reconnect · `s` status · `p` ping · `d` disconnect · `v` revoke |
| Workspace | `Space w` | `i` init · `l` list · `u` use · `r` remove · `d` doctor |
| Plugin | `Space P` | `l` list · `i` install · `u` update · `e` enable · `D` disable · `s` start · `x` stop · `R` restart · `t` status · `c` call · `g` grant · `v` revoke · `L` logs · `k` rollback |
| Goto | `Space g` | `s` 服务器 · `b` 备份 · `p` 插件 · `j` Java · `r` 远端 · `d` 详情 |
| View | `Space v` | `t` 主题 · `s` 排序 · `c` 列开关 · `z` 最大化面板 · `h` 隐藏侧栏 |
| Config | `Space C` | `s` show · `e` set · `u` unset · `E` edit |
| Theme | `Space t` | 主题选择器（dark / light / high-contrast …） |

which-key：按 `Space` 立即在底部列出可续键；再按组键列出二级；`Esc`/超时取消。

## 表单 / 选择浮层

浮层组件统一封装在 `form.rs`，供后续复用：`Form`（单步表单）、`Picker`
（带过滤的列表选择，可显示加载中）、`Confirm`（危险操作 / EULA 确认）。

### `Form`：单步表单

每次只显示**一项**，回车推进到下一项（最后一项回车提交），避免一次铺满内容。
文本字段**自动聚焦**，直接输入即改值；选择字段用左右键切换取值。

| 操作 | 键 |
| --- | --- |
| 下一项 / 上一项 | `Tab` / `Shift+Tab`（或 `↓` / `↑`） |
| 推进到下一项（最后一项提交） | `Enter` |
| 文本字段输入 / 删除 | 字符 / `Backspace`（自动聚焦，无需先进入编辑） |
| 选择字段切换取值 | `←` / `→` |
| 取消 | `Esc` |

### `Picker`：带过滤的列表选择

顶部固定过滤输入行（自动聚焦），下方为候选列表，列表高度有上限、超长滚动。

| 操作 | 键 |
| --- | --- |
| 输入过滤 | 任意字符 / `Backspace` |
| 上下移动选中 | `↓` / `↑`（或 `Tab` / `Shift+Tab`） |
| 跳到首 / 末 | `Home` / `End` |
| 选中 | `Enter` |
| 远端搜索（整合包项目列表） | 过滤非空时 `Enter` |
| 取消 | `Esc` |

加载态：拉取版本等异步列表时，弹窗**不关闭**，原地显示「加载中…」，就绪后在同一
弹窗内显示列表；失败时在弹窗内显示错误（`Esc` 取消）。

整合包项目列表额外开启「回车检索」：过滤框非空时 `Enter` 用该关键词重新拉取，
结果就绪后清空过滤；清空过滤后 `Enter` 才选中当前项。其余列表 `Enter` 始终选中。

### 使用位置

- 服务设置（`Space S`）：Java 大版本、内存、自启，单步填写后经 `ServerSettingsService` 落盘。
- 新建服务器（`Space N` / `:server create`）：与 CLI 同序 —— `Picker` 选变体（选中后弹窗
  原地转「加载中」）→ 版本就绪后同弹窗 `Picker` 选版本 → `Form` 输入名称 → 后台登记并下载核心。
  选中的变体若为整合包（`modrinth` / `curseforge`），改为：`Picker` 搜索整合包项目（可回车
  换关键词）→ `Picker` 选版本 → `Form` 输入名称，后台先按清单登记并装固定版本加载器，再铺文件。
- 删除服务器（`Space d` / `:server remove`）：`Picker` 选「仅注销」或「注销并删除磁盘数据」
  → `Confirm` 输入服务器名确认 → 同步执行；运行中的服务器由 service 拒绝删除。
- Mod 修复（`Space m f` / `:server mod fix`）：`Picker` 选「按元数据检查」或「按启动日志归因」
  → 后台分析 → `Confirm` 展示计划摘要 → 后台执行（计划含 Java 切换时先安装并绑定 Java）。
- 插件安装 / 更新 / 回滚（`Space P i` / `u` / `k`）：安装经 `Form` 输入来源（GitHub 链接 / URL /
  本地路径）并确认后后台安装；更新按记录里的安装来源重新拉取；回滚切到上一版本。安装 / 更新后
  若申请了需授权能力，弹 `Confirm` 列出能力并一次性授权；TUI 不执行安装配置向导、不自动启动，
  声明了配置的插件需用 `mcsup plugin setup <id>` 补全。
- 远端连接（`Space r c` / `:remote connect`）：`Form` 填地址 `host[:port]`、名称（可留空自动命名）、
  配对码与是否只读 → 后台探测 → `Confirm` 展示对端信息与证书指纹 → 后台配对、保存凭证与配置并
  预热缓存（TUI 仅支持直连，SSH 目标请用 CLI）。
- 服务器核心与信息：`server.install` 确认后按注册的变体/版本重装核心；`server.version` 提示版本与
  核心状态；`server.logs` 打开控制台日志；`server.send` 聚焦控制台输入。
- Mod 页动作（选中行作用于当前服务器的 `mods/`）：`server.mod.disable` 停用（移入停用目录）、
  `server.mod.remove` 确认后移入回收站、`server.mod.update` 检查更新 → 确认计划 → 执行、
  `server.mod.outdated` 仅提示可更新项。
- 插件管理（插件页选中行）：`plugin.remove` 输入插件 id 确认后卸载；`plugin.grant` / `plugin.revoke`
  用 `Picker` 选能力并确认授予 / 撤销。
- `config.show` 切到配置页；`config.set` / `config.unset` 用 `Picker` 选配置键 → `Form` 填值 / `Confirm` 重置。
- `server.set` 打开服务设置表单；`server.link` 经 `Form` 填目录路径与名称后注册外部目录。
- `workspace.list` / `workspace.use` 用 `Picker` 列出工作区并切换当前工作区。
- `plugin.verify` 后台校验选中插件产物；`plugin.logs` 后台读取日志并用只读信息浮层展示；
  `remote.ping` 后台 ping、`remote.reconnect` 后台重连远端页选中远端。
- 控制台：`l` / `o` / `Enter` 聚焦控制台时直接进入 Insert，底部输入框回显用户当前输入值，
  `Enter` 经 `lifecycle.send_line` 发送（远端按来源路由），发送的命令回显到日志区；`Esc` 退出
  控制台页面并回到服务器列表。Servers 页后台持续刷新当前服务器日志：本地用增量读取
  （`LogWatch`，约 240ms 一次），远端用一次性尾读（约 1s 一次），发送命令后可见服务端响应。
  服务器列表的实时状态约每 0.5s 刷新一次（`refresh_statuses`），状态不会停留在旧值。
  启动/重启只在进程拉起时提示「正在启动」，待状态真正变为 `Running` 才提示「已启动」，
  中途崩溃或退出提示失败（`pending_start` 跟踪迁移）。
  控制台日志支持滚动查看历史：键盘 `j`/`k`、`Ctrl+d`/`Ctrl+u`、`gg`/`G`（聚焦控制台时），
  以及**鼠标滚轮**（向上看更早、向下回到底部）；贴底时自动跟随新日志，向上查看历史时
  增量追加会补偿偏移保持阅读位置不动。滚动状态与窗口换算统一走可复用的
  `widgets::ScrollState` / `widgets::scroll_window`（见「其它设计」）。
  全局启用鼠标捕获，终端自身不再滚动缓冲区——滚轮只会驱动 TUI 内部滚动区，不会翻出进入
  TUI 前的命令行历史。
- 响应式布局组件（`tui/ui/panes.rs`）：所有页面统一使用终端宽度 >= 120 列并排显示列表 + 详情；低于 120 列只显示当前聚焦的一栏。
  Servers 页默认只显示服务器列表，列表项回车后只显示控制台（自动聚焦输入），`Esc` 回到列表；
  其他「列表 + 详情」页面复用同一组件。
- 打开 TUI 不触碰钥匙串、不拉起远端刷新进程：远端状态读本地缓存，凭证延迟到首次实际发帧时再打开。
- 远端服务器：列表使用限定名 `远端/名称` 并标注来源，控制台历史走 `LogsTail` 路由读取对端日志。
- `server.props` 用只读信息浮层展示 `server.properties` 原文；`workspace.init` 经 `Form` 填名称/目录
  初始化工作区；`workspace.doctor` 后台体检并用信息浮层列出发现。
- 信息浮层（`Modal::Info`）：`j`/`k` 滚动、`PgUp`/`PgDn` 翻页、`Esc`/`q`/`Enter` 关闭。
- EULA：启动遇 `EulaRequired` 时弹 `Confirm`「接受 Mojang EULA」，`y` 接受并重试启动。

## `:` 命令模式

逐段模糊补全（命令→子命令→参数），作用于当前选中，可加范围前缀
（`:1,3server start`、`:%server stop`，`%` = 全部选中）。命令名与 CLI 一致。

### 服务器 `:server …`

| 命令 | 说明 |
| --- | --- |
| `:server list` | 刷新列表 |
| `:server create [name] [--variant v] [--version ver] [--modpack id]` | 新建 |
| `:server install [name]` | 安装/更换核心 |
| `:server start [name]` | 启动 |
| `:server stop [name] [--grace s] [--force]` | 停止 |
| `:server restart [name]` | 重启 |
| `:server status [name]` | 状态 |
| `:server console [name]` | 打开控制台面板 |
| `:server send <cmd>` | 注入命令 |
| `:server logs [name] [--tail n]` | 日志 |
| `:server props [name]` | 查看 server.properties |
| `:server set <key> <value>` | 设置属性（java-version/ram/…） |
| `:server remove [name] [--purge]` | 删除（危险，确认） |
| `:server link [name] --dir <path>` | 链接外部目录 |
| `:server version [name]` | 版本信息 |

### 备份 `:server backup …`

| 命令 | 说明 |
| --- | --- |
| `:server backup create [name] [--label s] [--scope a,b] [--no-reuse]` | 创建 |
| `:server backup list [name]` | 列表 |
| `:server backup restore [name] <snapshot>` | 恢复（危险） |
| `:server backup delete [name] <snapshot>` | 删除（危险） |
| `:server backup verify [name] <snapshot>` | 校验 |
| `:server backup prune [name] [--keep n]` | 清理（危险） |

### Mod `:server mod …`

| 命令 | 说明 |
| --- | --- |
| `:server mod list [name]` | 列出 |
| `:server mod add <project>` | 添加 |
| `:server mod remove <file>` | 移除 |
| `:server mod disable <file…>` | 停用 |
| `:server mod update [name]` | 更新 |
| `:server mod outdated` | 可更新项 |
| `:server mod fix [name] [--from-log] [--yes]` | 修复 |

### 其它组

| 命令组 | 命令 |
| --- | --- |
| Java | `:java list` · `scan` · `install <major>` · `uninstall <major>` |
| Remote | `:remote list` · `connect <host>` · `reconnect <name>` · `status [name]` · `ping <name>` · `disconnect <name>` · `revoke <name>` · `serve [--listen addr]` |
| Workspace | `:workspace init` · `list` · `use <name>` · `remove <name> [--purge]` · `doctor` |
| Plugin | `:plugin list` · `install <ref>` · `update <id>` · `setup <id>` · `remove <id>` · `enable/disable/start/stop/restart <id>` · `status [id]` · `ops <id>` · `call <id> <op>` · `config <id>` · `grant/revoke <id> <cap>` · `block/unblock/quarantine/release <id>` · `logs <id>` · `verify <id>` · `rollback <id>` · `revocations` · `doctor` |
| 平台 | `:doctor` · `:config show\|set\|unset\|edit` · `:version` · `:update` · `:tui` |

### TUI 本地命令

| 命令 | 说明 |
| --- | --- |
| `:q` / `:quit` / `:qa` | 退出 |
| `:w` / `:reload` | 刷新当前面板 / 重新扫描注册表与远端缓存 |
| `:help [topic]` | 帮助；`:help server` 看该组 |
| `:keymap` | 键位浏览器 |
| `:theme <name>` | 切换主题 |
| `:sort <key>` | 列表排序（name/status/origin/uptime） |
| `:notice [br\|tr\|bl\|tl] [width <n>] [border on\|off]` | 调整右下角通知组件：切角落 / 最大宽度 / 是否画边框；空参数显示当前配置 |
| `:filter <expr>` | 过滤（`status:running origin:local`） |
| `:select <range>` | 选中范围（`1,3`、`%`、`status:crashed`） |
| `:echo <msg>` | 状态栏提示 |
| `:clear` | 清空控制台显示（不动日志文件） |
| `:log-level <lvl>` | 调整日志级别 |
| `:export <path>` | 导出当前视图为文本 |
| `:history` | 命令历史选择器 |

### 参数补全来源

| 参数类型 | 候选 |
| --- | --- |
| 服务器名 | 注册表 + 远端缓存 |
| snapshot | 选中服务器的备份列表 |
| Java major | 已注册运行时 + 已发布 LTS |
| remote 名 | 配置 `[remotes.*]` |
| plugin id | 已安装插件 |
| 属性 key | `java-version/ram/autostart/backup-scope` |
| 枚举 | `variant`、`scope`、`theme`、`log-level` |
| 文件 | 当前服务器目录下的 jar / 配置 |

## Insert 模式（控制台输入 / 搜索）

| 键 | 作用 |
| --- | --- |
| 任意字符 | 进入输入缓冲 |
| `Backspace` / `Delete` | 删除 |
| `←` / `→` / `Home` / `End` | 行内移动 |
| `↑` / `↓` | 命令历史 |
| `Enter` | 发送 / 提交 |
| `Tab` | 补全 |
| `Esc` | 回 Normal（不发送） |

单行输入统一由 `tui/edit.rs` 的 `LineEdit` 处理（文本 + 光标，按字符计数，CJK 友好），
控制台 / `:` 命令 / `/` 搜索共用；`↑`/`↓` 在控制台输入回看命令历史。
输入激活时把**真实终端光标**放到输入位置（`visible_window` 负责超长文本横向滚动并
给出光标显示列），中文输入法候选框会跟随光标，不会因光标停在屏幕角落而把整屏顶走。

## 其它设计

| 设计 | 说明 |
| --- | --- |
| 计数前缀 | `3j`；`2Space s` 对前 2 台生效 |
| 寄存器 | `y` 复制名、`Y` 复制路径、`p` 粘贴进输入；`"` 前缀选寄存器（预留） |
| 收藏/标记 | `m` 收藏服务器，`'` 跳转；收藏置顶 |
| 跳转历史 | `Ctrl-o`/`Ctrl-i` 在面板/服务器/快照间前后跳 |
| 搜索 | `/` 过滤；`n`/`N` 循环；高亮 |
| 多选 | Select 批量操作 |
| which-key | 前缀键后底部列出可续键 |
| 命令历史 | `:` 里 `↑`/`↓` 或 `:history` |
| 状态栏 | 左：模式徽标 + 焦点；中：pending 键；右：toast/进度 |
| 角落通知组件 | 右下角统一承载进度条 / 加载态 / 提示 / 状态，见下节「右下角提示 / 状态 / 进度组件」 |
| 列对齐 | 浮层 / 列表的多列按**显示宽度**对齐（CJK 记 2 列，`unicode-width`）；列间统一间距，键位列右补空格到最宽项 |
| 浮层背景 | 帮助 / 键位浏览器清空主体区再绘制（模态）；which-key 与表单 / 确认浮层叠加于内容之上 |
| 帮助浏览器 | `?`/`:keymap`：分组列出键位与 `:` 命令，可搜索 |
| 主题 | dark / light / high-contrast / 无色（纯符号） |
| 危险操作确认 | 删除/恢复等 → 确认浮层（`Confirm`）；删除/恢复需输入快照 id 确认，`Esc` 取消 |
| 列表行选择 | 非服务器页（备份/Java/插件/配置）用 `j`/`k` 移动行选中，`▸` 标记当前行 |
| 可恢复 | 删除进 `.mcsup-trash`、停用进 `mods/disabled`，TUI 标注「可恢复」 |
| 远端只读提示 | 远端服务器只读操作标 `只读`，写操作提示「在远端执行」 |
| 鼠标 | 启用鼠标捕获（`EnableMouseCapture`），滚轮由 TUI 消费：滚动当前可滚动区（控制台 / 信息浮层），**不**让终端滚动缓冲区翻出进入 TUI 前的命令行历史；点击 / 移动暂忽略 |
| 滚动组件 | `widgets::ScrollState` + `widgets::scroll_window`：可复用的滚动视口状态（`from_bottom`，0 = 贴底跟随最新）与可视窗口换算；控制台日志、信息浮层等任何长内容复用同一组件 |
| 取消/幂等 | 长操作可 `Esc` 取消；重复启动幂等 |

## 右下角提示 / 状态 / 进度组件

屏幕**角落**（默认右下）只有一个浮层表面，统一承载三类信息，代码在
`tui/notice.rs`（状态）与 `widgets::notice_panel`（渲染）。

### 承载内容

| 形态 | 展示 | 生命周期 |
| --- | --- | --- |
| 进度任务（定长） | spinner + 标题 + 进度条 + 百分比 + 步骤 | 持续到任务结束 |
| 进度任务（不定长 / 加载态） | spinner + 标题 + 脉冲条 + 步骤 | 持续到任务结束 |
| 瞬时提示（成功 / 信息 / 警告 / 错误） | 级别图标 + 标题 + 详情 | 短暂停留后自动消失 |
| 持久状态 | 级别图标 + 标题 + 详情 | 常驻直到被替换 / 清除 |

### 进度条视觉与动画

- **配色**：已走过的填充段用主题色（`accent`，加粗），未走到的轨道用灰色（`faint`，
  视觉上像半透明底轨）。
- **定长进度**：目标比例由后台快照更新（约 100ms 一次）；看板每帧把「显示比例」
  按指数平滑逼近目标，因此 `10% → 20%` 会过渡成多帧的小步前进，而不是瞬间跳变。
- **不定长 / 加载态**：脉冲条为「跑马灯」动画——高亮线段从左侧进入、向右滑动、
  从右侧退出、再从左侧出现；相位 `NoticeBoard::phase` 按 50ms 固定节拍推进
  （约 20 帧/秒，与 spinner 帧解耦，不依赖字形首字节）。
- **刷新节拍**：事件循环每 50ms 重绘一帧（约 20 帧/秒）；后台进度快照约 10 次/秒，
  渲染层再对进度条做逐帧平滑插值。

### 规则（硬性）

1. **唯一入口**：所有「屏幕角」信息必须登记到 `NoticeBoard`，渲染层只认它；
   **禁止**在任何页面或组件里另画角标浮层，否则多个任务会互相覆盖、闪烁。
2. **不叠放**：角落同一时刻只显示一条。多条并存时按**优先级 + FIFO**仲裁
   （见下），其余排队并显示 `+N` 角标，绝不把两个进度条画在同一块区域。
3. **提示不被饿死**：优先级 `错误 > 警告 > 成功 > 信息 > 进行中任务`。瞬时提示
   可抢占长任务，过期后自动让位——一个跑几分钟的安装不会让「已删除快照」这类
   提示一直看不到。同优先级按进入顺序（先到先展示）。
4. **失败不静默**：后台任务结束一律发终态（成功 / 失败），任务若在首个事件前
   就失败也补建一条终态消息。失败停留更久、标红。
5. **与浮层仲裁**：模态表单 / 确认 / 选择、帮助与键位浏览器是用户主动打开的
   焦点，优先级高于角落角标——这些浮层打开时角标让位（不覆盖正在操作的内容）。
6. **列表项只显示加载态**：某服务器有进行中的任务时，列表状态列显示旋转
   `加载中` 徽标；进度条与步骤文本统一在角落呈现，列表项不重复画进度。

### 仲裁优先级

```text
错误消息 110 > 警告消息 100 > 成功消息 90 > 信息消息 80 > 进行中任务 60
```

### 自定义配置（`NoticeConfig`）

常用外观与节奏集中在 `NoticeConfig`，经 `:notice` 命令或 `NoticeBoard::set_config`
调整（全局一份）。字段：

| 字段 | 含义 | 默认 |
| --- | --- | --- |
| `corner` | 角落：`BottomRight` / `TopRight` / `BottomLeft` / `TopLeft` | `BottomRight` |
| `max_width` | 面板最大宽度（列，窄屏仍自适应收窄） | `50` |
| `border` | 是否画边框 | `true` |
| `panel_title` | 边框标题 | ` 提示 ` |
| `show_title` | 是否显示标题行 | `true` |
| `show_detail` | 是否显示详情 / 步骤行 | `true` |
| `spinner_frames` | spinner 动画帧 | braille 帧序列 |
| `tick` | 动画节拍 | `100ms` |

### 扩展方式

- **新增一种通知形态**：在 `NoticeKind` 加一个变体，并在 `widgets::notice_panel`
  补一个渲染分支即可；仲裁、优先级、过期、队列、列表加载态全部自动复用。
- **新增一个耗时任务**：构造 `Notice::progress(key, title, stage)`（服务器类任务
  加 `.with_subject(name)` 让列表项显示加载态），执行中 `with_bytes` 更新进度，
  结束后发 `Msg::NoticeFinish` 转终态。本地安装 / 远程安装共用同一条渲染路径。
- **发一条提示 / 挂一个状态**：`Notice::message(key, title, detail, level, transient)`，
  `transient = true` 为瞬时提示、`false` 为持久状态（用 `NoticeBoard::clear` 撤下）。
- **跨线程投递**：后台只发 `Msg::Notice` / `Msg::NoticeFinish`，状态迁移只在主线程
  `App::tick` 发生，无需锁。动画帧由主线程每帧 `advance` 推进。

## 快捷键架构（可扩展、少出错）

核心思想：**键位是一张数据表，分发、which-key、帮助、文档都从同一份表派生**，
不再在 `match` 里手写分支。

模块（`apps/cli/src/tui/`）：

| 模块 | 职责 |
| --- | --- |
| `keys.rs` | `Mode`、`Chord`（归一化按键）、`Action`（语义命令）、静态 `BINDINGS` 表、`resolve`、`continuations` |
| `command.rs` | `:` 命令注册表（名字/说明/补全），解析成 `Action` |
| `notice.rs` | 右下角提示 / 状态 / 进度看板：`Notice`、`NoticeBoard`、`NoticeConfig` 与优先级仲裁 |
| `app/` | 状态机：`mode`、pending 前缀、选区、命令缓冲；把 `Action` 变成状态变更 |
| `widgets/` | `which_key`、`command_bar`、`confirm`、`header`/`footer`/`panel`/`badge` |
| `ui/` | 布局与面板，只读 `App` |
| `run.rs` | 事件循环：`KeyEvent → Chord → resolve → Action → App` |

关键点：

- **`Chord`**：把 `crossterm::KeyEvent` 归一化成 `(KeyCode, KeyModifiers)`，忽略
  平台差异（Release/Repeat、Shift 大小写）。所有匹配只认 `Chord`。
- **序列绑定**：`Binding { mode, keys: &[Chord], action, desc }`。`keys` 可以是
  多键（`Space s`、`g g`、`Space m l`），天然支持 leader 与 `g` 前缀，无需为
  每层写专门代码。
- **`resolve(mode, prefix, chord)`**：在所有绑定里找「以 `prefix+chord` 开头」的
  项。恰好命中一个完整序列 → `Execute(action)`；还有更长的 → `Pending(新前缀)`
  （同时驱动 which-key）；没有 → `None` 并清空前缀。
- **which-key**：`continuations(mode, prefix)` 从同一张表取「下一键 + 说明」，
  子菜单用 `MENUS` 表标注组名。帮助页也从 `BINDINGS` 生成。
- **新增快捷键 = 往 `BINDINGS` 加一行**（+ 若需要，在 `App::apply` 处理该
  `Action`）。无需改事件循环、无需改 UI、无需手写 which-key。
- **`:` 命令**：`command.rs` 维护 `(名字, 说明, Action)` 表；`parse` 取第一个词
  匹配并补全。新增命令同样是一行，补全自动生效。
- **测试**：`keys.rs` 的 `resolve`/`continuations` 与 `command.rs` 的 `parse`
  是纯函数，单测覆盖；渲染用 `TestBackend` 快照。

### 示例（新增一个「锁定服务器」动作）

```rust
// keys.rs 的 BINDINGS 表里加一行
Binding { mode: Mode::Normal, keys: &[SPACE, k('K')],
          action: Action::LockSelected, desc: "锁定服务器" },
// app::apply 里加一个分支处理 Action::LockSelected
```

which-key、帮助页、本文档的键位表随之只需补一行说明——分发与提示不写第二遍。

## 实现状态

**已接线（真实 service，`tui/live.rs`）**：

- 页签栏（顶部，`1-8` / `Tab` 切换）。
- 服务器：列表（`registry.list`）、实时状态（`lifecycle.statuses`）、控制台历史
  （`lifecycle.log_watch_tail`）、启动 / 停止 / 重启（`lifecycle.start/stop`，异步且按
  服务器串行，启动中收到停止会排在启动之后执行，不阻塞界面）、
  新建（`registry.create` + `lifecycle.install_jar_checked`，变体/版本选择器 + 名称表单，异步；
  整合包走「项目搜索 + 版本」选择器，按清单固定加载器版本后再布置文件）、
  删除（`lifecycle.remove_server`，注销 / 连磁盘数据一起删，需输入服务器名确认）、
  重装核心（按已注册变体/版本 `install_jar_checked`）、版本信息（注册表 + 核心状态）、
  链接外部目录（`registry.link`）、查看属性（`ServerPropsService::read` → 信息浮层）、
  启动 EULA 确认（`EulaRequired` → 接受并重试）。
- Java：运行时列表（`java.list`）、扫描（`java.scan`，异步）、安装
  （`java.install`，表单选大版本/包类型，异步）、注销/卸载（`java.uninstall`，经确认浮层）。
- Mod：列表（`mods.list`，异步：后台 tokio 任务读取，经消息通道回填 UI）；
  停用（`mods.disable`）、移除（`mods.remove`，确认后移入回收站）、更新
  （`mods.plan_update` → 确认 → `apply_update`）、可更新项（`mods.plan_update` 仅提示）；
  修复（`mods.plan_fix` / `plan_fix_from_log` → 确认 → `apply_fix`，含 Java 切换与安装）。
- 备份：选中服务器的快照列表（`backup.list`）；创建 / 删除 / 校验 / 清理 / 原地恢复
  （`backup.create/delete/verify/prune/restore`，异步：`spawn_blocking` 后台执行，
  删除 / 恢复经确认浮层并需输入快照 id）。
- 插件：已安装插件列表（`plugins.list`）、启用 / 停用 / 启动 / 停止 / 状态
  （`plugins.enable/disable/start/stop/status`，作用于插件页选中行）；安装（来源表单 +
  待授权能力确认）、更新（按记录来源）、回滚（确认）、卸载（输入 id 确认）、
  能力授予 / 撤销（选择器 + 确认）、校验产物（`PluginArtifactVerifier::verify_installed`）、
  查看日志（`plugins.logs` → 信息浮层）。
- 远端 / 配置：读平台配置（`config.toml` 的 `remotes` 与基础项）；连接（探测 → 指纹确认 →
  配对，保存凭证与配置，仅直连）、ping（探测 + 认证 Ping）、reconnect（校验指纹 → 认证 → 同步）；
  配置项设置 / 重置（`Config::set/unset` 原子写盘）；工作区列表、切换、初始化与体检
  （`workspaces.list` / `set_current` / `init`、`DoctorService::run`）。
- 本地交互：主题（`:theme` / `Space v t`）、排序（`:sort` / `Space v s`）、
  `:echo` / `:clear` / `:reload`、which-key、命令补全、多选、帮助 / 键位浏览器。

**异步桥**：TUI 事件循环是阻塞的；`mods.list` 等异步读在后台 tokio 任务里跑，
完成后经 `std::sync::mpsc` 发 [`Msg`]，主循环每帧 `App::tick` 排空并刷新。
`run` 用 `tokio::runtime::Handle::current().spawn` 调度，不阻塞 UI。耗时任务的
阶段 / 进度事件由 `UiTaskObserver`（实现 `port::TaskObserver`）汇聚成 `Msg::Notice`
送回，右下角看板统一渲染（见「右下角提示 / 状态 / 进度组件」）。

**待接线**：其余 `:` 命令仍为接线中（如 `server mod add`、`workspace remove`、
`config edit`、`plugin setup/call`、`remote disconnect/revoke`）。
写动作继续复用同一异步桥 + 表单 / 确认 / 信息浮层逐步接入。

接法固定：读走 `tui/live.rs` 的 `tab_rows`，动作在 `app::run_id` 加分派；新增
快捷键仍是往 `keys::BINDINGS` 加一行。
