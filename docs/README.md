# Documentation

Documentation for `explainshell-cli` is split into two guides: the **User guide** focuses on installing, running, configuring, and scripting `explain` without requiring knowledge of the Rust codebase, while the **Developer guide** documents the architecture, internals, test suite, and recipes for extending the project.

## User guide

I'm a user and I want to…

| Task | Page |
|---|---|
| Install `explain`, set up shell completions or the man page, upgrade, or uninstall | [Installation](user/installation.md) |
| Explain a command, choose an output format, and read diagrams/badges | [Usage](user/usage.md) |
| Look up a specific flag, subcommand, `--os` alias, or exit code | [CLI reference](user/cli-reference.md) |
| Set defaults in `config.toml`, see file locations, or manage the cache | [Configuration](user/configuration.md) |
| Understand where docs come from, query another OS, work offline, or manage corpus packs | [Documentation sources & corpus packs](user/doc-sources-and-corpus-packs.md) |
| Parse `--format json` in scripts, editor plugins, or `jq` | [JSON output](user/json-output.md) |
| Fix `[unmatched]` tokens, flag-order issues, config errors, or syntax errors | [Troubleshooting & FAQ](user/troubleshooting.md) |

## Developer guide

I'm a developer and I want to…

| Task | Page |
|---|---|
| Understand the end-to-end architecture, crate layout, data model, and where to start reading | [Architecture](developer/architecture.md) |
| Deep-dive into `brush-parser`, segment grouping, flag clustering, wrappers, and command quirks | [Parsing & matching](developer/parsing-and-matching.md) |
| Deep-dive into the resolution cascade, hints, builtins, `mandoc`/roff, and `--help` security | [Resolution & extraction](developer/resolution-and-extraction.md) |
| Deep-dive into flat JSON caches, `manifest.json`, and read-only SQLite corpus packs | [Storage & corpus packs](developer/storage-and-corpus.md) |
| Deep-dive into diagram geometry, footnotes, `plain`/`json` rendering, and edge cases | [Rendering](developer/rendering.md) |
| Run tests, add fixtures, update `insta` snapshots, or check the recall benchmark and CI | [Testing](developer/testing.md) |
| Cut a release, run the local macOS fallback, or configure the Homebrew tap | [Releasing](developer/releasing.md) |
| Add a wrapper, quirk, builtin, `--os` target, provenance variant, flag, or config key | [Extending](developer/extending.md) |
| Learn the contribution workflow, commit style, PR checklist, and docs-sync table | [Contributing](../CONTRIBUTING.md) |
