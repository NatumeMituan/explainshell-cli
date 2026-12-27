[Docs home](../README.md) › User guide › Installation

# Installation

`explainshell-cli` distributes the `explain` binary along with its `explain(1)` man page and shell completions. Prebuilt binaries require **no Rust toolchain or build tools**.

## Recommended: zero-build-tools installs

### Homebrew (macOS & Linux)

Installs the prebuilt binary, `explain(1)` man page, and `bash`/`zsh`/`fish` completions automatically—and removes them cleanly on `brew uninstall`:

```sh
brew install NatumeMituan/tap/explainshell-cli
```

### Universal shell installer (Linux & macOS)

Downloads the matching prebuilt GitHub Release tarball (static `musl` binaries on Linux, native ARM64/Intel binaries on macOS), verifies its SHA-256 checksum, installs `explain` into `~/.local/bin`, and runs `explain setup` to install the man page and completions for your detected shells:

```sh
curl -fsSL https://raw.githubusercontent.com/NatumeMituan/explainshell-cli/main/install.sh | sh
```

Useful options (pass after `sh -s --`):

```sh
# Install into a custom prefix (e.g. /usr/local)
curl -fsSL https://raw.githubusercontent.com/NatumeMituan/explainshell-cli/main/install.sh | sh -s -- --prefix /usr/local

# Pin a specific release version
curl -fsSL https://raw.githubusercontent.com/NatumeMituan/explainshell-cli/main/install.sh | sh -s -- --version v0.1.0

# Binary only (skip man page and completions)
curl -fsSL https://raw.githubusercontent.com/NatumeMituan/explainshell-cli/main/install.sh | sh -s -- --no-setup
```

`install.sh` never edits `~/.zshrc`, `~/.bashrc`, or other shell RC files. If `~/.local/bin`, `~/.local/share/man`, or `~/.zfunc` is missing from your environment, it prints the exact line to add.

### Prebuilt archives & `cargo-binstall`

- Download tarballs and `SHA256SUMS.txt` directly from [GitHub Releases](https://github.com/NatumeMituan/explainshell-cli/releases). Each archive contains `explain`, `man/explain.1`, and pre-generated completions under `completions/`.
- If you already use [`cargo-binstall`](https://github.com/cargo-bins/cargo-binstall):
  ```sh
  cargo binstall explainshell-cli
  explain setup
  ```

## Build from source (Cargo)

Requires **Rust 1.88 or newer** (for `brush-parser`).

```sh
# From a local clone
git clone https://github.com/NatumeMituan/explainshell-cli.git
cd explainshell-cli
cargo install --path .

# Or directly from Git
cargo install --git https://github.com/NatumeMituan/explainshell-cli
```

Cargo only installs the binary into `~/.cargo/bin/`. Run `explain setup` once afterward to install the man page and shell completions:

```sh
explain setup
```

> **Note:** Local `man` pages are recommended for host-accurate explanations. If `mandoc` is installed on `PATH`, `explain` uses it automatically for higher formatting fidelity; otherwise the built-in pure-Rust roff renderer is used.

## Verify the installation

```sh
explain --version
# explain 0.1.0

explain --offline "tar -xzf app.tgz -C /opt"
man explain
```

## Managing completions & the man page (`explain setup`)

`explain setup` is the single command for installing or removing the embedded `explain(1)` man page and shell completions (`bash`, `zsh`, `fish`, `elvish`, and `powershell`):

```sh
# Preview what will be installed (writes nothing)
explain setup --dry-run

# Auto-detect installed shells and install completions + man page
explain setup

# Install for specific shell(s) or all Unix shells
explain setup --shell zsh --shell fish
explain setup --all-shells

# Install under a custom prefix (e.g. /usr/local/share/...)
explain setup --prefix /usr/local

# Remove installed completions and man page
explain setup --uninstall
```

Default user-local locations (when `--prefix` is omitted):

| Asset | Path |
|---|---|
| Man page | `${XDG_DATA_HOME:-~/.local/share}/man/man1/explain.1` |
| Bash completions | `${XDG_DATA_HOME:-~/.local/share}/bash-completion/completions/explain` |
| Zsh completions | `~/.zfunc/_explain` |
| Fish completions | `${XDG_CONFIG_HOME:-~/.config}/fish/completions/explain.fish` |
| Elvish completions | `${XDG_CONFIG_HOME:-~/.config}/elvish/lib/explain.elv` |
| PowerShell completions (`--shell powershell` only) | `${XDG_CONFIG_HOME:-~/.config}/powershell/completions/explain.ps1` |

`explain setup` never writes into Homebrew's prefix and never modifies shell RC files. If Zsh completions are installed into `~/.zfunc/_explain` and `~/.zshrc` does not reference `.zfunc`, it prints the snippet to add before `compinit`:

```sh
fpath=(~/.zfunc $fpath)
autoload -Uz compinit && compinit
```

### Manual generation / viewing without installing

You can still emit raw scripts or view the man page without writing files:

```sh
explain completions zsh > ~/.zfunc/_explain
explain manpage | man -l -      # Linux
explain manpage | mandoc -a     # macOS
```

## Enable the inline shell widget (optional)

Neither `install.sh`, Homebrew, nor `explain setup` edits your shell RC files automatically. To enable the inline command-buffer widget (default key: **`Alt-E`**), add the line for your shell:

```sh
# Zsh (~/.zshrc)
eval "$(explain init zsh)"

# Bash 4.0+ (~/.bashrc)
eval "$(explain init bash)"

# Fish (~/.config/fish/config.fish)
explain init fish | source
```

See [Usage](usage.md#shell-integration-widget) for custom `--key` bindings, `--no-bind`, and `EXPLAIN_WIDGET_OPTS`. On macOS, `Option+E` requires Option-as-Meta (or press `Esc` then `e`, or pass `--key 'ctrl-x e'`) — see [Troubleshooting](troubleshooting.md#why-doesnt-alt-e-trigger-the-shell-widget).

## Upgrade

- **Homebrew:** `brew upgrade explainshell-cli`
- **`install.sh`:** Re-run the `curl ... | sh` command above (it replaces the binary atomically and refreshes completions/man page via `explain setup`).
- **Cargo:** `cargo install --git https://github.com/NatumeMituan/explainshell-cli --force` (or `cargo install --path . --force`), then optionally re-run `explain setup` to refresh completions/man page.

If an upgrade changes how documentation is extracted, cached entries are automatically invalidated; you can also clear them manually with `explain cache clear`.

## Uninstall

- **Homebrew:** `brew uninstall explainshell-cli`
- **`install.sh`:**
  ```sh
  curl -fsSL https://raw.githubusercontent.com/NatumeMituan/explainshell-cli/main/install.sh | sh -s -- --uninstall
  ```
- **Cargo:**
  ```sh
  explain setup --uninstall
  cargo uninstall explainshell-cli
  ```

Optionally remove configuration, caches, and any downloaded corpus packs:

- **macOS** (when `XDG_*` variables are unset):
  ```sh
  rm -rf "$HOME/Library/Application Support/explainshell-cli"
  rm -rf "$HOME/Library/Caches/explainshell-cli"
  ```
- **Linux** (default XDG locations):
  ```sh
  rm -rf "${XDG_CONFIG_HOME:-$HOME/.config}/explainshell-cli"
  rm -rf "${XDG_CACHE_HOME:-$HOME/.cache}/explainshell-cli"
  rm -rf "${XDG_DATA_HOME:-$HOME/.local/share}/explainshell-cli"
  ```

## See also

- [Usage](usage.md) — input modes, output formats, and reading diagrams
- [Configuration](configuration.md) — `config.toml`, environment variables, and cache locations
- [Documentation sources & corpus packs](doc-sources-and-corpus-packs.md) — working offline or querying another OS
- [Troubleshooting](troubleshooting.md) — common questions and fixes
