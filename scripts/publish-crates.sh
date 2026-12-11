#!/usr/bin/env sh
# 按依赖顺序发布 MCSUP crates 到 crates.io。
#
# 入口：
#   macOS / Linux:  sh scripts/publish-crates.sh
#   Windows:        在 Git Bash 中运行同一条命令
#
# 默认发布 workspace 内所有可发布 crate：从 `cargo metadata --no-deps` 读取
# 包与依赖，按拓扑序排列，门面 `mcsup` 最后。也接受显式包名，按传入顺序发布。
#
# 行为：
# - 本地版本与 crates.io 已发布版本相同：跳过，不重复上传。
# - 本地版本高于 crates.io 最高版本：按新版本正常发布。
# - 本地版本低于 crates.io 最高版本：直接失败，提示先 bump 版本。
# - 目标版本已被 yank：直接失败（crates.io 不允许重发同一版本）。
# - 触发 crates.io 限流（HTTP 429）：默认读取恢复时间，等待后重试。
#   `--no-wait-on-rate-limit` 则立即失败，供 CI 使用；重新运行时已发布版本
#   会被自动跳过。
#
# 只依赖 sh 与常规工具（cargo / curl / awk / sed / grep / sort / tee）。

set -eu

ROOT=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd) || exit 1
cd "$ROOT" || exit 1

API="https://crates.io/api/v1/crates"
USER_AGENT="mcsup-publish/0.1 (+https://github.com/xjuunn/mcsup)"
DEFAULT_MAX_ATTEMPTS=12
DEFAULT_API_WAIT=60
DEFAULT_PUBLISH_WAIT=600

CHECK=0
LIST=0
NO_WAIT=0
MAX_ATTEMPTS=$DEFAULT_MAX_ATTEMPTS
VERSION=""
tmp=""

cleanup() {
	if [ -n "${tmp:-}" ]; then
		rm -rf "$tmp"
	fi
	return 0
}

trap cleanup 0
trap 'exit 130' 1 2 15

fail() {
	printf '错误: %s\n' "$*" >&2
	exit 1
}

usage() {
	cat <<'EOF'
按依赖顺序发布 MCSUP crates 到 crates.io。

用法：
  sh scripts/publish-crates.sh [选项] [crate ...]

省略 crate 时发布全部可发布 crate；显式指定时按参数顺序发布。

选项：
  --check                    只打印发布决策，不上传
  --list                     只打印自动计算的发布顺序
  --no-wait-on-rate-limit    crates.io 返回 429 时立即失败，不等待
  --max-attempts N           单次请求因限流重试的最大次数（默认 12）
  -h, --help                 显示帮助

Windows 在 Git Bash 中运行：
  sh scripts/publish-crates.sh
  "C:\Program Files\Git\bin\sh.exe" scripts/publish-crates.sh
EOF
}

require() {
	command -v "$1" >/dev/null 2>&1 || fail "找不到 $1；请先安装"
}

count_lines() {
	wc -l < "$1" | tr -d ' '
}

load_packages() {
	local line name version publish is_pub versions version_count version_list

	require cargo
	require awk
	require grep
	require sed
	require sort

	if ! cargo metadata --no-deps --format-version 1 > "$tmp/metadata.json"; then
		fail "cargo metadata 失败"
	fi

	# cargo metadata 输出是单行压缩 JSON。每个 package 对象都以
	# {"name":"...","version":"...","id":"path+file:// 开头，依赖对象没有
	# version/id 这一组合。只在 package 对象前插入换行，避免写完整 JSON
	# 解析器。
	awk '{ gsub(/\{"name":"[^"]*","version":"[^"]*","id":"path[+]file:\/\//, "\n&"); print }' \
		"$tmp/metadata.json" > "$tmp/pkg-lines"

	if ! grep -q '^{"name":"' "$tmp/pkg-lines"; then
		fail "无法解析 cargo metadata 的包列表"
	fi

	: > "$tmp/packages"
	while IFS= read -r line; do
		case "$line" in
			'{"name":"'*) ;;
			*) continue ;;
		esac
		name=$(printf '%s\n' "$line" | awk -F'"' '{print $4}')
		version=$(printf '%s\n' "$line" | awk -F'"' '{print $8}')
		publish=$(printf '%s\n' "$line" | grep -oE '"publish":(\[[^]]*\]|null)' | head -1 || true)
		case "$publish" in
			'"publish":[]') is_pub=0 ;;
			*) is_pub=1 ;;
		esac
		[ -n "$name" ] && [ -n "$version" ] || fail "无法解析 cargo metadata 的包记录"
		printf '%s\t%s\t%s\n' "$name" "$version" "$is_pub" >> "$tmp/packages"
	done < "$tmp/pkg-lines"

	awk -F '\t' '{print $1}' "$tmp/packages" | sort > "$tmp/all-names"
	awk -F '\t' '$3 == 1 {print $1}' "$tmp/packages" | sort > "$tmp/publishable"
	[ -s "$tmp/publishable" ] || fail "没有找到可发布的 crate"
	if ! grep -qxF mcsup "$tmp/publishable"; then
		fail "没有找到可发布的门面包 mcsup"
	fi

	versions=$(awk -F '\t' '$3 == 1 {print $2}' "$tmp/packages" | sort -u)
	version_count=$(printf '%s\n' "$versions" | grep -c . || true)
	if [ "$version_count" -ne 1 ]; then
		version_list=$(printf '%s\n' "$versions" | tr '\n' ' ')
		fail "可发布 crate 的版本不一致：$version_list"
	fi
	VERSION=$(printf '%s\n' "$versions" | head -1)
}

build_edges() {
	local line name is_pub dep_objects dep dep_name dep_kind

	: > "$tmp/edges"
	while IFS= read -r line; do
		case "$line" in
			'{"name":"'*) ;;
			*) continue ;;
		esac
		name=$(printf '%s\n' "$line" | awk -F'"' '{print $4}')
		is_pub=$(awk -F '\t' -v n="$name" '$1 == n {print $3}' "$tmp/packages" | head -1)
		[ "${is_pub:-0}" = "1" ] || continue

		# 依赖对象固定以 name/source/req/kind 开头；package 对象和 target
		# 对象都不匹配这个组合。
		dep_objects=$(printf '%s\n' "$line" | grep -o '{"name":"[^"]*","source":[^,]*,"req":"[^"]*","kind":[^,}]*' || true)
		[ -n "$dep_objects" ] || continue

		while IFS= read -r dep; do
			[ -n "$dep" ] || continue
			dep_name=$(printf '%s\n' "$dep" | sed -n 's/^{"name":"\([^"]*\)".*/\1/p')
			dep_kind=$(printf '%s\n' "$dep" | grep -oE '"kind":(null|"dev"|"build")' | head -1 | cut -d: -f2 || true)
			if [ "$dep_kind" = '"dev"' ]; then
				continue
			fi
			if [ "$dep_name" = "$name" ]; then
				continue
			fi
			if grep -qxF "$dep_name" "$tmp/publishable"; then
				printf '%s %s\n' "$dep_name" "$name" >> "$tmp/edges"
			elif grep -qxF "$dep_name" "$tmp/all-names"; then
				fail "发布包 $name 依赖未发布的 workspace 包 $dep_name"
			fi
		done <<EOF
$dep_objects
EOF
	done < "$tmp/pkg-lines"

	sort -u "$tmp/edges" > "$tmp/edges.sorted"
	mv "$tmp/edges.sorted" "$tmp/edges"
}

topological_order() {
	local total progressed pkg ready deps dep remaining

	: > "$tmp/order"
	: > "$tmp/done"
	total=$(count_lines "$tmp/publishable")

	while [ "$(count_lines "$tmp/order")" -lt "$total" ]; do
		progressed=0
		while IFS= read -r pkg; do
			if grep -qxF "$pkg" "$tmp/done"; then
				continue
			fi
			ready=1
			deps=$(awk -v p="$pkg" '$2 == p { print $1 }' "$tmp/edges")
			for dep in $deps; do
				if ! grep -qxF "$dep" "$tmp/done"; then
					ready=0
					break
				fi
			done
			if [ "$ready" -eq 1 ]; then
				printf '%s\n' "$pkg" >> "$tmp/order"
				printf '%s\n' "$pkg" >> "$tmp/done"
				progressed=1
			fi
		done < "$tmp/publishable"

		if [ "$progressed" -eq 0 ]; then
			remaining=$(awk 'NR == FNR { done[$0] = 1; next } !($0 in done)' "$tmp/done" "$tmp/publishable" | tr '\n' ' ')
			fail "检测到 workspace 依赖环，无法确定发布顺序：$remaining"
		fi
	done
}

seconds_until() {
	local target now ts delay

	target=$1
	now=$(date +%s)
	ts=""
	if ts=$(date -d "$target" +%s 2>/dev/null); then
		:
	elif ts=$(TZ=UTC date -j -f "%a, %d %b %Y %H:%M:%S GMT" "$target" +%s 2>/dev/null); then
		:
	elif ts=$(TZ=UTC date -j -f "%Y-%m-%dT%H:%M:%SZ" "$target" +%s 2>/dev/null); then
		:
	else
		return 1
	fi
	delay=$((ts - now + 15))
	[ "$delay" -ge 30 ] || delay=30
	printf '%s\n' "$delay"
}

retry_wait() {
	local headers body default value seconds when

	headers=$1
	body=$2
	default=$3
	value=""

	if [ -f "$headers" ]; then
		value=$(grep -i '^Retry-After:' "$headers" 2>/dev/null | tail -1 | sed 's/^[^:]*:[[:space:]]*//; s/[[:space:]]*$//' || true)
	fi

	if [ -n "$value" ]; then
		case "$value" in
			''|*[!0-9]*)
				if seconds=$(seconds_until "$value"); then
					printf '%s\n' "$seconds"
					return 0
				fi
				;;
			*)
				seconds=$((value + 15))
				[ "$seconds" -ge 30 ] || seconds=30
				printf '%s\n' "$seconds"
				return 0
				;;
		esac
	fi

	if [ -f "$body" ]; then
		when=$(grep -oE 'try again after [A-Z][a-z]{2}, [0-9]{1,2} [A-Z][a-z]{2} [0-9]{4} [0-9]{2}:[0-9]{2}:[0-9]{2} GMT' "$body" | head -1 | sed 's/^try again after //' || true)
		if [ -z "$when" ]; then
			when=$(grep -oE 'try again after [0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9:.]+Z' "$body" | head -1 | sed 's/^try again after //' || true)
		fi
		if [ -n "$when" ]; then
			when=$(printf '%s\n' "$when" | sed 's/\.[0-9]*Z$/Z/')
			if seconds=$(seconds_until "$when"); then
				printf '%s\n' "$seconds"
				return 0
			fi
		fi
	fi

	printf '%s\n' "$default"
}

api_get() {
	local url body headers attempt code delay

	url=$1
	body=$2
	headers=$3
	attempt=1

	while [ "$attempt" -le "$MAX_ATTEMPTS" ]; do
		if ! code=$(curl -sS --connect-timeout 10 --max-time 30 -A "$USER_AGENT" -D "$headers" -o "$body" -w '%{http_code}' "$url"); then
			fail "无法访问 $url"
		fi
		if [ "$code" -ne 429 ]; then
			printf '%s\n' "$code"
			return 0
		fi
		if [ "$NO_WAIT" -eq 1 ]; then
			printf '错误: crates.io API 限流（%s），按 --no-wait-on-rate-limit 直接失败\n' "$url" >&2
			return 1
		fi
		delay=$(retry_wait "$headers" "$body" "$DEFAULT_API_WAIT")
		printf 'crates.io API 限流，等待 %s 秒后重试：%s\n' "$delay" "$url" >&2
		sleep "$delay"
		attempt=$((attempt + 1))
	done

	printf '错误: 查询 %s 连续被限流\n' "$url" >&2
	return 1
}

version_compare() {
	awk -v a="$1" -v b="$2" '
		function core(x,   p) {
			sub(/[+].*/, "", x)
			p = index(x, "-")
			if (p > 0) x = substr(x, 1, p - 1)
			return x
		}
		function pre(x,   p) {
			sub(/[+].*/, "", x)
			p = index(x, "-")
			if (p > 0) return substr(x, p + 1)
			return ""
		}
		function cmp_core(x, y,   xs, ys, n, m, i, max, xi, yi) {
			n = split(x, xs, ".")
			m = split(y, ys, ".")
			max = (n > m) ? n : m
			for (i = 1; i <= max; i++) {
				xi = (i <= n) ? xs[i] + 0 : 0
				yi = (i <= m) ? ys[i] + 0 : 0
				if (xi > yi) return 1
				if (xi < yi) return -1
			}
			return 0
		}
		function cmp_pre(x, y,   xs, ys, n, m, i, max, xn, yn) {
			if (x == y) return 0
			if (x == "") return 1
			if (y == "") return -1
			n = split(x, xs, ".")
			m = split(y, ys, ".")
			max = (n > m) ? n : m
			for (i = 1; i <= max; i++) {
				if (i > n) return -1
				if (i > m) return 1
				if (xs[i] == ys[i]) continue
				xn = (xs[i] ~ /^[0-9]+$/)
				yn = (ys[i] ~ /^[0-9]+$/)
				if (xn && yn) {
					if ((xs[i] + 0) > (ys[i] + 0)) return 1
					return -1
				}
				if (xn) return -1
				if (yn) return 1
				return (xs[i] > ys[i]) ? 1 : -1
			}
			return 0
		}
		BEGIN {
			c = cmp_core(core(a), core(b))
			if (c != 0) { print c; exit }
			print cmp_pre(pre(a), pre(b))
		}
	'
}

check_package() {
	local package version body headers code yanked max_version cmp

	package=$1
	version=$2
	body="$tmp/api-body.json"
	headers="$tmp/api-headers.txt"

	if ! code=$(api_get "$API/$package/$version" "$body" "$headers"); then
		return 1
	fi

	case "$code" in
		200)
			yanked=$(grep -oE '"yanked":(true|false)' "$body" | head -1 | cut -d: -f2 || true)
			if [ "$yanked" = "true" ]; then
				printf '错误（%s）: %s 已被 yank，不能重新发布；请 bump 版本\n' "$package" "$version" >&2
				return 1
			fi
			printf '%s: %s 已发布，跳过\n' "$package" "$version"
			return 2
			;;
		404)
			if ! code=$(api_get "$API/$package" "$body" "$headers"); then
				return 1
			fi
			case "$code" in
				404)
					printf '%s: crates.io 尚未发布，需要发布 %s\n' "$package" "$version"
					return 0
					;;
				200)
					max_version=$(grep -o '"max_version":"[^"]*"' "$body" | head -1 | cut -d'"' -f4 || true)
					if [ -z "$max_version" ]; then
						max_version=$(grep -o '"max_stable_version":"[^"]*"' "$body" | head -1 | cut -d'"' -f4 || true)
					fi
					if [ -z "$max_version" ]; then
						printf '错误（%s）: 无法解析 crates.io 最高版本\n' "$package" >&2
						return 1
					fi
					cmp=$(version_compare "$version" "$max_version") || return 1
					case "$cmp" in
						1)
							printf '%s: 本地 %s 高于 registry %s，需要发布\n' "$package" "$version" "$max_version"
							return 0
							;;
						*)
							printf '错误（%s）: 本地版本 %s 不高于 crates.io 最高版本 %s；先 bump 版本再发布\n' "$package" "$version" "$max_version" >&2
							return 1
							;;
					esac
					;;
				*)
					printf '错误（%s）: 查询 crates.io 返回 HTTP %s\n' "$package" "$code" >&2
					return 1
					;;
			esac
			;;
		*)
			printf '错误（%s）: 查询 crates.io 返回 HTTP %s\n' "$package" "$code" >&2
			return 1
			;;
	esac
}

publish_package() {
	local package version attempt status_file log_file status delay

	package=$1
	version=$2
	status_file="$tmp/publish-status"
	log_file="$tmp/publish.log"
	attempt=1

	while [ "$attempt" -le "$MAX_ATTEMPTS" ]; do
		printf '%s: 发布 %s（第 %s 次）\n' "$package" "$version" "$attempt"
		: > "$status_file"
		: > "$log_file"
		set +e
		{ cargo publish -p "$package" --all-features 2>&1; printf '%s\n' "$?" > "$status_file"; } | tee "$log_file"
		set -e
		status=$(cat "$status_file" 2>/dev/null || printf '1')
		case "$status" in
			''|*[!0-9]*) status=1 ;;
		esac

		if [ "$status" -eq 0 ]; then
			printf '%s: 已发布 %s\n' "$package" "$version"
			return 0
		fi

		if grep -qE 'status 429|Too Many Requests' "$log_file"; then
			if [ "$NO_WAIT" -eq 1 ]; then
				printf '错误（%s）: crates.io 限流，按 --no-wait-on-rate-limit 直接失败\n' "$package" >&2
				return 1
			fi
			delay=$(retry_wait "" "$log_file" "$DEFAULT_PUBLISH_WAIT")
			printf '%s: crates.io 限流，等待 %s 秒后重试\n' "$package" "$delay"
			sleep "$delay"
			attempt=$((attempt + 1))
			continue
		fi

		if grep -qE 'already uploaded|already exists' "$log_file"; then
			printf '%s: %s 已存在，跳过\n' "$package" "$version"
			return 0
		fi

		printf '%s: 发布失败\n' "$package" >&2
		return 1
	done

	printf '%s: 重试 %s 次后仍未发布\n' "$package" "$MAX_ATTEMPTS" >&2
	return 1
}

main() {
	local package decision target_text

	while [ "$#" -gt 0 ]; do
		case "$1" in
			--check)
				CHECK=1
				shift
				;;
			--list)
				LIST=1
				shift
				;;
			--no-wait-on-rate-limit)
				NO_WAIT=1
				shift
				;;
			--max-attempts)
				[ "$#" -ge 2 ] || fail "--max-attempts 需要参数"
				MAX_ATTEMPTS=$2
				shift 2
				;;
			--max-attempts=*)
				MAX_ATTEMPTS=${1#*=}
				shift
				;;
			-h|--help)
				usage
				return 0
				;;
			--)
				shift
				break
				;;
			-*)
				fail "未知选项: $1"
				;;
			*)
				break
				;;
		esac
	done

	case "$MAX_ATTEMPTS" in
		''|*[!0-9]*) fail "--max-attempts 必须是正整数" ;;
	esac
	[ "$MAX_ATTEMPTS" -gt 0 ] || fail "--max-attempts 必须大于 0"

	require mktemp
	if ! tmp=$(mktemp -d "${TMPDIR:-/tmp}/mcsup-publish.XXXXXX" 2>/dev/null); then
		tmp=$(mktemp -d 2>/dev/null) || fail "无法创建临时目录"
	fi

	load_packages
	build_edges
	topological_order

	if [ "$LIST" -eq 1 ]; then
		cat "$tmp/order"
		return 0
	fi

	if [ "$#" -gt 0 ]; then
		: > "$tmp/targets"
		for package in "$@"; do
			if ! grep -qxF "$package" "$tmp/publishable"; then
				fail "不是本 workspace 的可发布 crate: $package"
			fi
			printf '%s\n' "$package" >> "$tmp/targets"
		done
	else
		cp "$tmp/order" "$tmp/targets"
	fi

	target_text=$(tr '\n' ' ' < "$tmp/targets" | sed 's/[[:space:]]*$//')
	printf '发布版本：%s\n' "$VERSION"
	printf '发布顺序：%s\n' "$target_text"
	if [ "$CHECK" -eq 1 ]; then
		printf '模式：check（不上传）\n'
	elif [ "$NO_WAIT" -eq 1 ]; then
		printf '模式：遇到 crates.io 限流立即失败\n'
	else
		printf '模式：遇到 crates.io 限流等待后重试\n'
	fi

	require curl
	if [ "$CHECK" -eq 0 ]; then
		require tee
	fi

	while IFS= read -r package; do
		if check_package "$package" "$VERSION"; then
			decision=0
		else
			decision=$?
		fi
		if [ "$decision" -eq 1 ]; then
			return 1
		fi
		if [ "$decision" -eq 2 ]; then
			continue
		fi
		if [ "$CHECK" -eq 1 ]; then
			continue
		fi
		if ! publish_package "$package" "$VERSION"; then
			return 1
		fi
	done < "$tmp/targets"

	if [ "$CHECK" -eq 1 ]; then
		printf 'check 完成\n'
	else
		printf '发布完成：%s\n' "$target_text"
	fi
}

main "$@"
