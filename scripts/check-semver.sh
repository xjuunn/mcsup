#!/usr/bin/env sh
# 门面公共 API 的 semver 检查。放在 CI 与发布前，不进入本地 scripts/check.sh。
#
# 用 cargo-semver-checks 对比基线与当前 `mcsup` 的公共项（--all-features 覆盖
# 所有 feature 下的 API）。`mcsup` 自身声明的 bootstrap / kit / remote 接口
# 在这里被完整检查；跨 crate 重导出的内层项不会穿透 rustdoc 检查，内层 crate
# 需评审或另行用 `--workspace` 核对（当前相对 v0.1.0 存在存量字段新增漂移，
# 归入破坏窗口处理）。
#
# 基线默认取当前分支可达的最新 v* tag；本地缺少工具时明确失败而不是静默跳过。
#
# 用法：
#   sh scripts/check-semver.sh
#   MCSUP_API_BASELINE=v0.1.0 sh scripts/check-semver.sh
#   sh scripts/check-semver.sh --baseline v0.1.0

set -eu

root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd) || exit 1
cd "$root" || exit 1

baseline=${MCSUP_API_BASELINE:-}
if [ "$#" -gt 0 ]; then
	case "$1" in
	--baseline)
		if [ "$#" -lt 2 ]; then
			printf '用法：%s [--baseline <git-ref>]\n' "$0" >&2
			exit 2
		fi
		baseline=$2
		;;
	*)
		printf '未知参数：%s\n用法：%s [--baseline <git-ref>]\n' "$1" "$0" >&2
		exit 2
		;;
	esac
fi

if [ -z "$baseline" ]; then
	baseline=$(git tag --list 'v*' --merged HEAD --sort=-version:refname | head -n 1 || true)
fi

if [ -z "$baseline" ]; then
	printf 'semver 检查跳过：未找到当前分支可达的 v* 发布 tag，可用 MCSUP_API_BASELINE 指定基线\n' >&2
	exit 0
fi

if ! git rev-parse --verify --quiet "$baseline^{commit}" >/dev/null; then
	printf 'semver 检查失败：基线 %s 不存在于当前仓库（需要完整 tag 历史）\n' "$baseline" >&2
	exit 1
fi

if ! cargo semver-checks --version >/dev/null 2>&1; then
	printf '缺少 cargo-semver-checks，请先安装：cargo install cargo-semver-checks --locked\n' >&2
	exit 1
fi

printf '==> semver 检查（基线 %s）\n' "$baseline"
cargo semver-checks check-release \
	--all-features \
	--baseline-rev "$baseline" \
	--package mcsup
