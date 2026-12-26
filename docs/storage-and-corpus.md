# Storage & Corpus Packs

← Back to [DESIGN.md](../DESIGN.md)

> **No background process runs.** SQLite (`rusqlite` with `bundled`) is linked directly into the `explainshell` binary as an in-process library. When `explainshell` is not running, `.db` packs sit idle on disk. When local `man` or `--help` resolves a command, corpus `.db` files are never opened. On fallback, a pack is opened read-only, queried in `<2 ms`, and closed on exit.

---

## 1. Why Split Storage?

| Store | Backing Format | Rationale |
|---|---|---|
| **Local parse cache** (~50–300 commands) | Flat JSON files | Zero lock contention, human-inspectable, trivial to invalidate by `(mtime, size)` and clear. |
| **Remote single-page cache** (on-demand fetches) | Flat JSON files (`remote/<os>/<name>.json`) | Persists on-demand upstream fetches so repeat cross-OS lookups are `<5 ms` and work offline. |
| **Offline corpus packs** (100–30,000+ pages) | Read-only SQLite `.db` | Single file (no inode bloat), `O(log N)` indexed many-to-one alias/section lookups without loading an index into RAM, standard `sqlite3` inspectability. |

---

## 2. XDG Directory Layout & Config

`AppPaths::discover()` honors `XDG_CONFIG_HOME`, `XDG_CACHE_HOME`, and `XDG_DATA_HOME` explicitly on all platforms (including macOS), falling back to platform defaults via `directories::ProjectDirs`:

```text
$XDG_CONFIG_HOME/explainshell-cli/config.toml            # Optional configuration
$XDG_CACHE_HOME/explainshell-cli/local/<sha256>.json     # Flat JSON local cache
$XDG_CACHE_HOME/explainshell-cli/remote/<os>/<name>.json # Cached upstream fetches
$XDG_DATA_HOME/explainshell-cli/corpora/<pack>.db        # Read-only SQLite corpus packs
$XDG_DATA_HOME/explainshell-cli/corpora/manifest.json    # Installed pack metadata
```

Example `config.toml`:

```toml
# Priority order for corpus fallback packs when --corpus is not specified
corpus_order = ["ubuntu"]

# Allow on-demand remote manpage fetches (override per call with --offline)
online_fallback = true

# auto | always | never
help_fallback = "auto"

# auto | diagram | plain | json
default_format = "auto"

# Optional override for local provenance tags (auto-detected if omitted)
# os_label = "macOS 27"
```

---

## 3. Local JSON Cache (`src/storage/local_cache.rs`)

- **Cache key:** lowercase hex SHA-256 of `(source_kind, canonical_source_path, subcommand_path..., EXTRACTOR_VERSION)` separated by NUL bytes.
- **Envelope:** `{ mtime_unix_ns, size_bytes, extractor_version, doc: ParsedDoc }`.
- **Invalidation:** returns a hit only when `extractor_version`, `mtime_unix_ns`, and `size_bytes` all match current filesystem metadata. OS or binary upgrades invalidate stale entries automatically.
- **Concurrency:** writes to `<key>.json.tmp.<pid>` and atomically `rename(2)`s into place so parallel invocations never observe partial JSON.
- **Management:** `explainshell cache stats` reports entry count and bytes; `explainshell cache clear` deletes cached files.

---

## 4. SQLite Corpus Packs (`src/storage/corpus.rs`)

### Schema

```sql
CREATE TABLE metadata (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
-- Keys: schema_version ("1"), pack_name, os_label, built_at (RFC 3339),
--       extractor_version, page_count, source_description

CREATE TABLE manpages (
    id          INTEGER PRIMARY KEY,
    canonical   TEXT NOT NULL,     -- e.g. "systemctl"
    section     INTEGER NOT NULL,  -- 1, 5, 6, 7, 8
    summary     TEXT NOT NULL,
    parsed_zstd BLOB NOT NULL,     -- zstd-compressed serialized ParsedDoc JSON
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

### Query Path
- Opens strictly with `OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX` and executes `PRAGMA query_only = ON;`.
- Orders matches by command section preference (`1, 8, 6, 5, 7, 4, 3, 2`), then `priority DESC`, returning at most 1 row and decompressing `parsed_zstd` on demand.

### Build Pipeline (`explainshell corpus build`)
- Accepts either a directory tree (skipping localized non-`man*` subdirectories under `man/`) or a `.tar` / `.tar.gz` / `.tar.xz` / `.tar.zst` archive.
- Filters to sections `1, 5, 6, 7, 8` and handles `.gz`/`.xz`/`.zst`/`.bz2` filename suffixes.
- Extracts pages in parallel with `rayon` (pure-Rust `roff` by default; pass `--use-mandoc` to invoke `mandoc`).
- Writes into `<out>.db.tmp` inside a single SQLite transaction, resolves `.so` redirect entries into `mappings` (priority `80`), records `NAME` aliases (priority `50`), creates `idx_mappings_lookup`, runs `PRAGMA journal_mode = DELETE; ANALYZE; VACUUM;` so no `-wal`/`-shm` sidecars exist, and atomically renames into place.

### User-Side Fetch & Install
- **`explainshell corpus fetch <os>`:** Downloads manpages directly from official upstream servers (bounded `rayon` pool: 6 threads for `--core`, 8 threads for `--all`) and compiles them into a local single-file SQLite `.db` pack via `build_corpus_from_docs`. By default it fetches the curated `--core` preset (~150 common Linux/GNU/DevOps commands); `--all` scrapes the full section index for `ubuntu`.
- **`explainshell corpus install <pack> --from <url-or-file>`:** Installs an existing `.db` or `.db.zst` pack from disk or HTTP(S) (`ureq`), verifies companion `<file>.sha256` checksums on local files, validates the SQLite schema in `<pack>.db.tmp`, atomically activates `<pack>.db`, and updates `manifest.json`.
- No prebuilt packs are hosted in GitHub Releases—all corpus fetching and building stays entirely on the user side.
