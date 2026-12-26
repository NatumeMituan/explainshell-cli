[Docs home](../README.md) › Developer guide › Testing

# Testing

The repository runs unit tests, `insta` snapshot tests, isolated end-to-end CLI integration tests, and a 55-command recall/latency benchmark—all without network access.

## Running the test suite

```sh
# Run all tests
cargo test

# Run a single test by name
cargo test parses_target_os_aliases

# Run a specific integration test binary
cargo test --test snapshots
cargo test --test cli_integration
cargo test --test recall_benchmark -- --nocapture
```

> Pass `-- --nocapture` to `recall_benchmark` to see the printed match count, percentage, and elapsed time.

## Test suites

| Suite | Location | What it covers |
|---|---|---|
| **Unit tests** | `#[cfg(test)]` modules across `src/` | `builtins`, `model`, `parser`, `resolver`, `remote`, `matcher/{rules,mod}`, `extractor/{mod,roff,help}`, `storage/{local_cache,corpus}`, `render/diagram`. |
| **Snapshot tests** | [`tests/snapshots.rs`](../../tests/snapshots.rs) & `tests/snapshots/` | Builds an isolated `ubuntu-24.04` SQLite corpus from `tests/fixtures/` and asserts 8 `insta` snapshots: `tar` (widths 80, 100, `plain`), `systemctl` pipeline (120), `grep` CJK (100), complex `find -exec` footnote (80), `git commit` (`plain`), and `sed` JSON (`schema_version: 1`). |
| **CLI integration** | [`tests/cli_integration.rs`](../../tests/cli_integration.rs) | Runs the compiled `explain` binary with isolated temp `XDG_CONFIG_HOME` / `XDG_CACHE_HOME` / `XDG_DATA_HOME`: corpus lifecycle & `os_mismatch` hint, cache write/clear + stdin + `--`, syntax error exit code `2`, `.db.zst` install with `.sha256` verification, `zsh` completions, `manpage` output & self-hosting `explain(1)` resolution (both `mandoc` and pure-Rust roff), `corpus rebuild` (`--all` and `[outdated]` lifecycle), legacy schema v1 pack reads & rebuild error, `try_target_os` hint, `--os <other>` skipping local docs, and (on macOS only, `#[cfg(target_os = "macos")]`) `--os macos` matching default behavior. |
| **Recall benchmark** | [`tests/recall_benchmark.rs`](../../tests/recall_benchmark.rs) | Runs 55 real-world commands against the fixture corpus + builtins + quirks, asserting `recall >= 85.0%` and total runtime `< 5 s`. |

## Fixtures (`tests/fixtures/`)

`tests/fixtures/` holds 18 real-style manpages under `man1/` and `man8/` so tests stay deterministic and completely offline:

- `man1/`: `chmod.1`, `dd.1`, `env.1`, `find.1`, `git-commit.1`, `grep.1`, `head.1`, `journalctl.1`, `ls.1`, `mkdir.1`, `rm.1`, `sed.1`, `sh.1`, `systemctl.1`, `tar.1`, `timeout.1`, `wc.1`
- `man8/`: `sudo.8`

To add a fixture:
1. Place the minimal roff file in `tests/fixtures/man<section>/<name>.<section>`.
2. Keep it concise (only the `NAME`, `SYNOPSIS`, and relevant `OPTIONS` needed for tests).
3. Reference it from `tests/snapshots.rs`, `tests/cli_integration.rs`, or `tests/recall_benchmark.rs`.

## Updating `insta` snapshots

When an intentional rendering or matching change alters snapshot output:

```sh
# Option 1: Using cargo-insta (install once via `cargo install cargo-insta`)
cargo test --test snapshots
cargo insta review

# Option 2: Without cargo-insta
INSTA_UPDATE=always cargo test --test snapshots
git diff tests/snapshots/
```

Always inspect the diff carefully before accepting updated snapshots—especially connector column alignment, CJK spacing, and JSON field names.

## CI workflows

Both workflows use Node 24-native actions (`@v6`) and run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test`:

| Workflow | Runner | Triggers |
|---|---|---|
| [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml) | `ubuntu-latest` | Every `push` to `main` and every `pull_request`. |
| [`.github/workflows/ci-macos.yml`](../../.github/workflows/ci-macos.yml) | `macos-latest` | Manual `workflow_dispatch` and `v*` tag pushes. |

Note that `explicit_host_os_matches_default_behavior` in `tests/cli_integration.rs` is gated behind `#[cfg(target_os = "macos")]`, so macOS runs one extra test compared to Linux CI.

## See also

- [Architecture](architecture.md) — crate layout and data model
- [Rendering](rendering.md) — snapshot examples and layout invariants
- [Contributing](../../CONTRIBUTING.md) — PR checklist and docs-sync table
