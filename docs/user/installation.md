[Docs home](../README.md) › User guide › Installation

# Installation

`explainshell-cli` supports Linux and macOS.

## Choose an installation method

Homebrew and the shell installer both set up the man page and shell completions automatically. If you install a prebuilt archive or use Cargo, run `explain setup` to add them.

### Homebrew

Homebrew installs the prebuilt binary, the `explain(1)` man page, and completions for Bash, Zsh, and Fish. `brew uninstall` removes all three components.

```sh
brew install NatumeMituan/tap/explainshell-cli
```

### Shell installer

The installer downloads the release for your platform, verifies its SHA-256 checksum, and installs `explain` in `~/.local/bin`. It then runs `explain setup` for the man page and completions for detected shells. No build tools are required.

```sh
curl -fsSL https://raw.githubusercontent.com/NatumeMituan/explainshell-cli/main/install.sh | sh
```

Pass installer options after `sh -s --`.

```sh
# Install into a custom prefix (e.g. /usr/local)
curl -fsSL https://raw.githubusercontent.com/NatumeMituan/explainshell-cli/main/install.sh | sh -s -- --prefix /usr/local

# Pin a specific release version
curl -fsSL https://raw.githubusercontent.com/NatumeMituan/explainshell-cli/main/install.sh | sh -s -- --version v0.1.0

# Binary only (skip man page and completions)
curl -fsSL https://raw.githubusercontent.com/NatumeMituan/explainshell-cli/main/install.sh | sh -s -- --no-setup
```

`install.sh` never edits `~/.zshrc`, `~/.bashrc`, or other shell RC files. If `~/.local/bin`, `~/.local/share/man`, or `~/.zfunc` is missing from your environment, it prints the exact line to add.

### Prebuilt archives

Download the archive for your platform and `SHA256SUMS.txt` from [GitHub Releases](https://github.com/NatumeMituan/explainshell-cli/releases). Linux builds use static `musl` binaries. macOS builds are available for Apple Silicon and Intel.

Verify the checksum, extract the archive, and copy `explain` to a directory on your `PATH`. Run `explain setup` or install the bundled `man/explain.1` and files in `completions/` manually.

### `cargo-binstall`

If you already use [`cargo-binstall`](https://github.com/cargo-bins/cargo-binstall), you can install the prebuilt binary without compiling it locally.

```sh
cargo binstall explainshell-cli
explain setup
```

### From source

Building with Cargo requires **Rust 1.88 or newer** for `brush-parser`. Choose either a local clone or a direct install from Git.

```sh
# From a local clone
git clone https://github.com/NatumeMituan/explainshell-cli.git
cd explainshell-cli
cargo install --path .

# Or directly from Git
cargo install --git https://github.com/NatumeMituan/explainshell-cli
```

Cargo installs the binary in `~/.cargo/bin/` by default. Run `explain setup` afterward to install the man page and shell completions.

```sh
explain setup
```

## Verify the installation

Check the installed version and try an offline explanation.

```sh
explain --version
explain --offline "tar -xzf app.tgz -C /opt"
```

If you installed the man page, check that your system can find it.

```sh
man explain
```

Local man pages help `explain` match the tools on your system. It uses `mandoc` when available on `PATH` and falls back to its built-in Rust renderer.

## Post-installation setup

### Completions and man page

Use `explain setup` to install or remove the man page and shell completions for Bash, Zsh, Fish, Elvish, and PowerShell. If you used Homebrew or the default shell installer, you can skip this step.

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

#### Manual generation

To manage these files yourself, you can save a completion script or preview the man page directly.

```sh
explain completions zsh > ~/.zfunc/_explain
explain manpage | man -l -      # Linux
explain manpage | mandoc -a     # macOS
```

### Shell integration

The shell widget lets you press **`Alt-E`** to explain the command you're typing without running it. Installation leaves your shell configuration unchanged. To enable the widget, add the `explain init` line for your shell to the indicated file.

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
