#!/usr/bin/env bash
# Finalize a Draft GitHub Release once all four target tarballs + .sha256 files
# are present: generates SHA256SUMS.txt, renders explainshell-cli.rb, uploads
# both, publishes the release atomically, and pushes to the Homebrew tap repo
# when HOMEBREW_TAP_TOKEN is configured.
#
# Usage:
#   scripts/finalize-release.sh <version-tag> [--if-complete] [--force]

set -euo pipefail

if [[ $# -lt 1 ]]; then
    echo "Usage: $0 <version-tag> [--if-complete] [--force]" >&2
    exit 1
fi

RAW_TAG="$1"
shift

IF_COMPLETE=0
FORCE=0
while [[ $# -gt 0 ]]; do
    case "$1" in
        --if-complete)
            IF_COMPLETE=1
            shift
            ;;
        --force)
            FORCE=1
            shift
            ;;
        *)
            echo "error: unknown flag '$1' (expected --if-complete or --force)" >&2
            exit 1
            ;;
    esac
done

TAG="v${RAW_TAG#v}"
VERSION="${TAG#v}"
TAP_REPO="${HOMEBREW_TAP_REPO:-NatumeMituan/homebrew-tap}"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

TARGETS=(
    "x86_64-unknown-linux-musl"
    "aarch64-unknown-linux-musl"
    "aarch64-apple-darwin"
    "x86_64-apple-darwin"
)

command -v gh >/dev/null 2>&1 || { echo "error: gh CLI is required" >&2; exit 1; }
command -v jq >/dev/null 2>&1 || { echo "error: jq is required" >&2; exit 1; }

RELEASE_JSON="$(gh release view "$TAG" --json isDraft,assets)"
IS_DRAFT="$(printf '%s' "$RELEASE_JSON" | jq -r '.isDraft')"
ASSETS_LIST="$(printf '%s' "$RELEASE_JSON" | jq -r '.assets[].name')"

if [[ "$IS_DRAFT" != "true" && "$FORCE" -ne 1 ]]; then
    echo "error: release ${TAG} is already published; cut a new patch version instead or pass --force to overwrite." >&2
    exit 1
fi

MISSING=()
for target in "${TARGETS[@]}"; do
    tarball="explain-${TAG}-${target}.tar.gz"
    sha_file="${tarball}.sha256"
    if ! printf '%s\n' "$ASSETS_LIST" | grep -Fxq "$tarball"; then
        MISSING+=("$tarball")
    fi
    if ! printf '%s\n' "$ASSETS_LIST" | grep -Fxq "$sha_file"; then
        MISSING+=("$sha_file")
    fi
done

if [[ ${#MISSING[@]} -gt 0 ]]; then
    echo "Release ${TAG} is still waiting for ${#MISSING[@]} asset(s):"
    printf '  - %s\n' "${MISSING[@]}"
    if [[ "$IF_COMPLETE" -eq 1 ]]; then
        echo "Keeping release in current state (--if-complete)."
        exit 0
    fi
    exit 1
fi

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

SHA_LINUX_X64=""
SHA_LINUX_ARM64=""
SHA_DARWIN_ARM64=""
SHA_DARWIN_X64=""
SUMS_LINES=()

for target in "${TARGETS[@]}"; do
    tarball="explain-${TAG}-${target}.tar.gz"
    sha_file="${tarball}.sha256"
    gh release download "$TAG" --pattern "$sha_file" --dir "$TMP_DIR" --clobber
    digest="$(awk '{ print $1 }' "${TMP_DIR}/${sha_file}" | head -n 1 | tr '[:upper:]' '[:lower:]')"
    if [[ ! "$digest" =~ ^[0-9a-f]{64}$ ]]; then
        echo "error: invalid SHA-256 in ${sha_file}: '${digest}'" >&2
        exit 1
    fi
    case "$target" in
        x86_64-unknown-linux-musl) SHA_LINUX_X64="$digest" ;;
        aarch64-unknown-linux-musl) SHA_LINUX_ARM64="$digest" ;;
        aarch64-apple-darwin) SHA_DARWIN_ARM64="$digest" ;;
        x86_64-apple-darwin) SHA_DARWIN_X64="$digest" ;;
    esac
    SUMS_LINES+=("${digest}  ${tarball}")
done

SUMS_FILE="${TMP_DIR}/SHA256SUMS.txt"
printf '%s\n' "${SUMS_LINES[@]}" | LC_ALL=C sort -k2 > "$SUMS_FILE"

FORMULA_FILE="${TMP_DIR}/explainshell-cli.rb"
"${SCRIPT_DIR}/render-homebrew-formula.sh" \
    "$TAG" \
    "$SHA_DARWIN_ARM64" \
    "$SHA_DARWIN_X64" \
    "$SHA_LINUX_ARM64" \
    "$SHA_LINUX_X64" \
    "$FORMULA_FILE"

gh release upload "$TAG" "$SUMS_FILE" "$FORMULA_FILE" --clobber
echo "Uploaded SHA256SUMS.txt and explainshell-cli.rb to ${TAG}"

if [[ "$IS_DRAFT" == "true" ]]; then
    gh release edit "$TAG" --draft=false
    echo "Published release ${TAG} (draft -> published)"
else
    echo "Release ${TAG} is already published."
fi

if [[ -n "${HOMEBREW_TAP_DEPLOY_KEY:-}" || -n "${HOMEBREW_TAP_TOKEN:-}" ]]; then
    TAP_DIR="${TMP_DIR}/homebrew-tap"
    if [[ -n "${HOMEBREW_TAP_DEPLOY_KEY:-}" ]]; then
        KEY_FILE="${TMP_DIR}/homebrew_tap_deploy_key"
        KNOWN_HOSTS="${TMP_DIR}/known_hosts"
        printf '%s\n' "$HOMEBREW_TAP_DEPLOY_KEY" > "$KEY_FILE"
        chmod 600 "$KEY_FILE"
        ssh-keyscan -t ed25519,rsa github.com > "$KNOWN_HOSTS" 2>/dev/null
        export GIT_SSH_COMMAND="ssh -i ${KEY_FILE} -o IdentitiesOnly=yes -o UserKnownHostsFile=${KNOWN_HOSTS} -o StrictHostKeyChecking=yes"
        git clone "git@github.com:${TAP_REPO}.git" "$TAP_DIR"
    else
        git clone "https://x-access-token:${HOMEBREW_TAP_TOKEN}@github.com/${TAP_REPO}.git" "$TAP_DIR"
    fi

    mkdir -p "${TAP_DIR}/Formula" "${TAP_DIR}/Aliases"
    cp "$FORMULA_FILE" "${TAP_DIR}/Formula/explainshell-cli.rb"
    ln -sfn "../Formula/explainshell-cli.rb" "${TAP_DIR}/Aliases/explain"

    git -C "$TAP_DIR" config user.name "github-actions[bot]"
    git -C "$TAP_DIR" config user.email "41898282+github-actions[bot]@users.noreply.github.com"

    git -C "$TAP_DIR" add Formula/explainshell-cli.rb Aliases/explain
    if git -C "$TAP_DIR" diff --cached --quiet; then
        echo "Homebrew tap ${TAP_REPO} is already up to date for ${VERSION}."
    else
        git -C "$TAP_DIR" commit -m "chore: update explainshell-cli to ${VERSION}"
        git -C "$TAP_DIR" push origin HEAD
        echo "Updated Homebrew tap ${TAP_REPO} to ${VERSION}."
    fi
else
    echo "Neither HOMEBREW_TAP_DEPLOY_KEY nor HOMEBREW_TAP_TOKEN is set; attached explainshell-cli.rb to ${TAG} and skipped tap auto-push."
fi
