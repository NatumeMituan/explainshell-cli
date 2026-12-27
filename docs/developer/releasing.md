[Docs home](../README.md) › Developer guide › Releasing

# Releasing

`explainshell-cli` uses **`release-plz`** (automated `CHANGELOG.md` + Release PRs) wired into a **Draft-first, decoupled** binary release pipeline so a single GitHub Release (`vX.Y.Z`) ships prebuilt binaries, the `explain(1)` man page, and all shell completions for four Unix targets:

- `x86_64-unknown-linux-musl` (static binary; built on `ubuntu-latest`)
- `aarch64-unknown-linux-musl` (static binary; built on `ubuntu-24.04-arm`)
- `aarch64-apple-darwin` (Apple Silicon; built on `macos-latest` or locally)
- `x86_64-apple-darwin` (Intel Mac; built on `macos-latest` or locally)

Because Linux and macOS run as separate `workflow_dispatch` workflows, each appears in its own dedicated Actions tab, a slow or queued GitHub macOS runner never blocks Linux builds, and the release remains in **Draft** until all four target tarballs and `.sha256` files are uploaded.

## Automated release flow (`release-plz`)

Configured via [`release-plz.toml`](../../release-plz.toml) and [`.github/workflows/release-plz.yml`](../../.github/workflows/release-plz.yml):

1. Push Conventional Commits (`feat:`, `fix:`, etc.) to `main`.
2. `release-plz-pr` opens or updates a **Release PR** that bumps `version` in `Cargo.toml` / `Cargo.lock` and updates `CHANGELOG.md` via `git-cliff`.
   - `man/explain.1.in`'s `.TH` `@VERSION@` and `@DATE@` placeholders do **not** need manual bumping: `build.rs` stamps both automatically into `$OUT_DIR/explain.1` (`@VERSION@` from `CARGO_PKG_VERSION`; `@DATE@` from `SOURCE_DATE_EPOCH`, falling back to the UTC `HEAD` git commit date, then the latest `CHANGELOG.md` release date; embedded by `explain manpage` and `explain setup`, and packaged into release tarballs by `scripts/package-release.sh`).
   - When the `release-plz` GitHub App secrets are configured, `CI` runs automatically on every Release PR (no `action_required` approval gate).
   - `semver_check = false` disables `cargo-semver-checks` because `src/lib.rs` only shares code between `src/main.rs` and `tests/`; version bumps follow Conventional Commits (`fix:`, `feat:`, `feat!:`) rather than internal Rust enum/struct exhaustiveness. `features_always_increment_minor = true` bumps the minor version on `feat:` even during `0.x` (e.g. `0.1.1` → `0.2.0`).
3. Merge the Release PR when you are ready to release.
4. `release-plz-release` creates the `vX.Y.Z` tag and a **Draft** GitHub Release pre-populated with the `CHANGELOG.md` notes (`git_only = true`, `release_always = false`, `git_release_draft = true`).
5. `release-plz-release` dispatches `release-linux.yml` and `release-macos.yml` in parallel via `gh workflow run`, so each platform appears in its own dedicated Actions tab (and stray manual `git tag` pushes never trigger builds).
6. Whichever platform job finishes second runs `scripts/finalize-release.sh vX.Y.Z --if-complete`, generates `SHA256SUMS.txt` and `explainshell-cli.rb`, uploads both, flips the Draft release to **Published**, and pushes to `NatumeMituan/homebrew-tap` via `HOMEBREW_TAP_DEPLOY_KEY` (or `HOMEBREW_TAP_TOKEN`).

### Published-release immutability & manual retries

Merging a `release-plz` Release PR is the sole automated release trigger (there is no `on: push: tags` trigger). Once a release is **Published**, `scripts/finalize-release.sh`, `scripts/release-macos.sh`, and all three release workflows refuse to overwrite its assets by default so cached SHA-256 checksums stay valid.

- To retry a platform job on a **Draft** release, run `release-linux.yml` or `release-macos.yml` via **Actions → Run workflow** (`workflow_dispatch`) or `gh workflow run release-linux.yml -f tag=v0.2.0`.
- To deliberately overwrite an already-published release (prefer cutting a new patch version instead), pass `force=true` (`-f force=true`) or `--force` to the script.
- Dispatched runs of `release-linux.yml`, `release-macos.yml`, and `release-finalize.yml` set `run-name` so the GitHub Actions run list shows the target tag (and `[force]` when `force=true`).

## Local macOS fallback (when GitHub macOS runners are queued)

If `release-macos.yml` is stuck waiting for a macOS runner:

1. Cancel the queued macOS job (optional, to avoid duplicate uploads).
2. Ensure you are authenticated with `gh auth status` and have checked out the release tag (matching `Cargo.toml`).
3. Run:
   ```sh
   ./scripts/release-macos.sh v0.2.0
   ```
   This builds both `aarch64-apple-darwin` and `x86_64-apple-darwin` release binaries on your Mac, packages them with `scripts/package-release.sh`, uploads them to the existing Draft release `v0.2.0`, and triggers `release-finalize.yml` on Ubuntu to generate `SHA256SUMS.txt`, render `explainshell-cli.rb`, publish the release, and push to the Homebrew tap using CI's `HOMEBREW_TAP_DEPLOY_KEY` (or `HOMEBREW_TAP_TOKEN`).

Useful flags for `scripts/release-macos.sh`:

- `--no-publish` — upload macOS assets only without triggering finalization.
- `--local-finalize` — run `scripts/finalize-release.sh v0.2.0 --if-complete` directly on your machine instead of dispatching `release-finalize.yml` (set `HOMEBREW_TAP_DEPLOY_KEY` or `HOMEBREW_TAP_TOKEN` if you also want it to push to the tap).
- `--force` — allow overwriting assets on an already-published release.

## Archive layout

Every release tarball (`explain-vX.Y.Z-<target>.tar.gz`) contains:

```text
explain-vX.Y.Z-<target>/
├── explain
├── LICENSE
├── README.md
├── man/
│   └── explain.1          # generated via `explain manpage` (version- and date-stamped)
└── completions/
    ├── explain.bash
    ├── _explain
    ├── explain.fish
    ├── explain.elv
    └── _explain.ps1
```

This layout is consumed identically by `install.sh`, the Homebrew formula, and `cargo-binstall` (`[package.metadata.binstall]` in `Cargo.toml`).

## One-time GitHub App setup (`release-plz`)

Without a GitHub App token, `release-plz.yml` falls back to `GITHUB_TOKEN`, which causes Release PRs to show `action_required` on `CI` and cannot dispatch downstream workflows via `gh workflow run`. A personal GitHub App mints short-lived tokens via `actions/create-github-app-token@v3` and never expires:

1. Create a GitHub App at **Settings → Developer settings → GitHub Apps → New GitHub App**:
   - **GitHub App name:** e.g. `explainshell-release-bot` (must be globally unique)
   - **Homepage URL:** `https://github.com/NatumeMituan/explainshell-cli`
   - **Webhook → Active:** **uncheck**
   - **Repository permissions:**
     - **Actions:** Read and write
     - **Contents:** Read and write
     - **Pull requests:** Read and write
     - *(Metadata is auto-selected read-only)*
   - **Where can this GitHub App be installed?:** Only on this account
2. Copy the app's **Client ID** (not the numeric App ID), then scroll down and click **Generate a private key** (downloads a `.pem` file).
3. Click **Install App** in the left sidebar and install it on **Only select repositories → `NatumeMituan/explainshell-cli`**.
4. Save both values on `NatumeMituan/explainshell-cli`:
   ```sh
   gh secret set RELEASE_PLZ_APP_CLIENT_ID -R NatumeMituan/explainshell-cli
   gh secret set RELEASE_PLZ_APP_PRIVATE_KEY -R NatumeMituan/explainshell-cli < path/to/private-key.pem
   rm path/to/private-key.pem
   ```

## One-time Homebrew tap setup

Auto-updating Homebrew requires a small companion repository (`NatumeMituan/homebrew-tap`) and a single-repo write credential:

### Recommended: SSH Deploy Key (`HOMEBREW_TAP_DEPLOY_KEY`)

An ed25519 deploy key never expires, stays scoped strictly to `NatumeMituan/homebrew-tap`, and requires zero periodic rotation:

```sh
gh repo create NatumeMituan/homebrew-tap --public --add-readme

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
umask 077
ssh-keygen -t ed25519 -N "" -C "explainshell-cli-release" -f "$TMP/key"
gh repo deploy-key add "$TMP/key.pub" -R NatumeMituan/homebrew-tap --title "explainshell-cli-release" --allow-write
gh secret set HOMEBREW_TAP_DEPLOY_KEY -R NatumeMituan/explainshell-cli < "$TMP/key"
rm -rf "$TMP"
```

### Optional fallback: fine-grained PAT (`HOMEBREW_TAP_TOKEN`)

If you prefer HTTPS authentication instead of an SSH deploy key, create a fine-grained Personal Access Token scoped **only** to `NatumeMituan/homebrew-tap` with **Contents: Read and write**, and save it as `HOMEBREW_TAP_TOKEN` on `NatumeMituan/explainshell-cli`. When both secrets are present, `scripts/finalize-release.sh` prefers `HOMEBREW_TAP_DEPLOY_KEY`.

On each finalized release, `scripts/finalize-release.sh` automatically commits:

- `Formula/explainshell-cli.rb`
- `Aliases/explain` (symlink to `../Formula/explainshell-cli.rb`)

If neither secret is configured, releases still publish normally and attach `explainshell-cli.rb` as a release asset.
