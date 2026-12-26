//! Read-only SQLite corpus pack queries and lifecycle management (`build`, `install`, `list`,
//! `info`, `remove`, and `manifest.json` updates).
//!
//! Key types and entry points: `CorpusManager`, `PackInfo`, `build_corpus_pack`,
//! `build_corpus_from_pages`, and `rebuild_corpus_pack`. See `docs/developer/storage-and-corpus.md`.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, Context, Result};
use flate2::read::GzDecoder;
use rayon::prelude::*;
use rusqlite::{params, Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use tar::Archive;
use xz2::read::XzDecoder;

use crate::extractor::{
    decompress_if_needed, detect_so_redirect, extract_manpage_from_source, parse_rendered_manpage,
};
use crate::model::{
    ParsedDoc, RawSourceFormat, SourceProvenance, CORPUS_SCHEMA_VERSION, EXTRACTOR_FINGERPRINT,
};
use crate::storage::sha256_hex;

/// Preferred manpage section lookup order (commands before file formats/library calls).
pub const SECTION_PRIORITY: &[u8] = &[1, 8, 6, 5, 7, 4, 3, 2, 9];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackInfo {
    pub pack_name: String,
    pub os_label: String,
    pub schema_version: String,
    pub extractor_version: String,
    pub built_at: String,
    pub page_count: u64,
    pub size_bytes: u64,
    pub path: PathBuf,
}

impl PackInfo {
    /// Returns true when this pack was built with a different extractor fingerprint
    /// than the current binary.
    pub fn is_outdated(&self) -> bool {
        self.extractor_version != EXTRACTOR_FINGERPRINT
    }
}

/// Input page pairing a parsed document with its raw source for schema v2 corpus packs.
pub struct CorpusPageInput {
    pub doc: ParsedDoc,
    pub raw_source: String,
    pub source_format: RawSourceFormat,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PackManifest {
    packs: Vec<ManifestEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ManifestEntry {
    name: String,
    os_label: String,
    file: String,
    sha256: String,
    page_count: u64,
    built_at: String,
}

#[derive(Debug, Clone)]
pub struct CorpusManager {
    dir: PathBuf,
}

impl CorpusManager {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn pack_path(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.db"))
    }

    fn manifest_path(&self) -> PathBuf {
        self.dir.join("manifest.json")
    }

    pub fn list(&self) -> Result<Vec<PackInfo>> {
        if !self.dir.exists() {
            return Ok(Vec::new());
        }
        let mut packs = Vec::new();
        for entry in fs::read_dir(&self.dir)
            .with_context(|| format!("failed to read corpus dir {}", self.dir.display()))?
        {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("db") {
                if let Ok(info) = read_pack_info(&path) {
                    packs.push(info);
                }
            }
        }
        packs.sort_by(|a, b| a.pack_name.cmp(&b.pack_name));
        Ok(packs)
    }

    pub fn info(&self, name: &str) -> Result<PackInfo> {
        let path = self.pack_path(name);
        if !path.is_file() {
            return Err(anyhow!(
                "corpus pack '{name}' is not installed ({})",
                path.display()
            ));
        }
        read_pack_info(&path)
    }

    pub fn remove(&self, name: &str) -> Result<()> {
        let path = self.pack_path(name);
        if !path.is_file() {
            return Err(anyhow!("corpus pack '{name}' is not installed"));
        }
        fs::remove_file(&path).with_context(|| format!("failed to remove {}", path.display()))?;
        let mut manifest = self.load_manifest();
        manifest.packs.retain(|p| p.name != name);
        let _ = self.save_manifest(&manifest);
        Ok(())
    }

    /// Looks up a command/page name in a single read-only SQLite corpus pack.
    ///
    /// Never writes, never spawns a daemon, and closes the connection on return.
    pub fn lookup(&self, pack_name: &str, query: &str) -> Option<ParsedDoc> {
        let path = self.pack_path(pack_name);
        if !path.is_file() {
            return None;
        }
        lookup_in_file(&path, query).ok().flatten()
    }

    /// Installs a `.db` or `.db.zst` pack from a local path or HTTP(S) URL.
    pub fn install(&self, pack_name: &str, source: &str) -> Result<PackInfo> {
        fs::create_dir_all(&self.dir)
            .with_context(|| format!("failed to create corpus dir {}", self.dir.display()))?;

        let raw_bytes = if source.starts_with("http://") || source.starts_with("https://") {
            fetch_url_bytes(source)?
        } else {
            let p = Path::new(source);
            fs::read(p).with_context(|| format!("failed to read corpus source {}", p.display()))?
        };

        // Optional SHA-256 verification when a companion `.sha256` file exists locally.
        if !source.starts_with("http://") && !source.starts_with("https://") {
            let sha_path = PathBuf::from(format!("{source}.sha256"));
            if sha_path.is_file() {
                let expected = fs::read_to_string(&sha_path)?;
                verify_sha256(&raw_bytes, &expected)?;
            }
        }

        let db_bytes = if source.ends_with(".zst")
            || (raw_bytes.len() >= 4 && raw_bytes[..4] == [0x28, 0xb5, 0x2f, 0xfd])
        {
            zstd::decode_all(raw_bytes.as_slice()).context("failed to decompress .db.zst pack")?
        } else {
            raw_bytes
        };

        let dest = self.pack_path(pack_name);
        let tmp = self.dir.join(format!("{pack_name}.db.tmp"));
        fs::write(&tmp, &db_bytes)
            .with_context(|| format!("failed to write temp corpus {}", tmp.display()))?;

        // Validate schema & metadata before atomically activating the pack.
        let _info = read_pack_info(&tmp).with_context(|| {
            let _ = fs::remove_file(&tmp);
            format!(
                "source '{}' is not a valid explainshell corpus pack",
                source
            )
        })?;
        fs::rename(&tmp, &dest)
            .with_context(|| format!("failed to activate corpus {}", dest.display()))?;

        let final_info = read_pack_info(&dest)?;
        let digest = sha256_hex(&db_bytes);
        self.record_manifest_entry(pack_name, &final_info, &digest)?;
        Ok(final_info)
    }

    pub fn record_installed_file(&self, path: &Path) -> Result<PackInfo> {
        let info = read_pack_info(path)?;
        let bytes = fs::read(path)?;
        let digest = sha256_hex(&bytes);
        self.record_manifest_entry(&info.pack_name, &info, &digest)?;
        Ok(info)
    }

    fn load_manifest(&self) -> PackManifest {
        fs::read_to_string(self.manifest_path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn save_manifest(&self, manifest: &PackManifest) -> Result<()> {
        fs::create_dir_all(&self.dir)?;
        let json = serde_json::to_string_pretty(manifest)?;
        let tmp = self.dir.join("manifest.json.tmp");
        fs::write(&tmp, json)?;
        fs::rename(&tmp, self.manifest_path())?;
        Ok(())
    }

    fn record_manifest_entry(&self, name: &str, info: &PackInfo, sha256: &str) -> Result<()> {
        let mut manifest = self.load_manifest();
        manifest.packs.retain(|p| p.name != name);
        manifest.packs.push(ManifestEntry {
            name: name.to_string(),
            os_label: info.os_label.clone(),
            file: format!("{name}.db"),
            sha256: sha256.to_string(),
            page_count: info.page_count,
            built_at: info.built_at.clone(),
        });
        self.save_manifest(&manifest)
    }
}

fn fetch_url_bytes(url: &str) -> Result<Vec<u8>> {
    let mut resp = ureq::get(url)
        .call()
        .with_context(|| format!("failed to download corpus from {url}"))?;
    let mut bytes = Vec::new();
    resp.body_mut()
        .as_reader()
        .read_to_end(&mut bytes)
        .with_context(|| format!("failed to read response body from {url}"))?;
    Ok(bytes)
}

pub fn verify_sha256(bytes: &[u8], expected_file: &str) -> Result<()> {
    let expected = expected_file
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let actual = sha256_hex(bytes);
    if expected != actual {
        return Err(anyhow!(
            "SHA-256 checksum mismatch: expected {expected}, got {actual}"
        ));
    }
    Ok(())
}

/// Opens a corpus SQLite database strictly read-only with `query_only = ON`.
pub fn open_readonly(path: &Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .with_context(|| format!("failed to open corpus {}", path.display()))?;
    conn.execute_batch("PRAGMA query_only = ON;")?;
    Ok(conn)
}

pub fn read_pack_info(path: &Path) -> Result<PackInfo> {
    let conn = open_readonly(path)?;
    let mut meta: HashMap<String, String> = HashMap::new();
    let mut stmt = conn.prepare("SELECT key, value FROM metadata")?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    for row in rows {
        let (k, v) = row?;
        meta.insert(k, v);
    }

    let page_count: u64 = meta
        .get("page_count")
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| {
            conn.query_row("SELECT COUNT(*) FROM manpages", [], |r| r.get::<_, i64>(0))
                .unwrap_or(0) as u64
        });

    let size_bytes = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let fallback_name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown")
        .to_string();

    Ok(PackInfo {
        pack_name: meta.get("pack_name").cloned().unwrap_or(fallback_name),
        os_label: meta
            .get("os_label")
            .cloned()
            .unwrap_or_else(|| "unknown".to_string()),
        schema_version: meta
            .get("schema_version")
            .cloned()
            .unwrap_or_else(|| "0".to_string()),
        extractor_version: meta
            .get("extractor_version")
            .cloned()
            .unwrap_or_else(|| "0".to_string()),
        built_at: meta
            .get("built_at")
            .cloned()
            .unwrap_or_else(|| "unknown".to_string()),
        page_count,
        size_bytes,
        path: path.to_path_buf(),
    })
}

pub fn lookup_in_file(path: &Path, query: &str) -> Result<Option<ParsedDoc>> {
    let conn = open_readonly(path)?;
    let mut stmt = conn.prepare(
        "SELECT m.parsed_zstd, mp.section, mp.priority
         FROM mappings mp
         JOIN manpages m ON m.id = mp.manpage_id
         WHERE mp.alias = ?1
         ORDER BY
           CASE mp.section
             WHEN 1 THEN 0
             WHEN 8 THEN 1
             WHEN 6 THEN 2
             WHEN 5 THEN 3
             WHEN 7 THEN 4
             WHEN 4 THEN 5
             WHEN 3 THEN 6
             WHEN 2 THEN 7
             ELSE 8
           END,
           mp.priority DESC
         LIMIT 1",
    )?;
    let mut rows = stmt.query(params![query])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let blob: Vec<u8> = row.get(0)?;
    let decompressed =
        zstd::decode_all(blob.as_slice()).context("failed to decompress corpus ParsedDoc blob")?;
    let doc: ParsedDoc = serde_json::from_slice(&decompressed)
        .context("failed to deserialize corpus ParsedDoc JSON")?;
    Ok(Some(doc))
}

#[derive(Debug)]
struct RawEntry {
    canonical: String,
    section: u8,
    source_path: PathBuf,
    raw_bytes: Vec<u8>,
}

enum ExtractedItem {
    Page {
        canonical: String,
        section: u8,
        summary: String,
        aliases: Vec<String>,
        parsed_zstd: Vec<u8>,
        raw_zstd: Vec<u8>,
        source_format: RawSourceFormat,
    },
    Redirect {
        alias: String,
        section: u8,
        target_canonical: String,
        target_section: u8,
    },
}

/// Writes already-extracted `CorpusPageInput` records (including raw source) into a
/// single-file, read-optimized schema v2 SQLite corpus pack (used by `explain corpus fetch`).
pub fn build_corpus_from_pages(
    pages: Vec<CorpusPageInput>,
    pack_name: &str,
    os_label: &str,
    source_description: &str,
    out_path: &Path,
) -> Result<PackInfo> {
    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp_path = out_path.with_extension("db.tmp");
    if tmp_path.exists() {
        let _ = fs::remove_file(&tmp_path);
    }

    {
        let mut conn = Connection::open(&tmp_path)
            .with_context(|| format!("failed to create temp db {}", tmp_path.display()))?;
        conn.execute_batch(
            "CREATE TABLE metadata (
                key   TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            CREATE TABLE manpages (
                id            INTEGER PRIMARY KEY,
                canonical     TEXT NOT NULL,
                section       INTEGER NOT NULL,
                summary       TEXT NOT NULL,
                parsed_zstd   BLOB NOT NULL,
                raw_zstd      BLOB,
                source_format TEXT,
                UNIQUE(canonical, section)
            );
            CREATE TABLE mappings (
                alias      TEXT NOT NULL,
                section    INTEGER NOT NULL,
                manpage_id INTEGER NOT NULL REFERENCES manpages(id) ON DELETE CASCADE,
                priority   INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY(alias, section, manpage_id)
            );",
        )?;

        let tx = conn.transaction()?;
        let mut page_count: u64 = 0;

        {
            let mut ins_page = tx.prepare(
                "INSERT OR REPLACE INTO manpages (canonical, section, summary, parsed_zstd, raw_zstd, source_format)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            let mut ins_map = tx.prepare(
                "INSERT OR IGNORE INTO mappings (alias, section, manpage_id, priority)
                 VALUES (?1, ?2, ?3, ?4)",
            )?;

            for page in pages {
                let doc = page.doc;
                let sec = doc.section.unwrap_or(1);
                let canonical = doc.name.clone();
                let summary = doc.summary.clone();
                let aliases = doc.aliases.clone();
                let json = serde_json::to_vec(&doc)?;
                let parsed_zstd = zstd::encode_all(json.as_slice(), 3)?;
                let raw_zstd = zstd::encode_all(page.raw_source.as_bytes(), 3)?;
                let fmt = page.source_format.as_str();
                ins_page.execute(params![canonical, sec, summary, parsed_zstd, raw_zstd, fmt])?;
                let id = tx.last_insert_rowid();
                ins_map.execute(params![canonical, sec, id, 100i64])?;
                for alias in aliases {
                    ins_map.execute(params![alias, sec, id, 50i64])?;
                }
                page_count += 1;
            }
        }

        let built_at = now_rfc3339();
        let meta_rows = [
            ("schema_version", CORPUS_SCHEMA_VERSION.to_string()),
            ("pack_name", pack_name.to_string()),
            ("os_label", os_label.to_string()),
            ("built_at", built_at),
            ("extractor_version", EXTRACTOR_FINGERPRINT.to_string()),
            ("page_count", page_count.to_string()),
            ("source_description", source_description.to_string()),
        ];
        {
            let mut ins_meta =
                tx.prepare("INSERT OR REPLACE INTO metadata (key, value) VALUES (?1, ?2)")?;
            for (k, v) in meta_rows {
                ins_meta.execute(params![k, v])?;
            }
        }
        tx.commit()?;

        conn.execute_batch(
            "CREATE INDEX idx_mappings_lookup ON mappings(alias, section, priority DESC);
             PRAGMA journal_mode = DELETE;
             ANALYZE;
             VACUUM;",
        )?;
    }

    fs::rename(&tmp_path, out_path).with_context(|| {
        format!(
            "failed to move {} -> {}",
            tmp_path.display(),
            out_path.display()
        )
    })?;
    read_pack_info(out_path)
}

/// Reparses an installed schema v2 corpus pack offline in place using the current extractor.
pub fn rebuild_corpus_pack(path: &Path, prefer_mandoc: bool) -> Result<PackInfo> {
    let conn = open_readonly(path)?;
    let mut meta: HashMap<String, String> = HashMap::new();
    {
        let mut stmt = conn.prepare("SELECT key, value FROM metadata")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (k, v) = row?;
            meta.insert(k, v);
        }
    }

    let pack_name = meta.get("pack_name").cloned().unwrap_or_else(|| {
        path.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("unknown")
            .to_string()
    });
    let os_label = meta
        .get("os_label")
        .cloned()
        .unwrap_or_else(|| "unknown".to_string());
    let schema_version = meta
        .get("schema_version")
        .cloned()
        .unwrap_or_else(|| "1".to_string());
    let source_description = meta.get("source_description").cloned().unwrap_or_default();

    let mut has_raw_zstd = false;
    let mut has_source_format = false;
    {
        let mut stmt = conn.prepare("PRAGMA table_info(manpages)")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
        for row in rows {
            match row?.as_str() {
                "raw_zstd" => has_raw_zstd = true,
                "source_format" => has_source_format = true,
                _ => {}
            }
        }
    }
    if !has_raw_zstd || !has_source_format {
        return Err(anyhow!(
            "corpus pack '{pack_name}' (schema v{schema_version}) does not contain raw manpage sources and cannot be rebuilt offline. Re-run 'explain corpus fetch', 'explain corpus build', or 'explain corpus install' once to upgrade it to schema v2."
        ));
    }

    struct StoredPage {
        id: i64,
        canonical: String,
        section: u8,
        raw_zstd: Vec<u8>,
        source_format: String,
    }

    let mut stored_pages = Vec::new();
    {
        let mut stmt =
            conn.prepare("SELECT id, canonical, section, raw_zstd, source_format FROM manpages")?;
        let rows = stmt.query_map([], |row| {
            let raw_zstd: Option<Vec<u8>> = row.get(3)?;
            let source_format: Option<String> = row.get(4)?;
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, u8>(2)?,
                raw_zstd,
                source_format,
            ))
        })?;
        for row in rows {
            let (id, canonical, section, raw_zstd, source_format) = row?;
            let (Some(raw_zstd), Some(source_format)) = (raw_zstd, source_format) else {
                return Err(anyhow!(
                    "corpus pack '{pack_name}' (schema v{schema_version}) is missing raw source for '{canonical}({section})' and cannot be rebuilt offline. Re-run 'explain corpus fetch', 'explain corpus build', or 'explain corpus install' once to upgrade it to schema v2."
                ));
            };
            stored_pages.push(StoredPage {
                id,
                canonical,
                section,
                raw_zstd,
                source_format,
            });
        }
    }

    // Preserve `.so` redirect mappings (priority 80) and upstream `.so` aliases (priority 50).
    let mut preserved_mappings: HashMap<i64, Vec<(String, u8, i64)>> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT manpage_id, alias, section, priority FROM mappings WHERE priority != 100",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, u8>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })?;
        for row in rows {
            let (id, alias, section, priority) = row?;
            preserved_mappings
                .entry(id)
                .or_default()
                .push((alias, section, priority));
        }
    }
    drop(conn);

    struct RebuiltPage {
        old_id: i64,
        canonical: String,
        section: u8,
        summary: String,
        aliases: Vec<String>,
        parsed_zstd: Vec<u8>,
        raw_zstd: Vec<u8>,
        source_format: String,
    }

    let is_upstream_fetch = source_description.starts_with("upstream fetch:");
    let rebuilt: Vec<RebuiltPage> = stored_pages
        .into_par_iter()
        .map(|page| -> Result<RebuiltPage> {
            let raw_bytes = zstd::decode_all(page.raw_zstd.as_slice()).with_context(|| {
                format!(
                    "failed to decompress raw source for '{}({})'",
                    page.canonical, page.section
                )
            })?;
            let raw_text = String::from_utf8_lossy(&raw_bytes);
            let fmt = RawSourceFormat::parse(&page.source_format).unwrap_or(RawSourceFormat::Roff);
            let prov = SourceProvenance::Corpus {
                pack: pack_name.clone(),
                page: page.canonical.clone(),
                section: page.section,
                os_label: os_label.clone(),
            };
            let doc = match fmt {
                RawSourceFormat::Roff => extract_manpage_from_source(
                    &raw_text,
                    &page.canonical,
                    Some(page.section),
                    prov,
                    prefer_mandoc,
                ),
                RawSourceFormat::RenderedText => {
                    parse_rendered_manpage(&raw_text, &page.canonical, Some(page.section), prov)
                }
            };
            let json = serde_json::to_vec(&doc)?;
            let parsed_zstd = zstd::encode_all(json.as_slice(), 3)?;
            Ok(RebuiltPage {
                old_id: page.id,
                canonical: page.canonical,
                section: page.section,
                summary: doc.summary,
                aliases: doc.aliases,
                parsed_zstd,
                raw_zstd: page.raw_zstd,
                source_format: page.source_format,
            })
        })
        .collect::<Result<Vec<_>>>()?;

    let tmp_path = path.with_extension("db.tmp");
    if tmp_path.exists() {
        let _ = fs::remove_file(&tmp_path);
    }

    {
        let mut out_conn = Connection::open(&tmp_path)
            .with_context(|| format!("failed to create temp db {}", tmp_path.display()))?;
        out_conn.execute_batch(
            "CREATE TABLE metadata (
                key   TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            CREATE TABLE manpages (
                id            INTEGER PRIMARY KEY,
                canonical     TEXT NOT NULL,
                section       INTEGER NOT NULL,
                summary       TEXT NOT NULL,
                parsed_zstd   BLOB NOT NULL,
                raw_zstd      BLOB,
                source_format TEXT,
                UNIQUE(canonical, section)
            );
            CREATE TABLE mappings (
                alias      TEXT NOT NULL,
                section    INTEGER NOT NULL,
                manpage_id INTEGER NOT NULL REFERENCES manpages(id) ON DELETE CASCADE,
                priority   INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY(alias, section, manpage_id)
            );",
        )?;

        let tx = out_conn.transaction()?;
        let mut page_count: u64 = 0;
        {
            let mut ins_page = tx.prepare(
                "INSERT OR REPLACE INTO manpages (canonical, section, summary, parsed_zstd, raw_zstd, source_format)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            let mut ins_map = tx.prepare(
                "INSERT OR IGNORE INTO mappings (alias, section, manpage_id, priority)
                 VALUES (?1, ?2, ?3, ?4)",
            )?;

            for page in rebuilt {
                ins_page.execute(params![
                    page.canonical,
                    page.section,
                    page.summary,
                    page.parsed_zstd,
                    page.raw_zstd,
                    page.source_format
                ])?;
                let new_id = tx.last_insert_rowid();
                ins_map.execute(params![page.canonical, page.section, new_id, 100i64])?;
                for alias in page.aliases {
                    ins_map.execute(params![alias, page.section, new_id, 50i64])?;
                }
                if let Some(extra) = preserved_mappings.get(&page.old_id) {
                    for (alias, sec, priority) in extra {
                        if *priority == 80 || (is_upstream_fetch && *priority == 50) {
                            ins_map.execute(params![alias, sec, new_id, priority])?;
                        }
                    }
                }
                page_count += 1;
            }
        }

        let built_at = now_rfc3339();
        let meta_rows = [
            ("schema_version", CORPUS_SCHEMA_VERSION.to_string()),
            ("pack_name", pack_name),
            ("os_label", os_label),
            ("built_at", built_at),
            ("extractor_version", EXTRACTOR_FINGERPRINT.to_string()),
            ("page_count", page_count.to_string()),
            ("source_description", source_description),
        ];
        {
            let mut ins_meta =
                tx.prepare("INSERT OR REPLACE INTO metadata (key, value) VALUES (?1, ?2)")?;
            for (k, v) in meta_rows {
                ins_meta.execute(params![k, v])?;
            }
        }
        tx.commit()?;

        out_conn.execute_batch(
            "CREATE INDEX idx_mappings_lookup ON mappings(alias, section, priority DESC);
             PRAGMA journal_mode = DELETE;
             ANALYZE;
             VACUUM;",
        )?;
    }

    fs::rename(&tmp_path, path).with_context(|| {
        format!(
            "failed to move {} -> {}",
            tmp_path.display(),
            path.display()
        )
    })?;
    read_pack_info(path)
}

/// Builds a single-file, read-optimized SQLite corpus pack from a manpages directory
/// or `.tar` / `.tar.gz` / `.tar.xz` / `.tar.zst` archive.
pub fn build_corpus_pack(
    input: &Path,
    pack_name: &str,
    os_label: &str,
    out_path: &Path,
    prefer_mandoc: bool,
) -> Result<PackInfo> {
    let raw_entries = if input.is_dir() {
        collect_dir_entries(input)?
    } else if input.is_file() {
        collect_archive_entries(input)?
    } else {
        return Err(anyhow!("input path does not exist: {}", input.display()));
    };

    if raw_entries.is_empty() {
        return Err(anyhow!("no manpage files found under {}", input.display()));
    }

    let extracted: Vec<ExtractedItem> = raw_entries
        .into_par_iter()
        .filter_map(|entry| {
            let text = decompress_if_needed(&entry.source_path, &entry.raw_bytes).ok()?;
            if let Some(target_rel) = detect_so_redirect(&text) {
                let (t_name, t_sec) = parse_so_name_section(&target_rel, entry.section)?;
                return Some(ExtractedItem::Redirect {
                    alias: entry.canonical,
                    section: entry.section,
                    target_canonical: t_name,
                    target_section: t_sec,
                });
            }
            let prov = SourceProvenance::Corpus {
                pack: pack_name.to_string(),
                page: entry.canonical.clone(),
                section: entry.section,
                os_label: os_label.to_string(),
            };
            let doc = extract_manpage_from_source(
                &text,
                &entry.canonical,
                Some(entry.section),
                prov,
                prefer_mandoc,
            );
            let json = serde_json::to_vec(&doc).ok()?;
            let zstd_blob = zstd::encode_all(json.as_slice(), 3).ok()?;
            let raw_zstd = zstd::encode_all(text.as_bytes(), 3).ok()?;
            Some(ExtractedItem::Page {
                canonical: entry.canonical,
                section: entry.section,
                summary: doc.summary,
                aliases: doc.aliases,
                parsed_zstd: zstd_blob,
                raw_zstd,
                source_format: RawSourceFormat::Roff,
            })
        })
        .collect();

    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp_path = out_path.with_extension("db.tmp");
    if tmp_path.exists() {
        let _ = fs::remove_file(&tmp_path);
    }

    {
        let mut conn = Connection::open(&tmp_path)
            .with_context(|| format!("failed to create temp db {}", tmp_path.display()))?;
        conn.execute_batch(
            "CREATE TABLE metadata (
                key   TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            CREATE TABLE manpages (
                id            INTEGER PRIMARY KEY,
                canonical     TEXT NOT NULL,
                section       INTEGER NOT NULL,
                summary       TEXT NOT NULL,
                parsed_zstd   BLOB NOT NULL,
                raw_zstd      BLOB,
                source_format TEXT,
                UNIQUE(canonical, section)
            );
            CREATE TABLE mappings (
                alias      TEXT NOT NULL,
                section    INTEGER NOT NULL,
                manpage_id INTEGER NOT NULL REFERENCES manpages(id) ON DELETE CASCADE,
                priority   INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY(alias, section, manpage_id)
            );",
        )?;

        let tx = conn.transaction()?;
        let mut page_ids: HashMap<(String, u8), i64> = HashMap::new();
        let mut redirects = Vec::new();
        let mut page_count: u64 = 0;

        {
            let mut ins_page = tx.prepare(
                "INSERT OR REPLACE INTO manpages (canonical, section, summary, parsed_zstd, raw_zstd, source_format)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            let mut ins_map = tx.prepare(
                "INSERT OR IGNORE INTO mappings (alias, section, manpage_id, priority)
                 VALUES (?1, ?2, ?3, ?4)",
            )?;

            for item in extracted {
                match item {
                    ExtractedItem::Page {
                        canonical,
                        section,
                        summary,
                        aliases,
                        parsed_zstd,
                        raw_zstd,
                        source_format,
                    } => {
                        ins_page.execute(params![
                            canonical,
                            section,
                            summary,
                            parsed_zstd,
                            raw_zstd,
                            source_format.as_str()
                        ])?;
                        let id = tx.last_insert_rowid();
                        page_ids.insert((canonical.clone(), section), id);
                        // Canonical name gets highest priority.
                        ins_map.execute(params![canonical, section, id, 100i64])?;
                        for alias in aliases {
                            ins_map.execute(params![alias, section, id, 50i64])?;
                        }
                        page_count += 1;
                    }
                    ExtractedItem::Redirect {
                        alias,
                        section,
                        target_canonical,
                        target_section,
                    } => {
                        redirects.push((alias, section, target_canonical, target_section));
                    }
                }
            }

            for (alias, section, target_name, target_sec) in redirects {
                if let Some(&id) = page_ids.get(&(target_name.clone(), target_sec)) {
                    ins_map.execute(params![alias, section, id, 80i64])?;
                }
            }
        }

        let built_at = now_rfc3339();
        let meta_rows = [
            ("schema_version", CORPUS_SCHEMA_VERSION.to_string()),
            ("pack_name", pack_name.to_string()),
            ("os_label", os_label.to_string()),
            ("built_at", built_at),
            ("extractor_version", EXTRACTOR_FINGERPRINT.to_string()),
            ("page_count", page_count.to_string()),
            ("source_description", input.display().to_string()),
        ];
        {
            let mut ins_meta =
                tx.prepare("INSERT OR REPLACE INTO metadata (key, value) VALUES (?1, ?2)")?;
            for (k, v) in meta_rows {
                ins_meta.execute(params![k, v])?;
            }
        }
        tx.commit()?;

        conn.execute_batch(
            "CREATE INDEX idx_mappings_lookup ON mappings(alias, section, priority DESC);
             PRAGMA journal_mode = DELETE;
             ANALYZE;
             VACUUM;",
        )?;
    }

    fs::rename(&tmp_path, out_path).with_context(|| {
        format!(
            "failed to move {} -> {}",
            tmp_path.display(),
            out_path.display()
        )
    })?;
    read_pack_info(out_path)
}

fn collect_dir_entries(root: &Path) -> Result<Vec<RawEntry>> {
    let mut entries = Vec::new();
    walk_dir(root, &mut entries)?;
    Ok(entries)
}

fn walk_dir(dir: &Path, out: &mut Vec<RawEntry>) -> Result<()> {
    for item in fs::read_dir(dir).with_context(|| format!("failed to read {}", dir.display()))? {
        let item = item?;
        let path = item.path();
        if path.is_dir() {
            // Skip localized non-English manpage subdirs if scanning `/usr/share/man` directly
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if !name.starts_with("man") && dir.ends_with("man") && name.len() <= 5 {
                    continue;
                }
            }
            walk_dir(&path, out)?;
        } else if path.is_file() {
            if let Some((canonical, section)) = parse_man_filename(&path) {
                if let Ok(raw_bytes) = fs::read(&path) {
                    out.push(RawEntry {
                        canonical,
                        section,
                        source_path: path,
                        raw_bytes,
                    });
                }
            }
        }
    }
    Ok(())
}

fn collect_archive_entries(archive_path: &Path) -> Result<Vec<RawEntry>> {
    let file = File::open(archive_path)
        .with_context(|| format!("failed to open archive {}", archive_path.display()))?;
    let name = archive_path.to_string_lossy().to_ascii_lowercase();
    let reader: Box<dyn Read> = if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        Box::new(GzDecoder::new(file))
    } else if name.ends_with(".tar.xz") || name.ends_with(".txz") {
        Box::new(XzDecoder::new(file))
    } else if name.ends_with(".tar.zst") {
        Box::new(zstd::Decoder::new(file)?)
    } else {
        Box::new(file)
    };

    let mut archive = Archive::new(reader);
    let mut entries = Vec::new();
    for entry in archive.entries()? {
        let mut entry = entry?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry.path()?.into_owned();
        if let Some((canonical, section)) = parse_man_filename(&path) {
            let mut raw_bytes = Vec::new();
            if entry.read_to_end(&mut raw_bytes).is_ok() {
                entries.push(RawEntry {
                    canonical,
                    section,
                    source_path: path,
                    raw_bytes,
                });
            }
        }
    }
    Ok(entries)
}

/// Parses filenames such as `tar.1`, `grep.1.gz`, `sudo.8.xz`, `git-commit.1.zst`.
pub fn parse_man_filename(path: &Path) -> Option<(String, u8)> {
    let mut file_name = path.file_name()?.to_str()?.to_string();
    for ext in [".gz", ".xz", ".zst", ".bz2"] {
        if let Some(stripped) = file_name.strip_suffix(ext) {
            file_name = stripped.to_string();
            break;
        }
    }
    let (stem, sec_str) = file_name.rsplit_once('.')?;
    let first_digit = sec_str.chars().next()?.to_digit(10)? as u8;
    if !(1..=9).contains(&first_digit) || stem.is_empty() {
        return None;
    }
    if !matches!(first_digit, 1 | 5 | 6 | 7 | 8) {
        return None;
    }
    Some((stem.to_string(), first_digit))
}

fn parse_so_name_section(target: &str, fallback_section: u8) -> Option<(String, u8)> {
    let p = Path::new(target.trim());
    parse_man_filename(p).or_else(|| {
        let name = p.file_stem()?.to_str()?.to_string();
        if name.is_empty() {
            None
        } else {
            Some((name, fallback_section))
        }
    })
}

fn now_rfc3339() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    format_unix_secs_rfc3339(secs)
}

fn format_unix_secs_rfc3339(secs: u64) -> String {
    // Simple UTC civil date conversion (Howard Hinnant's algorithm).
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3_600;
    let min = (rem % 3_600) / 60;
    let sec = rem % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{hour:02}:{min:02}:{sec:02}Z")
}

/// Checks for an unused `io::Error` helper only in tests.
#[allow(dead_code)]
fn _assert_send_sync() {
    fn check<T: Send + Sync>() {}
    check::<io::Error>();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_man_filenames() {
        assert_eq!(
            parse_man_filename(Path::new("/usr/share/man/man1/tar.1.gz")),
            Some(("tar".into(), 1))
        );
        assert_eq!(
            parse_man_filename(Path::new("sudo.8")),
            Some(("sudo".into(), 8))
        );
        assert_eq!(
            parse_man_filename(Path::new("git-commit.1.zst")),
            Some(("git-commit".into(), 1))
        );
        assert_eq!(parse_man_filename(Path::new("README.md")), None);
        assert_eq!(parse_man_filename(Path::new("printf.3")), None);
    }

    #[test]
    fn build_and_query_corpus_pack() {
        let tmp = tempfile::tempdir().unwrap();
        let man1 = tmp.path().join("man1");
        fs::create_dir_all(&man1).unwrap();
        fs::write(
            man1.join("systemctl.1"),
            ".TH SYSTEMCTL 1\n.SH NAME\nsystemctl \\- control the systemd system manager\n.SH OPTIONS\n.TP\n\\fB\\-f\\fR, \\fB\\-\\-force\\fR\nOverwrite any existing conflicting symlinks.\n",
        )
        .unwrap();
        fs::write(man1.join("sctl.1"), ".so man1/systemctl.1\n").unwrap();

        let db_path = tmp.path().join("corpora").join("ubuntu-test.db");
        let info =
            build_corpus_pack(tmp.path(), "ubuntu-test", "Ubuntu 24.04", &db_path, false).unwrap();
        assert_eq!(info.pack_name, "ubuntu-test");
        assert_eq!(info.page_count, 1);

        // Ensure no WAL/SHM sidecar files remain.
        assert!(!db_path.with_extension("db-wal").exists());
        assert!(!db_path.with_extension("db-shm").exists());

        let mgr = CorpusManager::new(tmp.path().join("corpora"));
        let doc = mgr.lookup("ubuntu-test", "systemctl").unwrap();
        assert!(doc.has_flag("--force"));
        assert!(matches!(doc.provenance, SourceProvenance::Corpus { .. }));

        // .so redirect alias resolves to the same page.
        let alias_doc = mgr.lookup("ubuntu-test", "sctl").unwrap();
        assert_eq!(alias_doc.name, "systemctl");
    }

    #[test]
    fn formats_rfc3339_epoch() {
        assert_eq!(format_unix_secs_rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(
            format_unix_secs_rfc3339(1_700_000_000),
            "2023-11-14T22:13:20Z"
        );
    }
}
