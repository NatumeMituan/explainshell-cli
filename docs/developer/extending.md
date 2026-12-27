[Docs home](../README.md) › Developer guide › Extending

# Extending `explainshell-cli`

Step-by-step recipes for the most common changes, with the exact files to edit, tests to add, and docs to update.

## Add a wrapper command

Wrappers are commands that take a nested command after their own flags (like `sudo`, `env`, `timeout`, `xargs`).

1. Add a variant to `WrapperKind` in [`src/matcher/wrappers.rs`](../../src/matcher/wrappers.rs).
2. Match the command name in `WrapperKind::from_command_name`.
3. List flags that consume a separate argument in `WrapperKind::flag_takes_arg`.
4. Return the number of mandatory positional operands before the wrapped command in `WrapperKind::leading_positionals` (for example, `1` for `timeout <DURATION>`).
5. Note: `WrapperKind::flag_takes_arg` is consulted only when the wrapped command's `ParsedDoc` defines the option. If the wrapper has special syntax beyond flags + positionals (like `find -exec` or `sh -c`), handle it explicitly in [`src/matcher/mod.rs`](../../src/matcher/mod.rs).

- **Tests to add:** Add a unit test in `src/matcher/mod.rs` (or a command to `tests/recall_benchmark.rs`) verifying depth increments and wrapped command matching.
- **Docs to update:** [`parsing-and-matching.md`](parsing-and-matching.md) §4.

## Add a command quirk rule

Quirks cover legacy CLI syntax that generic option extraction cannot infer (like `find` single-dash primaries, `tar xzf`, `dd if=`, `ps aux`, `chmod u+x`).

1. Add a helper function in [`src/matcher/rules.rs`](../../src/matcher/rules.rs) returning concise explanation text (and argument count if needed).
2. Wire it into `match_simple_command` in [`src/matcher/mod.rs`](../../src/matcher/mod.rs), checking whether the rule should respect `!end_of_options` (after `--`).
3. Reuse `cmd_source` provenance (or the doc's `OptionSpec` provenance when available) and pair flag + argument spans with a shared `group_id`.

- **Tests to add:** Add assertions to `recognizes_quirks` in `src/matcher/rules.rs` and, if appropriate, a case in `tests/recall_benchmark.rs`.
- **Docs to update:** [`parsing-and-matching.md`](parsing-and-matching.md) §5.

## Add or modify a shell builtin, operator, keyword, or redirection

All embedded shell documentation lives in [`data/shell_builtins.json`](../../data/shell_builtins.json) and is loaded once via `include_str!` in [`src/builtins.rs`](../../src/builtins.rs).

1. Edit `data/shell_builtins.json`:
   - `operators`: map from operator token to summary.
   - `redirections`: map from exact redirection string to summary (generic fd patterns live in `builtins::explain_redirection`).
   - `keywords`: map from reserved word to summary.
   - `builtins`: array of `{ name, shell, summary, options: [{ short, long, arg, cardinality, summary }] }`, indexed by `(ShellDialect, name)` (`posix`, `bash`, `zsh`, `fish`) and resolved via `lookup_builtin_for_shell`.
2. If you add a new generic redirection syntax (not just an exact lookup), update `explain_redirection` in `src/builtins.rs` (and `is_redir_operator` in `src/parser.rs` if `brush-parser` emits it as an operator).
3. If you add a reserved keyword, `src/parser.rs` automatically picks it up via `builtins::lookup_keyword`.

- **Tests to add:** Add assertions in `src/builtins.rs` tests (and `tests/recall_benchmark.rs` if relevant).
- **Docs to update:** [`resolution-and-extraction.md`](resolution-and-extraction.md) §2 (update counts/lists).

## Add a new `--os` target

1. Add a variant to `TargetOs` in [`src/remote.rs`](../../src/remote.rs).
2. Update all methods on `TargetOs`:
   - `parse` — canonical name and aliases (lowercase).
   - `detect_host` — map `/etc/os-release` `ID=` or `#[cfg(target_os = ...)]`.
   - `id` — canonical lowercase ID (used for remote cache directory and corpus pack prefix matching).
   - `label` — human-readable label.
   - `default_alternative` — what `try_target_os` suggests when unmatched.
   - `all_names` — comma-separated list shown in help/error messages.
3. Add a fetcher function in `src/remote.rs` and dispatch to it from `fetch_manpage_sections`.
4. Decide whether `corpus fetch --all` supports the new OS (otherwise leave the Ubuntu-only guard in `fetch_corpus_pack`).
5. Update the `--os` help string on `Cli::os` and `CorpusAction::Fetch::os` in [`src/cli.rs`](../../src/cli.rs).

- **Tests to add:** Extend `parses_target_os_aliases` and add a response parser test in `src/remote.rs` (avoid live network calls in tests).
- **Docs to update:** [`docs/user/cli-reference.md`](../user/cli-reference.md), [`docs/user/doc-sources-and-corpus-packs.md`](../user/doc-sources-and-corpus-packs.md), [`resolution-and-extraction.md`](resolution-and-extraction.md) §1, and `README.md` if prominent.

## Add a `SourceProvenance` variant or `SpanKind`

1. Add the variant in [`src/model.rs`](../../src/model.rs).
2. For `SourceProvenance`, update `display_badge` (and `is_local_doc` if it represents local host documentation).
3. Update badge/token coloring in [`src/render/diagram.rs`](../../src/render/diagram.rs) and [`src/render/plain.rs`](../../src/render/plain.rs).
4. Evaluate whether adding/changing the variant is a breaking change to JSON consumers (see versioning below).

- **Tests to add:** Extend `provenance_badge_formatting` in `src/model.rs` and verify any affected snapshots.
- **Docs to update:** [`docs/user/json-output.md`](../user/json-output.md), [`docs/user/usage.md`](../user/usage.md), [`architecture.md`](architecture.md) §4, and [`rendering.md`](rendering.md) (if colors change).

## Add a CLI flag or `config.toml` key

1. Add the flag field to `Cli` (or a `Commands` / `CorpusAction` / `CacheAction` variant) in [`src/cli.rs`](../../src/cli.rs).
   - Keep `global = true` only for flags meant to work across subcommands, and keep in mind `trailing_var_arg = true` on `Cli::args` means users must pass global flags before the command string.
2. For a config key, add a field to `AppConfig` in `src/cli.rs` (with `Option<T>` or `#[serde(default)]` so existing config files remain valid) and add an `effective_*` helper that prefers the CLI flag over config over built-in default.
3. Wire the flag/config value in [`src/main.rs`](../../src/main.rs) into `ResolveContext`, `RenderOptions`, or the subcommand handler.

- **Tests to add:** Add a CLI integration test in `tests/cli_integration.rs` (using isolated temp `XDG_*` directories) or unit tests in `src/cli.rs`.
- **Docs to update:** [`docs/user/cli-reference.md`](../user/cli-reference.md), [`docs/user/configuration.md`](../user/configuration.md) (for config keys), and `README.md` if prominent.

## When to bump version constants (`src/model.rs`)

| Constant | Current | Bump when… | Effect |
|---|---|---|---|
| `EXTRACTOR_FINGERPRINT` | *(computed by `build.rs`)* | Automatic — 16-char SHA-256 of `src/extractor/*.rs`. No manual bump needed. | Sweeps `local/` and `remote/parsed/` caches on mismatch (reparsing remote entries from `remote/raw/`); marks older corpus packs `[outdated]` in `corpus list`/`info`. |
| `OUTPUT_SCHEMA_VERSION` | `1` | `--format json` makes a breaking structural change (renamed/removed field, changed type, incompatible enum semantics). | Emitted as `schema_version` in JSON output so downstream consumers can detect breaking changes. |
| `CORPUS_SCHEMA_VERSION` | `"2"` | SQLite corpus DDL (`metadata`, `manpages`, `mappings`, indexes) changes incompatibly. | Stored in corpus `metadata` table (`schema_version`). |

## See also

- [Architecture](architecture.md) — system overview and crate layout
- [Testing](testing.md) — running tests and updating snapshots
- [Contributing](../../CONTRIBUTING.md) — checks, commit style, and docs-sync checklist
