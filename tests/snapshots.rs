use std::path::Path;

use explainshell_cli::builtins::ShellDialect;
use explainshell_cli::extractor::help::HelpFallbackPolicy;
use explainshell_cli::matcher;
use explainshell_cli::model::Explanation;
use explainshell_cli::parser;
use explainshell_cli::remote::RemoteCache;
use explainshell_cli::render::{render, ColorPolicy, OutputFormat, RenderOptions};
use explainshell_cli::resolver::{ResolveContext, Resolver, SourceMode};
use explainshell_cli::storage::corpus::{build_corpus_pack, CorpusManager};
use explainshell_cli::storage::local_cache::LocalCache;

fn build_fixture_env() -> (tempfile::TempDir, Resolver, ResolveContext) {
    let tmp = tempfile::tempdir().unwrap();
    let cache = LocalCache::new(tmp.path().join("cache"));
    let remote_cache = RemoteCache::new(tmp.path().join("remote"));
    let corpora_dir = tmp.path().join("corpora");
    let corpus = CorpusManager::new(corpora_dir.clone());
    let db_path = corpora_dir.join("ubuntu-24.04.db");
    build_corpus_pack(
        Path::new("tests/fixtures"),
        "ubuntu-24.04",
        "Ubuntu 24.04",
        &db_path,
        false,
    )
    .unwrap();

    let ctx = ResolveContext {
        source_mode: SourceMode::Corpus,
        pinned_corpus: Some("ubuntu-24.04".to_string()),
        corpus_order: vec!["ubuntu-24.04".to_string()],
        help_policy: HelpFallbackPolicy::Never,
        use_cache: false,
        os_label: "Ubuntu 24.04".to_string(),
        target_os: None,
        host_os: None,
        offline: true,
        shell: ShellDialect::Posix,
    };
    (tmp, Resolver::new(cache, remote_cache, corpus), ctx)
}

fn explain_with(
    resolver: &Resolver,
    ctx: &ResolveContext,
    cmd: &str,
    format: OutputFormat,
    width: usize,
) -> String {
    let parsed = parser::parse_command_line(cmd).unwrap();
    let (spans, hints) = matcher::match_input(&parsed, cmd, resolver, ctx);
    let expl = Explanation::new(cmd.to_string(), spans, hints);
    render(
        &expl,
        RenderOptions {
            format,
            color: ColorPolicy::Never,
            width,
            full: false,
            is_tty: true,
        },
    )
}

#[test]
fn snapshot_tar_diagram_width_100() {
    let (_tmp, resolver, ctx) = build_fixture_env();
    let out = explain_with(
        &resolver,
        &ctx,
        "tar -xzf app.tgz -C /opt",
        OutputFormat::Diagram,
        100,
    );
    insta::assert_snapshot!("tar_diagram_100", out);
}

#[test]
fn snapshot_tar_diagram_width_80() {
    let (_tmp, resolver, ctx) = build_fixture_env();
    let out = explain_with(
        &resolver,
        &ctx,
        "tar -xzf app.tgz -C /opt",
        OutputFormat::Diagram,
        80,
    );
    insta::assert_snapshot!("tar_diagram_80", out);
}

#[test]
fn snapshot_systemctl_pipeline_width_120() {
    let (_tmp, resolver, ctx) = build_fixture_env();
    let out = explain_with(
        &resolver,
        &ctx,
        "systemctl restart nginx && journalctl -u nginx -f",
        OutputFormat::Diagram,
        120,
    );
    insta::assert_snapshot!("systemctl_pipeline_120", out);
}

#[test]
fn snapshot_tar_plain() {
    let (_tmp, resolver, ctx) = build_fixture_env();
    let out = explain_with(
        &resolver,
        &ctx,
        "tar -xzf app.tgz -C /opt",
        OutputFormat::Plain,
        100,
    );
    insta::assert_snapshot!("tar_plain", out);
}

#[test]
fn snapshot_wide_unicode_diagram() {
    let (_tmp, resolver, ctx) = build_fixture_env();
    let out = explain_with(
        &resolver,
        &ctx,
        "grep -rn 日本語 src/",
        OutputFormat::Diagram,
        100,
    );
    insta::assert_snapshot!("grep_cjk_diagram_100", out);
}

#[test]
fn snapshot_footnote_fallback_narrow() {
    let (_tmp, resolver, ctx) = build_fixture_env();
    let out = explain_with(
        &resolver,
        &ctx,
        "FOO=1 sudo -u www-data find /var/log -name '*.log' -exec rm -f {} + 2>/dev/null",
        OutputFormat::Diagram,
        80,
    );
    insta::assert_snapshot!("complex_find_footnote_80", out);
}

#[test]
fn snapshot_git_commit_hyphenated() {
    let (_tmp, resolver, ctx) = build_fixture_env();
    let out = explain_with(
        &resolver,
        &ctx,
        "git commit -am 'initial'",
        OutputFormat::Plain,
        100,
    );
    insta::assert_snapshot!("git_commit_plain", out);
}

#[test]
fn snapshot_json_schema_v1() {
    let (_tmp, resolver, ctx) = build_fixture_env();
    let out = explain_with(
        &resolver,
        &ctx,
        "sed -i 's/foo/bar/g' file.txt",
        OutputFormat::Json,
        100,
    );
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["schema_version"], 1);
    assert!(v["spans"].as_array().unwrap().len() >= 3);
    insta::assert_json_snapshot!("sed_json_v1", v);
}
