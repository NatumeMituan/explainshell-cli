use std::path::Path;
use std::time::Instant;

use explainshell_cli::builtins::ShellDialect;
use explainshell_cli::extractor::help::HelpFallbackPolicy;
use explainshell_cli::matcher;
use explainshell_cli::model::SourceProvenance;
use explainshell_cli::parser;
use explainshell_cli::remote::RemoteCache;
use explainshell_cli::resolver::{ResolveContext, Resolver, SourceMode};
use explainshell_cli::storage::corpus::{build_corpus_pack, CorpusManager};
use explainshell_cli::storage::local_cache::LocalCache;

/// 50+ real-world shell commands spanning pipelines, redirections, wrappers,
/// builtins, clustered flags, `find -exec`, `sh -c`, `tar`, `sed`, `grep`, `git`, `systemctl`.
const COMMANDS: &[&str] = &[
    "tar -xzf app.tgz -C /opt",
    "tar -czvf backup.tar.gz src/",
    "tar xzf legacy.tgz",
    "grep -rn TODO src/",
    "grep -iv error app.log",
    "grep -E 'foo|bar' input.txt | wc -l",
    "sed -i 's/foo/bar/g' file.txt",
    "sed -n '1,10p' README.md",
    "sed -E 's/[0-9]+/N/g' data.txt",
    "sed --in-place=.bak 's/old/new/g' config.toml",
    "systemctl restart nginx",
    "systemctl --force enable my.service",
    "systemctl status nginx --no-pager",
    "journalctl -u nginx -f",
    "journalctl -u sshd -n 100 -b",
    "git commit -am 'fix bug'",
    "git commit --amend -s",
    "git commit -m 'release v0.1'",
    "rm -rf build/",
    "rm -f temp.log",
    "sudo -u www-data rm -f /tmp/cache",
    "sudo -E systemctl restart nginx",
    "sudo -n grep -r secret /etc/app",
    "FOO=1 sudo -u www-data find /var/log -name '*.log' -exec rm -f {} + 2>/dev/null",
    "find . -type f -name '*.rs' -mtime -7",
    "find /tmp -maxdepth 2 -empty -delete",
    "find . -name '*.log' -print0",
    "find . -iname '*.txt' -exec grep -l hello {} ;",
    "dd if=/dev/zero of=disk.img bs=1M count=64 status=progress",
    "chmod 755 deploy.sh",
    "chmod u+x script.sh",
    "chmod -R a-w /var/www",
    "cd /var/log && ls -la",
    "export PATH=/usr/local/bin:$PATH",
    "set -euo pipefail",
    "set -x",
    "echo -n hello && printf '%s\\n' world",
    "read -r -p 'Continue? ' answer",
    "test -f Cargo.toml && echo ok",
    "[ -d src ] || mkdir src",
    "unset FOO BAR",
    "pwd -P",
    "umask -S",
    "wait -n",
    "jobs -l",
    "type -a grep",
    "command -v rustc",
    "shopt -s nullglob",
    "mapfile -t lines < input.txt",
    "sh -c 'grep -i warn app.log | head -n 5'",
    "timeout 30s systemctl restart nginx 2>&1",
    "env FOO=bar BAR=baz grep -n foo file.txt",
    "echo data | grep -v debug > out.txt 2>/dev/null",
    "systemctl restart nginx || journalctl -u nginx -n 20",
    "if test -f config.toml; then echo found; fi",
];

#[test]
fn recall_benchmark_50_plus_commands() {
    assert!(COMMANDS.len() >= 50, "benchmark must include 50+ commands");

    let tmp = tempfile::tempdir().unwrap();
    let cache = LocalCache::new(tmp.path().join("cache"));
    let corpora_dir = tmp.path().join("corpora");
    let db_path = corpora_dir.join("ubuntu-24.04.db");
    build_corpus_pack(
        Path::new("tests/fixtures"),
        "ubuntu-24.04",
        "Ubuntu 24.04",
        &db_path,
        false,
    )
    .unwrap();

    let resolver = Resolver::new(
        cache,
        RemoteCache::new(tmp.path().join("remote")),
        CorpusManager::new(corpora_dir),
    );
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

    let mut total_spans = 0usize;
    let mut matched_spans = 0usize;
    let start = Instant::now();

    for cmd in COMMANDS {
        let parsed = parser::parse_command_line(cmd)
            .unwrap_or_else(|e| panic!("failed to parse '{cmd}': {}", e.message));
        let (spans, _hints) = matcher::match_input(&parsed, cmd, &resolver, &ctx);
        for s in &spans {
            total_spans += 1;
            if !matches!(s.source, SourceProvenance::Unmatched) {
                matched_spans += 1;
            }
        }
    }

    let elapsed = start.elapsed();
    let recall = (matched_spans as f64 / total_spans as f64) * 100.0;
    println!(
        "Recall benchmark: {}/{} spans matched ({:.1}%) across {} commands in {:?}",
        matched_spans,
        total_spans,
        recall,
        COMMANDS.len(),
        elapsed
    );

    // Expect high recall on our fixture corpus + embedded builtins + quirks.
    assert!(
        recall >= 85.0,
        "recall too low: {recall:.1}% ({matched_spans}/{total_spans})"
    );
    // Warm in-memory + read-only SQLite benchmark should stay well under 2 seconds total.
    assert!(elapsed.as_secs() < 5, "benchmark too slow: {elapsed:?}");
}
