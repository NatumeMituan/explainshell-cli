[Docs home](../README.md) › User guide › Installation

# Installation

`explainshell-cli` builds and installs the `explain` binary from source using Cargo. There are no prebuilt binaries or background daemons to manage.

## Prerequisites

- **Rust toolchain:** Rust **1.88 or newer** (required by the `brush-parser` dependency). Install or update Rust with [rustup](https://rustup.rs/).
- **Git** (optional, if cloning the repository before building).
- **Local `man` pages (recommended):** `explain` resolves commands against the man pages installed on your machine first. On minimal container images without `man` pages, it can fall back to on-demand upstream fetches or offline corpus packs.
- **`mandoc` (optional):** When available on `PATH`, `explain` uses `mandoc` to render local man pages for higher formatting fidelity. If `mandoc` is not installed, a built-in pure-Rust roff renderer is used automatically.

## Install

### From a local clone

```sh
git clone https://github.com/NatumeMituan/explainshell-cli.git
cd explainshell-cli
cargo install --path .
```

### Directly from Git

```sh
cargo install --git https://github.com/NatumeMituan/explainshell-cli
```

Cargo installs the binary as `explain` into `~/.cargo/bin/` (make sure that directory is on your `PATH`).

## Verify the installation

```sh
explain --version
# explain 0.1.0
```

Try a quick command:

```sh
explain --offline "tar -xzf app.tgz -C /opt"
```

## Shell completions

`explain completions <SHELL>` writes a completion script to stdout. Supported shells are `bash`, `elvish`, `fish`, `powershell`, and `zsh`.

### Zsh

```sh
mkdir -p ~/.zfunc
explain completions zsh > ~/.zfunc/_explain
```

Ensure `~/.zfunc` is on your `fpath` before `compinit` runs in `~/.zshrc`:

```sh
fpath=(~/.zfunc $fpath)
autoload -Uz compinit && compinit
```

### Bash

```sh
mkdir -p ~/.local/share/bash-completion/completions
explain completions bash > ~/.local/share/bash-completion/completions/explain
```

(Or source the output directly in `~/.bashrc`: `eval "$(explain completions bash)"`.)

### Fish

```sh
mkdir -p ~/.config/fish/completions
explain completions fish > ~/.config/fish/completions/explain.fish
```

### Elvish and PowerShell

```sh
# Elvish
explain completions elvish > ~/.config/elvish/lib/explain.elv

# PowerShell
explain completions powershell > explain.ps1
```

## Man page

`cargo install` only installs the `explain` binary—Cargo does not install manual pages automatically. To make `man explain` work, install the embedded `explain(1)` page emitted by `explain manpage`:

### Install into your man path

**macOS (Homebrew)** — `/opt/homebrew/share/man` (or `/usr/local/share/man` on Intel) is already on `manpath`:

```sh
explain manpage > "$(brew --prefix)/share/man/man1/explain.1"
```

**Linux:**

```sh
mkdir -p ~/.local/share/man/man1
explain manpage > ~/.local/share/man/man1/explain.1
```

On most Linux setups `man` searches `~/.local/share/man` automatically. If `~/.local/share/man` is not on your `manpath` (or you are on macOS without Homebrew), install into `/usr/local/share/man/man1/explain.1` (with `sudo` if needed) or add `~/.local/share/man` to `MANPATH`.

### View without installing

```sh
# From a local clone
man ./man/explain.1

# Directly from the installed binary (Linux)
explain manpage | man -l -

# Directly from the installed binary (macOS)
explain manpage | mandoc -a
```

## Upgrade

Re-run the same `cargo install` command you used originally:

```sh
# From a local clone
git pull
cargo install --path . --force

# Or from Git
cargo install --git https://github.com/NatumeMituan/explainshell-cli --force
```

If an upgrade changes how documentation is extracted, cached entries are automatically invalidated; you can also clear them manually with `explain cache clear`.

## Uninstall

Remove the binary:

```sh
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

If you installed shell completions or the man page, remove the corresponding files you created above.

## See also

- [Usage](usage.md) — input modes, output formats, and reading diagrams
- [Configuration](configuration.md) — `config.toml`, environment variables, and cache locations
- [Documentation sources & corpus packs](doc-sources-and-corpus-packs.md) — working offline or querying another OS
- [Troubleshooting](troubleshooting.md) — common questions and fixes
