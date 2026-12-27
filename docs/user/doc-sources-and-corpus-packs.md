[Docs home](../README.md) › User guide › Documentation sources & corpus packs

# Documentation sources & corpus packs

`explain` is **local-first**: by default it explains commands using the documentation installed on your own machine so BSD vs. GNU flag differences match what you actually run. When a command is missing locally—or when you explicitly ask for another OS—it can use offline SQLite corpus packs or fetch individual man pages on demand.

## How lookup works

`explain` resolves every command through a strict **5-tier chain** and **stops at the first tier that matches**. Whenever a command can be resolved locally (builtin, local `man` page, or `--help`), `explain` never opens corpus packs or touches the network—keeping explanations accurate for your machine and fast.

```mermaid
flowchart TD
    A["Command to explain"] --> B{"--os matches host<br/>(or omitted)?"}
    B -->|Yes| C["1. Shell grammar & builtins"]
    C --> D["2. Local man page / --help (cached)"]
    D --> E["3. Installed corpus packs"]
    E --> F["4. Remote cache / upstream fetch<br/>(unless --offline)"]
    F --> H["Unmatched + hint"]

    B -->|No| I["3. Matching installed corpus packs"]
    I --> J["4. Remote cache / upstream fetch<br/>(unless --offline)"]
    J --> L["5. Shell builtins fallback"]
    L --> H
```

### The 5-tier resolve chain

| Tier | Source | Used when | What is checked inside this tier |
|---|---|---|---|
| **1** | **Embedded shell builtins** (POSIX, Bash, Zsh, Fish) | Default / host OS (and not `--source corpus`) | Base command name |
| **2** | **Local documentation** (`man` page, then `--help`, both cached under `local/`) | Default / host OS (and not `--source corpus`) | Hyphenated `man` (`git-commit`, `string-match`) → base `man` → base `--help` → nested `--help` (only if parent lists the subcommand) |
| **3** | **Installed offline SQLite corpus packs** | Not `--source local` | Hyphenated entry → base command name |
| **4** | **Remote JSON cache → upstream HTTP fetch** | Not `--source local`, and either `--os <other_os>` or `--source auto` | Hyphenated entry → base command name (skips HTTP if `--offline` or `online_fallback = false`) |
| **5** | **Embedded shell builtins fallback** | `--os <other_os>` or `--source corpus` (when Tiers 3–4 missed) | Base command name |

If all enabled tiers miss, the command is marked `[unmatched]` (never silently dropped).

### Fallback & subcommand rules

- **Locally resolvable commands stay strictly local:** If a command is a shell builtin or has a local `man` page or `--help`, `explain` stops in Tier 1 or 2 and makes **zero network calls**—even when followed by positional arguments like `fd fish` or `grep pattern`.
- **Subcommands vs. positional operands:** Within each tier, hyphenated subcommands (`git commit` → `git-commit`, `string match` → `string-match`) are checked before the base command, and nested `--help` probing (`docker compose up`) runs only when the local command explicitly lists that subcommand. Ordinary positional operands stay in the same tier instead of triggering speculative corpus or remote lookups.
- **Offline corpus short-circuits the network:** Installed corpus packs are only consulted when local docs miss (or when `--source corpus` or `--os <other_os>` skips local docs). A corpus hit stops in Tier 3 and never triggers a remote fetch.
- **When remote lookup happens (and caching):** Remote lookup runs only when neither local docs nor installed corpus packs match (and neither `--offline`, `--source local`, nor `online_fallback = false` is set, and not `--source corpus` on the host OS). Successful fetches and confirmed upstream misses (`404`/`410`/CGI no-results, cached for 24 hours) are stored under `remote/` so repeated lookups stay fast.
- **Builtin fallback for cross-OS / `--source corpus`:** When local docs are skipped (`--os <other_os>` or `--source corpus`), target-OS corpus packs and remote docs get priority first; embedded shell builtins act as Tier 5 fallback so commands like `cd` or `export` still resolve instead of appearing as `[unmatched]`.
- **Hints are always offline:** If a locally resolved command has an unrecognized flag (e.g., `sed --in-place` on macOS), `os_mismatch` hints only inspect already-installed local corpus packs—never the network.

## Controlling sources and network access

| Flag | Effect |
|---|---|
| `--os <OS>` | Target `ubuntu`, `arch`, `freebsd`, or `macos` (see aliases below). Passing your host OS behaves identically to omitting `--os`. |
| `--shell <SHELL>` | Target `auto`, `posix`, `bash`, `zsh`, or `fish` for embedded builtins and Fish-bundled local man pages. `auto` checks the parent shell process first, then `$SHELL`. |
| `--offline` | Disables all upstream HTTP requests for this run. Still reads local docs, cached remote pages, and installed corpus packs. |
| `--source local` | Stops after local `man` and `--help` (never opens corpus packs or makes HTTP requests). |
| `--source corpus` | Skips local `man` and `--help`, using corpus packs (and remote lookup when targeting another OS). |
| `--corpus <pack>` | Pins a specific installed corpus pack instead of using `corpus_order` or OS matching. |
| `--help-fallback <policy>` | `auto` (default), `always`, or `never`. |

To stay offline by default, set `online_fallback = false` in `config.toml` (see [Configuration](configuration.md)).

### Safety guarantees for `--help` probing

When a local man page is missing, `explain` may run `<binary> --help` to extract options. In default `auto` mode:

- Only absolute, trusted directories on `PATH` are accepted (no relative paths, no explicit `/path/to/bin`, no `/tmp` or world-writable directories without the sticky bit).
- No arguments from your command line are ever forwarded—only verified subcommands followed by `--help`.
- The subprocess runs with a cleared, minimal environment, null stdin, a **500 ms** timeout (killed as a process group), and a **512 KiB** output cap per stream.
- A denylist of 20 side-effecting legacy commands (such as `rm`, `dd`, `kill`, `passwd`, `shutdown`, `reboot`, `yes`) is never probed—even in `always` mode.
- Pass `--help-fallback never` to disable probing completely.

## Supported OS sources

| `--os` value | Accepted aliases | Upstream source |
|---|---|---|
| `ubuntu` | `ubuntu-noble`, `ubuntu-24.04`, `ubuntu24`, `debian` | `manpages.ubuntu.com` (Ubuntu Noble gzipped roff) |
| `arch` | `archlinux`, `arch-linux` | `man.archlinux.org` (raw roff) |
| `freebsd` | `bsd` | `man.freebsd.org` (ASCII CGI) |
| `macos` | `mac`, `darwin`, `osx` | `man.freebsd.org` macOS manpath (ASCII CGI) |

## Corpus packs

A corpus pack is a single read-only SQLite `.db` file containing pre-parsed man pages. There is no background daemon and no hosted pack store—everything is fetched or built on your machine.

### Fetch a pack from upstream

```sh
# Built-in core preset (139 common Linux/GNU/DevOps utilities)
explain corpus fetch ubuntu

# Full section index (currently supported for ubuntu only)
explain corpus fetch ubuntu --all --sections 1,8

# Custom pack name or output path
explain corpus fetch arch --name arch-core
```

> Note: There is no `--core` flag. Omitting `--all` automatically uses the built-in core preset. `--sections` accepts digits from `1,5,6,7,8`.

### Build a pack from local man pages or an archive

```sh
explain corpus build /usr/share/man --name ubuntu-24.04 --os "Ubuntu 24.04"
explain corpus build ./manpages.tar.gz --name my-distro --os "My Linux"
```

Accepted archives: `.tar`, `.tar.gz` / `.tgz`, `.tar.xz` / `.txz`, and `.tar.zst`. By default, `corpus build` uses the fast pure-Rust roff extractor; pass `--use-mandoc` to use `mandoc` when available.

### Install a `.db` or `.db.zst` pack

```sh
explain corpus install ubuntu-24.04 --from ./ubuntu-24.04.db.zst
explain corpus install ubuntu-24.04 --from https://example.com/ubuntu-24.04.db.zst
```

For **local file** installs, if a companion `<file>.sha256` sidecar exists next to the file, `explain` verifies the checksum before installing. (HTTP(S) URL installs do not fetch or verify `.sha256` sidecars.)

### List, inspect, rebuild, and remove packs

```sh
explain corpus list
explain corpus info ubuntu-24.04
explain corpus rebuild ubuntu-24.04   # or --all (offline, schema v2 packs)
explain corpus remove ubuntu-24.04
```

`corpus list` and `corpus info` compare each pack's recorded `extractor_version` fingerprint against the current binary and mark older packs as `[outdated]`. Schema v2 packs store compressed raw sources alongside parsed docs, so `explain corpus rebuild` reparses them offline in place with no re-download or original tarball required. Legacy schema v1 packs remain readable at query time, and must be re-fetched, rebuilt with `corpus build`, or reinstalled once to upgrade to schema v2.

To control which pack wins when multiple packs are installed and `--corpus` is omitted, set `corpus_order` in [`config.toml`](configuration.md):

```toml
corpus_order = ["ubuntu-24.04", "arch"]
```

## See also

- [Usage](usage.md) — reading provenance badges and hints
- [CLI reference](cli-reference.md) — exact flags for `explain corpus`
- [Configuration](configuration.md) — `config.toml` and cache paths
- [Resolution & extraction](../developer/resolution-and-extraction.md) — optional deep-dive into the resolver and extractor
- [Storage & corpus packs](../developer/storage-and-corpus.md) — optional deep-dive into the SQLite schema and build pipeline
