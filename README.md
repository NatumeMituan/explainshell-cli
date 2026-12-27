# explainshell-cli

[![CI](https://github.com/NatumeMituan/explainshell-cli/actions/workflows/ci.yml/badge.svg)](https://github.com/NatumeMituan/explainshell-cli/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Ask DeepWiki](https://img.shields.io/badge/Ask-DeepWiki-blue?logo=readthedocs)](https://deepwiki.com/NatumeMituan/explainshell-cli)

A fast, offline-first CLI for explaining shell commands with OS-accurate local docs and explicit source provenance, written in Rust.

**Understand shell commands before you run them.**

Already typing a command? With [shell integration](#shell-integration) enabled, press <kbd>Alt</kbd> + <kbd>E</kbd> to see an explanation below your prompt without running the command. You can keep editing right where you left off.

You can also pass a command directly to `explain`.

```sh
explain "grep -ri 'TODO' src/"
```

```text
grep -ri 'TODO' src/
└┬─┘  ││ └─┬──┘ └┬─┘
 │    ││   │     └─ operand (src/) for grep                    [local man: grep(1) · macOS]
 │    ││   └─ operand (TODO) for grep                          [local man: grep(1) · macOS]
 │    │└─ Perform case insensitive matching                    [local man: grep(1) · macOS]
 │    └─ Recursively search subdirectories listed              [local man: grep(1) · macOS]
 └─ file pattern searcher                                      [local man: grep(1) · macOS]
```

The diagram breaks `-ri` into two flags. `-r` searches subdirectories and `-i` ignores case. The badges on the right show that both descriptions came from the `grep` man page on macOS.

[Install](#install) · [Quick start](#quick-start) · [Shell integration](#shell-integration) · [Documentation](#documentation)

## Key features

- **Local-first lookup.** When `explain` finds documentation on your machine, it makes no network request for that command.
- **Shell syntax.** `explain` uses [brush-parser](https://crates.io/crates/brush-parser) to parse POSIX and Bash syntax, including pipelines and redirections. It includes documentation for POSIX, Bash, Zsh, and Fish builtins.
- **OS-specific answers.** GNU and BSD tools can interpret the same flag differently. Use your system's documentation or [look up a command on another OS](#look-up-another-os).
- **Offline documentation.** [Download man pages](#keep-documentation-offline) for tools you haven't installed. `explain` reads them directly from SQLite files without a background service.
- **A source for each explanation.** See which man page, builtin, or help text supplied an answer. Anything `explain` can't identify stays visible as `[unmatched]`.
- **Three output formats.** Read a diagram in your terminal, pipe plain text to another tool, or use [versioned JSON](docs/user/json-output.md) in scripts and editors.

## Install

`explainshell-cli` supports Linux and macOS. Choose one of the following methods.

### Homebrew

Homebrew installs the `explain` binary, man page, and shell completions.

```sh
brew install NatumeMituan/tap/explainshell-cli
```

### Shell installer

The installer verifies the release checksum, installs `explain` in `~/.local/bin`, and sets up the man page and shell completions. No build tools are required.

```sh
curl -fsSL https://raw.githubusercontent.com/NatumeMituan/explainshell-cli/main/install.sh | sh
```

### From source

Use Cargo with Rust 1.88 or newer. After Cargo installs the binary, `explain setup` adds the man page and shell completions.

```sh
cargo install --git https://github.com/NatumeMituan/explainshell-cli
explain setup
```

The [installation guide](docs/user/installation.md) also covers prebuilt archives, `cargo-binstall`, custom install locations, upgrades, and uninstallation.

## Quick start

**Quote the whole pipeline** so your shell passes it to `explain` without running any part of it. Single quotes also keep your shell from expanding variables and wildcards.

```sh
explain 'find . -name "*.log" | head -n 5'
```

For simple commands, `--` lets you pass arguments directly. Your shell still expands unquoted wildcards and variables. To read a command from standard input, use `-`.

```sh
explain -- grep -ri TODO src/
printf '%s\n' 'ls -la | wc -l' | explain -
```

Put options for `explain` **before** the command. For example, you can request plain text or JSON for the same pipeline.

```sh
explain --format plain 'ls -la | wc -l'
explain --format json 'ls -la | wc -l'
```

## Shell integration

Add the line for your shell to its configuration file.

**Zsh** (`~/.zshrc`)

```sh
eval "$(explain init zsh)"
```

**Bash 4.0 or newer** (`~/.bashrc`)

```sh
eval "$(explain init bash)"
```

**Fish** (`~/.config/fish/config.fish`)

```fish
explain init fish | source
```

Open a new shell, type `grep -ri 'TODO' src/`, and press <kbd>Alt</kbd> + <kbd>E</kbd> to try the example above.

On macOS, press <kbd>Esc</kbd> then <kbd>e</kbd> if <kbd>Option</kbd> + <kbd>E</kbd> types an accent. You can also [configure Option as Meta](docs/user/troubleshooting.md#why-doesnt-alt-e-trigger-the-shell-widget) or [choose another shortcut](docs/user/usage.md#shell-integration-widget) with `--key`.

## Where explanations come from

`explain` starts with built-in shell documentation and local man pages. If it needs more information, it may run a program or a verified subcommand with `--help`. It never sends your command line to a shell for execution.

If local lookup fails, `explain` checks installed documentation packs and cached pages before requesting a man page from an upstream server.

- `--offline` prevents remote man page requests. Local `--help` lookups can still run.
- `--help-fallback never` [disables local `--help` lookups](docs/user/doc-sources-and-corpus-packs.md#safety-guarantees-for---help-probing).

Use both flags to rely on documentation already on disk or bundled with `explain`.

```sh
explain --offline --help-fallback never 'tar -xzf app.tgz -C /opt'
```

### Look up another OS

Reading instructions for an Ubuntu server on your Mac? Use `--os ubuntu` to see how the commands work on Ubuntu, even if the tools aren't installed locally.

```sh
explain --os ubuntu 'systemctl restart nginx && journalctl -u nginx -f'
```

`--os` accepts `ubuntu`, `arch`, `freebsd`, and `macos`.

### Keep documentation offline

Download a pack of common Ubuntu man pages once, then use it without a connection.

```sh
explain corpus fetch ubuntu
explain --offline --os ubuntu 'systemctl status nginx'
```

You can also [build your own pack](docs/user/doc-sources-and-corpus-packs.md#build-a-pack-from-local-man-pages-or-an-archive) from a directory or archive of man pages.

## Configuration

`explain` works without a configuration file. To keep lookups offline by default, add this setting to `config.toml`.

```toml
online_fallback = false
```

| Platform | Default configuration file |
|---|---|
| Linux | `~/.config/explainshell-cli/config.toml` |
| macOS | `~/Library/Application Support/explainshell-cli/config.toml` |

If you set `XDG_CONFIG_HOME`, both platforms use `$XDG_CONFIG_HOME/explainshell-cli/config.toml`. See [Configuration](docs/user/configuration.md) to set your preferred shell, output format, and documentation sources.

## Documentation

- [Usage](docs/user/usage.md) explains how to read diagrams, source badges, and hints.
- [CLI reference](docs/user/cli-reference.md) lists every flag, subcommand, and exit code.
- [How lookup works](docs/user/doc-sources-and-corpus-packs.md#how-lookup-works) covers documentation sources, network access, and offline packs.
- [JSON output](docs/user/json-output.md) describes the schema and includes `jq` examples.
- [Troubleshooting](docs/user/troubleshooting.md) covers missing explanations, OS differences, and shell shortcuts.

Browse the [full documentation index](docs/README.md) for all user and developer guides.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for development setup, tests, and pull request guidelines. The [architecture overview](docs/developer/architecture.md) follows a command from parsing to rendering, and the [extension guide](docs/developer/extending.md) shows how to add support for wrappers, shell builtins, and OS targets.

## Acknowledgments

[explainshell.com](https://explainshell.com/) inspired this independent project. `explainshell-cli` has no affiliation with the site and never queries or scrapes it.

## License

[MIT](LICENSE)
