[Docs home](../README.md) › Developer guide › Resolution & extraction

# Resolution & Extraction

This document covers the OS-aware documentation lookup cascade, embedded shell docs, manpage extraction (`mandoc` + pure-Rust roff fallback), and the security model for `--help` probing.

---

## 1. OS-Aware Resolution Cascade (`src/resolver.rs`)

> [!IMPORTANT]
> **Architectural Invariant: Strict Tier-by-Tier Local-First Resolution**
>
> This cascade is a non-negotiable correctness and performance constraint—do not break it when changing `src/resolver.rs` or `src/matcher/`.
>
> - **Never cross tiers speculatively:** Always check hyphenated subcommands (`base-sub1-sub2`, `base-sub1`) and then `base_cmd` *within the current tier* before moving to the next tier. Never query corpus packs or remote servers for `base-sub` before checking whether `base` resolves locally.
> - **Stop on first matching tier:** Once a command resolves in a tier, return immediately without consulting slower tiers.
> - **Why both correctness and speed depend on this:**
>   - *Correctness:* Host BSD/GNU/Fish documentation is never shadowed by corpus or remote decoys.
>   - *Performance:* Locally resolvable commands (such as `fd fish` or `echo hello`) incur zero corpus opens and zero HTTP requests.
> - **Single local-only exception:** After a local doc (`LocalMan` or `LocalHelp`) resolves with unmatched flags, `maybe_add_os_mismatch_hints` inspects already-installed local SQLite corpus packs to emit `os_mismatch` hints—never the network.

| Tier | Source | Active when | Lookup order inside tier |
|---|---|---|---|
| **1** | Embedded shell builtins (`data/shell_builtins.json`, shell-aware) | `source != corpus && target_matches_host()` | `base_cmd` |
| **2** | Local docs (`man` + local JSON cache, then `--help` + local JSON cache) | `source != corpus && target_matches_host()` | hyphenated `man` (`base-sub1-sub2`, `base-sub1`) → base `man` → base `--help` → nested local `--help` (only if parent lists the subcommand) |
| **3** | Installed offline SQLite corpus packs | `source != local` | hyphenated (`base-sub1-sub2`, `base-sub1`) → `base_cmd` |
| **4** | Remote JSON cache (`raw`/`parsed`/`misses`) → upstream HTTP fetch (unless `--offline`) | `source != local && (!target_matches_host() \|\| source == auto)` | hyphenated (`base-sub1-sub2`, `base-sub1`) → `base_cmd` |
| **5** | Embedded shell builtins fallback | `!(source != corpus && target_matches_host())` (i.e. `--os <other>` or `--source corpus`) | `base_cmd` |

`resolve_with_subcommands` uses this exact 5-tier cascade: it collects up to 2 candidate subcommand tokens, evaluates each enabled tier in order, and stops as soon as a base command resolves in that tier (so a local command with a positional argument like `fd fish` never falls through to corpus or remote). Nested `--help` subcommand probing runs only if hyphenated local lookup misses, the local base `ParsedDoc` lists that subcommand (`find_subcommand`), `source_mode != SourceMode::Corpus`, and `target_matches_host()`.

In `resolve_command`, lookup depends on whether `--os` matches the host OS (omitting `--os` behaves identically to passing `--os <host_os>`):

### Default or `--os <host_os>` (`target_matches_host() == true`)
1. **Embedded shell grammar & builtins** (`data/shell_builtins.json`) — zero I/O (only when `subcommands.is_empty()` and `source_mode != Corpus`). Uses the active `ShellDialect` (from `--shell`, `config.toml` `shell`, parent shell process, or `$SHELL`, defaulting to `posix`).
2. **Local `man` page (with local JSON cache)** — `resolve_local_man` locates the file first (searching `MANPATH`, then `/opt/homebrew/share/man`, `/usr/local/share/man`, `/usr/share/man`, and—when `shell == ShellDialect::Fish`—`/opt/homebrew/share/fish/man`, `/usr/local/share/fish/man`, `/usr/share/fish/man`, checking common section suffixes like `.1ssl` and `.1m` and rejecting empty/`.`/`..` or names containing `/` or `\`). On a miss, it queries `manpath -q` (fallback `manpath`) once per process via `OnceLock` and searches any remaining directories directly; only when `manpath` is unavailable does it fall back to `man -w <name>` (and then `man -w <section> <name>`). Section priority is **`1, 8, 6, 5`** so user/admin commands always win over C library section `3`. Before extracting, it stats the canonical file and checks `$XDG_CACHE_HOME/.../local/<sha256>.json` (keyed with `"local_man"`). Extracted docs are written through to the local JSON cache even when `--no-cache` bypassed reading.
3. **Local `--help` fallback (with local JSON cache)** — runs only when no local `man` page matches and `--help-fallback` allows it (Section 4). Resolves and stats the binary first, checks the local JSON cache (keyed with `"local_help"`), and writes through only when at least one of `options`, `subcommands`, or `summary` is non-empty.
4. **Installed SQLite corpus packs** — opened lazily read-only in `--corpus` or `config.toml` `corpus_order` priority, followed by any remaining installed packs.
5. **Remote JSON cache / upstream fetch for the host OS** — when `source_mode == Auto` and earlier tiers missed, checks `$XDG_CACHE_HOME/.../remote/{raw,parsed}/<os>/<name>.json` and `$XDG_CACHE_HOME/.../remote/misses/<os>/<name>.json` (unless `--no-cache`, reparsing offline from `remote/raw/` if `remote/parsed/` was swept after an extractor change) and, unless `--offline` (or `online_fallback = false`), fetches the host OS's manpage from its official upstream server, writing through to `remote/raw/` and `remote/parsed/` on success or `remote/misses/` (24-hour TTL) on confirmed `404`/`410`/CGI misses. Transport/DNS/timeout/`5xx` failures are never negatively cached.
6. **Explicit `Unmatched`** — emits a `try_target_os` hint suggesting `--os <default_alternative>` (listing all four supported OSes in `message`).

### Explicit Other OS (`--os <other_os>`)
Skips local `man` and local `--help` completely so host docs never leak into cross-OS results:
1. **Installed SQLite corpus packs matching `<other_os>`** — if `--corpus <pack>` is pinned, it is returned unconditionally. Otherwise, `corpus_order` matches by exact name or `<os_id>-` prefix, and remaining installed packs match by name/prefix **or** `os_label.to_ascii_lowercase().contains(os_id)`.
2. **Remote JSON cache for `<other_os>`** (unless `--no-cache`).
3. **On-demand upstream fetch for `<other_os>`** (unless `--offline`, writing through to the remote cache).
4. **Embedded shell builtins fallback** (only when `subcommands.is_empty()`).
5. **Explicit `Unmatched`** (emits an `offline_mode` hint when `--offline` prevented fetching; no hint when online).

### Mode Overrides
- **`--source local`:** stops after local `man` and `--help` (never touches corpus packs or remote servers). On `--os <other_os>`, only embedded builtins remain.
- **`--source corpus`:** skips local `man` and `--help`, uses corpus packs (and embedded builtins fallback for base commands). On the host OS, remote lookup is blocked (including for hyphenated subcommands). On `--os <other_os>`, remote cache/fetch is enabled.
- **`--offline` (or `online_fallback = false`):** disables all HTTP requests while still reading `RemoteCache` (unless `--no-cache`).
- **`--no-cache`:** sets `ctx.use_cache = false`, bypassing reads from **both** `LocalCache` and `RemoteCache` (while still writing through new results on extraction/fetch).

### Upstream Manpage Sources (`src/remote.rs`)

| `--os` value (aliases) | Upstream Endpoint | Format & `.so` Handling |
|---|---|---|
| `ubuntu` (`ubuntu-noble`, `ubuntu-24.04`, `ubuntu24`, `debian`) | `https://manpages.ubuntu.com/manpages.gz/noble/man{sec}/{name}.{sec}.gz` | Raw gzipped roff; follows `.so` redirects up to `so_depth < 2` |
| `arch` (`archlinux`, `arch-linux`) | `https://man.archlinux.org/man/{name}.raw` (302 auto-section, accepted only if in requested sections; fallback `{name}.{sec}.raw`) | Raw roff; does not follow `.so` redirects |
| `freebsd` (`bsd`) | `https://man.freebsd.org/cgi/man.cgi?query={name}&sektion={sec}&format=ascii` | Pre-rendered ASCII |
| `macos` (`mac`, `darwin`, `osx`) | `https://man.freebsd.org/cgi/man.cgi?query={name}&sektion={sec}&manpath=macOS+27.3.1&format=ascii` | Pre-rendered ASCII |

Default sections for single-page fetches: `1, 8, 6, 5`.

### OS-Label Detection & Hints

- **OS label (`detect_os_label`):** Cached once per process via `OnceLock` — `macOS <major>` via `sw_vers -productVersion` (fallback `"macOS"`) on macOS, `PRETTY_NAME` from `/etc/os-release` (fallback `"Linux"`) on Linux, or `std::env::consts::OS` elsewhere. Overridable via `os_label` in `config.toml`.
- **Host OS detection (`TargetOs::detect_host`):** `Macos` on macOS, `Freebsd` on FreeBSD, and on Linux maps `/etc/os-release` `ID=` (`ubuntu|debian|linuxmint|pop` → `Ubuntu`, `arch|manjaro|endeavouros` → `Arch`, others → `None`).
- **Hint codes (complete list of 4 emitted in `src/resolver.rs`):**
  - `os_mismatch`: emitted per unmatched flag when a command resolved from a local doc (`LocalMan` or `LocalHelp`) and a candidate corpus pack defines that flag.
  - `shell_mismatch`: emitted per unmatched flag when a command resolved as an embedded `ShellBuiltin` and another shell dialect's builtin defines that flag.
  - `try_target_os`: emitted when a command is unmatched on the host OS; `suggested_command` picks `TargetOs::default_alternative()` (`ubuntu` on macOS/FreeBSD, `macos` on Ubuntu/Arch).
  - `offline_mode`: emitted when `--os <other_os> --offline` cannot find a command in offline packs or remote cache.

---

## 2. Embedded Shell Grammar & Builtins (`data/shell_builtins.json`, `src/builtins.rs`)

Compiled directly into the binary via `include_str!` and indexed once via `OnceLock` by `(ShellDialect, name)`:

- **Operators (8):** `|`, `|&`, `&&`, `||`, `;`, `&`, `!`, `--`.
- **Keywords (16):** `if`, `then`, `elif`, `else`, `fi`, `for`, `in`, `do`, `done`, `while`, `until`, `case`, `esac`, `select`, `function`, `coproc`.
- **Redirections (17 exact keys + generic fd parser):** `>`, `>>`, `<`, `<>`, `>|`, `>&`, `<&`, `&>`, `&>>`, `<<<`, `<<`, `<<-`, `2>/dev/null`, `2>&1`, `>/dev/null`, `1>/dev/null`, `&>/dev/null`, plus generic handling for `N>file`, `N>>file`, `N>&M`, `N<file`, `N>|file`, `N<>file`, `N<&M`, `&>`, `&>>`, `<<<`, `<<`, `<<-`.
- **Builtins (64 entries across 51 command names):**
  - Base POSIX/Bash (51): `cd`, `export`, `echo`, `printf`, `set`, `unset`, `read`, `eval`, `exec`, `source`, `.`, `test`, `[`, `[[`, `trap`, `alias`, `unalias`, `local`, `declare`, `typeset`, `readonly`, `return`, `exit`, `break`, `continue`, `shift`, `pwd`, `umask`, `ulimit`, `wait`, `kill`, `jobs`, `fg`, `bg`, `true`, `false`, `:`, `type`, `command`, `builtin`, `hash`, `shopt`, `pushd`, `popd`, `dirs`, `getopts`, `let`, `history`, `mapfile`, `readarray`, `times`.
  - Bash override (1): `type`.
  - Zsh override (1): `type`.
  - Fish overrides (11): `type`, `set`, `command`, `builtin`, `read`, `echo`, `jobs`, `alias`, `pwd`, `umask`, `wait`.
- **Shell dialect lookup order:** `posix` → `[posix, bash]`; `bash` → `[bash, posix]`; `zsh` → `[zsh, posix, bash]`; `fish` → `[fish, posix, bash]`. Auto-detection checks the parent process name (`proc_name` on macOS, `/proc/<ppid>/comm` on Linux) before `$SHELL`, defaulting to `posix`.

---

## 3. Manpage Extraction (`src/extractor/`)

The same extraction pipeline powers on-demand local `man` resolution, remote roff fetches, and offline `corpus build`.

### Pre-Processing (`src/extractor/mod.rs`)
- **Decompression:** Automatically decodes `.gz`, `.xz`, and `.zst` by file extension or magic bytes (`1f 8b`, `fd 37 7a 58 5a 00`, `28 b5 2f fd`).
- **`.so` redirect resolution:** Detects pointer-only pages (`.so man1/other.1`), resolving relative paths against the man root (checking `.gz`/`.xz`/`.zst` under `man_root`, raw/`.gz` under `parent`) with cycle detection and `MAX_SO_DEPTH = 4`. If target resolution fails, returns the raw `.so` text as-is.

### Rendering Backends
1. **Primary — `mandoc` (`src/extractor/mandoc.rs`):** Availability is probed once per process with `mandoc -T ascii` on null stdin (avoiding `mandoc -V`, which exits `5` on macOS/BSD). Renders via `mandoc -T ascii -O width=120 -c` with `LC_ALL=C`, then strips TTY backspace overstrikes (`c\x08c`, `_\x08c`). Falls back to pure-Rust `roff` if unavailable or if `mandoc` yields zero options (also backfilling empty `summary`/`aliases`).
2. **Fallback — pure-Rust roff (`src/extractor/roff.rs`):** Used when `mandoc` is unavailable and as the default fast extractor for parallel `corpus build` (override with `--use-mandoc`). Supports legacy `man` (`.TH`, `.SH`, `.SS`, `.TP`, `.TQ`, `.IP`, `.HP`, `.B`, `.I`, `.BR`, `.IR`, `.BI`, `.IB`, `.RI`, `.RB`, `.SM`, `.SB`, `.PP`, `.LP`, `.P`, `.br`, `.RS`, `.RE`, `.nf`, `.fi`, `.sp`, `.PD`, `.ll`, `.in`, `.ti`, `.ds`, `.nr`, `.de`, `.if`, `.ie`, `.el`, `.ne`, `.hy`, `.nh`, `.ad`, `.na`), BSD `mdoc` (`.Dd`, `.Dt`, `.Os`, `.Sh`, `.Ss`, `.Nm`, `.Nd`, `.Pp`, `.It Fl`/`Ar`/`Cm`, `.Op`, `.Dq`, `.Sq`, `.Ql`, `.Xr`, `.Ex`, `.Sx`, `.Bl`, `.El`, `.Bd`, `.Ed`, `.Xc`, `.Xo`, `.Pa`, `.Va`, `.Ev`, `.Li`, `.Ic`, `.Em`, `.Sy`, `.No`, `.Ns`), comma-separated flag aliases, and escapes (`\fB`, `\fI`, `\fR`, `\fP`, `\f(XX`, `\-`, `\e`, `\~`, `\(em`, `\(en`, `\(aq`, `\(dq`, `\(bu`, `\(`, `\&`, `\^`, `\|`, `\!`, `\/`, `\ `, `\s`).

### Structural Parsing
- Splits uppercase unindented section headings (ignoring running headers containing triple spaces).
- **`NAME`:** extracts canonical command name, comma-separated aliases, and command summary.
- **`SYNOPSIS`:** infers `ArgCardinality::Required` hints for short flags shown with placeholders (`-f file`, `-C directory`).
- **Options:** scans `OPTIONS`, `COMMAND OPTIONS`, `GENERAL OPTIONS`, `FLAGS`, `PRIMARIES`, `COMMANDS`, `DESCRIPTION`, `TABLES`, any section ending in `" OPTIONS"` or `" FLAGS"`, and any section starting with `"OPTIONS "` or `"FLAGS "` (such as Cobra's `OPTIONS INHERITED FROM PARENT COMMANDS`). Parses two-column and indented-paragraph flag entries, merges aliases, keeps full text in `description`, and truncates `summary` via `make_summary` (`MAX_LEN = 78` bytes on a UTF-8 word boundary when a space exists after byte 24, plus a 3-byte `'…'` suffix if truncated — up to **81 bytes** total; skips sentence-ending periods before byte index `8` and abbreviations like `e.g.`, `i.e.`, `etc.`).
- **Subcommands:** extracts `ParsedDoc.subcommands` from `COMMANDS`, `SUBCOMMANDS`, `PORCELAIN COMMANDS`, and `MAIN PORCELAIN COMMANDS`.

---

## 4. `--help` Extraction & Security Model (`src/extractor/help.rs`)

Executing a binary to inspect `--help` is a security boundary:

| Guardrail | Enforcement |
|---|---|
| **Trusted `$PATH` only (`auto` mode)** | Rejects relative paths, explicit paths containing `/`, non-absolute `$PATH` entries, `/tmp`/`/var/tmp`/`/private/tmp`, and Unix world-writable dirs (`0o002`) without the sticky bit (`0o1000`); requires executable bits (`0o111`). Relaxed in `--help-fallback always` (explicit `/` paths bypass these checks). |
| **No user arguments** | Passes strictly `[verified_subcommands..., "--help"]`—never tokens from the user's command line. |
| **Isolated environment** | `stdin = null`, `env_clear()`, sets `LC_ALL=C`, `LANG=C`, `COLUMNS=120`, `NO_COLOR=1`, `PAGER=cat`, plus `PATH` and `HOME` if set in parent. |
| **Hard resource caps** | `500 ms` timeout (`HELP_TIMEOUT`) with Unix process-group kill (`process_group(0)` + `killpg(..., SIGKILL)` + `child.kill()` + `child.wait()`); `512 KiB` (`HELP_MAX_BYTES`) cap per stream (`stdout`/`stderr` capped independently; prefers longer or non-empty `stdout`). |
| **Denylist (20 names)** | `yes`, `reboot`, `shutdown`, `halt`, `poweroff`, `killall`, `kill`, `pkill`, `rm`, `dd`, `mkfs`, `fdisk`, `parted`, `passwd`, `su`, `login`, `init`, `telinit`, `wall`, `write`. Enforced in **both** `auto` and `always` modes against the raw command name (so `/bin/rm` under `always` bypasses it, whereas `rm` does not). |
| **Opt-out** | `--help-fallback never` guarantees zero command probing. |

Captured output is parsed as a state machine (`Preamble` → `Usage:` → `Options:`/`Flags:` → `Commands:`/`Subcommands:`) covering GNU, Rust `clap` (including multi-line descriptions), Go `cobra`, Python `click`, and `argparse` conventions.

## See also

- [Architecture](architecture.md) — system overview and core data model
- [Storage & corpus packs](storage-and-corpus.md) — local/remote cache envelopes and SQLite corpus schema
- [Extending](extending.md) — adding a new `--os` target or builtin
