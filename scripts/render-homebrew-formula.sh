#!/usr/bin/env bash
# Render the Homebrew formula (Formula/explainshell-cli.rb) pointing at the
# four prebuilt GitHub Release tarballs with SHA-256 verification.
#
# Usage:
#   scripts/render-homebrew-formula.sh <version-tag> <sha-darwin-arm64> <sha-darwin-x64> <sha-linux-arm64> <sha-linux-x64> <out-file>

set -euo pipefail

if [[ $# -ne 6 ]]; then
    echo "Usage: $0 <version-tag> <sha-darwin-arm64> <sha-darwin-x64> <sha-linux-arm64> <sha-linux-x64> <out-file>" >&2
    exit 1
fi

RAW_TAG="$1"
SHA_DARWIN_ARM64="$2"
SHA_DARWIN_X64="$3"
SHA_LINUX_ARM64="$4"
SHA_LINUX_X64="$5"
OUT_FILE="$6"

VERSION="${RAW_TAG#v}"
TAG="v${VERSION}"
REPO="NatumeMituan/explainshell-cli"
BASE_URL="https://github.com/${REPO}/releases/download/${TAG}"

for sha in "$SHA_DARWIN_ARM64" "$SHA_DARWIN_X64" "$SHA_LINUX_ARM64" "$SHA_LINUX_X64"; do
    if [[ ! "$sha" =~ ^[0-9a-f]{64}$ ]]; then
        echo "error: invalid SHA-256 digest: '$sha'" >&2
        exit 1
    fi
done

mkdir -p "$(dirname "$OUT_FILE")"

cat > "$OUT_FILE" <<EOF
class ExplainshellCli < Formula
  desc "Fast, offline-first CLI for explaining shell commands with OS-accurate docs"
  homepage "https://github.com/${REPO}"
  version "${VERSION}"
  license "MIT"

  on_macos do
    on_arm do
      url "${BASE_URL}/explain-${TAG}-aarch64-apple-darwin.tar.gz"
      sha256 "${SHA_DARWIN_ARM64}"
    end
    on_intel do
      url "${BASE_URL}/explain-${TAG}-x86_64-apple-darwin.tar.gz"
      sha256 "${SHA_DARWIN_X64}"
    end
  end

  on_linux do
    on_arm do
      url "${BASE_URL}/explain-${TAG}-aarch64-unknown-linux-musl.tar.gz"
      sha256 "${SHA_LINUX_ARM64}"
    end
    on_intel do
      url "${BASE_URL}/explain-${TAG}-x86_64-unknown-linux-musl.tar.gz"
      sha256 "${SHA_LINUX_X64}"
    end
  end

  def install
    bin.install "explain"
    man1.install "man/explain.1"
    bash_completion.install "completions/explain.bash" => "explain"
    zsh_completion.install "completions/_explain"
    fish_completion.install "completions/explain.fish"
  end

  def caveats
    <<~EOS
      To enable the optional inline command-buffer widget (default key: Alt-E),
      add the line for your shell to your shell config:

        # Zsh (~/.zshrc)
        eval "\$(explain init zsh)"

        # Bash 4.0+ (~/.bashrc)
        eval "\$(explain init bash)"

        # Fish (~/.config/fish/config.fish)
        explain init fish | source
    EOS
  end

  test do
    assert_match "explain #{version}", shell_output("#{bin}/explain --version")
  end
end
EOF

echo "Rendered Homebrew formula -> ${OUT_FILE}"
