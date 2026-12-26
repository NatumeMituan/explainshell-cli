#!/usr/bin/env bash
# Package a built `explain` binary, man page, pre-generated shell completions,
# README.md, and LICENSE into a release tarball + companion .sha256 file.
#
# Usage:
#   scripts/package-release.sh <version-tag> <target> <binary-path> <out-dir> [completion-bin]

set -euo pipefail

if [[ $# -lt 4 || $# -gt 5 ]]; then
    echo "Usage: $0 <version-tag> <target> <binary-path> <out-dir> [completion-bin]" >&2
    exit 1
fi

RAW_TAG="$1"
TARGET="$2"
BIN_PATH="$3"
OUT_DIR="$4"
COMPLETION_BIN="${5:-$BIN_PATH}"

if [[ "$RAW_TAG" == v* ]]; then
    TAG="$RAW_TAG"
else
    TAG="v${RAW_TAG}"
fi

[[ -f "$BIN_PATH" ]] || { echo "error: binary not found: $BIN_PATH" >&2; exit 1; }
[[ -x "$COMPLETION_BIN" ]] || { echo "error: completion binary not executable: $COMPLETION_BIN" >&2; exit 1; }

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

PKG_NAME="explain-${TAG}-${TARGET}"
ARCHIVE_NAME="${PKG_NAME}.tar.gz"

mkdir -p "$OUT_DIR"
OUT_DIR_ABS="$(cd "$OUT_DIR" && pwd)"

STAGE_PARENT="$(mktemp -d)"
trap 'rm -rf "$STAGE_PARENT"' EXIT

STAGE_DIR="${STAGE_PARENT}/${PKG_NAME}"
mkdir -p "${STAGE_DIR}/man" "${STAGE_DIR}/completions"

cp "$BIN_PATH" "${STAGE_DIR}/explain"
chmod 0755 "${STAGE_DIR}/explain"

"$COMPLETION_BIN" manpage > "${STAGE_DIR}/man/explain.1"
cp "${REPO_ROOT}/README.md" "${STAGE_DIR}/README.md"
cp "${REPO_ROOT}/LICENSE" "${STAGE_DIR}/LICENSE"

"$COMPLETION_BIN" completions bash > "${STAGE_DIR}/completions/explain.bash"
"$COMPLETION_BIN" completions zsh > "${STAGE_DIR}/completions/_explain"
"$COMPLETION_BIN" completions fish > "${STAGE_DIR}/completions/explain.fish"
"$COMPLETION_BIN" completions elvish > "${STAGE_DIR}/completions/explain.elv"
"$COMPLETION_BIN" completions powershell > "${STAGE_DIR}/completions/_explain.ps1"

ARCHIVE_PATH="${OUT_DIR_ABS}/${ARCHIVE_NAME}"
tar -C "$STAGE_PARENT" -czf "$ARCHIVE_PATH" "$PKG_NAME"

if command -v sha256sum >/dev/null 2>&1; then
    HASH="$(sha256sum "$ARCHIVE_PATH" | awk '{ print $1 }')"
elif command -v shasum >/dev/null 2>&1; then
    HASH="$(shasum -a 256 "$ARCHIVE_PATH" | awk '{ print $1 }')"
else
    echo "error: sha256sum or shasum is required" >&2
    exit 1
fi

printf '%s  %s\n' "$HASH" "$ARCHIVE_NAME" > "${ARCHIVE_PATH}.sha256"
echo "Packaged ${ARCHIVE_PATH}"
echo "Checksum ${ARCHIVE_PATH}.sha256 (${HASH})"
