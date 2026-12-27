//! OS-aware documentation lookup cascade combining embedded builtins, local `man` pages,
//! sandboxed `--help` probing, flat JSON caches, read-only SQLite corpus packs, and remote fetches.
//!
//! Key types and helpers: `SourceMode`, `ResolveContext`, `Resolver`, `locate_local_manpage`,
//! `locate_local_manpage_for_shell`, and `detect_os_label`.
//! Enforces a strict tier-by-tier local-first cascade (builtins -> local -> corpus -> remote ->
//! builtin fallback), checking hyphenated subcommands before the base command within each tier.
//! Also caches `manpath` discovery so local misses avoid repeated `man -w` subprocess spawns,
//! and emits `os_mismatch`, `shell_mismatch`, `try_target_os`, and `offline_mode` hints.
//! See `docs/developer/resolution-and-extraction.md`.

#[cfg(target_os = "linux")]
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use crate::builtins::{self, ShellDialect};
use crate::extractor::help::{
    parse_help_text, probe_help, resolve_safe_binary, HelpFallbackPolicy, HELP_TIMEOUT,
};
use crate::extractor::{extract_manpage_file, read_manpage_source};
use crate::model::{Hint, ParsedDoc, SourceProvenance};
use crate::parser::{unquote_token, ParsedToken};
use crate::remote::{fetch_manpage_with_raw_outcome, RemoteCache, RemoteFetchOutcome, TargetOs};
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
    pub target_os: Option<TargetOs>,
    pub host_os: Option<TargetOs>,
    pub offline: bool,
    pub shell: ShellDialect,
}

impl ResolveContext {
    /// Returns true when the requested target OS matches the host OS (or no `--os` was passed).
    pub fn target_matches_host(&self) -> bool {
        self.target_os.is_none() || self.target_os == self.host_os
    }

    pub fn effective_os(&self) -> Option<TargetOs> {
        self.target_os.or(self.host_os)
    }
}

#[derive(Debug, Clone)]
pub struct Resolver {
    cache: LocalCache,
    remote_cache: RemoteCache,
    corpus: CorpusManager,
}

impl Resolver {
    pub fn new(cache: LocalCache, remote_cache: RemoteCache, corpus: CorpusManager) -> Self {
        Self {
            cache,
            remote_cache,
            corpus,
        }
    }

    /// Resolves a command plus any following subcommand words (e.g. `git commit`, `docker compose up`)
    /// using a strict tier-by-tier cascade: builtins -> local -> corpus -> remote -> builtin fallback.
    ///
    /// Invariant: Each enabled tier must check hyphenated subcommands and then `base_cmd`, and
    /// return immediately on a hit without falling through to slower tiers. Never query corpus
    /// packs or remote servers speculatively before checking whether the base command resolves in
    /// the current tier—this preserves local accuracy and guarantees zero network calls for locally
    /// resolvable commands.
    ///
    /// Returns `(Option<ParsedDoc>, consumed_subcommand_count)`.
    pub fn resolve_with_subcommands(
        &self,
        raw_cmd: &str,
        rest_words: &[ParsedToken],
        ctx: &ResolveContext,
    ) -> (Option<ParsedDoc>, usize) {
        let base_cmd = raw_cmd.rsplit('/').next().unwrap_or(raw_cmd);
        let use_local = ctx.source_mode != SourceMode::Corpus && ctx.target_matches_host();
        let allow_corpus = ctx.source_mode != SourceMode::Local;
        let allow_remote = ctx.source_mode != SourceMode::Local
            && (!ctx.target_matches_host() || ctx.source_mode == SourceMode::Auto);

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

        // 1. Embedded shell builtins (zero I/O)
        if use_local {
            if let Some(doc) = builtins::lookup_builtin_for_shell(base_cmd, ctx.shell) {
                return (Some(doc.clone()), 0);
            }
        }

        // 2. Local documentation (hyphenated manpages -> base man/help -> nested --help)
        if use_local {
            for n in (1..=candidate_subs.len()).rev() {
                let subs = &candidate_subs[..n];
                let hyphenated = join_hyphenated(base_cmd, subs);
                if let Some(doc) = self.resolve_local_man(&hyphenated, subs, ctx) {
                    return (Some(doc), n);
                }
            }

            let base_doc = self.resolve_local_man(base_cmd, &[], ctx).or_else(|| {
                let cmd_path = vec![base_cmd.to_string()];
                self.resolve_local_help(raw_cmd, &cmd_path, ctx)
            });
            if let Some(parent) = base_doc {
                if let Some((sub_doc, consumed)) =
                    self.resolve_nested_local_help(raw_cmd, base_cmd, &parent, &candidate_subs, ctx)
                {
                    return (Some(sub_doc), consumed);
                }
                return (Some(parent), 0);
            }
        }

        // 3. Installed offline SQLite corpus packs
        if allow_corpus {
            let packs = self.candidate_packs(ctx);
            if !packs.is_empty() {
                for n in (1..=candidate_subs.len()).rev() {
                    let hyphenated = join_hyphenated(base_cmd, &candidate_subs[..n]);
                    if let Some(doc) = self.resolve_corpus_in_packs(&packs, &hyphenated) {
                        return (Some(doc), n);
                    }
                }
                if let Some(doc) = self.resolve_corpus_in_packs(&packs, base_cmd) {
                    return (Some(doc), 0);
                }
            }
        }

        // 4. Remote JSON cache / on-demand upstream fetch
        if allow_remote {
            for n in (1..=candidate_subs.len()).rev() {
                let hyphenated = join_hyphenated(base_cmd, &candidate_subs[..n]);
                if let Some(doc) = self.resolve_remote(&hyphenated, ctx) {
                    return (Some(doc), n);
                }
            }
            if let Some(doc) = self.resolve_remote(base_cmd, ctx) {
                return (Some(doc), 0);
            }
        }

        // 5. Embedded shell builtins fallback when targeting another OS or `--source corpus`.
        if !use_local {
            if let Some(doc) = builtins::lookup_builtin_for_shell(base_cmd, ctx.shell) {
                return (Some(doc.clone()), 0);
            }
        }

        (None, 0)
    }

    fn resolve_nested_local_help(
        &self,
        raw_cmd: &str,
        base_cmd: &str,
        parent: &ParsedDoc,
        candidate_subs: &[String],
        ctx: &ResolveContext,
    ) -> Option<(ParsedDoc, usize)> {
        // Only probe `--help` for nested subcommands when the parent explicitly lists the subcommand.
        if candidate_subs.is_empty() || parent.find_subcommand(&candidate_subs[0]).is_none() {
            return None;
        }
        let mut path = vec![base_cmd.to_string(), candidate_subs[0].clone()];
        let sub_doc = self.resolve_local_help(raw_cmd, &path, ctx)?;
        // Check for a 2nd-level subcommand (e.g. `docker compose up`).
        if candidate_subs.len() >= 2 && sub_doc.find_subcommand(&candidate_subs[1]).is_some() {
            path.push(candidate_subs[1].clone());
            if let Some(sub2_doc) = self.resolve_local_help(raw_cmd, &path, ctx) {
                return Some((sub2_doc, 2));
            }
        }
        Some((sub_doc, 1))
    }

    /// Resolves a single command name following the OS-aware local-first cascade:
    /// - When `--os` is omitted or matches the host OS:
    ///   embedded builtins -> local cache/man -> local --help -> corpus -> remote cache/fetch for host OS.
    /// - When `--os` differs from the host OS:
    ///   corpus matching target OS -> remote cache/fetch for target OS -> embedded builtins fallback.
    pub fn resolve_command(
        &self,
        raw_cmd: &str,
        subcommands: &[String],
        ctx: &ResolveContext,
    ) -> Option<ParsedDoc> {
        let base_cmd = raw_cmd.rsplit('/').next().unwrap_or(raw_cmd);
        let use_local = ctx.source_mode != SourceMode::Corpus && ctx.target_matches_host();

        // 1. Embedded shell builtins (zero I/O)
        if subcommands.is_empty() && use_local {
            if let Some(doc) = builtins::lookup_builtin_for_shell(base_cmd, ctx.shell) {
                return Some(doc.clone());
            }
        }

        // 2–4. Local cache -> local man -> local --help (only when targeting host OS)
        if use_local {
            if let Some(doc) = self.resolve_local_man(base_cmd, subcommands, ctx) {
                return Some(doc);
            }

            let mut cmd_path = vec![base_cmd.to_string()];
            cmd_path.extend_from_slice(subcommands);
            if let Some(doc) = self.resolve_local_help(raw_cmd, &cmd_path, ctx) {
                return Some(doc);
            }
        }

        let query = if subcommands.is_empty() {
            base_cmd.to_string()
        } else {
            join_hyphenated(base_cmd, subcommands)
        };

        // 5. Installed read-only SQLite corpus packs
        if ctx.source_mode != SourceMode::Local {
            if let Some(doc) = self.resolve_corpus(&query, ctx) {
                return Some(doc);
            }
        }

        // 6. Remote JSON cache / on-demand upstream fetch for effective OS (target_os or host_os)
        if ctx.source_mode != SourceMode::Local {
            let allow_remote = if ctx.target_matches_host() {
                ctx.source_mode == SourceMode::Auto
            } else {
                true
            };
            if allow_remote {
                if let Some(doc) = self.resolve_remote(&query, ctx) {
                    return Some(doc);
                }
            }
        }

        // Allow embedded shell builtins as a fallback when targeting another OS or `--source corpus`.
        if subcommands.is_empty() {
            if let Some(doc) = builtins::lookup_builtin_for_shell(base_cmd, ctx.shell) {
                return Some(doc.clone());
            }
        }

        None
    }

    fn resolve_remote(&self, query: &str, ctx: &ResolveContext) -> Option<ParsedDoc> {
        let os = ctx.effective_os()?;
        if ctx.use_cache {
            if let Some(cached) = self.remote_cache.get(os, query) {
                return Some(cached);
            }
            if self.remote_cache.is_cached_miss(os, query) {
                return None;
            }
        }
        if ctx.offline {
            return None;
        }
        match fetch_manpage_with_raw_outcome(os, query) {
            RemoteFetchOutcome::Found(pair) => {
                let (raw, doc) = *pair;
                let _ = self.remote_cache.put_raw(os, query, &raw);
                let _ = self.remote_cache.put_parsed(os, query, &doc);
                Some(doc)
            }
            RemoteFetchOutcome::NotFound => {
                let _ = self.remote_cache.put_miss(os, query);
                None
            }
            RemoteFetchOutcome::Unavailable => None,
        }
    }

    fn resolve_local_man(
        &self,
        page_name: &str,
        subcommands: &[String],
        ctx: &ResolveContext,
    ) -> Option<ParsedDoc> {
        let (man_path, section) = locate_local_manpage_for_shell(page_name, ctx.shell)?;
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
        let packs = self.candidate_packs(ctx);
        self.resolve_corpus_in_packs(&packs, query)
    }

    fn resolve_corpus_in_packs(&self, packs: &[String], query: &str) -> Option<ParsedDoc> {
        for pack in packs {
            if let Some(doc) = self.corpus.lookup(pack, query) {
                return Some(doc);
            }
        }
        None
    }

    fn candidate_packs(&self, ctx: &ResolveContext) -> Vec<String> {
        if let Some(ref pinned) = ctx.pinned_corpus {
            return vec![pinned.clone()];
        }
        // When explicitly targeting a non-host OS, only consult corpus packs matching that OS.
        if let Some(target) = ctx.target_os {
            if !ctx.target_matches_host() {
                let prefix = target.id();
                let mut matched = Vec::new();
                for name in &ctx.corpus_order {
                    if name == prefix || name.starts_with(&format!("{prefix}-")) {
                        matched.push(name.clone());
                    }
                }
                if let Ok(installed) = self.corpus.list() {
                    for p in installed {
                        let matches_name =
                            p.pack_name == prefix || p.pack_name.starts_with(&format!("{prefix}-"));
                        let matches_label = p.os_label.to_ascii_lowercase().contains(prefix);
                        if (matches_name || matches_label) && !matched.contains(&p.pack_name) {
                            matched.push(p.pack_name);
                        }
                    }
                }
                return matched;
            }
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
                                "explain --corpus {pack} \"{original_input}\""
                            )),
                        });
                        break;
                    }
                }
            }
        }
    }

    pub fn maybe_add_shell_mismatch_hints(
        &self,
        cmd_name: &str,
        builtin_source: &SourceProvenance,
        unmatched_flags: &[String],
        original_input: &str,
        ctx: &ResolveContext,
        hints: &mut Vec<Hint>,
    ) {
        let SourceProvenance::ShellBuiltin {
            shell: current_label,
            ..
        } = builtin_source
        else {
            return;
        };

        for flag in unmatched_flags {
            if let Some(other_shell) =
                builtins::find_flag_in_other_shells(cmd_name, flag, ctx.shell, builtin_source)
            {
                hints.push(Hint {
                    code: "shell_mismatch".to_string(),
                    message: format!(
                        "'{flag}' is not documented for shell builtin '{cmd_name}' ({current_label}), but is defined in {}.",
                        other_shell.as_str()
                    ),
                    suggested_command: Some(format!(
                        "explain --shell {} \"{original_input}\"",
                        other_shell.as_str()
                    )),
                });
            }
        }
    }

    pub fn maybe_add_unmatched_command_hint(
        &self,
        cmd_name: &str,
        original_input: &str,
        ctx: &ResolveContext,
        hints: &mut Vec<Hint>,
    ) {
        if let Some(target) = ctx.target_os {
            if !ctx.target_matches_host() {
                if ctx.offline {
                    hints.push(Hint {
                        code: "offline_mode".to_string(),
                        message: format!(
                            "'{cmd_name}' was not found in offline packs/cache for {} and --offline is set.",
                            target.label()
                        ),
                        suggested_command: Some(format!(
                            "explain --os {} \"{original_input}\"",
                            target.id()
                        )),
                    });
                }
                return;
            }
        }

        let alt = ctx
            .host_os
            .map(TargetOs::default_alternative)
            .unwrap_or(TargetOs::Ubuntu);
        hints.push(Hint {
            code: "try_target_os".to_string(),
            message: format!(
                "'{cmd_name}' was not found on {}. If this command is for another OS, specify --os ({}).",
                ctx.os_label,
                TargetOs::all_names()
            ),
            suggested_command: Some(format!(
                "explain --os {} \"{original_input}\"",
                alt.id()
            )),
        });
    }
}

fn join_hyphenated(base_cmd: &str, subs: &[String]) -> String {
    std::iter::once(base_cmd)
        .chain(subs.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join("-")
}

/// Locates a local manpage path and section using priority `1, 8, 6, 5`.
pub fn locate_local_manpage(name: &str) -> Option<(PathBuf, u8)> {
    locate_local_manpage_for_shell(name, ShellDialect::Posix)
}

/// Locates a local manpage path and section using priority `1, 8, 6, 5`,
/// appending Fish's bundled manpage directories when `shell == ShellDialect::Fish`.
pub fn locate_local_manpage_for_shell(name: &str, shell: ShellDialect) -> Option<(PathBuf, u8)> {
    // Reject suspicious names containing path separators.
    if name.is_empty() || name.contains('/') || name.contains('\\') || name == "." || name == ".." {
        return None;
    }

    // 1. Check `MANPATH` + default roots (+ Fish man dirs for Fish shell) directly (zero subprocesses).
    let man_dirs = candidate_man_roots(shell);
    if let Some(found) = search_man_roots(&man_dirs, name) {
        return Some(found);
    }

    // 2. Query `manpath` once per process to cover platform paths (e.g. Xcode CommandLineTools).
    if let Some(sys_roots) = system_manpath_roots() {
        let extra_roots: Vec<PathBuf> = sys_roots
            .iter()
            .filter(|r| !man_dirs.contains(r))
            .cloned()
            .collect();
        return search_man_roots(&extra_roots, name);
    }

    // 3. Fall back to `man -w` only when `manpath` itself is unavailable.
    let probe = Command::new("man")
        .args(["-w", name])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !probe.status.success() {
        return None;
    }
    let line = String::from_utf8_lossy(&probe.stdout);
    if let Some(first) = line.lines().next().map(str::trim).filter(|s| !s.is_empty()) {
        let p = PathBuf::from(first);
        if p.is_file()
            && p.parent()
                .and_then(|d| d.file_name())
                .and_then(|n| n.to_str())
                == Some("man1")
        {
            return Some((p, 1));
        }
    }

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

fn search_man_roots(roots: &[PathBuf], name: &str) -> Option<(PathBuf, u8)> {
    for section in [1u8, 8, 6, 5] {
        let suffixes: &[&str] = match section {
            1 => &["", "m", "p", "ssl"],
            8 => &["", "m"],
            _ => &[""],
        };
        for root in roots {
            let sec_dir = root.join(format!("man{section}"));
            if !sec_dir.is_dir() {
                continue;
            }
            for suffix in suffixes {
                for ext in ["", ".gz", ".xz", ".zst"] {
                    let p = sec_dir.join(format!("{name}.{section}{suffix}{ext}"));
                    if p.is_file() {
                        return Some((p, section));
                    }
                }
            }
        }
    }
    None
}

fn system_manpath_roots() -> Option<&'static [PathBuf]> {
    static SYS_MANPATH: OnceLock<Option<Vec<PathBuf>>> = OnceLock::new();
    SYS_MANPATH
        .get_or_init(|| {
            let out = Command::new("manpath")
                .arg("-q")
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .output()
                .ok()
                .filter(|o| o.status.success())
                .or_else(|| {
                    Command::new("manpath")
                        .stdin(Stdio::null())
                        .stdout(Stdio::piped())
                        .stderr(Stdio::null())
                        .output()
                        .ok()
                        .filter(|o| o.status.success())
                })?;
            let stdout = String::from_utf8_lossy(&out.stdout);
            let mut roots = Vec::new();
            for part in stdout.trim().split(':') {
                if part.is_empty() {
                    continue;
                }
                let p = PathBuf::from(part);
                if p.is_dir() && !roots.contains(&p) {
                    roots.push(p);
                }
            }
            Some(roots)
        })
        .as_deref()
}

fn candidate_man_roots(shell: ShellDialect) -> Vec<PathBuf> {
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
    if shell == ShellDialect::Fish {
        for fish_dir in [
            "/opt/homebrew/share/fish/man",
            "/usr/local/share/fish/man",
            "/usr/share/fish/man",
        ] {
            let p = PathBuf::from(fish_dir);
            if p.is_dir() && !roots.contains(&p) {
                roots.push(p);
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_os_matching_host_behaves_identically_to_default() {
        let base_default = ResolveContext {
            source_mode: SourceMode::Auto,
            pinned_corpus: None,
            corpus_order: vec![],
            help_policy: HelpFallbackPolicy::Never,
            use_cache: false,
            os_label: "macOS".into(),
            target_os: None,
            host_os: Some(TargetOs::Macos),
            offline: true,
            shell: ShellDialect::Posix,
        };
        let mut explicit_same = base_default.clone();
        explicit_same.target_os = Some(TargetOs::Macos);
        let mut explicit_other = base_default.clone();
        explicit_other.target_os = Some(TargetOs::Ubuntu);

        assert!(base_default.target_matches_host());
        assert!(explicit_same.target_matches_host());
        assert!(!explicit_other.target_matches_host());
        assert_eq!(base_default.effective_os(), Some(TargetOs::Macos));
        assert_eq!(explicit_same.effective_os(), Some(TargetOs::Macos));
        assert_eq!(explicit_other.effective_os(), Some(TargetOs::Ubuntu));
    }

    fn tok(text: &str) -> ParsedToken {
        ParsedToken {
            span: crate::model::ByteSpan::new(0, text.len()),
            text: text.to_string(),
            is_operator: false,
        }
    }

    fn make_remote_doc(os: TargetOs, name: &str, summary: &str) -> ParsedDoc {
        ParsedDoc {
            name: name.to_string(),
            section: Some(1),
            aliases: vec![],
            summary: summary.to_string(),
            synopsis: None,
            options: vec![],
            subcommands: vec![],
            provenance: SourceProvenance::RemoteMan {
                os: os.id().to_string(),
                page: name.to_string(),
                section: 1,
                url: format!("https://example.com/{name}.1"),
            },
            extractor_version: crate::model::EXTRACTOR_FINGERPRINT.to_string(),
        }
    }

    fn make_corpus_from_pages(
        corpora_dir: &std::path::Path,
        pack_name: &str,
        pages: &[(&str, &str)],
    ) {
        let src_dir = corpora_dir.parent().unwrap().join("man_src").join("man1");
        std::fs::create_dir_all(&src_dir).unwrap();
        for (name, summary) in pages {
            let content = format!(
                ".TH {} 1\n.SH NAME\n{name} \\- {summary}\n.SH OPTIONS\n.TP\n\\fB\\-v\\fR\nverbose\n",
                name.to_ascii_uppercase()
            );
            std::fs::write(src_dir.join(format!("{name}.1")), content).unwrap();
        }
        std::fs::create_dir_all(corpora_dir).unwrap();
        crate::storage::corpus::build_corpus_pack(
            corpora_dir.parent().unwrap().join("man_src").as_path(),
            pack_name,
            "Ubuntu 24.04",
            &corpora_dir.join(format!("{pack_name}.db")),
            false,
        )
        .unwrap();
    }

    #[test]
    fn builtin_with_positional_does_not_consult_corpus_or_remote() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = LocalCache::new(tmp.path().join("local"));
        let remote_cache = RemoteCache::new(tmp.path().join("remote"));
        let corpora_dir = tmp.path().join("corpora");
        make_corpus_from_pages(&corpora_dir, "ubuntu", &[("echo-hello", "decoy corpus")]);
        remote_cache
            .put_parsed(
                TargetOs::Macos,
                "echo-hello",
                &make_remote_doc(TargetOs::Macos, "echo-hello", "decoy remote"),
            )
            .unwrap();

        let resolver = Resolver::new(cache, remote_cache, CorpusManager::new(corpora_dir));
        let ctx = ResolveContext {
            source_mode: SourceMode::Auto,
            pinned_corpus: None,
            corpus_order: vec!["ubuntu".into()],
            help_policy: HelpFallbackPolicy::Never,
            use_cache: true,
            os_label: "macOS".into(),
            target_os: None,
            host_os: Some(TargetOs::Macos),
            offline: true,
            shell: ShellDialect::Posix,
        };

        let (doc, consumed) = resolver.resolve_with_subcommands("echo", &[tok("hello")], &ctx);
        let doc = doc.expect("expected builtin echo");
        assert_eq!(consumed, 0);
        assert!(matches!(
            doc.provenance,
            SourceProvenance::ShellBuiltin { .. }
        ));
        assert_eq!(doc.name, "echo");
    }

    #[test]
    fn builtin_with_positional_uses_shell_dialect_and_skips_corpus_and_remote() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = LocalCache::new(tmp.path().join("local"));
        let remote_cache = RemoteCache::new(tmp.path().join("remote"));
        let corpora_dir = tmp.path().join("corpora");
        make_corpus_from_pages(&corpora_dir, "ubuntu", &[("type-fd", "decoy corpus")]);
        remote_cache
            .put_parsed(
                TargetOs::Macos,
                "type-fd",
                &make_remote_doc(TargetOs::Macos, "type-fd", "decoy remote"),
            )
            .unwrap();

        let resolver = Resolver::new(cache, remote_cache, CorpusManager::new(corpora_dir));
        let ctx = ResolveContext {
            source_mode: SourceMode::Auto,
            pinned_corpus: None,
            corpus_order: vec!["ubuntu".into()],
            help_policy: HelpFallbackPolicy::Never,
            use_cache: true,
            os_label: "macOS".into(),
            target_os: None,
            host_os: Some(TargetOs::Macos),
            offline: true,
            shell: ShellDialect::Fish,
        };

        let (doc, consumed) = resolver.resolve_with_subcommands("type", &[tok("fd")], &ctx);
        let doc = doc.expect("expected fish builtin type");
        assert_eq!(consumed, 0);
        assert_eq!(
            doc.provenance,
            SourceProvenance::ShellBuiltin {
                shell: "fish".to_string(),
                name: "type".to_string(),
            }
        );
        assert!(doc.find_long_option("--all").is_some());
    }

    #[test]
    fn corpus_base_command_does_not_consult_remote_for_positional_and_respects_source_corpus() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = LocalCache::new(tmp.path().join("local"));
        let remote_cache = RemoteCache::new(tmp.path().join("remote"));
        let corpora_dir = tmp.path().join("corpora");
        make_corpus_from_pages(&corpora_dir, "ubuntu", &[("systemctl", "control systemd")]);
        remote_cache
            .put_parsed(
                TargetOs::Macos,
                "systemctl-restart",
                &make_remote_doc(TargetOs::Macos, "systemctl-restart", "decoy macos remote"),
            )
            .unwrap();
        remote_cache
            .put_parsed(
                TargetOs::Ubuntu,
                "systemctl-restart",
                &make_remote_doc(TargetOs::Ubuntu, "systemctl-restart", "decoy ubuntu remote"),
            )
            .unwrap();

        let resolver = Resolver::new(cache, remote_cache, CorpusManager::new(corpora_dir));

        // 1. SourceMode::Corpus on host OS must not touch remote even for hyphenated forms.
        let host_corpus_ctx = ResolveContext {
            source_mode: SourceMode::Corpus,
            pinned_corpus: None,
            corpus_order: vec!["ubuntu".into()],
            help_policy: HelpFallbackPolicy::Never,
            use_cache: true,
            os_label: "macOS".into(),
            target_os: None,
            host_os: Some(TargetOs::Macos),
            offline: true,
            shell: ShellDialect::Posix,
        };
        let (doc, consumed) =
            resolver.resolve_with_subcommands("systemctl", &[tok("restart")], &host_corpus_ctx);
        let doc = doc.expect("expected corpus systemctl");
        assert_eq!(consumed, 0);
        assert!(matches!(doc.provenance, SourceProvenance::Corpus { .. }));
        assert_eq!(doc.name, "systemctl");

        // 2. SourceMode::Auto targeting non-host OS stops at corpus base command.
        let cross_os_auto_ctx = ResolveContext {
            source_mode: SourceMode::Auto,
            pinned_corpus: None,
            corpus_order: vec!["ubuntu".into()],
            help_policy: HelpFallbackPolicy::Never,
            use_cache: true,
            os_label: "macOS".into(),
            target_os: Some(TargetOs::Ubuntu),
            host_os: Some(TargetOs::Macos),
            offline: true,
            shell: ShellDialect::Posix,
        };
        let (doc, consumed) =
            resolver.resolve_with_subcommands("systemctl", &[tok("restart")], &cross_os_auto_ctx);
        let doc = doc.expect("expected corpus systemctl");
        assert_eq!(consumed, 0);
        assert!(matches!(doc.provenance, SourceProvenance::Corpus { .. }));
        assert_eq!(doc.name, "systemctl");
    }

    #[test]
    fn corpus_prefers_hyphenated_subcommand_over_base() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = LocalCache::new(tmp.path().join("local"));
        let remote_cache = RemoteCache::new(tmp.path().join("remote"));
        let corpora_dir = tmp.path().join("corpora");
        make_corpus_from_pages(
            &corpora_dir,
            "ubuntu",
            &[
                ("git", "version control"),
                ("git-commit", "record changes to the repository"),
            ],
        );

        let resolver = Resolver::new(cache, remote_cache, CorpusManager::new(corpora_dir));
        let ctx = ResolveContext {
            source_mode: SourceMode::Corpus,
            pinned_corpus: Some("ubuntu".into()),
            corpus_order: vec!["ubuntu".into()],
            help_policy: HelpFallbackPolicy::Never,
            use_cache: true,
            os_label: "Ubuntu 24.04".into(),
            target_os: None,
            host_os: None,
            offline: true,
            shell: ShellDialect::Posix,
        };

        let (doc, consumed) = resolver.resolve_with_subcommands("git", &[tok("commit")], &ctx);
        let doc = doc.expect("expected corpus git-commit");
        assert_eq!(consumed, 1);
        assert_eq!(doc.name, "git-commit");
        assert!(matches!(doc.provenance, SourceProvenance::Corpus { .. }));
    }

    #[test]
    fn remote_cached_miss_skips_network_for_hyphenated_and_resolves_base() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = LocalCache::new(tmp.path().join("local"));
        let remote_cache = RemoteCache::new(tmp.path().join("remote"));
        let corpora_dir = tmp.path().join("corpora");
        let fd_doc = make_remote_doc(TargetOs::Ubuntu, "fd", "find entries in the filesystem");
        remote_cache.put_miss(TargetOs::Ubuntu, "fd-fish").unwrap();
        remote_cache
            .put_parsed(TargetOs::Ubuntu, "fd", &fd_doc)
            .unwrap();

        let resolver = Resolver::new(cache, remote_cache, CorpusManager::new(corpora_dir));
        let ctx = ResolveContext {
            source_mode: SourceMode::Auto,
            pinned_corpus: None,
            corpus_order: vec![],
            help_policy: HelpFallbackPolicy::Never,
            use_cache: true,
            os_label: "macOS".into(),
            target_os: Some(TargetOs::Ubuntu),
            host_os: Some(TargetOs::Macos),
            offline: false,
            shell: ShellDialect::Posix,
        };

        let (doc, consumed) = resolver.resolve_with_subcommands("fd", &[tok("fish")], &ctx);
        assert_eq!(consumed, 0);
        assert_eq!(doc.as_ref(), Some(&fd_doc));
    }
}
