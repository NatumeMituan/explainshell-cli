//! Embedded shell operators, keywords, redirections, and dialect-aware builtins loaded from
//! `data/shell_builtins.json` via `include_str!` and indexed once with `OnceLock`.
//!
//! Key entry points: `ShellDialect`, `lookup_operator`, `lookup_keyword`, `lookup_builtin`,
//! `lookup_builtin_for_shell`, `find_flag_in_other_shells`, and `explain_redirection`.
//! See `docs/developer/resolution-and-extraction.md`.

use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

use serde::Deserialize;

use crate::model::{
    ArgCardinality, OptionSpec, ParsedDoc, SourceProvenance, EXTRACTOR_FINGERPRINT,
};

const RAW_BUILTINS: &str = include_str!("../data/shell_builtins.json");

/// Shell dialect used when resolving embedded shell builtins and dialect-specific man pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShellDialect {
    Posix,
    Bash,
    Zsh,
    Fish,
}

impl ShellDialect {
    /// Parses a shell name or basename (stripping any leading `-` from login shells).
    pub fn parse(raw: &str) -> Option<Self> {
        let normalized = raw.trim().trim_start_matches('-').to_ascii_lowercase();
        match normalized.as_str() {
            "posix" | "sh" | "dash" | "ash" | "ksh" => Some(Self::Posix),
            "bash" => Some(Self::Bash),
            "zsh" => Some(Self::Zsh),
            "fish" => Some(Self::Fish),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Posix => "posix",
            Self::Bash => "bash",
            Self::Zsh => "zsh",
            Self::Fish => "fish",
        }
    }

    pub fn all_names() -> &'static str {
        "posix, bash, zsh, fish"
    }

    /// Detects the active shell dialect from the parent process name first,
    /// then `$SHELL`, defaulting to `ShellDialect::Posix`.
    pub fn detect() -> Self {
        if let Some(parent) = detect_parent_shell() {
            return parent;
        }
        if let Ok(val) = std::env::var("SHELL") {
            if let Some(dialect) = Path::new(&val)
                .file_name()
                .and_then(|s| s.to_str())
                .and_then(Self::parse)
            {
                return dialect;
            }
        }
        Self::Posix
    }

    fn lookup_order(self) -> &'static [Self] {
        match self {
            Self::Posix => &[Self::Posix, Self::Bash],
            Self::Bash => &[Self::Bash, Self::Posix],
            Self::Zsh => &[Self::Zsh, Self::Posix, Self::Bash],
            Self::Fish => &[Self::Fish, Self::Posix, Self::Bash],
        }
    }
}

fn detect_parent_shell() -> Option<ShellDialect> {
    #[cfg(target_os = "macos")]
    {
        extern "C" {
            fn proc_name(
                pid: libc::c_int,
                buffer: *mut libc::c_void,
                buffersize: u32,
            ) -> libc::c_int;
        }
        let ppid = unsafe { libc::getppid() };
        let mut buf = [0u8; 256];
        let len = unsafe { proc_name(ppid, buf.as_mut_ptr().cast(), buf.len() as u32) };
        if len > 0 {
            let slice = &buf[..(len as usize).min(buf.len())];
            let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
            let name = std::str::from_utf8(&slice[..end]).ok()?;
            return ShellDialect::parse(name);
        }
        None
    }
    #[cfg(target_os = "linux")]
    {
        let ppid = unsafe { libc::getppid() };
        let comm = std::fs::read_to_string(format!("/proc/{ppid}/comm")).ok()?;
        ShellDialect::parse(comm.trim())
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        None
    }
}

#[derive(Debug, Deserialize)]
struct RawBuiltinDb {
    operators: HashMap<String, String>,
    redirections: HashMap<String, String>,
    keywords: HashMap<String, String>,
    builtins: Vec<RawBuiltin>,
}

#[derive(Debug, Deserialize)]
struct RawBuiltin {
    name: String,
    shell: String,
    summary: String,
    #[serde(default)]
    options: Vec<RawOption>,
}

#[derive(Debug, Deserialize)]
struct RawOption {
    #[serde(default)]
    short: Vec<String>,
    #[serde(default)]
    long: Vec<String>,
    arg: Option<String>,
    cardinality: ArgCardinality,
    summary: String,
}

struct BuiltinStore {
    operators: HashMap<String, String>,
    redirections: HashMap<String, String>,
    keywords: HashMap<String, String>,
    builtins: HashMap<(ShellDialect, String), ParsedDoc>,
}

fn store() -> &'static BuiltinStore {
    static STORE: OnceLock<BuiltinStore> = OnceLock::new();
    STORE.get_or_init(|| {
        let raw: RawBuiltinDb =
            serde_json::from_str(RAW_BUILTINS).expect("invalid embedded shell_builtins.json");
        let mut builtins = HashMap::new();
        for b in raw.builtins {
            let dialect = ShellDialect::parse(&b.shell)
                .expect("invalid shell dialect in shell_builtins.json");
            let options = b
                .options
                .into_iter()
                .map(|o| OptionSpec {
                    short: o.short,
                    long: o.long,
                    arg_name: o.arg,
                    arg_cardinality: o.cardinality,
                    summary: o.summary.clone(),
                    description: o.summary,
                })
                .collect();
            let doc = ParsedDoc {
                name: b.name.clone(),
                section: None,
                aliases: vec![],
                summary: b.summary,
                synopsis: None,
                options,
                subcommands: vec![],
                provenance: SourceProvenance::ShellBuiltin {
                    shell: dialect.as_str().to_string(),
                    name: b.name.clone(),
                },
                extractor_version: EXTRACTOR_FINGERPRINT.to_string(),
            };
            let prev = builtins.insert((dialect, b.name), doc);
            assert!(
                prev.is_none(),
                "duplicate shell builtin entry for ({}, {})",
                dialect.as_str(),
                prev.unwrap().name
            );
        }
        BuiltinStore {
            operators: raw.operators,
            redirections: raw.redirections,
            keywords: raw.keywords,
            builtins,
        }
    })
}

pub fn lookup_operator(op: &str) -> Option<&'static str> {
    store().operators.get(op).map(String::as_str)
}

pub fn lookup_keyword(kw: &str) -> Option<&'static str> {
    store().keywords.get(kw).map(String::as_str)
}

/// Looks up a builtin using `ShellDialect::Posix` precedence.
pub fn lookup_builtin(name: &str) -> Option<&'static ParsedDoc> {
    lookup_builtin_for_shell(name, ShellDialect::Posix)
}

/// Looks up a builtin preferring `shell`, falling back to shared POSIX/Bash definitions.
pub fn lookup_builtin_for_shell(name: &str, shell: ShellDialect) -> Option<&'static ParsedDoc> {
    let map = &store().builtins;
    for &dialect in shell.lookup_order() {
        if let Some(doc) = map.get(&(dialect, name.to_string())) {
            return Some(doc);
        }
    }
    None
}

/// Checks whether `flag` is documented on builtin `name` in another shell dialect.
pub fn find_flag_in_other_shells(
    name: &str,
    flag: &str,
    current: ShellDialect,
    current_provenance: &SourceProvenance,
) -> Option<ShellDialect> {
    let map = &store().builtins;
    for dialect in [
        ShellDialect::Posix,
        ShellDialect::Bash,
        ShellDialect::Zsh,
        ShellDialect::Fish,
    ] {
        if dialect == current {
            continue;
        }
        if let Some(doc) = map.get(&(dialect, name.to_string())) {
            if doc.provenance != *current_provenance && doc.has_flag(flag) {
                return Some(dialect);
            }
        }
    }
    None
}

/// Returns an explanation string for a shell redirection token such as `2>/dev/null`, `2>&1`, or `>out.txt`.
pub fn explain_redirection(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(exact) = store().redirections.get(trimmed) {
        return exact.clone();
    }
    // Generic pattern matching for numbered or target-bearing redirections.
    let (fd_label, rest) = split_leading_fd(trimmed);
    if let Some(target) = rest.strip_prefix(">>") {
        let target = target.trim();
        return format!("append {fd_label} to {target}");
    }
    if let Some(target) = rest.strip_prefix("&>>") {
        let target = target.trim();
        return format!("append stdout and stderr to {target}");
    }
    if let Some(target) = rest.strip_prefix("&>") {
        let target = target.trim();
        return format!("redirect stdout and stderr to {target}");
    }
    if let Some(target) = rest.strip_prefix(">&") {
        let target = target.trim();
        let tgt_label = fd_name(target);
        return format!("redirect {fd_label} to {tgt_label}");
    }
    if let Some(target) = rest.strip_prefix(">|") {
        let target = target.trim();
        return format!("redirect {fd_label} to {target} (override noclobber)");
    }
    if let Some(target) = rest.strip_prefix("<<<") {
        let target = target.trim();
        return format!("pass here-string {target} as stdin");
    }
    if let Some(target) = rest.strip_prefix("<<-") {
        let target = target.trim();
        return format!("here-document delimited by {target} (strip leading tabs)");
    }
    if let Some(target) = rest.strip_prefix("<<") {
        let target = target.trim();
        return format!("here-document delimited by {target}");
    }
    if let Some(target) = rest.strip_prefix("<>") {
        let target = target.trim();
        return format!("open {target} for read/write on {fd_label}");
    }
    if let Some(target) = rest.strip_prefix("<&") {
        let target = target.trim();
        return format!("duplicate input fd {target} onto {fd_label}");
    }
    if let Some(target) = rest.strip_prefix('>') {
        let target = target.trim();
        return format!("redirect {fd_label} to {target}");
    }
    if let Some(target) = rest.strip_prefix('<') {
        let target = target.trim();
        let input_label = if fd_label == "stdout" {
            "stdin".to_string()
        } else {
            fd_label
        };
        return format!("redirect {input_label} from {target}");
    }
    format!("shell redirection ({trimmed})")
}

fn split_leading_fd(s: &str) -> (String, &str) {
    let digit_end = s.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digit_end > 0 {
        let fd = &s[..digit_end];
        (fd_name(fd), &s[digit_end..])
    } else if s.starts_with('<') {
        ("stdin".to_string(), s)
    } else {
        ("stdout".to_string(), s)
    }
}

fn fd_name(fd: &str) -> String {
    match fd {
        "0" => "stdin".to_string(),
        "1" => "stdout".to_string(),
        "2" => "stderr".to_string(),
        other => format!("fd {other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_operators_and_builtins() {
        assert!(lookup_operator("&&").unwrap().contains("succeeds"));
        assert!(lookup_operator("|").unwrap().contains("pipe"));
        let set_doc = lookup_builtin("set").unwrap();
        assert!(set_doc.has_flag("-e"));
        assert!(set_doc.has_flag("-u"));
        assert!(set_doc.has_flag("-o"));
        assert!(lookup_builtin("export").unwrap().summary.contains("export"));
    }

    #[test]
    fn parses_shell_dialects() {
        assert_eq!(ShellDialect::parse("fish"), Some(ShellDialect::Fish));
        assert_eq!(ShellDialect::parse("-fish"), Some(ShellDialect::Fish));
        assert_eq!(ShellDialect::parse("  ZSH "), Some(ShellDialect::Zsh));
        assert_eq!(ShellDialect::parse("bash"), Some(ShellDialect::Bash));
        assert_eq!(ShellDialect::parse("sh"), Some(ShellDialect::Posix));
        assert_eq!(ShellDialect::parse("dash"), Some(ShellDialect::Posix));
        assert_eq!(ShellDialect::parse("posix"), Some(ShellDialect::Posix));
        assert_eq!(ShellDialect::parse("pwsh"), None);
    }

    #[test]
    fn resolves_shell_specific_builtins_and_mismatch_hints() {
        let posix_type = lookup_builtin_for_shell("type", ShellDialect::Posix).unwrap();
        assert!(!posix_type.has_flag("-q"));
        assert_eq!(
            posix_type.provenance,
            SourceProvenance::ShellBuiltin {
                shell: "posix".into(),
                name: "type".into(),
            }
        );

        let bash_type = lookup_builtin_for_shell("type", ShellDialect::Bash).unwrap();
        assert!(bash_type.has_flag("-P"));
        assert!(bash_type.has_flag("-f"));
        assert!(!bash_type.has_flag("-q"));

        let zsh_type = lookup_builtin_for_shell("type", ShellDialect::Zsh).unwrap();
        assert!(zsh_type.has_flag("-w"));
        assert!(zsh_type.has_flag("-S"));
        assert!(!zsh_type.has_flag("-q"));

        let fish_type = lookup_builtin_for_shell("type", ShellDialect::Fish).unwrap();
        assert!(fish_type.has_flag("-q"));
        assert!(fish_type.has_flag("--query"));
        assert!(fish_type.has_flag("--quiet"));
        assert!(fish_type.has_flag("--color"));
        assert_eq!(
            fish_type.provenance,
            SourceProvenance::ShellBuiltin {
                shell: "fish".into(),
                name: "type".into(),
            }
        );

        let fish_set = lookup_builtin_for_shell("set", ShellDialect::Fish).unwrap();
        assert!(fish_set.has_flag("-g"));
        assert!(fish_set.has_flag("-x"));
        assert!(fish_set.has_flag("-q"));
        assert!(!fish_set.has_flag("-o"));

        let fish_cmd = lookup_builtin_for_shell("command", ShellDialect::Fish).unwrap();
        assert!(fish_cmd.has_flag("-q"));
        assert!(fish_cmd.has_flag("-s"));
        assert!(fish_cmd.has_flag("-v"));

        let fish_builtin = lookup_builtin_for_shell("builtin", ShellDialect::Fish).unwrap();
        assert!(fish_builtin.has_flag("-q"));
        assert!(fish_builtin.has_flag("-n"));

        let fish_read = lookup_builtin_for_shell("read", ShellDialect::Fish).unwrap();
        assert!(fish_read.has_flag("-P"));
        assert!(fish_read.has_flag("--prompt-str"));
        assert!(fish_read.has_flag("-L"));

        assert_eq!(
            find_flag_in_other_shells("type", "-q", ShellDialect::Posix, &posix_type.provenance),
            Some(ShellDialect::Fish)
        );
        assert_eq!(
            find_flag_in_other_shells("set", "-o", ShellDialect::Fish, &fish_set.provenance),
            Some(ShellDialect::Posix)
        );
        assert_eq!(
            find_flag_in_other_shells("type", "-w", ShellDialect::Posix, &posix_type.provenance),
            Some(ShellDialect::Zsh)
        );
        assert_eq!(
            find_flag_in_other_shells("type", "-q", ShellDialect::Fish, &fish_type.provenance),
            None
        );
    }

    #[test]
    fn explains_redirections() {
        assert_eq!(
            explain_redirection("2>/dev/null"),
            "redirect stderr to /dev/null (discard error output)"
        );
        assert_eq!(explain_redirection(">>out.log"), "append stdout to out.log");
        assert_eq!(
            explain_redirection("<input.txt"),
            "redirect stdin from input.txt"
        );
    }
}
