#!/usr/bin/env sh
# 按依赖顺序发布 crate 到 crates.io，可重复执行。
#
# 行为：
# - 本地版本与 crates.io 已发布版本相同：跳过，不重复上传。
# - 本地版本高于 crates.io 最高版本：按新版本正常发布。
# - 本地版本低于 crates.io 最高版本：直接失败，提示先 bump 版本。
# - 目标版本已被 yank：直接失败（crates.io 不允许重发同一版本）。
# - 触发 crates.io 限流（HTTP 429）：读取响应里的恢复时间，等待后重试。
#
# crates.io 对新 crate 的限流是突发 5 个、之后每 10 分钟 1 个；新版本是突发
# 30 个、之后每 1 分钟 1 个。这里不自行估算配额，统一以 429 返回的时间为准。
#
# 用法：
#   sh scripts/publish-crates.sh mcsup-domain mcsup-auth ...
#   sh scripts/publish-crates.sh --check mcsup-domain ...   # 只打印决策，不上传
#
# 版本取自 [workspace.package].version，与 scripts/bump-version.sh 保持一致。

set -eu

root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd) || exit 1
cd "$root"

check=0
if [ "${1:-}" = '--check' ]; then
	check=1
	shift
fi
if [ "$#" -eq 0 ]; then
	printf '用法: sh scripts/publish-crates.sh [--check] <package>...\n' >&2
	exit 2
fi

version=$(sed -n 's/^version[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' Cargo.toml | head -n 1)
if [ -z "$version" ]; then
	printf '错误: 无法从 Cargo.toml 读取 workspace.package.version\n' >&2
	exit 1
fi

user_agent='mcsup-publish/0.1 (+https://github.com/xjuunn/mcsup)'
api='https://crates.io/api/v1/crates'

tmpdir=$(mktemp -d "${TMPDIR:-/tmp}/mcsup-publish.XXXXXX")
trap 'rm -rf "$tmpdir"' 0
trap 'exit 130' 1 2 15

# 查询 crate 在 crates.io 的状态，返回 HTTP 状态码（200 / 404）。
fetch_registry() {
	pkg=$1
	body=$2
	attempt=1
	while [ "$attempt" -le 5 ]; do
		if code=$(curl -sS -A "$user_agent" -o "$body" -w '%{http_code}' "$api/$pkg"); then
			case "$code" in
				200 | 404)
					printf '%s' "$code"
					return 0
					;;
				429)
					printf 'crates.io API 限流，60 秒后重试（%s）\n' "$pkg" >&2
					sleep 60
					attempt=$((attempt + 1))
					continue
					;;
				*)
					printf '错误: 查询 %s 返回 HTTP %s\n' "$pkg" "$code" >&2
					cat "$body" >&2
					return 1
					;;
			esac
		fi
		printf '错误: 无法查询 %s\n' "$pkg" >&2
		return 1
	done
	printf '错误: 查询 %s 连续被限流\n' "$pkg" >&2
	return 1
}

# 根据 crates.io 响应判断该 crate 应发布、跳过还是报错。
# 输出一行：publish / skip / error: <原因>
registry_decision() {
	python3 - "$version" "$1" <<'PY'
import json
import sys

version, path = sys.argv[1], sys.argv[2]

try:
    with open(path, encoding="utf-8") as handle:
        data = json.load(handle)
except Exception as exc:
    print(f"error: 无法解析 crates.io 响应: {exc}")
    raise SystemExit(0)

crate = data.get("crate")
versions = data.get("versions") or []
if not crate:
    print("error: crates.io 响应缺少 crate 字段")
    raise SystemExit(0)

for item in versions:
    if item.get("num") != version:
        continue
    if item.get("yanked"):
        print(f"error: {version} 已被 yank，不能重新发布；请 bump 版本")
    else:
        print("skip")
    raise SystemExit(0)

max_version = crate.get("max_version") or crate.get("max_stable_version")
if not max_version:
    print("publish")
    raise SystemExit(0)


def parse(value):
    value = value.split("+", 1)[0]
    core, _, pre = value.partition("-")
    return tuple(int(part) for part in core.split(".")), pre


def compare_pre(a, b):
    if a == b:
        return 0
    if not a:
        return 1
    if not b:
        return -1
    left, right = a.split("."), b.split(".")
    for x, y in zip(left, right):
        if x == y:
            continue
        if x.isdigit() and y.isdigit():
            xi, yi = int(x), int(y)
            return (xi > yi) - (xi < yi)
        if x.isdigit():
            return -1
        if y.isdigit():
            return 1
        return (x > y) - (x < y)
    return (len(left) > len(right)) - (len(left) < len(right))


def compare(a, b):
    left, left_pre = parse(a)
    right, right_pre = parse(b)
    if left != right:
        return (left > right) - (left < right)
    return compare_pre(left_pre, right_pre)


try:
    newer = compare(version, max_version)
except Exception as exc:
    print(f"error: 无法比较版本 {version} 与 {max_version}: {exc}")
    raise SystemExit(0)

if newer > 0:
    print("publish")
else:
    print(
        f"error: 本地版本 {version} 不高于 crates.io 最高版本 {max_version}；"
        "先 bump 版本再发布"
    )
PY
}

# 解析 cargo publish 的 429 输出，返回需要等待的秒数。
rate_limit_wait() {
	python3 - "$1" <<'PY'
import re
import sys
from datetime import datetime, timezone
from email.utils import parsedate_to_datetime

with open(sys.argv[1], encoding="utf-8", errors="replace") as handle:
    text = handle.read()

match = re.search(
    r"try again after ([A-Z][a-z]{2}, \d{1,2} [A-Z][a-z]{2} \d{4} "
    r"\d{2}:\d{2}:\d{2} GMT)",
    text,
)
if not match:
    match = re.search(r"try again after (\d{4}-\d{2}-\d{2}T[0-9:.]+Z)", text)
if not match:
    print(600)
    raise SystemExit(0)

raw = match.group(1)
try:
    if "T" in raw:
        when = datetime.fromisoformat(raw.replace("Z", "+00:00"))
    else:
        when = parsedate_to_datetime(raw)
    if when.tzinfo is None:
        when = when.replace(tzinfo=timezone.utc)
    wait = (when - datetime.now(timezone.utc)).total_seconds()
    print(max(30, int(wait) + 15))
except Exception:
    print(600)
PY
}

publish_pkg() {
	pkg=$1
	attempt=1
	max_attempts=12
	out="$tmpdir/$pkg.log"
	status_file="$tmpdir/$pkg.status"

	while [ "$attempt" -le "$max_attempts" ]; do
		printf '%s: 发布 %s（第 %s 次）\n' "$pkg" "$version" "$attempt"
		set +e
		{
			cargo publish -p "$pkg" --all-features 2>&1
			printf '%s\n' "$?" >"$status_file"
		} | tee "$out"
		set -e

		status=$(cat "$status_file")
		if [ "$status" -eq 0 ]; then
			printf '%s: 已发布 %s\n' "$pkg" "$version"
			return 0
		fi

		case "$(cat "$out")" in
			*'status 429'* | *'Too Many Requests'*)
				wait=$(rate_limit_wait "$out")
				printf '%s: crates.io 限流，等待 %s 秒后重试\n' "$pkg" "$wait"
				sleep "$wait"
				attempt=$((attempt + 1))
				continue
				;;
			*'already uploaded'* | *'already exists'*)
				printf '%s: %s 已存在，跳过\n' "$pkg" "$version"
				return 0
				;;
		esac

		printf '错误: %s 发布失败\n' "$pkg" >&2
		return 1
	done

	printf '错误: %s 重试 %s 次后仍未发布\n' "$pkg" "$max_attempts" >&2
	return 1
}

for pkg in "$@"; do
	body="$tmpdir/$pkg.json"
	code=$(fetch_registry "$pkg" "$body")
	if [ "$code" = '404' ]; then
		decision='publish'
		printf '%s: crates.io 尚未发布，作为新 crate 发布 %s\n' "$pkg" "$version"
	else
		decision=$(registry_decision "$body")
	fi

	case "$decision" in
		skip)
			printf '%s: %s 已发布，跳过\n' "$pkg" "$version"
			continue
			;;
		publish)
			if [ "$check" -eq 1 ]; then
				printf '%s: 需要发布 %s（check 模式，不上传）\n' "$pkg" "$version"
				continue
			fi
			;;
		error:*)
			printf '错误（%s）: %s\n' "$pkg" "${decision#error: }" >&2
			exit 1
			;;
		*)
			printf '错误（%s）: 无法识别的状态: %s\n' "$pkg" "$decision" >&2
			exit 1
			;;
	esac

	publish_pkg "$pkg"
done

if [ "$check" -eq 1 ]; then
	printf 'check 完成：%s\n' "$*"
else
	printf '发布完成：%s\n' "$*"
fi
