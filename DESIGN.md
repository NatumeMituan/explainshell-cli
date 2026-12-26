# `explainshell-cli` Design Document

**Status:** Draft v1  
**Target Language:** Rust  
**Binary Name:** `explainshell`  
**License (planned):** MIT / Apache-2.0

---

## 1. Overview & Motivation

`explainshell-cli` is a fast, offline-first terminal counterpart to [explainshell.com](https://explainshell.com/). Given a shell command line, it parses full POSIX/Bash syntax into an Abstract Syntax Tree (AST) with exact byte spans, resolves documentation for every command, flag, builtin, and shell operator, and renders a column-aligned Unicode connector diagram directly in the terminal (or plain text / JSON when piped or scripted).

Unlike a thin wrapper around the `explainshell.com` website, `explainshell-cli` is designed around four core principles:

1. **Local-first OS accuracy:** On macOS you usually run BSD `sed`, `tar`, and `date`; on Linux you usually run GNU coreutils. Explanations default to the exact manpages and binaries installed on your machine.
2. **Explicit source provenance:** Every matched token carries a structured `SourceProvenance` tag (for example `[local man: tar(1) · macOS]`, `[local --help: docker compose up]`, `[corpus: ubuntu-24.04 · systemctl(1)]`, or `[shell: &&]`). Users never have to guess whether a flag description matches their OS or came from a fallback pack.
3. **Zero-daemon embedded storage:** Local parse results are cached as flat JSON files. Optional offline distro manpage packs (used for cross-OS commands like `systemctl` or `iptables`) are stored as read-only SQLite `.db` files opened in-process only when needed and closed on exit—no background daemon, no open ports, and no idle memory usage.
4. **Independent corpus pipeline:** Missing-command fallback packs are built using our own manpage extractor from distribution manpage archives—never by querying or scraping `explainshell.com`.

---

## 2. Goals, Non-Goals & Design Principles

### Goals
- **Zero-setup first run:** Works immediately after installation using embedded shell docs and locally installed `man` pages.
- **Native CLI speed:** `<5 ms` process startup, `<15 ms` warm local lookup, `<60 ms` cold local manpage extraction, `<2 ms` indexed corpus lookup.
- **Real shell parsing:** Correctly handles quotes, escapes, pipelines (`|`), logical chains (`&&`, `||`), redirections (`2>/dev/null`, `2>&1`), environment prefixes (`FOO=1`), command/process substitutions (`$(...)`, `<(...)`), subshells, and wrapper commands (`sudo`, `env`, `xargs`, `find -exec`).
- **Modern CLI support:** Falls back to hardened, sandboxed `--help` extraction for subcommand-heavy tools (`docker compose up`, `kubectl`, `rg`, `gh`, `cargo`) that ship incomplete or missing manpages.
- **Cross-OS coverage:** Supports installing or locally building offline corpus packs (`explainshell corpus build` / `install`) with explicit provenance and OS-mismatch hints.
- **Composable outputs:** Renders Unicode box-drawing diagrams on TTYs, clean plain text in pipes or narrow terminals, and versioned JSON for scripts, editors, and tooling.

### Non-Goals (v1)
- **Interactive TUI** (scrolling/keyboard navigation over tokens) — tracked in Future Work.
- **Shell keybinding widgets** (`zsh`/`bash` buffer inspection plugins) — tracked in Future Work.
- **LLM-backed fallback explanations** — tracked in Future Work.
- **Remote API / `explainshell.com` scraping** — intentionally excluded to preserve offline reliability and independence.
- **Background daemons or indexing services** — strictly forbidden by design.

---

## 3. CLI Interface & Use Cases Showcase

### 3.1 Invocation Patterns

```sh
# 1. Single quoted string (recommended for pipes, redirections, and operators)
explainshell "tar -xzf app.tgz -C /opt"

# 2. Argument passthrough (convenient for simple commands without shell operators)
explainshell -- grep -rn "TODO" src/

# 3. Stdin (useful for scripts, long commands, or heredocs)
echo "systemctl restart nginx && journalctl -u nginx -f" | explainshell -
```

### 3.2 Global Flags

| Flag | Values | Default | Description |
|---|---|---|---|
| `--format` | `auto`, `diagram`, `plain`, `json` | `auto` | `auto` emits `diagram` on a TTY when width allows, else `plain`. |
| `--color` | `auto`, `always`, `never` | `auto` | ANSI styling control; respects the `NO_COLOR` environment variable. |
| `--width` | `<N>` | terminal width (fallback `100`) | Overrides target column width for diagram/plain layout. |
| `--source` | `auto`, `local`, `corpus` | `auto` | `auto` uses the full cascade; `local` disables corpus packs; `corpus` skips local docs. |
| `--corpus` | `<pack-name>` | configured order | Pins or prioritizes a specific installed corpus pack (e.g., `ubuntu-24.04`). |
| `--help-fallback` | `auto`, `always`, `never` | `auto` | Controls safe `--help` subprocess probing when local `man` is missing. |
| `--full` | flag | off | Prints full option descriptions instead of concise single-line summaries. |
| `--no-cache` | flag | off | Bypasses reading from the local JSON cache for this run. |

### 3.3 Management Subcommands

```sh
# Corpus pack management (offline SQLite .db files)
explainshell corpus build <path-to-manpages-dir-or-archive> --name <pack> [--os <label>] [--out <file>]
explainshell corpus install <pack> [--from <url-or-file>]
explainshell corpus list
explainshell corpus info <pack>
explainshell corpus remove <pack>

# Local JSON cache management
explainshell cache stats
explainshell cache clear
```

### 3.4 Use Cases Showcase

#### Example 1 — Everyday local command (zero setup, OS-accurate)

Demonstrates clustered short flags (`-xzf`), flag-with-argument pairing (`-f app.tgz`, `-C /opt`), non-crossing right-to-left stems, and explicit macOS provenance:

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

#### Example 2 — Cross-OS command & BSD vs. GNU comparison

On macOS, `systemctl` and `journalctl` have no local manpages, so lookup falls through cleanly to an installed offline corpus pack while shell operators come from embedded docs:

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

Users can also force a corpus pack explicitly to compare OS implementations:

```sh
$ explainshell --corpus ubuntu-24.04 "sed -i 's/foo/bar/g' file.txt"
```

And if a user forgets `--corpus` on macOS and runs `explainshell "sed --in-place 's/foo/bar/g' file.txt"`, the resolver marks `--in-place` unmatched locally and prints a targeted hint:

```text
hint: '--in-place' is not documented in local sed(1) (macOS), but is defined in corpus 'ubuntu-24.04'.
      Re-run with: explainshell --corpus ubuntu-24.04 "sed --in-place 's/foo/bar/g' file.txt"
```

#### Example 3 — Modern subcommand CLI (`--help` fallback)

Tools like `docker`, `kubectl`, `rg`, `gh`, and `cargo` often lack complete manpages for nested subcommands. After checking local `man`, the resolver invokes a hardened `--help` probe:

```text
$ explainshell "docker compose up -d --build"

docker compose up -d --build
└────────┬──────┘ └┤ └──┬──┘
         │         │    └─ build images before starting containers   [local --help: docker compose up]
         │         └─ detached mode: run containers in background    [local --help: docker compose up]
         └─ create and start containers                              [local --help: docker compose up]
```

#### Example 4 — Complex shell syntax & compound wrapper unwrapping

Environment prefixes, redirections, and wrappers (`sudo`, `find -exec`) are parsed as a single AST and recursively explained with per-segment provenance:

```text
$ explainshell "FOO=1 sudo -u www-data find /var/log -name '*.log' -exec rm -f {} + 2>/dev/null"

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

*(Note: when a command line exceeds terminal width, the diagram renderer automatically degrades to compact footnote mode or `plain` output—see Section 11.)*

---

## 4. System Architecture & Module Layout

### 4.1 Pipeline Overview

```mermaid
flowchart TD
    A["CLI Input (arg / -- / stdin)"] --> B["Shell Parser (brush-parser AST + SourceSpan)"]
    B --> C["Command & Wrapper Walker (env, sudo, xargs, find -exec)"]
    C --> D["Documentation Resolver"]

    D --> E["Embedded Shell Grammar & Builtins"]
    D --> F["Local JSON Cache (XDG_CACHE_HOME)"]
    D --> G["Local Manpage Extractor (mandoc / roff)"]
    D --> H["Sandboxed --help Extractor"]
    D --> I["Read-Only SQLite Corpus Packs (XDG_DATA_HOME)"]

    G -->|"write-through"| F
    H -->|"write-through"| F

    E --> J["ParsedDoc + SourceProvenance"]
    F --> J
    G --> J
    H --> J
    I --> J

    C --> K["Option & Argument Matcher (clustering, arity, quirks)"]
    J --> K
    K --> L["Explanation Model (spans, provenance, hints)"]

    L --> M["Diagram Renderer (Unicode + width fallback)"]
    L --> N["Plain Renderer"]
    L --> O["JSON Renderer (schema_version: 1)"]
```

### 4.2 Proposed Rust Crate Layout

```text
explainshell-cli/
├── Cargo.toml
├── src/
│   ├── main.rs                 # Entry point, exit codes, error formatting
│   ├── cli.rs                  # clap definitions, config loading, XDG paths
│   ├── model.rs                # Core data model (ByteSpan, SourceProvenance, ParsedDoc, Explanation)
│   ├── parser.rs               # brush-parser integration, AST normalization, span extraction
│   ├── builtins.rs             # Embedded POSIX/Bash grammar & builtin documentation
│   ├── resolver.rs             # Local-first cascade, provenance tracking, OS-mismatch hints
│   ├── extractor/
│   │   ├── mod.rs              # Shared extractor traits, decompression (.gz/.xz/.zst), summary trimmer
│   │   ├── mandoc.rs           # Primary structural manpage extractor via `mandoc`
│   │   ├── roff.rs             # Pure-Rust roff fallback (man/mdoc macros, .so redirects)
│   │   └── help.rs             # Hardened subprocess runner + GNU/clap/cobra/argparse parser
│   ├── matcher/
│   │   ├── mod.rs              # Flag clustering, long opts, `--` sentinel, positional matching
│   │   ├── rules.rs            # Per-command quirk handlers (tar, find, dd, chmod, ps)
│   │   └── wrappers.rs         # Wrapper unwrapping (sudo, env, xargs, timeout, find -exec, sh -c)
│   ├── storage/
│   │   ├── mod.rs              # Storage trait / shared cache key hashing
│   │   ├── local_cache.rs      # Flat JSON cache with atomic write-via-rename & mtime validation
│   │   └── corpus.rs           # Read-only rusqlite queries, corpus build/install/verify/list/remove
│   └── render/
│       ├── mod.rs              # Format selection (auto/diagram/plain/json) & color policy
│       ├── diagram.rs          # unicode-width layout, stem routing, wrapping, footnote fallback
│       ├── plain.rs            # Line-oriented output for pipes and narrow terminals
│       └── json.rs             # Versioned JSON serializer (schema_version: 1)
├── data/
│   └── shell_builtins.json     # Curated embedded POSIX/Bash grammar & builtin docs
└── tests/
    ├── fixtures/               # BSD/GNU manpages, --help samples, mini SQLite corpus
    ├── snapshots/              # insta visual & plain output snapshots (widths 80/100/120)
    └── cli_integration.rs      # End-to-end tests with isolated temp XDG directories
```

### 4.3 Key Crate Dependencies

| Responsibility | Crate | Rationale |
|---|---|---|
| Shell AST parser | `brush-parser` | Full POSIX/Bash grammar, exact `SourceSpan` byte offsets, oracle-tested against GNU Bash. |
| CLI parsing | `clap` (derive) | Ergonomic flags, subcommands, shell completion generation. |
| Corpus DB | `rusqlite` (`bundled`) | Real C SQLite compiled statically into the binary; zero runtime dependencies or daemon. |
| Compression | `zstd`, `flate2`, `xz2` | Decompress corpus blobs and `.gz`/`.xz`/`.zst` distro manpages. |
| Parallel corpus build | `rayon` | Saturates CPU cores during `explainshell corpus build` over 20k+ pages. |
| Serialization | `serde`, `serde_json`, `toml` | Local JSON cache, JSON output, optional `config.toml`. |
| Terminal layout | `unicode-width`, `owo-colors`, `anstyle` | Accurate East Asian / combining-char display widths and `NO_COLOR`-aware styling. |
| Snapshot testing | `insta` | Guards Unicode connector alignment across widths and fixtures. |

---

## 5. Core Data Model

All modules communicate through explicit, serializable types defined in `src/model.rs`. Every span maps back to byte offsets in the original raw command string so rendering never loses fidelity over UTF-8, quotes, or whitespace.

```rust
use serde::{Deserialize, Serialize};

/// Half-open byte range `[start, end)` into the original input command string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ByteSpan {
    pub start: usize,
    pub end: usize,
}

/// Explicit attribution attached to every resolved explanation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SourceProvenance {
    ShellGrammar {
        topic: String,
    },
    ShellBuiltin {
        shell: String, // e.g. "posix" | "bash"
        name: String,
    },
    LocalMan {
        page: String,
        section: u8,
        path: String,
        os_label: String, // e.g. "macOS 15" | "Ubuntu 24.04"
    },
    LocalHelp {
        command_path: Vec<String>, // e.g. ["docker", "compose", "up"]
        binary_path: String,
        os_label: String,
    },
    Corpus {
        pack: String, // e.g. "ubuntu-24.04"
        page: String,
        section: u8,
        os_label: String,
    },
    Unmatched,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArgCardinality {
    None,
    Required,
    Optional,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OptionSpec {
    pub short: Vec<String>,         // e.g. ["-f"]
    pub long: Vec<String>,          // e.g. ["--file"]
    pub arg_name: Option<String>,   // e.g. Some("ARCHIVE")
    pub arg_cardinality: ArgCardinality,
    pub summary: String,            // Concise single-line gloss (default display)
    pub description: String,        // Full extracted text (`--full`)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubcommandSpec {
    pub name: String,
    pub summary: String,
    pub doc_ref: Option<String>, // Optional hyphenated page, e.g. "git-commit"
}

/// Normalized documentation record shared across local cache, manpage, --help, and corpus.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedDoc {
    pub name: String,
    pub section: Option<u8>,
    pub aliases: Vec<String>,
    pub summary: String,
    pub synopsis: Option<String>,
    pub options: Vec<OptionSpec>,
    pub subcommands: Vec<SubcommandSpec>,
    pub provenance: SourceProvenance,
    pub extractor_version: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpanKind {
    Command,
    Subcommand,
    ShortFlag,
    LongFlag,
    FlagArgument,
    Positional,
    EnvAssignment,
    Redirection,
    Operator,
    Substitution,
    WrapperKeyword,
    Unmatched,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExplainedSpan {
    pub span: ByteSpan,
    pub text: String,
    pub kind: SpanKind,
    pub summary: String,
    pub description: Option<String>,
    pub source: SourceProvenance,
    pub group_id: Option<usize>, // Links flag + paired argument (e.g. `-f app.tgz`)
    pub depth: u8,               // Nesting level (0 = top-level, 1+ = inside wrapper or $(...))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hint {
    pub code: String,    // e.g. "os_mismatch" | "missing_corpus" | "help_probe_skipped"
    pub message: String,
    pub suggested_command: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Explanation {
    pub schema_version: u8, // Always 1 for v1 output
    pub input: String,
    pub spans: Vec<ExplainedSpan>,
    pub hints: Vec<Hint>,
}
```

---

## 6. Shell Parsing & Wrapper Unwrapping

### 6.1 AST Parsing with `brush-parser`

The raw command string is parsed via `brush-parser` (POSIX/Bash grammar) to produce an AST whose nodes retain exact `SourceSpan` byte offsets. The walker converts the AST into an ordered sequence of `CommandSegment` and `SyntaxToken` entries covering:

- **Pipelines & lists:** `|`, `|&`, `&&`, `||`, `;`, `&`
- **Redirections:** `>`, `>>`, `<`, `2>&1`, `2>/dev/null`, `&>`, `<<<` (here-strings), `<<EOF` (heredocs)
- **Environment assignments:** leading `KEY=VAL` tokens before a simple command
- **Substitutions:** `$(...)`, backticks `` `...` ``, `<(...)`, `>(...)` — inner command strings are recursively parsed at `depth + 1`
- **Grouping:** subshells `(...)`, brace groups `{ ...; }`, compound keywords (`if`/`then`/`fi`, `for`/`do`/`done`, `while`)
- **Parse errors:** never panic or silently truncate. Return a non-zero exit code (exit `2`) with a caret diagnostic pointing to the offending `SourceSpan` byte offset.

### 6.2 Compound Wrapper Registry

Many real-world commands wrap another command. Without unwrapping, `explainshell` would treat the inner command and all its flags as opaque positional arguments to the wrapper.

| Wrapper | Unwrapping Rule |
|---|---|
| `env` | Consume leading `env` flags (`-i`, `-u NAME`, `-C DIR`) and `KEY=VAL` assignments; parse the remainder as a new command. |
| `sudo` / `doas` | Consume wrapper flags (`-u`, `-g`, `-E`, `-H`, `-n`, `-s`, etc. and their args); parse the remainder as a new command. |
| `time`, `nice`, `nohup`, `command`, `builtin`, `exec` | Consume wrapper flags; parse the remainder as a new command. |
| `timeout` | Consume wrapper flags + `<DURATION>`; parse the remainder as a new command. |
| `watch` | Consume wrapper flags (`-n`, `-d`, etc.); parse remaining tokens (or recursively parse quoted string argument). |
| `xargs` | Consume `xargs` flags (`-0`, `-I {}`, `-n N`, `-P N`, `-r`); parse the trailing command template. |
| `find` | Match `find` primaries normally until `-exec`, `-execdir`, `-ok`, or `-okdir`; slice tokens up to terminating `;` or `+`, recursively match the inner command (explaining `{}` as the matched path placeholder), then resume `find` parsing after the terminator. |
| `sh -c` / `bash -c` / `zsh -c` | When the argument to `-c` is a literal quoted string, recursively invoke `brush-parser` on the inner string (mapping inner byte offsets back into the outer input). |

### 6.3 Multi-Level Subcommand Resolution

For tools like `git`, `docker`, `kubectl`, `cargo`, and `gh`, the command path grows segment by segment while tokens remain non-flag words matching a subcommand:

1. Check hyphenated local manpage: e.g., `git commit` → `git-commit(1)`, `docker compose up` → `docker-compose-up(1)`.
2. Check the parent `ParsedDoc.subcommands` list to verify whether the next token is a known subcommand (preventing `grep pattern` from probing `grep pattern --help`).
3. Probe safe `--help` for the verified subcommand path (e.g., `["docker", "compose", "up", "--help"]`) when permitted by `--help-fallback`.
4. Fall back to corpus pack lookup for the hyphenated name (e.g., `git-commit(1)`).

---

## 7. Resolution Cascade & Explicit Provenance

When `--source auto` (the default) is active, each command or operator follows a deterministic cascade:

1. **Embedded shell grammar & builtins** (`data/shell_builtins.json`) — handles operators (`|`, `&&`, `2>/dev/null`), reserved words, and POSIX/Bash builtins (`cd`, `export`, `echo`, `printf`, `set`, `test`, `[`, `read`, `eval`, `trap`, `alias`, `source`, etc.). Zero I/O.
2. **Local JSON cache** (`$XDG_CACHE_HOME/explainshell-cli/local/<key>.json`) — validated by canonical file path, `mtime`, file `size`, `subcommand_path`, and `extractor_version`.
3. **Local `man` page** — resolves via `MANPATH` / `man -w` with section priority `1, 8, 6, 5` (user commands, sysadmin, games, file formats; never mistakenly picking C library section `3` such as `printf(3)` over `printf(1)` unless no command section exists). Extracted `ParsedDoc` is written through to the local JSON cache.
4. **Local `--help` fallback** — invoked only when no local `man` page satisfies the command/subcommand and `--help-fallback` allows it (subject to the security rules in Section 8.2). Written through to the local JSON cache.
5. **Installed SQLite corpus packs** (`$XDG_DATA_HOME/explainshell-cli/corpora/*.db`) — opened lazily and read-only in configured priority order (or strictly the pack named by `--corpus`).
6. **Explicit `Unmatched`** — unknown tokens are never silently dropped. They are rendered with `[unmatched]` provenance.

Mode overrides:
- `--source local`: stops after step 4 (never opens any corpus `.db`).
- `--source corpus`: skips steps 2–4 (jumps straight from embedded shell docs to corpus packs).

### OS-Mismatch Hinting

If a command resolves locally (e.g., macOS BSD `sed(1)`), and one or more flags remain `Unmatched`:
- If any installed corpus pack exists, perform a quick indexed lookup for that command in the corpus.
- If the corpus defines the unmatched flag (e.g., GNU `sed --in-place` in `ubuntu-24.04`), attach a `Hint` with code `"os_mismatch"` suggesting `explainshell --corpus ubuntu-24.04 "<original command>"`.
- The primary explanation remains strictly faithful to local `sed(1)`—it never silently mixes BSD and GNU option lists on the same command.

---

## 8. Documentation Extraction Pipeline

### 8.1 Manpage Extractor (Shared Between Local `man` & `corpus build`)

Raw manpages arrive as `.1`/`.8`/`.5`/`.6` files, optionally compressed with gzip (`.gz`), xz (`.xz`), or zstd (`.zst`), and written in either legacy `man` macros (`.TH`, `.SH`, `.TP`, `.IP`, `.B`) or BSD `mdoc` macros (`.Dd`, `.Dt`, `.Sh`, `.It Fl`, `.Op`, `.Ar`).

1. **Decompression & `.so` redirect resolution:** Detect compression by magic bytes/extension. If a page consists of a single `.so man1/other.1` pointer, follow the link (with a cycle guard of max depth 4) before parsing.
2. **Primary backend — `mandoc`:** When `mandoc` is installed (standard on macOS and BSDs, widely available on Linux), run `mandoc -T ascii -O width=120` (or `-T tree` for semantic `mdoc` nodes) to normalize both `man` and `mdoc` macros cleanly without losing indentation or option boundaries.
3. **Fallback backend — Pure-Rust roff parser (`src/extractor/roff.rs`):** Handles environments without `mandoc` (and accelerates parallel `corpus build` when desired). Recognizes `.TH`/`.Dt`, `.SH`/`.Sh`, `.TP`/`.IP`/`.HP`, `.It Fl`/`Ar`/`Cm`, `.BR`/`.IR`/`.B`/`.I`, and font escapes (`\fB`, `\fI`, `\fR`, `\-`, `\e`).
4. **Structured extraction:**
   - `NAME`: extracts canonical command name, comma-separated aliases (e.g., `egrep, fgrep`), and one-line command summary.
   - `SYNOPSIS`: infers argument arity hints for flags shown with required placeholders (e.g., `[-f file]`, `[-C directory]`).
   - `OPTIONS` / `DESCRIPTION`: detects option header lines matching short/long flag patterns (`-x`, `--long`, `-x ARG`, `--long=VAL`, `-a, --all`), joins wrapped description paragraphs, preserves the full text in `description`, and computes a concise single-line `summary` (first sentence/clause, trimmed cleanly on word boundaries).

### 8.2 `--help` Extractor & Security Model

Executing an arbitrary binary to read its `--help` output is a security boundary. In `--help-fallback auto` mode, every probe must satisfy **all** of the following guardrails:

| Guardrail | Policy |
|---|---|
| **Trusted path check** | Only execute binaries resolved from standard absolute `$PATH` directories (reject relative paths like `./foo`, current directory `.`, or writable temp paths unless the user passes `--help-fallback always`). |
| **No user arguments** | Never forward arbitrary tokens from the explained command line. Pass strictly `[verified_subcommands..., "--help"]`. |
| **Isolated environment** | `stdin` set to `null`; sanitized env with `LC_ALL=C`, `COLUMNS=120`, `NO_COLOR=1`, `PAGER=cat`, and minimal `PATH`/`HOME` (no interactive pagers or localized headers). |
| **Hard resource caps** | `500 ms` execution timeout (kill entire process group on timeout); `512 KiB` stdout+stderr capture limit. |
| **Denylist for side-effecting names** | Skip known unsafe legacy tools that may ignore `--help` and perform actions or block on input (e.g., `yes`, `reboot`, `shutdown`, `halt`, `killall`, or legacy tools without GNU-style flags). |
| **Explicit opt-out** | `--help-fallback never` guarantees zero command execution. |

Captured output is parsed for standard CLI help conventions (`Usage:`, `Commands:` / `Subcommands:`, and two-column `Options:` / `Flags:` sections covering GNU, Rust `clap`, Go `cobra`, and Python `argparse` layouts).

---

## 9. Option & Argument Matching Engine

Given a parsed command segment's tokens and its resolved `ParsedDoc`:

1. **Command & subcommand prefix:** Match the command name and any verified subcommand tokens first.
2. **End-of-options sentinel (`--`):** Once `--` is seen, mark it as `SpanKind::Operator` ("end of command options") and treat all subsequent tokens strictly as `SpanKind::Positional`.
3. **Long flags (`--flag`, `--flag=value`):**
   - Look up exact match in `OptionSpec.long`.
   - Split on first `=`: mark `--flag` as `LongFlag` and `value` as `FlagArgument` with a shared `group_id`.
   - If no `=` and `arg_cardinality == Required`, consume the next non-sentinel token as `FlagArgument` with the same `group_id`.
4. **Short flag clustering (`-xzf`, `-C/opt`, `-u www-data`):**
   - Iterate character-by-character over the cluster.
   - If a character matches an `OptionSpec` with `arg_cardinality == None`, emit an individual 1-char `ShortFlag` span (preserving exact byte offsets so `-x`, `-z`, and `-f` get separate vertical stems).
   - If a character matches an `OptionSpec` with `arg_cardinality == Required`:
     - If more characters remain in the same token (e.g., `-C/opt`), attach the remainder as `FlagArgument` in the same `group_id`.
     - Otherwise consume the next token (e.g., `-f app.tgz`) as `FlagArgument` in the same `group_id`.
   - Handle `Optional` cardinality only for attached values (e.g., `-i.bak` vs. `-i` followed by filename) to avoid over-consuming positionals.
5. **Curated command quirks (`src/matcher/rules.rs`):**
   - **Legacy `tar` without dash:** Recognize `tar xzf app.tgz` as clustered short flags when the first argument matches tar's function-letter grammar.
   - **`find` primaries:** Treat single-dash multi-character tokens (`-name`, `-type`, `-mtime`, `-maxdepth`, `-exec`, `-delete`) as long-style primaries rather than clustered single-letter flags.
   - **`dd` operands:** Parse `if=`, `of=`, `bs=`, `count=`, `status=` as key-value options.
   - **`ps` BSD options:** Recognize un-dashed `ps aux` / `ps ef`.
   - **`chmod` modes:** Recognize symbolic (`u+x`, `a-w`) and octal (`755`, `0644`) mode expressions.
6. **Positional arguments:** Label remaining tokens using `SYNOPSIS` hints when available, or as a concise generic operand description attributed to the owning command's provenance.

---

## 10. Storage Architecture (No Background Daemon)

> **No background process runs.** SQLite is compiled into the `explainshell` binary as an in-process C library (`rusqlite` with `bundled`). When `explainshell` is not executing, corpus `.db` files sit completely idle on disk. When local `man` / `--help` resolves a command, corpus `.db` files are never opened. When a corpus fallback occurs, the `.db` file is opened read-only, queried in `<2 ms`, and closed when the CLI exits.

### 10.1 XDG Directory Layout

```text
$XDG_CONFIG_HOME/explainshell-cli/config.toml        # Optional user config
$XDG_CACHE_HOME/explainshell-cli/local/<key>.json    # Flat JSON local parse cache
$XDG_DATA_HOME/explainshell-cli/corpora/<pack>.db    # Read-only SQLite corpus packs
$XDG_DATA_HOME/explainshell-cli/corpora/manifest.json # Installed pack metadata
```

*(On macOS, XDG variables are honored if set; otherwise standard platform directories are used via `directories` crate conventions.)*

### 10.2 Local Cache (Flat JSON)

The local cache stores only the commands the user actually queries locally (typically 50–300 files). Flat JSON was chosen over SQLite for local caching because it requires zero database locks, stays human-inspectable, and is trivial to clear.

- **Key:** SHA-256 hex digest of `(canonical_source_path, subcommand_path, source_kind, extractor_version)`.
- **Envelope:** Stores `{ mtime_unix_ns, size_bytes, extractor_version, doc: ParsedDoc }`.
- **Invalidation:** On read, compare recorded `mtime_unix_ns` and `size_bytes` against current filesystem metadata; OS or CLI upgrades automatically re-extract on next query.
- **Concurrency:** Write to `<key>.json.tmp.<pid>` and atomically `rename(2)` into place so parallel invocations never observe partial JSON.

### 10.3 Corpus Packs (Read-Only SQLite `.db`)

A full distro manpage corpus contains 10,000–30,000+ pages with many-to-one aliases (`egrep` → `grep(1)`, `gunzip` → `gzip(1)`, `[` → `test(1)`). Loading tens of thousands of index entries from a `.zip`/JSON manifest on every invocation would violate the latency budget; SQLite provides O(log N) indexed lookups in `<1 ms` without loading the corpus into RAM.

#### Exact Corpus Schema

```sql
CREATE TABLE metadata (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
-- Expected keys:
--   schema_version ("1"), pack_name ("ubuntu-24.04"), os_label ("Ubuntu 24.04"),
--   built_at (RFC 3339), extractor_version ("1"), page_count, source_description

CREATE TABLE manpages (
    id          INTEGER PRIMARY KEY,
    canonical   TEXT NOT NULL,     -- e.g. "tar"
    section     INTEGER NOT NULL,  -- 1, 5, 6, 8
    summary     TEXT NOT NULL,
    parsed_zstd BLOB NOT NULL,     -- zstd-compressed serialized ParsedDoc JSON
    UNIQUE(canonical, section)
);

CREATE TABLE mappings (
    alias      TEXT NOT NULL,      -- e.g. "egrep", "git-commit", "["
    section    INTEGER NOT NULL,
    manpage_id INTEGER NOT NULL REFERENCES manpages(id) ON DELETE CASCADE,
    priority   INTEGER NOT NULL DEFAULT 0, -- higher wins on alias collision
    PRIMARY KEY(alias, section, manpage_id)
);

CREATE INDEX idx_mappings_lookup ON mappings(alias, section, priority DESC);
```

#### Build & Open Settings
- **At `corpus build` time:** Write into a temporary `.db.tmp` file in batches within transactions, create `idx_mappings_lookup`, run `PRAGMA journal_mode = DELETE;`, `ANALYZE;`, and `VACUUM;` so the finished pack is a **single immutable file** with no `-wal` or `-shm` sidecar files. Atomically rename into `<pack>.db`.
- **At query time:** Open strictly with `OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX` and execute `PRAGMA query_only = ON;`.

### 10.4 Corpus Build & Distribution
- **Local build:** `explainshell corpus build ./manpages --name ubuntu-24.04 --os "Ubuntu 24.04"` scans directories or `.tar.gz`/`.tar.xz` archives in parallel with `rayon` using the exact same `extractor` module used for local `man`.
- **Prebuilt packs:** Published periodically on GitHub Releases as compressed `.db.zst` artifacts alongside a SHA-256 manifest. `explainshell corpus install <pack>` downloads, verifies the checksum, decompresses atomically, and updates `manifest.json`.

### 10.5 Optional Configuration (`config.toml`)

```toml
# Priority order for corpus fallback packs when --corpus is not specified
corpus_order = ["ubuntu-24.04"]

# Default behavior: auto | always | never
help_fallback = "auto"

# Default output format: auto | diagram | plain | json
default_format = "auto"

# Override OS label shown in local provenance tags (auto-detected if omitted)
# os_label = "macOS 15"
```

---

## 11. Terminal Rendering Engine

### 11.1 Unicode Diagram Renderer (`src/render/diagram.rs`)

The diagram renderer produces explainshell.com-style connectors using display columns computed via `unicode-width` (never byte lengths or naive `.chars().count()`):

1. **Token line:** Print the original command verbatim, preserving quotes and spacing (with optional syntax tinting by `SpanKind` when color is enabled).
2. **Bracket row:** For each explained span in left-to-right display-column order:
   - Width `1` (e.g., `-x`, `-z`, or a 1-char flag inside `-xzf`): place a vertical drop `│` directly beneath the character.
   - Width `2`: place `└┤` (right-aligned stem) or `└┬` to avoid colliding with adjacent stems.
   - Width `≥ 3`: draw `└─...─┬─...─┘` with the stem `┬` at the horizontal midpoint.
   - Paired `group_id` spans (e.g., `-f app.tgz` or `-C /opt`) are bracketed as one contiguous horizontal span from the flag start to the argument end.
3. **Right-to-left non-crossing stem termination:**
   - Sort active stems by column descending (rightmost first).
   - Row `i` terminates the `i`-th rightmost stem with `└─ <summary>  [<provenance>]`, while all remaining stems to its left draw vertical pass-through bars `│`.
   - Because stems terminate strictly right-to-left, **lines never cross**.
4. **Multi-line wrapping:** If a description exceeds the remaining column budget `(width - description_col - provenance_len)`, wrap text cleanly on word boundaries and emit continuation rows preserving every active left-hand `│` gutter.
5. **Width-adaptive degradation:**
   - **Normal mode:** Full inline connector diagram when there is at least `32` columns remaining for description text beside the rightmost stem.
   - **Footnote mode:** When the command line is wide enough that inline connectors would crush descriptions, print a single bracket row with numbered anchors (`[1]`, `[2]`, …) followed by a clean aligned list of `[n] <token> — <summary>  [<provenance>]`.
   - **Plain fallback:** If stdout is not a TTY (in `--format auto`) or terminal width is `< 50` columns, automatically select the `plain` renderer.

### 11.2 Plain Renderer (`src/render/plain.rs`)

Emits clean, grep-friendly blocks suitable for pipes, logs, CI output, and screen readers:

```text
tar -xzf app.tgz -C /opt

  tar       manipulate tape archives                     [local man: tar(1) · macOS]
  -x        extract files from an archive                [local man: tar(1) · macOS]
  -z        filter the archive through gzip              [local man: tar(1) · macOS]
  -f        read/write archive file (app.tgz)            [local man: tar(1) · macOS]
  -C /opt   change directory before unpacking            [local man: tar(1) · macOS]
```

### 11.3 JSON Renderer (`src/render/json.rs`)

Outputs a stable, versioned (`schema_version: 1`) payload for editor plugins, scripts, and automation:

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
      "description": null,
      "source": {
        "kind": "local_man",
        "page": "tar",
        "section": 1,
        "path": "/usr/share/man/man1/tar.1",
        "os_label": "macOS 15"
      },
      "group_id": null,
      "depth": 0
    },
    {
      "span": { "start": 5, "end": 6 },
      "text": "x",
      "kind": "short_flag",
      "summary": "extract files from an archive",
      "description": null,
      "source": {
        "kind": "local_man",
        "page": "tar",
        "section": 1,
        "path": "/usr/share/man/man1/tar.1",
        "os_label": "macOS 15"
      },
      "group_id": null,
      "depth": 0
    },
    {
      "span": { "start": 7, "end": 16 },
      "text": "f app.tgz",
      "kind": "short_flag",
      "summary": "read/write archive file (app.tgz)",
      "description": null,
      "source": {
        "kind": "local_man",
        "page": "tar",
        "section": 1,
        "path": "/usr/share/man/man1/tar.1",
        "os_label": "macOS 15"
      },
      "group_id": 1,
      "depth": 0
    }
  ],
  "hints": []
}
```

---

## 12. Performance Budgets, Error Handling & Edge Cases

### 12.1 Latency Targets

| Scenario | Budget | Notes |
|---|---|---|
| Process startup + CLI parse | `<5 ms` | Native Rust binary, no runtime VM. |
| Warm local command (`local_cache` hit) | `<15 ms` | Reads 1–3 tiny JSON files; SQLite never opened. |
| Cold local manpage (`mandoc` / roff extract) | `<60 ms` | One-time cost per binary version; cached thereafter. |
| Corpus pack fallback lookup | `<2 ms` | Indexed SQLite read-only lookup + zstd decompress of 1 row. |
| `corpus build` (20,000 manpages) | `<30 s` | Parallelized via `rayon` with batched SQLite transactions. |

### 12.2 Edge Cases & Failure Modes

| Edge Case | Handling Strategy |
|---|---|
| **Wide UTF-8 / CJK / emoji in arguments** | Layout strictly uses `unicode-width` display columns for connector positioning while preserving exact UTF-8 `ByteSpan`s in JSON. |
| **Multi-line commands & heredocs** | Preserve line numbers; render each logical line block sequentially with its own connector diagram (or cleanly fall back to `plain` when spanning >3 lines). |
| **`.so` manpage redirects & cycles** | Resolve relative `.so` paths against the man root with a max recursion depth of 4 and cycle detection. |
| **Syntax errors in user input** | Exit code `2` with a clear parse error message and caret marker at the failing `SourceSpan` offset. |
| **Missing docs with no corpus installed** | Emit `[unmatched]` provenance and a single helpful hint mentioning `explainshell corpus install <pack>`. Exit code `0` (partial explanation is still valid; exit `1` only for runtime/IO failures). |
| **`--help` probe hangs or emits binary junk** | Process-group kill at `500 ms`, `512 KiB` cap, UTF-8 lossy check, graceful fallthrough to corpus / `unmatched`. |
| **Concurrent `explainshell` invocations** | Atomic rename for local JSON cache writes; read-only `SQLITE_OPEN_READ_ONLY` corpus connections prevent lock contention. |

---

## 13. Testing & Verification Strategy

1. **Unit tests:**
   - `parser`: pipelines, quotes, redirections, `$(...)`, heredocs, malformed syntax, exact byte spans.
   - `extractor`: fixtures covering both BSD `mdoc` (`tar`, `find`, `sed`) and GNU `man` (`grep`, `rsync`, `systemctl`), `.so` redirects, and `clap`/`cobra`/`argparse`/`gnu` `--help` outputs.
   - `matcher`: flag clustering, attached short args (`-C/tmp`), `--flag=val`, `--` sentinel, wrapper unwrapping (`sudo`, `env`, `xargs`, `find -exec`, `sh -c`), and special command quirks (`tar xzf`, `dd`).
   - `render`: geometric invariants asserting stems never cross, bracket columns match `unicode-width` display positions, and footnote fallback triggers at exact width thresholds.
2. **Snapshot tests (`insta`):**
   - Rendered `diagram` and `plain` outputs across terminal widths `80`, `100`, and `120`, covering wide Unicode strings and BSD vs. GNU fixtures.
3. **End-to-end integration tests:**
   - Run the compiled `explainshell` binary against isolated temporary `XDG_CACHE_HOME` / `XDG_DATA_HOME` directories containing a mini prebuilt SQLite corpus pack.
   - Verify cache creation, `mtime` invalidation, `--source local`/`corpus` isolation, `--corpus` pinning, OS-mismatch hints, and `--help` timeout/security guardrails.
4. **Real-world recall benchmark:**
   - Maintain a curated suite of 50+ real-world shell commands (Dockerfiles, CI scripts, sysadmin one-liners, `git`/`kubectl` commands) and track matched-token percentage and p95 latency across commits.

---

## 14. Phased Implementation Roadmap & Future Work

### Phase 1 — MVP (Local-First Core)
- Scaffold Rust crate, `clap` CLI, XDG path handling, and `model.rs`.
- Integrate `brush-parser` AST walker with exact `ByteSpan` tracking.
- Populate embedded `data/shell_builtins.json` (operators, redirections, core POSIX/Bash builtins).
- Implement `extractor/mandoc.rs` + `extractor/roff.rs` fallback and flat JSON `local_cache.rs`.
- Implement `matcher` (clustering, long options, `--`, basic `tar`/`find` rules).
- Implement `diagram`, `plain`, and `json` renderers with `unicode-width` alignment and `insta` snapshots.

### Phase 2 — Offline Corpus Packs
- Implement `storage/corpus.rs` (exact SQLite DDL, read-only queries, zstd decompression, single-file `VACUUM`).
- Implement `corpus build` (parallel `rayon` builder over directories/tarballs), `corpus install` (with SHA-256 verification), `corpus list`, `corpus info`, and `corpus remove`.
- Add OS-mismatch hinting when local resolution misses a flag present in an installed corpus.
- Set up CI workflow to publish initial distro pack artifacts (e.g., `ubuntu-24.04`).

### Phase 3 — Modern CLIs, Wrappers & Polish
- Implement hardened `extractor/help.rs` with all security guardrails and multi-level subcommand resolution.
- Complete wrapper unwrapping registry (`sudo`, `env`, `timeout`, `watch`, `xargs`, `find -exec`, `sh -c`).
- Add footnote fallback mode for wide commands on narrow terminals and `dd`/`chmod`/`ps` quirk handlers.
- Add shell completions (`bash`, `zsh`, `fish`) and run the 50+ command recall benchmark.

### Future Work (Post-v1)
- **Interactive TUI mode:** Step through tokens with arrow keys, expand full manpage excerpts, and live-edit commands.
- **Shell integration widget:** `zsh`/`bash` keybinding to explain the current command buffer inline without executing it.
- **Optional LLM fallback:** Strictly opt-in, user-configured provider to summarize complex pipelines or explain truly unknown flags, clearly tagged with its own provenance variant.
