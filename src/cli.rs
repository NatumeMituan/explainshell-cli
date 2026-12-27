//! Command-line definitions (`clap`), optional `config.toml` loading (`AppConfig`),
//! and platform/XDG path discovery (`AppPaths`).
//!
//! Global options use `global = true` and `Cli::args` uses `trailing_var_arg = true`, so users
//! must place global flags before the command string. See `docs/developer/storage-and-corpus.md`.

use std::fs;
use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum, ValueHint};
use clap_complete::Shell;
use directories::ProjectDirs;
use serde::Deserialize;

use crate::builtins::ShellDialect;
use crate::extractor::help::HelpFallbackPolicy;
use crate::init::InitShell;
use crate::render::{ColorPolicy, OutputFormat};
use crate::resolver::SourceMode;

#[derive(Debug, Parser)]
#[command(
    name = "explain",
    version,
    about = "Fast, offline-first CLI for explaining shell commands with OS-accurate local docs and explicit source provenance"
)]
pub struct Cli {
    /// Output format
    #[arg(long, value_enum, global = true)]
    pub format: Option<FormatArg>,

    /// Color output policy (respects NO_COLOR in auto mode)
    #[arg(long, value_enum, default_value_t = ColorArg::Auto, global = true)]
    pub color: ColorArg,

    /// Target terminal column width override
    #[arg(long, global = true, value_hint = ValueHint::Other)]
    pub width: Option<usize>,

    /// Documentation source resolution mode
    #[arg(long, value_enum, default_value_t = SourceArg::Auto, global = true)]
    pub source: SourceArg,

    /// Pin or prioritize a specific installed corpus pack (e.g. ubuntu-24.04)
    #[arg(long, global = true, value_hint = ValueHint::Other)]
    pub corpus: Option<String>,

    /// Target OS manpage source (ubuntu, arch, freebsd, macos)
    #[arg(long, global = true, value_hint = ValueHint::Other)]
    pub os: Option<String>,

    /// Target shell dialect for builtin resolution (auto, posix, bash, zsh, fish)
    #[arg(long, value_enum)]
    pub shell: Option<ShellArg>,

    /// Disable all remote manpage fetches (use local docs, cache, and installed corpora only)
    #[arg(long, global = true)]
    pub offline: bool,

    /// Policy for safe --help subprocess probing when local manpage is missing
    #[arg(long, value_enum, global = true)]
    pub help_fallback: Option<HelpFallbackArg>,

    /// Show full option descriptions instead of concise single-line summaries
    #[arg(long, global = true)]
    pub full: bool,

    /// Bypass reading from the local JSON cache for this run
    #[arg(long, global = true)]
    pub no_cache: bool,

    #[command(subcommand)]
    pub command: Option<Commands>,

    /// Shell command string to explain, `-` to read from stdin, or `-- <cmd> <args...>`
    #[arg(trailing_var_arg = true, value_hint = ValueHint::Other)]
    pub args: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ShellArg {
    Auto,
    #[value(alias = "sh", alias = "dash")]
    Posix,
    Bash,
    Zsh,
    Fish,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum FormatArg {
    Auto,
    Diagram,
    Plain,
    Json,
}

impl From<FormatArg> for OutputFormat {
    fn from(v: FormatArg) -> Self {
        match v {
            FormatArg::Auto => Self::Auto,
            FormatArg::Diagram => Self::Diagram,
            FormatArg::Plain => Self::Plain,
            FormatArg::Json => Self::Json,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ColorArg {
    Auto,
    Always,
    Never,
}

impl From<ColorArg> for ColorPolicy {
    fn from(v: ColorArg) -> Self {
        match v {
            ColorArg::Auto => Self::Auto,
            ColorArg::Always => Self::Always,
            ColorArg::Never => Self::Never,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum SourceArg {
    Auto,
    Local,
    Corpus,
}

impl From<SourceArg> for SourceMode {
    fn from(v: SourceArg) -> Self {
        match v {
            SourceArg::Auto => Self::Auto,
            SourceArg::Local => Self::Local,
            SourceArg::Corpus => Self::Corpus,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum HelpFallbackArg {
    Auto,
    Always,
    Never,
}

impl From<HelpFallbackArg> for HelpFallbackPolicy {
    fn from(v: HelpFallbackArg) -> Self {
        match v {
            HelpFallbackArg::Auto => Self::Auto,
            HelpFallbackArg::Always => Self::Always,
            HelpFallbackArg::Never => Self::Never,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Manage offline SQLite manpage corpus packs
    Corpus {
        #[command(subcommand)]
        action: CorpusAction,
    },
    /// Manage the flat JSON local documentation cache
    Cache {
        #[command(subcommand)]
        action: CacheAction,
    },
    /// Generate shell completion scripts
    Completions {
        /// Target shell
        shell: Shell,
    },
    /// Print shell integration script for inline command-buffer explanation
    Init {
        /// Target shell (bash, zsh, fish)
        shell: InitShell,
        /// Keybinding to explain the current buffer [default: alt-e] (e.g. alt-e, ctrl-x e, or raw shell sequence)
        #[arg(long, conflicts_with = "no_bind", value_hint = ValueHint::Other)]
        key: Option<String>,
        /// Define the widget function without binding any key
        #[arg(long)]
        no_bind: bool,
    },
    /// Print the explain(1) manpage in roff format to stdout
    Manpage,
    /// Install or remove shell completions and the explain(1) man page
    Setup {
        /// Remove installed shell completions and the man page instead of installing
        #[arg(long)]
        uninstall: bool,
        /// Show planned changes without writing or removing any files
        #[arg(long)]
        dry_run: bool,
        /// Target specific shell(s) (repeatable; overrides auto-detection)
        #[arg(long = "shell", value_enum, conflicts_with = "all_shells")]
        shells: Vec<Shell>,
        /// Target all supported Unix shells (bash, zsh, fish, elvish)
        #[arg(long)]
        all_shells: bool,
        /// Skip installing or removing the explain(1) man page
        #[arg(long)]
        no_manpage: bool,
        /// Skip installing or removing shell completions
        #[arg(long)]
        no_completions: bool,
        /// Install/remove under a custom prefix (e.g. /usr/local) instead of user-local XDG/home paths
        #[arg(long, value_hint = ValueHint::DirPath)]
        prefix: Option<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
pub enum CorpusAction {
    /// Fetch manpages from an official upstream server and build a local SQLite pack
    Fetch {
        /// Target OS (ubuntu, arch, freebsd, macos)
        #[arg(value_hint = ValueHint::Other)]
        os: String,
        /// Fetch the full section index instead of the curated core command set (ubuntu only)
        #[arg(long)]
        all: bool,
        /// Comma-separated manpage sections to fetch (default: 1,8,6,5)
        #[arg(long, default_value = "1,8,6,5", value_hint = ValueHint::Other)]
        sections: String,
        /// Corpus pack identifier (defaults to the OS id, e.g. ubuntu)
        #[arg(long, value_hint = ValueHint::Other)]
        name: Option<String>,
        /// Output .db path (defaults to NAME.db in the XDG data corpora dir)
        #[arg(long, value_hint = ValueHint::FilePath)]
        out: Option<PathBuf>,
    },
    /// Build a SQLite corpus pack from a directory of manpages or tarball
    Build {
        /// Directory tree or .tar/.tar.gz/.tar.xz/.tar.zst archive
        #[arg(value_hint = ValueHint::AnyPath)]
        input: PathBuf,
        /// Corpus pack identifier (e.g. ubuntu-24.04)
        #[arg(long, value_hint = ValueHint::Other)]
        name: String,
        /// Human-readable OS label recorded in metadata
        #[arg(long, default_value = "Linux", value_hint = ValueHint::Other)]
        os: String,
        /// Output .db path (defaults to NAME.db in the XDG data corpora dir)
        #[arg(long, value_hint = ValueHint::FilePath)]
        out: Option<PathBuf>,
        /// Use `mandoc` when available during extraction (slower than pure-Rust roff)
        #[arg(long)]
        use_mandoc: bool,
    },
    /// Install a corpus pack (.db or .db.zst) from a local file or URL
    Install {
        /// Corpus pack name
        #[arg(value_hint = ValueHint::Other)]
        pack: String,
        /// Local path or HTTP(S) URL to .db / .db.zst
        #[arg(long, value_hint = ValueHint::AnyPath)]
        from: String,
    },
    /// List installed corpus packs
    List,
    /// Show metadata for an installed corpus pack
    Info {
        /// Corpus pack name
        #[arg(value_hint = ValueHint::Other)]
        pack: String,
    },
    /// Remove an installed corpus pack
    Remove {
        /// Corpus pack name
        #[arg(value_hint = ValueHint::Other)]
        pack: String,
    },
    /// Reparse an installed schema v2 corpus pack offline using the current extractor
    Rebuild {
        /// Corpus pack name (omit when using --all)
        #[arg(required_unless_present = "all", conflicts_with = "all", value_hint = ValueHint::Other)]
        pack: Option<String>,
        /// Rebuild all installed corpus packs
        #[arg(long)]
        all: bool,
        /// Use `mandoc` when available during extraction (slower than pure-Rust roff)
        #[arg(long)]
        use_mandoc: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum CacheAction {
    /// Show local JSON cache entry count and size
    Stats,
    /// Delete all cached local JSON documentation files
    Clear,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub corpus_order: Vec<String>,
    pub help_fallback: Option<String>,
    pub default_format: Option<String>,
    pub os_label: Option<String>,
    pub online_fallback: Option<bool>,
    pub shell: Option<String>,
}

impl AppConfig {
    pub fn load(config_path: &PathBuf) -> Self {
        fs::read_to_string(config_path)
            .ok()
            .and_then(|s| toml::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn effective_format(&self, cli_override: Option<FormatArg>) -> OutputFormat {
        if let Some(f) = cli_override {
            return f.into();
        }
        match self.default_format.as_deref() {
            Some("diagram") => OutputFormat::Diagram,
            Some("plain") => OutputFormat::Plain,
            Some("json") => OutputFormat::Json,
            _ => OutputFormat::Auto,
        }
    }

    pub fn effective_help_policy(
        &self,
        cli_override: Option<HelpFallbackArg>,
    ) -> HelpFallbackPolicy {
        if let Some(p) = cli_override {
            return p.into();
        }
        match self.help_fallback.as_deref() {
            Some("always") => HelpFallbackPolicy::Always,
            Some("never") => HelpFallbackPolicy::Never,
            _ => HelpFallbackPolicy::Auto,
        }
    }

    pub fn effective_shell(&self, cli_override: Option<ShellArg>) -> ShellDialect {
        if let Some(arg) = cli_override {
            return match arg {
                ShellArg::Auto => ShellDialect::detect(),
                ShellArg::Posix => ShellDialect::Posix,
                ShellArg::Bash => ShellDialect::Bash,
                ShellArg::Zsh => ShellDialect::Zsh,
                ShellArg::Fish => ShellDialect::Fish,
            };
        }
        if let Some(raw) = self.shell.as_deref() {
            let trimmed = raw.trim();
            if !trimmed.eq_ignore_ascii_case("auto") {
                if let Some(dialect) = ShellDialect::parse(trimmed) {
                    return dialect;
                }
            }
        }
        ShellDialect::detect()
    }
}

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub config_file: PathBuf,
    pub cache_local_dir: PathBuf,
    pub cache_remote_dir: PathBuf,
    pub corpora_dir: PathBuf,
}

impl AppPaths {
    /// Resolves XDG directories explicitly (honoring `XDG_*` env vars on all platforms
    /// including macOS), falling back to platform defaults via `directories`.
    pub fn discover() -> Self {
        let proj = ProjectDirs::from("", "", "explainshell-cli");

        let config_dir = std::env::var_os("XDG_CONFIG_HOME")
            .map(|p| PathBuf::from(p).join("explainshell-cli"))
            .or_else(|| proj.as_ref().map(|d| d.config_dir().to_path_buf()))
            .unwrap_or_else(|| PathBuf::from(".config/explainshell-cli"));

        let cache_dir = std::env::var_os("XDG_CACHE_HOME")
            .map(|p| PathBuf::from(p).join("explainshell-cli"))
            .or_else(|| proj.as_ref().map(|d| d.cache_dir().to_path_buf()))
            .unwrap_or_else(|| PathBuf::from(".cache/explainshell-cli"));

        let data_dir = std::env::var_os("XDG_DATA_HOME")
            .map(|p| PathBuf::from(p).join("explainshell-cli"))
            .or_else(|| proj.as_ref().map(|d| d.data_dir().to_path_buf()))
            .unwrap_or_else(|| PathBuf::from(".local/share/explainshell-cli"));

        Self {
            config_file: config_dir.join("config.toml"),
            cache_local_dir: cache_dir.join("local"),
            cache_remote_dir: cache_dir.join("remote"),
            corpora_dir: data_dir.join("corpora"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_has_no_conflicts() {
        Cli::command().debug_assert();
    }

    #[test]
    fn parses_top_level_and_setup_shell_flags_without_conflict() {
        let top = Cli::try_parse_from(["explain", "--shell", "fish", "type -q git"]).unwrap();
        assert_eq!(top.shell, Some(ShellArg::Fish));
        assert!(top.command.is_none());
        assert_eq!(top.args, vec!["type -q git"]);

        let setup = Cli::try_parse_from(["explain", "setup", "--shell", "fish"]).unwrap();
        assert_eq!(setup.shell, None);
        match setup.command {
            Some(Commands::Setup { shells, .. }) => assert_eq!(shells, vec![Shell::Fish]),
            other => panic!("expected Setup subcommand, got {other:?}"),
        }
    }

    #[test]
    fn effective_shell_respects_precedence() {
        let cfg = AppConfig {
            shell: Some("fish".to_string()),
            ..Default::default()
        };
        assert_eq!(cfg.effective_shell(None), ShellDialect::Fish);
        assert_eq!(
            cfg.effective_shell(Some(ShellArg::Posix)),
            ShellDialect::Posix
        );
        assert_eq!(
            cfg.effective_shell(Some(ShellArg::Auto)),
            ShellDialect::detect()
        );

        let invalid = AppConfig {
            shell: Some("not-a-shell".to_string()),
            ..Default::default()
        };
        assert_eq!(invalid.effective_shell(None), ShellDialect::detect());
    }
}
