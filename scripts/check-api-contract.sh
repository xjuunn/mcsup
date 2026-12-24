#!/usr/bin/env sh
# 公共 API feature / MSRV 契约检查。只读、廉价，进入本地门禁。
#
# 对比当前工作区与基线（默认当前分支可达的最新发布 tag）的：
# - 门面 feature 名集合：删除 / 改名属于破坏性变更，新增允许；
# - 门面 feature 级联：收紧允许，扩张属于破坏性变更（已登记兼容修复除外）；
# - `default` feature：任何变化都属于破坏性变更（约定保持空）；
# - 工作区 MSRV：抬高属于破坏性变更，降低允许。
#
# 检测到破坏性变更时要求版本按其语义化边界推进：0.x 升 minor，>=1.0 升 major。
# API 签名层面的 semver 检查由 scripts/check-semver.sh 在 CI / 发布前执行。
#
# 用法：
#   sh scripts/check-api-contract.sh
#   MCSUP_API_BASELINE=v0.1.0 sh scripts/check-api-contract.sh
#   sh scripts/check-api-contract.sh --baseline v0.1.0

set -eu

root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd) || exit 1
cd "$root" || exit 1

baseline=${MCSUP_API_BASELINE:-}
if [ "$#" -gt 0 ]; then
	case "$1" in
	--baseline)
		if [ "$#" -lt 2 ]; then
			printf '用法：%s --baseline <git-ref>\n' "$0" >&2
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
	printf 'API 契约检查跳过：未找到当前分支可达的 v* 发布 tag，可用 MCSUP_API_BASELINE 指定基线\n' >&2
	exit 0
fi

if ! git rev-parse --verify --quiet "$baseline^{commit}" >/dev/null; then
	printf 'API 契约检查失败：基线 %s 不存在于当前仓库（需要完整 tag 历史）\n' "$baseline" >&2
	exit 1
fi

tmp_dir=$(mktemp -d "${TMPDIR:-/tmp}/mcsup-api-contract.XXXXXX")
trap 'rm -rf "$tmp_dir"' EXIT INT TERM
old_root="$tmp_dir/Cargo.toml"
old_facade="$tmp_dir/mcsup-Cargo.toml"
git show "$baseline:Cargo.toml" >"$old_root"
git show "$baseline:crates/mcsup/Cargo.toml" >"$old_facade"

python3 - "$baseline" "$old_root" "$old_facade" Cargo.toml crates/mcsup/Cargo.toml <<'PY'
import os
import re
import sys

# 发布基线（v0.1.0 / v0.1.1）的 `backend` 公共 API 签名引用 protocol /
# transport / runtime / backup 的类型却未级联，下游只开 backend 时无法命名；
# 补齐级联属于兼容修复，已在 CHANGELOG 记录。这里只放行这一组精确的旧 → 新
# 集合，后续扩张仍按破坏性处理。
KNOWN_CASCADE_FIXES = {
    "backend": (
        {"dep:backend", "port"},
        {"dep:backend", "backup", "port", "protocol", "runtime", "transport"},
    ),
}


def section(text, name):
    current = None
    out = []
    for raw in text.splitlines():
        line = raw.split("#", 1)[0].strip()
        if not line:
            continue
        if line.startswith("[") and line.endswith("]"):
            current = line.strip("[]").strip()
            continue
        if current == name:
            out.append(line)
    return out


def parse_workspace(path):
    text = open(path, encoding="utf-8").read()
    version = None
    msrv = None
    for line in section(text, "workspace.package"):
        m = re.match(r'version\s*=\s*"([^"]+)"', line)
        if m:
            version = m.group(1)
        m = re.match(r'rust-version\s*=\s*"([^"]+)"', line)
        if m:
            msrv = m.group(1)
    return version, msrv


def parse_msrv_file(path, pattern):
    if not os.path.exists(path):
        return None
    for raw in open(path, encoding="utf-8"):
        m = re.match(pattern, raw.split("#", 1)[0].strip())
        if m:
            return m.group(1)
    return None


def parse_features(path):
    text = open(path, encoding="utf-8").read()
    # 特征值可能是多行数组：按 `key = [` 一直收集到 `]` 闭合。
    lines = text.splitlines()
    in_section = False
    features = {}
    i = 0
    while i < len(lines):
        raw = lines[i].split("#", 1)[0].strip()
        i += 1
        if not raw:
            continue
        if raw.startswith("[") and raw.endswith("]"):
            in_section = raw.strip("[]").strip() == "features"
            continue
        if not in_section:
            continue
        m = re.match(r"([A-Za-z0-9_-]+)\s*=\s*(.*)$", raw)
        if not m:
            continue
        key, value = m.group(1), m.group(2)
        while value.count("[") > value.count("]"):
            if i >= len(lines):
                break
            value += " " + lines[i].split("#", 1)[0].strip()
            i += 1
        features[key] = re.findall(r'"([^"]+)"', value)
    return features


def semver_tuple(version):
    parts = version.split(".")
    if len(parts) == 2:
        parts.append("0")
    if len(parts) < 3:
        raise SystemExit(f"无法解析版本号：{version}")
    nums = []
    for part in parts[:3]:
        m = re.match(r"(\d+)", part)
        if not m:
            raise SystemExit(f"无法解析版本号：{version}")
        nums.append(int(m.group(1)))
    return tuple(nums)


def breaking_bump_ok(old, new):
    old_major, old_minor, _ = semver_tuple(old)
    new_major, new_minor, _ = semver_tuple(new)
    if old_major == 0:
        return (new_major, new_minor) > (0, old_minor)
    return new_major > old_major


baseline, old_root, old_facade, cur_root, cur_facade = sys.argv[1:]
old_version, old_msrv = parse_workspace(old_root)
cur_version, cur_msrv = parse_workspace(cur_root)
old_features = parse_features(old_facade)
cur_features = parse_features(cur_facade)

msrv_sources = {
    "Cargo.toml rust-version": cur_msrv,
    "clippy.toml msrv": parse_msrv_file("clippy.toml", r'msrv\s*=\s*"([^"]+)"'),
    ".github/workflows/test.yml MSRV": parse_msrv_file(
        ".github/workflows/test.yml", r'MSRV:\s*"([^"]+)"'
    ),
}
msrv_missing = [name for name, value in msrv_sources.items() if value is None]
msrv_mismatch = [
    f"{name}={value}" for name, value in msrv_sources.items() if value is not None and value != cur_msrv
]
if msrv_missing or msrv_mismatch:
    details = msrv_mismatch or [f"缺少 {', '.join(msrv_missing)}"]
    print(
        f"API 契约检查失败：MSRV 声明不一致（Cargo.toml={cur_msrv}；{'; '.join(details)}）；"
        f"三处必须同值，见 docs/development-workflow.md。",
        file=sys.stderr,
    )
    sys.exit(1)

breaking = []

removed = sorted(set(old_features) - set(cur_features))
for name in removed:
    breaking.append(f"删除或重命名 feature `{name}`")

added = sorted(set(cur_features) - set(old_features))
if added:
    print(f"新增 feature（兼容）：{', '.join(added)}")

for name in sorted(set(old_features) & set(cur_features)):
    old_cascade = set(old_features[name])
    new_cascade = set(cur_features[name])
    removed_cascade = sorted(old_cascade - new_cascade)
    added_cascade = sorted(new_cascade - old_cascade)
    if removed_cascade:
        print(f"feature `{name}` 级联收紧（兼容）：移除 {', '.join(removed_cascade)}")
    if not added_cascade:
        continue
    fix = KNOWN_CASCADE_FIXES.get(name)
    if fix is not None and old_cascade == fix[0] and new_cascade == fix[1]:
        print(f"feature `{name}` 级联扩张（已登记兼容修复）：新增 {', '.join(added_cascade)}")
        continue
    breaking.append(f"扩大 feature `{name}` 的级联：新增 {', '.join(added_cascade)}")

old_default = sorted(set(old_features.get("default", [])))
new_default = sorted(set(cur_features.get("default", [])))
if old_default != new_default:
    breaking.append(
        f"`default` feature 发生变化：基线 {old_default or '[]'} → 当前 {new_default or '[]'}"
    )

old_msrv_t = semver_tuple(old_msrv)
cur_msrv_t = semver_tuple(cur_msrv)
if cur_msrv_t > old_msrv_t:
    breaking.append(f"MSRV 抬高：{old_msrv} → {cur_msrv}")
elif cur_msrv_t < old_msrv_t:
    print(f"MSRV 降低（兼容）：{old_msrv} → {cur_msrv}")

if old_version is None or cur_version is None:
    print(f"API 契约检查失败：无法解析工作区版本（基线 {old_version}，当前 {cur_version}）", file=sys.stderr)
    sys.exit(1)

if semver_tuple(cur_version) < semver_tuple(old_version):
    print(
        f"API 契约检查失败：当前版本 {cur_version} 低于基线 {old_version}；"
        f"请推进版本或确认基线（规则见 docs/embedding.md 的「API 兼容与版本策略」）。",
        file=sys.stderr,
    )
    sys.exit(1)

if breaking:
    print(f"检测到破坏性契约变更（基线 {baseline}，版本 {old_version}）：", file=sys.stderr)
    for item in breaking:
        print(f"  - {item}", file=sys.stderr)
    if breaking_bump_ok(old_version, cur_version):
        print(f"版本已从 {old_version} 推进到 {cur_version}，允许发布。")
        sys.exit(0)
    print(
        f"API 契约检查失败：请保留兼容或按其语义化边界推进版本"
        f"（0.x 升 minor / >=1.0 升 major），当前仍为 {cur_version}。\n"
        f"规则见 docs/embedding.md 的「API 兼容与版本策略」。",
        file=sys.stderr,
    )
    sys.exit(1)

print(
    f"API 契约检查通过：feature {len(cur_features)} 项，MSRV {cur_msrv}，对比基线 {baseline}（{old_version}）。"
)
PY
