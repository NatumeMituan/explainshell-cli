use std::env;
use std::fs;
use std::path::{Path, PathBuf};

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

    stamp_manpage_version();
}

fn stamp_manpage_version() {
    let manpage_path = Path::new("man/explain.1");
    println!("cargo:rerun-if-changed={}", manpage_path.display());

    let raw = fs::read_to_string(manpage_path)
        .unwrap_or_else(|e| panic!("failed to read {} in build.rs: {e}", manpage_path.display()));
    let pkg_version = env::var("CARGO_PKG_VERSION")
        .unwrap_or_else(|e| panic!("CARGO_PKG_VERSION not set in build.rs: {e}"));
    let out_dir =
        env::var("OUT_DIR").unwrap_or_else(|e| panic!("OUT_DIR not set in build.rs: {e}"));

    let (first_line, rest) = raw.split_once('\n').unwrap_or((raw.as_str(), ""));
    let marker = "\"explainshell-cli ";
    let start = first_line.find(marker).unwrap_or_else(|| {
        panic!("man/explain.1 line 1 is missing expected .TH marker {marker:?}: {first_line}")
    });
    let after_marker = &first_line[start + marker.len()..];
    let end_rel = after_marker.find('"').unwrap_or_else(|| {
        panic!("man/explain.1 line 1 has unterminated version quote: {first_line}")
    });
    let stamped_first = format!(
        "{}\"explainshell-cli {}\"{}",
        &first_line[..start],
        pkg_version,
        &after_marker[end_rel + 1..]
    );

    let stamped = if raw.contains('\n') {
        format!("{stamped_first}\n{rest}")
    } else {
        stamped_first
    };

    let out_path = Path::new(&out_dir).join("explain.1");
    fs::write(&out_path, stamped)
        .unwrap_or_else(|e| panic!("failed to write {}: {e}", out_path.display()));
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
