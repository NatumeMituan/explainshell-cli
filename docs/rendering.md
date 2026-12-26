# Rendering, Performance & Edge Cases

← Back to [DESIGN.md](../DESIGN.md)

This document covers terminal format selection, the Unicode connector diagram layout algorithm, `plain` and `json` renderers, latency budgets, and edge-case handling.

---

## 1. Format & Color Selection (`src/render/mod.rs`)

- **Width detection:** `--width <N>` override → `ioctl(TIOCGWINSZ)` → `$COLUMNS` → fallback `100` (minimum `20`).
- **Color policy:** `--color always` forces ANSI, `--color never` disables it, `--color auto` enables ANSI only when stdout is a TTY and `NO_COLOR` is unset.
- **Format (`--format auto`):** selects `diagram` when stdout is a TTY, width ≥ `50`, and the command has ≤ `3` lines; otherwise selects `plain`.

---

## 2. Unicode Connector Diagram (`src/render/diagram.rs`)

All horizontal coordinates are computed in terminal display columns via `unicode-width` (never byte length or `.chars().count()`), keeping connectors aligned across CJK characters, combining marks, and emoji.

### Layout Algorithm
1. **Collapse grouped spans:** Adjacent spans sharing a `group_id` (such as `-f` + `app.tgz` or `-C` + `/opt`) merge into a single `DisplayUnit` bracketed contiguously from flag start to argument end.
2. **Token line:** Prints the raw input line verbatim, optionally tinted by `SpanKind` (commands/subcommands cyan bold, flags green, operators/redirections yellow, env assignments magenta, unmatched red underlined).
3. **Bracket row:**
   - Width `1` → `│` (stem at `col_start`)
   - Width `2` → `└┤` (stem at `col_end - 1`)
   - Width `≥ 3` → `└─...─┬─...─┘` (stem at `(col_start + col_end - 1) / 2`)
4. **Right-to-left non-crossing stems:** Iterates units in reverse order so the rightmost stem terminates first (`└─ <text>`). Active stems to its left emit vertical `│` pass-through bars. Because stems terminate strictly right-to-left, **lines never cross**.
5. **Word wrapping & badge placement:** Descriptions wrap on word boundaries preserving left-hand `│` gutters aligned beneath the first text character (`stem_col + 3`). The `[provenance]` badge is placed on the **final** wrapped line (right-aligned when width permits, or on a following guttered line if narrow) so wrapped sentences are never split by metadata. With `--full`, `OptionSpec.description` is rendered instead of `summary`.

### Width-Adaptive Degradation
- **Inline mode:** Default when display units do not overlap, `cmd_width + 4 <= width`, and the rightmost stem leaves ≥ `32` columns for description text.
- **Footnote mode:** When inline connectors would crush descriptions on a wide command, emits numbered anchors beneath the command line followed by `[ 1] <token>  <summary>  [<provenance>]` entries.
- **Plain fallback:** Used automatically when width < `50` or input spans > `3` lines.

### Showcase Examples

Cross-OS corpus fallback with shell operator:

```text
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

Complex pipeline with environment assignment, wrapper unwrapping (`sudo`, `find -exec`), and redirection:

```text
FOO=1 sudo -u www-data find /var/log -name '*.log' -exec rm -f {} + 2>/dev/null
└─┬─┘ └┬─┘ └────┬────┘ └┬─┘ └──┬───┘ └─────┬─────┘ └─┬─┘ └┤ └┤ └┤ │ └────┬────┘
  │    │        │       │      │           │         │    │  │  │ │      └─ redirect stderr to /dev/null                    [shell: grammar]
  │    │        │       │      │           │         │    │  │  │ └─ batch matched paths into one invocation                [local man: find(1) · macOS]
  │    │        │       │      │           │         │    │  │  └─ replaced with matched pathname(s)                        [local man: find(1) · macOS]
  │    │        │       │      │           │         │    │  └─ ignore nonexistent files, never prompt                      [local man: rm(1) · macOS]
  │    │        │       │      │           │         │    └─ remove directory entries                                       [local man: rm(1) · macOS]
  │    │        │       │      │           │         └─ execute command for each matched file                               [local man: find(1) · macOS]
  │    │        │       │      │           └─ match filename against shell pattern                                          [local man: find(1) · macOS]
  │    │        │       │      └─ starting directory to traverse                                                            [local man: find(1) · macOS]
  │    │        │       └─ walk a file hierarchy                                                                            [local man: find(1) · macOS]
  │    │        └─ run command as specified user (www-data)                                                                 [local man: sudo(8) · macOS]
  │    └─ execute a command as another user                                                                                 [local man: sudo(8) · macOS]
  └─ set environment variable FOO for this command                                                                          [shell: grammar]
```

---

## 3. Plain Renderer (`src/render/plain.rs`)

Collapses grouped flag + argument spans (displaying `-f app.tgz`, `-C /opt`, `-m 'initial'`), indents nested `depth` spans, aligns descriptions and `[provenance]` badges, and appends `hint:` lines below the output:

```text
tar -xzf app.tgz -C /opt

  tar         manipulate tape archives                     [local man: tar(1) · macOS]
  -x          extract files from an archive                [local man: tar(1) · macOS]
  -z          filter the archive through gzip              [local man: tar(1) · macOS]
  -f app.tgz  read/write archive file (app.tgz)            [local man: tar(1) · macOS]
  -C /opt     change directory before unpacking            [local man: tar(1) · macOS]
```

---

## 4. JSON Renderer (`src/render/json.rs`)

Pretty-prints the versioned `Explanation` payload (`schema_version: 1`) for scripts, editor plugins, and tooling:

```json
{
  "schema_version": 1,
  "input": "tar -xzf app.tgz -C /opt",
  "spans": [
    {
      "span": { "start": 0, "end": 3 },
      "text": "tar",
      "kind": "command",
      "summary": "manipulate tape archives",
      "description": "manipulate tape archives",
      "source": {
        "kind": "local_man",
        "page": "tar",
        "section": 1,
        "path": "/usr/share/man/man1/bsdtar.1",
        "os_label": "macOS 27"
      },
      "group_id": null,
      "depth": 0
    },
    {
      "span": { "start": 7, "end": 8 },
      "text": "f",
      "kind": "short_flag",
      "summary": "Read the archive from or write the archive to the specified file (app.tgz)",
      "description": "Read the archive from or write the archive to the specified file.",
      "source": {
        "kind": "local_man",
        "page": "tar",
        "section": 1,
        "path": "/usr/share/man/man1/bsdtar.1",
        "os_label": "macOS 27"
      },
      "group_id": 1,
      "depth": 0
    },
    {
      "span": { "start": 9, "end": 16 },
      "text": "app.tgz",
      "kind": "flag_argument",
      "summary": "argument for -f",
      "description": null,
      "source": {
        "kind": "local_man",
        "page": "tar",
        "section": 1,
        "path": "/usr/share/man/man1/bsdtar.1",
        "os_label": "macOS 27"
      },
      "group_id": 1,
      "depth": 0
    }
  ],
  "hints": []
}
```

---

## 5. Performance Budgets & Edge Cases

### Latency Targets

| Scenario | Target | Mechanism |
|---|---|---|
| Startup + CLI parse | `<5 ms` | Native Rust binary, no VM. |
| Warm local command | `<15 ms` | Reads 1–3 flat JSON cache files; SQLite never opened. |
| Cold local manpage | `<60 ms` | One-time extraction per file `(mtime, size)`, then cached. |
| Corpus fallback lookup | `<2 ms` | Indexed read-only SQLite query + single-row zstd decode. |
| `corpus build` (20k pages) | `<30 s` | Parallel `rayon` extraction + single-transaction writes. |

### Edge Cases

| Case | Handling |
|---|---|
| Wide UTF-8 / CJK / emoji | Connector layout uses `unicode-width` display columns while JSON retains exact UTF-8 `ByteSpan`s. |
| Multi-line input & heredocs | Sequential diagrams up to 3 lines; automatic `plain` fallback when > 3 lines. |
| `.so` manpage redirects & cycles | Resolved relative to man root with max depth `4` and cycle detection. |
| Shell syntax errors | Exit code `2` with caret marker pointing to the failing line/column. |
| Missing docs, no corpus installed | Renders `[unmatched]` + `missing_corpus` hint; exits `0`. |
| Hanging or noisy `--help` probe | Process-group `SIGKILL` at `500 ms`, `512 KiB` cap per stream, lossy UTF-8 decode. |
| Concurrent invocations | Atomic temp+rename writes for local JSON cache; read-only SQLite corpus handles. |
