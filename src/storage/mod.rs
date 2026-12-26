//! Persistent storage helpers: flat JSON local cache (`local_cache`), read-only SQLite corpus
//! packs (`corpus`), and shared SHA-256 hex digest computation.
//!
//! See `docs/developer/storage-and-corpus.md`.

pub mod corpus;
pub mod local_cache;

use sha2::{Digest, Sha256};

/// Computes a lowercase hex SHA-256 digest of the input bytes.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}
