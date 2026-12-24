#!/usr/bin/env sh
# check-api-contract.sh 的行为测试：在临时 git 仓库构造基线与当前 manifest，
# 覆盖 feature 增删、级联扩张 / 收紧、backend 兼容修复例外、default、MSRV、
# 版本回归与破坏性变更的版本边界。
#
# 用法：sh scripts/test-api-contract.sh

set -eu

# Git hook 会带 GIT_DIR / GIT_INDEX_FILE 等环境变量；临时仓库里的 git 命令
# 必须完全脱离宿主仓库，否则会改写当前仓库的配置、索引或分支。
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_COMMON_DIR GIT_PREFIX \
	GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES

root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd) || exit 1
script="$root/scripts/check-api-contract.sh"

tmp_dir=$(mktemp -d "${TMPDIR:-/tmp}/mcsup-api-contract-test.XXXXXX")
trap 'rm -rf "$tmp_dir"' EXIT INT TERM
repo="$tmp_dir/repo"

mkdir -p "$repo/crates/mcsup" "$repo/scripts"
cp "$script" "$repo/scripts/check-api-contract.sh"

write_baseline() {
	cat >"$repo/Cargo.toml" <<'EOF'
[workspace]
members = ["crates/mcsup"]

[workspace.package]
version = "0.1.0"
rust-version = "1.89"
EOF
	cat >"$repo/crates/mcsup/Cargo.toml" <<'EOF'
[package]
name = "mcsup"
version.workspace = true

[features]
default = []
core = ["dep:core"]
backend = ["dep:backend", "port"]
extra = ["port"]
EOF
	write_msrv_support 1.89
}

write_msrv_support() {
	cat >"$repo/clippy.toml" <<EOF
msrv = "$1"
EOF
	mkdir -p "$repo/.github/workflows"
	cat >"$repo/.github/workflows/test.yml" <<EOF
jobs:
  msrv:
    env:
      MSRV: "$1"
EOF
}

write_workspace() {
	cat >"$repo/Cargo.toml" <<EOF
[workspace]
members = ["crates/mcsup"]

[workspace.package]
version = "$1"
rust-version = "$2"
EOF
}

write_features() {
	cat >"$repo/crates/mcsup/Cargo.toml" <<EOF
[package]
name = "mcsup"
version.workspace = true

[features]
$1
EOF
}

reset_repo() {
	git -C "$repo" reset --hard -q v0.1.0
	git -C "$repo" clean -fdq
}

run_contract() {
	(cd "$repo" && sh scripts/check-api-contract.sh) >"$tmp_dir/out" 2>&1
}

expect_pass() {
	label=$1
	if ! run_contract; then
		printf '失败：%s 应通过\n' "$label" >&2
		cat "$tmp_dir/out" >&2
		exit 1
	fi
}

expect_fail() {
	label=$1
	if run_contract; then
		printf '失败：%s 应失败\n' "$label" >&2
		cat "$tmp_dir/out" >&2
		exit 1
	fi
}

expect_output() {
	label=$1
	needle=$2
	if ! grep -qF -- "$needle" "$tmp_dir/out"; then
		printf '失败：%s 输出缺少「%s」\n' "$label" "$needle" >&2
		cat "$tmp_dir/out" >&2
		exit 1
	fi
}

git -C "$repo" init -q
git -C "$repo" config user.email "test@example.invalid"
git -C "$repo" config user.name "MCSUP Test"
write_baseline
git -C "$repo" add Cargo.toml clippy.toml .github/workflows/test.yml \
	crates/mcsup/Cargo.toml scripts/check-api-contract.sh
git -C "$repo" commit -qm baseline
git -C "$repo" tag v0.1.0
# 不可达的 tag 不应成为默认基线。
git -C "$repo" commit -q --allow-empty -m future
git -C "$repo" tag v9.9.9
git -C "$repo" reset --hard -q v0.1.0

reset_repo
expect_pass "相同清单"
expect_output "相同清单" "对比基线 v0.1.0"

reset_repo
write_features 'default = []
core = ["dep:core"]
backend = ["dep:backend", "port"]
extra = ["port"]
new = ["port"]'
expect_pass "新增 feature"
expect_output "新增 feature" "新增 feature（兼容）：new"

reset_repo
write_features 'default = []
backend = ["dep:backend", "port"]
extra = ["port"]'
expect_fail "删除 feature"
expect_output "删除 feature" '删除或重命名 feature `core`'

reset_repo
write_features 'default = ["port"]
core = ["dep:core"]
backend = ["dep:backend", "port"]
extra = ["port"]'
expect_fail "default 变化"
expect_output "default 变化" '`default` feature 发生变化'

reset_repo
write_workspace 0.1.0 1.90
write_msrv_support 1.90
expect_fail "MSRV 抬高"
expect_output "MSRV 抬高" "MSRV 抬高：1.89 → 1.90"

reset_repo
write_workspace 0.2.0 1.90
write_msrv_support 1.90
expect_pass "MSRV 抬高且升 minor"

reset_repo
write_workspace 0.1.0 1.90
expect_fail "MSRV 声明不一致"
expect_output "MSRV 声明不一致" "MSRV 声明不一致"

reset_repo
write_features 'default = []
core = ["dep:core"]
backend = ["dep:backend", "port"]
extra = ["port", "core"]'
expect_fail "级联扩张"
expect_output "级联扩张" '扩大 feature `extra` 的级联：新增 core'

reset_repo
write_features 'default = []
core = ["dep:core"]
backend = ["dep:backend", "port"]
extra = []'
expect_pass "级联收紧"
expect_output "级联收紧" 'feature `extra` 级联收紧（兼容）：移除 port'

reset_repo
write_features 'default = []
core = ["dep:core"]
backend = ["dep:backend", "backup", "port", "protocol", "runtime", "transport"]
extra = ["port"]'
expect_pass "backend 兼容修复"
expect_output "backend 兼容修复" 'feature `backend` 级联扩张（已登记兼容修复）'

reset_repo
write_features 'default = []
core = ["dep:core"]
backend = ["dep:backend", "backup", "port", "protocol", "runtime", "transport", "extra"]
extra = ["port"]'
expect_fail "backend 额外扩张"
expect_output "backend 额外扩张" '扩大 feature `backend` 的级联：新增 backup, extra, protocol, runtime, transport'

reset_repo
write_workspace 0.2.0 1.89
write_features 'default = []
backend = ["dep:backend", "port"]
extra = ["port"]'
expect_pass "破坏性变更升 minor"

reset_repo
write_workspace 0.0.9 1.89
expect_fail "版本低于基线"
expect_output "版本低于基线" "当前版本 0.0.9 低于基线 0.1.0"

printf 'API 契约检查测试通过（13 个用例）。\n'
