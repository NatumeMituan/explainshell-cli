[Docs home](../README.md) › Developer guide › Storage & corpus packs

# Storage & Corpus Packs

> **No background process runs.** SQLite (`rusqlite` with `bundled`) is linked directly into the `explain` binary as an in-process library. When `explain` is not running, `.db` packs sit idle on disk. On fallback—or when `maybe_add_os_mismatch_hints` checks installed packs for an unmatched flag after local resolution—a pack is opened read-only, queried, and closed on exit.

---

## 1. Why Split Storage?

| Store | Backing Format | Rationale |
|---|---|---|
| **Local parse cache** (`local/<sha256>.json`) | Flat JSON files | Zero lock contention, human-inspectable, trivial to invalidate by `(mtime_unix_ns, size_bytes)`. |
| **Remote single-page cache** (`remote/<os>/<safe_name>.json`) | Flat JSON files | Persists on-demand upstream fetches so repeat cross-OS lookups work offline. |
| **Offline corpus packs** (`corpora/<pack>.db`) | Read-only SQLite `.db` | Single file (no inode bloat), `O(log N)` indexed many-to-one alias/section lookups without loading an index into RAM, standard `sqlite3` inspectability. |

---

## 2. Directory Layout & `AppConfig` (`src/cli.rs`)

`AppPaths::discover()` checks `std::env::var_os("XDG_*")` first on **all** platforms (including macOS), falling back to `directories::ProjectDirs::from("", "", "explainshell-cli")`:

| Store | Linux (default) | macOS (default) | `XDG_*` Override |
|---|---|---|---|
| Config file | `~/.config/explainshell-cli/config.toml` | `~/Library/Application Support/explainshell-cli/config.toml` | `$XDG_CONFIG_HOME/explainshell-cli/config.toml` |
| Local cache | `~/.cache/explainshell-cli/local/<sha256>.json` | `~/Library/Caches/explainshell-cli/local/<sha256>.json` | `$XDG_CACHE_HOME/explainshell-cli/local/` |
| Remote cache | `~/.cache/explainshell-cli/remote/<os>/<name>.json` | `~/Library/Caches/explainshell-cli/remote/<os>/<name>.json` | `$XDG_CACHE_HOME/explainshell-cli/remote/` |
| Corpus packs | `~/.local/share/explainshell-cli/corpora/<pack>.db` | `~/Library/Application Support/explainshell-cli/corpora/<pack>.db` | `$XDG_DATA_HOME/explainshell-cli/corpora/` |
| Manifest | `<corpora_dir>/manifest.json` | `<corpora_dir>/manifest.json` | `<corpora_dir>/manifest.json` |

If `ProjectDirs::from` returns `None`, relative `.config/explainshell-cli`, `.cache/explainshell-cli`, and `.local/share/explainshell-cli` paths are used.

### `AppConfig` fields

| Field | Type | Default | Behavior |
|---|---|---|---|
| `corpus_order` | `Vec<String>` | `[]` | Priority order for corpus packs when `--corpus` is omitted. |
| `help_fallback` | `Option<String>` | `None` → `Auto` | `"always"`, `"never"`, or `"auto"` (unrecognized values silently map to `Auto`). |
| `default_format` | `Option<String>` | `None` → `Auto` | `"diagram"`, `"plain"`, `"json"`, or `"auto"` (unrecognized values silently map to `Auto`). |
| `os_label` | `Option<String>` | `None` | Overrides `detect_os_label()` in provenance tags. |
| `online_fallback` | `Option<bool>` | `None` | `false` forces `ctx.offline = true` (`cli.offline \|\| config.online_fallback == Some(false)`). Still reads `RemoteCache` unless `--no-cache`; does not affect `corpus fetch` / `install`. |

`AppConfig::load` uses `.ok()` on both `fs::read_to_string` and `toml::from_str`, silently ignoring unreadable or malformed `config.toml` files and returning `AppConfig::default()`.

---

## 3. Flat JSON Caches

### Local JSON Cache (`src/storage/local_cache.rs`)
- **Cache key:** lowercase hex SHA-256 of `source_kind\0canonical_source_path\0[sub...\0]EXTRACTOR_VERSION` (`source_kind` is `"local_man"` or `"local_help"`).
- **Envelope:** `{ mtime_unix_ns: u128, size_bytes: u64, extractor_version: u16, doc: ParsedDoc }`.
- **Invalidation:** returns a hit only when `extractor_version`, `mtime_unix_ns`, and `size_bytes` all match current filesystem metadata.
- **Atomic write:** writes to `<key>.json.tmp.<pid>` and `rename(2)`s into `<key>.json`.
- **Management:** `explain cache stats` counts `*.json` files; `explain cache clear` deletes all regular files in `local/` (including any stale `*.tmp.<pid>`). `--no-cache` skips reading while still writing through.

### Remote JSON Cache (`src/remote.rs`)
- **Path:** `<cache_remote_dir>/<os.id()>/<safe_name>.json`, where `sanitize_cache_name` replaces characters outside `[A-Za-z0-9-_.]` with `_`.
- **Envelope:** `{ extractor_version: u16, fetched_at_unix_secs: u64, doc: ParsedDoc }`.
- **Invalidation:** checks **only** `extractor_version == EXTRACTOR_VERSION` (`fetched_at_unix_secs` is stored but never checked — no TTL).
- **Atomic write:** writes to `<safe_name>.json.tmp.<pid>` and renames into `<safe_name>.json`.
- **Management:** `explain cache stats` and `explain cache clear` inspect and clear `RemoteCache` alongside `LocalCache` (leaving `<os>` subdirectories intact). `--no-cache` skips reading `RemoteCache` too, while still writing through on a successful fetch.

---

## 4. SQLite Corpus Packs (`src/storage/corpus.rs`)

### Schema

```sql
CREATE TABLE metadata (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
-- Keys: schema_version ("1"), pack_name, os_label, built_at (UTC RFC 3339),
--       extractor_version, page_count, source_description

CREATE TABLE manpages (
    id          INTEGER PRIMARY KEY,
    canonical   TEXT NOT NULL,     -- e.g. "systemctl"
    section     INTEGER NOT NULL,  -- 1, 5, 6, 7, 8
    summary     TEXT NOT NULL,
    parsed_zstd BLOB NOT NULL,     -- zstd-compressed (level 3) ParsedDoc JSON
    UNIQUE(canonical, section)
);

CREATE TABLE mappings (
    alias      TEXT NOT NULL,      -- e.g. "egrep", "git-commit", "["
    section    INTEGER NOT NULL,
    manpage_id INTEGER NOT NULL REFERENCES manpages(id) ON DELETE CASCADE,
    priority   INTEGER NOT NULL DEFAULT 0, -- canonical: 100, .so redirect: 80, NAME alias: 50
    PRIMARY KEY(alias, section, manpage_id)
);

CREATE INDEX idx_mappings_lookup ON mappings(alias, section, priority DESC);
```

In `build_corpus_from_docs` (used by `corpus fetch`), there is no build-time `.so` redirect table: `fetch_ubuntu` resolves `.so` redirects at fetch time and appends redirected names to `doc.aliases`, so they receive priority `50` rather than `80`.

### Query Path
- Opens strictly with `OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX` and executes `PRAGMA query_only = ON;`.
- Orders matches by `CASE mp.section` (`1, 8, 6, 5, 7, 4, 3, 2`, `ELSE 8`), then `priority DESC`, `LIMIT 1`, and zstd-decompresses `parsed_zstd` on demand. (The `SECTION_PRIORITY` constant also lists `9`, which maps via `ELSE 8`.)

### Build Pipeline (`explain corpus build`)
- Accepts a directory tree or a `.tar` / `.tar.gz` / `.tgz` / `.tar.xz` / `.txz` / `.tar.zst` archive (any other extension is treated as uncompressed `.tar`).
- Directory walks skip subdirectories under a path ending in `man` when `!name.starts_with("man") && name.len() <= 5` (longer names like `pt_BR.UTF-8` and archive paths are not skipped).
- Filters first section digit to `1, 5, 6, 7, 8` and strips `.gz`/`.xz`/`.zst`/`.bz2` suffixes (note: `decompress_if_needed` currently decodes only `.gz`, `.xz`, and `.zst`, not `.bz2`).
- Extracts pages in parallel using the global `rayon` thread pool (pure-Rust `roff` by default; pass `--use-mandoc` to invoke `mandoc`).
- Writes into `out_path.with_extension("db.tmp")` inside a SQLite transaction, commits, then executes `CREATE INDEX idx_mappings_lookup ...; PRAGMA journal_mode = DELETE; ANALYZE; VACUUM;` (no `-wal`/`-shm` sidecars) and atomically renames into place.
- Updates `manifest.json` when writing to the default `<corpora_dir>/<name>.db` destination.

### Fetch & Install
- **`explain corpus fetch <os>`:** Downloads manpages directly from official upstream servers using a bounded `rayon` pool (`6` threads for the default core preset of 139 commands in `CORE_COMMANDS`, `8` threads for `--all`) and compiles them into a single-file SQLite `.db` pack via `build_corpus_from_docs`. There is no `--core` flag. `--all` scrapes the full section index for `ubuntu` only. Updates `manifest.json` for default-destination installs.
- **`explain corpus install <pack> --from <url-or-file>`:** Accepts `.db` or `.db.zst` (detecting zstd by `.zst` suffix or magic bytes `28 b5 2f fd`). For local files with a companion `<source>.sha256` sidecar, verifies the SHA-256 of the raw (pre-decompression) bytes; HTTP(S) installs do not verify `.sha256`. Writes `<pack>.db.tmp`, checks metadata via `read_pack_info` (does not validate `mappings`, `idx_mappings_lookup`, or `schema_version` value), renames into `<pack>.db`, and updates `manifest.json`.
- **`manifest.json`:** Written atomically via `manifest.json.tmp` with `{ "packs": [{ "name", "os_label", "file", "sha256", "page_count", "built_at" }] }`, where `sha256` is the SHA-256 of the uncompressed `.db` bytes. Note: `corpus list` and `corpus info` scan `*.db` directly and ignore `manifest.json`.

## See also

- [Architecture](architecture.md) — system overview and core data model
- [Resolution & extraction](resolution-and-extraction.md) — how the resolver uses caches and corpus packs
- [Configuration](../user/configuration.md) — user-facing config and cache guide
