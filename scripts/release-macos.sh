#!/usr/bin/env bash
# Local macOS release fallback: cross-builds both aarch64-apple-darwin and
# x86_64-apple-darwin tarballs on your Mac, uploads them to the GitHub Release
# draft for <version-tag>, and triggers release-finalize.yml (or finalizes locally).
#
# Usage:
#   scripts/release-macos.sh <version-tag> [--no-publish] [--local-finalize] [--force]

set -euo pipefail

if [[ $# -lt 1 ]]; then
    echo "Usage: $0 <version-tag> [--no-publish] [--local-finalize] [--force]" >&2
    exit 1
fi

RAW_TAG="$1"
shift

NO_PUBLISH=0
LOCAL_FINALIZE=0
FORCE=0
while [[ $# -gt 0 ]]; do
    case "$1" in
        --no-publish)
            NO_PUBLISH=1
            shift
            ;;
        --local-finalize)
            LOCAL_FINALIZE=1
            shift
            ;;
        --force)
            FORCE=1
            shift
            ;;
        *)
            echo "error: unknown flag '$1'" >&2
            exit 1
            ;;
    esac
done

TAG="v${RAW_TAG#v}"
VERSION="${TAG#v}"

[[ "$(uname -s)" == "Darwin" ]] || { echo "error: this script must run on macOS" >&2; exit 1; }
for cmd in cargo rustup gh; do
    command -v "$cmd" >/dev/null 2>&1 || { echo "error: required command not found: $cmd" >&2; exit 1; }
done

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
cd "$REPO_ROOT"

CARGO_VERSION="$(awk -F'"' '/^version = / { print $2; exit }' Cargo.toml)"
if [[ "$CARGO_VERSION" != "$VERSION" ]]; then
    echo "error: Cargo.toml version (${CARGO_VERSION}) does not match tag version (${VERSION})" >&2
    exit 1
fi

if [[ "$FORCE" -ne 1 ]] && gh release view "$TAG" >/dev/null 2>&1; then
    IS_DRAFT="$(gh release view "$TAG" --json isDraft --jq '.isDraft')"
    if [[ "$IS_DRAFT" == "false" ]]; then
        echo "error: release ${TAG} is already published; cut a new patch version instead or pass --force to overwrite." >&2
        exit 1
    fi
fi

echo "Ensuring macOS Rust targets are installed..."
rustup target add aarch64-apple-darwin x86_64-apple-darwin

echo "Building aarch64-apple-darwin release binary..."
cargo build --release --locked --target aarch64-apple-darwin

echo "Building x86_64-apple-darwin release binary..."
cargo build --release --locked --target x86_64-apple-darwin

HOST_ARCH="$(uname -m)"
if [[ "$HOST_ARCH" == "arm64" ]]; then
    COMPLETION_BIN="target/aarch64-apple-darwin/release/explain"
else
    COMPLETION_BIN="target/x86_64-apple-darwin/release/explain"
fi

DIST_DIR="$(mktemp -d)"
trap 'rm -rf "$DIST_DIR"' EXIT

"${SCRIPT_DIR}/package-release.sh" "$TAG" "aarch64-apple-darwin" "target/aarch64-apple-darwin/release/explain" "$DIST_DIR" "$COMPLETION_BIN"
"${SCRIPT_DIR}/package-release.sh" "$TAG" "x86_64-apple-darwin" "target/x86_64-apple-darwin/release/explain" "$DIST_DIR" "$COMPLETION_BIN"

if ! gh release view "$TAG" >/dev/null 2>&1; then
    echo "Creating draft release ${TAG}..."
    gh release create "$TAG" --draft --title "$TAG" --generate-notes
fi

echo "Uploading macOS release assets to ${TAG}..."
gh release upload "$TAG" \
    "${DIST_DIR}/explain-${TAG}-aarch64-apple-darwin.tar.gz" \
    "${DIST_DIR}/explain-${TAG}-aarch64-apple-darwin.tar.gz.sha256" \
    "${DIST_DIR}/explain-${TAG}-x86_64-apple-darwin.tar.gz" \
    "${DIST_DIR}/explain-${TAG}-x86_64-apple-darwin.tar.gz.sha256" \
    --clobber

if [[ "$NO_PUBLISH" -eq 1 ]]; then
    echo "Uploaded macOS assets to ${TAG}. Skipping finalize (--no-publish)."
    exit 0
fi

if [[ "$LOCAL_FINALIZE" -eq 1 ]]; then
    if [[ "$FORCE" -eq 1 ]]; then
        "${SCRIPT_DIR}/finalize-release.sh" "$TAG" --if-complete --force
    else
        "${SCRIPT_DIR}/finalize-release.sh" "$TAG" --if-complete
    fi
else
    echo "Triggering release-finalize.yml for ${TAG}..."
    if [[ "$FORCE" -eq 1 ]]; then
        gh workflow run release-finalize.yml -f tag="$TAG" -f force=true
    else
        gh workflow run release-finalize.yml -f tag="$TAG"
    fi
    echo "Done! Monitor with: gh run list --workflow release-finalize.yml"
fi
