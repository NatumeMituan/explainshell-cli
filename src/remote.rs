//! Upstream OS manpage fetchers (`ubuntu`, `arch`, `freebsd`, `macos`), the flat JSON
//! `RemoteCache` (including TTL-bounded negative caching for confirmed 404/410 misses), and
//! `fetch_corpus_pack` for building local SQLite packs directly from upstream.
//!
//! Key types: `TargetOs`, `RemoteCache`, `RemoteCacheStats`, `RemoteFetchOutcome`,
//! `NEGATIVE_CACHE_TTL_SECS`, and `CORE_COMMANDS`.
//! See `docs/developer/resolution-and-extraction.md` and `docs/developer/storage-and-corpus.md`.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, Context, Result};
use flate2::read::GzDecoder;
use rayon::prelude::*;
use regex::Regex;
use serde::{Deserialize, Serialize};
use ureq::{Agent, ResponseExt};

use crate::extractor::{detect_so_redirect, extract_manpage_from_source, parse_rendered_manpage};
use crate::model::{ParsedDoc, RawSourceFormat, SourceProvenance, EXTRACTOR_FINGERPRINT};
use crate::storage::corpus::{build_corpus_from_pages, CorpusPageInput, PackInfo};

const UBUNTU_BASE: &str = "https://manpages.ubuntu.com/manpages.gz/noble";
const ARCH_BASE: &str = "https://man.archlinux.org/man";
const FREEBSD_CGI: &str = "https://man.freebsd.org/cgi/man.cgi";
const MACOS_MANPATH: &str = "macOS+27.3.1";

const DEFAULT_SECTIONS: &[u8] = &[1, 8, 6, 5];

/// Curated core list of common cross-OS, Linux, GNU, and DevOps utilities
/// fetched by `explain corpus fetch <os>`.
pub const CORE_COMMANDS: &[&str] = &[
    // Coreutils & file/text manipulation
    "ls",
    "cp",
    "mv",
    "rm",
    "mkdir",
    "rmdir",
    "ln",
    "chmod",
    "chown",
    "find",
    "xargs",
    "tar",
    "gzip",
    "gunzip",
    "xz",
    "zstd",
    "zip",
    "unzip",
    "dd",
    "df",
    "du",
    "mount",
    "umount",
    "lsblk",
    "stat",
    "file",
    "touch",
    "tee",
    "cat",
    "head",
    "tail",
    "wc",
    "sort",
    "uniq",
    "cut",
    "tr",
    "paste",
    "join",
    "diff",
    "patch",
    "grep",
    "sed",
    "awk",
    "gawk",
    "jq",
    "env",
    "timeout",
    "nice",
    "nohup",
    "watch",
    "date",
    "cal",
    "seq",
    "expr",
    "basename",
    "dirname",
    "realpath",
    "readlink",
    "mktemp",
    "sha256sum",
    "md5sum",
    "base64",
    "iconv",
    // Process, system & systemd
    "ps",
    "top",
    "htop",
    "kill",
    "killall",
    "pkill",
    "pgrep",
    "lsof",
    "strace",
    "systemctl",
    "journalctl",
    "systemd-analyze",
    "hostnamectl",
    "timedatectl",
    "loginctl",
    "dmesg",
    "uname",
    "uptime",
    "free",
    "vmstat",
    "iostat",
    "crontab",
    "sudo",
    "su",
    "useradd",
    "usermod",
    "userdel",
    "groupadd",
    "passwd",
    "id",
    "who",
    "w",
    "last",
    // Networking & security
    "ip",
    "ss",
    "netstat",
    "ping",
    "traceroute",
    "dig",
    "nslookup",
    "host",
    "curl",
    "wget",
    "ssh",
    "scp",
    "sftp",
    "rsync",
    "nc",
    "socat",
    "tcpdump",
    "iptables",
    "nft",
    "ufw",
    "firewall-cmd",
    "openssl",
    "gpg",
    "nmap",
    // Package managers & dev tools
    "apt",
    "apt-get",
    "dpkg",
    "dnf",
    "pacman",
    "git",
    "git-commit",
    "git-rebase",
    "git-checkout",
    "git-log",
    "git-diff",
    "git-status",
    "git-push",
    "git-pull",
    "make",
    "tmux",
    "screen",
    "vim",
    "less",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TargetOs {
    Ubuntu,
    Arch,
    Freebsd,
    Macos,
}

impl TargetOs {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ubuntu" | "ubuntu-noble" | "ubuntu-24.04" | "ubuntu24" | "debian" => {
                Some(Self::Ubuntu)
            }
            "arch" | "archlinux" | "arch-linux" => Some(Self::Arch),
            "freebsd" | "bsd" => Some(Self::Freebsd),
            "macos" | "mac" | "darwin" | "osx" => Some(Self::Macos),
            _ => None,
        }
    }

    /// Detects the host OS if it maps directly to a supported upstream source.
    pub fn detect_host() -> Option<Self> {
        #[cfg(target_os = "macos")]
        {
            Some(Self::Macos)
        }
        #[cfg(target_os = "freebsd")]
        {
            Some(Self::Freebsd)
        }
        #[cfg(target_os = "linux")]
        {
            if let Ok(content) = fs::read_to_string("/etc/os-release") {
                for line in content.lines() {
                    if let Some(val) = line.strip_prefix("ID=") {
                        let id = val.trim_matches('"').to_ascii_lowercase();
                        return match id.as_str() {
                            "ubuntu" | "debian" | "linuxmint" | "pop" => Some(Self::Ubuntu),
                            "arch" | "manjaro" | "endeavouros" => Some(Self::Arch),
                            _ => None,
                        };
                    }
                }
            }
            None
        }
        #[cfg(not(any(target_os = "macos", target_os = "freebsd", target_os = "linux")))]
        {
            None
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Ubuntu => "ubuntu",
            Self::Arch => "arch",
            Self::Freebsd => "freebsd",
            Self::Macos => "macos",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Ubuntu => "Ubuntu 24.04",
            Self::Arch => "Arch Linux",
            Self::Freebsd => "FreeBSD",
            Self::Macos => "macOS",
        }
    }

    pub fn default_alternative(self) -> Self {
        match self {
            Self::Macos | Self::Freebsd => Self::Ubuntu,
            Self::Ubuntu | Self::Arch => Self::Macos,
        }
    }

    pub fn all_names() -> &'static str {
        "ubuntu, arch, freebsd, macos"
    }
}

const STAMP_FILE: &str = ".extractor_fingerprint";

/// Time-to-live (24 hours) for negatively cached confirmed upstream misses.
pub const NEGATIVE_CACHE_TTL_SECS: u64 = 24 * 60 * 60;

/// Cached record for a confirmed upstream manpage miss (HTTP 404/410 or CGI "no results").
#[derive(Debug, Clone, Serialize, Deserialize)]
struct RemoteMissEntry {
    checked_at_unix_secs: u64,
}

/// Outcome of an upstream single-page fetch, distinguishing confirmed misses from
/// transient transport/server failures so only confirmed misses are negatively cached.
#[derive(Debug, Clone)]
pub enum RemoteFetchOutcome {
    Found(Box<(RemoteRawEntry, ParsedDoc)>),
    NotFound,
    Unavailable,
}

enum FetchBytesOutcome {
    Found(Vec<u8>, String),
    NotFound,
    TransportError,
}

enum RawFetchOutcome {
    Found(RemoteRawEntry),
    NotFound,
    Unavailable,
}

/// Cached raw upstream manpage source kept across extractor upgrades so
/// `remote/parsed/` can be swept and reparsed offline without re-fetching.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteRawEntry {
    pub source_format: RawSourceFormat,
    pub raw_source: String,
    pub section: u8,
    pub url: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    pub fetched_at_unix_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RemoteParsedEnvelope {
    extractor_version: String,
    doc: ParsedDoc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemoteCacheStats {
    pub raw_count: usize,
    pub parsed_count: usize,
    pub total_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct RemoteCache {
    dir: PathBuf,
    checked: Arc<AtomicBool>,
}

impl RemoteCache {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            checked: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn raw_dir(&self) -> PathBuf {
        self.dir.join("raw")
    }

    fn parsed_dir(&self) -> PathBuf {
        self.dir.join("parsed")
    }

    fn misses_dir(&self) -> PathBuf {
        self.dir.join("misses")
    }

    fn stamp_path(&self) -> PathBuf {
        self.parsed_dir().join(STAMP_FILE)
    }

    fn raw_entry_path(&self, os: TargetOs, name: &str) -> PathBuf {
        let safe_name = sanitize_cache_name(name);
        self.raw_dir()
            .join(os.id())
            .join(format!("{safe_name}.json"))
    }

    fn parsed_entry_path(&self, os: TargetOs, name: &str) -> PathBuf {
        let safe_name = sanitize_cache_name(name);
        self.parsed_dir()
            .join(os.id())
            .join(format!("{safe_name}.json"))
    }

    fn miss_entry_path(&self, os: TargetOs, name: &str) -> PathBuf {
        let safe_name = sanitize_cache_name(name);
        self.misses_dir()
            .join(os.id())
            .join(format!("{safe_name}.json"))
    }

    fn write_stamp(&self) {
        let parsed_dir = self.parsed_dir();
        if fs::create_dir_all(&parsed_dir).is_err() {
            return;
        }
        let stamp_path = self.stamp_path();
        let tmp_path = parsed_dir.join(format!("{STAMP_FILE}.tmp.{}", std::process::id()));
        if fs::write(&tmp_path, EXTRACTOR_FINGERPRINT).is_ok() {
            let _ = fs::rename(&tmp_path, &stamp_path);
        }
    }

    fn ensure_parsed_fresh(&self) {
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

        let parsed_dir = self.parsed_dir();
        let had_parsed_dir = parsed_dir.exists();
        if had_parsed_dir {
            sweep_os_subdirs(&parsed_dir);
        }

        // Sweep any legacy `remote/<os>/*.json` layout directly under `self.dir`.
        let mut swept_legacy = false;
        if let Ok(entries) = fs::read_dir(&self.dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if name == "raw" || name == "parsed" || name == "misses" {
                    continue;
                }
                if let Ok(sub_entries) = fs::read_dir(&path) {
                    for sub in sub_entries.flatten() {
                        let sub_path = sub.path();
                        if sub_path.is_file() && fs::remove_file(&sub_path).is_ok() {
                            swept_legacy = true;
                        }
                    }
                }
                let _ = fs::remove_dir(&path);
            }
        }

        if had_parsed_dir || swept_legacy {
            self.write_stamp();
        }
    }

    pub fn get_parsed(&self, os: TargetOs, name: &str) -> Option<ParsedDoc> {
        self.ensure_parsed_fresh();
        let path = self.parsed_entry_path(os, name);
        let bytes = fs::read(path).ok()?;
        let env: RemoteParsedEnvelope = serde_json::from_slice(&bytes).ok()?;
        if env.extractor_version != EXTRACTOR_FINGERPRINT {
            return None;
        }
        Some(env.doc)
    }

    pub fn put_parsed(&self, os: TargetOs, name: &str, doc: &ParsedDoc) -> Result<()> {
        self.ensure_parsed_fresh();
        let os_dir = self.parsed_dir().join(os.id());
        fs::create_dir_all(&os_dir)
            .with_context(|| format!("failed to create remote cache dir {}", os_dir.display()))?;
        if !self.stamp_path().exists() {
            self.write_stamp();
        }
        let env = RemoteParsedEnvelope {
            extractor_version: EXTRACTOR_FINGERPRINT.to_string(),
            doc: doc.clone(),
        };
        let payload = serde_json::to_vec(&env).context("failed to serialize remote cache entry")?;
        let final_path = self.parsed_entry_path(os, name);
        let safe_name = sanitize_cache_name(name);
        let tmp_path = os_dir.join(format!("{safe_name}.json.tmp.{}", std::process::id()));
        fs::write(&tmp_path, payload)?;
        fs::rename(&tmp_path, &final_path)?;
        let _ = fs::remove_file(self.miss_entry_path(os, name));
        Ok(())
    }

    pub fn get_raw(&self, os: TargetOs, name: &str) -> Option<RemoteRawEntry> {
        let path = self.raw_entry_path(os, name);
        let bytes = fs::read(path).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    pub fn put_raw(&self, os: TargetOs, name: &str, entry: &RemoteRawEntry) -> Result<()> {
        let os_dir = self.raw_dir().join(os.id());
        fs::create_dir_all(&os_dir).with_context(|| {
            format!("failed to create remote raw cache dir {}", os_dir.display())
        })?;
        let payload =
            serde_json::to_vec(entry).context("failed to serialize remote raw cache entry")?;
        let final_path = self.raw_entry_path(os, name);
        let safe_name = sanitize_cache_name(name);
        let tmp_path = os_dir.join(format!("{safe_name}.json.tmp.{}", std::process::id()));
        fs::write(&tmp_path, payload)?;
        fs::rename(&tmp_path, &final_path)?;
        let _ = fs::remove_file(self.miss_entry_path(os, name));
        Ok(())
    }

    /// Returns true if a confirmed upstream miss for `(os, name)` is still within its TTL.
    pub fn is_cached_miss(&self, os: TargetOs, name: &str) -> bool {
        self.is_cached_miss_at(os, name, now_unix_secs())
    }

    fn is_cached_miss_at(&self, os: TargetOs, name: &str, now_secs: u64) -> bool {
        let path = self.miss_entry_path(os, name);
        let Ok(bytes) = fs::read(path) else {
            return false;
        };
        let Ok(entry) = serde_json::from_slice::<RemoteMissEntry>(&bytes) else {
            return false;
        };
        now_secs.saturating_sub(entry.checked_at_unix_secs) < NEGATIVE_CACHE_TTL_SECS
    }

    /// Records a confirmed upstream miss atomically via write-to-temp + rename.
    pub fn put_miss(&self, os: TargetOs, name: &str) -> Result<()> {
        self.put_miss_at(os, name, now_unix_secs())
    }

    fn put_miss_at(&self, os: TargetOs, name: &str, checked_at_unix_secs: u64) -> Result<()> {
        let os_dir = self.misses_dir().join(os.id());
        fs::create_dir_all(&os_dir).with_context(|| {
            format!(
                "failed to create remote miss cache dir {}",
                os_dir.display()
            )
        })?;
        let entry = RemoteMissEntry {
            checked_at_unix_secs,
        };
        let payload =
            serde_json::to_vec(&entry).context("failed to serialize remote miss cache entry")?;
        let final_path = self.miss_entry_path(os, name);
        let safe_name = sanitize_cache_name(name);
        let tmp_path = os_dir.join(format!("{safe_name}.json.tmp.{}", std::process::id()));
        fs::write(&tmp_path, payload)?;
        fs::rename(&tmp_path, &final_path)?;
        Ok(())
    }

    /// Returns the parsed remote doc, reparsing locally from `remote/raw/` if
    /// `remote/parsed/` missed (for example, after an extractor upgrade).
    pub fn get(&self, os: TargetOs, name: &str) -> Option<ParsedDoc> {
        if let Some(doc) = self.get_parsed(os, name) {
            return Some(doc);
        }
        let raw = self.get_raw(os, name)?;
        let doc = parse_raw_entry(os, name, &raw);
        let _ = self.put_parsed(os, name, &doc);
        Some(doc)
    }

    pub fn stats(&self) -> Result<RemoteCacheStats> {
        if !self.dir.exists() {
            return Ok(RemoteCacheStats {
                raw_count: 0,
                parsed_count: 0,
                total_bytes: 0,
            });
        }
        let (raw_count, raw_bytes) = count_os_subdir_json(&self.raw_dir());
        let (mut parsed_count, mut parsed_bytes) = count_os_subdir_json(&self.parsed_dir());
        let (_, miss_bytes) = count_os_subdir_json(&self.misses_dir());

        // Include any un-swept legacy `remote/<os>/*.json` files in stats.
        for os_entry in fs::read_dir(&self.dir)? {
            let os_path = os_entry?.path();
            if !os_path.is_dir() {
                continue;
            }
            let dir_name = os_path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if dir_name == "raw" || dir_name == "parsed" || dir_name == "misses" {
                continue;
            }
            for entry in fs::read_dir(os_path)? {
                let entry = entry?;
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) == Some("json") {
                    if let Ok(meta) = entry.metadata() {
                        parsed_count += 1;
                        parsed_bytes += meta.len();
                    }
                }
            }
        }
        Ok(RemoteCacheStats {
            raw_count,
            parsed_count,
            total_bytes: raw_bytes + parsed_bytes + miss_bytes,
        })
    }

    pub fn clear(&self) -> Result<usize> {
        if !self.dir.exists() {
            return Ok(0);
        }
        let mut removed = 0usize;
        removed += clear_os_subdirs(&self.raw_dir());
        removed += clear_os_subdirs(&self.parsed_dir());
        removed += clear_os_subdirs(&self.misses_dir());
        let stamp_path = self.stamp_path();
        if stamp_path.is_file() {
            let _ = fs::remove_file(&stamp_path);
        }
        for os_entry in fs::read_dir(&self.dir)? {
            let os_path = os_entry?.path();
            if !os_path.is_dir() {
                continue;
            }
            let dir_name = os_path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if dir_name == "raw" || dir_name == "parsed" || dir_name == "misses" {
                continue;
            }
            for entry in fs::read_dir(&os_path)? {
                let path = entry?.path();
                if path.is_file() {
                    fs::remove_file(&path)?;
                    removed += 1;
                }
            }
            let _ = fs::remove_dir(&os_path);
        }
        self.checked.store(false, Ordering::Release);
        Ok(removed)
    }
}

fn sweep_os_subdirs(base: &Path) {
    if let Ok(os_entries) = fs::read_dir(base) {
        for os_entry in os_entries.flatten() {
            let os_path = os_entry.path();
            if !os_path.is_dir() {
                continue;
            }
            if let Ok(entries) = fs::read_dir(&os_path) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_file() {
                        let _ = fs::remove_file(&path);
                    }
                }
            }
        }
    }
}

fn count_os_subdir_json(base: &Path) -> (usize, u64) {
    if !base.exists() {
        return (0, 0);
    }
    let mut count = 0usize;
    let mut bytes = 0u64;
    if let Ok(os_entries) = fs::read_dir(base) {
        for os_entry in os_entries.flatten() {
            let os_path = os_entry.path();
            if !os_path.is_dir() {
                continue;
            }
            if let Ok(entries) = fs::read_dir(os_path) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.extension().and_then(|e| e.to_str()) == Some("json") {
                        if let Ok(meta) = entry.metadata() {
                            count += 1;
                            bytes += meta.len();
                        }
                    }
                }
            }
        }
    }
    (count, bytes)
}

fn clear_os_subdirs(base: &Path) -> usize {
    if !base.exists() {
        return 0;
    }
    let mut removed = 0usize;
    if let Ok(os_entries) = fs::read_dir(base) {
        for os_entry in os_entries.flatten() {
            let os_path = os_entry.path();
            if !os_path.is_dir() {
                continue;
            }
            if let Ok(entries) = fs::read_dir(os_path) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_file() && fs::remove_file(&path).is_ok() {
                        removed += 1;
                    }
                }
            }
        }
    }
    removed
}

/// Parses a cached or freshly fetched `RemoteRawEntry` into a normalized `ParsedDoc`.
pub fn parse_raw_entry(os: TargetOs, name: &str, entry: &RemoteRawEntry) -> ParsedDoc {
    let prov = SourceProvenance::RemoteMan {
        os: os.id().to_string(),
        page: name.to_string(),
        section: entry.section,
        url: entry.url.clone(),
    };
    let mut doc = match entry.source_format {
        RawSourceFormat::Roff => {
            extract_manpage_from_source(&entry.raw_source, name, Some(entry.section), prov, true)
        }
        RawSourceFormat::RenderedText => {
            parse_rendered_manpage(&entry.raw_source, name, Some(entry.section), prov)
        }
    };
    for alias in &entry.aliases {
        if alias != &doc.name && !doc.aliases.iter().any(|a| a == alias) {
            doc.aliases.push(alias.clone());
        }
    }
    doc
}

fn sanitize_cache_name(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn http_agent() -> &'static Agent {
    static AGENT: OnceLock<Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(6)))
            .user_agent("explainshell-cli")
            .build()
            .new_agent()
    })
}

fn fetch_bytes_outcome(url: &str) -> FetchBytesOutcome {
    let mut resp = match http_agent().get(url).call() {
        Ok(resp) => resp,
        Err(ureq::Error::StatusCode(404 | 410)) => return FetchBytesOutcome::NotFound,
        Err(_) => return FetchBytesOutcome::TransportError,
    };
    let final_url = resp.get_uri().to_string();
    let mut buf = Vec::new();
    if resp.body_mut().as_reader().read_to_end(&mut buf).is_err() {
        return FetchBytesOutcome::TransportError;
    }
    if buf.is_empty() {
        return FetchBytesOutcome::NotFound;
    }
    FetchBytesOutcome::Found(buf, final_url)
}

fn fetch_bytes(url: &str) -> Option<(Vec<u8>, String)> {
    match fetch_bytes_outcome(url) {
        FetchBytesOutcome::Found(buf, final_url) => Some((buf, final_url)),
        FetchBytesOutcome::NotFound | FetchBytesOutcome::TransportError => None,
    }
}

fn is_valid_man_query(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+'))
}

/// Fetches and parses a single manpage from the official upstream server for `os`,
/// returning an explicit outcome distinguishing confirmed misses from transport errors.
pub fn fetch_manpage_with_raw_outcome(os: TargetOs, name: &str) -> RemoteFetchOutcome {
    match fetch_manpage_raw_outcome(os, name, DEFAULT_SECTIONS) {
        RawFetchOutcome::Found(raw) => {
            let doc = parse_raw_entry(os, name, &raw);
            RemoteFetchOutcome::Found(Box::new((raw, doc)))
        }
        RawFetchOutcome::NotFound => RemoteFetchOutcome::NotFound,
        RawFetchOutcome::Unavailable => RemoteFetchOutcome::Unavailable,
    }
}

/// Fetches and parses a single manpage from the official upstream server for `os`,
/// returning both the raw source entry and the parsed document.
pub fn fetch_manpage_with_raw(os: TargetOs, name: &str) -> Option<(RemoteRawEntry, ParsedDoc)> {
    match fetch_manpage_with_raw_outcome(os, name) {
        RemoteFetchOutcome::Found(pair) => Some(*pair),
        RemoteFetchOutcome::NotFound | RemoteFetchOutcome::Unavailable => None,
    }
}

/// Fetches and parses a single manpage from the official upstream server for `os`.
pub fn fetch_manpage(os: TargetOs, name: &str) -> Option<ParsedDoc> {
    fetch_manpage_sections(os, name, DEFAULT_SECTIONS)
}

pub fn fetch_manpage_sections(os: TargetOs, name: &str, sections: &[u8]) -> Option<ParsedDoc> {
    let raw = fetch_manpage_raw(os, name, sections)?;
    Some(parse_raw_entry(os, name, &raw))
}

pub fn fetch_manpage_raw(os: TargetOs, name: &str, sections: &[u8]) -> Option<RemoteRawEntry> {
    match fetch_manpage_raw_outcome(os, name, sections) {
        RawFetchOutcome::Found(raw) => Some(raw),
        RawFetchOutcome::NotFound | RawFetchOutcome::Unavailable => None,
    }
}

fn fetch_manpage_raw_outcome(os: TargetOs, name: &str, sections: &[u8]) -> RawFetchOutcome {
    if !is_valid_man_query(name) {
        return RawFetchOutcome::NotFound;
    }
    match os {
        TargetOs::Ubuntu => fetch_ubuntu_raw_outcome(name, sections, 0),
        TargetOs::Arch => fetch_arch_raw_outcome(name, sections),
        TargetOs::Freebsd => fetch_freebsd_cgi_raw_outcome(name, sections, None),
        TargetOs::Macos => fetch_freebsd_cgi_raw_outcome(name, sections, Some(MACOS_MANPATH)),
    }
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn fetch_ubuntu_raw_outcome(name: &str, sections: &[u8], so_depth: u8) -> RawFetchOutcome {
    let mut saw_error = false;
    for &sec in sections {
        let url = format!("{UBUNTU_BASE}/man{sec}/{name}.{sec}.gz");
        let bytes = match fetch_bytes_outcome(&url) {
            FetchBytesOutcome::Found(bytes, _) => bytes,
            FetchBytesOutcome::NotFound => continue,
            FetchBytesOutcome::TransportError => {
                saw_error = true;
                continue;
            }
        };
        let mut decoder = GzDecoder::new(bytes.as_slice());
        let mut source = String::new();
        if decoder.read_to_string(&mut source).is_err() || source.trim().is_empty() {
            continue;
        }
        if let Some(target_rel) = detect_so_redirect(&source) {
            if so_depth < 2 {
                if let Some((target_name, target_sec)) = parse_so_target(&target_rel, sec) {
                    match fetch_ubuntu_raw_outcome(&target_name, &[target_sec], so_depth + 1) {
                        RawFetchOutcome::Found(mut entry) => {
                            if !entry.aliases.iter().any(|a| a == name) {
                                entry.aliases.push(name.to_string());
                            }
                            return RawFetchOutcome::Found(entry);
                        }
                        RawFetchOutcome::Unavailable => saw_error = true,
                        RawFetchOutcome::NotFound => {}
                    }
                }
            }
            continue;
        }
        return RawFetchOutcome::Found(RemoteRawEntry {
            source_format: RawSourceFormat::Roff,
            raw_source: source,
            section: sec,
            url,
            aliases: Vec::new(),
            fetched_at_unix_secs: now_unix_secs(),
        });
    }
    if saw_error {
        RawFetchOutcome::Unavailable
    } else {
        RawFetchOutcome::NotFound
    }
}

fn fetch_arch_raw_outcome(name: &str, sections: &[u8]) -> RawFetchOutcome {
    let mut saw_error = false;
    // First try auto-section endpoint (single request; follows 302 redirect).
    let auto_url = format!("{ARCH_BASE}/{name}.raw");
    match fetch_bytes_outcome(&auto_url) {
        FetchBytesOutcome::Found(bytes, final_url) => {
            let section = parse_arch_section_from_url(&final_url);
            if section.is_none_or(|s| sections.contains(&s)) {
                let source = String::from_utf8_lossy(&bytes).into_owned();
                if source.trim().starts_with('.')
                    || source.contains(".TH")
                    || source.contains(".Dd")
                {
                    return RawFetchOutcome::Found(RemoteRawEntry {
                        source_format: RawSourceFormat::Roff,
                        raw_source: source,
                        section: section.unwrap_or(1),
                        url: final_url,
                        aliases: Vec::new(),
                        fetched_at_unix_secs: now_unix_secs(),
                    });
                }
            }
        }
        FetchBytesOutcome::NotFound => return RawFetchOutcome::NotFound,
        FetchBytesOutcome::TransportError => saw_error = true,
    }

    // Fallback to explicit section endpoints if auto-redirect picked a library section (e.g. 3).
    for &sec in sections {
        let url = format!("{ARCH_BASE}/{name}.{sec}.raw");
        let (bytes, final_url) = match fetch_bytes_outcome(&url) {
            FetchBytesOutcome::Found(b, u) => (b, u),
            FetchBytesOutcome::NotFound => continue,
            FetchBytesOutcome::TransportError => {
                saw_error = true;
                continue;
            }
        };
        let source = String::from_utf8_lossy(&bytes).into_owned();
        if !source.trim().starts_with('.') && !source.contains(".TH") && !source.contains(".Dd") {
            continue;
        }
        return RawFetchOutcome::Found(RemoteRawEntry {
            source_format: RawSourceFormat::Roff,
            raw_source: source,
            section: sec,
            url: final_url,
            aliases: Vec::new(),
            fetched_at_unix_secs: now_unix_secs(),
        });
    }
    if saw_error {
        RawFetchOutcome::Unavailable
    } else {
        RawFetchOutcome::NotFound
    }
}

fn fetch_freebsd_cgi_raw_outcome(
    name: &str,
    sections: &[u8],
    manpath: Option<&str>,
) -> RawFetchOutcome {
    let mut saw_error = false;
    for &sec in sections {
        let url = match manpath {
            Some(mp) => {
                format!("{FREEBSD_CGI}?query={name}&sektion={sec}&manpath={mp}&format=ascii")
            }
            None => format!("{FREEBSD_CGI}?query={name}&sektion={sec}&format=ascii"),
        };
        let bytes = match fetch_bytes_outcome(&url) {
            FetchBytesOutcome::Found(b, _) => b,
            FetchBytesOutcome::NotFound => continue,
            FetchBytesOutcome::TransportError => {
                saw_error = true;
                continue;
            }
        };
        let text = String::from_utf8_lossy(&bytes).into_owned();
        if text.trim().is_empty()
            || text.contains("Sorry, no results found")
            || text.contains("<html>")
            || text.contains("<!DOCTYPE")
        {
            continue;
        }
        return RawFetchOutcome::Found(RemoteRawEntry {
            source_format: RawSourceFormat::RenderedText,
            raw_source: text,
            section: sec,
            url,
            aliases: Vec::new(),
            fetched_at_unix_secs: now_unix_secs(),
        });
    }
    if saw_error {
        RawFetchOutcome::Unavailable
    } else {
        RawFetchOutcome::NotFound
    }
}

/// Parses the section digit from an Arch Linux raw manpage URL such as
/// `https://man.archlinux.org/man/iptables.8.raw`.
pub fn parse_arch_section_from_url(url: &str) -> Option<u8> {
    let stripped = url.split('?').next()?.strip_suffix(".raw")?;
    let (_, sec_str) = stripped.rsplit_once('.')?;
    sec_str.chars().next()?.to_digit(10).map(|d| d as u8)
}

fn parse_so_target(target_rel: &str, fallback_sec: u8) -> Option<(String, u8)> {
    let file = Path::new(target_rel.trim()).file_name()?.to_str()?;
    let file = file.strip_suffix(".gz").unwrap_or(file);
    if let Some((stem, sec_str)) = file.rsplit_once('.') {
        if let Some(d) = sec_str.chars().next().and_then(|c| c.to_digit(10)) {
            return Some((stem.to_string(), d as u8));
        }
    }
    Some((file.to_string(), fallback_sec))
}

/// Extracts `.gz` manpage stems from an Ubuntu directory index HTML page.
pub fn parse_ubuntu_index_names(html: &str, section: u8) -> Vec<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r#"href="([A-Za-z0-9_.+-]+)\.([1-8][a-zA-Z]*)\.gz""#)
            .expect("valid ubuntu index regex")
    });
    let mut names = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for cap in re.captures_iter(html) {
        let name = &cap[1];
        let sec_first = cap[2].chars().next().and_then(|c| c.to_digit(10));
        if sec_first == Some(section as u32) && seen.insert(name.to_string()) {
            names.push(name.to_string());
        }
    }
    names
}

/// Fetches a curated core set (or full Ubuntu index with `all = true`) directly
/// from upstream manpage servers and builds a local read-only SQLite corpus pack.
pub fn fetch_corpus_pack(
    os: TargetOs,
    all: bool,
    sections: &[u8],
    pack_name: &str,
    out_path: &Path,
) -> Result<PackInfo> {
    let jobs: Vec<(String, Vec<u8>)> = if all {
        if os != TargetOs::Ubuntu {
            return Err(anyhow!(
                "--all is currently supported only for 'ubuntu'. Use the default --core preset for '{}', or build from local manpages with `explain corpus build <dir>`.",
                os.id()
            ));
        }
        let mut all_jobs = Vec::new();
        for &sec in sections {
            let idx_url = format!("{UBUNTU_BASE}/man{sec}/");
            eprintln!("Fetching index {idx_url} ...");
            let (bytes, _) = fetch_bytes(&idx_url)
                .ok_or_else(|| anyhow!("failed to fetch index from {idx_url}"))?;
            let html = String::from_utf8_lossy(&bytes);
            for name in parse_ubuntu_index_names(&html, sec) {
                all_jobs.push((name, vec![sec]));
            }
        }
        all_jobs
    } else {
        let mut seen = std::collections::HashSet::new();
        CORE_COMMANDS
            .iter()
            .filter(|cmd| seen.insert(**cmd))
            .map(|cmd| ((*cmd).to_string(), sections.to_vec()))
            .collect()
    };

    let total = jobs.len();
    eprintln!(
        "Fetching {total} manpages from {} ({}) ...",
        os.label(),
        if all { "all" } else { "core" }
    );

    let done = AtomicUsize::new(0);
    let max_threads = if all { 8 } else { 6 };
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(max_threads)
        .build()
        .context("failed to build fetch thread pool")?;

    let pages: Vec<CorpusPageInput> = pool.install(|| {
        jobs.into_par_iter()
            .filter_map(|(name, secs)| {
                let res = fetch_manpage_raw(os, &name, &secs).map(|raw| {
                    let mut doc = parse_raw_entry(os, &name, &raw);
                    let sec = doc.section.unwrap_or(1);
                    doc.provenance = SourceProvenance::Corpus {
                        pack: pack_name.to_string(),
                        page: name.clone(),
                        section: sec,
                        os_label: os.label().to_string(),
                    };
                    CorpusPageInput {
                        doc,
                        raw_source: raw.raw_source,
                        source_format: raw.source_format,
                    }
                });
                let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                if n.is_multiple_of(25) || n == total {
                    eprint!("\r  progress: {n}/{total}");
                }
                res
            })
            .collect()
    });
    eprintln!();

    if pages.is_empty() {
        return Err(anyhow!(
            "no manpages could be fetched from {} (check network connectivity)",
            os.label()
        ));
    }

    let source_desc = format!(
        "upstream fetch: {} ({})",
        os.id(),
        if all { "all" } else { "core" }
    );
    build_corpus_from_pages(pages, pack_name, os.label(), &source_desc, out_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_target_os_aliases() {
        assert_eq!(TargetOs::parse("ubuntu"), Some(TargetOs::Ubuntu));
        assert_eq!(TargetOs::parse("ubuntu-24.04"), Some(TargetOs::Ubuntu));
        assert_eq!(TargetOs::parse("Ubuntu-Noble"), Some(TargetOs::Ubuntu));
        assert_eq!(TargetOs::parse("debian"), Some(TargetOs::Ubuntu));
        assert_eq!(TargetOs::parse("arch"), Some(TargetOs::Arch));
        assert_eq!(TargetOs::parse("archlinux"), Some(TargetOs::Arch));
        assert_eq!(TargetOs::parse("freebsd"), Some(TargetOs::Freebsd));
        assert_eq!(TargetOs::parse("macos"), Some(TargetOs::Macos));
        assert_eq!(TargetOs::parse("darwin"), Some(TargetOs::Macos));
        assert_eq!(TargetOs::parse("windows"), None);
    }

    #[test]
    fn parses_arch_redirect_section() {
        assert_eq!(
            parse_arch_section_from_url("https://man.archlinux.org/man/iptables.8.raw"),
            Some(8)
        );
        assert_eq!(
            parse_arch_section_from_url("https://man.archlinux.org/man/systemctl.1.raw?lang=en"),
            Some(1)
        );
        assert_eq!(
            parse_arch_section_from_url("https://man.archlinux.org/man/foo.raw"),
            None
        );
    }

    #[test]
    fn parses_ubuntu_directory_index() {
        let html = r#"
<a href="ls.1.gz">ls.1.gz</a>
<a href="git-commit.1.gz">git-commit.1.gz</a>
<a href="iptables.8.gz">iptables.8.gz</a>
<a href="ls.1.gz">ls.1.gz</a>
"#;
        let sec1 = parse_ubuntu_index_names(html, 1);
        assert_eq!(sec1, vec!["ls", "git-commit"]);
        let sec8 = parse_ubuntu_index_names(html, 8);
        assert_eq!(sec8, vec!["iptables"]);
    }

    #[test]
    fn remote_cache_raw_and_parsed_roundtrip_sweep_and_offline_reparse() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = RemoteCache::new(tmp.path().to_path_buf());
        let raw = RemoteRawEntry {
            source_format: RawSourceFormat::Roff,
            raw_source: ".TH SYSTEMCTL 1\n.SH NAME\nsystemctl \\- control systemd\n.SH OPTIONS\n.TP\n\\fB\\-\\-force\\fR\nforce operation\n".into(),
            section: 1,
            url: "https://example.com/systemctl.1.gz".into(),
            aliases: vec![],
            fetched_at_unix_secs: 100,
        };
        let doc = parse_raw_entry(TargetOs::Ubuntu, "systemctl", &raw);

        assert!(cache.get(TargetOs::Ubuntu, "systemctl").is_none());
        cache.put_raw(TargetOs::Ubuntu, "systemctl", &raw).unwrap();
        cache
            .put_parsed(TargetOs::Ubuntu, "systemctl", &doc)
            .unwrap();
        assert_eq!(
            cache.get(TargetOs::Ubuntu, "systemctl").as_ref(),
            Some(&doc)
        );
        assert!(cache.get(TargetOs::Arch, "systemctl").is_none());

        let stats = cache.stats().unwrap();
        assert_eq!(stats.raw_count, 1);
        assert_eq!(stats.parsed_count, 1);
        assert!(stats.total_bytes > 0);

        // Simulate an extractor upgrade: stale stamp + legacy `remote/ubuntu/old.json`.
        let stale_parsed = tmp.path().join("parsed/ubuntu/other.json");
        fs::write(&stale_parsed, b"{}").unwrap();
        let legacy_dir = tmp.path().join("ubuntu");
        fs::create_dir_all(&legacy_dir).unwrap();
        let legacy_file = legacy_dir.join("old.json");
        fs::write(&legacy_file, b"{}").unwrap();
        fs::write(
            tmp.path().join("parsed").join(STAMP_FILE),
            "stale00000000000",
        )
        .unwrap();

        let upgraded = RemoteCache::new(tmp.path().to_path_buf());
        let reparsed = upgraded
            .get(TargetOs::Ubuntu, "systemctl")
            .expect("should reparse offline from remote/raw/");
        assert_eq!(reparsed.name, "systemctl");
        assert!(reparsed.find_long_option("--force").is_some());
        assert!(!stale_parsed.exists(), "stale parsed file should be swept");
        assert!(!legacy_file.exists(), "legacy remote file should be swept");
        assert!(tmp.path().join("raw/ubuntu/systemctl.json").exists());
        assert!(tmp.path().join("parsed/ubuntu/systemctl.json").exists());
        assert_eq!(
            fs::read_to_string(tmp.path().join("parsed").join(STAMP_FILE)).unwrap(),
            EXTRACTOR_FINGERPRINT
        );

        let cleared = upgraded.clear().unwrap();
        assert_eq!(cleared, 2);
        let stats_after = upgraded.stats().unwrap();
        assert_eq!(stats_after.raw_count, 0);
        assert_eq!(stats_after.parsed_count, 0);
    }

    #[test]
    fn remote_cache_negative_miss_ttl_override_sweep_and_clear() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = RemoteCache::new(tmp.path().to_path_buf());
        let base_ts = 1_700_000_000u64;

        assert!(!cache.is_cached_miss_at(TargetOs::Ubuntu, "fd-fish", base_ts));
        cache
            .put_miss_at(TargetOs::Ubuntu, "fd-fish", base_ts)
            .unwrap();
        assert!(cache.is_cached_miss_at(
            TargetOs::Ubuntu,
            "fd-fish",
            base_ts + NEGATIVE_CACHE_TTL_SECS - 1
        ));
        assert!(!cache.is_cached_miss_at(
            TargetOs::Ubuntu,
            "fd-fish",
            base_ts + NEGATIVE_CACHE_TTL_SECS
        ));
        assert!(!cache.is_cached_miss_at(TargetOs::Arch, "fd-fish", base_ts));

        // Miss entries contribute to total_bytes without inflating raw_count/parsed_count.
        let stats = cache.stats().unwrap();
        assert_eq!(stats.raw_count, 0);
        assert_eq!(stats.parsed_count, 0);
        assert!(stats.total_bytes > 0);

        // Extractor sweep on parsed/ must preserve misses/ and not treat it as a legacy dir.
        fs::create_dir_all(tmp.path().join("parsed/ubuntu")).unwrap();
        fs::write(tmp.path().join("parsed").join(STAMP_FILE), "stale").unwrap();
        let upgraded = RemoteCache::new(tmp.path().to_path_buf());
        assert!(upgraded
            .get_parsed(TargetOs::Ubuntu, "nonexistent")
            .is_none());
        assert!(upgraded.is_cached_miss_at(TargetOs::Ubuntu, "fd-fish", base_ts));

        // put_raw clears an existing negative miss entry.
        let raw = RemoteRawEntry {
            source_format: RawSourceFormat::Roff,
            raw_source: ".TH FD-FISH 1\n.SH NAME\nfd-fish \\- test\n".into(),
            section: 1,
            url: "https://example.com/fd-fish.1.gz".into(),
            aliases: vec![],
            fetched_at_unix_secs: base_ts,
        };
        upgraded.put_raw(TargetOs::Ubuntu, "fd-fish", &raw).unwrap();
        assert!(!upgraded.is_cached_miss_at(TargetOs::Ubuntu, "fd-fish", base_ts));

        // put_parsed also clears an existing negative miss entry.
        upgraded
            .put_miss_at(TargetOs::Ubuntu, "fd-fish", base_ts)
            .unwrap();
        assert!(upgraded.is_cached_miss_at(TargetOs::Ubuntu, "fd-fish", base_ts));
        let doc = parse_raw_entry(TargetOs::Ubuntu, "fd-fish", &raw);
        upgraded
            .put_parsed(TargetOs::Ubuntu, "fd-fish", &doc)
            .unwrap();
        assert!(!upgraded.is_cached_miss_at(TargetOs::Ubuntu, "fd-fish", base_ts));

        // clear() removes miss entries too.
        upgraded
            .put_miss_at(TargetOs::Ubuntu, "still-missing", base_ts)
            .unwrap();
        let cleared = upgraded.clear().unwrap();
        assert_eq!(cleared, 3);
        assert!(!upgraded.is_cached_miss_at(TargetOs::Ubuntu, "still-missing", base_ts));
        assert_eq!(upgraded.stats().unwrap().total_bytes, 0);
    }
}
