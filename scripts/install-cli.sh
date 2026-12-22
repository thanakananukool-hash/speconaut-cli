#!/usr/bin/env sh
# Safe, fail-closed 1-line installer for Speconaut Customer CLI (`speconaut`).
# Usage:
#   curl -fsSL https://www.speconaut.com/install.sh | sh
#   SPECONAUT_VERSION=v0.2.0 curl -fsSL https://www.speconaut.com/install.sh | sh
#   SPECONAUT_RELEASE_URL=https://... SPECONAUT_RELEASE_SHA256=<hex> sh install-cli.sh
#   SPECONAUT_LOCAL_BUILD=1 sh scripts/install-cli.sh
set -eu

INSTALL_DIR="${SPECONAUT_INSTALL_DIR:-$HOME/.local/bin}"
BIN_NAME="speconaut"
REPO="${SPECONAUT_REPO:-thanakananukool-hash/speconaut-cli}"

mkdir -p "$INSTALL_DIR"

compute_sha256() {
  if command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | awk '{print tolower($1)}'
  elif command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print tolower($1)}'
  else
    echo "Error: shasum or sha256sum required to verify release checksum." >&2
    exit 1
  fi
}

is_valid_sha256() {
  printf '%s' "$1" | grep -Eq '^[0-9a-fA-F]{64}$'
}

verify_checksum() {
  _file="$1"
  _expected=$(printf '%s' "$2" | tr '[:upper:]' '[:lower:]')
  if ! is_valid_sha256 "$_expected"; then
    echo "Error: Invalid or missing 64-hex SHA-256 checksum." >&2
    exit 1
  fi
  _actual=$(compute_sha256 "$_file")
  if [ "$_actual" != "$_expected" ]; then
    echo "Checksum mismatch! Expected $_expected, got $_actual" >&2
    exit 1
  fi
}

safe_extract_bin() {
  _tarball="$1"
  _dest_dir="$2"
  _entries=$(tar -tzf "$_tarball")
  if printf '%s\n' "$_entries" | grep -Eq '(^/|\.\.)'; then
    echo "Error: Refusing to extract archive with unsafe path entries." >&2
    exit 1
  fi
  if ! printf '%s\n' "$_entries" | grep -Eq "^(\./)?${BIN_NAME}$"; then
    echo "Error: Archive does not contain '${BIN_NAME}' binary at root." >&2
    exit 1
  fi
  tar -xzf "$_tarball" -C "$_dest_dir" "$BIN_NAME"
  install -m 0755 "$_dest_dir/$BIN_NAME" "$INSTALL_DIR/$BIN_NAME"
}

detect_platform() {
  _os_raw=$(uname -s)
  _arch_raw=$(uname -m)
  case "$_os_raw" in
    Darwin) DETECTED_OS="darwin" ;;
    Linux) DETECTED_OS="linux" ;;
    *)
      echo "Error: Unsupported OS '$_os_raw'. Windows users: irm https://www.speconaut.com/install.ps1 | iex" >&2
      echo "Or install from source: cargo install --git https://github.com/${REPO}" >&2
      exit 1
      ;;
  esac
  case "$_arch_raw" in
    arm64|aarch64) DETECTED_ARCH="arm64" ;;
    x86_64|amd64) DETECTED_ARCH="x86_64" ;;
    *)
      echo "Error: Unsupported architecture '$_arch_raw'. Install from source: cargo install --git https://github.com/${REPO}" >&2
      exit 1
      ;;
  esac
}

resolve_latest_tag() {
  if [ -n "${SPECONAUT_VERSION:-}" ]; then
    _v="${SPECONAUT_VERSION#v}"
    _tag="v${_v}"
  else
    _latest_url="https://github.com/${REPO}/releases/latest"
    _final=$(curl -fsSLI -o /dev/null -w '%{url_effective}' --proto '=https' --tlsv1.2 "$_latest_url" 2>/dev/null || true)
    _tag="${_final##*/}"
    if ! printf '%s' "$_tag" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+'; then
      _api_json=$(curl -fsSL --proto '=https' --tlsv1.2 -H 'Accept: application/vnd.github+json' "https://api.github.com/repos/${REPO}/releases/latest" 2>/dev/null || true)
      _tag=$(printf '%s' "$_api_json" | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)
    fi
  fi
  if ! printf '%s' "$_tag" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+([.-][0-9A-Za-z.]+)?$'; then
    echo "Error: Could not resolve a valid release tag (got '${_tag:-empty}'). Set SPECONAUT_VERSION=v0.2.0 or check https://github.com/${REPO}/releases." >&2
    exit 1
  fi
  RESOLVED_TAG="$_tag"
}

download_and_install_url() {
  _url="$1"
  case "$_url" in
    https://*) ;;
    http://*)
      if [ "${SPECONAUT_ALLOW_INSECURE_HTTP:-0}" != "1" ]; then
        echo "Error: Refusing non-HTTPS release URL ($_url)." >&2
        exit 1
      fi
      ;;
    *)
      echo "Error: Release URL must start with https://." >&2
      exit 1
      ;;
  esac
  if ! command -v curl >/dev/null 2>&1; then
    echo "Error: curl is required to download Speconaut CLI." >&2
    exit 1
  fi
  TMP_DL=$(mktemp -d)
  trap 'rm -rf "$TMP_DL"' EXIT INT TERM
  ARCHIVE_BASE=$(basename "${_url%%\?*}")
  TARBALL="$TMP_DL/$ARCHIVE_BASE"
  if [ "${SPECONAUT_ALLOW_INSECURE_HTTP:-0}" = "1" ]; then
    curl -fsSL "$_url" -o "$TARBALL"
  else
    curl -fsSL --proto '=https' --tlsv1.2 "$_url" -o "$TARBALL"
  fi
  EXPECTED="${SPECONAUT_RELEASE_SHA256:-}"
  if [ -z "$EXPECTED" ]; then
    SUMS_URL="${SPECONAUT_RELEASE_SHA256_URL:-$(dirname "$_url")/SHA256SUMS.txt}"
    SUMS_FILE="$TMP_DL/SHA256SUMS.txt"
    if [ "${SPECONAUT_ALLOW_INSECURE_HTTP:-0}" = "1" ]; then
      curl -fsSL "$SUMS_URL" -o "$SUMS_FILE"
    else
      curl -fsSL --proto '=https' --tlsv1.2 "$SUMS_URL" -o "$SUMS_FILE" || {
        echo "Error: Missing SPECONAUT_RELEASE_SHA256 and unable to fetch $SUMS_URL (fail-closed)." >&2
        exit 1
      }
    fi
    EXPECTED=$(awk -v f="$ARCHIVE_BASE" '$2 == f || $2 == "*"f { print $1; exit }' "$SUMS_FILE")
  fi
  verify_checksum "$TARBALL" "$EXPECTED"
  safe_extract_bin "$TARBALL" "$TMP_DL"
}

if [ -n "${SPECONAUT_RELEASE_TARBALL:-}" ]; then
  TARBALL="$SPECONAUT_RELEASE_TARBALL"
  if [ ! -f "$TARBALL" ]; then
    echo "Error: Release tarball not found at $TARBALL." >&2
    exit 1
  fi
  if [ -z "${SPECONAUT_RELEASE_SHA256:-}" ]; then
    if [ "${SPECONAUT_SKIP_CHECKSUM:-0}" != "1" ]; then
      echo "Error: SPECONAUT_RELEASE_SHA256 is required for tarball installation (fail-closed)." >&2
      exit 1
    fi
  else
    verify_checksum "$TARBALL" "$SPECONAUT_RELEASE_SHA256"
  fi
  TMP_DIR=$(mktemp -d)
  trap 'rm -rf "$TMP_DIR"' EXIT INT TERM
  safe_extract_bin "$TARBALL" "$TMP_DIR"
elif [ "${SPECONAUT_LOCAL_BUILD:-0}" = "1" ]; then
  case "${0:-}" in
    /*|./*|../*|*/*)
      SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
      REPO_ROOT=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)
      ;;
    *)
      REPO_ROOT=$(pwd)
      ;;
  esac
  LOCAL_BIN="$REPO_ROOT/cli/target/release/$BIN_NAME"
  if [ ! -x "$LOCAL_BIN" ]; then
    if ! command -v cargo >/dev/null 2>&1; then
      echo "Error: Cargo not found and no prebuilt binary at $LOCAL_BIN." >&2
      exit 1
    fi
    echo "Building speconaut release binary..."
    cargo build --release --manifest-path "$REPO_ROOT/cli/Cargo.toml"
  fi
  install -m 0755 "$LOCAL_BIN" "$INSTALL_DIR/$BIN_NAME"
elif [ -n "${SPECONAUT_RELEASE_URL:-}" ]; then
  download_and_install_url "$SPECONAUT_RELEASE_URL"
else
  if ! command -v curl >/dev/null 2>&1; then
    echo "Error: curl is required for 1-line installation." >&2
    exit 1
  fi
  detect_platform
  resolve_latest_tag
  RESOLVED_VER="${RESOLVED_TAG#v}"
  ARCHIVE_URL="https://github.com/${REPO}/releases/download/${RESOLVED_TAG}/speconaut-${RESOLVED_VER}-${DETECTED_OS}-${DETECTED_ARCH}.tar.gz"
  echo "Installing Speconaut CLI ${RESOLVED_TAG} (${DETECTED_OS}-${DETECTED_ARCH})..."
  download_and_install_url "$ARCHIVE_URL"
fi

echo "Installed $BIN_NAME -> $INSTALL_DIR/$BIN_NAME"
case ":$PATH:" in
  *":$INSTALL_DIR:"*) ;;
  *) echo "Add to PATH: export PATH=\"$INSTALL_DIR:\$PATH\"" ;;
esac
if [ "$(uname -s)" = "Darwin" ]; then
  echo "Note (macOS preview): Preview binaries are currently unsigned. Prefer \`brew install\` or \`cargo install --git https://github.com/${REPO}\` if Gatekeeper warns."
fi
"$INSTALL_DIR/$BIN_NAME" --version
echo "Docs: https://www.speconaut.com/cli/"
