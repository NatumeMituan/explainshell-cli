//! Atomic flat JSON cache for parsed local `man` pages and `--help` output.
//!
//! Entries are keyed by SHA-256 and validated against `(mtime_unix_ns, size_bytes)` and
//! `EXTRACTOR_FINGERPRINT`. On the first access after an extractor change, stale files are
//! swept automatically via `.extractor_fingerprint`. See `docs/developer/storage-and-corpus.md`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::model::{ParsedDoc, EXTRACTOR_FINGERPRINT};
use crate::storage::sha256_hex;

const STAMP_FILE: &str = ".extractor_fingerprint";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CacheEnvelope {
    mtime_unix_ns: u128,
    size_bytes: u64,
    extractor_version: String,
    doc: ParsedDoc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheStats {
    pub entry_count: usize,
    pub total_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct LocalCache {
    dir: PathBuf,
    checked: Arc<AtomicBool>,
}

impl LocalCache {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            checked: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn cache_key(
        canonical_source_path: &str,
        subcommand_path: &[String],
        source_kind: &str,
    ) -> String {
        let mut raw = String::new();
        raw.push_str(source_kind);
        raw.push('\0');
        raw.push_str(canonical_source_path);
        raw.push('\0');
        for sub in subcommand_path {
            raw.push_str(sub);
            raw.push('\0');
        }
        sha256_hex(raw.as_bytes())
    }

    fn entry_path(&self, key: &str) -> PathBuf {
        self.dir.join(format!("{key}.json"))
    }

    fn stamp_path(&self) -> PathBuf {
        self.dir.join(STAMP_FILE)
    }

    fn write_stamp(&self) {
        let stamp_path = self.stamp_path();
        let tmp_path = self
            .dir
            .join(format!("{STAMP_FILE}.tmp.{}", std::process::id()));
        if fs::write(&tmp_path, EXTRACTOR_FINGERPRINT).is_ok() {
            let _ = fs::rename(&tmp_path, &stamp_path);
        }
    }

    fn ensure_fresh(&self) {
        if self.checked.swap(true, Ordering::AcqRel) {
            return;
        }
        if !self.dir.exists() {
            return;
        }
        if fs::read_to_string(self.stamp_path())
            .map(|s| s.trim() == EXTRACTOR_FINGERPRINT)
            .unwrap_or(false)
        {
            return;
        }
        if let Ok(entries) = fs::read_dir(&self.dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_file() && path.file_name().and_then(|n| n.to_str()) != Some(STAMP_FILE) {
                    let _ = fs::remove_file(&path);
                }
            }
        }
        self.write_stamp();
    }

    /// Reads a cached `ParsedDoc` if present and still matching the source file's mtime & size.
    pub fn get(&self, key: &str, expected_mtime_ns: u128, expected_size: u64) -> Option<ParsedDoc> {
        self.ensure_fresh();
        let path = self.entry_path(key);
        let bytes = fs::read(path).ok()?;
        let env: CacheEnvelope = serde_json::from_slice(&bytes).ok()?;
        if env.extractor_version != EXTRACTOR_FINGERPRINT {
            return None;
        }
        if env.mtime_unix_ns != expected_mtime_ns || env.size_bytes != expected_size {
            return None;
        }
        Some(env.doc)
    }

    /// Writes a `ParsedDoc` atomically via write-to-temp + rename.
    pub fn put(
        &self,
        key: &str,
        mtime_unix_ns: u128,
        size_bytes: u64,
        doc: &ParsedDoc,
    ) -> Result<()> {
        self.ensure_fresh();
        fs::create_dir_all(&self.dir)
            .with_context(|| format!("failed to create cache dir {}", self.dir.display()))?;
        if !self.stamp_path().exists() {
            self.write_stamp();
        }
        let env = CacheEnvelope {
            mtime_unix_ns,
            size_bytes,
            extractor_version: EXTRACTOR_FINGERPRINT.to_string(),
            doc: doc.clone(),
        };
        let payload = serde_json::to_vec(&env).context("failed to serialize cache entry")?;
        let final_path = self.entry_path(key);
        let tmp_path = self
            .dir
            .join(format!("{key}.json.tmp.{}", std::process::id()));
        fs::write(&tmp_path, payload)
            .with_context(|| format!("failed to write temp cache file {}", tmp_path.display()))?;
        fs::rename(&tmp_path, &final_path).with_context(|| {
            format!(
                "failed to rename {} -> {}",
                tmp_path.display(),
                final_path.display()
            )
        })?;
        Ok(())
    }

    pub fn stats(&self) -> Result<CacheStats> {
        if !self.dir.exists() {
            return Ok(CacheStats {
                entry_count: 0,
                total_bytes: 0,
            });
        }
        let mut entry_count = 0usize;
        let mut total_bytes = 0u64;
        for entry in fs::read_dir(&self.dir)
            .with_context(|| format!("failed to read cache dir {}", self.dir.display()))?
        {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("json") {
                if let Ok(meta) = entry.metadata() {
                    entry_count += 1;
                    total_bytes += meta.len();
                }
            }
        }
        Ok(CacheStats {
            entry_count,
            total_bytes,
        })
    }

    pub fn clear(&self) -> Result<usize> {
        if !self.dir.exists() {
            return Ok(0);
        }
        let mut removed = 0usize;
        for entry in fs::read_dir(&self.dir)
            .with_context(|| format!("failed to read cache dir {}", self.dir.display()))?
        {
            let entry = entry?;
            let path = entry.path();
            if path.is_file() {
                let is_stamp = path.file_name().and_then(|n| n.to_str()) == Some(STAMP_FILE);
                fs::remove_file(&path)?;
                if !is_stamp {
                    removed += 1;
                }
            }
        }
        self.checked.store(false, Ordering::Release);
        Ok(removed)
    }
}

/// Extracts `(mtime_unix_ns, size_bytes)` from a filesystem path for cache invalidation.
pub fn file_fingerprint(path: &Path) -> Result<(u128, u64)> {
    let meta = fs::metadata(path).with_context(|| format!("failed to stat {}", path.display()))?;
    let mtime = meta
        .modified()
        .unwrap_or(UNIX_EPOCH)
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    Ok((mtime, meta.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::SourceProvenance;

    fn sample_doc(name: &str) -> ParsedDoc {
        ParsedDoc {
            name: name.to_string(),
            section: Some(1),
            aliases: vec![],
            summary: "sample command".to_string(),
            synopsis: None,
            options: vec![],
            subcommands: vec![],
            provenance: SourceProvenance::LocalMan {
                page: name.to_string(),
                section: 1,
                path: "/usr/share/man/man1/sample.1".to_string(),
                os_label: "macOS".to_string(),
            },
            extractor_version: EXTRACTOR_FINGERPRINT.to_string(),
        }
    }

    #[test]
    fn roundtrip_and_invalidation() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = LocalCache::new(tmp.path().to_path_buf());
        let key = LocalCache::cache_key("/usr/bin/tar", &[], "local_man");
        let doc = sample_doc("tar");

        assert!(cache.get(&key, 100, 50).is_none());
        cache.put(&key, 100, 50, &doc).unwrap();
        assert_eq!(cache.get(&key, 100, 50).as_ref(), Some(&doc));
        // Invalidated when mtime changes
        assert!(cache.get(&key, 101, 50).is_none());
        // Invalidated when size changes
        assert!(cache.get(&key, 100, 51).is_none());

        let stats = cache.stats().unwrap();
        assert_eq!(stats.entry_count, 1);
        assert!(stats.total_bytes > 0);

        let cleared = cache.clear().unwrap();
        assert_eq!(cleared, 1);
        assert_eq!(cache.stats().unwrap().entry_count, 0);
    }

    #[test]
    fn sweeps_stale_entries_on_fingerprint_mismatch() {
        let tmp = tempfile::tempdir().unwrap();
        let stale_file = tmp.path().join("stale_key.json");
        fs::write(&stale_file, b"{}").unwrap();
        let stamp_file = tmp.path().join(STAMP_FILE);
        fs::write(&stamp_file, "0000000000000000").unwrap();

        let cache = LocalCache::new(tmp.path().to_path_buf());
        assert!(cache.get("stale_key", 1, 1).is_none());
        assert!(!stale_file.exists(), "stale cache file should be swept");
        assert_eq!(
            fs::read_to_string(&stamp_file).unwrap(),
            EXTRACTOR_FINGERPRINT
        );
    }
}
