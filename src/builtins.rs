//! Embedded POSIX/Bash operators, keywords, redirections, and builtins loaded from
//! `data/shell_builtins.json` via `include_str!` and indexed once with `OnceLock`.
//!
//! Key entry points: `lookup_operator`, `lookup_keyword`, `lookup_builtin`, and
//! `explain_redirection`. See `docs/developer/resolution-and-extraction.md`.

use std::collections::HashMap;
use std::sync::OnceLock;

use serde::Deserialize;

use crate::model::{
    ArgCardinality, OptionSpec, ParsedDoc, SourceProvenance, EXTRACTOR_FINGERPRINT,
};

const RAW_BUILTINS: &str = include_str!("../data/shell_builtins.json");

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
    builtins: HashMap<String, ParsedDoc>,
}

fn store() -> &'static BuiltinStore {
    static STORE: OnceLock<BuiltinStore> = OnceLock::new();
    STORE.get_or_init(|| {
        let raw: RawBuiltinDb =
            serde_json::from_str(RAW_BUILTINS).expect("invalid embedded shell_builtins.json");
        let mut builtins = HashMap::new();
        for b in raw.builtins {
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
                    shell: b.shell,
                    name: b.name.clone(),
                },
                extractor_version: EXTRACTOR_FINGERPRINT.to_string(),
            };
            builtins.insert(b.name, doc);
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

pub fn lookup_builtin(name: &str) -> Option<&'static ParsedDoc> {
    store().builtins.get(name)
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
