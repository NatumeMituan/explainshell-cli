//! Upstream OS manpage fetchers (`ubuntu`, `arch`, `freebsd`, `macos`), the flat JSON
//! `RemoteCache`, and `fetch_corpus_pack` for building local SQLite packs directly from upstream.
//!
//! Key types: `TargetOs`, `RemoteCache`, `RemoteCacheStats`, and `CORE_COMMANDS`.
//! See `docs/developer/resolution-and-extraction.md` and `docs/developer/storage-and-corpus.md`.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, Context, Result};
use flate2::read::GzDecoder;
use rayon::prelude::*;
use regex::Regex;
use serde::{Deserialize, Serialize};
use ureq::{Agent, ResponseExt};

use crate::extractor::{detect_so_redirect, extract_manpage_from_source, parse_rendered_manpage};
use crate::model::{ParsedDoc, SourceProvenance, EXTRACTOR_VERSION};
use crate::storage::corpus::{build_corpus_from_docs, PackInfo};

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

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RemoteCacheEnvelope {
    extractor_version: u16,
    fetched_at_unix_secs: u64,
    doc: ParsedDoc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemoteCacheStats {
    pub entry_count: usize,
    pub total_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct RemoteCache {
    dir: PathBuf,
}

impl RemoteCache {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn entry_path(&self, os: TargetOs, name: &str) -> PathBuf {
        let safe_name = sanitize_cache_name(name);
        self.dir.join(os.id()).join(format!("{safe_name}.json"))
    }

    pub fn get(&self, os: TargetOs, name: &str) -> Option<ParsedDoc> {
        let path = self.entry_path(os, name);
        let bytes = fs::read(path).ok()?;
        let env: RemoteCacheEnvelope = serde_json::from_slice(&bytes).ok()?;
        if env.extractor_version != EXTRACTOR_VERSION {
            return None;
        }
        Some(env.doc)
    }

    pub fn put(&self, os: TargetOs, name: &str, doc: &ParsedDoc) -> Result<()> {
        let os_dir = self.dir.join(os.id());
        fs::create_dir_all(&os_dir)
            .with_context(|| format!("failed to create remote cache dir {}", os_dir.display()))?;
        let fetched_at_unix_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let env = RemoteCacheEnvelope {
            extractor_version: EXTRACTOR_VERSION,
            fetched_at_unix_secs,
            doc: doc.clone(),
        };
        let payload = serde_json::to_vec(&env).context("failed to serialize remote cache entry")?;
        let final_path = self.entry_path(os, name);
        let safe_name = sanitize_cache_name(name);
        let tmp_path = os_dir.join(format!("{safe_name}.json.tmp.{}", std::process::id()));
        fs::write(&tmp_path, payload)?;
        fs::rename(&tmp_path, &final_path)?;
        Ok(())
    }

    pub fn stats(&self) -> Result<RemoteCacheStats> {
        if !self.dir.exists() {
            return Ok(RemoteCacheStats {
                entry_count: 0,
                total_bytes: 0,
            });
        }
        let mut entry_count = 0usize;
        let mut total_bytes = 0u64;
        for os_entry in fs::read_dir(&self.dir)? {
            let os_path = os_entry?.path();
            if !os_path.is_dir() {
                continue;
            }
            for entry in fs::read_dir(os_path)? {
                let entry = entry?;
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) == Some("json") {
                    if let Ok(meta) = entry.metadata() {
                        entry_count += 1;
                        total_bytes += meta.len();
                    }
                }
            }
        }
        Ok(RemoteCacheStats {
            entry_count,
            total_bytes,
        })
    }

    pub fn clear(&self) -> Result<usize> {
        if !self.dir.exists() {
            return Ok(0);
        }
        let mut removed = 0usize;
        for os_entry in fs::read_dir(&self.dir)? {
            let os_path = os_entry?.path();
            if !os_path.is_dir() {
                continue;
            }
            for entry in fs::read_dir(&os_path)? {
                let path = entry?.path();
                if path.is_file() {
                    fs::remove_file(&path)?;
                    removed += 1;
                }
            }
        }
        Ok(removed)
    }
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

fn fetch_bytes(url: &str) -> Option<(Vec<u8>, String)> {
    let mut resp = http_agent().get(url).call().ok()?;
    let final_url = resp.get_uri().to_string();
    let mut buf = Vec::new();
    resp.body_mut().as_reader().read_to_end(&mut buf).ok()?;
    if buf.is_empty() {
        return None;
    }
    Some((buf, final_url))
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

/// Fetches and parses a single manpage from the official upstream server for `os`.
pub fn fetch_manpage(os: TargetOs, name: &str) -> Option<ParsedDoc> {
    fetch_manpage_sections(os, name, DEFAULT_SECTIONS)
}

pub fn fetch_manpage_sections(os: TargetOs, name: &str, sections: &[u8]) -> Option<ParsedDoc> {
    if !is_valid_man_query(name) {
        return None;
    }
    match os {
        TargetOs::Ubuntu => fetch_ubuntu(name, sections, 0),
        TargetOs::Arch => fetch_arch(name, sections),
        TargetOs::Freebsd => fetch_freebsd_cgi(os, name, sections, None),
        TargetOs::Macos => fetch_freebsd_cgi(os, name, sections, Some(MACOS_MANPATH)),
    }
}

fn fetch_ubuntu(name: &str, sections: &[u8], so_depth: u8) -> Option<ParsedDoc> {
    for &sec in sections {
        let url = format!("{UBUNTU_BASE}/man{sec}/{name}.{sec}.gz");
        let Some((bytes, _)) = fetch_bytes(&url) else {
            continue;
        };
        let mut decoder = GzDecoder::new(bytes.as_slice());
        let mut source = String::new();
        if decoder.read_to_string(&mut source).is_err() || source.trim().is_empty() {
            continue;
        }
        if let Some(target_rel) = detect_so_redirect(&source) {
            if so_depth < 2 {
                if let Some((target_name, target_sec)) = parse_so_target(&target_rel, sec) {
                    if let Some(mut doc) = fetch_ubuntu(&target_name, &[target_sec], so_depth + 1) {
                        if !doc.aliases.iter().any(|a| a == name) && doc.name != name {
                            doc.aliases.push(name.to_string());
                        }
                        return Some(doc);
                    }
                }
            }
            continue;
        }
        let prov = SourceProvenance::RemoteMan {
            os: TargetOs::Ubuntu.id().to_string(),
            page: name.to_string(),
            section: sec,
            url,
        };
        return Some(extract_manpage_from_source(
            &source,
            name,
            Some(sec),
            prov,
            true,
        ));
    }
    None
}

fn fetch_arch(name: &str, sections: &[u8]) -> Option<ParsedDoc> {
    // First try auto-section endpoint (single request; follows 302 redirect).
    let auto_url = format!("{ARCH_BASE}/{name}.raw");
    if let Some((bytes, final_url)) = fetch_bytes(&auto_url) {
        let section = parse_arch_section_from_url(&final_url);
        if section.is_none_or(|s| sections.contains(&s)) {
            let source = String::from_utf8_lossy(&bytes);
            if source.trim().starts_with('.') || source.contains(".TH") || source.contains(".Dd") {
                let sec = section.unwrap_or(1);
                let prov = SourceProvenance::RemoteMan {
                    os: TargetOs::Arch.id().to_string(),
                    page: name.to_string(),
                    section: sec,
                    url: final_url,
                };
                return Some(extract_manpage_from_source(
                    &source,
                    name,
                    Some(sec),
                    prov,
                    true,
                ));
            }
        }
    }

    // Fallback to explicit section endpoints if auto-redirect picked a library section (e.g. 3).
    for &sec in sections {
        let url = format!("{ARCH_BASE}/{name}.{sec}.raw");
        let Some((bytes, final_url)) = fetch_bytes(&url) else {
            continue;
        };
        let source = String::from_utf8_lossy(&bytes);
        if !source.trim().starts_with('.') && !source.contains(".TH") && !source.contains(".Dd") {
            continue;
        }
        let prov = SourceProvenance::RemoteMan {
            os: TargetOs::Arch.id().to_string(),
            page: name.to_string(),
            section: sec,
            url: final_url,
        };
        return Some(extract_manpage_from_source(
            &source,
            name,
            Some(sec),
            prov,
            true,
        ));
    }
    None
}

fn fetch_freebsd_cgi(
    os: TargetOs,
    name: &str,
    sections: &[u8],
    manpath: Option<&str>,
) -> Option<ParsedDoc> {
    for &sec in sections {
        let url = match manpath {
            Some(mp) => {
                format!("{FREEBSD_CGI}?query={name}&sektion={sec}&manpath={mp}&format=ascii")
            }
            None => format!("{FREEBSD_CGI}?query={name}&sektion={sec}&format=ascii"),
        };
        let Some((bytes, _)) = fetch_bytes(&url) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        if text.trim().is_empty()
            || text.contains("Sorry, no results found")
            || text.contains("<html>")
            || text.contains("<!DOCTYPE")
        {
            continue;
        }
        let prov = SourceProvenance::RemoteMan {
            os: os.id().to_string(),
            page: name.to_string(),
            section: sec,
            url,
        };
        return Some(parse_rendered_manpage(&text, name, Some(sec), prov));
    }
    None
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

    let docs: Vec<ParsedDoc> = pool.install(|| {
        jobs.into_par_iter()
            .filter_map(|(name, secs)| {
                let res = fetch_manpage_sections(os, &name, &secs).map(|mut doc| {
                    let sec = doc.section.unwrap_or(1);
                    doc.provenance = SourceProvenance::Corpus {
                        pack: pack_name.to_string(),
                        page: name.clone(),
                        section: sec,
                        os_label: os.label().to_string(),
                    };
                    doc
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

    if docs.is_empty() {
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
    build_corpus_from_docs(docs, pack_name, os.label(), &source_desc, out_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::SourceProvenance;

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
    fn remote_cache_roundtrip_stats_and_clear() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = RemoteCache::new(tmp.path().to_path_buf());
        let doc = ParsedDoc {
            name: "systemctl".into(),
            section: Some(1),
            aliases: vec![],
            summary: "control systemd".into(),
            synopsis: None,
            options: vec![],
            subcommands: vec![],
            provenance: SourceProvenance::RemoteMan {
                os: "ubuntu".into(),
                page: "systemctl".into(),
                section: 1,
                url: "https://example.com/systemctl.1.gz".into(),
            },
            extractor_version: EXTRACTOR_VERSION,
        };

        assert!(cache.get(TargetOs::Ubuntu, "systemctl").is_none());
        cache.put(TargetOs::Ubuntu, "systemctl", &doc).unwrap();
        assert_eq!(
            cache.get(TargetOs::Ubuntu, "systemctl").as_ref(),
            Some(&doc)
        );
        assert!(cache.get(TargetOs::Arch, "systemctl").is_none());

        let stats = cache.stats().unwrap();
        assert_eq!(stats.entry_count, 1);
        assert!(stats.total_bytes > 0);
        assert_eq!(cache.clear().unwrap(), 1);
        assert_eq!(cache.stats().unwrap().entry_count, 0);
    }
}
