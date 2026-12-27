[Docs home](../README.md) › User guide › JSON output

# JSON output

Pass `--format json` to emit a pretty-printed, machine-readable JSON document describing every token, its source attribution, and any hints.

```sh
explain --format json "tar -xzf app.tgz -C /opt"
```

## Schema version

Every payload includes `"schema_version": 1`. The project's intent is to increment `schema_version` for breaking structural changes while allowing additive fields under the same version. Consumers should check `schema_version` before parsing.

## Top-level object (`Explanation`)

| Field | Type | Description |
|---|---|---|
| `schema_version` | integer | Output format version (currently `1`). |
| `input` | string | The exact input command string passed to `explain`. |
| `spans` | array of [`ExplainedSpan`](#span-object-explainedspan) | Ordered list of explained spans covering tokens in `input`. |
| `hints` | array of [`Hint`](#hint-object-hint) | Non-fatal diagnostics (empty array when none apply). |

## Span object (`ExplainedSpan`)

| Field | Type | Description |
|---|---|---|
| `span` | `{ "start": integer, "end": integer }` | Half-open UTF-8 **byte offsets** `[start, end)` into `input`. |
| `text` | string | Text of the matched token (or single flag letter inside a cluster like `x` in `-xzf`). |
| `kind` | string (`SpanKind`) | Classification of the token (see table below). |
| `summary` | string | Concise single-line explanation. |
| `description` | string or `null` | Full explanation when available (for example, full man-page option text); `null` for operands/arguments without a separate extended description. |
| `source` | object (`SourceProvenance`) | Tagged object identifying where the explanation came from (see below). |
| `group_id` | integer or `null` | Spans belonging to the same flag + argument pair share the same numeric `group_id`. |
| `depth` | integer | Nesting depth (`0` for top-level commands, incremented when unwrapping wrappers such as `sudo`, `find -exec`, or `sh -c`). |

### Byte-offset semantics

`span.start` and `span.end` are **0-based UTF-8 byte offsets**, not character counts or terminal display columns. For ASCII text they match character indices; for multi-byte UTF-8 (such as CJK characters or emoji), slice `input` by bytes rather than code points.

### `kind` values (`SpanKind`)

Serialized in `snake_case`:

| Value | Meaning |
|---|---|
| `command` | Primary command name (e.g., `tar`, `grep`, `systemctl`). |
| `subcommand` | Subcommand word resolved with its parent (e.g., `commit` in `git commit`). |
| `short_flag` | Single-letter flag (e.g., `-x`, `z` in `-xzf`, `-C`). |
| `long_flag` | Double-dash flag (e.g., `--in-place`, `--force`). |
| `flag_argument` | Value consumed by a preceding flag (e.g., `app.tgz` for `-f`, `/opt` for `-C`). |
| `positional` | Positional operand or argument. |
| `env_assignment` | Leading `KEY=VAL` environment assignment before a command. |
| `redirection` | Shell redirection token (e.g., `2>/dev/null`, `>>out.log`). |
| `operator` | Shell operator (e.g., `\|`, `&&`, `\|\|`, `;`, `--`), reserved keyword (`if`, `then`, `fi`, …), or grouping delimiter (`(`, `)`, `{`, `}`). |
| `substitution` | Command or process substitution (`$(...)`, `` `...` ``, `<(...)`, `>(...)`). |
| `wrapper_keyword` | Reserved in the schema; not currently emitted (keywords are reported as `operator`). |
| `unmatched` | Token for which no documentation was found. |

### `source` variants (`SourceProvenance`)

Internally tagged by a `"kind"` field in `snake_case`:

| `kind` | Additional fields | Description |
|---|---|---|
| `shell_grammar` | `topic` (string) | Shell operator, keyword, redirection, env assignment, or substitution. |
| `shell_builtin` | `shell` (string), `name` (string) | Embedded POSIX, Bash, Zsh, or Fish shell builtin. |
| `local_man` | `page` (string), `section` (integer), `path` (string), `os_label` (string) | Man page extracted from the local machine. Note that `os_label` retains the full label (e.g., `"macOS 27"`) even though terminal badges shorten it to `macOS`. |
| `local_help` | `command_path` (array of strings), `binary_path` (string), `os_label` (string) | Output extracted from sandboxed `--help` probing. |
| `corpus` | `pack` (string), `page` (string), `section` (integer), `os_label` (string) | Entry loaded from an offline SQLite corpus pack. |
| `remote_man` | `os` (string), `page` (string), `section` (integer), `url` (string) | Man page fetched on demand from an official upstream server (or its remote cache). |
| `unmatched` | *(none)* | No documentation matched this token. |

## Hint object (`Hint`)

| Field | Type | Description |
|---|---|---|
| `code` | string | Machine-readable hint identifier (see below). |
| `message` | string | Human-readable explanation of the hint. |
| `suggested_command` | string or `null` | Optional follow-up `explain` command the user can run. |

### Hint codes

| `code` | When it is emitted |
|---|---|
| `os_mismatch` | A command resolved locally, one or more flags were unmatched, and an installed corpus pack defines the missing flag. |
| `shell_mismatch` | A command resolved as an embedded shell builtin, one or more flags were unmatched, and another shell dialect's builtin defines the missing flag. |
| `try_target_os` | A command was not found on the host OS; suggests re-running with `--os`. |
| `offline_mode` | `--os <other>` was requested with `--offline` and the command was not found in installed corpus packs or the remote cache. |

## Real example

Captured on macOS (`explain --offline --help-fallback never --format json "tar -xzf app.tgz -C /opt"`):

```json
{
  "schema_version": 1,
  "input": "tar -xzf app.tgz -C /opt",
  "spans": [
    {
      "span": {
        "start": 0,
        "end": 3
      },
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
      "span": {
        "start": 5,
        "end": 6
      },
      "text": "x",
      "kind": "short_flag",
      "summary": "Extract to disk from the archive",
      "description": "Extract to disk from the archive. If a file with the same name appears more than once in the archive, each copy will be extracted, with later copies overwriting (replacing) earlier copies. The long option form is",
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
      "span": {
        "start": 6,
        "end": 7
      },
      "text": "z",
      "kind": "short_flag",
      "summary": "(c mode only) Compress the resulting archive with gzip(1)",
      "description": "(c mode only) Compress the resulting archive with gzip(1).  In extract or list modes, this option is ignored.  Note that this tar implementation recognizes gzip compression automatically when reading archives.",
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
      "span": {
        "start": 7,
        "end": 8
      },
      "text": "f",
      "kind": "short_flag",
      "summary": "Read the archive from or write the archive to the specified file (app.tgz)",
      "description": "Read the archive from or write the archive to the specified file.  The filename can be - for standard input or standard output.  The default varies by system; on FreeBSD, the default is /dev/sa0; on Linux, the default is /dev/st0.",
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
      "span": {
        "start": 9,
        "end": 16
      },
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
    },
    {
      "span": {
        "start": 17,
        "end": 19
      },
      "text": "-C",
      "kind": "short_flag",
      "summary": "In c and r mode, this changes the directory before adding the following files (/opt)",
      "description": "In c and r mode, this changes the directory before adding the following files.  In x mode, change directories after opening the archive but before extracting entries from the archive.",
      "source": {
        "kind": "local_man",
        "page": "tar",
        "section": 1,
        "path": "/usr/share/man/man1/bsdtar.1",
        "os_label": "macOS 27"
      },
      "group_id": 2,
      "depth": 0
    },
    {
      "span": {
        "start": 20,
        "end": 24
      },
      "text": "/opt",
      "kind": "flag_argument",
      "summary": "argument for -C",
      "description": null,
      "source": {
        "kind": "local_man",
        "page": "tar",
        "section": 1,
        "path": "/usr/share/man/man1/bsdtar.1",
        "os_label": "macOS 27"
      },
      "group_id": 2,
      "depth": 0
    }
  ],
  "hints": []
}
```

## `jq` recipes

List every unmatched token:

```sh
explain --format json "systemctl restart nginx" | jq -r '.spans[] | select(.source.kind == "unmatched") | .text'
```

Print a compact token → summary table with source kinds:

```sh
explain --format json "tar -xzf app.tgz -C /opt" | jq -r '.spans[] | "\(.text)\t[\(.source.kind)]\t\(.summary)"'
```

Check whether any `os_mismatch` hints were emitted:

```sh
explain --format json "sed --in-place 's/a/b/' file.txt" | jq '.hints[] | select(.code == "os_mismatch")'
```

## See also

- [Usage](usage.md) — terminal formats and provenance badges
- [CLI reference](cli-reference.md) — all flags and exit codes
- [Architecture](../developer/architecture.md) — internal data model (`src/model.rs`)
