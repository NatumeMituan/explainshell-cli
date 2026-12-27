use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let extractor_dir = Path::new("src/extractor");
    println!("cargo:rerun-if-changed={}", extractor_dir.display());

    let mut files = Vec::new();
    collect_rs_files(extractor_dir, &mut files);
    files.sort_by_key(|a| normalize_rel_path(a));

    let mut hasher = Sha256::new();
    for path in &files {
        let rel = normalize_rel_path(path);
        println!("cargo:rerun-if-changed={rel}");
        hasher.update(rel.as_bytes());
        hasher.update([0u8]);
        let contents = fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("failed to read {rel} in build.rs: {e}"));
        let normalized = contents.replace("\r\n", "\n");
        hasher.update(normalized.as_bytes());
        hasher.update([0u8]);
    }

    let digest = hasher.finalize();
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    println!("cargo:rustc-env=EXTRACTOR_FINGERPRINT={}", &hex[..16]);

    stamp_manpage();
}

fn stamp_manpage() {
    let manpage_path = Path::new("man/explain.1.in");
    println!("cargo:rerun-if-changed={}", manpage_path.display());

    let raw = fs::read_to_string(manpage_path)
        .unwrap_or_else(|e| panic!("failed to read {} in build.rs: {e}", manpage_path.display()));
    let pkg_version = env::var("CARGO_PKG_VERSION")
        .unwrap_or_else(|e| panic!("CARGO_PKG_VERSION not set in build.rs: {e}"));
    let out_dir =
        env::var("OUT_DIR").unwrap_or_else(|e| panic!("OUT_DIR not set in build.rs: {e}"));

    let (first_line, rest) = raw.split_once('\n').unwrap_or((raw.as_str(), ""));
    let version_placeholder = "@VERSION@";
    if !first_line.contains(version_placeholder) {
        panic!(
            "man/explain.1.in line 1 is missing expected placeholder {version_placeholder:?}: {first_line}"
        );
    }
    let date_placeholder = "@DATE@";
    if !first_line.contains(date_placeholder) {
        panic!(
            "man/explain.1.in line 1 is missing expected placeholder {date_placeholder:?}: {first_line}"
        );
    }
    let manpage_date = resolve_manpage_date();
    let stamped_first = first_line
        .replace(version_placeholder, &pkg_version)
        .replace(date_placeholder, &manpage_date);

    let stamped = if raw.contains('\n') {
        format!("{stamped_first}\n{rest}")
    } else {
        stamped_first
    };

    let out_path = Path::new(&out_dir).join("explain.1");
    fs::write(&out_path, stamped)
        .unwrap_or_else(|e| panic!("failed to write {}: {e}", out_path.display()));
}

fn resolve_manpage_date() -> String {
    println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");
    if let Ok(val) = env::var("SOURCE_DATE_EPOCH") {
        if let Ok(secs) = val.trim().parse::<i64>() {
            return format_unix_secs_date(secs);
        }
    }

    emit_git_head_rerun_hints();
    if let Ok(output) = Command::new("git")
        .args(["log", "-1", "--format=%ct", "HEAD"])
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "")
        .output()
    {
        if output.status.success() {
            if let Ok(stdout) = std::str::from_utf8(&output.stdout) {
                if let Ok(secs) = stdout.trim().parse::<i64>() {
                    return format_unix_secs_date(secs);
                }
            }
        }
    }

    if let Some(date) = changelog_latest_date(Path::new("CHANGELOG.md")) {
        return date;
    }

    String::new()
}

fn emit_git_head_rerun_hints() {
    let dot_git = Path::new(".git");
    let git_dir = if dot_git.is_dir() {
        dot_git.to_path_buf()
    } else if dot_git.is_file() {
        let Ok(contents) = fs::read_to_string(dot_git) else {
            return;
        };
        let Some(path) = contents.trim().strip_prefix("gitdir:") else {
            return;
        };
        PathBuf::from(path.trim())
    } else {
        return;
    };

    let head_path = git_dir.join("HEAD");
    if !head_path.exists() {
        return;
    }
    println!("cargo:rerun-if-changed={}", head_path.display());

    if let Ok(head) = fs::read_to_string(&head_path) {
        if let Some(ref_rel) = head.trim().strip_prefix("ref:") {
            let ref_path = git_dir.join(ref_rel.trim());
            if ref_path.exists() {
                println!("cargo:rerun-if-changed={}", ref_path.display());
            }
        }
    }

    let packed_refs = git_dir.join("packed-refs");
    if packed_refs.exists() {
        println!("cargo:rerun-if-changed={}", packed_refs.display());
    }
}

fn changelog_latest_date(path: &Path) -> Option<String> {
    if !path.exists() {
        return None;
    }
    println!("cargo:rerun-if-changed={}", path.display());
    let contents = fs::read_to_string(path).ok()?;
    for line in contents.lines() {
        if line.starts_with("## [") {
            if let Some((_, date_part)) = line.split_once(" - ") {
                let candidate = date_part.trim();
                if is_iso_date(candidate) {
                    return Some(candidate.to_string());
                }
            }
        }
    }
    None
}

fn is_iso_date(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[8..10].iter().all(u8::is_ascii_digit)
}

fn format_unix_secs_date(secs: i64) -> String {
    // UTC civil date conversion (Howard Hinnant's algorithm).
    let days = secs.div_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries =
        fs::read_dir(dir).unwrap_or_else(|e| panic!("failed to read {}: {e}", dir.display()));
    for entry in entries {
        let entry = entry.unwrap_or_else(|e| panic!("failed to read dir entry: {e}"));
        let path = entry.path();
        if path.is_dir() {
            println!("cargo:rerun-if-changed={}", normalize_rel_path(&path));
            collect_rs_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

fn normalize_rel_path(path: &Path) -> String {
    path.components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}
