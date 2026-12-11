#!/bin/sh
# Install mcsup from GitHub Releases on Linux or macOS.
#
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/xjuunn/mcsup/master/install.sh | sh
#   sh install.sh --version 0.1.1 --dir "$HOME/.local/bin"
#
# Environment:
#   MCSUP_VERSION      Version to install (for example 0.1.1). Defaults to the latest release.
#   MCSUP_INSTALL_DIR  Install directory. Defaults to /usr/local/bin when writable, else ~/.local/bin.
#   MCSUP_REPO         GitHub repository. Defaults to xjuunn/mcsup.

set -eu

REPO="${MCSUP_REPO:-xjuunn/mcsup}"
BIN="mcsup"

err() {
	printf '%s: %s\n' "$BIN" "$*" >&2
	exit 1
}

usage() {
	cat <<'EOF'
Install mcsup from GitHub Releases.

Usage:
  install.sh [--version <version>] [--dir <directory>]

Options:
  --version <version>  Install a specific version (for example 0.1.1).
  --dir <directory>    Install into this directory.
  -h, --help           Show this help.

Environment:
  MCSUP_VERSION        Same as --version.
  MCSUP_INSTALL_DIR    Same as --dir.
  MCSUP_REPO           GitHub repository, defaults to xjuunn/mcsup.
EOF
}

version="${MCSUP_VERSION:-}"
install_dir="${MCSUP_INSTALL_DIR:-}"

while [ "$#" -gt 0 ]; do
	case "$1" in
		--version)
			[ "$#" -ge 2 ] || err "--version requires a value"
			version=$2
			shift 2
			;;
		--version=*)
			version=${1#*=}
			shift
			;;
		--dir)
			[ "$#" -ge 2 ] || err "--dir requires a value"
			install_dir=$2
			shift 2
			;;
		--dir=*)
			install_dir=${1#*=}
			shift
			;;
		-h | --help)
			usage
			exit 0
			;;
		*)
			err "unknown argument: $1"
			;;
	esac
done

command -v uname >/dev/null 2>&1 || err "uname is required"

if command -v curl >/dev/null 2>&1; then
	fetch() { curl -fL --progress-bar --retry 3 --connect-timeout 15 "$1" -o "$2"; }
	fetch_quiet() { curl -fsSL --retry 3 --connect-timeout 15 "$1" -o "$2"; }
	fetch_stdout() { curl -fsSL --retry 3 --connect-timeout 15 "$1"; }
elif command -v wget >/dev/null 2>&1; then
	fetch() { wget -q --tries=3 --timeout=15 -O "$2" "$1"; }
	fetch_quiet() { wget -q --tries=3 --timeout=15 -O "$2" "$1"; }
	fetch_stdout() { wget -q --tries=3 --timeout=15 -O- "$1"; }
else
	err "curl or wget is required"
fi

os_raw=$(uname -s)
case "$os_raw" in
	Linux) os=linux ;;
	Darwin) os=macos ;;
	*) err "unsupported operating system: $os_raw" ;;
esac

arch_raw=$(uname -m)
case "$arch_raw" in
	x86_64 | amd64) arch=amd64 ;;
	arm64 | aarch64) arch=arm64 ;;
	*) err "unsupported architecture: $arch_raw" ;;
esac

if [ -z "$version" ]; then
	printf 'Resolving latest %s release...\n' "$BIN" >&2
	json=$(fetch_stdout "https://api.github.com/repos/$REPO/releases/latest") ||
		err "failed to query the latest release"
	version=$(printf '%s\n' "$json" |
		sed -n 's/.*"tag_name":[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)
	[ -n "$version" ] || err "could not determine the latest version"
fi

version=${version#v}
version=${version#V}
[ -n "$version" ] || err "invalid version"
case "$version" in
	*[!0-9A-Za-z.+-]*) err "invalid version: $version" ;;
esac

asset="${BIN}_${version}_${os}_${arch}"
base="https://github.com/$REPO/releases/download/v${version}"
url="$base/$asset"
sums_url="$base/SHA256SUMS"

tmp=$(mktemp -d 2>/dev/null || mktemp -d -t mcsup) || err "failed to create a temporary directory"
trap 'rm -rf "$tmp"' EXIT INT TERM

printf 'Downloading %s %s (%s/%s)...\n' "$BIN" "$version" "$os" "$arch" >&2
fetch "$url" "$tmp/$asset" || err "failed to download $url"
fetch_quiet "$sums_url" "$tmp/SHA256SUMS" || err "failed to download $sums_url"

expected=$(awk -v name="$asset" '$2 == name || $2 == "*" name { print $1; exit }' "$tmp/SHA256SUMS")
[ -n "$expected" ] || err "no checksum found for $asset"

if command -v sha256sum >/dev/null 2>&1; then
	actual=$(sha256sum "$tmp/$asset" | awk '{print $1}')
elif command -v shasum >/dev/null 2>&1; then
	actual=$(shasum -a 256 "$tmp/$asset" | awk '{print $1}')
else
	err "sha256sum or shasum is required to verify the download"
fi

[ "$actual" = "$expected" ] || err "checksum mismatch for $asset"

if [ -z "$install_dir" ]; then
	if [ "$(id -u)" = 0 ] || [ -w /usr/local/bin ]; then
		install_dir=/usr/local/bin
	else
		[ -n "${HOME:-}" ] || err "HOME is not set; pass --dir"
		install_dir="$HOME/.local/bin"
	fi
fi

mkdir -p "$install_dir" || err "failed to create $install_dir"
dest="$install_dir/$BIN"
cp "$tmp/$asset" "$dest" || err "failed to install to $dest"
chmod 755 "$dest" || err "failed to make $dest executable"

printf 'Installed %s %s to %s\n' "$BIN" "$version" "$dest" >&2
case ":$PATH:" in
	*":$install_dir:"*) ;;
	*) printf 'Add %s to your PATH to run %s.\n' "$install_dir" "$BIN" >&2 ;;
esac
