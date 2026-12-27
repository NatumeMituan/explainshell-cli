[Docs home](../README.md) › User guide › Documentation sources & corpus packs

# Documentation sources & corpus packs

`explain` is **local-first**: by default it explains commands using the documentation installed on your own machine so BSD vs. GNU flag differences match what you actually run. When a command is missing locally—or when you explicitly ask for another OS—it can use offline SQLite corpus packs or fetch individual man pages on demand.

## How lookup works

```mermaid
flowchart TD
    A["Command to explain"] --> B{"--os matches host<br/>(or omitted)?"}
    B -->|Yes| C["1. Shell grammar & builtins"]
    C --> D["2. Local man page (cached)"]
    D --> E["3. Sandboxed --help (cached)"]
    E --> F["4. Installed corpus packs"]
    F --> G["5. Remote cache / upstream fetch<br/>(unless --offline)"]
    G --> H["Unmatched + hint"]

    B -->|No| I["1. Matching installed corpus packs"]
    I --> J["2. Remote cache for target OS"]
    J --> K["3. Upstream fetch for target OS<br/>(unless --offline)"]
    K --> L["4. Shell builtins fallback"]
    L --> H
```

- **Host OS (default, or `--os <your-os>`):** Checks embedded shell builtins, local `man` pages (cached under `local/`), sandboxed `--help` probing (cached under `local/`), installed corpus packs, and finally your host OS's remote cache/upstream server (helpful in minimal Docker images without `man` pages).
- **Another OS (e.g., `--os ubuntu` on macOS):** Skips local `man` and local `--help` completely so host docs never mix into cross-OS results. Looks strictly in corpus packs matching that OS, that OS's remote cache, and (unless `--offline`) its upstream server—falling back only to embedded shell builtins.
- **Unmatched tokens** are never silently dropped; they appear as `[unmatched]`.

## Controlling sources and network access

| Flag | Effect |
|---|---|
| `--os <OS>` | Target `ubuntu`, `arch`, `freebsd`, or `macos` (see aliases below). Passing your host OS behaves identically to omitting `--os`. |
| `--shell <SHELL>` | Target `auto`, `posix`, `bash`, `zsh`, or `fish` for embedded builtins and Fish-bundled local man pages. `auto` checks the parent shell process first, then `$SHELL`. |
| `--offline` | Disables all upstream HTTP requests for this run. Still reads local docs, cached remote pages, and installed corpus packs. |
| `--source local` | Stops after local `man` and `--help` (never opens corpus packs or makes HTTP requests). |
| `--source corpus` | Skips local `man` and `--help`, using corpus packs (and remote lookup when targeting another OS, or for hyphenated subcommands like `git-commit`). |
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
