//! OS-aware documentation lookup cascade combining embedded builtins, local `man` pages,
//! sandboxed `--help` probing, flat JSON caches, read-only SQLite corpus packs, and remote fetches.
//!
//! Key types and helpers: `SourceMode`, `ResolveContext`, `Resolver`, `locate_local_manpage`,
//! `locate_local_manpage_for_shell`, and `detect_os_label`. Also emits `os_mismatch`,
//! `shell_mismatch`, `try_target_os`, and `offline_mode` hints.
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
use crate::remote::{fetch_manpage_with_raw, RemoteCache, TargetOs};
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
            // Only probe `--help` for nested subcommands when the parent explicitly lists the subcommand
            // and we are targeting the host OS!
            if !candidate_subs.is_empty()
                && ctx.source_mode != SourceMode::Corpus
                && ctx.target_matches_host()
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

        // Check local manpage for hyphenated form (`git-commit(1)`) only when target matches host.
        if ctx.source_mode != SourceMode::Corpus && ctx.target_matches_host() {
            if let Some(doc) = self.resolve_local_man(&hyphenated, subs, ctx) {
                return Some(doc);
            }
            let _ = raw_cmd;
        }

        // Check corpus for hyphenated form.
        if ctx.source_mode != SourceMode::Local {
            if let Some(doc) = self.resolve_corpus(&hyphenated, ctx) {
                return Some(doc);
            }
        }

        // Check remote cache / upstream fetch for hyphenated form when targeting an OS.
        if ctx.source_mode != SourceMode::Local {
            if let Some(doc) = self.resolve_remote(&hyphenated, ctx) {
                return Some(doc);
            }
        }

        None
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
            std::iter::once(base_cmd)
                .chain(subcommands.iter().map(String::as_str))
                .collect::<Vec<_>>()
                .join("-")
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
        }
        if ctx.offline {
            return None;
        }
        let (raw, doc) = fetch_manpage_with_raw(os, query)?;
        let _ = self.remote_cache.put_raw(os, query, &raw);
        let _ = self.remote_cache.put_parsed(os, query, &doc);
        Some(doc)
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

    // Check `MANPATH` directories directly first (fast, avoids spawning `man`).
    let man_dirs = candidate_man_roots(shell);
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
}
