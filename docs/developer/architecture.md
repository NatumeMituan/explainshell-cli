[Docs home](../README.md) › Developer guide › Architecture

# `explainshell-cli` Architecture & Design

## 1. Overview & Design Principles

`explainshell-cli` is a fast, offline-first CLI for explaining shell commands with OS-accurate local docs and explicit source provenance. Given a shell command line, it validates POSIX/Bash syntax, preserves exact byte spans into the original input, resolves documentation for every command, flag, builtin, and shell operator, and renders a column-aligned Unicode connector diagram (or plain text / JSON when piped or scripted).

Four principles drive every architectural choice:

1. **Local-first OS accuracy & speed:** BSD, GNU, and shell dialects diverge in subtle ways (`sed -i`, `tar`, `date`, `type`). Lookup enforces a strict tier-by-tier local-first invariant (`builtins → local → corpus → remote → builtin fallback`) and stops as soon as a command resolves in a tier—so locally resolvable commands never consult corpus packs or the network, even when followed by positional arguments or speculative subcommand tokens. (See [Resolution & extraction](resolution-and-extraction.md#1-os-aware-resolution-cascade-srcresolverrs).)
2. **Explicit source provenance:** Every explained span carries a structured `SourceProvenance` tag rendered visibly alongside the explanation—never mixing local and fallback docs silently or hiding where text came from.
3. **Zero-daemon embedded storage:** Local parse results and on-demand remote fetches live in flat JSON files. Optional cross-OS corpus packs are read-only SQLite `.db` files opened in-process only on fallback or OS-mismatch hint checks, and closed immediately on exit—no background process, no open ports, and no idle memory overhead.
4. **Independent corpus pipeline:** Offline fallback packs are built from distribution manpage trees, archives, or direct upstream fetches using the repository's own extractor—never by relying on or scraping third-party explanation websites.

---

## 2. End-to-End Architecture

```mermaid
flowchart TD
    A["CLI Input (arg / -- / stdin)"] --> B["Shell Tokenizer & Validator (brush-parser)"]
    B --> C["Segment Grouper (commands, operators, redirs, keywords)"]
    C --> D["Matcher & Wrapper Unwrapper"]

    D --> E["Documentation Resolver"]
    E --> F["Embedded Shell Grammar & Builtins"]
    E --> G["Local JSON Cache (cache/local)"]
    E --> H["Local Manpage Extractor (mandoc / roff)"]
    E --> I["Sandboxed --help Extractor"]
    E --> J["Read-Only SQLite Corpus Packs (data/corpora)"]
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
3. **Resolve & Cache:** Each command resolves through a strict, deterministic 5-tier OS-aware cascade, stopping at the first tier that matches. When `--os` is omitted or matches the host OS, embedded builtins, local `man` (checked against the local JSON cache), and `--help` (checked against the local JSON cache) run first, stopping locally without touching corpus packs or the network; only on a local miss does lookup consult installed corpus packs, then on-demand remote fetch for the host OS (unless `--offline`). When `--os` targets a different OS (or `--source corpus` is set), local docs are skipped and lookup runs against corpus packs and remote cache/upstream server (when enabled), with embedded builtins as a final fallback.
4. **Render:** `Explanation` is formatted by the diagram, plain, or versioned JSON renderer according to `--format`, TTY detection, and terminal width.

### Where to start reading the code

Trace a single invocation straight through the pipeline:

1. [`src/main.rs`](../../src/main.rs) — `run()` parses CLI args (`src/cli.rs`), loads optional `config.toml`, discovers platform paths, dispatches `corpus`/`cache`/`completions`/`init`/`manpage`/`setup`, or runs the pipeline.
2. [`src/parser.rs`](../../src/parser.rs) — `parse_command_line()` validates POSIX/Bash syntax via `brush-parser` and returns `ParsedInput { segments }`.
3. [`src/matcher/mod.rs`](../../src/matcher/mod.rs) — `match_input()` walks segments, delegates quirks (`rules.rs`) and wrappers (`wrappers.rs`), calls the resolver, and returns `(Vec<ExplainedSpan>, Vec<Hint>)`.
4. [`src/resolver.rs`](../../src/resolver.rs) — `Resolver::resolve_with_subcommands()` / `resolve_command()` coordinates `builtins.rs`, `storage/local_cache.rs`, `extractor/`, `storage/corpus.rs`, and `remote.rs`.
5. [`src/render/mod.rs`](../../src/render/mod.rs) — `render()` dispatches to `diagram.rs`, `plain.rs`, or `json.rs`.

---

## 3. Repository & Crate Layout

```text
explainshell-cli/
├── .github/workflows/
│   ├── ci.yml                      # Push/PR CI on ubuntu-latest (fmt, clippy, test)
│   ├── ci-macos.yml                # On-demand & tag CI on macos-latest
│   ├── release-plz.yml             # Push-to-main: Release PR, CHANGELOG.md, Draft release + dispatches platform builds
│   ├── release-linux.yml           # Static musl Linux builds + draft upload (workflow_dispatch, protects published)
│   ├── release-macos.yml           # ARM64 + Intel macOS builds + draft upload (workflow_dispatch, protects published)
│   └── release-finalize.yml        # Manual finalize trigger (used by local Mac fallback)
├── Cargo.toml
├── release-plz.toml                # release-plz config (git-only, draft releases, CHANGELOG.md)
├── build.rs                        # Computes EXTRACTOR_FINGERPRINT & stamps man/explain.1.in @VERSION@ & @DATE@ into OUT_DIR/explain.1
├── install.sh                      # Universal curl | sh installer (verifies SHA-256, runs `explain setup`)
├── scripts/
│   ├── package-release.sh          # Bundles binary, man page, completions, README, LICENSE + .sha256
│   ├── render-homebrew-formula.sh  # Renders Formula/explainshell-cli.rb from release SHAs
│   ├── finalize-release.sh         # Generates SHA256SUMS.txt, publishes draft, updates Homebrew tap
│   └── release-macos.sh            # Local Mac escape hatch when GitHub macOS runners are queued
├── CONTRIBUTING.md                 # Dev setup, checks, PR checklist, docs-sync table
├── README.md                       # Primary entry point for users and developers
├── docs/
│   ├── README.md                   # Documentation index ("I want to…" tables)
│   ├── user/                       # End-user guides (no code internals required)
│   │   ├── installation.md
│   │   ├── usage.md
│   │   ├── cli-reference.md
│   │   ├── configuration.md
│   │   ├── doc-sources-and-corpus-packs.md
│   │   ├── json-output.md
│   │   └── troubleshooting.md
│   └── developer/                  # Maintainer & design documentation
│       ├── architecture.md         # This document
│       ├── parsing-and-matching.md
│       ├── resolution-and-extraction.md
│       ├── storage-and-corpus.md
│       ├── rendering.md
│       ├── testing.md
│       ├── releasing.md
│       └── extending.md
├── data/
│   └── shell_builtins.json         # Embedded shell operators, redirections, and dialect-aware builtins (POSIX/Bash/Zsh/Fish)
├── man/
│   └── explain.1.in                # Hand-authored man(7) manual page template (`@VERSION@`, `@DATE@` stamped by build.rs)
├── src/
│   ├── lib.rs                      # Shared library exports
│   ├── main.rs                     # CLI entry point, exit codes, subcommand dispatch
│   ├── cli.rs                      # clap flags/subcommands, config.toml, path discovery
│   ├── init.rs                     # `explain init` (bash/zsh/fish inline buffer widget)
│   ├── setup.rs                    # `explain setup` (install/uninstall completions & man page)
│   ├── model.rs                    # ByteSpan, SourceProvenance, ParsedDoc, Explanation
│   ├── parser.rs                   # brush-parser integration & segment grouping
│   ├── builtins.rs                 # Embedded shell grammar & builtin lookup
│   ├── resolver.rs                 # OS-aware cascade & hints (os_mismatch, shell_mismatch, try_target_os, offline_mode)
│   ├── remote.rs                   # Upstream fetchers (ubuntu/arch/freebsd/macos) & RemoteCache
│   ├── extractor/
│   │   ├── mod.rs                  # Decompression, .so redirects, section/option parsing
│   │   ├── mandoc.rs               # Primary manpage renderer via `mandoc`
│   │   ├── roff.rs                 # Pure-Rust man/mdoc fallback renderer
│   │   └── help.rs                 # Hardened subprocess runner & CLI --help parser
│   ├── matcher/
│   │   ├── mod.rs                  # Clustering, long opts, `--`, substitutions, grouping
│   │   ├── rules.rs                # Command quirks (tar, find, dd, ps, chmod)
│   │   └── wrappers.rs             # Wrapper registry (env, sudo, doas, xargs, timeout, sh -c)
│   ├── storage/
│   │   ├── mod.rs                  # Shared SHA-256 helper
│   │   ├── local_cache.rs          # Atomic flat JSON cache with mtime/size validation
│   │   └── corpus.rs               # Read-only SQLite queries & corpus lifecycle commands
│   └── render/
│       ├── mod.rs                  # Format/color selection & terminal width detection
│       ├── diagram.rs              # unicode-width connector & footnote renderer
│       ├── plain.rs                # Pipe-friendly line-oriented renderer
│       └── json.rs                 # Versioned JSON serializer (schema_version: 1)
└── tests/
    ├── fixtures/                   # 18 manpage fixtures (man1/ & man8/)
    ├── snapshots/                  # 8 insta snapshots (widths 80/100/120, CJK, JSON)
    ├── snapshots.rs
    ├── cli_integration.rs          # Isolated XDG end-to-end CLI tests
    └── recall_benchmark.rs         # 55-command recall & latency benchmark
```

### Key Dependencies

| Responsibility | Crate | Purpose |
|---|---|---|
| Shell parsing | `brush-parser` | POSIX/Bash grammar validation and exact `SourceSpan` byte offsets (requires Rust 1.88+). |
| CLI & completions | `clap`, `clap_complete` | Flag/subcommand parsing and `bash`/`elvish`/`fish`/`powershell`/`zsh` completions. |
| Corpus DB | `rusqlite` (`bundled`) | Static C SQLite linked in-process; zero runtime deps or daemon. |
| Compression & archives | `zstd`, `flate2`, `xz2`, `tar` | Decompress corpus blobs, manpages, and tarballs. |
| Parallelism | `rayon` | Multi-core extraction during `corpus build` and `corpus rebuild`, and bounded parallel fetching during `corpus fetch`. |
| Serialization & config | `serde`, `serde_json`, `toml` | Local/remote JSON caches, JSON output, optional `config.toml`. |
| Terminal rendering | `unicode-width`, `owo-colors` | Accurate wide-char display columns and `NO_COLOR`-aware styling. |
| Hashing, paths & HTTP | `sha2`, `directories`, `regex`, `ureq`, `libc` | Cache keys/SHA-256 checks, platform paths, extraction, downloads, `ioctl`/`killpg`. |
| Testing | `insta`, `assert_cmd`, `predicates`, `tempfile` | Snapshot verification and isolated end-to-end CLI tests. |

---

## 4. Core Data Model

All modules exchange serializable types from [`src/model.rs`](../../src/model.rs). Every span stores a half-open UTF-8 byte range (`ByteSpan { start, end }`) pointing back into the raw input string.

| Type | Role |
|---|---|
| `ByteSpan` | Half-open byte range `[start, end)` into the original command string. |
| `SourceProvenance` | Tagged enum identifying the exact origin of an explanation. |
| `OptionSpec` | Short/long flag aliases, argument name, `ArgCardinality` (`None`/`Required`/`Optional`), single-line `summary`, full `description`. |
| `SubcommandSpec` | Subcommand name, summary, and optional hyphenated doc reference. |
| `ParsedDoc` | Normalized documentation record shared across builtins, local cache, `man`, `--help`, remote cache, and corpus packs. |
| `ExplainedSpan` | Matched token with `ByteSpan`, `SpanKind`, summary/description, `SourceProvenance`, optional `group_id`, and nesting `depth`. |
| `Hint` | Non-fatal diagnostic (`code`, `message`, optional `suggested_command`), emitting `os_mismatch`, `shell_mismatch`, `try_target_os`, or `offline_mode`. |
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

Complete flag documentation lives in [`docs/user/cli-reference.md`](../user/cli-reference.md). Key points for maintainers:

- Global options are declared with `global = true` in [`src/cli.rs`](../../src/cli.rs), alongside `trailing_var_arg = true` on `Cli::args` — so global flags must appear before the command string.
- Platform paths honor `XDG_CONFIG_HOME`, `XDG_CACHE_HOME`, and `XDG_DATA_HOME` on all OSes, falling back to `directories::ProjectDirs` (`~/Library/Application Support/explainshell-cli` and `~/Library/Caches/explainshell-cli` on macOS; `~/.config`, `~/.cache`, and `~/.local/share` on Linux).
- `corpus fetch` accepts `<os>`, `--all` (`ubuntu` only), `--sections` (filtered to `1,5,6,7,8`), `--name`, and `--out`. Without `--all`, it fetches the built-in 139-command core preset (there is no `--core` flag).

Real output captured on macOS (`explain --offline --help-fallback never --format diagram --width 100 "tar -xzf app.tgz -C /opt"`):

```text
tar -xzf app.tgz -C /opt
└┬┘  ││└───┬───┘ └──┬──┘
 │   ││    │        └─ In c and r mode, this changes the directory before adding the following files
 │   ││    │           (/opt)  [local man: tar(1) · macOS]
 │   ││    └─ Read the archive from or write the archive to the specified file (app.tgz)
 │   ││       [local man: tar(1) · macOS]
 │   │└─ (c mode only) Compress the resulting archive with gzip(1)  [local man: tar(1) · macOS]
 │   └─ Extract to disk from the archive  [local man: tar(1) · macOS]
 └─ manipulate tape archives  [local man: tar(1) · macOS]
```

More real examples (fixture corpus cross-OS fallback, footnote mode, `plain`, and `json`) live in [`rendering.md`](rendering.md).

---

## 6. Developer Deep-Dives

| Document | Covers |
|---|---|
| [`parsing-and-matching.md`](parsing-and-matching.md) | `brush-parser` tokenization & validation, segment grouping, flag clustering, subcommands, wrapper unwrapping, and command quirk rules. |
| [`resolution-and-extraction.md`](resolution-and-extraction.md) | OS-aware resolution cascade, hints, embedded builtins, `mandoc`/pure-Rust roff extractors, and `--help` security model. |
| [`storage-and-corpus.md`](storage-and-corpus.md) | Zero-daemon split storage, platform/XDG layout, `config.toml`, local/remote JSON caches, SQLite corpus DDL, build/fetch/install pipelines. |
| [`rendering.md`](rendering.md) | `diagram` geometry, wrapping, footnote fallback, `plain` & `json` formats, latency targets, and edge cases. |
| [`testing.md`](testing.md) | Test suites, fixtures, `insta` snapshot workflow, recall benchmark, and CI workflows. |
| [`extending.md`](extending.md) | Step-by-step recipes for wrappers, quirks, builtins, OS targets, provenance/span kinds, CLI flags, config keys, and versioning. |

---

## 7. Known Limitations & Future Work

### Known Limitations
- `corpus fetch --all` currently supports `ubuntu` only (via its official gzipped directory index); `arch`, `freebsd`, and `macos` use the built-in core preset or local `corpus build <dir>`.
- `corpus install <pack> --from <url-or-file>` requires an explicit `--from` path or URL; automatic `.sha256` verification runs for local files only.
- `--full` expands option descriptions in inline `diagram` mode and `json`, while footnote diagrams and `plain` render single-line summaries. Moreover, `diagram.rs` currently sizes `max_label_len` from `summary` rather than `description` when aligning badges.
- Command and process substitutions (`$(...)`, `` `...` ``, `<(...)`, `>(...)`) emit a single `SpanKind::Substitution` summary span rather than recursively breaking out the inner command's individual flags.
- `AppConfig::load` silently discards unreadable/malformed `config.toml` files and unrecognized enum strings.
- `corpus build` strips `.bz2` suffixes when parsing filenames, but `decompress_if_needed` currently decodes only `.gz`, `.xz`, and `.zst`.

### Future Work
- **Interactive TUI mode:** Step through tokens with arrow keys, expand full manpage excerpts, and live-edit commands.
- **Optional LLM fallback:** Strictly opt-in, user-configured provider to summarize complex pipelines or explain unknown flags, tagged with its own provenance variant.

## See also

- [Testing](testing.md) — running tests, snapshots, and the recall benchmark
- [Extending](extending.md) — cookbook for adding features
- [Contributing](../../CONTRIBUTING.md) — workflow, checks, and docs-sync checklist
- [User guide](../README.md#user-guide) — user-facing installation, usage, and configuration docs
