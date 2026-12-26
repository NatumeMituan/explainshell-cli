#!/bin/sh
# Universal installer for explainshell-cli (`explain`).
# Downloads a prebuilt GitHub Release tarball, verifies its SHA-256 checksum,
# installs `explain` into <prefix>/bin, and runs `explain setup` to install
# shell completions and the explain(1) man page.
#
# Never modifies shell RC files (~/.zshrc, ~/.bashrc, etc.).

set -eu

REPO="NatumeMituan/explainshell-cli"
DEFAULT_PREFIX="${HOME}/.local"
PREFIX="${EXPLAIN_INSTALL_PREFIX:-$DEFAULT_PREFIX}"
PREFIX_EXPLICIT=0
if [ -n "${EXPLAIN_INSTALL_PREFIX:-}" ]; then
    PREFIX_EXPLICIT=1
fi
VERSION="${EXPLAIN_VERSION:-}"
NO_SETUP=0
UNINSTALL=0

usage() {
    cat <<'EOF'
Usage: install.sh [OPTIONS]

Install or uninstall the prebuilt `explain` binary, shell completions, and
the explain(1) man page (zero build tools required).

Options:
  --version <TAG>   Release tag or version to install (e.g. v0.2.0 or 0.2.0).
                    Defaults to the latest GitHub Release.
                    Can also be set via EXPLAIN_VERSION.
  --prefix <DIR>    Install prefix (binary goes into <DIR>/bin/explain).
                    Defaults to ~/.local.
                    Can also be set via EXPLAIN_INSTALL_PREFIX.
  --no-setup        Skip running `explain setup` after installing the binary.
  --uninstall       Remove installed completions, man page, and the binary.
  -h, --help        Show this help message and exit.
EOF
}

say() {
    printf '%s\n' "$*"
}

err() {
    printf 'error: %s\n' "$*" >&2
    exit 1
}

while [ $# -gt 0 ]; do
    case "$1" in
        --version)
            [ $# -ge 2 ] || err "--version requires an argument"
            VERSION="$2"
            shift 2
            ;;
        --version=*)
            VERSION="${1#--version=}"
            shift
            ;;
        --prefix)
            [ $# -ge 2 ] || err "--prefix requires an argument"
            PREFIX="$2"
            PREFIX_EXPLICIT=1
            shift 2
            ;;
        --prefix=*)
            PREFIX="${1#--prefix=}"
            PREFIX_EXPLICIT=1
            shift
            ;;
        --no-setup)
            NO_SETUP=1
            shift
            ;;
        --uninstall)
            UNINSTALL=1
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            err "unknown option: $1 (try --help)"
            ;;
    esac
done

[ -n "$PREFIX" ] || err "install prefix cannot be empty"
BIN_DIR="${PREFIX%/}/bin"
BIN_PATH="${BIN_DIR}/explain"

if [ "$UNINSTALL" -eq 1 ]; then
    if [ -x "$BIN_PATH" ]; then
        if [ "$PREFIX_EXPLICIT" -eq 1 ] && [ "${PREFIX%/}" != "${DEFAULT_PREFIX%/}" ]; then
            "$BIN_PATH" setup --uninstall --prefix "$PREFIX"
        else
            "$BIN_PATH" setup --uninstall
        fi
    else
        say "Binary not found at ${BIN_PATH}; skipping `explain setup --uninstall`."
    fi
    if [ -f "$BIN_PATH" ] || [ -L "$BIN_PATH" ]; then
        rm -f "$BIN_PATH"
        say "Removed binary -> ${BIN_PATH}"
    else
        say "Not found (skipped): ${BIN_PATH}"
    fi
    exit 0
fi

detect_target() {
    os="$(uname -s)"
    arch="$(uname -m)"

    case "$os" in
        Linux)
            os_triple="unknown-linux-musl"
            ;;
        Darwin)
            os_triple="apple-darwin"
            ;;
        *)
            err "unsupported OS '${os}'. Install from source with: cargo install --git https://github.com/${REPO}"
            ;;
    esac

    case "$arch" in
        x86_64|amd64)
            arch_triple="x86_64"
            ;;
        aarch64|arm64)
            arch_triple="aarch64"
            ;;
        *)
            err "unsupported architecture '${arch}'. Install from source with: cargo install --git https://github.com/${REPO}"
            ;;
    esac

    printf '%s-%s\n' "$arch_triple" "$os_triple"
}

has_cmd() {
    command -v "$1" >/dev/null 2>&1
}

download() {
    url="$1"
    dest="$2"
    if has_cmd curl; then
        curl -fsSL "$url" -o "$dest"
    elif has_cmd wget; then
        wget -qO "$dest" "$url"
    else
        err "curl or wget is required to download release artifacts"
    fi
}

resolve_latest_tag() {
    latest_url="https://github.com/${REPO}/releases/latest"
    if has_cmd curl; then
        resolved="$(curl -fsSLI -o /dev/null -w '%{url_effective}' "$latest_url")" || \
            err "failed to resolve latest release from ${latest_url}"
    elif has_cmd wget; then
        # wget prints Location headers when --server-response is used with --max-redirect=0
        resolved="$(wget --max-redirect=0 --server-response -O /dev/null "$latest_url" 2>&1 | \
            awk 'tolower($1) == "location:" { print $2 }' | tail -n 1 | tr -d '\r')" || true
        [ -n "$resolved" ] || err "failed to resolve latest release from ${latest_url}"
    else
        err "curl or wget is required to resolve the latest release"
    fi

    tag="${resolved##*/}"
    case "$tag" in
        v*) printf '%s\n' "$tag" ;;
        *) err "no published GitHub Release found at ${latest_url} (got: ${resolved})" ;;
    esac
}

verify_sha256() {
    archive="$1"
    checksum_file="$2"
    expected="$(awk '{ print $1 }' "$checksum_file" | head -n 1)"
    [ -n "$expected" ] || err "empty checksum file: ${checksum_file}"

    if has_cmd sha256sum; then
        actual="$(sha256sum "$archive" | awk '{ print $1 }')"
    elif has_cmd shasum; then
        actual="$(shasum -a 256 "$archive" | awk '{ print $1 }')"
    else
        err "sha256sum or shasum is required to verify download integrity"
    fi

    if [ "$expected" != "$actual" ]; then
        err "SHA-256 verification failed for ${archive} (expected ${expected}, got ${actual})"
    fi
}

TARGET="$(detect_target)"

if [ -n "$VERSION" ]; then
    case "$VERSION" in
        v*) TAG="$VERSION" ;;
        *) TAG="v${VERSION}" ;;
    esac
else
    TAG="$(resolve_latest_tag)"
fi

ARCHIVE_NAME="explain-${TAG}-${TARGET}.tar.gz"
BASE_URL="https://github.com/${REPO}/releases/download/${TAG}"
ARCHIVE_URL="${BASE_URL}/${ARCHIVE_NAME}"
CHECKSUM_URL="${ARCHIVE_URL}.sha256"

TMP_DIR="$(mktemp -d)"
cleanup() {
    rm -rf "$TMP_DIR"
}
trap cleanup EXIT INT TERM

say "Downloading ${ARCHIVE_NAME} (${TAG})..."
download "$ARCHIVE_URL" "${TMP_DIR}/${ARCHIVE_NAME}"
download "$CHECKSUM_URL" "${TMP_DIR}/${ARCHIVE_NAME}.sha256"

say "Verifying SHA-256 checksum..."
verify_sha256 "${TMP_DIR}/${ARCHIVE_NAME}" "${TMP_DIR}/${ARCHIVE_NAME}.sha256"

tar -xzf "${TMP_DIR}/${ARCHIVE_NAME}" -C "$TMP_DIR"
EXTRACTED_BIN="${TMP_DIR}/explain-${TAG}-${TARGET}/explain"
[ -f "$EXTRACTED_BIN" ] || err "archive did not contain expected binary: explain-${TAG}-${TARGET}/explain"

mkdir -p "$BIN_DIR"
TMP_BIN="${BIN_DIR}/.explain.tmp.$$"
cp "$EXTRACTED_BIN" "$TMP_BIN"
chmod 0755 "$TMP_BIN"
mv "$TMP_BIN" "$BIN_PATH"
say "Installed binary -> ${BIN_PATH}"

if [ "$NO_SETUP" -eq 0 ]; then
    if [ "$PREFIX_EXPLICIT" -eq 1 ] && [ "${PREFIX%/}" != "${DEFAULT_PREFIX%/}" ]; then
        "$BIN_PATH" setup --prefix "$PREFIX"
    else
        "$BIN_PATH" setup
    fi
fi

# Check whether BIN_DIR is on PATH (without editing RC files).
on_path=0
old_ifs="${IFS}"
IFS=':'
for dir in ${PATH:-}; do
    if [ "${dir%/}" = "${BIN_DIR%/}" ]; then
        on_path=1
        break
    fi
done
IFS="${old_ifs}"

if [ "$on_path" -eq 0 ]; then
    say ""
    say "Note: ${BIN_DIR} is not on your PATH."
    say "Add this line to your shell profile (~/.zshrc, ~/.bashrc, or ~/.profile):"
    say "  export PATH=\"${BIN_DIR}:\$PATH\""
fi
