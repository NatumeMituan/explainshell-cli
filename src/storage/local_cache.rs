//! Atomic flat JSON cache for parsed local `man` pages and `--help` output.
//!
//! Entries are keyed by SHA-256 and validated against `(mtime_unix_ns, size_bytes)` and
//! `EXTRACTOR_VERSION`. See `docs/developer/storage-and-corpus.md`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::model::{ParsedDoc, EXTRACTOR_VERSION};
use crate::storage::sha256_hex;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CacheEnvelope {
    mtime_unix_ns: u128,
    size_bytes: u64,
    extractor_version: u16,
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
}

impl LocalCache {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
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
        raw.push_str(&EXTRACTOR_VERSION.to_string());
        sha256_hex(raw.as_bytes())
    }

    fn entry_path(&self, key: &str) -> PathBuf {
        self.dir.join(format!("{key}.json"))
    }

    /// Reads a cached `ParsedDoc` if present and still matching the source file's mtime & size.
    pub fn get(&self, key: &str, expected_mtime_ns: u128, expected_size: u64) -> Option<ParsedDoc> {
        let path = self.entry_path(key);
        let bytes = fs::read(path).ok()?;
        let env: CacheEnvelope = serde_json::from_slice(&bytes).ok()?;
        if env.extractor_version != EXTRACTOR_VERSION {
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
        fs::create_dir_all(&self.dir)
            .with_context(|| format!("failed to create cache dir {}", self.dir.display()))?;
        let env = CacheEnvelope {
            mtime_unix_ns,
            size_bytes,
            extractor_version: EXTRACTOR_VERSION,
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
                fs::remove_file(&path)?;
                removed += 1;
            }
        }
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
            extractor_version: EXTRACTOR_VERSION,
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
}
