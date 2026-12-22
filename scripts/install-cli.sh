#!/usr/bin/env sh
# Safe, fail-closed installer for Speconaut Customer CLI (`speconaut`).
# Installs from a local checkout release build, or from an HTTPS release URL / local tarball
# with mandatory SHA-256 verification and safe single-binary extraction.
set -eu

INSTALL_DIR="${SPECONAUT_INSTALL_DIR:-$HOME/.local/bin}"
BIN_NAME="speconaut"
SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
REPO_ROOT=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)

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

if [ -n "${SPECONAUT_RELEASE_URL:-}" ]; then
  case "$SPECONAUT_RELEASE_URL" in
    https://*) ;;
    http://*)
      if [ "${SPECONAUT_ALLOW_INSECURE_HTTP:-0}" != "1" ]; then
        echo "Error: Refusing non-HTTPS SPECONAUT_RELEASE_URL ($SPECONAUT_RELEASE_URL)." >&2
        exit 1
      fi
      ;;
    *)
      echo "Error: SPECONAUT_RELEASE_URL must start with https://." >&2
      exit 1
      ;;
  esac
  if ! command -v curl >/dev/null 2>&1; then
    echo "Error: curl is required when using SPECONAUT_RELEASE_URL." >&2
    exit 1
  fi
  TMP_DL=$(mktemp -d)
  trap 'rm -rf "$TMP_DL"' EXIT INT TERM
  ARCHIVE_BASE=$(basename "${SPECONAUT_RELEASE_URL%%\?*}")
  TARBALL="$TMP_DL/$ARCHIVE_BASE"
  curl -fsSL --proto '=https' --tlsv1.2 "$SPECONAUT_RELEASE_URL" -o "$TARBALL" || {
    if [ "${SPECONAUT_ALLOW_INSECURE_HTTP:-0}" = "1" ]; then
      curl -fsSL "$SPECONAUT_RELEASE_URL" -o "$TARBALL"
    else
      exit 1
    fi
  }
  EXPECTED="${SPECONAUT_RELEASE_SHA256:-}"
  if [ -z "$EXPECTED" ]; then
    SUMS_URL="${SPECONAUT_RELEASE_SHA256_URL:-$(dirname "$SPECONAUT_RELEASE_URL")/SHA256SUMS.txt}"
    SUMS_FILE="$TMP_DL/SHA256SUMS.txt"
    curl -fsSL --proto '=https' --tlsv1.2 "$SUMS_URL" -o "$SUMS_FILE" || {
      echo "Error: Missing SPECONAUT_RELEASE_SHA256 and unable to fetch $SUMS_URL (fail-closed)." >&2
      exit 1
    }
    EXPECTED=$(awk -v f="$ARCHIVE_BASE" '$2 == f || $2 == "*"f { print $1; exit }' "$SUMS_FILE")
  fi
  verify_checksum "$TARBALL" "$EXPECTED"
  safe_extract_bin "$TARBALL" "$TMP_DL"
elif [ -n "${SPECONAUT_RELEASE_TARBALL:-}" ]; then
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
else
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
fi

echo "Installed $BIN_NAME -> $INSTALL_DIR/$BIN_NAME"
case ":$PATH:" in
  *":$INSTALL_DIR:"*) ;;
  *) echo "Add to PATH: export PATH=\"$INSTALL_DIR:\$PATH\"" ;;
esac
"$INSTALL_DIR/$BIN_NAME" --version
