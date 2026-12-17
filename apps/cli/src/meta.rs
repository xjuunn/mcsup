//! 命令行元数据的本地化文案
//!
//! clap 的 `about` / `help` 来自文档注释时在编译期固化为字面量，运行时无法按
//! 语言切换；改成 `about = meta::xxx()` 形式的表达式后，`Cli::command()` 每次
//! 调用都会重新求值，语言切换才生效。
//!
//! 命名规则：函数名即命令路径，`_` 分隔。参数说明加 `_arg` 后缀，避免与同名
//! 子命令冲突。
//!
//! 语言取自 [`crate::locale::current`]。这是进程级设置：一次运行一种语言，
//! 写入后只读，没有并发改写的可能。

use crate::locale::{self, Lang};

/// 二元文案：取当前进程语言
fn t(zh: &'static str, en: &'static str) -> &'static str {
    match locale::current() {
        Lang::Zh => zh,
        Lang::En => en,
    }
}

/// 顶层 `about`
#[must_use]
pub(crate) fn about() -> &'static str {
    t(
        "一站式 Minecraft 服务器管理工具",
        "all-in-one Minecraft server management tool",
    )
}

#[must_use]
pub(crate) fn remote_refresh() -> &'static str {
    t("刷新远端缓存", "refresh the remote cache")
}

// ---- 全局参数 ----

#[must_use]
pub(crate) fn verbose_arg() -> &'static str {
    t(
        "提升日志级别（可重复）",
        "increase logging verbosity (repeatable)",
    )
}

#[must_use]
pub(crate) fn quiet_arg() -> &'static str {
    t(
        "降低日志级别（可重复）",
        "decrease logging verbosity (repeatable)",
    )
}

#[must_use]
pub(crate) fn output_arg() -> &'static str {
    t(
        "输出格式：human默认 或者json",
        "output format: human (default) or json",
    )
}

#[must_use]
pub(crate) fn config_arg() -> &'static str {
    t(
        "配置文件路径，缺省用系统配置目录下的 mcsup/config.toml",
        "config file path; defaults to mcsup/config.toml under the system config directory",
    )
}

#[must_use]
pub(crate) fn lang_arg() -> &'static str {
    t(
        "界面语言：auto按环境自动判断 zh中文 en英文（只影响提示文案，--output json 不受影响）",
        "interface language: auto detects from the environment, zh Chinese, en English (affects messages only; --output json is unaffected)",
    )
}

#[must_use]
pub(crate) fn yes_arg() -> &'static str {
    t(
        "对所有确认式提问回答「是」（不跳过名称 / 版本等补参交互）",
        "answer yes to every confirmation prompt (does not skip name/version prompts)",
    )
}

// ---- 顶层子命令 ----

#[must_use]
pub(crate) fn workspace() -> &'static str {
    t(
        "工作目录：创建 / 注册表 / 默认切换",
        "workspaces: create, list, switch",
    )
}

#[must_use]
pub(crate) fn server() -> &'static str {
    t("服务端生命周期与运维", "server lifecycle and operations")
}

#[must_use]
pub(crate) fn java() -> &'static str {
    t("JVM 运行时", "JVM runtimes")
}

#[must_use]
pub(crate) fn remote() -> &'static str {
    t("远端接入与管理", "remote access and management")
}

#[must_use]
pub(crate) fn remote_serve() -> &'static str {
    t(
        "本机作为被连接端：后台启动 / 停止 / 查看监听",
        "serve this machine: start, stop or inspect the listener",
    )
}

#[must_use]
pub(crate) fn remote_serve_start() -> &'static str {
    t(
        "后台启动 agent 并开始监听（启动时不生成配对码）",
        "start the agent in the background (no pairing code is created)",
    )
}

#[must_use]
pub(crate) fn remote_serve_stop() -> &'static str {
    t(
        "停止本机 agent（不经过网络）",
        "stop the local agent (no network involved)",
    )
}

#[must_use]
pub(crate) fn remote_serve_status() -> &'static str {
    t(
        "查看监听状态：地址、指纹、客户端、配对码剩余时间",
        "inspect the listener: address, fingerprint, clients, pairing code lifetime",
    )
}

#[must_use]
pub(crate) fn remote_code() -> &'static str {
    t(
        "在本机生成一枚一次性配对码（5 分钟有效，只显示这一次）",
        "mint a one-shot pairing code on this machine (valid 5 minutes, shown once)",
    )
}

#[must_use]
pub(crate) fn remote_code_ttl_arg() -> &'static str {
    t(
        "有效期秒数（30..=3600，缺省 300）",
        "lifetime in seconds (30..=3600, default 300)",
    )
}

#[must_use]
pub(crate) fn remote_code_clear_arg() -> &'static str {
    t("作废当前配对码", "revoke the current pairing code")
}

#[must_use]
pub(crate) fn remote_foreground_arg() -> &'static str {
    t(
        "前台运行并打印日志（调试用，Ctrl-C 结束）",
        "stay in the foreground and log to the terminal (debugging)",
    )
}

#[must_use]
pub(crate) fn remote_data_dir_arg() -> &'static str {
    t(
        "数据目录（缺省为平台数据目录）",
        "data directory (defaults to the platform data directory)",
    )
}

#[must_use]
pub(crate) fn remote_connect() -> &'static str {
    t(
        "配对远端；缺省用局域网发现，也接受 user@host 或 host:port",
        "pair a remote; discovers on the LAN by default, or pass user@host / host:port",
    )
}

#[must_use]
pub(crate) fn remote_reconnect() -> &'static str {
    t(
        "复用已配对记录重新连接（刷新 token / 指纹）",
        "reconnect a paired remote (refresh token / fingerprint)",
    )
}

#[must_use]
pub(crate) fn remote_list() -> &'static str {
    t(
        "已配对远端与连接状态",
        "paired remotes and connection status",
    )
}

#[must_use]
pub(crate) fn remote_status() -> &'static str {
    t("单个远端的详细信息", "details for one remote")
}

#[must_use]
pub(crate) fn remote_ping() -> &'static str {
    t(
        "连通性 / 版本 / 能力探测",
        "probe connectivity, version and capabilities",
    )
}

#[must_use]
pub(crate) fn remote_disconnect() -> &'static str {
    t(
        "删除本地配对与缓存（远端服务不受影响）",
        "remove the local pairing and cache (the remote keeps running)",
    )
}

#[must_use]
pub(crate) fn remote_revoke() -> &'static str {
    t(
        "在 serve 端撤销一个客户端",
        "revoke a client on the serving side",
    )
}

#[must_use]
pub(crate) fn origin_filter_arg() -> &'static str {
    t(
        "按来源过滤：all（缺省）/ local / remote / <远端名>；也可用 MCSUP_ORIGIN",
        "filter by origin: all (default) / local / remote / <remote-name>; also MCSUP_ORIGIN",
    )
}

#[must_use]
pub(crate) fn origin_target_arg() -> &'static str {
    t(
        "目标来源：local（缺省）或远端名；远端名即在该机器上执行",
        "target origin: local (default) or a remote name; the remote name executes there",
    )
}

#[must_use]
pub(crate) fn remote_listen_arg() -> &'static str {
    t(
        "监听地址（省略则沿用上次显式指定的地址，从未指定时才用 127.0.0.1:7681；\
         其他机器要连请显式写 0.0.0.0:7681）",
        "listen address (omit to reuse the last one you specified explicitly; \
         127.0.0.1:7681 is used only when you never have; \
         use 0.0.0.0:7681 to accept other machines)",
    )
}

#[must_use]
pub(crate) fn remote_local_name_arg() -> &'static str {
    t(
        "本机名（客户端连接时的缺省远端名，缺省取系统主机名）",
        "the name for this machine (becomes the client's default remote name; defaults to the host name)",
    )
}

#[must_use]
pub(crate) fn remote_name_arg() -> &'static str {
    t(
        "远端名（缺省取对端主机名）",
        "remote name (defaults to the peer host name)",
    )
}

#[must_use]
pub(crate) fn remote_read_only_arg() -> &'static str {
    t(
        "以只读权限配对（viewer 角色）",
        "pair with read-only permission (viewer role)",
    )
}

#[must_use]
pub(crate) fn doctor() -> &'static str {
    t("环境自检", "environment self-check")
}

#[must_use]
pub(crate) fn doctor_only_arg() -> &'static str {
    t(
        "只跑指定检查项（kebab-case，逗号分隔）；缺省全跑",
        "run only the given checks (kebab-case, comma separated); all by default",
    )
}

#[must_use]
pub(crate) fn doctor_strict_arg() -> &'static str {
    t(
        "warning 也视为失败（CI 用）",
        "treat warnings as failures (for CI)",
    )
}

#[must_use]
pub(crate) fn config() -> &'static str {
    t("查看 / 编辑平台配置", "view or edit platform configuration")
}

#[must_use]
pub(crate) fn update() -> &'static str {
    t("升级自身", "upgrade mcsup itself")
}

#[must_use]
pub(crate) fn completions() -> &'static str {
    t("生成 shell 补全脚本", "generate shell completion scripts")
}

#[must_use]
pub(crate) fn version() -> &'static str {
    t("版本信息", "version information")
}

#[must_use]
pub(crate) fn tui() -> &'static str {
    t(
        "打开终端界面（TUI）：浏览服务器列表与控制台",
        "open the terminal interface (TUI): browse servers and console",
    )
}

#[must_use]
pub(crate) fn tui_inline_arg() -> &'static str {
    t(
        "内联显示（占用当前终端高度，退出后保留滚动历史）；默认全屏备用屏",
        "render inline (occupy the current terminal, keep scrollback); default is the alternate full screen",
    )
}

#[must_use]
pub(crate) fn supervise() -> &'static str {
    t(
        "supervisor 进程入口（server start 自动拉起，不面向用户）",
        "supervisor process entry (spawned by server start, not for direct use)",
    )
}

#[must_use]
pub(crate) fn supervise_dir_arg() -> &'static str {
    t("服务器目录", "server directory")
}

#[must_use]
pub(crate) fn supervise_java_arg() -> &'static str {
    t("java 可执行文件", "java executable")
}

#[must_use]
pub(crate) fn supervise_jar_arg() -> &'static str {
    t("服务端核心 JAR", "server core JAR")
}

#[must_use]
pub(crate) fn supervise_ram_arg() -> &'static str {
    t("堆上限（MiB）", "heap limit (MiB)")
}

// ---- workspace ----

#[must_use]
pub(crate) fn workspace_init() -> &'static str {
    t("创建并注册工作目录", "create and register a workspace")
}

#[must_use]
pub(crate) fn workspace_list() -> &'static str {
    t("已注册工作目录", "registered workspaces")
}

#[must_use]
pub(crate) fn workspace_use() -> &'static str {
    t(
        "切换当前工作区；不带名字时交互选择",
        "switch the current workspace; prompts when no name is given",
    )
}

#[must_use]
pub(crate) fn workspace_remove() -> &'static str {
    t("注销工作目录", "unregister a workspace")
}

#[must_use]
pub(crate) fn workspace_doctor() -> &'static str {
    t(
        "检查工作区与注册表一致性",
        "check consistency between workspaces and the registry",
    )
}

#[must_use]
pub(crate) fn workspace_doctor_only_arg() -> &'static str {
    t(
        "只跑指定检查项（kebab-case，逗号分隔）；缺省全跑",
        "run only the given checks (kebab-case, comma separated); all by default",
    )
}

#[must_use]
pub(crate) fn workspace_doctor_strict_arg() -> &'static str {
    t(
        "warning 也视为失败（CI 用）",
        "treat warnings as failures (for CI)",
    )
}

// ---- server ----

#[must_use]
pub(crate) fn server_list() -> &'static str {
    t("列出所有服务", "list all servers")
}

#[must_use]
pub(crate) fn server_create() -> &'static str {
    t(
        "创建服务；缺名称 / 版本时交互补齐（非交互必填，见全局交互约定）",
        "create a server; missing name or version is prompted interactively (required when non-interactive)",
    )
}

#[must_use]
pub(crate) fn server_create_name_arg() -> &'static str {
    t(
        "服务器名；缺省且可交互时提示输入",
        "server name; prompted when omitted and interactive",
    )
}

#[must_use]
pub(crate) fn server_create_version_arg() -> &'static str {
    t(
        "服务端版本；缺省且可交互时从版本列表选择",
        "server version; picked from a list when omitted and interactive",
    )
}

#[must_use]
pub(crate) fn server_install() -> &'static str {
    t(
        "安装 / 更换服务端核心",
        "install or replace the server core",
    )
}

#[must_use]
pub(crate) fn server_start() -> &'static str {
    t("启动服务", "start a server")
}

#[must_use]
pub(crate) fn server_accept_eula_arg() -> &'static str {
    t(
        "同意 Mojang EULA（写 eula=true）",
        "accept the Mojang EULA (writes eula=true)",
    )
}

#[must_use]
pub(crate) fn server_skip_mod_check_arg() -> &'static str {
    t(
        "跳过启动前的 mod 检查（缺依赖 / 仅客户端照常启动）",
        "skip the pre-start mod check (start even with missing deps / client-only mods)",
    )
}

#[must_use]
pub(crate) fn server_stop() -> &'static str {
    t("停止服务", "stop a server")
}

#[must_use]
pub(crate) fn server_grace_arg() -> &'static str {
    t(
        "优雅停机宽限秒数",
        "graceful shutdown grace period in seconds",
    )
}

#[must_use]
pub(crate) fn server_force_arg() -> &'static str {
    t(
        "宽限到期后强杀",
        "force kill after the grace period expires",
    )
}

#[must_use]
pub(crate) fn server_restart() -> &'static str {
    t(
        "重启服务（先停后启）",
        "restart a server (stop, then start)",
    )
}

#[must_use]
pub(crate) fn server_status() -> &'static str {
    t("服务状态", "server status")
}

#[must_use]
pub(crate) fn server_console() -> &'static str {
    t("附加交互控制台", "attach an interactive console")
}

#[must_use]
pub(crate) fn server_send() -> &'static str {
    t("注入单条命令", "send a single command")
}

#[must_use]
pub(crate) fn server_logs() -> &'static str {
    t("查看日志", "view logs")
}

#[must_use]
pub(crate) fn server_logs_tail_arg() -> &'static str {
    t("显示末尾行数", "number of trailing lines to show")
}

#[must_use]
pub(crate) fn server_logs_follow_arg() -> &'static str {
    t(
        "持续跟踪新增（JSON 模式输出 JSONL）",
        "follow new lines (JSONL in JSON mode)",
    )
}

#[must_use]
pub(crate) fn server_props() -> &'static str {
    t("读写 server.properties", "read or write server.properties")
}

#[must_use]
pub(crate) fn server_set() -> &'static str {
    t("设置服务属性", "set a server property")
}

#[must_use]
pub(crate) fn server_set_key_arg() -> &'static str {
    t(
        "属性键；缺省且可交互时从键列表选择",
        "property key; picked from a list when omitted and interactive",
    )
}

#[must_use]
pub(crate) fn server_set_value_arg() -> &'static str {
    t(
        "属性值；缺省且可交互时按键类型输入或选择",
        "property value; typed or picked by key type when omitted and interactive",
    )
}

#[must_use]
pub(crate) fn server_remove() -> &'static str {
    t("删除服务", "remove a server")
}

#[must_use]
pub(crate) fn server_link() -> &'static str {
    t(
        "链接外部服务器目录到工作区",
        "link an external server directory into a workspace",
    )
}

#[must_use]
pub(crate) fn server_link_path_arg() -> &'static str {
    t("外部服务器目录", "external server directory")
}

#[must_use]
pub(crate) fn server_link_name_arg() -> &'static str {
    t(
        "注册名，缺省取目录名或 marker 名",
        "registered name; defaults to the directory or marker name",
    )
}

#[must_use]
pub(crate) fn server_workspace_name_arg() -> &'static str {
    t(
        "与 --workspace / --workspace-dir 配合：指定要新建或使用的工作区名称",
        "used with --workspace / --workspace-dir: name of the workspace to create or use",
    )
}

#[must_use]
pub(crate) fn server_workspace_dir_arg() -> &'static str {
    t(
        "工作区目录；与 --workspace-name 一起时不存在就新建，缺名则取目录名",
        "workspace directory; created when missing (name defaults to the directory name)",
    )
}

#[must_use]
pub(crate) fn server_workspace_arg() -> &'static str {
    t(
        "目标工作区，缺省当前工作区",
        "target workspace; defaults to the current one",
    )
}

#[must_use]
pub(crate) fn server_version() -> &'static str {
    t("服务版本信息", "server version information")
}

#[must_use]
pub(crate) fn server_backup() -> &'static str {
    t("备份", "backups")
}

#[must_use]
pub(crate) fn backup_create() -> &'static str {
    t(
        "创建备份（无备份时默认全量，有备份时默认增量；可显式指定类型）",
        "create a backup (defaults to full with no backups, incremental otherwise; kind can be explicit)",
    )
}

#[must_use]
pub(crate) fn backup_list() -> &'static str {
    t(
        "列出备份历史（支持分页）",
        "list backup history (paginated)",
    )
}

#[must_use]
pub(crate) fn backup_restore() -> &'static str {
    t(
        "从备份恢复（原地恢复需先停服；--to 恢复到新服务）",
        "restore from a backup (stop the server for in-place; --to restores into a new server)",
    )
}

#[must_use]
pub(crate) fn backup_delete() -> &'static str {
    t(
        "删除某个备份（对象交给 prune 回收）",
        "delete a backup (objects reclaimed by prune)",
    )
}

#[must_use]
pub(crate) fn backup_verify() -> &'static str {
    t(
        "校验备份对象完整性与哈希",
        "verify backup object integrity and hashes",
    )
}

#[must_use]
pub(crate) fn backup_prune() -> &'static str {
    t(
        "按保留策略清理备份并回收无引用对象（--dry-run 只预览）",
        "prune backups by retention policy and reclaim unreferenced objects (--dry-run previews)",
    )
}

#[must_use]
pub(crate) fn backup_label_arg() -> &'static str {
    t(
        "快照标签，如 before-upgrade",
        "snapshot label, e.g. before-upgrade",
    )
}

#[must_use]
pub(crate) fn backup_id_arg() -> &'static str {
    t("快照 id（可用 ls 查看）", "snapshot id (see ls)")
}

#[must_use]
pub(crate) fn backup_to_arg() -> &'static str {
    t(
        "恢复到新服务名（原服务保持不动）；缺省为原地恢复",
        "restore into a new server name (original untouched); default is in-place",
    )
}

#[must_use]
pub(crate) fn backup_scope_arg() -> &'static str {
    t(
        "备份范围：逗号分隔的顶层目录（如 world,mods）；缺省用服务属性 backup-scope，再缺省为全部",
        "backup scope: comma-separated top-level entries (e.g. world,mods); falls back to the backup-scope setting, then to everything",
    )
}

#[must_use]
pub(crate) fn backup_kind_arg() -> &'static str {
    t(
        "备份类型：full（全量）或 incremental（增量）；缺省按是否存在可恢复备份自动选择",
        "backup kind: full or incremental; omitted selects automatically from restorable backups",
    )
}

#[must_use]
pub(crate) fn backup_no_reuse_arg() -> &'static str {
    t(
        "禁用增量复用，强制全量（等价于 --kind full，不可与 --kind incremental 同用）",
        "disable incremental reuse and force a full backup (like --kind full; conflicts with --kind incremental)",
    )
}

#[must_use]
pub(crate) fn backup_page_arg() -> &'static str {
    t("页码（1 基）", "page number (1-based)")
}

#[must_use]
pub(crate) fn backup_page_size_arg() -> &'static str {
    t("每页条数", "entries per page")
}

#[must_use]
pub(crate) fn backup_keep_arg() -> &'static str {
    t(
        "只保留最近 N 份快照",
        "keep only the most recent N snapshots",
    )
}

#[must_use]
pub(crate) fn backup_older_than_arg() -> &'static str {
    t(
        "删除早于该时长的快照（如 7d、24h、30m）",
        "delete snapshots older than this age (e.g. 7d, 24h, 30m)",
    )
}

#[must_use]
pub(crate) fn backup_dry_run_arg() -> &'static str {
    t(
        "只预览将删除的内容，不实际修改",
        "preview what would be removed without changing anything",
    )
}

#[must_use]
pub(crate) fn server_create_modpack_arg() -> &'static str {
    t(
        "整合包项目 ID / slug（选定整合包流程，缺省时交互搜索）",
        "modpack project ID or slug (selects the modpack flow, searched interactively when omitted)",
    )
}

#[must_use]
pub(crate) fn server_create_source_arg() -> &'static str {
    t(
        "整合包来源（modrinth / curseforge，缺省 modrinth）",
        "modpack source (modrinth / curseforge, defaults to modrinth)",
    )
}

#[must_use]
pub(crate) fn server_mod() -> &'static str {
    t("服务端 Mod", "server mods")
}

// ---- server mod（管理服务端 mods/） ----

#[must_use]
pub(crate) fn server_mod_list() -> &'static str {
    t(
        "列出服务端 mods/ 里的 mod（默认只做本地检查）",
        "list the mods in a server's mods/ directory (local checks only by default)",
    )
}

#[must_use]
pub(crate) fn server_mod_add() -> &'static str {
    t(
        "从 Modrinth 给服务端添加 mod（不写项目时交互搜索；下载到暂存区、检查通过后才落盘）",
        "add a mod to a server from Modrinth (searches interactively when no project is given; staged download, written only after checks pass)",
    )
}

#[must_use]
pub(crate) fn server_mod_remove() -> &'static str {
    t(
        "从服务端删除一个 mod（按文件名或 modid）",
        "remove a mod from a server (by file name or modid)",
    )
}

#[must_use]
pub(crate) fn server_mod_disable() -> &'static str {
    t(
        "停用 mod：移进 mods/disabled/，加载器不再读取，文件保留可随时恢复",
        "disable mods: move them into mods/disabled/ so the loader skips them, keeping the files recoverable",
    )
}

#[must_use]
pub(crate) fn server_mod_disable_arg() -> &'static str {
    t(
        "要停用的文件名（可重复；缺省时交互选择）",
        "file names to disable (repeatable; picked interactively when omitted)",
    )
}

#[must_use]
pub(crate) fn server_mod_update() -> &'static str {
    t(
        "按上游最新兼容版本更新服务端的 mod",
        "update a server's mods to the latest compatible versions",
    )
}

#[must_use]
pub(crate) fn server_mod_outdated() -> &'static str {
    t(
        "列出有可用更新的 mod（只读，不下载）",
        "list mods with available updates (read-only, no download)",
    )
}

#[must_use]
pub(crate) fn server_mod_name_arg() -> &'static str {
    t(
        "服务端名称，缺省时交互选择",
        "server name; picked interactively when omitted",
    )
}

#[must_use]
pub(crate) fn server_mod_spec_arg() -> &'static str {
    t(
        "项目 ID / slug / modrinth.com 链接；缺省时交互搜索，也可写 '@search 关键词'",
        "project id, slug or modrinth.com link; omitted means interactive search, or use '@search <keyword>'",
    )
}

#[must_use]
pub(crate) fn server_mod_selector_arg() -> &'static str {
    t(
        "文件名或 modid，缺省时全部处理",
        "file name or modid; all entries when omitted",
    )
}

#[must_use]
pub(crate) fn server_mod_version_arg() -> &'static str {
    t(
        "指定版本 ID，缺省按服务端加载器与 MC 版本自动挑选",
        "explicit version id; otherwise picked for the server's loader and MC version",
    )
}

#[must_use]
pub(crate) fn server_mod_kind_arg() -> &'static str {
    t(
        "内容类别：mod / plugin（默认 mod，决定扫 mods/ 还是 plugins/）",
        "content kind: mod / plugin (default: mod; selects mods/ or plugins/)",
    )
}

#[must_use]
pub(crate) fn content_source_arg() -> &'static str {
    t(
        "内容来源名，缺省用默认来源（Modrinth）",
        "content source name; defaults to the default source (Modrinth)",
    )
}

#[must_use]
pub(crate) fn server_mod_project_info_arg() -> &'static str {
    t(
        "联网识别每个文件的上游项目与版本（要算 SHA1 并访问上游）",
        "identify each file's upstream project and version (hashes files and calls the source)",
    )
}

#[must_use]
pub(crate) fn server_mod_outdated_arg() -> &'static str {
    t(
        "只列出有可用更新的条目（隐含 --project-info）",
        "only show entries with available updates (implies --project-info)",
    )
}

#[must_use]
pub(crate) fn server_mod_fix() -> &'static str {
    t(
        "自动修复会让服务端起不来的 mod：补装缺失依赖、移除不兼容文件",
        "auto-fix mods that would stop the server: install missing deps, remove incompatible files",
    )
}

#[must_use]
pub(crate) fn server_mod_yes_arg() -> &'static str {
    t("跳过确认直接执行修复", "apply the fix without confirmation")
}

#[must_use]
pub(crate) fn server_mod_from_log_arg() -> &'static str {
    t(
        "按启动崩溃日志归因：读控制台日志，把崩溃栈里的类反查到 mods 下的具体文件",
        "attribute the startup crash from the console log instead of inspecting metadata",
    )
}

#[must_use]
pub(crate) fn server_mod_prerelease_arg() -> &'static str {
    t("允许测试版 / 内测版", "allow beta and alpha versions")
}

#[must_use]
pub(crate) fn server_mod_force_arg() -> &'static str {
    t(
        "即使检查判定不可用于服务端也安装（会同时打印判定依据）",
        "install even when the server-side check refuses it (the evidence is still printed)",
    )
}

#[must_use]
pub(crate) fn server_mod_dry_run_arg() -> &'static str {
    t(
        "只展示计划，不下载也不落盘",
        "show the plan without downloading or writing anything",
    )
}

// ---- mod（检测） ----

#[must_use]
pub(crate) fn mod_cmd() -> &'static str {
    t(
        "检测 mod 文件的环境要求（加载器 / MC 版本 / Java / 客服归属）",
        "inspect mod files for environment requirements (loader / MC version / Java / side)",
    )
}

#[must_use]
pub(crate) fn mod_inspect() -> &'static str {
    t(
        "检测 jar 或目录，报告服务端可用性与风险",
        "inspect a jar or directory and report server viability and risk",
    )
}

#[must_use]
pub(crate) fn mod_inspect_path_arg() -> &'static str {
    t(
        "jar 文件或包含 jar 的目录（可多个）",
        "jar file or directory containing jars (repeatable)",
    )
}

#[must_use]
pub(crate) fn mod_inspect_loader_arg() -> &'static str {
    t(
        "目标加载器：只采信该加载器的清单来校验依赖（缺省按整批文件共同支持的加载器推断）",
        "target loader: only trust this loader's manifest when checking dependencies (default: infer from what the whole batch supports)",
    )
}

#[must_use]
pub(crate) fn mod_inspect_mc_arg() -> &'static str {
    t(
        "目标 MC 版本：给出后判定文件声明的版本区间是否覆盖它",
        "target Minecraft version: check whether the declared version range covers it",
    )
}

#[must_use]
pub(crate) fn mod_inspect_server_arg() -> &'static str {
    t(
        "目标服务端名：加载器、MC 版本与 Java 直接取该服务端，判定能否装进去",
        "target server name: take loader, MC version and Java from that server and judge installability",
    )
}

pub(crate) fn mod_offline_arg() -> &'static str {
    t(
        "只做本地检查，不访问上游 API",
        "local checks only, never query the upstream API",
    )
}

// ---- java ----

#[must_use]
pub(crate) fn java_list() -> &'static str {
    t(
        "列出已注册的 Java 运行时（未扫描过则自动扫描）",
        "list registered JVM runtimes (scans automatically if never scanned)",
    )
}

#[must_use]
pub(crate) fn java_scan() -> &'static str {
    t("重新扫描本机 Java", "rescan the machine for Java")
}

#[must_use]
pub(crate) fn java_install() -> &'static str {
    t(
        "从远端下载安装 Java",
        "download and install Java from a remote source",
    )
}

#[must_use]
pub(crate) fn java_install_version_arg() -> &'static str {
    t(
        "大版本号，如 17 / 21；缺省时交互选择",
        "major version, e.g. 17 or 21; prompted when omitted",
    )
}

#[must_use]
pub(crate) fn java_install_jre_arg() -> &'static str {
    t(
        "只装 JRE，不装完整 JDK",
        "install only the JRE, not a full JDK",
    )
}

#[must_use]
pub(crate) fn java_install_vendor_arg() -> &'static str {
    t(
        "发行版：temurin / zulu / liberica / corretto",
        "distribution: temurin, zulu, liberica or corretto",
    )
}

#[must_use]
pub(crate) fn java_uninstall() -> &'static str {
    t(
        "卸载 Java（系统 Java 仅移除注册记录）",
        "uninstall Java (system Java only loses its registry record)",
    )
}

#[must_use]
pub(crate) fn java_uninstall_target_arg() -> &'static str {
    t("大版本号或运行时路径", "major version or runtime path")
}

#[must_use]
pub(crate) fn java_uninstall_dir_arg() -> &'static str {
    t(
        "运行时路径（路径含空格时推荐，如 \"…/Application Support/…\"）",
        "runtime path (preferred when it contains spaces, e.g. \"…/Application Support/…\")",
    )
}

// ---- config ----

#[must_use]
pub(crate) fn config_show() -> &'static str {
    t("显示平台配置", "show platform configuration")
}

#[must_use]
pub(crate) fn config_set() -> &'static str {
    t("设置配置项", "set a configuration entry")
}

#[must_use]
pub(crate) fn config_unset() -> &'static str {
    t("恢复为平台缺省", "restore the platform default")
}

#[must_use]
pub(crate) fn config_edit() -> &'static str {
    t("打开编辑器", "open the editor")
}

// ---- plugin ----

#[must_use]
pub(crate) fn plugin() -> &'static str {
    t(
        "平台插件：安装、启停、调用、授权与日志",
        "platform plugins: install, lifecycle, calls, grants and logs",
    )
}

#[must_use]
pub(crate) fn plugin_host() -> &'static str {
    t("运行插件宿主", "run the plugin host")
}

#[must_use]
pub(crate) fn plugin_list() -> &'static str {
    t("列出已安装插件", "list installed plugins")
}

#[must_use]
pub(crate) fn plugin_install() -> &'static str {
    t(
        "安装插件（本地目录 / zip / URL / GitHub 仓库）",
        "install a plugin (local directory / zip / URL / GitHub repository)",
    )
}

#[must_use]
pub(crate) fn plugin_update() -> &'static str {
    t(
        "升级到新版本（沿用记录的来源；--to 切换到已安装的版本）",
        "upgrade using the recorded source; --to activates an installed version",
    )
}

#[must_use]
pub(crate) fn plugin_setup() -> &'static str {
    t(
        "重跑安装向导：重新确认能力、按插件声明逐项询问配置",
        "re-run the setup wizard: re-confirm capabilities and walk the declared fields",
    )
}

#[must_use]
pub(crate) fn plugin_remove() -> &'static str {
    t("卸载插件", "uninstall a plugin")
}

#[must_use]
pub(crate) fn plugin_enable() -> &'static str {
    t("允许插件运行", "allow a plugin to run")
}

#[must_use]
pub(crate) fn plugin_disable() -> &'static str {
    t(
        "停止并禁止插件运行",
        "stop a plugin and forbid it from running",
    )
}

#[must_use]
pub(crate) fn plugin_start() -> &'static str {
    t("拉起插件进程", "start the plugin process")
}

#[must_use]
pub(crate) fn plugin_stop() -> &'static str {
    t("停止插件进程", "stop the plugin process")
}

#[must_use]
pub(crate) fn plugin_restart() -> &'static str {
    t("重启插件进程", "restart the plugin process")
}

#[must_use]
pub(crate) fn plugin_status() -> &'static str {
    t("单插件状态", "status of one plugin")
}

#[must_use]
pub(crate) fn plugin_ops() -> &'static str {
    t("列出插件声明的 op", "list the ops declared by a plugin")
}

#[must_use]
pub(crate) fn plugin_call() -> &'static str {
    t("调用插件 op", "call a plugin op")
}

#[must_use]
pub(crate) fn plugin_config() -> &'static str {
    t("配置读取 / 写入", "read or write plugin config")
}

#[must_use]
pub(crate) fn plugin_grant() -> &'static str {
    t("追加能力授权", "grant a capability")
}

#[must_use]
pub(crate) fn plugin_revoke() -> &'static str {
    t(
        "撤销能力授权（立即生效）",
        "revoke a capability (takes effect immediately)",
    )
}

#[must_use]
pub(crate) fn plugin_block() -> &'static str {
    t(
        "本机拉黑：立即停用且不再自动启动",
        "block locally: stop now and never auto-start",
    )
}

#[must_use]
pub(crate) fn plugin_unblock() -> &'static str {
    t("解除拉黑", "lift a local block")
}

#[must_use]
pub(crate) fn plugin_quarantine() -> &'static str {
    t(
        "隔离：保留产物但禁止运行",
        "quarantine: keep the artifact but forbid running",
    )
}

#[must_use]
pub(crate) fn plugin_release() -> &'static str {
    t("解除隔离", "release from quarantine")
}

#[must_use]
pub(crate) fn plugin_logs() -> &'static str {
    t("读取插件日志", "read plugin logs")
}

#[must_use]
pub(crate) fn plugin_verify() -> &'static str {
    t(
        "校验产物摘要与元数据",
        "verify artifact digest and metadata",
    )
}

#[must_use]
pub(crate) fn plugin_rollback() -> &'static str {
    t("回滚到上一版本", "roll back to the previous version")
}

#[must_use]
pub(crate) fn plugin_revocations() -> &'static str {
    t(
        "撤销列表：查看命中的记录，或从文件 / URL 更新",
        "revocation list: show entries or update from a file / URL",
    )
}

#[must_use]
pub(crate) fn plugin_revocation_file_arg() -> &'static str {
    t("撤销列表 JSON 文件", "revocation list JSON file")
}

#[must_use]
pub(crate) fn plugin_revocation_url_arg() -> &'static str {
    t(
        "撤销列表 URL（仅 HTTPS）",
        "revocation list URL (HTTPS only)",
    )
}

#[must_use]
pub(crate) fn plugin_revocation_sha256_arg() -> &'static str {
    t("期望的 sha256", "expected sha256")
}

#[must_use]
pub(crate) fn plugin_doctor() -> &'static str {
    t(
        "体检：记录、产物、宿主连通性",
        "doctor: records, artifacts and host connectivity",
    )
}

#[must_use]
pub(crate) fn plugin_config_get() -> &'static str {
    t("读取配置（密钥打码）", "read config (secrets masked)")
}

#[must_use]
pub(crate) fn plugin_config_set() -> &'static str {
    t("写入配置", "write config")
}

#[must_use]
pub(crate) fn plugin_json_arg() -> &'static str {
    t("输出 JSON", "output JSON")
}

#[must_use]
pub(crate) fn plugin_source_arg() -> &'static str {
    t(
        "本地路径、压缩包 URL 或 GitHub 仓库链接（裸链接装最新 Release，省略时由 --from / --url 指定）",
        "local path, archive URL or GitHub repository link (a bare link installs the latest release; omit when using --from / --url)",
    )
}

#[must_use]
pub(crate) fn plugin_from_arg() -> &'static str {
    t("从本地目录安装", "install from a local directory")
}

#[must_use]
pub(crate) fn plugin_url_arg() -> &'static str {
    t("从 URL 下载安装", "install from a URL")
}

#[must_use]
pub(crate) fn plugin_ref_arg() -> &'static str {
    t(
        "GitHub 仓库的分支 / tag / commit（缺省为最新 Release，无可用资产时回退默认分支）",
        "branch / tag / commit of the GitHub repository (default: the latest release, falling back to the default branch)",
    )
}

#[must_use]
pub(crate) fn plugin_sha256_arg() -> &'static str {
    t("期望的 SHA-256", "expected SHA-256")
}

#[must_use]
pub(crate) fn plugin_to_arg() -> &'static str {
    t("目标版本", "target version")
}

#[must_use]
pub(crate) fn plugin_prune_arg() -> &'static str {
    t("删除旧版本产物", "delete old version artifacts")
}

#[must_use]
pub(crate) fn plugin_yes_arg() -> &'static str {
    t(
        "跳过确认提问；安装向导中视为同意授权",
        "skip confirmation prompts; in the setup wizard this also approves capabilities",
    )
}

#[must_use]
pub(crate) fn plugin_no_setup_arg() -> &'static str {
    t(
        "跳过安装向导（不询问授权、不填写配置、不自动启动）",
        "skip the install wizard (no capability prompt, no configuration, no auto-start)",
    )
}

#[must_use]
pub(crate) fn plugin_update_no_setup_arg() -> &'static str {
    t(
        "跳过升级向导（不询问授权、不补齐配置、不重启）",
        "skip the update wizard (no capability prompt, no top-up, no restart)",
    )
}

#[must_use]
pub(crate) fn plugin_keep_data_arg() -> &'static str {
    t(
        "保留插件数据（配置与键值，默认随卸载删除）",
        "keep plugin data (configuration and key-values; deleted by default)",
    )
}

#[must_use]
pub(crate) fn plugin_keep_secrets_arg() -> &'static str {
    t(
        "保留密钥文件（默认删除），隐含 --keep-data",
        "keep the secrets file and the data directory (secrets are deleted by default)",
    )
}

#[must_use]
pub(crate) fn plugin_grace_arg() -> &'static str {
    t(
        "优雅退出等待秒数（最大 3600，超过按用法错误拒绝）",
        "graceful shutdown timeout in seconds (max 3600; larger values are rejected as a usage error)",
    )
}

#[must_use]
pub(crate) fn plugin_input_arg() -> &'static str {
    t(
        "调用参数 JSON / @文件 / -",
        "call input as JSON / @file / -",
    )
}

#[must_use]
pub(crate) fn plugin_stream_arg() -> &'static str {
    t("按流式输出", "stream the output")
}

#[must_use]
pub(crate) fn plugin_follow_arg() -> &'static str {
    t("持续跟随新日志", "keep following new log lines")
}

#[must_use]
pub(crate) fn plugin_tail_arg() -> &'static str {
    t("读取的行数", "number of lines to read")
}

#[must_use]
pub(crate) fn plugin_target_arg() -> &'static str {
    t("插件 id 或产物目录", "plugin id or artifact directory")
}

#[must_use]
pub(crate) fn plugin_key_arg() -> &'static str {
    t(
        "配置键，支持 a.b.c 嵌套路径",
        "config key; dotted paths like a.b.c are supported",
    )
}

#[must_use]
pub(crate) fn plugin_value_arg() -> &'static str {
    t("配置值", "config value")
}

#[must_use]
pub(crate) fn plugin_file_arg() -> &'static str {
    t(
        "从文件读取 JSON 值；数组和对象在 PowerShell 下会丢掉内层引号，用这个",
        "read the value as JSON from a file; use this for arrays and objects in PowerShell",
    )
}

#[must_use]
pub(crate) fn plugin_secret_arg() -> &'static str {
    t("按密钥处理（输入不回显）", "treat as a secret (no echo)")
}

#[must_use]
pub(crate) fn plugin_data_dir_arg() -> &'static str {
    t(
        "平台数据目录；缺省用当前配置",
        "platform data directory; defaults to current config",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locale::Lang;

    /// 每条文案在两种语言下都必须非空，且中文语言下确实含中文
    #[test]
    fn both_languages_are_populated() {
        let all: [(&'static str, &'static str); 4] = [
            (about(), about()),
            (server(), server()),
            (java_install(), java_install()),
            (workspace_doctor_only_arg(), workspace_doctor_only_arg()),
        ];
        for (zh, en) in all {
            assert!(!zh.is_empty() && !en.is_empty(), "{zh} / {en}");
        }
        locale::set(Lang::Zh);
        let zh = server_create();
        locale::set(Lang::En);
        let en = server_create();
        assert_ne!(zh, en);
        assert!(!zh.is_ascii(), "中文文案应含非 ASCII: {zh}");
        assert!(en.is_ascii(), "英文文案应为 ASCII: {en}");
    }
}
