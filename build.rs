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
