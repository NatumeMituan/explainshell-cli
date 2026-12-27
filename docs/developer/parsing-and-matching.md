[Docs home](../README.md) › Developer guide › Parsing & matching

# Parsing & Matching

This document details how raw command strings are tokenized, validated, unwrapped across compound commands, and matched to extracted option definitions.

---

## 1. Tokenization & Grammar Validation (`src/parser.rs`)

`explainshell-cli` uses [`brush-parser`](https://crates.io/crates/brush-parser) (`0.5`, resolved `0.5.0`) in two steps:

1. **`tokenize_str(input)`** emits every operator and word token with an exact `SourceSpan` (`start.byte_offset..end.byte_offset`) in the original UTF-8 input. Using token locations guarantees exact byte spans for redirections and operators (in `brush-parser 0.5`, `ast::IoRedirect::location()` is not populated). Empty or whitespace-only input returns an empty `ParsedInput` immediately without invoking `brush-parser`.
2. **`parse_tokens(&tokens, &ParserOptions::default())`** validates full POSIX/Bash syntax. On failure, `SyntaxError` records the failing line and column (`1, 1` when `tokenize_str` fails or `ParseError::Tokenizing` lacks a position; `1, input.len().max(1)` for other `ParseError` variants) and formats a caret diagnostic. `src/main.rs` prints it to stderr and exits with code `2`.

`convert_tokens` drops zero-length tokens (`start == end`) and newline operators (`is_operator && raw_text == "\n"`).

### Segment Grouping

Converted tokens are grouped into four segment types:

- **`Segment::Command(SimpleCommandSpan)`:** leading `KEY=VAL` environment assignments, command/argument words, and inline/trailing redirections attached to that command, plus nesting `depth`.
- **`Segment::Operator(ParsedToken)`:** `|`, `|&`, `&&`, `||`, `;`, `&`, leading pipeline negation `!` (only at command start: `cur_words.is_empty() && cur_env.is_empty()`), and any other non-redirection, non-grouping operator (e.g., `;;`).
- **`Segment::Redirection(ParsedToken)`:** both command-attached and standalone redirections. Adjacent numeric file descriptors (a word of `<= 2` ASCII digits immediately before the operator, e.g., `2` before `>/dev/null`) are folded into one token, and the immediately following non-operator target word is consumed into the same token. Recognized operators (`is_redir_operator`): `>`, `>>`, `<`, `<>`, `>|`, `>&`, `<&`, `&>`, `&>>`, `<<<`, `<<`, `<<-`.
- **`Segment::Keyword(ParsedToken)`:** grouping delimiters `(`, `)`, `{`, `}` (anywhere) and shell reserved words from `data/shell_builtins.json` (only at command start: `cur_words.is_empty() && cur_env.is_empty()`).

### Process Substitution Merging

`brush-parser`'s tokenizer splits `<(ls a)` into adjacent operator tokens (`<`, `(`, words, `)`). When `<` or `>` is immediately followed (zero whitespace) by `(`, `group_segments` balances nested parentheses and merges the entire `<(...)` or `>(...)` expression into a single word token preserving its exact outer `ByteSpan`. Any whitespace gap between merged inner tokens is padded with spaces.

### Nested String Reparsing

For `sh`, `bash`, `zsh`, `dash`, or `ksh` with an exact `-c` token followed by a command string (while `cmd.depth < MAX_RECURSION_DEPTH`, which is `4`), `strip_outer_quotes_with_offset` removes at most one outer layer of `'...'` or `"..."` (base offset `+1` or `+0`). `parse_nested_command_line(inner, base_offset, depth)` re-runs tokenization and grammar validation on the inner string and shifts every resulting `ByteSpan` by `base_offset` so connectors align directly under the outer command line. Tokens before `-c` are emitted as `SpanKind::ShortFlag` (`"shell option ({})"`), trailing arguments after the `-c` string (e.g., `$0`, `$1`) are ignored, and if nested parsing returns `None` it silently falls back to non-nested matching.

---

## 2. Option & Argument Matching (`src/matcher/mod.rs`)

Top-level segments are handled in `match_input`:

- **`Segment::Operator`:** emits `SpanKind::Operator` with `SourceProvenance::ShellGrammar { topic: tok.text }`.
- **`Segment::Keyword`:** emits `SpanKind::Operator` with `SourceProvenance::ShellGrammar { topic: "grammar" }`.
- **`Segment::Redirection`:** emits `SpanKind::Redirection` via `builtins::explain_redirection`, attributed to `[shell: grammar]`.
- **`Segment::Command(SimpleCommandSpan)`:** handled by `match_simple_command`:
  1. **Leading environment assignments** (`FOO=1`) emit `SpanKind::EnvAssignment` attributed to `[shell: grammar]`.
  2. **Command-attached redirections** emit `SpanKind::Redirection` via `builtins::explain_redirection`, attributed to `[shell: grammar]`.
  3. **Command & subcommand prefix:** Resolves the command (plus up to 2 subcommand words) via `Resolver::resolve_with_subcommands` (Section 3). Emits `SpanKind::Subcommand` if `consumed_sub_count > 0`, else `SpanKind::Command`, spanning from command start to the end of the last consumed subcommand. Unmatched commands call `maybe_add_unmatched_command_hint`.
  4. **End-of-options sentinel (`--`):** Marks `--` as `SpanKind::Operator` and sets `end_of_options = true`. Standard flag parsing stops, though `find -exec` delimiters (`{}`, `;`, `+`), `dd` `key=value` operands (`SpanKind::LongFlag`), substitutions (`SpanKind::Substitution`), and `chmod` modes (`SpanKind::Positional`) still match after `--`.
  5. **Long flags (`--flag`, `--flag=value`):** Splits on the first `=`. Inline `--flag=value` emits a single `LongFlag` span with `(value)` appended via `decorate_arg_summary`. Otherwise, if the command defines the `OptionSpec` and either `arg_cardinality` is `Required` or the active wrapper declares `flag_takes_arg`, the next token is consumed as `SpanKind::FlagArgument` sharing the same `group_id`. (If the command has no doc or lacks the flag, it emits `SpanKind::Unmatched` and does **not** consume the next token—even if the active wrapper lists the flag.)
  6. **Short flag clustering (`-xzf`, `-C/opt`, `-f app.tgz`):** Iterates character-by-character over the cluster (bare `"-"` falls through to positional):
     - A standalone single short flag (e.g., `-x`) includes its leading `-` (2 bytes for ASCII); individual letters inside multi-char clusters or un-dashed `tar`/`ps` clusters (`prefix_offset == 0`) emit 1-character spans.
     - Required-arg flags consume either the remaining characters in the same token (`-C/opt`) or the next token (`-f app.tgz`), sharing one `group_id` so the diagram draws a single bracket spanning both flag and argument.
     - `ArgCardinality::Optional` sets `needs_arg = false`, so optional-arg flags neither consume attached same-token characters nor following separate tokens (unless `wrapper.flag_takes_arg` is true).
     - As with long flags, `wrapper.flag_takes_arg` is only checked when the command's `OptionSpec` exists.
  7. **Command & process substitutions:** Checked against the **raw** `tok.text` (so double-quoted `"$(...)"` does not match). Tokens matching `$(...)`, `` `...` ``, `<(...)`, or `>(...)` emit `SpanKind::Substitution` with `[shell: grammar]` provenance and a summary containing the inner string.
  8. **Positionals & unmatched tokens:** Remaining non-flag words emit `SpanKind::Positional` attributed to the owning command (or `SpanKind::Unmatched` / `SourceProvenance::Unmatched` with `"argument ({tok_text})"` if the command itself has no doc). Unknown flags emit `SpanKind::Unmatched` with `[unmatched]` provenance. When the command resolved from a local doc (`LocalMan` or `LocalHelp`) and any flag was unmatched, `maybe_add_os_mismatch_hints` checks installed corpus packs. When the command resolved from an embedded shell builtin (`SourceProvenance::ShellBuiltin`) and any flag was unmatched, `maybe_add_shell_mismatch_hints` checks other shell dialects.

---

## 3. Multi-Level Subcommand Resolution (`src/resolver.rs`)

To support tools such as `git`, `docker`, `kubectl`, `cargo`, and `gh` without blindly probing `--help` on arbitrary positional arguments (like `grep pattern`) or firing speculative remote lookups for local commands (like `fd fish`), `resolve_with_subcommands` runs a strict tier-by-tier cascade:

1. Collects up to two leading non-flag words, stopping at the first token that is empty, starts with `-`, contains `/`, `.`, or `=`, or contains any character outside `[A-Za-z0-9_-]`.
2. Evaluates each enabled tier in order, checking longest hyphenated documentation (`base-sub1-sub2`, then `base-sub1`) before the base command within that tier, and stops as soon as the base command resolves:
   - **Embedded builtins** (when `source_mode != Corpus && target_matches_host()`), zero I/O.
   - **Local docs** (when `source_mode != Corpus && target_matches_host()`): hyphenated local `man`, then base local `man`/`--help`, and—only when the parent `ParsedDoc.subcommands` explicitly lists that subcommand name—nested `<cmd> <sub1> --help` (and `<cmd> <sub1> <sub2> --help`).
   - **Installed corpus packs** (when `source_mode != Local`): hyphenated corpus entry, then base corpus entry.
   - **Remote cache / upstream fetch** (when `source_mode != Local && (!target_matches_host() || source_mode == Auto)`): hyphenated remote entry, then base remote entry (respecting 24-hour confirmed-miss negative cache entries under `remote/misses/`).
   - **Embedded builtins fallback** (when targeting another OS or `--source corpus`).

---

## 4. Compound Wrapper Unwrapping (`src/matcher/wrappers.rs`)

When matching a wrapper command with `cmd.depth < MAX_RECURSION_DEPTH` (`4`, allowing depths `0..=4`), the first non-flag token (or `--` / bare `-`) after wrapper flags and mandatory leading positionals starts a recursive `match_simple_command` call at `depth + 1`.

| Wrapper | `flag_takes_arg` | Leading Positionals & Notes |
|---|---|---|
| `env` | `-u`, `-C`, `-S`, `--unset`, `--chdir`, `--split-string` | `0`. Also consumes inline `KEY=VAL` assignments before the wrapped command. |
| `sudo` | `-u`, `-g`, `-h`, `-p`, `-r`, `-t`, `-U`, `-C`, `-D`, `--user`, `--group`, `--host`, `--prompt`, `--chdir` | `0`. |
| `doas` | `-u`, `-C` | `0`. |
| `time`, `nohup`, `command`, `builtin` | *(none)* | `0`. |
| `nice` | `-n`, `--adjustment` | `0`. |
| `exec` | `-a` | `0`. |
| `timeout` | `-s`, `-k`, `--signal`, `--kill-after` | `1` (`<DURATION>`). |
| `watch` | `-n`, `--interval` | `0`. |
| `xargs` | `-I`, `-L`, `-l`, `-n`, `-P`, `-s`, `-d`, `-a`, `-E`, `-J`, `--replace`, `--max-lines`, `--max-args`, `--max-procs`, `--delimiter`, `--arg-file`, `--eof` | `0`. |
| `find` *(handled in `matcher/mod.rs`, not `WrapperKind`)* | *(uses `rules::find_primary`)* | Triggers on `-exec`, `-execdir`, `-ok`, `-okdir`; slices to `;` or `+` (or end of words), recursively matches the inner command while passing `find`'s resolved `SourceProvenance` so `{}` (`Positional`) and `;`/`+` (`Operator`) inherit `find`'s source, then resumes `find` after the terminator. |
| `sh`, `bash`, `zsh`, `dash`, `ksh` (`ShellDashC`) | *(handled separately in `matcher/mod.rs`)* | Reparses literal quoted command string after `-c` with shifted `ByteSpan`s. Note: `WrapperKind::ShellDashC::flag_takes_arg` defines `-c`/`-o`/`+o`, which is currently unused because `matcher/mod.rs` filters out `ShellDashC` before generic wrapper unwrapping. |

---

## 5. Curated Command Quirks (`src/matcher/rules.rs`)

A small rule table handles historic CLI conventions that generic flag parsing cannot infer from option headers alone:

| Command | Rule |
|---|---|
| `find` | Recognizes 1-arg primaries (`-name`, `-iname`, `-path`, `-wholename`, `-ipath`, `-regex`, `-type`, `-mtime`, `-mmin`, `-atime`, `-ctime`, `-newer`, `-size`, `-perm`, `-user`, `-group`, `-maxdepth`, `-mindepth`, `-inum`, `-links`) and 0-arg primaries (`-empty`, `-delete`, `-print`, `-print0`, `-ls`, `-prune`, `-depth`, `-follow`, `-xdev`, `-mount`, `-not`, `-and`, `-a`, `-or`, `-o`, `-exec`, `-execdir`, `-ok`, `-okdir`). Emitted as `SpanKind::LongFlag` (plus `FlagArgument` sharing `group_id` for 1-arg primaries); skipped after `--`. |
| `tar` | Only at token index `i == 1`: detects un-dashed action clusters (non-empty, no leading `-`, length `<= 8`, all ASCII alphabetic, containing at least one of `x`, `c`, `t`, `r`, `u`) and routes them through short-flag clustering with `prefix_offset = 0`. |
| `dd` | Parses exact 12 `key=value` operands (`if`, `of`, `bs`, `ibs`, `obs`, `count`, `skip`, `seek`, `conv`, `status`, `oflag`, `iflag`), emitted as `SpanKind::LongFlag` (not gated on `!end_of_options`). |
| `ps` | Only at token index `i == 1`: recognizes exact BSD un-dashed clusters `aux`, `ef`, `ax`, `au`, `ux`, `alx`, `auxww`, routed through short-flag clustering with `prefix_offset = 0`. |
| `chmod` | Any token not starting with `-` (not gated on `!end_of_options`): explains 3–4 digit octal modes (`0..=7`) and symbolic `[ugoa]*[+-=][rwxXst,ugo+-=]+` expressions as `SpanKind::Positional`. |

## See also

- [Architecture](architecture.md) — system overview and core data model
- [Resolution & extraction](resolution-and-extraction.md) — how matched commands resolve documentation
- [Extending](extending.md) — recipes for adding wrappers, quirks, and builtins
