# Contributing to `explainshell-cli`

Thank you for contributing! Whether you are fixing a manpage parser edge case, adding a shell quirk, or improving the docs, this guide covers the workflow and conventions.

## Development setup

- **Rust:** 1.88 or newer (required by `brush-parser 0.5`).
- **Optional:** `mandoc` (to test the primary local manpage renderer alongside the pure-Rust roff fallback) and `cargo-insta` (for reviewing snapshot updates).

Clone, build, and run:

```sh
git clone https://github.com/NatumeMituan/explainshell-cli.git
cd explainshell-cli
cargo build
cargo run -- --offline "ls -la | wc -l"
```

## Checks before submitting

Run the same checks that CI enforces on every push and pull request:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

If you changed doc comments, also verify rustdoc builds cleanly:

```sh
RUSTDOCFLAGS=-Dwarnings cargo doc --no-deps
```

To inspect recall benchmark numbers:

```sh
cargo test --test recall_benchmark -- --nocapture
```

See [Testing](docs/developer/testing.md) for details on unit tests, `insta` snapshots, fixtures, and CI workflows.

## Project map

- [Architecture & design](docs/developer/architecture.md) — pipeline, crate layout, and data model
- [Parsing & matching](docs/developer/parsing-and-matching.md) — `brush-parser`, flag clustering, wrappers, command quirks
- [Resolution & extraction](docs/developer/resolution-and-extraction.md) — OS-aware cascade, builtins, `mandoc`/roff, `--help` security model
- [Storage & corpus packs](docs/developer/storage-and-corpus.md) — flat JSON caches, SQLite schema, build/fetch/install
- [Rendering](docs/developer/rendering.md) — diagram layout, footnotes, `plain`, and `json`
- [Extending](docs/developer/extending.md) — step-by-step recipes for common changes

## Commit style

The repository follows [Conventional Commits](https://www.conventionalcommits.org/):

- `feat:` — new user-facing features (e.g., `feat: add OS-aware remote manpage fetch`)
- `fix:` — bug fixes
- `docs:` — documentation-only changes
- `chore:` — tooling, CI, dependencies, and maintenance
- `test:` — test additions or updates

## Keeping docs in sync

When your change affects behavior or interfaces, update the matching documentation at the same time.

Consider `docs/`, `README.md`, `CONTRIBUTING.md`, `man/explain.1.in`, CLI help,
Rust doc comments, and examples.

| Change type | Update these docs |
|---|---|
| CLI flag or subcommand | CLI help, [`docs/user/cli-reference.md`](docs/user/cli-reference.md), [`man/explain.1.in`](man/explain.1.in), and [`README.md`](README.md) if prominent |
| `config.toml` key or env var | [`docs/user/configuration.md`](docs/user/configuration.md), [`man/explain.1.in`](man/explain.1.in), and [`docs/developer/storage-and-corpus.md`](docs/developer/storage-and-corpus.md) |
| JSON output schema / `SpanKind` / `SourceProvenance` / hints | [`docs/user/json-output.md`](docs/user/json-output.md), [`docs/user/usage.md`](docs/user/usage.md), [`docs/developer/architecture.md`](docs/developer/architecture.md) |
| Resolution cascade / `--os` target / `--help` security rules | [`docs/user/doc-sources-and-corpus-packs.md`](docs/user/doc-sources-and-corpus-packs.md), [`docs/developer/resolution-and-extraction.md`](docs/developer/resolution-and-extraction.md) |
| Corpus schema / cache format / build or fetch pipeline | [`docs/developer/storage-and-corpus.md`](docs/developer/storage-and-corpus.md), [`docs/user/doc-sources-and-corpus-packs.md`](docs/user/doc-sources-and-corpus-packs.md) |
| Wrapper command or quirk rule | [`docs/developer/parsing-and-matching.md`](docs/developer/parsing-and-matching.md) |
| Rendering layout, thresholds, or colors | [`docs/developer/rendering.md`](docs/developer/rendering.md), [`docs/user/usage.md`](docs/user/usage.md) |
| `OUTPUT_SCHEMA_VERSION` or `CORPUS_SCHEMA_VERSION` | [`docs/developer/extending.md`](docs/developer/extending.md), [`docs/user/json-output.md`](docs/user/json-output.md) (if output schema changed) |

## PR checklist

- [ ] Changes stay focused and follow existing repository style.
- [ ] `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` pass.
- [ ] New behavior is covered by unit tests, CLI integration tests, or snapshots (see [Testing](docs/developer/testing.md)).
- [ ] Relevant user and developer docs are updated per the table above.
- [ ] Any new output examples in docs come verbatim from running `explain` or from `tests/snapshots/*.snap`.
- [ ] No live network calls are added to automated tests.

## License

By contributing, you agree that your contributions will be licensed under the [MIT License](LICENSE).
