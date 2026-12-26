# `explainshell-cli` Architecture & Design

**Language:** Rust (edition 2021)  
**Binary:** `explainshell`  
**Repository:** https://github.com/NatumeMituan/explainshell-cli  
**License:** MIT

---

## 1. Overview & Design Principles

`explainshell-cli` is a fast, offline-first terminal counterpart to [explainshell.com](https://explainshell.com/). Given a shell command line, it validates POSIX/Bash syntax, preserves exact byte spans into the original input, resolves documentation for every command, flag, builtin, and shell operator, and renders a column-aligned Unicode connector diagram (or plain text / JSON when piped or scripted).

Four principles drive every architectural choice:

1. **Local-first OS accuracy:** BSD and GNU tools diverge in subtle ways (`sed -i`, `tar`, `date`). Explanations resolve against the exact manpages and binaries installed on the host machine first.
2. **Explicit source provenance:** Every explained span carries a structured `SourceProvenance` tag rendered visibly alongside the explanation—never mixing local and fallback docs silently or hiding where text came from.
3. **Zero-daemon embedded storage:** Local parse results live in flat JSON files. Optional cross-OS corpus packs are read-only SQLite `.db` files opened in-process only on fallback and closed on exit—no background process, no open ports, and no idle memory overhead.
4. **Independent corpus pipeline:** Offline fallback packs are built from distribution manpage trees or archives using the repository's own extractor—never by querying or scraping `explainshell.com`.

---

## 2. End-to-End Architecture

```mermaid
flowchart TD
    A["CLI Input (arg / -- / stdin)"] --> B["Shell Tokenizer & Validator (brush-parser)"]
    B --> C["Segment Grouper (commands, operators, redirs, keywords)"]
    C --> D["Matcher & Wrapper Unwrapper"]

    D --> E["Documentation Resolver"]
    E --> F["Embedded Shell Grammar & Builtins"]
    E --> G["Local JSON Cache (XDG_CACHE_HOME)"]
    E --> H["Local Manpage Extractor (mandoc / roff)"]
    E --> I["Sandboxed --help Extractor"]
    E --> J["Read-Only SQLite Corpus Packs (XDG_DATA_HOME)"]
    E --> R["Remote JSON Cache / Upstream Fetch"]

    H -->|"write-through"| G
    I -->|"write-through"| G

    F --> K["ParsedDoc + SourceProvenance"]
    G --> K
    H --> K
    I --> K
    J --> K
    R --> K

    K --> D
    D --> L["Explanation (spans, provenance, hints)"]

    L --> M["Diagram Renderer (unicode-width + footnote fallback)"]
    L --> N["Plain Renderer"]
    L --> O["JSON Renderer (schema_version: 1)"]
```

1. **Input & Parse:** The CLI accepts a quoted command string, `-- <cmd> <args...>`, or stdin (`-`). `brush-parser` tokenizes with exact byte spans and validates POSIX/Bash grammar; syntax errors exit with code `2` and a caret diagnostic.
2. **Match & Unwrap:** The matcher walks segments left-to-right, unwraps compound commands (`sudo`, `env`, `timeout`, `xargs`, `find -exec`, `sh -c`), clusters short flags, pairs flag arguments via `group_id`, handles command quirks, and records explicit provenance on every span.
3. **Resolve & Cache:** Each command resolves through a deterministic OS-aware cascade. When `--os` is omitted or matches the host OS, local `man` and `--help` run first (writing through to the flat JSON cache), then installed corpus packs, then on-demand remote fetch for the host OS (unless `--offline`). When `--os` targets a different OS, local docs are skipped and lookup runs strictly against that target OS's corpus packs and remote cache/upstream mirror.
4. **Render:** `Explanation` is formatted by the diagram, plain, or versioned JSON renderer according to `--format`, TTY detection, and terminal width.

---

## 3. Repository & Crate Layout

```text
explainshell-cli/
├── .github/workflows/
│   ├── ci.yml                  # Push/PR CI on ubuntu-latest (fmt, clippy, test)
│   └── ci-macos.yml            # On-demand & tag CI on macos-latest
├── Cargo.toml
├── DESIGN.md                   # This document (system overview & index)
├── docs/
│   ├── parsing-and-matching.md     # brush-parser, flag clustering, wrappers, quirks
│   ├── resolution-and-extraction.md # Cascade, builtins, mandoc/roff, --help security
│   ├── storage-and-corpus.md       # Flat JSON cache, SQLite schema, corpus CLI
│   └── rendering.md                # Diagram geometry, footnotes, plain/JSON, budgets
├── data/
│   └── shell_builtins.json     # Embedded POSIX/Bash operators, redirections, builtins
├── src/
│   ├── lib.rs                  # Shared library exports
│   ├── main.rs                 # CLI entry point, exit codes, subcommand dispatch
│   ├── cli.rs                  # clap flags/subcommands, config.toml, XDG paths
│   ├── model.rs                # ByteSpan, SourceProvenance, ParsedDoc, Explanation
│   ├── parser.rs               # brush-parser integration & segment grouping
│   ├── builtins.rs             # Embedded shell grammar & builtin lookup
│   ├── resolver.rs             # OS-aware cascade & hints (os_mismatch, try_target_os, offline_mode)
│   ├── remote.rs               # Upstream manpage fetchers (ubuntu/arch/freebsd/macos) & RemoteCache
│   ├── extractor/
│   │   ├── mod.rs              # Decompression, .so redirects, section/option parsing
│   │   ├── mandoc.rs           # Primary manpage renderer via `mandoc`
│   │   ├── roff.rs             # Pure-Rust man/mdoc fallback renderer
│   │   └── help.rs             # Hardened subprocess runner & CLI --help parser
│   ├── matcher/
│   │   ├── mod.rs              # Clustering, long opts, `--`, substitutions, grouping
│   │   ├── rules.rs            # Command quirks (tar, find, dd, ps, chmod)
│   │   └── wrappers.rs         # Wrapper registry (env, sudo, xargs, timeout, sh -c)
│   ├── storage/
│   │   ├── mod.rs              # Shared SHA-256 helper
│   │   ├── local_cache.rs      # Atomic flat JSON cache with mtime/size validation
│   │   └── corpus.rs           # Read-only SQLite queries & corpus lifecycle commands
│   └── render/
│       ├── mod.rs              # Format/color selection & terminal width detection
│       ├── diagram.rs          # unicode-width connector & footnote renderer
│       ├── plain.rs            # Pipe-friendly line-oriented renderer
│       └── json.rs             # Versioned JSON serializer (schema_version: 1)
└── tests/
    ├── fixtures/               # 18 manpage fixtures (man1/ & man8/)
    ├── snapshots/              # 8 insta snapshots (widths 80/100/120, CJK, JSON)
    ├── snapshots.rs
    ├── cli_integration.rs      # Isolated XDG end-to-end CLI tests
    └── recall_benchmark.rs     # 55-command recall & latency benchmark
```

### Key Dependencies

| Responsibility | Crate | Purpose |
|---|---|---|
| Shell parsing | `brush-parser` | POSIX/Bash grammar validation and exact `SourceSpan` byte offsets. |
| CLI & completions | `clap`, `clap_complete` | Flag/subcommand parsing and `bash`/`zsh`/`fish` completions. |
| Corpus DB | `rusqlite` (`bundled`) | Static C SQLite linked in-process; zero runtime deps or daemon. |
| Compression & archives | `zstd`, `flate2`, `xz2`, `tar` | Decompress corpus blobs, manpages, and tarballs. |
| Parallelism | `rayon` | Multi-core extraction during `corpus build`. |
| Serialization & config | `serde`, `serde_json`, `toml` | Local JSON cache, JSON output, optional `config.toml`. |
| Terminal rendering | `unicode-width`, `owo-colors` | Accurate wide-char display columns and `NO_COLOR`-aware styling. |
| Hashing, paths & HTTP | `sha2`, `directories`, `regex`, `ureq`, `libc` | Cache keys/SHA-256 checks, XDG paths, extraction, downloads, `ioctl`/`killpg`. |
| Testing | `insta`, `assert_cmd`, `predicates`, `tempfile` | Snapshot verification and isolated end-to-end CLI tests. |

---

## 4. Core Data Model

All modules exchange serializable types from [`src/model.rs`](src/model.rs). Every span stores a half-open UTF-8 byte range (`ByteSpan { start, end }`) pointing back into the raw input string.

| Type | Role |
|---|---|
| `ByteSpan` | Half-open byte range `[start, end)` into the original command string. |
| `SourceProvenance` | Tagged enum identifying the exact origin of an explanation. |
| `OptionSpec` | Short/long flag aliases, argument name, `ArgCardinality` (`None`/`Required`/`Optional`), single-line `summary`, full `description`. |
| `SubcommandSpec` | Subcommand name, summary, and optional hyphenated doc reference. |
| `ParsedDoc` | Normalized documentation record shared across builtins, local cache, `man`, `--help`, and corpus packs. |
| `ExplainedSpan` | Matched token with `ByteSpan`, `SpanKind`, summary/description, `SourceProvenance`, optional `group_id`, and nesting `depth`. |
| `Hint` | Non-fatal diagnostic (`code`, `message`, optional `suggested_command`), e.g. `os_mismatch` or `missing_corpus`. |
| `Explanation` | Top-level output envelope (`schema_version: 1`, `input`, `spans`, `hints`). |

### Provenance Badges

| `SourceProvenance` Variant | Terminal Badge |
|---|---|
| `ShellGrammar { topic }` | `[shell: &&]` or `[shell: grammar]` |
| `ShellBuiltin { shell, name }` | `[shell builtin: echo (posix)]` |
| `LocalMan { page, section, path, os_label }` | `[local man: tar(1) · macOS]` |
| `LocalHelp { command_path, binary_path, os_label }` | `[local --help: docker compose up]` |
| `Corpus { pack, page, section, os_label }` | `[corpus: ubuntu-24.04 · systemctl(1)]` |
| `RemoteMan { os, page, section, url }` | `[remote man: ubuntu · systemctl(1)]` |
| `Unmatched` | `[unmatched]` |

---

## 5. CLI Surface & Example

### Invocation Modes

```sh
explainshell "tar -xzf app.tgz -C /opt"   # Quoted string (pipes, redirections, operators)
explainshell -- grep -rn "TODO" src/       # Argument passthrough
echo "systemctl restart nginx" | explainshell -   # Stdin
```

### Flags & Subcommands

| Flag / Subcommand | Values / Arguments | Default | Behavior |
|---|---|---|---|
| `--format` | `auto`, `diagram`, `plain`, `json` | `auto` | `auto` uses `diagram` on a TTY when width ≥ 50 and lines ≤ 3, else `plain`. |
| `--color` | `auto`, `always`, `never` | `auto` | Respects `NO_COLOR` in `auto` mode. |
| `--width` | `<N>` | TTY width (fallback `100`) | Overrides target column width. |
| `--source` | `auto`, `local`, `corpus` | `auto` | Restricts lookup to local docs or corpus/remote packs. |
| `--corpus` | `<pack-name>` | configured order | Pins a specific installed corpus pack. |
| `--os` | `ubuntu`, `arch`, `freebsd`, `macos` | host OS | Targets a specific OS source; aliases like `ubuntu-24.04`/`darwin` are accepted. Matching the host OS behaves identically to omitting `--os`. |
| `--offline` | flag | off | Disables all remote manpage fetches (uses local docs, caches, and installed corpora only). |
| `--help-fallback` | `auto`, `always`, `never` | `auto` | Controls sandboxed `--help` probing. |
| `--full` | flag | off | Expands full option descriptions in `diagram` and `json`. |
| `--no-cache` | flag | off | Bypasses reading from local and remote JSON caches. |
| `corpus fetch` | `<os> [--all] [--sections 1,8,6,5] [--name <pack>] [--out <file>]` | — | Fetches manpages from an official upstream mirror into a local SQLite pack (default `--core` preset; `--all` supported for `ubuntu`). |
| `corpus build` | `<input> --name <pack> [--os <label>] [--out <file>] [--use-mandoc]` | — | Builds a single-file SQLite corpus pack from a local directory or tarball. |
| `corpus install` | `<pack> --from <url-or-file>` | — | Installs a `.db` or `.db.zst` pack (verifying local `.sha256` sidecars). |
| `corpus list` / `info` / `remove` | `[<pack>]` | — | Inspects or removes installed packs. |
| `cache stats` / `clear` | — | — | Reports size/count or clears local and remote JSON caches. |
| `completions` | `bash` \| `zsh` \| `fish` | — | Emits shell completion scripts. |

### Example Output

```text
tar -xzf app.tgz -C /opt
└┬┘  ││└───┬───┘ └──┬──┘
 │   ││    │        └─ change directory before unpacking   [local man: tar(1) · macOS]
 │   ││    └─ read/write archive file (app.tgz)            [local man: tar(1) · macOS]
 │   │└─ filter the archive through gzip                   [local man: tar(1) · macOS]
 │   └─ extract files from an archive                      [local man: tar(1) · macOS]
 └─ manipulate tape archives                               [local man: tar(1) · macOS]
```

More output examples (cross-OS corpus fallback, complex wrapper unwrapping, `plain`, and `json`) live in [`docs/rendering.md`](docs/rendering.md).

---

## 6. Deep-Dive Documentation

| Document | Covers |
|---|---|
| [`docs/parsing-and-matching.md`](docs/parsing-and-matching.md) | `brush-parser` tokenization & validation, segment grouping, flag clustering, subcommands, wrapper unwrapping, and command quirk rules. |
| [`docs/resolution-and-extraction.md`](docs/resolution-and-extraction.md) | Local-first resolution cascade, OS-mismatch hints, embedded builtins, `mandoc`/pure-Rust roff extractors, and `--help` security model. |
| [`docs/storage-and-corpus.md`](docs/storage-and-corpus.md) | Zero-daemon split storage, XDG layout, `config.toml`, flat JSON cache, SQLite corpus DDL, build/install pipeline. |
| [`docs/rendering.md`](docs/rendering.md) | `diagram` geometry, wrapping, footnote fallback, `plain` & `json` formats, performance budgets, and edge cases. |

---

## 7. Testing, Benchmarks & CI

- **48 automated tests (`cargo test`):** 31 unit tests across every module, 8 `insta` snapshots (widths `80`/`100`/`120`, wide CJK, footnote fallback, `git commit`, JSON), 8 end-to-end CLI integration tests using isolated temp XDG directories (including `--os` host/other behavior and `--offline` hints), and 1 recall benchmark.
- **Recall benchmark (`tests/recall_benchmark.rs`):** Evaluates 55 real-world commands (pipelines, redirections, wrappers, builtins, `find -exec`, `sh -c`, `tar`, `sed`, `grep`, `git`, `systemctl`, `journalctl`) with **99.6% matched spans (`279/280`) in ~42 ms**.
- **CI workflows** (all using Node 24-native actions `@v6`):
  - `.github/workflows/ci.yml` — fast `ubuntu-latest` check on every `push` (`main`) and `pull_request` (`fmt --check`, `clippy -D warnings`, `test`; ~26–28 s cached).
  - `.github/workflows/ci-macos.yml` — `macos-latest` check triggered on `workflow_dispatch` and `v*` tags so everyday pushes never queue on macOS runners.

---

## 8. Known Limitations & Future Work

### Known Limitations
- `corpus fetch --all` currently supports `ubuntu` only (via its official gzipped directory index); `arch`, `freebsd`, and `macos` use the curated `--core` preset or local `corpus build <dir>`.
- `corpus install <pack> --from <url-or-file>` requires an explicit `--from` path or URL; automatic `.sha256` verification runs for local files only.
- `--full` expands option descriptions in `diagram` and `json`, while `plain` renders single-line summaries.
- Command and process substitutions (`$(...)`, `` `...` ``, `<(...)`, `>(...)`) emit a single `SpanKind::Substitution` summary span rather than recursively breaking out the inner command's individual flags.

### Future Work
- **Interactive TUI mode:** Step through tokens with arrow keys, expand full manpage excerpts, and live-edit commands.
- **Shell integration widget:** `zsh`/`bash` keybinding to explain the current command buffer inline without executing it.
- **Optional LLM fallback:** Strictly opt-in, user-configured provider to summarize complex pipelines or explain unknown flags, tagged with its own provenance variant.
