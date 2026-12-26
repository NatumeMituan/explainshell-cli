use std::fs;
use std::path::Path;

use assert_cmd::cargo::cargo_bin_cmd;
use predicates::prelude::*;
use serde_json::Value;

fn setup_xdg(tmp: &Path) -> (String, String, String) {
    let cfg = tmp.join("config");
    let cache = tmp.join("cache");
    let data = tmp.join("data");
    fs::create_dir_all(&cfg).unwrap();
    fs::create_dir_all(&cache).unwrap();
    fs::create_dir_all(&data).unwrap();
    (
        cfg.to_string_lossy().into_owned(),
        cache.to_string_lossy().into_owned(),
        data.to_string_lossy().into_owned(),
    )
}

#[test]
fn corpus_lifecycle_and_fallback_and_os_mismatch_hint() {
    let tmp = tempfile::tempdir().unwrap();
    let (cfg, cache, data) = setup_xdg(tmp.path());

    // 1. Build a fixture corpus pack into isolated XDG_DATA_HOME.
    cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .args([
            "corpus",
            "build",
            "tests/fixtures",
            "--name",
            "ubuntu-24.04",
            "--os",
            "Ubuntu 24.04",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("Built corpus 'ubuntu-24.04'"));

    // 2. List & info
    cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .args(["corpus", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("ubuntu-24.04"));

    cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .args(["corpus", "info", "ubuntu-24.04"])
        .assert()
        .success()
        .stdout(predicate::str::contains("schema_version:    1"))
        .stdout(predicate::str::contains("Ubuntu 24.04"));

    // 3. Fallback to corpus for systemctl (missing locally on macOS; forced via --source corpus for Linux CI).
    let assert = cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .args([
            "--source",
            "corpus",
            "--format",
            "json",
            "systemctl --force restart nginx && journalctl -u nginx -f",
        ])
        .assert()
        .success();

    let json: Value = serde_json::from_slice(&assert.get_output().stdout).unwrap();
    assert_eq!(json["schema_version"], 1);
    let spans = json["spans"].as_array().unwrap();
    assert!(spans.iter().any(|s| {
        s["source"]["kind"] == "corpus"
            && s["source"]["pack"] == "ubuntu-24.04"
            && s["text"] == "systemctl"
    }));
    assert!(spans
        .iter()
        .any(|s| s["text"] == "&&" && s["source"]["kind"] == "shell_grammar"));
    assert!(spans
        .iter()
        .any(|s| s["text"] == "journalctl" && s["source"]["kind"] == "corpus"));

    // 4. Test OS-mismatch hint: create a local fake `MANPATH` with a minimal `sed(1)` lacking `--in-place`.
    let local_man = tmp.path().join("local_man").join("man1");
    fs::create_dir_all(&local_man).unwrap();
    fs::write(
        local_man.join("sed.1"),
        ".TH SED 1\n.SH NAME\nsed \\- minimal stream editor\n.SH OPTIONS\n.TP\n\\fB\\-n\\fR\nsuppress default output\n",
    )
    .unwrap();

    let mismatch = cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .env("MANPATH", tmp.path().join("local_man"))
        .args([
            "--help-fallback",
            "never",
            "--format",
            "json",
            "sed --in-place 's/foo/bar/' f.txt",
        ])
        .assert()
        .success();

    let mm_json: Value = serde_json::from_slice(&mismatch.get_output().stdout).unwrap();
    let hints = mm_json["hints"].as_array().unwrap();
    assert!(
        hints.iter().any(|h| h["code"] == "os_mismatch"
            && h["message"].as_str().unwrap_or("").contains("ubuntu-24.04")
            && h["suggested_command"]
                .as_str()
                .unwrap_or("")
                .starts_with("explain --corpus ubuntu-24.04")),
        "expected os_mismatch hint, got: {mm_json}"
    );

    // 5. Remove pack
    cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .args(["corpus", "remove", "ubuntu-24.04"])
        .assert()
        .success();

    cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .args(["corpus", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("No corpus packs installed"));
}

#[test]
fn cache_write_and_clear_and_stdin_and_passthrough() {
    let tmp = tempfile::tempdir().unwrap();
    let (cfg, cache, data) = setup_xdg(tmp.path());
    let local_man = tmp.path().join("man").join("man1");
    fs::create_dir_all(&local_man).unwrap();
    fs::write(
        local_man.join("mytool.1"),
        ".TH MYTOOL 1\n.SH NAME\nmytool \\- test utility\n.SH OPTIONS\n.TP\n\\fB\\-v\\fR\nverbose mode\n",
    )
    .unwrap();

    // Stdin invocation
    let out = cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .env("MANPATH", tmp.path().join("man"))
        .args(["--help-fallback", "never", "--format", "plain", "-"])
        .write_stdin("mytool -v file.txt\n")
        .assert()
        .success();
    let stdout = String::from_utf8_lossy(&out.get_output().stdout);
    assert!(stdout.contains("verbose mode"));
    assert!(stdout.contains("local man: mytool(1)"));

    // Cache stats should report 1 entry
    cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .args(["cache", "stats"])
        .assert()
        .success()
        .stdout(predicate::str::contains("1 entries"));

    // Passthrough `--` invocation
    cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .env("MANPATH", tmp.path().join("man"))
        .args([
            "--help-fallback",
            "never",
            "--format",
            "plain",
            "--",
            "mytool",
            "-v",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("verbose mode"));

    // Clear cache
    cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .args(["cache", "clear"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Cleared 1 local"));
}

#[test]
fn syntax_error_exits_with_code_2_and_caret() {
    let tmp = tempfile::tempdir().unwrap();
    let (cfg, cache, data) = setup_xdg(tmp.path());

    cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .arg("echo 'unterminated")
        .assert()
        .code(2)
        .stderr(predicate::str::contains("syntax error:"))
        .stderr(predicate::str::contains("^"));
}

#[test]
fn corpus_install_from_zst_with_sha256_verification() {
    let tmp = tempfile::tempdir().unwrap();
    let (cfg, cache, data) = setup_xdg(tmp.path());

    let db_path = tmp.path().join("sample.db");
    cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .args([
            "corpus",
            "build",
            "tests/fixtures",
            "--name",
            "sample",
            "--os",
            "TestOS",
            "--out",
            db_path.to_str().unwrap(),
        ])
        .assert()
        .success();

    let raw_db = fs::read(&db_path).unwrap();
    let compressed = zstd::encode_all(raw_db.as_slice(), 3).unwrap();
    let zst_path = tmp.path().join("sample.db.zst");
    fs::write(&zst_path, &compressed).unwrap();

    // Write matching SHA-256 sidecar file
    let digest = explainshell_cli::storage::sha256_hex(&compressed);
    fs::write(
        tmp.path().join("sample.db.zst.sha256"),
        format!("{digest}  sample.db.zst\n"),
    )
    .unwrap();

    cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .args([
            "corpus",
            "install",
            "sample-installed",
            "--from",
            zst_path.to_str().unwrap(),
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "Installed corpus 'sample-installed'",
        ));
}

#[test]
fn completions_generates_zsh_output() {
    cargo_bin_cmd!("explain")
        .args(["completions", "zsh"])
        .assert()
        .success()
        .stdout(predicate::str::contains("#compdef explain"));
}

#[test]
fn offline_unmatched_command_emits_try_target_os_hint() {
    let tmp = tempfile::tempdir().unwrap();
    let (cfg, cache, data) = setup_xdg(tmp.path());

    let assert = cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .args([
            "--offline",
            "--help-fallback",
            "never",
            "--format",
            "json",
            "definitely_not_a_real_cmd_xyz --flag",
        ])
        .assert()
        .success();

    let json: Value = serde_json::from_slice(&assert.get_output().stdout).unwrap();
    let hints = json["hints"].as_array().unwrap();
    assert!(
        hints.iter().any(|h| h["code"] == "try_target_os"
            && h["suggested_command"]
                .as_str()
                .unwrap_or("")
                .starts_with("explain --os ")),
        "expected try_target_os hint, got: {json}"
    );
}

#[test]
fn explicit_other_os_skips_local_and_uses_matching_corpus_pack() {
    let tmp = tempfile::tempdir().unwrap();
    let (cfg, cache, data) = setup_xdg(tmp.path());

    // Local MANPATH has minimal `sed` lacking `--in-place`.
    let local_man = tmp.path().join("local_man").join("man1");
    fs::create_dir_all(&local_man).unwrap();
    fs::write(
        local_man.join("sed.1"),
        ".TH SED 1\n.SH NAME\nsed \\- local minimal sed\n.SH OPTIONS\n.TP\n\\fB\\-n\\fR\nsuppress\n",
    )
    .unwrap();

    // Install an `ubuntu` corpus pack containing GNU `sed` with `--in-place`.
    cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .args([
            "corpus",
            "build",
            "tests/fixtures",
            "--name",
            "ubuntu",
            "--os",
            "Ubuntu 24.04",
        ])
        .assert()
        .success();

    // Pick an explicit target OS guaranteed to differ from host.
    let other_os = if cfg!(target_os = "macos") {
        "ubuntu"
    } else {
        "freebsd"
    };

    if other_os == "ubuntu" {
        let out = cargo_bin_cmd!("explain")
            .env("XDG_CONFIG_HOME", &cfg)
            .env("XDG_CACHE_HOME", &cache)
            .env("XDG_DATA_HOME", &data)
            .env("MANPATH", tmp.path().join("local_man"))
            .args([
                "--os",
                "ubuntu",
                "--offline",
                "--help-fallback",
                "never",
                "--format",
                "json",
                "sed --in-place 's/a/b/' f.txt",
            ])
            .assert()
            .success();
        let json: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
        let spans = json["spans"].as_array().unwrap();
        assert!(spans
            .iter()
            .any(|s| { s["text"] == "--in-place" && s["source"]["kind"] == "corpus" }));
    } else {
        let out = cargo_bin_cmd!("explain")
            .env("XDG_CONFIG_HOME", &cfg)
            .env("XDG_CACHE_HOME", &cache)
            .env("XDG_DATA_HOME", &data)
            .env("MANPATH", tmp.path().join("local_man"))
            .args([
                "--os",
                "freebsd",
                "--offline",
                "--help-fallback",
                "never",
                "--format",
                "json",
                "sed -n '1p' f.txt",
            ])
            .assert()
            .success();
        let json: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
        let hints = json["hints"].as_array().unwrap();
        assert!(hints.iter().any(|h| h["code"] == "offline_mode"
            && h["suggested_command"]
                .as_str()
                .unwrap_or("")
                .starts_with("explain --os freebsd")));
    }
}

#[cfg(target_os = "macos")]
#[test]
fn explicit_host_os_matches_default_behavior() {
    let tmp = tempfile::tempdir().unwrap();
    let (cfg, cache, data) = setup_xdg(tmp.path());

    let default_out = cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .args([
            "--offline",
            "--help-fallback",
            "never",
            "--format",
            "json",
            "tar -xzf app.tgz -C /opt",
        ])
        .assert()
        .success();

    let explicit_out = cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .args([
            "--os",
            "macos",
            "--offline",
            "--help-fallback",
            "never",
            "--format",
            "json",
            "tar -xzf app.tgz -C /opt",
        ])
        .assert()
        .success();

    assert_eq!(
        default_out.get_output().stdout,
        explicit_out.get_output().stdout
    );
}

#[test]
fn manpage_subcommand_outputs_embedded_roff() {
    let expected = include_str!("../man/explain.1");
    let assert = cargo_bin_cmd!("explain")
        .args(["manpage"])
        .assert()
        .success();

    let stdout = String::from_utf8(assert.get_output().stdout.clone()).unwrap();
    assert!(stdout.starts_with(".TH EXPLAIN 1"));
    assert!(stdout.contains(".SH NAME"));
    assert!(stdout.contains(".SH OPTIONS"));
    assert!(stdout.contains(".SH SUBCOMMANDS"));
    assert_eq!(stdout, expected);
}

#[test]
fn explain_can_explain_itself_using_bundled_manpage() {
    use explainshell_cli::extractor::extract_manpage_from_source;
    use explainshell_cli::model::{ArgCardinality, SourceProvenance};

    let tmp = tempfile::tempdir().unwrap();
    let (cfg, cache, data) = setup_xdg(tmp.path());
    let local_man = tmp.path().join("man").join("man1");
    fs::create_dir_all(&local_man).unwrap();
    let roff = include_str!("../man/explain.1");
    fs::write(local_man.join("explain.1"), roff).unwrap();

    // Verify both pure-Rust roff fallback and mandoc extract all 12 top-level flags with expected arity.
    let required_value_flags = [
        "--format",
        "--color",
        "--width",
        "--source",
        "--corpus",
        "--os",
        "--help-fallback",
    ];
    let bool_flags = [
        (None, "--offline"),
        (None, "--full"),
        (None, "--no-cache"),
        (Some("-h"), "--help"),
        (Some("-V"), "--version"),
    ];
    for prefer_mandoc in [false, true] {
        let backend = if prefer_mandoc {
            "mandoc"
        } else {
            "pure-Rust roff"
        };
        let doc = extract_manpage_from_source(
            roff,
            "explain",
            Some(1),
            SourceProvenance::Unmatched,
            prefer_mandoc,
        );
        for flag in required_value_flags {
            let opt = doc
                .find_long_option(flag)
                .unwrap_or_else(|| panic!("{backend} extractor missed {flag}"));
            assert_eq!(
                opt.arg_cardinality,
                ArgCardinality::Required,
                "expected Required cardinality for {flag} ({backend})"
            );
        }
        for (short, long) in bool_flags {
            let opt = doc
                .find_long_option(long)
                .unwrap_or_else(|| panic!("{backend} extractor missed {long}"));
            assert_eq!(
                opt.arg_cardinality,
                ArgCardinality::None,
                "expected None cardinality for {long} ({backend})"
            );
            if let Some(s) = short {
                assert!(
                    opt.short.iter().any(|x| x == s),
                    "expected short alias {s} for {long} ({backend}), got {:?}",
                    opt.short
                );
            }
        }
    }

    // End-to-end self-hosting check via `explain` reading its own manpage from MANPATH.
    let assert = cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .env("MANPATH", tmp.path().join("man"))
        .args([
            "--offline",
            "--help-fallback",
            "never",
            "--format",
            "json",
            "explain --format plain --os ubuntu --full 'tar -xzf app.tgz'",
        ])
        .assert()
        .success();

    let json: Value = serde_json::from_slice(&assert.get_output().stdout).unwrap();
    let spans = json["spans"].as_array().unwrap();
    for token in ["explain", "--format", "--os", "--full"] {
        assert!(
            spans.iter().any(|s| {
                s["text"] == token
                    && s["source"]["kind"] == "local_man"
                    && s["source"]["page"] == "explain"
            }),
            "expected local_man explain span for '{token}', got: {json}"
        );
    }
}
