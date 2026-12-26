# Parsing & Matching

← Back to [DESIGN.md](../DESIGN.md)

This document details how raw command strings are tokenized, validated, unwrapped across compound commands, and matched to extracted option definitions.

---

## 1. Tokenization & Grammar Validation (`src/parser.rs`)

`explainshell-cli` uses [`brush-parser`](https://crates.io/crates/brush-parser) (`0.5`) in two steps:

1. **`tokenize_str(input)`** emits every operator and word token with an exact `SourceSpan` (`start.byte_offset`..`end.byte_offset`) in the original UTF-8 input. Using token locations guarantees exact byte spans for redirections and operators (in `brush-parser 0.5`, `ast::IoRedirect::location()` is not populated).
2. **`parse_tokens(&tokens, &ParserOptions::default())`** validates full POSIX/Bash syntax. On failure, `SyntaxError` records the failing line and column, prints a caret diagnostic, and exits with code `2`.

### Segment Grouping

Converted tokens are grouped into four segment types:

- **`Segment::Command(SimpleCommandSpan)`:** leading `KEY=VAL` environment assignments, command/argument words, and inline/trailing redirections attached to that command, plus nesting `depth`.
- **`Segment::Operator(ParsedToken)`:** `|`, `|&`, `&&`, `||`, `;`, `&`, and leading pipeline negation `!`.
- **`Segment::Redirection(ParsedToken)`:** standalone redirections not attached to a command. Adjacent numeric file descriptors (e.g., `2` immediately before `>/dev/null`) are folded into one redirection token (`2>/dev/null`).
- **`Segment::Keyword(ParsedToken)`:** grouping delimiters `(`, `)`, `{`, `}` and shell reserved keywords (`if`, `then`, `elif`, `else`, `fi`, `for`, `in`, `do`, `done`, `while`, `until`, `case`, `esac`, `select`, `function`, `coproc`).

### Process Substitution Merging

`brush-parser`'s tokenizer splits `<(ls a)` into adjacent operator tokens (`<`, `(`, words, `)`). When `<` or `>` is immediately followed (zero whitespace) by `(`, `group_segments` balances nested parentheses and merges the entire `<(...)` or `>(...)` expression into a single word token preserving its exact outer `ByteSpan`.

### Nested String Reparsing

For `sh -c '...'` / `bash -c '...'` / `zsh -c '...'`, `parse_nested_command_line(inner, base_offset, depth)` re-runs tokenization and grammar validation on the unquoted literal inner string and shifts every resulting `ByteSpan` by `base_offset` so connectors align directly under the outer command line.

---

## 2. Option & Argument Matching (`src/matcher/mod.rs`)

For each `SimpleCommandSpan`:

1. **Leading environment assignments** (`FOO=1`) emit `SpanKind::EnvAssignment` attributed to `[shell: grammar]`.
2. **Redirections** (`2>/dev/null`, `2>&1`, `>>out.log`, `<<<str`) emit `SpanKind::Redirection` via `builtins::explain_redirection`, attributed to `[shell: grammar]`.
3. **Command & subcommand prefix:** Resolves the command (plus up to 2 subcommand words) via `Resolver::resolve_with_subcommands` (Section 3).
4. **End-of-options sentinel (`--`):** Marks `--` as `SpanKind::Operator` and treats all subsequent tokens as `SpanKind::Positional`.
5. **Long flags (`--flag`, `--flag=value`):** Splits on the first `=`. If `=value` is omitted and either the command's `OptionSpec.arg_cardinality` is `Required` or the active wrapper declares `flag_takes_arg`, the next token is consumed as `SpanKind::FlagArgument` sharing the same `group_id`.
6. **Short flag clustering (`-xzf`, `-C/opt`, `-f app.tgz`):** Iterates character-by-character over the cluster:
   - Zero-arg flags emit individual 1-byte `ShortFlag` spans so `-x` and `-z` receive separate vertical stems.
   - Required-arg flags consume either the remaining characters in the same token (`-C/opt`) or the next token (`-f app.tgz`), sharing one `group_id` so the diagram draws a single bracket spanning both flag and argument.
   - Optional-arg flags avoid greedily consuming separate following tokens.
7. **Command & process substitutions:** Tokens matching `$(...)`, `` `...` ``, `<(...)`, or `>(...)` emit `SpanKind::Substitution` with `[shell: grammar]` provenance and a summary naming the inner command.
8. **Positionals & unmatched tokens:** Remaining non-flag words emit `SpanKind::Positional` attributed to the owning command. Unknown flags emit `SpanKind::Unmatched` with `[unmatched]` provenance and trigger OS-mismatch hint checks when the command itself resolved locally.

---

## 3. Multi-Level Subcommand Resolution

To support tools such as `git`, `docker`, `kubectl`, `cargo`, and `gh` without blindly probing `--help` on arbitrary positional arguments (like `grep pattern`), `resolve_with_subcommands`:

1. Collects up to two leading non-flag identifier words (no `/`, `.`, or `=`).
2. Checks longest hyphenated documentation first (`git-commit`, `docker-compose-up`) in local `man`, then installed corpus packs.
3. Otherwise resolves the base command and probes `<cmd> <sub1> --help` (and `<cmd> <sub1> <sub2> --help`) **only** when the parent `ParsedDoc.subcommands` explicitly lists that subcommand name.

---

## 4. Compound Wrapper Unwrapping (`src/matcher/wrappers.rs`)

When matching a wrapper command below `MAX_RECURSION_DEPTH` (`4`), the first non-flag token after wrapper flags and mandatory leading positionals starts a recursive `match_simple_command` call at `depth + 1`.

| Wrapper | Unwrapping Behavior |
|---|---|
| `env` | Consumes `env` flags (`-u`, `-C`, `-S`, `-i`, …) and inline `KEY=VAL` assignments, then matches the wrapped command. |
| `sudo` / `doas` | Consumes wrapper flags (`-u`, `-g`, `-h`, `-p`, `-r`, `-t`, `-U`, `-C`, `-D`, …) and their args, then matches the wrapped command. |
| `time`, `nice`, `nohup`, `command`, `builtin`, `exec` | Consumes wrapper flags (e.g. `nice -n`, `exec -a`), then matches the wrapped command. |
| `timeout` | Consumes flags (`-s`, `-k`) plus 1 mandatory positional (`<DURATION>`), then matches the wrapped command. |
| `watch` | Consumes flags (`-n`), then matches the wrapped command. |
| `xargs` | Consumes flags (`-I`, `-L`, `-l`, `-n`, `-P`, `-s`, `-d`, `-a`, `-E`, `-J`, …), then matches the trailing command template. |
| `find` | Matches `find` primaries until `-exec`, `-execdir`, `-ok`, or `-okdir`; slices up to `;` or `+`, recursively matches the inner command while passing `find`'s resolved `SourceProvenance` so `{}` and `+`/`;` inherit `find`'s exact source, then resumes `find` after the terminator. |
| `sh` / `bash` / `zsh` / `dash` / `ksh -c` | Recursively parses literal quoted command string after `-c` with shifted `ByteSpan`s. |

---

## 5. Curated Command Quirks (`src/matcher/rules.rs`)

A small rule table handles historic CLI conventions that generic flag parsing cannot infer from option headers alone:

| Command | Rule |
|---|---|
| `find` | Recognizes single-dash multi-character primaries (`-name`, `-iname`, `-path`, `-regex`, `-type`, `-mtime`, `-mmin`, `-size`, `-perm`, `-user`, `-group`, `-maxdepth`, `-mindepth`, `-empty`, `-delete`, `-print`, `-print0`, `-ls`, `-prune`, `-xdev`, `-exec`, `-execdir`, `-ok`, `-okdir`, …) and their argument counts. |
| `tar` | Detects legacy un-dashed action clusters (`tar xzf app.tgz`) and routes them through short-flag clustering. |
| `dd` | Parses `if=`, `of=`, `bs=`, `ibs=`, `obs=`, `count=`, `skip=`, `seek=`, `conv=`, `status=`, `iflag=`, `oflag=` key-value operands. |
| `ps` | Recognizes BSD un-dashed clusters (`aux`, `ef`, `ax`, `au`, `ux`, `alx`, `auxww`). |
| `chmod` | Explains octal (`755`, `0644`) and symbolic (`u+x`, `a-w`, `go=r`) mode expressions. |
