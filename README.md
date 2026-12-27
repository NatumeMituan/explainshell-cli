# explainshell-cli

[![CI](https://github.com/NatumeMituan/explainshell-cli/actions/workflows/ci.yml/badge.svg)](https://github.com/NatumeMituan/explainshell-cli/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Ask DeepWiki](https://img.shields.io/badge/Ask-DeepWiki-blue?logo=readthedocs)](https://deepwiki.com/NatumeMituan/explainshell-cli)

A fast, offline-first CLI for explaining shell commands with OS-accurate local docs and explicit source provenance, written in Rust.

`explain` parses full POSIX/Bash syntax with [`brush-parser`](https://crates.io/crates/brush-parser), resolves documentation **locally first** so BSD vs. GNU flag semantics match the machine you are actually using, falls back to optional offline SQLite corpus packs or on-demand upstream fetches for cross-OS commands, and tags **every explained token with explicit source provenance**.

## Showcase

Captured on macOS (`explain --offline --help-fallback never --format diagram --width 100 "tar -xzf app.tgz -C /opt"`):

```text
tar -xzf app.tgz -C /opt
└┬┘  ││└───┬───┘ └──┬──┘
 │   ││    │        └─ In c and r mode, this changes the directory before adding the following files
 │   ││    │           (/opt)  [local man: tar(1) · macOS]
 │   ││    └─ Read the archive from or write the archive to the specified file (app.tgz)
 │   ││       [local man: tar(1) · macOS]
 │   │└─ (c mode only) Compress the resulting archive with gzip(1)  [local man: tar(1) · macOS]
 │   └─ Extract to disk from the archive  [local man: tar(1) · macOS]
 └─ manipulate tape archives  [local man: tar(1) · macOS]
```

See [Usage](docs/user/usage.md) for footnote mode, `plain` output, and hints, or [Rendering](docs/developer/rendering.md) for cross-OS corpus and CJK examples.

## Key features

- **Local-first OS accuracy:** Uses embedded shell builtins (POSIX, Bash, Zsh, and Fish — auto-detected or selected with `--shell`), your machine's `man` pages (`mandoc` + pure-Rust roff fallback, including Fish's bundled man pages when using Fish), and hardened `--help` probing for modern subcommand CLIs (`git commit`, `docker compose up`, `cargo`, `kubectl`). Resolution is strictly tier-by-tier, so locally resolvable commands stop locally with zero network calls (see [How lookup works](docs/user/doc-sources-and-corpus-packs.md#how-lookup-works)).
- **Transparent cross-OS lookup:** Pass `--os ubuntu`, `--os arch`, `--os freebsd`, or `--os macos` to skip local docs and query that OS's documentation directly—or build an offline SQLite pack with `explain corpus fetch ubuntu` (fetches the built-in 139-command core preset; add `--all` on Ubuntu for the full section index).
- **Explicit source provenance:** Every span shows where its text came from (local `man`, local `--help`, shell builtin/grammar, corpus pack, remote fetch, or `[unmatched]`—tokens are never silently dropped).
- **Zero background daemons:** Caches live in flat JSON files; optional corpus packs are read-only SQLite `.db` files opened in-process only on fallback or OS-mismatch hint checks.
- **Independent corpus pipeline:** Build packs from any local manpage tree/tarball (`explain corpus build`), fetch from official OS manpage servers, or install `.db`/`.db.zst` files—no third-party explanation services required.
- **Safe `--help` fallback:** Never forwards user arguments, enforces a trusted `$PATH` check and 20-command denylist, clears the environment, caps probes at 500 ms and 512 KiB per stream, and can be disabled with `--help-fallback never`.
- **Three output formats:** Column-aligned Unicode `diagram` (with width-adaptive footnote mode), pipe-friendly `plain`, and versioned `json` (`schema_version: 1`).
- **Shell integration widget:** `explain init bash|zsh|fish` binds `Alt-E` (configurable with `--key`) to explain your current command buffer inline without executing it.

## Install

`explainshell-cli` supports Linux and macOS. Choose one installation method below.

### Homebrew

Homebrew installs the prebuilt binary, man page, and shell completions.

```sh
brew install NatumeMituan/tap/explainshell-cli
```

### Shell installer

The installer downloads the prebuilt binary and sets up the man page and shell completions. No build tools are required.

```sh
curl -fsSL https://raw.githubusercontent.com/NatumeMituan/explainshell-cli/main/install.sh | sh
```

### From source

With Rust 1.88 or newer, use Cargo to install the binary. Run `explain setup` to add the man page and shell completions.

```sh
cargo install --git https://github.com/NatumeMituan/explainshell-cli
explain setup
```

See the [installation guide](docs/user/installation.md) for prebuilt archives, `cargo-binstall`, custom prefixes, upgrades, and removal.

## Quick start

```sh
# Quoted command string (recommended for pipes, redirections, and operators)
explain "FOO=1 sudo -u www-data find /var/log -name '*.log' -exec rm -f {} + 2>/dev/null"

# Argument passthrough
explain -- grep -rn "TODO" src/

# Read from stdin
echo "sed -i 's/foo/bar/g' file.txt" | explain -

# Output formats
explain --format plain "ls -la | wc -l"
explain --format json "tar -xzf app.tgz -C /opt"

# Query another OS (skips local man pages)
explain --os ubuntu "systemctl restart nginx && journalctl -u nginx -f"

# Stay completely offline and never probe --help
explain --offline --source local --help-fallback never "tar -xzf app.tgz"

# Fetch an offline corpus pack from upstream
explain corpus fetch ubuntu
```

> **Tip:** Always place global options **before** the command string (e.g., `explain --format plain "tar -xzf app.tgz"`). Trailing flags are explained as part of the command.

## Shell integration

The shell widget lets you press **`Alt-E`** to explain the command you're typing without running it. To enable it, add the line for your shell to its configuration file.

```sh
eval "$(explain init zsh)"      # ~/.zshrc
eval "$(explain init bash)"     # ~/.bashrc (Bash 4.0+)
explain init fish | source      # ~/.config/fish/config.fish
```

On macOS, `Option+E` requires Option-as-Meta (or press `Esc` then `e`, or pass `--key 'ctrl-x e'`) — see [Troubleshooting](docs/user/troubleshooting.md#why-doesnt-alt-e-trigger-the-shell-widget).

## Reading the output

Every explained span carries a bracketed provenance badge:

| Badge | Meaning |
|---|---|
| `[shell: &&]` / `[shell: grammar]` | Shell operator, keyword, redirection, env assignment, or substitution |
| `[shell builtin: set (posix)]` | Embedded POSIX, Bash, Zsh, or Fish builtin |
| `[local man: tar(1) · macOS]` | Man page installed on this machine |
| `[local --help: docker compose up]` | Extracted from the binary's `--help` output |
| `[corpus: ubuntu-24.04 · systemctl(1)]` | Loaded from an installed offline SQLite corpus pack |
| `[remote man: ubuntu · systemctl(1)]` | Fetched from an official upstream server (or its remote cache) |
| `[unmatched]` | No documentation found |

See [Usage](docs/user/usage.md) for diagram reading tips, hints, and exit codes.

## Configuration

`explain` works with no config file. For persistent defaults, create `config.toml`:

- **Linux:** `~/.config/explainshell-cli/config.toml` (or `$XDG_CONFIG_HOME/explainshell-cli/config.toml`)
- **macOS:** `~/Library/Application Support/explainshell-cli/config.toml` (honors `XDG_CONFIG_HOME` if set)

```toml
corpus_order = ["ubuntu"]
online_fallback = true
help_fallback = "auto"
default_format = "auto"
shell = "auto"
```

See [Configuration](docs/user/configuration.md) for all keys, environment variables, cache paths, and caveats.

## Documentation

Browse the full index in [docs/README.md](docs/README.md), or jump straight to the guide for you:

### User guide

- [Installation](docs/user/installation.md) — prerequisites, Cargo install, shell completions, man page, upgrade, uninstall
- [Usage](docs/user/usage.md) — input modes, output formats, reading diagrams, badges, hints, exit codes
- [CLI reference](docs/user/cli-reference.md) — every global flag, subcommand, `--os` alias, and exit code
- [Configuration](docs/user/configuration.md) — `config.toml`, platform paths, environment variables, cache management
- [Documentation sources & corpus packs](docs/user/doc-sources-and-corpus-packs.md) — lookup order, offline mode, `--help` safety, corpus commands
- [JSON output](docs/user/json-output.md) — `schema_version: 1` reference and `jq` recipes
- [Troubleshooting & FAQ](docs/user/troubleshooting.md) — common questions and fixes

### Developer guide

- [Architecture](docs/developer/architecture.md) — system overview, crate layout, data model, where to start reading
- [Parsing & matching](docs/developer/parsing-and-matching.md) — `brush-parser`, flag clustering, wrappers, command quirks
- [Resolution & extraction](docs/developer/resolution-and-extraction.md) — OS-aware cascade, builtins, `mandoc`/roff, `--help` security
- [Storage & corpus packs](docs/developer/storage-and-corpus.md) — flat JSON caches, `manifest.json`, SQLite corpus DDL
- [Rendering](docs/developer/rendering.md) — diagram geometry, footnotes, `plain`/`json`, edge cases
- [Testing](docs/developer/testing.md) — test suites, fixtures, `insta` snapshots, recall benchmark, CI
- [Releasing](docs/developer/releasing.md) — Draft-first Linux/macOS releases, local Mac fallback, Homebrew tap setup
- [Extending](docs/developer/extending.md) — recipes for wrappers, quirks, builtins, OS targets, flags, versioning
- [Contributing](CONTRIBUTING.md) — dev setup, checks, commit style, PR checklist, docs-sync table

## Contributing

Contributions are welcome! Run the CI checks locally before opening a PR:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

See [CONTRIBUTING.md](CONTRIBUTING.md) for the full workflow and docs-sync checklist.

## Acknowledgments

Inspired by [explainshell.com](https://explainshell.com/). `explainshell-cli` is an independent project—it is not affiliated with `explainshell.com` and does not query or scrape it.

## License

Licensed under the [MIT License](LICENSE).
