# explainshell-cli

A fast, offline-first CLI counterpart to [explainshell.com](https://explainshell.com/), written in Rust.

`explainshell` parses full POSIX/Bash syntax with [`brush-parser`](https://crates.io/crates/brush-parser), resolves documentation **locally first** (so BSD vs. GNU flag semantics match your actual OS), falls back to optional offline SQLite corpus packs for cross-OS commands, and tags **every explained token with explicit source provenance**.

## Highlights

- **Local-first OS accuracy:** Uses embedded POSIX/Bash docs, your machine's `man` pages (`mandoc` + pure-Rust roff fallback), and hardened `--help` probing for modern subcommand CLIs (`docker compose up`, `git commit`, `cargo`, `kubectl`).
- **Transparent cross-OS fetching (no heavy binary, no hosted packs):** If a command is missing locally, `explainshell` fetches your current OS's manpage on demand (and caches it offline). To query another OS—even when a local command exists—pass `--os ubuntu`, `--os arch`, `--os freebsd`, or `--os macos`, or grab an offline SQLite pack with `explainshell corpus fetch ubuntu`.
- **Explicit source provenance:** Every span clearly shows where its explanation came from:
  - `[local man: tar(1) · macOS]`
  - `[local --help: docker compose up]`
  - `[remote man: ubuntu · systemctl(1)]`
  - `[corpus: ubuntu · systemctl(1)]`
  - `[shell: &&]` / `[shell: grammar]` / `[shell builtin: set (posix)]`
  - `[unmatched]` (never silently dropped)
- **Zero background daemons:** Local parse results live in flat JSON cache files (`$XDG_CACHE_HOME/explainshell-cli/local/`). Optional distro corpus packs are read-only SQLite `.db` files opened in-process only on fallback and closed immediately on exit.
- **No scraping `explainshell.com`:** Build offline corpus packs from any manpage directory or tarball with `explainshell corpus build`, or install prebuilt `.db.zst` packs.
- **Safe `--help` fallback:** Never forwards user arguments, rejects untrusted/relative paths in `auto` mode, enforces a 500 ms process-group timeout and 512 KiB capture cap, sanitizes env vars, and can be disabled entirely with `--help-fallback never`.
- **Three renderers:** Column-aligned Unicode connector diagram (with width-adaptive footnote mode), pipe-friendly `plain`, and versioned `json` (`schema_version: 1`).

## Showcase

```text
$ explainshell "tar -xzf app.tgz -C /opt"

tar -xzf app.tgz -C /opt
└┬┘  ││└───┬───┘ └──┬──┘
 │   ││    │        └─ change directory before unpacking   [local man: tar(1) · macOS]
 │   ││    └─ read/write archive file (app.tgz)            [local man: tar(1) · macOS]
 │   │└─ filter the archive through gzip                   [local man: tar(1) · macOS]
 │   └─ extract files from an archive                      [local man: tar(1) · macOS]
 └─ manipulate tape archives                               [local man: tar(1) · macOS]
```

Cross-OS command fallback with explicit corpus attribution:

```text
$ explainshell "systemctl restart nginx && journalctl -u nginx -f"

systemctl restart nginx && journalctl -u nginx -f
└───┬───┘ └──┬──┘ └─┬─┘ └┤ └───┬────┘ └──┬───┘ └┤
    │        │      │    │     │         │      └─ follow the journal            [corpus: ubuntu-24.04 · journalctl(1)]
    │        │      │    │     │         └─ show entries for unit (nginx)        [corpus: ubuntu-24.04 · journalctl(1)]
    │        │      │    │     └─ query the systemd journal                      [corpus: ubuntu-24.04 · journalctl(1)]
    │        │      │    └─ run next command only if previous succeeds           [shell: &&]
    │        │      └─ unit argument (nginx)                                     [corpus: ubuntu-24.04 · systemctl(1)]
    │        └─ stop and then start the specified unit                           [corpus: ubuntu-24.04 · systemctl(1)]
    └─ control the systemd system and service manager                            [corpus: ubuntu-24.04 · systemctl(1)]
```

## Installation

Build from source with Cargo (Rust 1.85+):

```sh
git clone https://github.com/NatumeMituan/explainshell-cli.git
cd explainshell-cli
cargo install --path .
```

## Usage

```sh
# 1. Quoted command string (recommended for pipes, redirections, and operators)
explainshell "FOO=1 sudo -u www-data find /var/log -name '*.log' -exec rm -f {} + 2>/dev/null"

# 2. Argument passthrough
explainshell -- grep -rn "TODO" src/

# 3. Stdin
echo "sed -i 's/foo/bar/g' file.txt" | explainshell -

# Output formats & cross-OS overrides
explainshell --format diagram --width 100 "tar -xzf app.tgz -C /opt"
explainshell --format plain "ls -la | wc -l"
explainshell --format json "git commit -am 'initial'"
explainshell --os ubuntu "systemctl restart nginx && journalctl -u nginx -f"
explainshell --os ubuntu "sed --in-place 's/foo/bar/g' file.txt"
explainshell --os arch "iptables -t nat -A POSTROUTING -j MASQUERADE"
explainshell --offline --source local --help-fallback never "tar -xzf app.tgz"
```

### Corpus Pack Management

```sh
# Fetch an offline SQLite pack directly from official upstream mirrors (default: --core)
explainshell corpus fetch ubuntu
explainshell corpus fetch ubuntu --all --sections 1,8

# Build a read-only SQLite corpus pack from a local manpage tree or tarball
explainshell corpus build /usr/share/man --name ubuntu-24.04 --os "Ubuntu 24.04"

# Install an existing .db or .db.zst pack from a file or URL
explainshell corpus install ubuntu-24.04 --from ./ubuntu-24.04.db.zst

# Inspect or manage packs
explainshell corpus list
explainshell corpus info ubuntu-24.04
explainshell corpus remove ubuntu-24.04
```

### Local Cache & Shell Completions

```sh
explainshell cache stats
explainshell cache clear
explainshell completions zsh > ~/.zfunc/_explainshell
```

## Architecture & Design

- [DESIGN.md](DESIGN.md) — system overview, core data model, crate layout, CLI surface, testing & CI
- [docs/parsing-and-matching.md](docs/parsing-and-matching.md) — `brush-parser` integration, flag clustering, wrappers & command quirks
- [docs/resolution-and-extraction.md](docs/resolution-and-extraction.md) — local-first cascade, builtins, `mandoc`/roff extractors & `--help` security model
- [docs/storage-and-corpus.md](docs/storage-and-corpus.md) — zero-daemon split storage, flat JSON cache & read-only SQLite corpus packs
- [docs/rendering.md](docs/rendering.md) — Unicode diagram geometry, footnote fallback, `plain`/`json` formats & performance budgets

## Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## License

Licensed under the [MIT License](LICENSE).
