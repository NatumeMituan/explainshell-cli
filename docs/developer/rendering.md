[Docs home](../README.md) › Developer guide › Rendering

# Rendering, Performance & Edge Cases

This document covers terminal format selection, the Unicode connector diagram layout algorithm, `plain` and `json` renderers, latency targets, and edge-case handling.

---

## 1. Format & Color Selection (`src/render/mod.rs`)

- **Width detection:** `--width <N>` (clamped `.max(20)`) → `ioctl(TIOCGWINSZ)` (returns `ws.ws_col as usize` when `> 0`, not clamped to `20`) → `$COLUMNS` (clamped `.max(20)`) → fallback `100`.
- **Color policy:** `--color always` forces ANSI, `--color never` disables it, `--color auto` enables ANSI only when stdout is a TTY and `std::env::var_os("NO_COLOR").is_none()` (any set value, including `NO_COLOR=""`, disables color).
- **Format (`--format auto`):** selects `diagram` when stdout is a TTY, `width >= 50`, and `input.lines().count() <= 3`; otherwise selects `plain`.
- **Diagram fallback:** inside `render_diagram`, explicit `--format diagram` also falls back to `plain` when `width < 50` or `input.split('\n').count() > 3`. (Note: a 3-line input ending in a trailing `\n` passes `effective_format`'s `.lines().count()` check and then degrades to `plain` in `render_diagram`.)

---

## 2. Unicode Connector Diagram (`src/render/diagram.rs`)

All horizontal coordinates are computed in terminal display columns via `unicode-width` (never byte length or `.chars().count()`), keeping connectors aligned across CJK characters, combining marks, and emoji.

### Layout Algorithm
1. **Collapse grouped spans:** Adjacent spans sharing a `group_id` (such as `-f` + `app.tgz` or `-C` + `/opt`) merge into a single `DisplayUnit` bracketed contiguously from flag start to argument end.
2. **Token line:** Prints the raw input line verbatim, optionally tinted by `SpanKind`:
   - `Command | Subcommand` → cyan bold
   - `ShortFlag | LongFlag` → green
   - `Operator | Redirection` → yellow
   - `EnvAssignment` → magenta
   - `Unmatched` → red underlined
   - Others → unstyled
3. **Bracket row** (styled `.dimmed()` when colored):
   - Width `1` → `│` (stem at `col_start`; width `0` emits nothing)
   - Width `2` → `└┤` (stem at `col_end - 1`)
   - Width `>= 3` → `└─...─┬─...─┘` (stem at `(col_start + col_end - 1) / 2`)
4. **Right-to-left non-crossing stems:** Iterates units in reverse order so the rightmost stem terminates first (`└─ <text>`). Active stems to its left emit vertical `│` pass-through bars. Because stems terminate strictly right-to-left, **lines never cross**.
5. **Word wrapping & badge placement:**
   - `desc_col = max_stem_col + 3`.
   - `max_label_len` is computed from `u.label` (`summary`) even when `opts.full` is true.
   - `desired_badge_col = desc_col + max_label_len + 3`. If `desired_badge_col + max_badge_len <= opts.width`, `align_badges = true`: `wrap_limit = max_label_len.max(24)` and the final wrapped line pads to `desired_badge_col` (minimum 2 spaces). Otherwise (`align_badges = false`), `wrap_limit = opts.width.saturating_sub(desc_col).max(32)` and `  {badge}` is appended on the final line if it fits, or placed on a following guttered line.
   - Badge colors (`colorize_badge`): `Unmatched` red, `[corpus:` yellow, `[remote man:` cyan, `[local --help:` blue, others dimmed.
   - Continuation lines emit `{cont_gutter}  ` aligned beneath the first text character (`stem_col + 3`).
   - With `--full`, `ExplainedSpan.description` is rendered instead of `summary` in inline mode.
6. **Hints:** Appends `hint: <message>` and optional `      Re-run with: <suggested_command>` lines at the bottom.

### Width-Adaptive Degradation
- **Inline mode:** Default when display units do not overlap, `cmd_width + 4 <= width`, and `opts.width.saturating_sub(rightmost_stem + 3) >= 32`.
- **Footnote mode:** Triggered when inline mode does not fit. Prints a numbered anchor row beneath the command line (skipping anchors that collide at the same `stem_col`), a blank line, and entries formatted as `  [{:>2}] <token padded to max_tok_w.min(20)>  <summary>` with `[<provenance>]` placed on a following 7-space-indented line when it doesn't fit. Footnote mode does not word-wrap `<summary>` and ignores `--full`.
- **Plain fallback:** Used when `width < 50` or `input.split('\n').count() > 3`.

### Real Examples

Cross-OS corpus fallback (from `tests/snapshots/snapshots__systemctl_pipeline_120.snap`, test fixture corpus `ubuntu-24.04` at width 120):

```text
systemctl restart nginx && journalctl -u nginx -f
└───┬───┘ └──┬──┘ └─┬─┘ └┤ └───┬────┘ └──┬───┘ └┤
    │        │      │    │     │         │      └─ Show only the most recent journal entries and continuously print new
    │        │      │    │     │         │         entries  [corpus: ubuntu-24.04 · journalctl(1)]
    │        │      │    │     │         └─ Show messages for the specified systemd unit (nginx)
    │        │      │    │     │            [corpus: ubuntu-24.04 · journalctl(1)]
    │        │      │    │     └─ query the systemd journal  [corpus: ubuntu-24.04 · journalctl(1)]
    │        │      │    └─ run next command only if previous command succeeds (exit 0)  [shell: &&]
    │        │      └─ operand (nginx) for systemctl  [corpus: ubuntu-24.04 · systemctl(1)]
    │        └─ operand (restart) for systemctl  [corpus: ubuntu-24.04 · systemctl(1)]
    └─ control the systemd system and service manager  [corpus: ubuntu-24.04 · systemctl(1)]
```

Wide-character CJK alignment (from `tests/snapshots/snapshots__grep_cjk_diagram_100.snap`, test fixture corpus `ubuntu-24.04` at width 100):

```text
grep -rn 日本語 src/
└┬─┘  ││ └─┬──┘ └┬─┘
 │    ││   │     └─ operand (src/) for grep  [corpus: ubuntu-24.04 · grep(1)]
 │    ││   └─ operand (日本語) for grep  [corpus: ubuntu-24.04 · grep(1)]
 │    │└─ Prefix each line of output with the 1-based line number  [corpus: ubuntu-24.04 · grep(1)]
 │    └─ Read all files under each directory recursively  [corpus: ubuntu-24.04 · grep(1)]
 └─ print lines that match patterns  [corpus: ubuntu-24.04 · grep(1)]
```

Footnote mode on a complex wrapper command (from `tests/snapshots/snapshots__complex_find_footnote_80.snap`, test fixture corpus `ubuntu-24.04` at width 80):

```text
FOO=1 sudo -u www-data find /var/log -name '*.log' -exec rm -f {} + 2>/dev/null
  1    2        3       4      5           6         7    8  9  1011     12

  [ 1] FOO=1          set environment variable FOO for this command
       [shell: grammar]
  [ 2] sudo           execute a command as another user
       [corpus: ubuntu-24.04 · sudo(8)]
  [ 3] -u www-data    Run the command as a user other than the default target user (www-data)
       [corpus: ubuntu-24.04 · sudo(8)]
  [ 4] find           walk a file hierarchy  [corpus: ubuntu-24.04 · find(1)]
  [ 5] /var/log       operand (/var/log) for find
       [corpus: ubuntu-24.04 · find(1)]
  [ 6] -name '*.log'  match filename against shell wildcard pattern
       [corpus: ubuntu-24.04 · find(1)]
  [ 7] -exec          execute command for each matched file (end with ; or +)
       [corpus: ubuntu-24.04 · find(1)]
  [ 8] rm             remove files or directories
       [corpus: ubuntu-24.04 · rm(1)]
  [ 9] -f             ignore nonexistent files and arguments, never prompt
       [corpus: ubuntu-24.04 · rm(1)]
  [10] {}             replaced with matched pathname(s)
       [corpus: ubuntu-24.04 · find(1)]
  [11] +              batch matched paths into one invocation
       [corpus: ubuntu-24.04 · find(1)]
  [12] 2>/dev/null    redirect stderr to /dev/null (discard error output)
       [shell: grammar]
```

---

## 3. Plain Renderer (`src/render/plain.rs`)

Prints `{input}\n\n`, collapses adjacent spans sharing `group_id` (joining text with `' '`, prepending `'-'` for `ShortFlag` if needed), caps token alignment at `max_tok_w.min(24)` and description alignment at `max_desc_w.min(52)`, prepends `"  ".repeat(item.depth)` (note: does not subtract `2 * depth` from `tok_pad`), ignores `--full`, and appends `hint:` and `      Re-run with: <suggested>` lines.

Color differences from `diagram.rs`: `plain.rs` leaves `EnvAssignment` unstyled, renders `Unmatched` red without underline, and renders `[local --help:` dimmed rather than blue.

Real output (from `tests/snapshots/snapshots__tar_plain.snap`, test fixture corpus `ubuntu-24.04`):

```text
tar -xzf app.tgz -C /opt

  tar         manipulate tape archives                              [corpus: ubuntu-24.04 · tar(1)]
  -x          Extract to disk from the archive                      [corpus: ubuntu-24.04 · tar(1)]
  -z          Filter the archive through gzip                       [corpus: ubuntu-24.04 · tar(1)]
  -f app.tgz  Read the archive from or write the archive to the specified file (app.tgz)  [corpus: ubuntu-24.04 · tar(1)]
  -C /opt     Change to directory before processing remaining files (/opt)  [corpus: ubuntu-24.04 · tar(1)]
```

---

## 4. JSON Renderer (`src/render/json.rs`)

Calls `serde_json::to_string_pretty(explanation)` plus a trailing newline (`OUTPUT_SCHEMA_VERSION = 1`). See the complete schema reference and real payload in [`docs/user/json-output.md`](../user/json-output.md).

---

## 5. Performance Targets & Edge Cases

### Latency Targets (design goals)

| Scenario | Target | Mechanism |
|---|---|---|
| Startup + CLI parse | `<5 ms` | Native Rust binary, no VM. |
| Warm local command | `<15 ms` | Reads 1–3 flat JSON cache files; SQLite only opened if an unmatched flag triggers OS-mismatch hint checking. |
| Cold local manpage | `<60 ms` | One-time extraction per file `(mtime_unix_ns, size_bytes)`, then cached. |
| Corpus fallback lookup | `<2 ms` | Indexed read-only SQLite query + single-row zstd decode. |
| `corpus build` (20k pages) | `<30 s` | Parallel `rayon` extraction + single-transaction writes. |

### Edge Cases

| Case | Handling |
|---|---|
| Wide UTF-8 / CJK / emoji | Connector layout uses `unicode-width` display columns while JSON retains exact UTF-8 `ByteSpan`s. |
| Multi-line input & heredocs | Sequential diagrams up to 3 lines; automatic `plain` fallback when `> 3` lines. |
| `.so` manpage redirects & cycles | Resolved locally with `MAX_SO_DEPTH = 4` and cycle detection (remote Ubuntu follows up to depth `2`). |
| Shell syntax errors | Exit code `2` with caret marker pointing to the failing line/column. |
| Missing docs | Renders `[unmatched]` + `try_target_os` hint on host OS (or `offline_mode` when `--os <other> --offline`); exits `0`. |
| Hanging or noisy `--help` probe | Process-group `SIGKILL` at `500 ms`, `512 KiB` cap per stream, lossy UTF-8 decode. |
| Concurrent invocations | Atomic temp+rename writes for local and remote JSON caches; read-only SQLite corpus handles. |

## See also

- [Architecture](architecture.md) — system overview and core data model
- [Usage](../user/usage.md) — user-facing explanation of formats and badges
- [JSON output](../user/json-output.md) — complete `schema_version: 1` reference
- [Testing](testing.md) — snapshot testing with `insta`
