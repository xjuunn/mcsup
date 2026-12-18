# TUI 设计（`mcsup tui`）

本文件是 TUI 的**权威设计**：模式、键位、页面菜单、leader 菜单、交互约定与
快捷键架构。代码落点在 `apps/cli/src/tui/`。

> **变更同步（硬性）**：任何对 TUI 键位、模式、页面菜单、leader 菜单、组件或
> 交互的调整，必须同步更新本文件；反之，改本文件后实现必须跟上。键位以
> `tui/keys.rs` 的绑定表为准，本文件与之保持一致，二者不一致视为缺陷。

## 设计原则（参考 Helix）

| Helix 概念 | mcsup 落地 |
| --- | --- |
| 模式化（Normal / Insert / Select） | Normal 导航操作、Insert 输入、Select 多选服务器 |
| 选择先行 | 先选中服务器（可多选），`Space` 动作作用于选区 |
| 不依赖 Ctrl | 主键位不用 Ctrl；`Ctrl+d/u` 半页、`Ctrl+o/i` 跳转历史作为可选加速 |
| `Space` leader + which-key | 按前缀弹候选，逐层收窄，状态栏实时预览 |
| `g` 两段 goto、`G` 到底 | `g g` 顶、`G` 底；`g` 前缀统一跳转 |
| 计数前缀 | `3 j` 下移 3 行 |
| 页面菜单 | 底部默认只提示 `Space` 菜单；按 `Space` 展开当前页签二级动作，宽度不足自动收起 |
| 多选区 | Select 模式选多台服务器，批量操作 |
| jumplist / 搜索 | `Ctrl-o`/`Ctrl-i`；`/` 搜索 + `Ctrl+n`/`Ctrl+p` 循环匹配 |

## 模式

| 模式 | 进入 | 行为 | 退出 |
| --- | --- | --- | --- |
| Normal | 默认 | 导航、选择、页面菜单、leader、搜索 | `Esc` 到顶层 / `q` |
| Insert | 控制台 `i`/`Enter` | 字符进输入缓冲，`Enter` 提交 | `Esc` |
| Select | `V` | 服务器 / Mod / 快照列表多选，动作作用于全部选中 | `Esc` 清空 |
| Search | `/` | 聚焦当前页顶部过滤输入并实时过滤（Help 不支持） | `Enter` 确认，`Esc` 清除并退出 |
| Leader pending | `Space` / `g` | 等待下一键，超时 1.5s 或 `Esc` 取消 | 选完执行 |
| Overlay | `?` / 危险操作 | 模态：帮助、which-key、确认 | `Esc` / `y`·`n` |

## 页签

顶部页签栏，每个页签一个领域，快捷键 `1`–`7` 直达或 `Tab`/`Shift+Tab`/`[` `]` 循环：

| # | 页签 | 内容 |
| --- | --- | --- |
| 1 | 服务器 | 服务器列表 + 控制台（列表/控制台分栏，`h`/`l` 切焦点） |
| 2 | 备份 | 服务器 → 快照列表 → 快照详情主从页 |
| 3 | Java | 已注册 Java 运行时 |
| 4 | 远端 | 已配对远端 |
| 5 | 插件 | 已安装插件 |
| 6 | 配置 | 平台配置 |
| 7 | 帮助 | 键位概览 |

Mod 不再占用顶级页签：在服务器页按 `v` 打开该服务器的资源菜单（控制台 / 备份 /
Mod），选择 Mod 进入固定该服务器上下文的 Mod 子页；`Esc` 返回服务器页。

## 全局键位

| 键 | 作用 |
| --- | --- |
| `Space` | 打开当前页菜单（展开二级动作）；未命中页菜单时进入 leader 子菜单 |
| `?` | 帮助浮层 |
| `Esc` | 回退一级：浮层→Insert→Select→Normal；清 pending 前缀 |
| `Tab` / `Shift+Tab` / `[` `]` | 下一 / 上一页签（窄屏页签栏自动滚动保持当前页签可见，两端显示 `‹`/`›`） |
| `1`…`7` | 直达第 N 个页签 |
| `h` / `l` | 聚焦列表 / 控制台（Servers 页）；备份页聚焦服务器 / 快照栏 |
| `/` | 聚焦当前页顶部过滤输入并实时过滤列表（Help 不支持）；`Ctrl+n`/`Ctrl+p` 下一个/上一个命中（过滤中按 `Esc` 清除） |
| `q` | 关闭当前浮层/面板；顶层再按退出 |
| `Ctrl+C` | 强制退出（Insert 里先清空输入） |
| `Ctrl+o` / `Ctrl+i` | 跳转历史后退 / 前进 |
| 计数 `1-9` | 前缀修饰下一个动作 |

## Normal 模式

| 键 | 作用 |
| --- | --- |
| `h j k l` / `↑↓` | 左/下/上/右（j/k 列表移动，h/l 切面板） |
| `←` / `→` | Mod 页切换内部视图（已安装 / 问题 / 可更新） |
| `Ctrl+d` / `Ctrl+u` | 下/上翻半页 |
| `g g` / `G` | 到顶 / 到底 |
| `{` / `}` | 上一组 / 下一组 |
| `V` | 进入 Select（多选） |
| `v` | 服务器页打开资源菜单（控制台 / 备份 / Mod） |
| `%` | 全选当前列表 |
| `y` | 复制服务器名；`Y` 复制路径；`p` 粘贴到控制台输入 |
| `m` | 收藏/取消收藏当前服务器（收藏置顶）；`'` 在收藏间循环跳转 |
| `Enter` | 打开选中项 |
| `o` | 为选中服务器打开控制台面板 |
| `i` | 聚焦控制台输入（Insert） |
| `g s` / `g b` / `g p` / `g j` / `g r` | 跳到 服务器/备份/插件/Java/远端 选择器 |
| `Space` | leader |

页面顶部固定过滤输入框（Servers / Backups / Mods / Java / Remote / Plugins / Config 共用）：
打开页面时不自动聚焦，`j`/`k`/`↑`/`↓` 正常移动列表；按 `/` 或点击输入框才聚焦并实时过滤当前列表。
过滤输入中字符进入输入框（含 `j`/`k`），`↑`/`↓` 在过滤后的可见项间移动，`Tab`/`Shift+Tab` 切换页签并清除过滤，
`Enter` 确认保留过滤并回到 Normal，`Esc` 清空过滤并回到 Normal；浏览态存在过滤词时 `Esc` 先清除过滤。
Help 页不显示过滤输入框。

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

顶层 `Space` 先打开当前页菜单（见「页面菜单」）；未命中页菜单时继续走全局
leader 动作与子菜单。页面动作只保留在 `menu.rs` 一份表里（`keys.rs` 不再重复
定义 `Space s/x/R/...`）：

| 键 | 动作 | 键 | 动作 |
| --- | --- | --- | --- |
| `f` | 过滤/查找选择器 | `?` | 键位帮助 |
| `q` | 退出 |  |  |

子菜单（`Space` + 组键 → 二级键）：

| 组 | 前缀 | 二级动作 |
| --- | --- | --- |
| Backup | `Space B` | `c` create · `l` list · `r` restore · `d` delete · `v` verify · `p` prune |
| Mod | `Space m` | `l` list · `a` add · `r` remove · `D` disable · `u` update · `o` outdated · `f` fix |
| Java | `Space j` | `l` list · `s` scan · `i` install · `u` uninstall |
| Remote | `Space r` | `l` list · `c` connect · `r` reconnect · `s` status · `p` ping · `d` disconnect · `v` revoke |
| Workspace | `Space w` | `i` init · `l` list · `u` use · `r` remove · `d` doctor |
| Plugin | `Space P` | `l` list · `i` install · `u` update · `k` rollback · `e` enable · `D` disable · `s` start · `x` stop · `t` status · `c` call · `S` setup · `g` grant · `v` revoke · `V` verify · `L` logs · `X` remove |
| Goto | `Space g` | `s` 服务器 · `b` 备份 · `p` 插件 · `j` Java · `r` 远端 · `d` 详情 |
| View | `Space v` | `t` 主题 · `s` 排序 · `c` 列开关 · `z` 最大化面板 · `h` 隐藏侧栏 |
| Config | `Space C` | `s` show · `e` set · `u` unset · `E` edit |
| Theme | `Space t` | 主题选择器（dark / light / high-contrast …） |

which-key：按 `Space` 立即在底部列出可续键；再按组键列出二级；`Esc`/超时取消。

## 表单 / 选择浮层

浮层组件统一封装在 `form.rs`，供后续复用：`Form`（列表 + 行内编辑表单）、`Picker`
（带过滤的列表选择，可显示加载中）、`Confirm`（危险操作 / EULA 确认）。

过滤输入统一封装在 `filter.rs`（状态 / 编辑 / 匹配）与 `widgets/filter.rs`（渲染 / 点击），
页面、`Form`、`Picker` 共用；打开时不自动聚焦，仅 `/` 或点击输入框聚焦。

### `Form`：列表 + 行内编辑

一次显示**全部字段列表**：浏览态左侧显示 label、右侧显示当前值，选中行高亮；
回车在右侧值上**就地编辑**（文本直接改字符、选择项用左右键切换），无需额外弹窗
或逐项步骤。所有表单（服务设置 / 服务器属性 / Java / 建服 / 远端 / 插件 / 配置 / 工作区）
共用同一交互。

| 操作 | 键 |
| --- | --- |
| 选择字段 | `↑` / `↓` 或 `j` / `k`（也支持 `Tab` / `Shift+Tab`） |
| 聚焦过滤输入 | `/` 或点击顶部过滤输入框 |
| 过滤输入 | 字符 / `Backspace` / `Delete` / `←` `→` / `Home` `End`，实时过滤可见字段（匹配键名 / 标签 / 值，大小写不敏感） |
| 过滤输入中移动字段 | `↑` / `↓`、`Tab` / `Shift+Tab`，在过滤后的可见字段间循环 |
| 过滤输入确认 | `Enter`（保留过滤词并回到字段浏览态） |
| 过滤输入取消 / 清除 | `Esc`（清空过滤词并回到字段浏览态） |
| 进入行内编辑 / 打开选择列表 | `Enter` |
| 编辑态确认 | `Enter` |
| 编辑态取消（还原原值） | `Esc` |
| 文本编辑 | 字符 / `Backspace` / `Delete` / `←` `→` / `Home` `End` |
| 少量选择项切换 | 编辑态 `←` / `→`、`h` / `l`、`Tab` / `Shift+Tab`、`↑` / `↓`、空格 |
| 保存全部修改 | `Ctrl+S`（或 `S`） |
| 取消整个表单 | 浏览态 `Esc`（存在过滤词时先清除过滤，再按一次取消） |

表单顶部固定显示过滤输入框（与页面 / `Picker` 共用同一过滤组件）：输入实时收窄字段列表，过滤后导航与
编辑只作用于可见字段，`Ctrl+S` 仍提交全部字段；校验失败的目标字段被过滤隐藏时自动
清除过滤并定位过去。

字段校验与动态选项：

- 数字字段（如内存）只接受数字，字母 / 特殊字符被过滤；确认或保存时校验范围
  （内存 `128`–`1048576` MiB，允许留空表示未设置），不合法时停留在编辑态并在
  表单底部显示错误提示。必填字段为空时同样拒绝保存并定位到该字段。
- 静态选项 ≤4 项时回车进入行内切换；超过 4 项或 `Dynamic` 字段（如 Java 大版本、
  Java 安装 major）回车打开选择列表面板。动态字段在回车时向 `DataSource::field_choices`
  实时取候选值；选择或取消后自动返回原设置表单并保持字段列表状态。
- 可选字段（如 `java-version`、`ram`）可留空或选择列表首项「不设置（使用默认）」，
  保存时清空显式设置（`ServerSettingsService::unset`），恢复系统自动选择 / 平台默认行为；
  列表中空值显示为「（默认）」。

鼠标：点击字段行选中，双击进入编辑 / 打开选择列表；行内编辑选择项时点击值两侧箭头切换取值；底栏按钮（编辑/选择、保存、取消）可点击。

### `Picker`：带过滤的列表选择

顶部固定过滤输入行（打开时不自动聚焦，`/` 或点击聚焦），下方为候选列表，列表高度有上限、超长滚动。

| 操作 | 键 |
| --- | --- |
| 选择候选项 | `↑` / `↓` 或 `j` / `k`（也支持 `Tab` / `Shift+Tab`） |
| 跳到首 / 末（列表选中） | 浏览态 `Home` / `End` |
| 聚焦过滤输入 | `/` 或点击顶部过滤输入框 |
| 过滤输入 | 字符 / `Backspace` / `Delete` / `←` `→` / `Home` `End`，实时过滤候选项 |
| 过滤输入中移动选中 | `↑` / `↓`、`Tab` / `Shift+Tab`，在过滤后的可见候选项间循环 |
| 过滤输入确认 | `Enter`（保留过滤词并回到列表浏览态；整合包项目列表过滤非空时直接触发远端搜索） |
| 过滤输入取消 / 清除 | `Esc`（清空过滤词并回到列表浏览态） |
| 选中 | 浏览态 `Enter` |
| 远端搜索（整合包项目列表） | 过滤非空时 `Enter` |
| 取消 | 浏览态 `Esc`（存在过滤词时先清除过滤，再按一次取消） |

加载态：拉取版本等异步列表时，弹窗**不关闭**，原地显示「加载中…」，就绪后在同一
弹窗内显示列表；失败时在弹窗内显示错误（`Esc` 取消）。

整合包项目列表额外开启「回车检索」：过滤框非空时 `Enter` 用该关键词重新拉取，
结果就绪后清空过滤；清空过滤后 `Enter` 才选中当前项。其余列表 `Enter` 始终选中。

### 使用位置

- 服务设置（`Space S`）：Java 大版本、内存、自启，列表行内编辑后 `Ctrl+S` 保存，经 `ServerSettingsService` 落盘。
- 服务器属性（`Space e` / 服务器页菜单 `e`）：以 `Form` 列出 `server.properties` 的全部键值，
  顶部过滤输入框可按属性名 / 值实时筛选，行内编辑后 `Ctrl+S` 只写入相对打开时发生改动的项并提示「重启生效」；无改动时提示未修改。
  读写复用 `commands::props` 的本地 / 远端后端；文件尚未生成时不打开空表单而是提示首次启动后生成。
- 新建服务器（`Space N` / 服务器页菜单 `N`）：与 CLI 同序 —— `Picker` 选变体（选中后弹窗
  原地转「加载中」）→ 版本就绪后同弹窗 `Picker` 选版本 → `Form` 输入名称 → 后台登记并下载核心。
  选中的变体若为整合包（`modrinth` / `curseforge`），改为：`Picker` 搜索整合包项目（可回车
  换关键词）→ `Picker` 选版本 → `Form` 输入名称，后台先按清单登记并装固定版本加载器，再铺文件。
- 删除服务器（`Space d` / 服务器页菜单 `d`）：`Picker` 选「仅注销」或「注销并删除磁盘数据」
  → `Confirm` 输入服务器名确认 → 同步执行；运行中的服务器由 service 拒绝删除。
- Mod 修复（`Space m f` / Mod 页菜单 `f`）：`Picker` 选「按元数据检查」或「按启动日志归因」
  → 后台分析 → `Confirm` 展示计划摘要 → 后台执行（计划含 Java 切换时先安装并绑定 Java）。
- 插件安装 / 更新 / 回滚（`Space P i` / `u` / `k`）：安装经 `Form` 输入来源（GitHub 链接 / URL /
  本地路径）并确认后后台安装；更新按记录里的安装来源重新拉取；回滚切到上一版本。安装 / 更新后
  若申请了需授权能力，弹 `Confirm` 列出能力并一次性授权；TUI 不自动启动界面向导。
- 插件配置向导（`Space P S` / 插件页菜单 `S`）：挂起 TUI 并恢复终端，复用 CLI 的交互式
  `plugin setup` 向导，退出后重建 TUI 并用短暂提示报告结果；安装向导里的配置字段在此时补全。
- 插件调用（`Space P c` / 插件页菜单 `c`）：`Form` 填操作名与 JSON 输入（默认 `{}`），后台调用
  `plugins.call`，结果以只读信息浮层展示。
- 远端连接（`Space r c` / 远端页菜单 `c`）：`Form` 填地址 `host[:port]`、名称（可留空自动命名）、
  配对码与是否只读 → 后台探测 → `Confirm` 展示对端信息与证书指纹 → 后台配对、保存凭证与配置并
  预热缓存（TUI 仅支持直连，SSH 目标请用 CLI）。
- 服务器属性：`server.props` 打开交互式属性设置表单（`Form`），按需保存改动项；核心安装 /
  版本信息 / 日志 / 发送命令不再单独暴露菜单项，日志与控制台输入统一走 `c` 控制台。
- 服务器资源菜单（服务器页 `v`）：`Modal::ServerResources` 列出「控制台 / 备份 / Mod」
  （快捷 `c` / `b` / `m`，`j`/`k` 或 `↑↓` 选择，`Enter` 打开，`Esc` 关闭；项可点击）。
  仅当恰好选中一台服务器时可用，多选时提示先单选；`v` 是服务器页菜单项，因此会
  优先于全局 `Space v` 视图菜单。
- Mod 页（固定进入时的服务器上下文，`Esc` 返回服务器页）：顶部为可点击的内部视图标签
  「已安装 / 问题 / 可更新」，`←`/`→` 或页菜单 `t` 循环切换；问题视图包含风险、
  缺依赖或适配非可用项，更新视图依赖更新检查结果。列表支持 `V` 多选（`j`/`k` 扩展、
  `x` 切换、`%` 全选、`;` 收起、`Esc` 清空），停用 / 移除对全部选中文件批量执行，
  移除先确认再移入回收站；`server.mod.add`（`Space m a` / Mod 页菜单 `a`）
  用 `Form` 填项目与可选版本 → 后台 `mods.plan_install` → 展示摘要并确认 → `mods.install`；
  `server.mod.disable` 停用（移入停用目录）、`server.mod.remove` 确认后移入回收站、
  `server.mod.update` 检查更新 → 确认计划 → 执行、`server.mod.outdated` 仅提示可更新项。
- 插件管理（插件页选中行）：`plugin.remove` 输入插件 id 确认后卸载；`plugin.grant` / `plugin.revoke`
  用 `Picker` 选能力并确认授予 / 撤销。
- `config.show` 切到配置页；`config.set` / `config.unset` 用 `Picker` 选配置键 → `Form` 填值 / `Confirm` 重置；
  `config.edit`（`Space C E` / 配置页菜单 `e`）挂起 TUI 打开编辑器，退出后校验配置可解析并恢复界面，
  与 CLI `config edit` 共用写入与校验口径。
- `server.set` 打开服务设置表单；`server.link` 经 `Form` 填目录路径与名称后注册外部目录。
- `workspace.list` / `workspace.use` 用 `Picker` 列出工作区并切换当前工作区；`workspace.remove`
  （`Space w r` / 配置页菜单 `x`）先用 `Picker` 选工作区，再选仅注销或连同磁盘目录删除，最后输入
  工作区名确认，经 `WorkspaceService::remove` 执行。
- `plugin.verify` 后台校验选中插件产物；`plugin.logs` 后台读取日志并用只读信息浮层展示；
  `remote.ping` 后台 ping、`remote.reconnect` 后台重连远端页选中远端。
- 远端状态 / 断开 / 撤销：`remote.status` 用信息浮层展示目标、接入方式、只读、指纹与凭证；
  `remote.disconnect` 经确认后复用 CLI 的断开核心（通知对端、删本地配对 / 凭证 / 缓存、撤回当前
  工作区）；`remote.revoke` 在 `Form` 填客户端 id 或名称后离线撤销 serve 端记录；远端页菜单 `f`
  刷新列表。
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
- 搜索与过滤：`/` 进入搜索并输入关键词，`Enter` 确认后只显示匹配项，标题显示「匹配数/总数 · 关键词」；`Ctrl+n`/`Ctrl+p` 在可见匹配间循环，`Esc` 清除过滤。过滤仅作用于当前页签，切换页签自动清除；Help 页提示不可筛选。
- 视图开关：`Space v c` 在完整列与「仅状态/名称」紧凑列间切换；`Space v z` 最大化当前聚焦面板；`Space v h` 隐藏左侧栏并聚焦控制台，再按恢复列表。
- 收藏与跳转：`m` 切换当前服务器收藏并在名称前显示 `★`、置顶收藏项；`'` 跳到下一个收藏。`Ctrl+o`/`Ctrl+i` 在页签、服务器与行选中变化间前后跳转。
- 响应式布局组件（`tui/ui/panes.rs`）：所有页面统一使用终端宽度 >= 120 列并排显示列表 + 详情；低于 120 列只显示当前聚焦的一栏。
  Servers 页默认只显示服务器列表，列表项回车后只显示控制台（自动聚焦输入），`Esc` 回到列表；
  其他「列表 + 详情」页面复用同一组件。
- 打开 TUI 不触碰钥匙串、不拉起远端刷新进程：远端状态读本地缓存，凭证延迟到首次实际发帧时再打开。
- 远端服务器：列表使用限定名 `远端/名称` 并标注来源，控制台历史走 `LogsTail` 路由读取对端日志。
- `server.props` 用 `Form` 编辑 `server.properties`，保存时仅写入改动项并提示重启生效；
  `workspace.init` 经 `Form` 填名称/目录初始化工作区；`workspace.doctor` 后台体检并用信息浮层列出发现。
- 信息浮层（`Modal::Info`）：`j`/`k` 滚动、`PgUp`/`PgDn` 翻页、`Esc`/`q`/`Enter` 关闭。
- EULA：启动遇 `EulaRequired` 时弹 `Confirm`「接受 Mojang EULA」，`y` 接受并重试启动。

## 页面菜单

底部栏默认只显示 `Space 菜单` 提示（不显示 NORMAL / INSERT 等模式徽标）；按
`Space` 后在屏幕中央打开**菜单面板**展示当前页签的全部二级动作（多列网格，
不挤在底栏里，项全部可见且可点击），未按 `Space` 时二级键不生效，防止误触。
菜单封装在 `tui/menu.rs`（数据表）与 `widgets::menu_panel`（面板渲染）/ `menu_bar`
（底栏提示）中，`Space` 前缀下优先命中当前页菜单，未命中再交给全局 leader/子菜单。
`Esc` 或点击面板外关闭菜单。

| 页签 | 菜单键与动作 |
| --- | --- |
| 服务器 | `s` 启动 · `x` 停止 · `R` 重启 · `N` 新建 · `d` 删除 · `c` 控制台 · `v` 查看资源 · `b` 备份 · `S` 设置 · `e` 属性 · `A` 链接目录 |
| 备份 | `c` 创建备份 · `e` 修改备注 · `r` 恢复快照 · `I` 复制快照 ID · `X` 校验快照 · `d` 删除快照 · `u` 清理旧快照 · `f` 刷新列表 |
| Mod | `t` 切换视图 · `a` 添加 Mod · `u` 更新 Mod · `f` 修复 Mod · `d` 停用 Mod · `r` 移除 Mod · `O` 可更新项 |
| Java | `s` 扫描 Java · `I` 安装 Java · `u` 卸载 Java · `f` 刷新列表 |
| 远端 | `c` 连接远端 · `s` 远端状态 · `P` ping 远端 · `r` 重连远端 · `d` 断开远端 · `X` 撤销客户端 · `f` 刷新列表 |
| 插件 | `c` 调用插件 · `S` 配置向导 · `I` 安装 · `u` 更新 · `K` 回滚 · `e` 启用 · `D` 停用 · `s` 启动 · `x` 停止 · `t` 状态 · `C` 校验 · `L` 日志 · `A` 授权 · `R` 撤销能力 · `X` 卸载 |
| 配置 | `L` 查看配置 · `s` 设置配置 · `u` 重置配置 · `e` 编辑配置 · `n` 初始化工作区 · `w` 切换工作区 · `x` 删除工作区 · `d` 工作区体检 |
| 帮助 | `?` 帮助 · `K` 键位表 · `t` 切换主题 · `s` 切换排序 |

扩展方式：在 `menu.rs` 对应页签的 `MenuItem` 表里加一行（按键、双语说明、动作）；
新增页签在 `items()` 加一个分支即可，渲染与按键分派自动生效。菜单键由
`menu::resolve` 统一解析，`App` 入口不写页面判定。

## 鼠标交互

鼠标捕获在进入 TUI 时开启（`run::setup`），滚轮沿用 `App::handle_mouse` 处理
滚动；左键点击走统一的命中区机制，封装在 `tui/hit.rs`：

- `HitMap`：每帧绘制前清空，组件在绘制时用**实际 `Rect`** 登记可点击区域
  （`hits.add(rect, ClickTarget)`），同一层后登记优先；显式分层 `HitLayer`
  （`Base` < `Overlay` < `Modal`），高层覆盖低层，模态层拦截未命中点击不穿透。
- 备份页复用 `SelectServer` / `SelectRow` 命中区选择服务器与快照并切换焦点。
- `ClickTarget`：只描述「点到了什么」——`Action`（页签 / 面板聚焦）、
  `MenuAction`、`OpenMenu`、`SelectServer`、`SelectRow`、`PickerChoose`、
  `BackupToggle`、`ModView`、`ResourceChoose`、`FormFilter`、`PickerFilter`、
  `PageFilter`、`Enter` / `Escape`、`Key(Chord)`（which-key 项）、`DismissNotice`；
  业务判定与状态迁移仍由 `App::handle_click` 转成既有 `Action` / 模态流程。
- `run` 持有 `HitMap`，每帧 `ui::draw(frame, &app, &mut hits)` 重建；左键单击
  命中后交给 `App::handle_click`，400ms 内同目标双击交给 `App::handle_double_click`
  （服务器行双击打开控制台输入）。
- 可点击元素：顶部页签（含左右滚动箭头）、底部 `Space 菜单` 提示与屏幕菜单面板
  中的全部菜单项、服务器列表行、非 Servers 页行项、备份页快照行与多选复选框、
  Mod 页视图标签与列表行、服务器资源菜单项、左右面板（点击聚焦列表 / 控制台）、
  控制台输入区（聚焦并进入 Insert）、which-key 子菜单项、通知面板（点击关闭当前通知）、
  页面 / 表单 / 选择器顶部过滤输入框（点击聚焦）与表单 / 确认 / 选择器 / 信息浮层按钮与选项。
- `RenderCtx` 统一携带 `theme` / `lang` / `hits`，组件签名不再逐个追加点击参数；
  行命中统一走 `hit::row_rect` / `hit::span_rect`，与布局同源。

点击交互约定：

- `Space` 菜单打开后，点击菜单项执行并收起菜单；点击菜单外的任何位置只关闭
  菜单，不触发底层元素（避免误触）。
- 模态 / 帮助 / 键位浮层打开时清空底层命中区；点击遮罩区域只关闭浮层。

扩展方式：新组件在绘制函数里接收 `&mut HitMap` 并登记 `Rect + ClickTarget`；
新语义目标在 `ClickTarget` 加变体并在 `App::handle_click` 处理。不要在 `App`
里硬编码行列坐标，布局与命中区必须同源。

**点击能力要求（硬性）**：后续新增或修改的任何 TUI 功能与界面元素，都必须同步
接入点击交互并适配界面：

1. 可交互元素（页签、列表项、菜单、按钮、面板、输入区、浮层选项等）在绘制时
   用实际 `Rect` 向 `HitMap` 登记 `ClickTarget`，不得只做键盘路径。
2. 新动作复用既有语义动作 / 模态流程；需要新目标时扩展 `ClickTarget` 与
   `App::handle_click`，禁止在 `App` 里硬编码坐标。
3. 界面视觉要体现可点击性（按钮 / 选中态 / 悬停或按下反馈风格与现有组件一致），
   并为点击路径补测试（至少覆盖命中与动作效果）。
4. 模态、浮层、菜单打开时的点击优先级与关闭行为必须明确：遮罩区域不穿透到底层。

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
| 寄存器 | `y` 复制当前服务器名、`Y` 复制路径、`p` 粘贴到控制台输入并进入 Insert；`"` 前缀选寄存器（预留） |
| 收藏/标记 | `m` 收藏/取消收藏服务器并在名称前标 `★`，收藏项置顶；`'` 在收藏间循环跳转 |
| 跳转历史 | `Ctrl-o`/`Ctrl-i` 在页签/服务器/行选中间前后跳（最多保留 100 条） |
| 搜索 | `/` 过滤当前列表（名称/版本/变体/来源/路径及行标题/详情）；`Ctrl+n`/`Ctrl+p` 循环可见匹配 |
| 多选 | Select 批量操作；过滤时 `%` 只选中可见服务器 |
| which-key | 前缀键后底部列出可续键 |
| 命令历史 | `:` 里 `↑`/`↓` 或 `:history` |
| 底栏 | 左：`Space 菜单` 提示 / 展开后的二级动作（Insert 显示 Enter/Esc 提示）；右：toast/进度 |
| 角落通知组件 | 右下角统一承载进度条 / 加载态 / 提示 / 状态，见下节「右下角提示 / 状态 / 进度组件」 |
| 列对齐 | 浮层 / 列表的多列按**显示宽度**对齐（CJK 记 2 列，`unicode-width`）；列间统一间距，键位列右补空格到最宽项 |
| 浮层背景 | 帮助 / 键位浏览器清空主体区再绘制（模态）；which-key 与表单 / 确认浮层叠加于内容之上 |
| 帮助浏览器 | `?`/`:keymap`：分组列出键位与 `:` 命令，可搜索 |
| 主题 | dark / light / high-contrast / 无色（纯符号） |
| 危险操作确认 | 删除/恢复等 → 确认浮层（`Confirm`）；删除/恢复需输入快照 id 确认，`Esc` 取消 |
| 列表行选择 | 非服务器页（备份/Java/插件/配置）用 `j`/`k` 移动行选中，`▸` 标记当前行 |
| 可恢复 | 删除进 `.mcsup-trash`、停用进 `mods/disabled`，TUI 标注「可恢复」 |
| 远端只读提示 | 远端服务器只读操作标 `只读`，写操作提示「在远端执行」 |
| 鼠标 | 启用鼠标捕获（`EnableMouseCapture`）：滚轮由 TUI 消费，只滚动当前可滚动区（控制台 / 信息浮层），**不**让终端滚动缓冲区翻出进入 TUI 前的命令行历史；左键点击经 `HitMap` 触发页签 / 列表 / 菜单 / 按钮 / 模态等交互 |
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

常用外观与节奏集中在 `NoticeConfig`，经 `NoticeBoard::set_config` 调整（全局一份）。字段：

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
| `action_id.rs` | 类型化服务动作 `ActionId` 与双语说明，按键 / 菜单 / 分派共用 |
| `keys.rs` | `Mode`、`Chord`（归一化按键）、`Action`（语义命令）、静态 `BINDINGS` 表、`resolve`、`continuations` |
| `menu.rs` | 每页独立菜单表：`MenuItem`、`items(tab)`、`resolve`（Space 页面动作唯一来源） |
| `hit.rs` | 鼠标点击命中区：`HitMap`、`HitLayer`、`ClickTarget`、`row_rect` / `span_rect` |
| `render.rs` | `RenderCtx { theme, lang, hits }`：渲染上下文，收敛组件签名 |
| `notice.rs` | 右下角提示 / 状态 / 进度看板：`Notice`、`NoticeBoard`、`NoticeConfig` 与优先级仲裁 |
| `app/` | `mod.rs` 状态与消息；`actions.rs` 动作分派；`modals.rs` 模态流程；`click.rs` 点击 / 鼠标；`tests.rs` 单测 |
| `widgets/` | `mod.rs` 公共工具；`chrome.rs` 框架组件；`overlay.rs` 浮层；`notice.rs` 看板；`scroll.rs` 滚动 |
| `live/` | `mod.rs` 数据源实现；`lifecycle.rs` 生命周期；`observer.rs` 任务观察者；`helpers.rs` 辅助编排 |
| `ui/` | 布局与面板，只读 `App` |
| `run.rs` | 事件循环：`KeyEvent → Chord → resolve → Action → App`；鼠标命中 → `ClickTarget` |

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
- **页面菜单**：`menu.rs` 维护每个页签的 `MenuItem` 表（按键 / 双语说明 / `Action`）；
  `menu::resolve(tab, chord)` 负责按键解析，`widgets::menu_bar` 负责底栏渲染与宽度
  自适应。新增页面动作同样是一行。
- **动作 id**：`ActionId` 枚举替代字符串命令 id，分派用 `match` 穷举检查，`ActionId::desc` 提供双语说明。
- **测试**：`keys.rs` 的 `resolve`/`continuations`、`menu.rs` 的 `resolve` / 冲突检查、`hit.rs` 的分层命中都是纯函数，单测覆盖；渲染用 `TestBackend` 快照。

### 示例（新增一个「锁定服务器」动作）

```rust
// keys.rs 的 BINDINGS 表里加一行
Binding { mode: Mode::Normal, keys: &[SPACE, k('K')],
          action: Action::LockSelected, desc: "锁定服务器" },
// app::apply 里加一个分支处理 Action::LockSelected
```

which-key、帮助页、本文档的键位表随之只需补一行说明——分发与提示不写第二遍。

## 实现状态

**已接线（真实 service，`tui/live/`）**：

- 页签栏（顶部，`1-7` / `Tab` 切换）。
- 服务器：列表（`registry.list`）、实时状态（`lifecycle.statuses`）、控制台历史
  （`lifecycle.log_watch_tail`）、启动 / 停止 / 重启（`lifecycle.start/stop`，异步且按
  服务器串行，启动中收到停止会排在启动之后执行，不阻塞界面）、
  新建（`registry.create` + `lifecycle.install_jar_checked`，变体/版本选择器 + 名称表单，异步；
  整合包走「项目搜索 + 版本」选择器，按清单固定加载器版本后再布置文件）、
  删除（`lifecycle.remove_server`，注销 / 连磁盘数据一起删，需输入服务器名确认）、
  链接外部目录（`registry.link`）、属性设置（`server.properties` 键值 → `Form` 行内编辑，
  仅写入改动项，经 `commands::props` 支持本地与远端）、
  启动 EULA 确认（`EulaRequired` → 接受并重试）。
- Java：运行时列表（`java.list`）、扫描（`java.scan`，异步）、安装
  （`java.install`，表单选大版本/包类型，异步）、注销/卸载（`java.uninstall`，经确认浮层）。
- Mod（固定服务器子页，经服务器页 `v` 资源菜单进入）：列表（`mods.list`，异步：后台 tokio
  任务读取，经消息通道回填 UI）；内部视图「已安装 / 问题 / 可更新」；多选批量停用 / 移除；
  添加（`mods.plan_install` → 确认 → `mods.install`，安装后自动重读列表）、
  停用（`mods.disable`）、移除（`mods.remove`，确认后移入回收站）、更新
  （`mods.plan_update` → 确认 → `apply_update`）、可更新项（`mods.plan_update` 仅提示）；
  修复（`mods.plan_fix` / `plan_fix_from_log` → 确认 → `apply_fix`，含 Java 切换与安装）。
- 备份：主从页面——左侧服务器列表（`backup.list`），右侧上方快照列表、下方快照详情
  （创建时间按 UTC 显示；ID / 类型（全量/增量）/ 备注 / 状态 / 范围 / 父快照 /
  文件与墓碑 / 逻辑大小 / 增量新增 / 新增复用 / 备份时在线状态）。左右列表均按固定列宽
  对齐并设置列宽上限，超长文本截断，窄屏自动隐藏次要列。焦点在服务器栏时
  过滤服务器，在快照栏时过滤快照 ID / 类型 / 备注 / 状态；窄屏只显示当前聚焦栏，
  `Enter` 从服务器进入快照栏。快照栏支持多选（`V` 进入、`j`/`k` 扩展、`x` 切换、
  `%` 全选、`;` 收起、`Esc` 清空；复选框可点击），右侧详情面板显示已选数量；
  多选时菜单中的 `d` 动态显示为「批量删除快照」。创建（`backup.create`，类型选择 + 可选备注）：表单，
  类型默认按已加载历史判断（无可用快照为全量，否则为增量）并可手动切换；修改备注（`backup.label`，留空清除）：
  表单；删除（`backup.delete`）：先输入服务器名确认，再按 `y` 进行不可撤销二次确认，
  支持对多选快照批量删除；校验（`backup.verify`）支持对多选快照批量执行；
  清理（`backup.prune`）：默认按最新全量备份自动预选更早的快照并进入多选，
  无法自动选择时回退到保留数量 / 早于时长二选一表单（先 dry-run 预览再确认）；
  原地恢复要求快照已完成且服务器已停止，恢复目标选择器可选原地（输入快照 id 确认）
  或恢复到新服务器（输入新服务器名后确认）；复制快照 ID 写入寄存器；全部后台
  `spawn_blocking` 执行并经消息回填，完成后刷新快照列表。
- 插件：已安装插件列表（`plugins.list`）、启用 / 停用 / 启动 / 停止 / 状态
  （`plugins.enable/disable/start/stop/status`，作用于插件页选中行）；安装（来源表单 +
  待授权能力确认）、更新（按记录来源）、回滚（确认）、卸载（输入 id 确认）、
  能力授予 / 撤销（选择器 + 确认）、校验产物（`PluginArtifactVerifier::verify_installed`）、
  查看日志（`plugins.logs` → 信息浮层）、调用操作（`plugins.call` → 信息浮层）、
  配置向导（挂起终端执行 `plugin setup`，退出后恢复界面）。
- 远端 / 配置：读平台配置（`config.toml` 的 `remotes` 与基础项）；连接（探测 → 指纹确认 →
  配对，保存凭证与配置，仅直连）、状态详情（远端记录目标 / 接入 / 只读 / 指纹 / 凭证）、
  ping（探测 + 认证 Ping）、reconnect（校验指纹 → 认证 → 同步）、断开（确认后复用 CLI 核心流程）、
  撤销客户端（输入 id / 名称后离线删除 serve 端记录）；配置项设置 / 重置（`Config::set/unset`
  原子写盘）、编辑配置（挂起终端打开编辑器并校验解析）；工作区列表、切换、初始化、删除
  （仅注销或连同磁盘目录，输入工作区名确认）与体检（`workspaces.list` / `set_current` / `init` /
  `remove`、`DoctorService::run`）。
- 本地交互：主题（`Space v t`）、排序（`Space v s`）、which-key、多选、帮助 / 键位浏览器、
  鼠标左键点击（页签 / 列表项 / 菜单 / 面板聚焦 / 模态按钮，统一 `HitMap` 命中区）。

**异步桥**：TUI 事件循环是阻塞的；`mods.list` 等异步读在后台 tokio 任务里跑，
完成后经 `std::sync::mpsc` 发 [`Msg`]，主循环每帧 `App::tick` 排空并刷新。
`run` 用 `tokio::runtime::Handle::current().spawn` 调度，不阻塞 UI。耗时任务的
阶段 / 进度事件由 `UiTaskObserver`（实现 `port::TaskObserver`）汇聚成 `Msg::Notice`
送回，右下角看板统一渲染（见「右下角提示 / 状态 / 进度组件」）。

**外部交互**：需要独占终端的命令（`config edit`、`plugin setup`）经 `App::external_request`
交给 `run.rs` 在事件循环中稍后处理：恢复终端执行外部编辑器 / 向导，完成后再重建 TUI 并提示结果。

接法固定：读走 `tui/live/` 的 `tab_rows`，动作在 `app/actions.rs` 的 `run_id` 加分派；新增
全局快捷键往 `keys::BINDINGS` 加一行，新增页面动作往 `menu.rs` 的菜单表加一行。
