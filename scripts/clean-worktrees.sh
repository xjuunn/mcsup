#!/usr/bin/env sh
# 清理已合入 worktree 占用的编译产物与目录。默认只预览，加 --yes 才真删。
#
# 为什么默认不做全局共享 CARGO_TARGET_DIR：多个 agent 同时跑 check.sh 会争用
# 同一份 target 的锁与构建产物，并行退化成本地排队；不同分支交替写入还会互相
# 触发重编译。要跨 worktree 复用编译结果，用 sccache（RUSTC_WRAPPER=sccache），
# 它只共享产物、不共享构建状态。
#
# 体积问题出在没有回收，不出在没有共享。构建缓存在 worktree 之外
# （`.git/mcsup-build/<目录名>`），`git worktree remove` 不会带走它，因此本脚本
# 除删 worktree 外还会清扫「目录名不再是现存 worktree」的孤儿缓存。
#
# 判定与 scripts/worktree-status.sh 一致：无未提交改动且已全部合入 = 可删。
#
# 用法：
#   sh scripts/clean-worktrees.sh                          预览
#   sh scripts/clean-worktrees.sh --yes                    执行删除
#   sh scripts/clean-worktrees.sh --orphans-only --yes     只清扫孤儿构建缓存（不动 worktree）

set -u

root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd) || exit 1
cd "$root" || exit 1

# 合入目标是本地 master（本仓库先本地合入，推送另行决定）。按 origin/master
# 判定会把已合入本地 master、但尚未推送的 worktree 误判成「未合入」而拒绝删除。
base=${MCSUP_BASE:-master}
if ! git rev-parse --verify --quiet "$base" >/dev/null; then
	base=origin/master
fi

apply=no
orphans_only=no
for arg in "$@"; do
	case $arg in
		--yes) apply=yes ;;
		--orphans-only) orphans_only=yes ;;
		-h | --help)
			awk 'NR == 1 { next } /^#/ { sub(/^# ?/, ""); print; next } { exit }' "$0"
			exit 0
			;;
		*)
			printf '未知参数：%s\n' "$arg" >&2
			exit 2
			;;
	esac
done

dir_size() {
	if command -v du >/dev/null 2>&1; then
		du -sh "$1" 2>/dev/null | awk '{print $1}'
	else
		printf '?'
	fi
}

main_path=$(git worktree list --porcelain | sed -n 's/^worktree //p' | head -n 1)
common=$(CDPATH='' cd -- "$(git rev-parse --git-common-dir)" 2>/dev/null && pwd) || common=
build_root=${common:+$common/mcsup-build}

# 清扫已删除 worktree 的孤儿构建缓存
#
# 缓存目录名就是 worktree 目录名；目录名不再出现在 `git worktree list` 里即为
# 孤儿。`dev-tools` 是工具产物、`tmp` 是临时目录，均保留。拿不到 worktree 列表
# 时宁可不删：清空 `$names` 会把所有缓存都判成孤儿。
sweep_orphan_caches() {
	[ -n "$build_root" ] && [ -d "$build_root" ] || return 0
	names=$(git worktree list --porcelain | sed -n 's/^worktree //p' | while IFS= read -r p; do
		basename -- "$p"
	done)
	if [ -z "$names" ]; then
		printf '无法获取 worktree 列表，跳过构建缓存清扫\n' >&2
		return 0
	fi
	for d in "$build_root"/*; do
		[ -d "$d" ] || continue
		name=$(basename -- "$d")
		case $name in
			dev-tools | tmp) continue ;;
		esac
		printf '%s\n' "$names" | grep -Fxq -- "$name" && continue
		size=$(dir_size "$d")
		if [ "$apply" = yes ]; then
			rm -rf -- "$d"
			printf '已删除孤儿构建缓存 %s（回收 %s）\n' "$d" "$size"
		else
			printf '可删除孤儿构建缓存 %s（%s）\n' "$d" "$size"
		fi
	done
}

# 只清扫孤儿缓存：post-merge 钩子用这个模式，绝不动还活着的 worktree
# （包括刚建好、还没开始改的空 worktree）。
if [ "$orphans_only" = yes ]; then
	sweep_orphan_caches
	exit 0
fi

git worktree list --porcelain | awk '
	/^worktree / { if (path != "") print path; path = substr($0, 10) }
	END          { if (path != "") print path }
' | while IFS= read -r path; do
	[ -n "$path" ] || continue
	[ "$path" = "$main_path" ] && continue
	if [ ! -d "$path" ]; then
		printf '缺失 %s（可 git worktree prune）\n' "$path"
		continue
	fi
	dirty=$(git -C "$path" status --porcelain 2>/dev/null | wc -l | tr -d ' ')
	ahead=$(git -C "$path" rev-list --count "$base..HEAD" 2>/dev/null || echo '?')
	if [ "$dirty" != "0" ] || [ "$ahead" != "0" ]; then
		printf '保留 %s（未提交 %s 项，未合入 %s 个提交）\n' "$path" "$dirty" "$ahead"
		continue
	fi
	size=$(dir_size "$path")
	if [ "$apply" = yes ]; then
		# 不加 --force：目录里有未跟踪文件时 git 会拒绝，那正是需要人确认的情况，
		# 自动清掉会丢掉没提交的东西。
		if ! git worktree remove "$path" >/dev/null 2>&1; then
			printf '删除失败（有未跟踪文件或进程占用，请人工处理）：%s\n' "$path" >&2
			continue
		fi
		printf '已删除 %s（回收 %s）\n' "$path" "$size"
	else
		printf '可删除 %s（%s）\n' "$path" "$size"
	fi
done

sweep_orphan_caches

if [ "$apply" = no ]; then
	printf '\n这是预览。加 --yes 执行删除。\n'
fi
