#[cfg(target_os = "linux")]
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use crate::builtins;
use crate::extractor::help::{
    parse_help_text, probe_help, resolve_safe_binary, HelpFallbackPolicy, HELP_TIMEOUT,
};
use crate::extractor::{extract_manpage_file, read_manpage_source};
use crate::model::{Hint, ParsedDoc, SourceProvenance};
use crate::parser::{unquote_token, ParsedToken};
use crate::storage::corpus::CorpusManager;
use crate::storage::local_cache::{file_fingerprint, LocalCache};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceMode {
    Auto,
    Local,
    Corpus,
}

#[derive(Debug, Clone)]
pub struct ResolveContext {
    pub source_mode: SourceMode,
    pub pinned_corpus: Option<String>,
    pub corpus_order: Vec<String>,
    pub help_policy: HelpFallbackPolicy,
    pub use_cache: bool,
    pub os_label: String,
}

#[derive(Debug, Clone)]
pub struct Resolver {
    cache: LocalCache,
    corpus: CorpusManager,
}

impl Resolver {
    pub fn new(cache: LocalCache, corpus: CorpusManager) -> Self {
        Self { cache, corpus }
    }

    /// Resolves a command plus any following subcommand words (e.g. `git commit`, `docker compose up`).
    /// Returns `(Option<ParsedDoc>, consumed_subcommand_count)`.
    pub fn resolve_with_subcommands(
        &self,
        raw_cmd: &str,
        rest_words: &[ParsedToken],
        ctx: &ResolveContext,
    ) -> (Option<ParsedDoc>, usize) {
        let base_cmd = raw_cmd.rsplit('/').next().unwrap_or(raw_cmd);

        // Collect up to 2 candidate non-flag subcommand tokens.
        let mut candidate_subs = Vec::new();
        for tok in rest_words.iter().take(2) {
            let unq = unquote_token(&tok.text);
            if unq.starts_with('-')
                || unq.contains('/')
                || unq.contains('.')
                || unq.contains('=')
                || unq.is_empty()
                || !unq
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            {
                break;
            }
            candidate_subs.push(unq);
        }

        // Try longest hyphenated manpage / corpus entry first (e.g. `docker-compose-up`, `git-commit`).
        for n in (1..=candidate_subs.len()).rev() {
            let subs = &candidate_subs[..n];
            if let Some(doc) = self.resolve_exact_subcommand(raw_cmd, base_cmd, subs, ctx) {
                return (Some(doc), n);
            }
        }

        // Resolve base command.
        let base_doc = self.resolve_command(raw_cmd, &[], ctx);
        if let Some(ref parent) = base_doc {
            // Only probe `--help` for nested subcommands when the parent explicitly lists the subcommand!
            if !candidate_subs.is_empty()
                && ctx.source_mode != SourceMode::Corpus
                && parent.find_subcommand(&candidate_subs[0]).is_some()
            {
                let mut path = vec![base_cmd.to_string()];
                path.push(candidate_subs[0].clone());
                if let Some(sub_doc) = self.resolve_local_help(raw_cmd, &path, ctx) {
                    // Check for a 2nd-level subcommand (e.g. `docker compose up`).
                    if candidate_subs.len() >= 2
                        && sub_doc.find_subcommand(&candidate_subs[1]).is_some()
                    {
                        let mut path2 = path.clone();
                        path2.push(candidate_subs[1].clone());
                        if let Some(sub2_doc) = self.resolve_local_help(raw_cmd, &path2, ctx) {
                            return (Some(sub2_doc), 2);
                        }
                    }
                    return (Some(sub_doc), 1);
                }
            }
        }

        (base_doc, 0)
    }

    fn resolve_exact_subcommand(
        &self,
        raw_cmd: &str,
        base_cmd: &str,
        subs: &[String],
        ctx: &ResolveContext,
    ) -> Option<ParsedDoc> {
        let hyphenated = std::iter::once(base_cmd)
            .chain(subs.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join("-");

        // Check local manpage for hyphenated form (`git-commit(1)`).
        if ctx.source_mode != SourceMode::Corpus {
            if let Some(doc) = self.resolve_local_man(&hyphenated, subs, ctx) {
                return Some(doc);
            }
            // Also try safe `--help` if the parent already lists `subs[0]` (handled in caller),
            // or if base command itself had no manpage.
            let _ = raw_cmd;
        }

        // Check corpus for hyphenated form.
        if ctx.source_mode != SourceMode::Local {
            if let Some(doc) = self.resolve_corpus(&hyphenated, ctx) {
                return Some(doc);
            }
        }

        None
    }

    /// Resolves a single command name following DESIGN.md Section 7 cascade order.
    pub fn resolve_command(
        &self,
        raw_cmd: &str,
        subcommands: &[String],
        ctx: &ResolveContext,
    ) -> Option<ParsedDoc> {
        let base_cmd = raw_cmd.rsplit('/').next().unwrap_or(raw_cmd);

        // 1. Embedded POSIX/Bash builtins (zero I/O)
        if subcommands.is_empty() {
            if let Some(doc) = builtins::lookup_builtin(base_cmd) {
                // Only use builtin doc in `auto`/`local`, unless corpus doesn't have it.
                if ctx.source_mode != SourceMode::Corpus {
                    return Some(doc.clone());
                }
            }
        }

        // 2–4. Local cache -> local man -> local --help
        if ctx.source_mode != SourceMode::Corpus {
            if let Some(doc) = self.resolve_local_man(base_cmd, subcommands, ctx) {
                return Some(doc);
            }

            let mut cmd_path = vec![base_cmd.to_string()];
            cmd_path.extend_from_slice(subcommands);
            if let Some(doc) = self.resolve_local_help(raw_cmd, &cmd_path, ctx) {
                return Some(doc);
            }
        }

        // 5. Installed read-only SQLite corpus packs
        if ctx.source_mode != SourceMode::Local {
            let query = if subcommands.is_empty() {
                base_cmd.to_string()
            } else {
                std::iter::once(base_cmd)
                    .chain(subcommands.iter().map(String::as_str))
                    .collect::<Vec<_>>()
                    .join("-")
            };
            if let Some(doc) = self.resolve_corpus(&query, ctx) {
                return Some(doc);
            }
        }

        // In `--source corpus`, still allow shell builtins if corpus has no page.
        if ctx.source_mode == SourceMode::Corpus && subcommands.is_empty() {
            if let Some(doc) = builtins::lookup_builtin(base_cmd) {
                return Some(doc.clone());
            }
        }

        None
    }

    fn resolve_local_man(
        &self,
        page_name: &str,
        subcommands: &[String],
        ctx: &ResolveContext,
    ) -> Option<ParsedDoc> {
        let (man_path, section) = locate_local_manpage(page_name)?;
        let canonical = man_path.canonicalize().unwrap_or_else(|_| man_path.clone());
        let canonical_str = canonical.to_string_lossy();
        let (mtime_ns, size) = file_fingerprint(&canonical).ok()?;
        let cache_key = LocalCache::cache_key(&canonical_str, subcommands, "local_man");

        if ctx.use_cache {
            if let Some(cached) = self.cache.get(&cache_key, mtime_ns, size) {
                return Some(cached);
            }
        }

        // Resolve source text & provenance using resolved `.so` target if redirected.
        let prov = SourceProvenance::LocalMan {
            page: page_name.to_string(),
            section,
            path: canonical_str.to_string(),
            os_label: ctx.os_label.clone(),
        };
        let (doc, _resolved_path) =
            extract_manpage_file(&canonical, page_name, Some(section), prov, true).ok()?;

        // Cache even when `--no-cache` bypassed reading (write-through).
        let _ = self.cache.put(&cache_key, mtime_ns, size, &doc);
        let _ = read_manpage_source;
        Some(doc)
    }

    fn resolve_local_help(
        &self,
        raw_cmd: &str,
        command_path: &[String],
        ctx: &ResolveContext,
    ) -> Option<ParsedDoc> {
        let binary = resolve_safe_binary(raw_cmd, ctx.help_policy)?;
        let canonical = binary.canonicalize().unwrap_or_else(|_| binary.clone());
        let canonical_str = canonical.to_string_lossy();
        let (mtime_ns, size) = file_fingerprint(&canonical).ok()?;
        let subs = if command_path.len() > 1 {
            &command_path[1..]
        } else {
            &[]
        };
        let cache_key = LocalCache::cache_key(&canonical_str, subs, "local_help");

        if ctx.use_cache {
            if let Some(cached) = self.cache.get(&cache_key, mtime_ns, size) {
                return Some(cached);
            }
        }

        let help_text = probe_help(&canonical, subs, HELP_TIMEOUT)?;
        let doc = parse_help_text(&help_text, command_path, &canonical_str, &ctx.os_label);
        if doc.options.is_empty() && doc.subcommands.is_empty() && doc.summary.is_empty() {
            return None;
        }
        let _ = self.cache.put(&cache_key, mtime_ns, size, &doc);
        Some(doc)
    }

    fn resolve_corpus(&self, query: &str, ctx: &ResolveContext) -> Option<ParsedDoc> {
        for pack in self.candidate_packs(ctx) {
            if let Some(doc) = self.corpus.lookup(&pack, query) {
                return Some(doc);
            }
        }
        None
    }

    fn candidate_packs(&self, ctx: &ResolveContext) -> Vec<String> {
        if let Some(ref pinned) = ctx.pinned_corpus {
            return vec![pinned.clone()];
        }
        let mut order = ctx.corpus_order.clone();
        if let Ok(installed) = self.corpus.list() {
            for p in installed {
                if !order.contains(&p.pack_name) {
                    order.push(p.pack_name);
                }
            }
        }
        order
    }

    pub fn maybe_add_os_mismatch_hints(
        &self,
        cmd_name: &str,
        local_source: &SourceProvenance,
        unmatched_flags: &[String],
        original_input: &str,
        ctx: &ResolveContext,
        hints: &mut Vec<Hint>,
    ) {
        let packs = self.candidate_packs(ctx);
        if packs.is_empty() {
            return;
        }
        let local_label = match local_source {
            SourceProvenance::LocalMan {
                page,
                section,
                os_label,
                ..
            } => format!("local {page}({section}) ({os_label})"),
            SourceProvenance::LocalHelp { command_path, .. } => {
                format!("local --help ({})", command_path.join(" "))
            }
            _ => "local docs".to_string(),
        };

        for flag in unmatched_flags {
            for pack in &packs {
                if let Some(doc) = self.corpus.lookup(pack, cmd_name) {
                    if doc.has_flag(flag) {
                        hints.push(Hint {
                            code: "os_mismatch".to_string(),
                            message: format!(
                                "'{flag}' is not documented in {local_label}, but is defined in corpus '{pack}'."
                            ),
                            suggested_command: Some(format!(
                                "explainshell --corpus {pack} \"{original_input}\""
                            )),
                        });
                        break;
                    }
                }
            }
        }
    }

    pub fn maybe_add_missing_corpus_hint(&self, cmd_name: &str, hints: &mut Vec<Hint>) {
        let has_packs = self.corpus.list().map(|p| !p.is_empty()).unwrap_or(false);
        if !has_packs {
            hints.push(Hint {
                code: "missing_corpus".to_string(),
                message: format!(
                    "'{cmd_name}' was not found locally and no offline corpus pack is installed."
                ),
                suggested_command: Some(
                    "explainshell corpus build <manpages-dir> --name ubuntu-24.04".to_string(),
                ),
            });
        }
    }
}

/// Locates a local manpage path and section using priority `1, 8, 6, 5`.
pub fn locate_local_manpage(name: &str) -> Option<(PathBuf, u8)> {
    // Reject suspicious names containing path separators.
    if name.is_empty() || name.contains('/') || name.contains('\\') || name == "." || name == ".." {
        return None;
    }

    // Check `MANPATH` directories directly first (fast, avoids spawning `man`).
    let man_dirs = candidate_man_roots();
    for section in [1u8, 8, 6, 5] {
        for root in &man_dirs {
            let sec_dir = root.join(format!("man{section}"));
            for ext in ["", ".gz", ".xz", ".zst"] {
                let p = sec_dir.join(format!("{name}.{section}{ext}"));
                if p.is_file() {
                    return Some((p, section));
                }
            }
        }
    }

    // Fall back to `man -w` if available.
    for section in [1u8, 8, 6, 5] {
        let output = Command::new("man")
            .args(["-w", &section.to_string(), name])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if output.status.success() {
            let line = String::from_utf8_lossy(&output.stdout);
            let first = line.lines().next()?.trim();
            if !first.is_empty() {
                let p = PathBuf::from(first);
                if p.is_file() {
                    return Some((p, section));
                }
            }
        }
    }
    None
}

fn candidate_man_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(mp) = std::env::var("MANPATH") {
        for part in mp.split(':') {
            if !part.is_empty() {
                roots.push(PathBuf::from(part));
            }
        }
    }
    for default in [
        "/opt/homebrew/share/man",
        "/usr/local/share/man",
        "/usr/share/man",
    ] {
        let p = PathBuf::from(default);
        if p.is_dir() && !roots.contains(&p) {
            roots.push(p);
        }
    }
    roots
}

/// Detects a concise OS label for local provenance tags (cached once per process).
pub fn detect_os_label() -> String {
    static OS_LABEL: OnceLock<String> = OnceLock::new();
    OS_LABEL
        .get_or_init(|| {
            #[cfg(target_os = "macos")]
            {
                if let Ok(out) = Command::new("sw_vers").arg("-productVersion").output() {
                    if out.status.success() {
                        let ver = String::from_utf8_lossy(&out.stdout);
                        let major = ver.trim().split('.').next().unwrap_or("");
                        if !major.is_empty() {
                            return format!("macOS {major}");
                        }
                    }
                }
                "macOS".to_string()
            }
            #[cfg(target_os = "linux")]
            {
                if let Ok(content) = fs::read_to_string("/etc/os-release") {
                    for line in content.lines() {
                        if let Some(val) = line.strip_prefix("PRETTY_NAME=") {
                            return val.trim_matches('"').to_string();
                        }
                    }
                }
                "Linux".to_string()
            }
            #[cfg(not(any(target_os = "macos", target_os = "linux")))]
            {
                let _ = fs::read_to_string;
                let _ = Path::new;
                std::env::consts::OS.to_string()
            }
        })
        .clone()
}
