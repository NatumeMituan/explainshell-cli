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
        .stdout(predicate::str::contains("schema_version:    2"))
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
fn corpus_rebuild_rebuilds_v2_pack_and_clears_outdated_status() {
    let tmp = tempfile::tempdir().unwrap();
    let (cfg, cache, data) = setup_xdg(tmp.path());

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
        .success();

    cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .args(["corpus", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("[outdated]").not());

    cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .args(["corpus", "info", "ubuntu-24.04"])
        .assert()
        .success()
        .stdout(predicate::str::contains("(current)"));

    // Mark the pack's recorded extractor_version as stale.
    let db_path = tmp
        .path()
        .join("data/explainshell-cli/corpora/ubuntu-24.04.db");
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute(
            "UPDATE metadata SET value = '0000000000000000' WHERE key = 'extractor_version'",
            [],
        )
        .unwrap();
    }

    cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .args(["corpus", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("[outdated]"));

    cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .args(["corpus", "info", "ubuntu-24.04"])
        .assert()
        .success()
        .stdout(predicate::str::contains("outdated"));

    // Rebuild offline and verify status is current and queries still work.
    cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .args(["corpus", "rebuild", "ubuntu-24.04"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Rebuilt corpus 'ubuntu-24.04'"));

    cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .args(["corpus", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("[outdated]").not());

    cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .args([
            "--source",
            "corpus",
            "--format",
            "json",
            "systemctl --force restart nginx",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("\"pack\": \"ubuntu-24.04\""));

    // `--all` works cleanly as well.
    cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .args(["corpus", "rebuild", "--all"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Rebuilt corpus 'ubuntu-24.04'"));
}

#[test]
fn corpus_rebuild_errors_cleanly_on_legacy_v1_pack_while_reads_still_work() {
    let tmp = tempfile::tempdir().unwrap();
    let (cfg, cache, data) = setup_xdg(tmp.path());
    let corpora_dir = tmp.path().join("data/explainshell-cli/corpora");
    fs::create_dir_all(&corpora_dir).unwrap();
    let db_path = corpora_dir.join("legacy.db");

    // Create a legacy schema v1 database without `raw_zstd`/`source_format` and with integer extractor_version.
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE metadata (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE manpages (
                 id INTEGER PRIMARY KEY,
                 canonical TEXT NOT NULL,
                 section INTEGER NOT NULL,
                 summary TEXT NOT NULL,
                 parsed_zstd BLOB NOT NULL,
                 UNIQUE(canonical, section)
             );
             CREATE TABLE mappings (
                 alias TEXT NOT NULL,
                 section INTEGER NOT NULL,
                 manpage_id INTEGER NOT NULL REFERENCES manpages(id) ON DELETE CASCADE,
                 priority INTEGER NOT NULL DEFAULT 0,
                 PRIMARY KEY(alias, section, manpage_id)
             );",
        )
        .unwrap();

        let legacy_doc = serde_json::json!({
            "name": "mycmd",
            "section": 1,
            "aliases": [],
            "summary": "legacy sample command",
            "synopsis": null,
            "options": [{
                "short": ["-v"],
                "long": [],
                "arg_name": null,
                "arg_cardinality": "none",
                "summary": "verbose output",
                "description": "verbose output"
            }],
            "subcommands": [],
            "provenance": {
                "kind": "corpus",
                "pack": "legacy",
                "page": "mycmd",
                "section": 1,
                "os_label": "Legacy OS"
            },
            "extractor_version": 1
        });
        let blob =
            zstd::encode_all(serde_json::to_vec(&legacy_doc).unwrap().as_slice(), 3).unwrap();
        conn.execute(
            "INSERT INTO manpages (canonical, section, summary, parsed_zstd) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params!["mycmd", 1u8, "legacy sample command", blob],
        )
        .unwrap();
        let id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO mappings (alias, section, manpage_id, priority) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params!["mycmd", 1u8, id, 100i64],
        )
        .unwrap();
        for (k, v) in [
            ("schema_version", "1"),
            ("pack_name", "legacy"),
            ("os_label", "Legacy OS"),
            ("built_at", "2026-01-01T00:00:00Z"),
            ("extractor_version", "1"),
            ("page_count", "1"),
            ("source_description", "legacy"),
        ] {
            conn.execute(
                "INSERT INTO metadata (key, value) VALUES (?1, ?2)",
                rusqlite::params![k, v],
            )
            .unwrap();
        }
    }

    // Legacy v1 packs remain readable at query time.
    let assert = cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .args([
            "--source", "corpus", "--corpus", "legacy", "--format", "json", "mycmd -v",
        ])
        .assert()
        .success();
    let json: Value = serde_json::from_slice(&assert.get_output().stdout).unwrap();
    assert!(json["spans"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["text"] == "-v" && s["summary"] == "verbose output"));

    // Listed as outdated.
    cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .args(["corpus", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("[outdated]"));

    // Rebuild fails cleanly with upgrade guidance.
    cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .args(["corpus", "rebuild", "legacy"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("schema v1"))
        .stderr(predicate::str::contains("corpus fetch"));
}

#[test]
fn manpage_subcommand_outputs_embedded_roff() {
    let expected = explainshell_cli::setup::MANPAGE;
    let raw = include_str!("../man/explain.1.in");
    let assert = cargo_bin_cmd!("explain")
        .args(["manpage"])
        .assert()
        .success();

    let stdout = String::from_utf8(assert.get_output().stdout.clone()).unwrap();
    let expected_header = format!("\"explainshell-cli {}\"", env!("CARGO_PKG_VERSION"));
    assert!(stdout.starts_with(".TH EXPLAIN 1"));
    let first_line = stdout.lines().next().unwrap_or("");
    assert!(first_line.contains(&expected_header));
    assert!(first_line.contains("\"Explain Manual\""));
    assert!(!stdout.contains("@VERSION@"));
    assert!(!stdout.contains("@DATE@"));
    let first_quoted = first_line.split('"').nth(1).unwrap_or("");
    let date_bytes = first_quoted.as_bytes();
    assert!(
        date_bytes.len() == 10
            && date_bytes[4] == b'-'
            && date_bytes[7] == b'-'
            && date_bytes[..4].iter().all(u8::is_ascii_digit)
            && date_bytes[5..7].iter().all(u8::is_ascii_digit)
            && date_bytes[8..10].iter().all(u8::is_ascii_digit),
        "expected YYYY-MM-DD date in .TH header, got {first_quoted:?} in {first_line:?}"
    );
    assert!(stdout.contains(".SH NAME"));
    assert!(stdout.contains(".SH OPTIONS"));
    assert!(stdout.contains(".SH SUBCOMMANDS"));
    assert_eq!(stdout, expected);
    assert_eq!(
        stdout.split_once('\n').map(|(_, body)| body),
        raw.split_once('\n').map(|(_, body)| body)
    );
}

#[test]
fn explain_can_explain_itself_using_bundled_manpage() {
    use explainshell_cli::extractor::extract_manpage_from_source;
    use explainshell_cli::model::{ArgCardinality, SourceProvenance};

    let tmp = tempfile::tempdir().unwrap();
    let (cfg, cache, data) = setup_xdg(tmp.path());
    let local_man = tmp.path().join("man").join("man1");
    fs::create_dir_all(&local_man).unwrap();
    let roff = explainshell_cli::setup::MANPAGE;
    fs::write(local_man.join("explain.1"), roff).unwrap();

    // Verify both pure-Rust roff fallback and mandoc extract all 12 top-level flags with expected arity.
    let required_value_flags = [
        "--format",
        "--color",
        "--width",
        "--source",
        "--corpus",
        "--os",
        "--shell",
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

#[test]
fn setup_install_dry_run_prefix_and_uninstall() {
    // 1. User-local install with explicit shells leaves ~/.zshrc untouched.
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    let cfg = tmp.path().join("config");
    fs::create_dir_all(&home).unwrap();
    let zshrc = home.join(".zshrc");
    fs::write(&zshrc, "# untouched\n").unwrap();

    cargo_bin_cmd!("explain")
        .env("HOME", &home)
        .env("XDG_DATA_HOME", &data)
        .env("XDG_CONFIG_HOME", &cfg)
        .env("MANPATH", "")
        .args(["setup", "--shell", "zsh", "--shell", "bash"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Installed man page"))
        .stdout(predicate::str::contains("Installed zsh completions"))
        .stdout(predicate::str::contains("Installed bash completions"))
        .stdout(predicate::str::contains("fpath=(~/.zfunc"))
        .stdout(predicate::str::contains(
            "https://github.com/NatumeMituan/explainshell-cli#shell-integration",
        ));

    let man_file = data.join("man/man1/explain.1");
    let zsh_file = home.join(".zfunc/_explain");
    let bash_file = data.join("bash-completion/completions/explain");
    assert!(man_file.is_file());
    assert!(zsh_file.is_file());
    assert!(bash_file.is_file());
    assert!(fs::read_to_string(&man_file)
        .unwrap()
        .contains(".TH EXPLAIN 1"));
    assert!(fs::read_to_string(&zsh_file)
        .unwrap()
        .contains("#compdef explain"));
    assert!(!fs::read_to_string(&bash_file).unwrap().is_empty());
    assert_eq!(fs::read_to_string(&zshrc).unwrap(), "# untouched\n");

    // 2. Dry-run in a fresh isolated directory writes nothing.
    let dry_tmp = tempfile::tempdir().unwrap();
    let dry_home = dry_tmp.path().join("home");
    let dry_data = dry_tmp.path().join("data");
    let dry_cfg = dry_tmp.path().join("config");
    fs::create_dir_all(&dry_home).unwrap();

    cargo_bin_cmd!("explain")
        .env("HOME", &dry_home)
        .env("XDG_DATA_HOME", &dry_data)
        .env("XDG_CONFIG_HOME", &dry_cfg)
        .args(["setup", "--dry-run", "--all-shells"])
        .assert()
        .success()
        .stdout(predicate::str::contains("[dry-run] Would install"));

    assert!(!dry_data.exists());
    assert!(!dry_home.join(".zfunc").exists());
    assert!(!dry_cfg.exists());

    // 3. Prefix install with --all-shells populates standard share/ paths.
    let prefix = tmp.path().join("usr_local");
    cargo_bin_cmd!("explain")
        .env("HOME", &home)
        .env("XDG_DATA_HOME", &data)
        .env("XDG_CONFIG_HOME", &cfg)
        .args([
            "setup",
            "--prefix",
            prefix.to_str().unwrap(),
            "--all-shells",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("Installed man page"))
        .stdout(predicate::str::contains("Installed fish completions"))
        .stdout(predicate::str::contains("Installed elvish completions"));

    let expected_prefix_files = [
        "share/man/man1/explain.1",
        "share/bash-completion/completions/explain",
        "share/zsh/site-functions/_explain",
        "share/fish/vendor_completions.d/explain.fish",
        "share/elvish/lib/explain.elv",
    ];
    for rel in expected_prefix_files {
        assert!(
            prefix.join(rel).is_file(),
            "expected prefix file to exist: {rel}"
        );
    }

    // 4. Uninstall removes only owned files and preserves parent directories.
    cargo_bin_cmd!("explain")
        .env("HOME", &home)
        .env("XDG_DATA_HOME", &data)
        .env("XDG_CONFIG_HOME", &cfg)
        .args(["setup", "--uninstall", "--shell", "zsh", "--shell", "bash"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Removed man page"))
        .stdout(predicate::str::contains("Removed zsh completions"))
        .stdout(predicate::str::contains("Removed bash completions"))
        .stdout(
            predicate::str::contains(
                "https://github.com/NatumeMituan/explainshell-cli#shell-integration",
            )
            .not(),
        );

    assert!(!man_file.exists());
    assert!(!zsh_file.exists());
    assert!(!bash_file.exists());
    assert!(man_file.parent().unwrap().is_dir());
    assert!(zsh_file.parent().unwrap().is_dir());
    assert!(bash_file.parent().unwrap().is_dir());
}

#[test]
fn completions_fish_disables_default_file_completion() {
    cargo_bin_cmd!("explain")
        .args(["completions", "fish"])
        .assert()
        .success()
        .stdout(predicate::str::contains("complete -c explain -f\n"))
        .stdout(predicate::str::contains(
            "__fish_seen_subcommand_from build\" -F",
        ))
        .stdout(predicate::str::contains(
            "__fish_explain_using_subcommand init\" -f -a \"bash zsh fish\"",
        ));
}

#[test]
fn init_subcommand_generates_bash_zsh_fish_scripts() {
    cargo_bin_cmd!("explain")
        .args(["init", "bash"])
        .assert()
        .success()
        .stdout(predicate::str::contains("_explain_buffer_widget"))
        .stdout(predicate::str::contains("BASH_VERSINFO[0] < 4"))
        .stdout(predicate::str::contains(
            r#"bind -m emacs -x '"\ee": _explain_buffer_widget'"#,
        ))
        .stdout(predicate::str::contains(
            r#"bind -m vi-insert -x '"\ee": _explain_buffer_widget'"#,
        ))
        .stdout(predicate::str::contains(
            r#"bind -m vi-command -x '"\ee": _explain_buffer_widget'"#,
        ));

    cargo_bin_cmd!("explain")
        .args(["init", "zsh"])
        .assert()
        .success()
        .stdout(predicate::str::contains("zle -N explain-buffer"))
        .stdout(predicate::str::contains(
            "bindkey -M emacs '\\ee' explain-buffer",
        ))
        .stdout(predicate::str::contains(
            "bindkey -M viins '\\ee' explain-buffer",
        ))
        .stdout(predicate::str::contains(
            "bindkey -M vicmd '\\ee' explain-buffer",
        ));

    cargo_bin_cmd!("explain")
        .args(["init", "fish"])
        .assert()
        .success()
        .stdout(predicate::str::contains("function _explain_buffer_widget"))
        .stdout(predicate::str::contains(
            "bind -M $mode \\ee _explain_buffer_widget",
        ));

    // Custom keybinding
    cargo_bin_cmd!("explain")
        .args(["init", "bash", "--key", "ctrl-x e"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            r#"bind -m emacs -x '"\C-xe": _explain_buffer_widget'"#,
        ));
    cargo_bin_cmd!("explain")
        .args(["init", "zsh", "--key", "ctrl-x e"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "bindkey -M emacs '^Xe' explain-buffer",
        ));
    cargo_bin_cmd!("explain")
        .args(["init", "fish", "--key", "ctrl-x e"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "bind -M $mode \\cxe _explain_buffer_widget",
        ));

    // --no-bind omits active binding calls
    for shell in ["bash", "zsh", "fish"] {
        let out = cargo_bin_cmd!("explain")
            .args(["init", shell, "--no-bind"])
            .assert()
            .success();
        let stdout = String::from_utf8(out.get_output().stdout.clone()).unwrap();
        let active: String = stdout
            .lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(active.contains("_explain_buffer_widget"));
        assert!(!active.contains("bind -m"));
        assert!(!active.contains("bind -M"));
        assert!(!active.contains("bindkey -M"));
    }

    // --key conflicts with --no-bind (clap usage error -> exit 2)
    cargo_bin_cmd!("explain")
        .args(["init", "zsh", "--key", "alt-e", "--no-bind"])
        .assert()
        .code(2);

    // Invalid --key fails cleanly with exit 1
    cargo_bin_cmd!("explain")
        .args(["init", "zsh", "--key", "super-e"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("invalid --key"));
}

#[test]
fn init_scripts_pass_real_shell_syntax_and_smoke_checks() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let run_shell_stdin = |cmd: &mut Command, script: &str| {
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(script.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    };

    let which_ok = |bin: &str| {
        Command::new(bin)
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    };

    let gen = |args: &[&str]| -> String {
        let assert = cargo_bin_cmd!("explain").args(args).assert().success();
        String::from_utf8(assert.get_output().stdout.clone()).unwrap()
    };

    // Bash syntax checks
    for args in [
        &["init", "bash"][..],
        &["init", "bash", "--no-bind"][..],
        &["init", "bash", "--key", "ctrl-x e"][..],
    ] {
        let script = gen(args);
        let out = run_shell_stdin(Command::new("bash").arg("-n"), &script);
        assert!(
            out.status.success(),
            "bash -n failed for {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // Zsh syntax & keymap binding checks
    if which_ok("zsh") {
        for args in [
            &["init", "zsh"][..],
            &["init", "zsh", "--no-bind"][..],
            &["init", "zsh", "--key", "ctrl-x e"][..],
        ] {
            let script = gen(args);
            let out = run_shell_stdin(Command::new("zsh").arg("-n"), &script);
            assert!(
                out.status.success(),
                "zsh -n failed for {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }

        let tmp = tempfile::tempdir().unwrap();
        let script_path = tmp.path().join("init.zsh");
        fs::write(&script_path, gen(&["init", "zsh"])).unwrap();
        let out = Command::new("zsh")
            .args([
                "-f",
                "-c",
                &format!(
                    "source '{}' && bindkey -M emacs | grep explain-buffer && bindkey -M viins | grep explain-buffer && bindkey -M vicmd | grep explain-buffer",
                    script_path.display()
                ),
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "zsh bindkey smoke check failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert_eq!(stdout.lines().count(), 3, "expected 3 keymaps: {stdout}");
    }

    // Fish syntax & function/bind checks (with isolated HOME/XDG dirs)
    if which_ok("fish") {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = tmp.path().join("cfg");
        let data = tmp.path().join("data");
        fs::create_dir_all(&cfg).unwrap();
        fs::create_dir_all(&data).unwrap();

        for args in [
            &["init", "fish"][..],
            &["init", "fish", "--no-bind"][..],
            &["init", "fish", "--key", "ctrl-x e"][..],
            &["init", "fish", "--key", "alt-?"][..],
        ] {
            let script = gen(args);
            let out = run_shell_stdin(
                Command::new("fish")
                    .args(["--no-config", "-n"])
                    .env("HOME", tmp.path())
                    .env("XDG_CONFIG_HOME", &cfg)
                    .env("XDG_DATA_HOME", &data),
                &script,
            );
            assert!(
                out.status.success(),
                "fish -n failed for {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }

        let script_path = tmp.path().join("init.fish");
        fs::write(&script_path, gen(&["init", "fish"])).unwrap();
        let out = Command::new("fish")
            .args([
                "--no-config",
                "-i",
                "-c",
                &format!(
                    "source '{}' && functions -q _explain_buffer_widget && bind | grep _explain_buffer_widget",
                    script_path.display()
                ),
            ])
            .env("HOME", tmp.path())
            .env("XDG_CONFIG_HOME", &cfg)
            .env("XDG_DATA_HOME", &data)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "fish interactive bind check failed: stdout={} stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains("_explain_buffer_widget"),
            "expected fish bind output to contain _explain_buffer_widget: {stdout}"
        );
    }
}

#[test]
fn shell_flag_resolves_fish_type_and_passthrough() {
    let tmp = tempfile::tempdir().unwrap();
    let (cfg, cache, data) = setup_xdg(tmp.path());

    for args in [
        vec!["--shell", "fish", "--format", "json", "type -q git"],
        vec![
            "--shell", "fish", "--format", "json", "--", "type", "-q", "git",
        ],
    ] {
        let out = cargo_bin_cmd!("explain")
            .env("XDG_CONFIG_HOME", &cfg)
            .env("XDG_CACHE_HOME", &cache)
            .env("XDG_DATA_HOME", &data)
            .args(&args)
            .assert()
            .success();

        let json: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
        let spans = json["spans"].as_array().unwrap();
        assert_eq!(spans.len(), 3, "expected 3 spans for {args:?}: {json}");
        for s in spans {
            assert_eq!(s["source"]["kind"], "shell_builtin", "span: {s}");
            assert_eq!(s["source"]["shell"], "fish", "span: {s}");
            assert_eq!(s["source"]["name"], "type", "span: {s}");
            assert_ne!(s["kind"], "unmatched", "span: {s}");
        }
        assert!(
            spans
                .iter()
                .any(|s| s["text"] == "-q" && s["kind"] == "short_flag"),
            "expected -q short_flag span: {json}"
        );
        assert!(
            json["hints"].as_array().unwrap().is_empty(),
            "expected no hints: {json}"
        );
    }
}

#[test]
fn shell_auto_detection_uses_env_shell_fallback() {
    let tmp = tempfile::tempdir().unwrap();
    let (cfg, cache, data) = setup_xdg(tmp.path());

    let fish_out = cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .env("SHELL", "/opt/homebrew/bin/fish")
        .args(["--format", "json", "type -q git"])
        .assert()
        .success();
    let fish_json: Value = serde_json::from_slice(&fish_out.get_output().stdout).unwrap();
    let q_span = fish_json["spans"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["text"] == "-q")
        .unwrap();
    assert_eq!(q_span["kind"], "short_flag");
    assert_eq!(q_span["source"]["shell"], "fish");

    let set_out = cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .env("SHELL", "/opt/homebrew/bin/fish")
        .args(["--format", "json", "set -gx FOO bar"])
        .assert()
        .success();
    let set_json: Value = serde_json::from_slice(&set_out.get_output().stdout).unwrap();
    let set_spans = set_json["spans"].as_array().unwrap();
    assert!(set_spans.iter().any(|s| {
        s["text"] == "g" && s["kind"] == "short_flag" && s["source"]["shell"] == "fish"
    }));
    assert!(set_spans.iter().any(|s| {
        s["text"] == "x" && s["kind"] == "short_flag" && s["source"]["shell"] == "fish"
    }));

    let bash_out = cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .env("SHELL", "/bin/bash")
        .args(["--format", "json", "type -P git"])
        .assert()
        .success();
    let bash_json: Value = serde_json::from_slice(&bash_out.get_output().stdout).unwrap();
    let p_span = bash_json["spans"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["text"] == "-P")
        .unwrap();
    assert_eq!(p_span["kind"], "short_flag");
    assert_eq!(p_span["source"]["shell"], "bash");
}

#[test]
fn shell_auto_detection_prefers_parent_fish_over_shell_env() {
    use std::process::{Command, Stdio};

    let fish_available = Command::new("fish")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !fish_available {
        return;
    }

    let tmp = tempfile::tempdir().unwrap();
    let (cfg, cache, data) = setup_xdg(tmp.path());
    let bin = assert_cmd::cargo::cargo_bin!("explain");
    let script = format!("'{}' --format json 'type -q git'", bin.display());

    let out = Command::new("fish")
        .args(["--no-config", "-c", &script])
        .env("HOME", tmp.path())
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .env("SHELL", "/bin/zsh")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "fish execution failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    let q_span = json["spans"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["text"] == "-q")
        .unwrap();
    assert_eq!(q_span["kind"], "short_flag", "json: {json}");
    assert_eq!(q_span["source"]["shell"], "fish", "json: {json}");
}

#[test]
fn shell_mismatch_hints_suggest_correct_dialect() {
    let tmp = tempfile::tempdir().unwrap();
    let (cfg, cache, data) = setup_xdg(tmp.path());

    let out = cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .args(["--shell", "posix", "--format", "json", "type -q git"])
        .assert()
        .success();
    let json: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    let hints = json["hints"].as_array().unwrap();
    assert!(
        hints.iter().any(|h| h["code"] == "shell_mismatch"
            && h["suggested_command"] == "explain --shell fish \"type -q git\""),
        "expected fish shell_mismatch hint, got: {json}"
    );

    let out2 = cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .args(["--shell", "fish", "--format", "json", "set -euo pipefail"])
        .assert()
        .success();
    let json2: Value = serde_json::from_slice(&out2.get_output().stdout).unwrap();
    let hints2 = json2["hints"].as_array().unwrap();
    assert!(
        hints2.iter().any(|h| h["code"] == "shell_mismatch"
            && h["suggested_command"] == "explain --shell posix \"set -euo pipefail\""),
        "expected posix shell_mismatch hint, got: {json2}"
    );
}

#[test]
fn config_shell_setting_and_cli_overrides() {
    let tmp = tempfile::tempdir().unwrap();
    let (cfg, cache, data) = setup_xdg(tmp.path());
    let cfg_dir = Path::new(&cfg).join("explainshell-cli");
    fs::create_dir_all(&cfg_dir).unwrap();
    fs::write(cfg_dir.join("config.toml"), "shell = \"fish\"\n").unwrap();

    // Default run picks up shell = "fish" from config.toml even when SHELL is /bin/sh.
    let fish_out = cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .env("SHELL", "/bin/sh")
        .args(["--format", "json", "type -q git"])
        .assert()
        .success();
    let fish_json: Value = serde_json::from_slice(&fish_out.get_output().stdout).unwrap();
    assert_eq!(fish_json["spans"][0]["source"]["shell"], "fish");

    // --shell posix overrides config.toml.
    let posix_out = cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .env("SHELL", "/bin/sh")
        .args(["--shell", "posix", "--format", "json", "type -q git"])
        .assert()
        .success();
    let posix_json: Value = serde_json::from_slice(&posix_out.get_output().stdout).unwrap();
    assert_eq!(posix_json["spans"][0]["source"]["shell"], "posix");

    // --shell auto overrides config.toml and falls back to $SHELL (/bin/sh -> posix).
    let auto_out = cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .env("SHELL", "/bin/sh")
        .args(["--shell", "auto", "--format", "json", "type -q git"])
        .assert()
        .success();
    let auto_json: Value = serde_json::from_slice(&auto_out.get_output().stdout).unwrap();
    assert_eq!(auto_json["spans"][0]["source"]["shell"], "posix");
}

#[test]
fn local_command_with_positional_arg_stays_local_without_corpus_or_remote() {
    let tmp = tempfile::tempdir().unwrap();
    let (cfg, cache, data) = setup_xdg(tmp.path());

    // Local MANPATH provides `fd(1)` but NOT `fd-fish(1)`.
    let local_man = tmp.path().join("local_man").join("man1");
    fs::create_dir_all(&local_man).unwrap();
    fs::write(
        local_man.join("fd.1"),
        ".TH FD 1\n.SH NAME\nfd \\- find entries in the filesystem\n.SH OPTIONS\n.TP\n\\fB\\-H\\fR\nsearch hidden files\n",
    )
    .unwrap();

    // Install a corpus pack containing a decoy `fd-fish(1)`.
    let decoy_man = tmp.path().join("decoy_man").join("man1");
    fs::create_dir_all(&decoy_man).unwrap();
    fs::write(
        decoy_man.join("fd-fish.1"),
        ".TH FD-FISH 1\n.SH NAME\nfd-fish \\- decoy corpus subcommand\n",
    )
    .unwrap();
    cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .args([
            "corpus",
            "build",
            tmp.path().join("decoy_man").to_str().unwrap(),
            "--name",
            "decoy",
            "--os",
            "Decoy OS",
        ])
        .assert()
        .success();

    // Seed a decoy remote parsed cache entry for the host OS if detectable.
    if let Some(host_os) = explainshell_cli::remote::TargetOs::detect_host() {
        let rc = explainshell_cli::remote::RemoteCache::new(
            tmp.path().join("cache/explainshell-cli/remote"),
        );
        let decoy_doc = explainshell_cli::model::ParsedDoc {
            name: "fd-fish".to_string(),
            section: Some(1),
            aliases: vec![],
            summary: "decoy remote subcommand".to_string(),
            synopsis: None,
            options: vec![],
            subcommands: vec![],
            provenance: explainshell_cli::model::SourceProvenance::RemoteMan {
                os: host_os.id().to_string(),
                page: "fd-fish".to_string(),
                section: 1,
                url: "https://example.com/fd-fish.1".to_string(),
            },
            extractor_version: explainshell_cli::model::EXTRACTOR_FINGERPRINT.to_string(),
        };
        rc.put_parsed(host_os, "fd-fish", &decoy_doc).unwrap();
    }

    // Run online default (`--source auto`, no `--offline`): must stay strictly local.
    let assert = cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .env("MANPATH", tmp.path().join("local_man"))
        .args(["--help-fallback", "never", "--format", "json", "fd fish"])
        .assert()
        .success();

    let json: Value = serde_json::from_slice(&assert.get_output().stdout).unwrap();
    let spans = json["spans"].as_array().unwrap();
    assert_eq!(spans.len(), 2, "expected command + positional: {json}");
    assert_eq!(spans[0]["text"], "fd");
    assert_eq!(spans[0]["kind"], "command");
    assert_eq!(spans[0]["source"]["kind"], "local_man");
    assert_eq!(spans[0]["source"]["page"], "fd");
    assert_eq!(spans[1]["text"], "fish");
    assert_eq!(spans[1]["kind"], "positional");
    assert_eq!(spans[1]["source"]["kind"], "local_man");
}

#[test]
fn matches_inherited_cobra_flag_and_argument_from_local_manpage() {
    let tmp = tempfile::tempdir().unwrap();
    let (cfg, cache, data) = setup_xdg(tmp.path());

    let local_man = tmp.path().join("local_man").join("man1");
    fs::create_dir_all(&local_man).unwrap();
    fs::write(
        local_man.join("gh-secret-set.1"),
        r#".TH "GH-SECRET-SET" "1" "Dec 2026" "GitHub CLI" "GitHub CLI manual"
.SH NAME
gh-secret-set - Create or update secrets
.SH SYNOPSIS
\fBgh secret set <secret-name> [flags]\fR
.SH OPTIONS
.TP
\fB-a\fR, \fB--app\fR \fB<string>\fR
Set the application for a secret
.SH OPTIONS INHERITED FROM PARENT COMMANDS
.TP
\fB-R\fR, \fB--repo\fR \fB<[HOST/]OWNER/REPO>\fR
Select another repository using the [HOST/]OWNER/REPO format
"#,
    )
    .unwrap();

    let assert = cargo_bin_cmd!("explain")
        .env("XDG_CONFIG_HOME", &cfg)
        .env("XDG_CACHE_HOME", &cache)
        .env("XDG_DATA_HOME", &data)
        .env("MANPATH", tmp.path().join("local_man"))
        .args([
            "--help-fallback",
            "never",
            "--format",
            "json",
            "gh secret set RELEASE_PLZ_APP_CLIENT_ID -R NatumeMituan/explainshell-cli",
        ])
        .assert()
        .success();

    let json: Value = serde_json::from_slice(&assert.get_output().stdout).unwrap();
    let spans = json["spans"].as_array().unwrap();
    assert_eq!(spans.len(), 4, "unexpected spans: {json}");

    assert_eq!(spans[0]["text"], "gh secret set");
    assert_eq!(spans[0]["kind"], "subcommand");
    assert_eq!(spans[0]["source"]["page"], "gh-secret-set");

    assert_eq!(spans[1]["text"], "RELEASE_PLZ_APP_CLIENT_ID");
    assert_eq!(spans[1]["kind"], "positional");

    assert_eq!(spans[2]["text"], "-R");
    assert_eq!(spans[2]["kind"], "short_flag");
    assert_eq!(spans[2]["source"]["kind"], "local_man");
    assert_eq!(spans[2]["source"]["page"], "gh-secret-set");
    assert!(spans[2]["summary"]
        .as_str()
        .unwrap()
        .contains("Select another repository"));
    let group_id = spans[2]["group_id"].as_u64().expect("expected group_id");

    assert_eq!(spans[3]["text"], "NatumeMituan/explainshell-cli");
    assert_eq!(spans[3]["kind"], "flag_argument");
    assert_eq!(spans[3]["group_id"].as_u64(), Some(group_id));
}
