//! Core serializable data model shared across parsing, matching, extraction, storage, and rendering.
//!
//! Key types: `ByteSpan`, `SourceProvenance`, `OptionSpec`, `SubcommandSpec`, `ParsedDoc`,
//! `SpanKind`, `ExplainedSpan`, `Hint`, and `Explanation` (`schema_version: 1`).
//! Also holds `EXTRACTOR_VERSION`, `OUTPUT_SCHEMA_VERSION`, and `CORPUS_SCHEMA_VERSION`.
//! See `docs/developer/architecture.md` and `docs/user/json-output.md`.

use serde::{Deserialize, Serialize};

/// Current version of the extractor output schema.
/// Bump when extraction logic changes meaningfully to invalidate cached JSON docs.
pub const EXTRACTOR_VERSION: u16 = 1;

/// Current JSON output schema version.
pub const OUTPUT_SCHEMA_VERSION: u8 = 1;

/// Current SQLite corpus pack schema version.
pub const CORPUS_SCHEMA_VERSION: &str = "1";

/// Half-open byte range `[start, end)` into the original input command string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ByteSpan {
    pub start: usize,
    pub end: usize,
}

impl ByteSpan {
    pub fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    pub fn offset(self, delta: usize) -> Self {
        Self {
            start: self.start + delta,
            end: self.end + delta,
        }
    }

    pub fn slice(self, input: &str) -> &str {
        let start = self.start.min(input.len());
        let end = self.end.min(input.len()).max(start);
        &input[start..end]
    }
}

/// Explicit attribution attached to every resolved explanation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SourceProvenance {
    ShellGrammar {
        topic: String,
    },
    ShellBuiltin {
        shell: String,
        name: String,
    },
    LocalMan {
        page: String,
        section: u8,
        path: String,
        os_label: String,
    },
    LocalHelp {
        command_path: Vec<String>,
        binary_path: String,
        os_label: String,
    },
    Corpus {
        pack: String,
        page: String,
        section: u8,
        os_label: String,
    },
    RemoteMan {
        os: String,
        page: String,
        section: u8,
        url: String,
    },
    Unmatched,
}

impl SourceProvenance {
    /// Formats a concise provenance badge for terminal rendering (without surrounding brackets).
    pub fn display_badge(&self) -> String {
        match self {
            Self::ShellGrammar { topic } => {
                if topic == "grammar" {
                    "shell: grammar".to_string()
                } else {
                    format!("shell: {topic}")
                }
            }
            Self::ShellBuiltin { shell, name } => format!("shell builtin: {name} ({shell})"),
            Self::LocalMan {
                page,
                section,
                os_label,
                ..
            } => {
                let short_os = short_os_label(os_label);
                format!("local man: {page}({section}) · {short_os}")
            }
            Self::LocalHelp { command_path, .. } => {
                format!("local --help: {}", command_path.join(" "))
            }
            Self::Corpus {
                pack,
                page,
                section,
                ..
            } => format!("corpus: {pack} · {page}({section})"),
            Self::RemoteMan {
                os, page, section, ..
            } => format!("remote man: {os} · {page}({section})"),
            Self::Unmatched => "unmatched".to_string(),
        }
    }

    pub fn is_unmatched(&self) -> bool {
        matches!(self, Self::Unmatched)
    }

    pub fn is_local_doc(&self) -> bool {
        matches!(self, Self::LocalMan { .. } | Self::LocalHelp { .. })
    }
}

fn short_os_label(os_label: &str) -> &str {
    // Keep provenance badges compact while preserving full os_label in JSON.
    if os_label.starts_with("macOS") {
        "macOS"
    } else {
        os_label
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArgCardinality {
    None,
    Required,
    Optional,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OptionSpec {
    pub short: Vec<String>,
    pub long: Vec<String>,
    pub arg_name: Option<String>,
    pub arg_cardinality: ArgCardinality,
    pub summary: String,
    pub description: String,
}

impl OptionSpec {
    pub fn matches_short(&self, flag: &str) -> bool {
        self.short.iter().any(|s| s == flag)
    }

    pub fn matches_long(&self, flag: &str) -> bool {
        self.long.iter().any(|l| l == flag)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubcommandSpec {
    pub name: String,
    pub summary: String,
    pub doc_ref: Option<String>,
}

/// Normalized documentation record shared across local cache, manpage, --help, and corpus.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedDoc {
    pub name: String,
    pub section: Option<u8>,
    pub aliases: Vec<String>,
    pub summary: String,
    pub synopsis: Option<String>,
    pub options: Vec<OptionSpec>,
    pub subcommands: Vec<SubcommandSpec>,
    pub provenance: SourceProvenance,
    pub extractor_version: u16,
}

impl ParsedDoc {
    pub fn find_short_option(&self, flag: &str) -> Option<&OptionSpec> {
        self.options.iter().find(|o| o.matches_short(flag))
    }

    pub fn find_long_option(&self, flag: &str) -> Option<&OptionSpec> {
        self.options.iter().find(|o| o.matches_long(flag))
    }

    pub fn find_subcommand(&self, name: &str) -> Option<&SubcommandSpec> {
        self.subcommands.iter().find(|s| s.name == name)
    }

    pub fn has_flag(&self, flag: &str) -> bool {
        if flag.starts_with("--") {
            self.find_long_option(flag).is_some()
        } else {
            self.find_short_option(flag).is_some()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpanKind {
    Command,
    Subcommand,
    ShortFlag,
    LongFlag,
    FlagArgument,
    Positional,
    EnvAssignment,
    Redirection,
    Operator,
    Substitution,
    WrapperKeyword,
    Unmatched,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExplainedSpan {
    pub span: ByteSpan,
    pub text: String,
    pub kind: SpanKind,
    pub summary: String,
    pub description: Option<String>,
    pub source: SourceProvenance,
    pub group_id: Option<usize>,
    pub depth: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hint {
    pub code: String,
    pub message: String,
    pub suggested_command: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Explanation {
    pub schema_version: u8,
    pub input: String,
    pub spans: Vec<ExplainedSpan>,
    pub hints: Vec<Hint>,
}

impl Explanation {
    pub fn new(input: String, spans: Vec<ExplainedSpan>, hints: Vec<Hint>) -> Self {
        Self {
            schema_version: OUTPUT_SCHEMA_VERSION,
            input,
            spans,
            hints,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provenance_badge_formatting() {
        assert_eq!(
            SourceProvenance::ShellGrammar {
                topic: "&&".to_string()
            }
            .display_badge(),
            "shell: &&"
        );
        assert_eq!(
            SourceProvenance::ShellGrammar {
                topic: "grammar".to_string()
            }
            .display_badge(),
            "shell: grammar"
        );
        assert_eq!(
            SourceProvenance::LocalMan {
                page: "tar".to_string(),
                section: 1,
                path: "/usr/share/man/man1/tar.1".to_string(),
                os_label: "macOS 15".to_string(),
            }
            .display_badge(),
            "local man: tar(1) · macOS"
        );
        assert_eq!(
            SourceProvenance::LocalHelp {
                command_path: vec!["docker".into(), "compose".into(), "up".into()],
                binary_path: "/usr/local/bin/docker".into(),
                os_label: "macOS 15".into(),
            }
            .display_badge(),
            "local --help: docker compose up"
        );
        assert_eq!(
            SourceProvenance::Corpus {
                pack: "ubuntu-24.04".into(),
                page: "systemctl".into(),
                section: 1,
                os_label: "Ubuntu 24.04".into(),
            }
            .display_badge(),
            "corpus: ubuntu-24.04 · systemctl(1)"
        );
        assert_eq!(
            SourceProvenance::RemoteMan {
                os: "ubuntu".into(),
                page: "systemctl".into(),
                section: 1,
                url: "https://manpages.ubuntu.com/manpages.gz/noble/man1/systemctl.1.gz".into(),
            }
            .display_badge(),
            "remote man: ubuntu · systemctl(1)"
        );
        assert_eq!(SourceProvenance::Unmatched.display_badge(), "unmatched");
    }

    #[test]
    fn byte_span_slicing() {
        let s = "echo 日本語";
        let span = ByteSpan::new(5, s.len());
        assert_eq!(span.slice(s), "日本語");
    }
}
