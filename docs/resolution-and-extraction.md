# Resolution & Extraction

← Back to [DESIGN.md](../DESIGN.md)

This document covers the local-first documentation lookup cascade, embedded shell docs, manpage extraction (`mandoc` + pure-Rust roff fallback), and the security model for `--help` probing.

---

## 1. OS-Aware Resolution Cascade (`src/resolver.rs`)

Resolution depends on whether `--os` matches the host OS (omitting `--os` behaves identically to passing `--os <host_os>`):

### Default or `--os <host_os>` (`target_matches_host() == true`)
1. **Embedded shell grammar & builtins** (`data/shell_builtins.json`) — zero I/O.
2. **Local JSON cache** (`$XDG_CACHE_HOME/explainshell-cli/local/<sha256>.json`) — validated against source file `(mtime_unix_ns, size_bytes)` and `EXTRACTOR_VERSION`.
3. **Local `man` page** — searches `MANPATH` (plus `/opt/homebrew/share/man`, `/usr/local/share/man`, `/usr/share/man`) directly first to avoid spawning `man`, then falls back to `man -w <section> <name>`. Section priority is **`1, 8, 6, 5`** so user/admin commands always win over C library section `3` (e.g., `printf(1)` over `printf(3)`). Extracted docs are written through to the local JSON cache.
4. **Local `--help` fallback** — runs only when no local `man` page matches and `--help-fallback` allows it (Section 4). Results are written through to the local JSON cache.
5. **Installed SQLite corpus packs** (`$XDG_DATA_HOME/explainshell-cli/corpora/*.db`) — opened lazily read-only in `--corpus` or `config.toml` `corpus_order` priority, followed by any remaining installed packs.
6. **Remote JSON cache / upstream fetch for the host OS** — unless `--offline` (or `online_fallback = false`), fetches the host OS's own manpage from its official upstream server (e.g., healing minimal Docker/VM images without `man` pages) and caches the parsed JSON under `$XDG_CACHE_HOME/explainshell-cli/remote/<os>/`.
7. **Explicit `Unmatched`** — never silently dropped; emits a `try_target_os` hint asking the user to specify `--os <ubuntu|arch|freebsd|macos>` if the command belongs to another OS.

### Explicit Other OS (`--os <other_os>`)
Skips local `man` and local `--help` completely so host docs never leak into cross-OS results:
1. **Installed SQLite corpus packs matching `<other_os>`** (by `--corpus`, pack name prefix, or `os_label`).
2. **Remote JSON cache for `<other_os>`** (`$XDG_CACHE_HOME/explainshell-cli/remote/<os>/`).
3. **On-demand upstream fetch for `<other_os>`** (unless `--offline`).
4. **Embedded shell builtins fallback** (for commands like `export` or `set`).
5. **Explicit `Unmatched`** (with an `offline_mode` hint when `--offline` prevented fetching).

### Upstream Manpage Sources (`src/remote.rs`)

| `--os` value (aliases) | Upstream Endpoint | Format |
|---|---|---|
| `ubuntu` (`ubuntu-noble`, `ubuntu-24.04`, `debian`) | `https://manpages.ubuntu.com/manpages.gz/noble/man{sec}/{name}.{sec}.gz` | Raw gzipped roff (`.so` followed up to depth 2) |
| `arch` (`archlinux`) | `https://man.archlinux.org/man/{name}.raw` (302 auto-section, fallback `{name}.{sec}.raw`) | Raw roff |
| `freebsd` (`bsd`) | `https://man.freebsd.org/cgi/man.cgi?query={name}&sektion={sec}&format=ascii` | Pre-rendered ASCII |
| `macos` (`mac`, `darwin`, `osx`) | `https://man.freebsd.org/cgi/man.cgi?query={name}&sektion={sec}&manpath=macOS+27.3.1&format=ascii` | Pre-rendered ASCII |

Overrides:
- `--source local`: stops after step 4 (never touches SQLite corpus packs or remote servers).
- `--source corpus`: skips local `man` and `--help` (uses corpus packs and, when targeting another OS, remote cache/fetch).
- `--offline`: disables all HTTP requests.

### OS-Label Detection & Hints

- **OS label:** Cached once per process—`macOS <major>` via `sw_vers -productVersion` on macOS, `PRETTY_NAME` from `/etc/os-release` on Linux. Overridable via `os_label` in `config.toml`.
- **OS-mismatch hint (`code: "os_mismatch"`):** When a command resolves locally (e.g., BSD `sed(1)`) and one or more flags remain `Unmatched`, the resolver checks installed corpus packs for that command. If a corpus defines the flag (e.g., GNU `sed --in-place`), it emits a hint suggesting `explainshell --corpus <pack> "<original command>"`.
- **Target-OS hint (`code: "try_target_os"`):** When a command is unmatched on the host OS, suggests re-running with `--os <alt>` rather than silently guessing another distro.
- **Offline hint (`code: "offline_mode"`):** When `--os <other_os> --offline` cannot find a command locally in cache or corpus packs.

---

## 2. Embedded Shell Grammar & Builtins (`data/shell_builtins.json`, `src/builtins.rs`)

Compiled directly into the binary via `include_str!` and indexed once via `OnceLock`:

- **Operators:** `|`, `|&`, `&&`, `||`, `;`, `&`, `!`, `--`.
- **Keywords:** `if`, `then`, `elif`, `else`, `fi`, `for`, `in`, `do`, `done`, `while`, `until`, `case`, `esac`, `select`, `function`, `coproc`.
- **Redirections:** Exact lookup for common idioms (`2>/dev/null`, `2>&1`, `>/dev/null`, `&>/dev/null`, `<<<`, `<<`, `<<-`, …) plus a generic fd-aware parser handling arbitrary `N>file`, `N>>file`, `N>&M`, `N<file`, `N>|file`, `N<>file`, `N<&M`.
- **Builtins:** 45+ POSIX and Bash builtins (`cd`, `export`, `echo`, `printf`, `set`, `unset`, `read`, `eval`, `exec`, `source`, `.`, `test`, `[`, `[[`, `trap`, `alias`, `unalias`, `local`, `declare`, `typeset`, `readonly`, `return`, `exit`, `break`, `continue`, `shift`, `pwd`, `umask`, `ulimit`, `wait`, `kill`, `jobs`, `fg`, `bg`, `true`, `false`, `:`, `type`, `command`, `builtin`, `hash`, `shopt`, `pushd`, `popd`, `dirs`, `getopts`, `let`, `history`, `mapfile`, `readarray`, `times`) with common flags (e.g., `set -euo`, `read -r/-p/-a/-d/-n/-s/-t/-u`, `test -e/-f/-d/-L/-r/-w/-x/-s/-z/-n`).

---

## 3. Manpage Extraction (`src/extractor/`)

The same extraction pipeline powers both on-demand local `man` resolution and offline `corpus build`.

### Pre-Processing (`src/extractor/mod.rs`)
- **Decompression:** Automatically decodes `.gz`, `.xz`, and `.zst` by file extension or magic bytes.
- **`.so` redirect resolution:** Detects pointer-only pages (`.so man1/other.1`), resolving relative paths against the man root with cycle detection and a max depth of `4`.

### Rendering Backends
1. **Primary — `mandoc` (`src/extractor/mandoc.rs`):** Availability is probed once per process with `mandoc -T ascii` on null stdin (avoiding `mandoc -V`, which exits `5` on macOS/BSD). Renders both legacy `man` and BSD `mdoc` macros via `mandoc -T ascii -O width=120 -c`, then strips TTY backspace overstrikes (`c\x08c`, `_\x08c`).
2. **Fallback — pure-Rust roff (`src/extractor/roff.rs`):** Used when `mandoc` is unavailable, as the default fast extractor for parallel `corpus build` (override with `--use-mandoc`), and as a fallback if `mandoc` yields zero options. Supports legacy `man` (`.TH`, `.SH`, `.SS`, `.TP`, `.TQ`, `.IP`, `.HP`, `.B`/`.I`/`.BR`/`.IR`), BSD `mdoc` (`.Dt`, `.Sh`, `.Nm`, `.Nd`, `.It Fl`/`Ar`/`Cm`, `.Op`, `.Dq`, `.Sq`, `.Ql`, `.Xr`), comma-separated flag aliases (`.It Fl z , Fl -gzip`), and inline escapes (`\fB`, `\fI`, `\fR`, `\-`, `\e`, `\(em`, `\(en`, `\s`).

### Structural Parsing
- Splits uppercase unindented section headings (ignoring running headers containing triple spaces).
- **`NAME`:** extracts canonical command name, comma-separated aliases, and command summary.
- **`SYNOPSIS`:** infers `ArgCardinality::Required` hints for short flags shown with placeholders (`-f file`, `-C directory`).
- **`OPTIONS` / `COMMAND OPTIONS` / `GENERAL OPTIONS` / `FLAGS` / `PRIMARIES` / `COMMANDS` / `DESCRIPTION`:** parses both two-column (`-f, --file FILE    read from FILE`) and indented-paragraph (`.TP` / `.It Fl`) flag entries, merging aliases, preserving full text in `description`, and trimming `summary` to a concise single-line clause (≤ 78 bytes on a UTF-8 word boundary, skipping abbreviations like `e.g.`, `i.e.`, `etc.`).
- **`COMMANDS` / `SUBCOMMANDS`:** populates `ParsedDoc.subcommands` for safe multi-level subcommand probing.

---

## 4. `--help` Extraction & Security Model (`src/extractor/help.rs`)

Executing a binary to inspect `--help` is a security boundary. In `--help-fallback auto` mode, every probe must pass all guardrails:

| Guardrail | Enforcement |
|---|---|
| **Trusted `$PATH` only** | Rejects relative paths (`./foo`), explicit paths containing `/`, non-absolute `$PATH` entries, `/tmp`/`/var/tmp`/`/private/tmp`, and world-writable directories without the sticky bit (relaxed only with `--help-fallback always`). |
| **No user arguments** | Passes strictly `[verified_subcommands..., "--help"]`—never tokens from the user's command line. |
| **Isolated environment** | `stdin = null`, `env_clear()`, minimal `LC_ALL=C`, `LANG=C`, `COLUMNS=120`, `NO_COLOR=1`, `PAGER=cat`, plus `PATH`/`HOME`. |
| **Hard resource caps** | `500 ms` timeout with Unix process-group kill (`process_group(0)` + `killpg(..., SIGKILL)`); `512 KiB` capture limit per stream. |
| **Denylist** | Never probes side-effecting legacy names (`yes`, `reboot`, `shutdown`, `halt`, `poweroff`, `killall`, `kill`, `pkill`, `rm`, `dd`, `mkfs`, `fdisk`, `parted`, `passwd`, `su`, `login`, `init`, `telinit`, `wall`, `write`). |
| **Opt-out** | `--help-fallback never` guarantees zero command probing. |

Captured output is parsed as a state machine (`Preamble` → `Usage:` → `Options:`/`Flags:` → `Commands:`/`Subcommands:`) covering GNU, Rust `clap` (including multi-line descriptions), Go `cobra`, Python `click`, and `argparse` conventions.
