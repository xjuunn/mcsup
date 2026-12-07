#!/usr/bin/env sh
# 列出所有 worktree 的「该不该删」与磁盘占用。只读，不删除任何东西。
#
# 规则来自 docs/development-workflow.md：worktree 有提交即任务结束，应删除。
# 这条规则靠记忆执行不住，所以在这里把判断结果摊开。
#
# 用法：sh scripts/worktree-status.sh

set -u

root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd) || exit 1
cd "$root" || exit 1

# 与 clean-worktrees.sh 一致：以本地 master 为合入目标，避免把已合入但未推送的
# worktree 误判成未合入。
base=${MCSUP_BASE:-master}
if ! git rev-parse --verify --quiet "$base" >/dev/null; then
	base=origin/master
fi

# 目录大小：优先 du（Git Bash / Linux / macOS），没有就跳过
dir_size() {
	if command -v du >/dev/null 2>&1; then
		du -sh "$1" 2>/dev/null | awk '{print $1}'
	else
		printf '?'
	fi
}

# 表头用 ASCII：Windows 终端默认不是 UTF-8 代码页，中文表头会错位
printf '%-9s %-6s %-6s %-5s %s\n' STATE BEHIND AHEAD DIRTY PATH

main_path=$(git worktree list --porcelain | sed -n 's/^worktree //p' | head -n 1)
common=$(CDPATH='' cd -- "$(git rev-parse --git-common-dir)" 2>/dev/null && pwd) || common=
build_root=${common:+$common/mcsup-build}

git worktree list --porcelain | awk '
	/^worktree / { if (path != "") print path "\t" head; path = substr($0, 10); head = "" }
	/^HEAD /     { head = substr($0, 6) }
	END          { if (path != "") print path "\t" head }
' | while IFS="$(printf '\t')" read -r path head; do
	[ -n "$path" ] || continue
	norm=$(CDPATH='' cd -- "$path" 2>/dev/null && pwd) || norm=$path
	label=worktree

	if [ ! -d "$path" ]; then
		printf '%-9s %-6s %-6s %-5s %s（目录不存在，git worktree prune 可清理）\n' \
			MISSING - - - "$path"
		continue
	fi

	dirty=$(git -C "$path" status --porcelain 2>/dev/null | wc -l | tr -d ' ')
	ahead=$(git -C "$path" rev-list --count "$base..HEAD" 2>/dev/null || echo '?')
	behind=$(git -C "$path" rev-list --count "HEAD..$base" 2>/dev/null || echo '?')

	if [ "$path" = "$main_path" ]; then
		label=main
	elif [ "$dirty" != "0" ]; then
		label=dirty
	elif [ "$ahead" = "0" ]; then
		label=removable
	elif [ "$ahead" = "?" ]; then
		label=unknown
	else
		label=pending
	fi

	# 构建缓存不在 worktree 内，而在 `.git/mcsup-build/<目录名>`；只有旧布局
	# 才会把 target 放在 worktree 里。
	cache="$build_root/$(basename -- "$path")"
	if [ -n "$build_root" ] && [ -d "$cache" ]; then
		size=$(dir_size "$cache")
	else
		size=$(dir_size "$path/target")
	fi
	printf '%-9s %-6s %-6s %-5s %s  target=%s\n' \
		"$label" "$behind" "$ahead" "$dirty" "$path" "$size"
done

# 孤儿构建缓存：目录名不再是现存 worktree，`clean-worktrees.sh` 会清扫
if [ -n "$build_root" ] && [ -d "$build_root" ]; then
	names=$(git worktree list --porcelain | sed -n 's/^worktree //p' | while IFS= read -r p; do
		basename -- "$p"
	done)
	if [ -n "$names" ]; then
		for d in "$build_root"/*; do
			[ -d "$d" ] || continue
			name=$(basename -- "$d")
			case $name in
				dev-tools | tmp) continue ;;
			esac
			printf '%s\n' "$names" | grep -Fxq -- "$name" && continue
			printf '%-9s %-6s %-6s %-5s %s  target=%s\n' \
				orphan - - - "$d" "$(dir_size "$d")"
		done
	fi
fi

cat <<'EOF'

BEHIND/AHEAD 相对本地 master（可用 MCSUP_BASE 覆盖）；DIRTY 为未提交条目数。
main      当前仓库，不删。
dirty     有未提交改动：任务未完成，继续在其中做。
pending   有提交未合入：待合入。
removable 无改动且已全部合入：按规范应删掉。
orphan    已删除 worktree 遗留的构建缓存，可回收。
删除：sh scripts/clean-worktrees.sh --yes（同时清扫孤儿缓存）
EOF
