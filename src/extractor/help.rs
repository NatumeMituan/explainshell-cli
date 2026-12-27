//! Sandboxed `--help` subprocess probing and state-machine option/subcommand parser.
//!
//! Enforces trusted `$PATH` checks (in `auto` mode), a 20-command denylist, cleared env vars,
//! a 500 ms process-group timeout, and a 512 KiB per-stream capture cap.
//! See `docs/developer/resolution-and-extraction.md`.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

use regex::Regex;

use crate::extractor::{make_summary, normalize_whitespace, parse_option_header};
use crate::model::{
    OptionSpec, ParsedDoc, SourceProvenance, SubcommandSpec, EXTRACTOR_FINGERPRINT,
};

/// Hard execution timeout for `--help` probes (see `docs/developer/resolution-and-extraction.md`).
pub const HELP_TIMEOUT: Duration = Duration::from_millis(500);

/// Hard output capture cap for `--help` probes (512 KiB).
pub const HELP_MAX_BYTES: usize = 512 * 1024;

/// Legacy or side-effecting command names that must never be invoked automatically.
const UNSAFE_DENYLIST: &[&str] = &[
    "yes", "reboot", "shutdown", "halt", "poweroff", "killall", "kill", "pkill", "rm", "dd",
    "mkfs", "fdisk", "parted", "passwd", "su", "login", "init", "telinit", "wall", "write",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelpFallbackPolicy {
    Auto,
    Always,
    Never,
}

/// Resolves a binary on `$PATH` and verifies it passes `--help` security checks.
pub fn resolve_safe_binary(cmd_name: &str, policy: HelpFallbackPolicy) -> Option<PathBuf> {
    if policy == HelpFallbackPolicy::Never {
        return None;
    }
    if UNSAFE_DENYLIST.contains(&cmd_name) {
        return None;
    }

    // Reject relative or explicit paths in `auto` mode.
    if cmd_name.contains('/') {
        if policy == HelpFallbackPolicy::Auto {
            return None;
        }
        let p = PathBuf::from(cmd_name);
        return if p.is_file() { Some(p) } else { None };
    }

    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        if policy == HelpFallbackPolicy::Auto && !is_trusted_path_dir(&dir) {
            continue;
        }
        let candidate = dir.join(cmd_name);
        if candidate.is_file() && is_executable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn is_trusted_path_dir(dir: &Path) -> bool {
    if !dir.is_absolute() {
        return false;
    }
    let s = dir.to_string_lossy();
    // Reject obvious temp dirs in auto mode.
    if s.starts_with("/tmp") || s.starts_with("/var/tmp") || s.starts_with("/private/tmp") {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(dir) {
            // Reject world-writable directories without sticky bit.
            let mode = meta.permissions().mode();
            if (mode & 0o002) != 0 && (mode & 0o1000) == 0 {
                return false;
            }
        } else {
            return false;
        }
    }
    true
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .map(|m| m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// Runs `<binary> [subcommands...] --help` under strict isolation and resource limits.
pub fn probe_help(binary: &Path, subcommands: &[String], timeout: Duration) -> Option<String> {
    let mut cmd = Command::new(binary);
    for sub in subcommands {
        cmd.arg(sub);
    }
    cmd.arg("--help");
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_clear()
        .env("LC_ALL", "C")
        .env("LANG", "C")
        .env("COLUMNS", "120")
        .env("NO_COLOR", "1")
        .env("PAGER", "cat");

    if let Some(path) = std::env::var_os("PATH") {
        cmd.env("PATH", path);
    }
    if let Some(home) = std::env::var_os("HOME") {
        cmd.env("HOME", home);
    }

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Put child in its own process group so timeout kills any descendants too.
        cmd.process_group(0);
    }

    let mut child = cmd.spawn().ok()?;
    let pid = child.id();

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let out_handle = thread::spawn(move || read_capped(stdout, HELP_MAX_BYTES));
    let err_handle = thread::spawn(move || read_capped(stderr, HELP_MAX_BYTES));

    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_status)) => break,
            Ok(None) => {
                if start.elapsed() >= timeout {
                    kill_process_group(pid, &mut child);
                    let _ = out_handle.join();
                    let _ = err_handle.join();
                    return None;
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                kill_process_group(pid, &mut child);
                let _ = out_handle.join();
                let _ = err_handle.join();
                return None;
            }
        }
    }

    let out_bytes = out_handle.join().unwrap_or_default();
    let err_bytes = err_handle.join().unwrap_or_default();

    let combined = if out_bytes.len() >= err_bytes.len() && !out_bytes.is_empty() {
        out_bytes
    } else if !err_bytes.is_empty() {
        err_bytes
    } else {
        return None;
    };

    let text = String::from_utf8_lossy(&combined).into_owned();
    if text.trim().is_empty() {
        return None;
    }
    Some(text)
}

fn read_capped<R: Read>(reader: Option<R>, cap: usize) -> Vec<u8> {
    let Some(mut r) = reader else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut limited = r.by_ref().take(cap as u64);
    let _ = limited.read_to_end(&mut out);
    out
}

fn kill_process_group(pid: u32, child: &mut std::process::Child) {
    #[cfg(unix)]
    unsafe {
        libc::killpg(pid as libc::pid_t, libc::SIGKILL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Parses GNU, clap, cobra, click, and argparse `--help` output into a `ParsedDoc`.
pub fn parse_help_text(
    text: &str,
    command_path: &[String],
    binary_path: &str,
    os_label: &str,
) -> ParsedDoc {
    let mut summary = String::new();
    let mut synopsis: Option<String> = None;
    let mut options: Vec<OptionSpec> = Vec::new();
    let mut subcommands: Vec<SubcommandSpec> = Vec::new();

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Mode {
        Preamble,
        Usage,
        Options,
        Commands,
    }

    let mut mode = Mode::Preamble;
    let empty_arity = HashMap::new();
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();

        if let Some(rest) = lower.strip_prefix("usage:") {
            mode = Mode::Usage;
            let orig_rest = trimmed[6..].trim();
            if !orig_rest.is_empty() {
                synopsis = Some(orig_rest.to_string());
            } else if !rest.is_empty() {
                synopsis = Some(rest.to_string());
            }
            i += 1;
            continue;
        }

        if is_options_heading(&lower) {
            mode = Mode::Options;
            i += 1;
            continue;
        }

        if is_commands_heading(&lower) {
            mode = Mode::Commands;
            i += 1;
            continue;
        }

        if trimmed.is_empty() {
            i += 1;
            continue;
        }

        match mode {
            Mode::Preamble => {
                if summary.is_empty()
                    && !trimmed.starts_with('-')
                    && !trimmed.starts_with('[')
                    && trimmed.len() >= 4
                {
                    summary = make_summary(trimmed);
                }
                i += 1;
            }
            Mode::Usage => {
                if let Some(ref mut syn) = synopsis {
                    if line.starts_with(' ') || line.starts_with('\t') {
                        syn.push(' ');
                        syn.push_str(trimmed);
                    } else {
                        mode = Mode::Preamble;
                        if summary.is_empty() {
                            summary = make_summary(trimmed);
                        }
                    }
                } else {
                    synopsis = Some(trimmed.to_string());
                }
                i += 1;
            }
            Mode::Options => {
                if trimmed.starts_with('-') {
                    if let Some((header, inline_desc)) = split_help_columns(trimmed) {
                        if let Some(mut spec) = parse_option_header(header, &empty_arity) {
                            let desc_col = compute_desc_indent(line, header);
                            let mut desc_parts = vec![inline_desc.to_string()];
                            let mut j = i + 1;
                            while j < lines.len() {
                                let nl = lines[j];
                                let nt = nl.trim();
                                if nt.is_empty()
                                    || nt.starts_with('-')
                                    || is_options_heading(&nt.to_ascii_lowercase())
                                    || is_commands_heading(&nt.to_ascii_lowercase())
                                {
                                    break;
                                }
                                let nindent = nl.chars().take_while(|c| *c == ' ').count();
                                if nindent >= desc_col.saturating_sub(2) && nindent > 4 {
                                    desc_parts.push(nt.to_string());
                                    j += 1;
                                } else {
                                    break;
                                }
                            }
                            let full = normalize_whitespace(&desc_parts.join(" "));
                            spec.summary = make_summary(&full);
                            spec.description = full;
                            if !spec.summary.is_empty()
                                && !options
                                    .iter()
                                    .any(|o| !spec.long.is_empty() && o.long == spec.long)
                            {
                                options.push(spec);
                            }
                            i = j;
                            continue;
                        }
                    } else if let Some(mut spec) = parse_option_header(trimmed, &empty_arity) {
                        // Next line carries the indented description (clap multi-line style)
                        if i + 1 < lines.len() && lines[i + 1].starts_with("      ") {
                            let full = normalize_whitespace(lines[i + 1]);
                            spec.summary = make_summary(&full);
                            spec.description = full;
                            options.push(spec);
                            i += 2;
                            continue;
                        }
                    }
                }
                i += 1;
            }
            Mode::Commands => {
                if !trimmed.starts_with('-') {
                    if let Some((cmd_tok, desc)) = split_cmd_columns(trimmed) {
                        let clean_name = cmd_tok
                            .trim_end_matches('*')
                            .split(',')
                            .next()
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        if !clean_name.is_empty()
                            && clean_name
                                .chars()
                                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                            && !subcommands.iter().any(|s| s.name == clean_name)
                        {
                            subcommands.push(SubcommandSpec {
                                name: clean_name,
                                summary: make_summary(desc),
                                doc_ref: None,
                            });
                        }
                    }
                }
                i += 1;
            }
        }
    }

    ParsedDoc {
        name: command_path.join(" "),
        section: None,
        aliases: vec![],
        summary,
        synopsis,
        options,
        subcommands,
        provenance: SourceProvenance::LocalHelp {
            command_path: command_path.to_vec(),
            binary_path: binary_path.to_string(),
            os_label: os_label.to_string(),
        },
        extractor_version: EXTRACTOR_FINGERPRINT.to_string(),
    }
}

fn is_options_heading(lower: &str) -> bool {
    let t = lower.trim_end_matches(':');
    matches!(
        t,
        "options"
            | "flags"
            | "global flags"
            | "optional arguments"
            | "common options"
            | "options inherited from parent commands"
    ) || t.ends_with(" options")
        || t.ends_with(" flags")
}

fn is_commands_heading(lower: &str) -> bool {
    let t = lower.trim_end_matches(':');
    matches!(
        t,
        "commands"
            | "subcommands"
            | "available commands"
            | "management commands"
            | "common commands"
    ) || t.ends_with(" commands")
}

fn split_help_columns(trimmed: &str) -> Option<(&str, &str)> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^(.+?)(?:\s{2,}|\t+)(.+)$").expect("valid help regex"));
    let cap = re.captures(trimmed)?;
    let lhs = cap.get(1)?.as_str().trim();
    let rhs = cap.get(2)?.as_str().trim();
    if lhs.len() > 54 || rhs.is_empty() {
        return None;
    }
    Some((lhs, rhs))
}

fn split_cmd_columns(trimmed: &str) -> Option<(&str, &str)> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"^([a-zA-Z0-9_*, -]+?)(?:\s{2,}|\t+)(.+)$").expect("valid cmd help regex")
    });
    let cap = re.captures(trimmed)?;
    let lhs = cap.get(1)?.as_str().trim();
    let rhs = cap.get(2)?.as_str().trim();
    if lhs.len() > 36 || rhs.is_empty() {
        return None;
    }
    Some((lhs, rhs))
}

fn compute_desc_indent(full_line: &str, header: &str) -> usize {
    if let Some(pos) = full_line.find(header) {
        let after = &full_line[pos + header.len()..];
        let spaces = after.chars().take_while(|c| *c == ' ').count();
        pos + header.len() + spaces
    } else {
        16
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cobra_style_help() {
        let sample = r#"
Usage:  docker compose up [OPTIONS] [SERVICE...]

Create and start containers

Options:
      --build                Build images before starting containers
  -d, --detach               Detached mode: Run containers in the background
      --force-recreate       Recreate containers even if their configuration
                             and image haven't changed
"#;
        let doc = parse_help_text(
            sample,
            &["docker".into(), "compose".into(), "up".into()],
            "/usr/local/bin/docker",
            "macOS 15",
        );
        assert_eq!(doc.summary, "Create and start containers");
        assert!(doc.find_long_option("--build").is_some());
        let d = doc.find_short_option("-d").unwrap();
        assert!(d.matches_long("--detach"));
        assert!(d.summary.contains("Detached mode"));
        let fr = doc.find_long_option("--force-recreate").unwrap();
        assert!(fr.description.contains("haven't changed"));
    }

    #[test]
    fn parses_clap_style_subcommands() {
        let sample = r#"
A fast CLI tool

Usage: mycli [OPTIONS] <COMMAND>

Commands:
  build   Compile the project
  test    Run all tests

Options:
  -v, --verbose  Enable verbose logging
  -h, --help     Print help
"#;
        let doc = parse_help_text(sample, &["mycli".into()], "/usr/bin/mycli", "Linux");
        assert_eq!(doc.subcommands.len(), 2);
        assert_eq!(doc.subcommands[0].name, "build");
        assert!(doc.find_short_option("-v").is_some());
    }

    #[test]
    fn security_guardrails_block_unsafe_targets() {
        assert!(resolve_safe_binary("yes", HelpFallbackPolicy::Auto).is_none());
        assert!(resolve_safe_binary("rm", HelpFallbackPolicy::Auto).is_none());
        assert!(resolve_safe_binary("./script.sh", HelpFallbackPolicy::Auto).is_none());
        assert!(resolve_safe_binary("ls", HelpFallbackPolicy::Never).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn timeout_kills_hanging_process() {
        let tmp = tempfile::tempdir().unwrap();
        let script = tmp.path().join("hang");
        std::fs::write(&script, "#!/bin/sh\nsleep 10\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let start = Instant::now();
        let res = probe_help(&script, &[], Duration::from_millis(120));
        assert!(res.is_none());
        assert!(start.elapsed() < Duration::from_secs(2));
    }
}
