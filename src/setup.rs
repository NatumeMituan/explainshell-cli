//! Install or remove shell completions and the embedded `explain(1)` man page.
//!
//! Used directly by `explain setup` (for `cargo install` users) and invoked by `install.sh`
//! as the single source of truth for user-local or `--prefix` asset installation.
//! Never edits shell RC files (`~/.zshrc`, `~/.bashrc`, etc.); prints read-only setup hints
//! when a target directory is not yet on `PATH`/Zsh `fpath`/`manpath`.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};
use clap::CommandFactory;
use clap_complete::{generate, Shell};

use crate::cli::Cli;

/// Embedded `explain(1)` man page source, stamped with `CARGO_PKG_VERSION` and date by `build.rs`
/// (shared with `explain manpage`).
pub const MANPAGE: &str = include_str!(concat!(env!("OUT_DIR"), "/explain.1"));

/// Options controlling `explain setup`.
#[derive(Debug, Clone, Default)]
pub struct SetupOptions {
    pub uninstall: bool,
    pub dry_run: bool,
    pub shells: Vec<Shell>,
    pub all_shells: bool,
    pub no_manpage: bool,
    pub no_completions: bool,
    pub prefix: Option<PathBuf>,
}

/// Environment snapshot injected into setup planning so tests stay completely isolated
/// from the host machine's `$HOME`, RC files, `$PATH`, and `manpath`.
#[derive(Debug, Clone)]
pub struct SetupEnv {
    pub home: PathBuf,
    pub xdg_data_home: Option<PathBuf>,
    pub xdg_config_home: Option<PathBuf>,
    pub shell: Option<String>,
    pub path: Option<String>,
    pub manpath: Option<String>,
    /// Optional pre-resolved man root directories (from `manpath` command or test fixture).
    pub manpath_dirs: Vec<PathBuf>,
}

impl SetupEnv {
    /// Captures the live process environment, querying `manpath` once if available.
    pub fn from_process() -> Result<Self> {
        let home = env::var_os("HOME")
            .map(PathBuf::from)
            .context("HOME environment variable is not set")?;
        let xdg_data_home = env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let xdg_config_home = env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let shell = env::var("SHELL").ok();
        let path = env::var("PATH").ok();
        let manpath = env::var("MANPATH").ok();
        let manpath_dirs = query_system_manpath();

        Ok(Self {
            home,
            xdg_data_home,
            xdg_config_home,
            shell,
            path,
            manpath,
            manpath_dirs,
        })
    }

    fn data_dir(&self) -> PathBuf {
        self.xdg_data_home
            .clone()
            .unwrap_or_else(|| self.home.join(".local").join("share"))
    }

    fn config_dir(&self) -> PathBuf {
        self.xdg_config_home
            .clone()
            .unwrap_or_else(|| self.home.join(".config"))
    }
}

/// A single file action planned by [`run_setup`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlannedActionKind {
    Manpage,
    Completion(Shell),
}

/// One planned install or remove operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedAction {
    pub kind: PlannedActionKind,
    pub label: String,
    pub path: PathBuf,
}

/// Outcome report returned by [`run_setup`].
#[derive(Debug, Clone, Default)]
pub struct SetupReport {
    pub lines: Vec<String>,
    pub notes: Vec<String>,
    pub actions: Vec<PlannedAction>,
}

impl SetupReport {
    /// Formats the report for stdout.
    pub fn format_output(&self) -> String {
        let mut out = String::new();
        for line in &self.lines {
            out.push_str(line);
            out.push('\n');
        }
        if !self.notes.is_empty() {
            if !out.is_empty() {
                out.push('\n');
            }
            for (i, note) in self.notes.iter().enumerate() {
                if i > 0 {
                    out.push('\n');
                }
                out.push_str(note);
                if !note.ends_with('\n') {
                    out.push('\n');
                }
            }
        }
        out
    }
}

/// Executes `explain setup` against the given environment snapshot.
pub fn run_setup(opts: &SetupOptions, env: &SetupEnv) -> Result<SetupReport> {
    let mut report = SetupReport::default();
    let mut actions = Vec::new();
    let mut installed_man_root: Option<PathBuf> = None;
    let mut installed_user_zsh_dir: Option<PathBuf> = None;
    let mut installed_ps1_path: Option<PathBuf> = None;
    let mut widget_shells: Vec<Shell> = Vec::new();

    if !opts.no_manpage {
        let path = manpage_path(opts.prefix.as_deref(), env);
        actions.push(PlannedAction {
            kind: PlannedActionKind::Manpage,
            label: "man page".to_string(),
            path,
        });
    }

    if !opts.no_completions {
        let shells = select_shells(opts, env);
        if shells.is_empty() && !opts.uninstall {
            report.notes.push(
                "Note: No supported shells detected; pass --shell <shell> or --all-shells to install completions explicitly."
                    .to_string(),
            );
        }
        for shell in shells {
            if !opts.uninstall
                && opts.prefix.is_none()
                && matches!(shell, Shell::Zsh | Shell::Bash | Shell::Fish)
            {
                widget_shells.push(shell);
            }
            let path = completion_path(shell, opts.prefix.as_deref(), env);
            actions.push(PlannedAction {
                kind: PlannedActionKind::Completion(shell),
                label: format!("{} completions", shell_name(shell)),
                path,
            });
        }
    }

    for action in &actions {
        if opts.uninstall {
            if action.path.exists() || action.path.is_symlink() {
                if opts.dry_run {
                    report.lines.push(format!(
                        "[dry-run] Would remove {} -> {}",
                        action.label,
                        action.path.display()
                    ));
                } else {
                    fs::remove_file(&action.path).with_context(|| {
                        format!(
                            "failed to remove {} at {}",
                            action.label,
                            action.path.display()
                        )
                    })?;
                    report.lines.push(format!(
                        "Removed {} -> {}",
                        action.label,
                        action.path.display()
                    ));
                }
            } else if opts.dry_run {
                report.lines.push(format!(
                    "[dry-run] Not found (skip): {}",
                    action.path.display()
                ));
            } else {
                report
                    .lines
                    .push(format!("Not found (skipped): {}", action.path.display()));
            }
        } else {
            if opts.dry_run {
                report.lines.push(format!(
                    "[dry-run] Would install {} -> {}",
                    action.label,
                    action.path.display()
                ));
            } else {
                let bytes = match action.kind {
                    PlannedActionKind::Manpage => MANPAGE.as_bytes().to_vec(),
                    PlannedActionKind::Completion(shell) => generate_completions(shell),
                };
                if let Some(parent) = action.path.parent() {
                    fs::create_dir_all(parent).with_context(|| {
                        format!("failed to create directory {}", parent.display())
                    })?;
                }
                fs::write(&action.path, bytes).with_context(|| {
                    format!(
                        "failed to write {} to {}",
                        action.label,
                        action.path.display()
                    )
                })?;
                report.lines.push(format!(
                    "Installed {} -> {}",
                    action.label,
                    action.path.display()
                ));
            }

            match action.kind {
                PlannedActionKind::Manpage => {
                    if let Some(root) = action.path.parent().and_then(Path::parent) {
                        installed_man_root = Some(root.to_path_buf());
                    }
                }
                PlannedActionKind::Completion(Shell::Zsh) if opts.prefix.is_none() => {
                    if let Some(dir) = action.path.parent() {
                        installed_user_zsh_dir = Some(dir.to_path_buf());
                    }
                }
                PlannedActionKind::Completion(Shell::PowerShell) => {
                    installed_ps1_path = Some(action.path.clone());
                }
                _ => {}
            }
        }
    }

    if !opts.uninstall {
        if let Some(man_root) = installed_man_root {
            if !man_root_on_search_path(&man_root, env) {
                report.notes.push(format!(
                    "Note: {} is not on your current man search path.\nTo enable `man explain`, add this to your shell profile:\n  export MANPATH=\"{}:${{MANPATH:-}}\"",
                    man_root.display(),
                    man_root.display()
                ));
            }
        }

        if let Some(zsh_dir) = installed_user_zsh_dir {
            if !zshrc_mentions_zfunc(&env.home, &zsh_dir) {
                report.notes.push(
                    "Note: To activate Zsh completions, add this before `compinit` in ~/.zshrc:\n  fpath=(~/.zfunc $fpath)\n  autoload -Uz compinit && compinit"
                        .to_string(),
                );
            }
        }

        if let Some(ps1_path) = installed_ps1_path {
            report.notes.push(format!(
                "Note: To activate PowerShell completions, dot-source this file in your $PROFILE:\n  . \"{}\"",
                ps1_path.display()
            ));
        }

        let mut widget_snippets: Vec<&'static str> = Vec::new();
        for shell in widget_shells {
            match shell {
                Shell::Zsh if !rc_mentions_explain_init(&[env.home.join(".zshrc")]) => {
                    widget_snippets.push("  # Zsh (~/.zshrc)\n  eval \"$(explain init zsh)\"");
                }
                Shell::Bash
                    if !rc_mentions_explain_init(&[
                        env.home.join(".bashrc"),
                        env.home.join(".bash_profile"),
                    ]) =>
                {
                    widget_snippets
                        .push("  # Bash 4.0+ (~/.bashrc)\n  eval \"$(explain init bash)\"");
                }
                Shell::Fish
                    if !rc_mentions_explain_init(&[env
                        .config_dir()
                        .join("fish")
                        .join("config.fish")]) =>
                {
                    widget_snippets.push(
                        "  # Fish (~/.config/fish/config.fish)\n  explain init fish | source",
                    );
                }
                _ => {}
            }
        }
        if !widget_snippets.is_empty() {
            report.notes.push(format!(
                "Note: To enable the optional inline command-buffer widget (Alt-E), add to your shell config:\n{}",
                widget_snippets.join("\n")
            ));
        }
    }

    report.actions = actions;
    Ok(report)
}

/// Resolves the target path for `explain(1)`.
pub fn manpage_path(prefix: Option<&Path>, env: &SetupEnv) -> PathBuf {
    match prefix {
        Some(p) => p.join("share").join("man").join("man1").join("explain.1"),
        None => env.data_dir().join("man").join("man1").join("explain.1"),
    }
}

/// Resolves the target completion file path for `shell`.
pub fn completion_path(shell: Shell, prefix: Option<&Path>, env: &SetupEnv) -> PathBuf {
    match prefix {
        Some(p) => {
            let share = p.join("share");
            match shell {
                Shell::Bash => share
                    .join("bash-completion")
                    .join("completions")
                    .join("explain"),
                Shell::Zsh => share.join("zsh").join("site-functions").join("_explain"),
                Shell::Fish => share
                    .join("fish")
                    .join("vendor_completions.d")
                    .join("explain.fish"),
                Shell::Elvish => share.join("elvish").join("lib").join("explain.elv"),
                Shell::PowerShell => share
                    .join("powershell")
                    .join("completions")
                    .join("explain.ps1"),
                _ => share
                    .join("completions")
                    .join(format!("explain.{}", shell_name(shell))),
            }
        }
        None => match shell {
            Shell::Bash => env
                .data_dir()
                .join("bash-completion")
                .join("completions")
                .join("explain"),
            Shell::Zsh => env.home.join(".zfunc").join("_explain"),
            Shell::Fish => env
                .config_dir()
                .join("fish")
                .join("completions")
                .join("explain.fish"),
            Shell::Elvish => env
                .config_dir()
                .join("elvish")
                .join("lib")
                .join("explain.elv"),
            Shell::PowerShell => env
                .config_dir()
                .join("powershell")
                .join("completions")
                .join("explain.ps1"),
            _ => env
                .data_dir()
                .join("completions")
                .join(format!("explain.{}", shell_name(shell))),
        },
    }
}

/// Selects the shells to act on, honoring explicit flags or auto-detection.
pub fn select_shells(opts: &SetupOptions, env: &SetupEnv) -> Vec<Shell> {
    if !opts.shells.is_empty() {
        let mut deduped = Vec::new();
        for &shell in &opts.shells {
            if !deduped.contains(&shell) {
                deduped.push(shell);
            }
        }
        return deduped;
    }

    if opts.all_shells {
        return vec![Shell::Bash, Shell::Zsh, Shell::Fish, Shell::Elvish];
    }

    let shell_env_match = env.shell.as_deref().and_then(parse_shell_basename);

    let mut detected = Vec::new();
    let candidates = [
        (Shell::Bash, "bash"),
        (Shell::Zsh, "zsh"),
        (Shell::Fish, "fish"),
        (Shell::Elvish, "elvish"),
    ];

    for (shell, bin_name) in candidates {
        let is_current = shell_env_match == Some(shell);
        let on_path = bin_exists_on_path(bin_name, env.path.as_deref());
        let has_config = shell_config_exists(shell, env);
        if is_current || on_path || has_config {
            detected.push(shell);
        }
    }

    if shell_env_match == Some(Shell::PowerShell) {
        detected.push(Shell::PowerShell);
    }

    detected
}

/// Generates a shell completion script for `explain` (shared by `explain completions`
/// and `explain setup`).
///
/// For Fish, appends `complete -c explain -f` (since `clap_complete` omits `-f` when the
/// root command has a positional `args` field, which otherwise leaks current-directory
/// files into `explain <Tab>`) and adds explicit completions for path/enum positionals.
pub fn generate_completions(shell: Shell) -> Vec<u8> {
    let mut cmd = Cli::command();
    let mut buf = Vec::new();
    generate(shell, &mut cmd, "explain", &mut buf);
    if shell == Shell::Fish {
        buf.extend_from_slice(
            br#"
# Disable default file completion for `explain` (clap_complete omits `-f` when a
# command has positional args) and restore path/value completions where expected.
complete -c explain -f
complete -c explain -n "__fish_explain_using_subcommand corpus; and __fish_seen_subcommand_from build" -F
complete -c explain -n "__fish_explain_using_subcommand completions" -f -a "bash elvish fish powershell zsh"
complete -c explain -n "__fish_explain_using_subcommand init" -f -a "bash zsh fish"
complete -c explain -n "__fish_explain_using_subcommand corpus; and __fish_seen_subcommand_from fetch" -f -a "ubuntu arch freebsd macos"
"#,
        );
    }
    buf
}

fn shell_name(shell: Shell) -> &'static str {
    match shell {
        Shell::Bash => "bash",
        Shell::Zsh => "zsh",
        Shell::Fish => "fish",
        Shell::Elvish => "elvish",
        Shell::PowerShell => "powershell",
        _ => "shell",
    }
}

fn parse_shell_basename(shell_path: &str) -> Option<Shell> {
    let base = Path::new(shell_path).file_name()?.to_str()?;
    match base.to_ascii_lowercase().as_str() {
        "bash" => Some(Shell::Bash),
        "zsh" => Some(Shell::Zsh),
        "fish" => Some(Shell::Fish),
        "elvish" => Some(Shell::Elvish),
        "pwsh" | "powershell" => Some(Shell::PowerShell),
        _ => None,
    }
}

fn bin_exists_on_path(bin_name: &str, path_var: Option<&str>) -> bool {
    let Some(path_var) = path_var else {
        return false;
    };
    for dir in env::split_paths(path_var) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(bin_name);
        if is_executable_file(&candidate) {
            return true;
        }
    }
    false
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn shell_config_exists(shell: Shell, env: &SetupEnv) -> bool {
    match shell {
        Shell::Bash => {
            env.home.join(".bashrc").exists()
                || env.home.join(".bash_profile").exists()
                || env.data_dir().join("bash-completion").exists()
        }
        Shell::Zsh => env.home.join(".zshrc").exists() || env.home.join(".zfunc").exists(),
        Shell::Fish => env.config_dir().join("fish").exists(),
        Shell::Elvish => env.config_dir().join("elvish").exists(),
        _ => false,
    }
}

fn query_system_manpath() -> Vec<PathBuf> {
    let Ok(output) = Command::new("manpath").output() else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    stdout
        .trim()
        .split(':')
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .collect()
}

fn man_root_on_search_path(man_root: &Path, env: &SetupEnv) -> bool {
    let target = normalize_path(man_root);

    if let Some(manpath) = env.manpath.as_deref() {
        for entry in manpath.split(':').filter(|s| !s.is_empty()) {
            if normalize_path(Path::new(entry)) == target {
                return true;
            }
        }
    }

    for entry in &env.manpath_dirs {
        if normalize_path(entry) == target {
            return true;
        }
    }

    false
}

fn normalize_path(path: &Path) -> PathBuf {
    if let Ok(canon) = fs::canonicalize(path) {
        return canon;
    }
    let s = path.to_string_lossy();
    let trimmed = s.trim_end_matches('/');
    if trimmed.is_empty() {
        PathBuf::from("/")
    } else {
        PathBuf::from(trimmed)
    }
}

fn zshrc_mentions_zfunc(home: &Path, zsh_dir: &Path) -> bool {
    let zshrc = home.join(".zshrc");
    let Ok(contents) = fs::read_to_string(&zshrc) else {
        return false;
    };
    let dir_str = zsh_dir.to_string_lossy();
    contents.lines().any(|line| {
        let trimmed = line.trim_start();
        if trimmed.starts_with('#') {
            return false;
        }
        trimmed.contains(".zfunc") || trimmed.contains(dir_str.as_ref())
    })
}

fn rc_mentions_explain_init(paths: &[PathBuf]) -> bool {
    paths.iter().any(|path| {
        let Ok(contents) = fs::read_to_string(path) else {
            return false;
        };
        contents.lines().any(|line| {
            let trimmed = line.trim_start();
            !trimmed.starts_with('#') && trimmed.contains("explain init")
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_env(root: &Path) -> SetupEnv {
        let home = root.join("home");
        fs::create_dir_all(&home).unwrap();
        SetupEnv {
            xdg_data_home: Some(home.join(".local").join("share")),
            xdg_config_home: Some(home.join(".config")),
            home,
            shell: None,
            path: Some(String::new()),
            manpath: None,
            manpath_dirs: Vec::new(),
        }
    }

    fn make_fake_bin(dir: &Path, name: &str) {
        fs::create_dir_all(dir).unwrap();
        let bin = dir.join(name);
        fs::write(&bin, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&bin).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&bin, perms).unwrap();
        }
    }

    #[test]
    fn auto_detects_shells_from_env_path_and_config_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let mut env = test_env(tmp.path());
        let fake_bin = tmp.path().join("bin");
        make_fake_bin(&fake_bin, "bash");
        env.path = Some(fake_bin.to_string_lossy().into_owned());
        env.shell = Some("/bin/zsh".to_string());
        fs::create_dir_all(env.config_dir().join("fish")).unwrap();

        let shells = select_shells(&SetupOptions::default(), &env);
        assert_eq!(shells, vec![Shell::Bash, Shell::Zsh, Shell::Fish]);
    }

    #[test]
    fn auto_detects_no_shells_when_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let env = test_env(tmp.path());
        assert!(select_shells(&SetupOptions::default(), &env).is_empty());

        let report = run_setup(&SetupOptions::default(), &env).unwrap();
        assert!(report
            .notes
            .iter()
            .any(|n| n.contains("No supported shells detected")));
        assert!(manpage_path(None, &env).is_file());
    }

    #[test]
    fn deduplicates_explicit_shells_and_maps_prefix_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let env = test_env(tmp.path());
        let prefix = tmp.path().join("usr_local");

        let opts = SetupOptions {
            shells: vec![Shell::Zsh, Shell::Bash, Shell::Zsh],
            prefix: Some(prefix.clone()),
            ..Default::default()
        };
        assert_eq!(select_shells(&opts, &env), vec![Shell::Zsh, Shell::Bash]);
        assert_eq!(
            manpage_path(Some(&prefix), &env),
            prefix.join("share/man/man1/explain.1")
        );
        assert_eq!(
            completion_path(Shell::Zsh, Some(&prefix), &env),
            prefix.join("share/zsh/site-functions/_explain")
        );
        assert_eq!(
            completion_path(Shell::Fish, Some(&prefix), &env),
            prefix.join("share/fish/vendor_completions.d/explain.fish")
        );
    }

    #[test]
    fn dry_run_creates_nothing_and_uninstall_preserves_parent_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let env = test_env(tmp.path());

        let dry_opts = SetupOptions {
            dry_run: true,
            shells: vec![Shell::Bash, Shell::Zsh],
            ..Default::default()
        };
        let dry_report = run_setup(&dry_opts, &env).unwrap();
        assert!(dry_report.lines.iter().all(|l| l.starts_with("[dry-run]")));
        assert!(!manpage_path(None, &env).exists());
        assert!(!completion_path(Shell::Bash, None, &env).exists());
        assert!(!completion_path(Shell::Zsh, None, &env).exists());

        let install_opts = SetupOptions {
            shells: vec![Shell::Bash, Shell::Zsh],
            ..Default::default()
        };
        run_setup(&install_opts, &env).unwrap();
        // Idempotent overwrite succeeds cleanly.
        run_setup(&install_opts, &env).unwrap();

        let man_file = manpage_path(None, &env);
        let bash_file = completion_path(Shell::Bash, None, &env);
        let zsh_file = completion_path(Shell::Zsh, None, &env);
        assert!(man_file.is_file());
        assert!(bash_file.is_file());
        assert!(zsh_file.is_file());

        let uninstall_opts = SetupOptions {
            uninstall: true,
            shells: vec![Shell::Bash, Shell::Zsh],
            ..Default::default()
        };
        run_setup(&uninstall_opts, &env).unwrap();
        assert!(!man_file.exists());
        assert!(!bash_file.exists());
        assert!(!zsh_file.exists());
        assert!(man_file.parent().unwrap().is_dir());
        assert!(bash_file.parent().unwrap().is_dir());
        assert!(zsh_file.parent().unwrap().is_dir());
    }

    #[test]
    fn hints_respect_manpath_and_zshrc_without_modifying_rc_files() {
        let tmp = tempfile::tempdir().unwrap();
        let mut env = test_env(tmp.path());
        let zshrc = env.home.join(".zshrc");
        fs::write(&zshrc, "# empty rc\n").unwrap();

        let opts = SetupOptions {
            shells: vec![Shell::Zsh],
            ..Default::default()
        };

        let report = run_setup(&opts, &env).unwrap();
        assert!(report.notes.iter().any(|n| n.contains("MANPATH")));
        assert!(report.notes.iter().any(|n| n.contains("fpath=(~/.zfunc")));
        assert!(report.notes.iter().any(|n| n.contains("explain init zsh")));
        assert_eq!(fs::read_to_string(&zshrc).unwrap(), "# empty rc\n");

        // Suppress hints when MANPATH and .zshrc already cover the paths.
        env.manpath = Some(env.data_dir().join("man").to_string_lossy().into_owned());
        fs::write(
            &zshrc,
            "fpath=(~/.zfunc $fpath)\nautoload -Uz compinit && compinit\neval \"$(explain init zsh)\"\n",
        )
        .unwrap();
        let report2 = run_setup(&opts, &env).unwrap();
        assert!(
            report2.notes.is_empty(),
            "unexpected notes: {:?}",
            report2.notes
        );

        // Prefix install never emits user-local ~/.zfunc or widget hints.
        let prefix = tmp.path().join("custom");
        env.manpath = None;
        let prefix_opts = SetupOptions {
            shells: vec![Shell::Zsh],
            prefix: Some(prefix),
            ..Default::default()
        };
        let report3 = run_setup(&prefix_opts, &env).unwrap();
        assert!(!report3.notes.iter().any(|n| n.contains("~/.zfunc")));
        assert!(!report3.notes.iter().any(|n| n.contains("explain init")));
    }

    #[test]
    fn widget_hints_for_bash_and_fish_ignore_comments_and_suppress_when_configured() {
        let tmp = tempfile::tempdir().unwrap();
        let env = test_env(tmp.path());
        let bashrc = env.home.join(".bashrc");
        let bash_profile = env.home.join(".bash_profile");
        let fish_cfg_dir = env.config_dir().join("fish");
        fs::create_dir_all(&fish_cfg_dir).unwrap();
        let fish_cfg = fish_cfg_dir.join("config.fish");

        // Commented-out lines should still trigger hints.
        fs::write(&bashrc, "# eval \"$(explain init bash)\"\n").unwrap();
        fs::write(&fish_cfg, "# explain init fish | source\n").unwrap();

        let opts = SetupOptions {
            shells: vec![Shell::Bash, Shell::Fish],
            no_manpage: true,
            ..Default::default()
        };

        let report = run_setup(&opts, &env).unwrap();
        assert!(report.notes.iter().any(|n| n.contains("explain init bash")));
        assert!(report.notes.iter().any(|n| n.contains("explain init fish")));
        assert_eq!(
            fs::read_to_string(&bashrc).unwrap(),
            "# eval \"$(explain init bash)\"\n"
        );
        assert_eq!(
            fs::read_to_string(&fish_cfg).unwrap(),
            "# explain init fish | source\n"
        );

        // Configuring .bash_profile and config.fish suppresses both hints.
        fs::write(&bash_profile, "eval \"$(explain init bash)\"\n").unwrap();
        fs::write(&fish_cfg, "explain init fish | source\n").unwrap();
        let report2 = run_setup(&opts, &env).unwrap();
        assert!(
            report2.notes.is_empty(),
            "unexpected notes: {:?}",
            report2.notes
        );
    }

    #[test]
    fn powershell_hint_emitted_when_explicitly_requested() {
        let tmp = tempfile::tempdir().unwrap();
        let env = test_env(tmp.path());
        let opts = SetupOptions {
            shells: vec![Shell::PowerShell],
            no_manpage: true,
            ..Default::default()
        };
        let report = run_setup(&opts, &env).unwrap();
        assert!(completion_path(Shell::PowerShell, None, &env).is_file());
        assert!(report.notes.iter().any(|n| n.contains("$PROFILE")));
    }

    #[test]
    fn manpage_header_matches_cargo_pkg_version() {
        let first_line = MANPAGE.lines().next().unwrap_or("");
        let expected = format!("\"explainshell-cli {}\"", env!("CARGO_PKG_VERSION"));
        assert!(
            first_line.contains(&expected),
            "expected manpage .TH header to contain {expected}, got: {first_line}"
        );
        assert!(
            !first_line.contains("@VERSION@"),
            "unexpected unstamped @VERSION@ in manpage .TH header: {first_line}"
        );
        assert!(
            !first_line.contains("@DATE@"),
            "unexpected unstamped @DATE@ in manpage .TH header: {first_line}"
        );
    }

    #[test]
    fn fish_completions_disable_default_files_and_complete_shells() {
        let fish = String::from_utf8(generate_completions(Shell::Fish)).unwrap();
        assert!(fish.contains("complete -c explain -f\n"));
        assert!(fish.contains("__fish_seen_subcommand_from build\" -F"));
        assert!(fish.contains(
            "__fish_explain_using_subcommand completions\" -f -a \"bash elvish fish powershell zsh\""
        ));
        assert!(fish.contains("__fish_explain_using_subcommand init\" -f -a \"bash zsh fish\""));

        let zsh = String::from_utf8(generate_completions(Shell::Zsh)).unwrap();
        assert!(
            !zsh.lines()
                .any(|l| l.contains("::args") && l.contains(":_default")),
            "unexpected :_default file fallback on ::args in zsh completions:\n{zsh}"
        );
    }
}
