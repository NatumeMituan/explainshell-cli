//! Binary entry point for `explain`: parses CLI options, loads optional `config.toml`,
//! dispatches `corpus`/`cache`/`completions`/`init`/`manpage`/`setup` subcommands, and runs the explain pipeline.
//!
//! Exit codes: `0` success (including `[unmatched]` spans), `1` runtime error, `2` shell syntax
//! error (or clap usage error). See `docs/developer/architecture.md`.

use std::io::{self, Read, Write};
use std::process::ExitCode;

use anyhow::{anyhow, Context, Result};
use clap::Parser;

use explainshell_cli::cli::{AppConfig, AppPaths, CacheAction, Cli, Commands, CorpusAction};
use explainshell_cli::init::{self, InitOptions};
use explainshell_cli::matcher;
use explainshell_cli::model::{Explanation, EXTRACTOR_FINGERPRINT};
use explainshell_cli::parser;
use explainshell_cli::remote::{fetch_corpus_pack, RemoteCache, TargetOs};
use explainshell_cli::render::{detect_terminal_width, render, stdout_is_tty, RenderOptions};
use explainshell_cli::resolver::{detect_os_label, ResolveContext, Resolver};
use explainshell_cli::setup::{self, SetupEnv, SetupOptions};
use explainshell_cli::storage::corpus::{build_corpus_pack, rebuild_corpus_pack, CorpusManager};
use explainshell_cli::storage::local_cache::LocalCache;

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(err) => {
            eprintln!("error: {err:#}");
            ExitCode::from(1)
        }
    }
}

fn run() -> Result<ExitCode> {
    let cli = Cli::parse();
    let paths = AppPaths::discover();
    let config = AppConfig::load(&paths.config_file);
    let cache = LocalCache::new(paths.cache_local_dir.clone());
    let remote_cache = RemoteCache::new(paths.cache_remote_dir.clone());
    let corpus = CorpusManager::new(paths.corpora_dir.clone());

    if let Some(cmd) = cli.command {
        return match cmd {
            Commands::Corpus { action } => {
                handle_corpus(action, &corpus)?;
                Ok(ExitCode::SUCCESS)
            }
            Commands::Cache { action } => {
                handle_cache(action, &cache, &remote_cache)?;
                Ok(ExitCode::SUCCESS)
            }
            Commands::Completions { shell } => {
                let bytes = setup::generate_completions(shell);
                io::stdout()
                    .write_all(&bytes)
                    .context("failed to write shell completions to stdout")?;
                Ok(ExitCode::SUCCESS)
            }
            Commands::Init {
                shell,
                key,
                no_bind,
            } => {
                let script = init::generate_init(
                    shell,
                    &InitOptions {
                        key: key.as_deref().unwrap_or(init::DEFAULT_KEY),
                        no_bind,
                    },
                )?;
                print!("{script}");
                Ok(ExitCode::SUCCESS)
            }
            Commands::Manpage => {
                print!("{}", setup::MANPAGE);
                Ok(ExitCode::SUCCESS)
            }
            Commands::Setup {
                uninstall,
                dry_run,
                shells,
                all_shells,
                no_manpage,
                no_completions,
                prefix,
            } => {
                let env = SetupEnv::from_process()?;
                let opts = SetupOptions {
                    uninstall,
                    dry_run,
                    shells,
                    all_shells,
                    no_manpage,
                    no_completions,
                    prefix,
                };
                let report = setup::run_setup(&opts, &env)?;
                print!("{}", report.format_output());
                Ok(ExitCode::SUCCESS)
            }
        };
    }

    let target_os = match cli.os {
        Some(ref raw) => Some(TargetOs::parse(raw).ok_or_else(|| {
            anyhow!(
                "unsupported OS '{raw}'. Supported values: {}",
                TargetOs::all_names()
            )
        })?),
        None => None,
    };
    let host_os = TargetOs::detect_host();
    let offline = cli.offline || config.online_fallback == Some(false);

    let input = read_input_command(&cli.args)?;
    if input.trim().is_empty() {
        return Err(anyhow!(
            "no command provided. Usage: explain \"<command>\" (or pipe via `explain -`)"
        ));
    }

    let parsed = match parser::parse_command_line(&input) {
        Ok(p) => p,
        Err(syn_err) => {
            eprint!("{}", syn_err.format_diagnostic());
            return Ok(ExitCode::from(2));
        }
    };

    let os_label = config.os_label.clone().unwrap_or_else(detect_os_label);

    let ctx = ResolveContext {
        source_mode: cli.source.into(),
        pinned_corpus: cli.corpus,
        corpus_order: config.corpus_order.clone(),
        help_policy: config.effective_help_policy(cli.help_fallback),
        use_cache: !cli.no_cache,
        os_label,
        target_os,
        host_os,
        offline,
        shell: config.effective_shell(cli.shell),
    };

    let resolver = Resolver::new(cache, remote_cache, corpus);
    let (spans, hints) = matcher::match_input(&parsed, &input, &resolver, &ctx);
    let explanation = Explanation::new(input, spans, hints);

    let render_opts = RenderOptions {
        format: config.effective_format(cli.format),
        color: cli.color.into(),
        width: detect_terminal_width(cli.width),
        full: cli.full,
        is_tty: stdout_is_tty(),
    };

    print!("{}", render(&explanation, render_opts));
    Ok(ExitCode::SUCCESS)
}

fn read_input_command(args: &[String]) -> Result<String> {
    if args.is_empty() {
        return Ok(String::new());
    }
    if args.len() == 1 && args[0] == "-" {
        let mut buf = String::new();
        io::stdin()
            .read_to_string(&mut buf)
            .context("failed to read command from stdin")?;
        return Ok(buf.trim_end_matches(&['\r', '\n'][..]).to_string());
    }
    if args.len() == 1 {
        return Ok(args[0].clone());
    }
    // Reconstruct a shell-safe command string from `-- <cmd> <args...>`.
    let parts: Vec<String> = args.iter().map(|a| shell_quote_if_needed(a)).collect();
    Ok(parts.join(" "))
}

fn shell_quote_if_needed(arg: &str) -> String {
    if !arg.is_empty()
        && arg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:@%+".contains(c))
    {
        arg.to_string()
    } else {
        let escaped = arg.replace('\'', "'\\''");
        format!("'{escaped}'")
    }
}

fn handle_corpus(action: CorpusAction, corpus: &CorpusManager) -> Result<()> {
    match action {
        CorpusAction::Fetch {
            os,
            all,
            sections,
            name,
            out,
        } => {
            let target = TargetOs::parse(&os).ok_or_else(|| {
                anyhow!(
                    "unsupported OS '{os}'. Supported values: {}",
                    TargetOs::all_names()
                )
            })?;
            let parsed_sections: Vec<u8> = sections
                .split(',')
                .filter_map(|s| s.trim().parse::<u8>().ok())
                .filter(|s| matches!(s, 1 | 5 | 6 | 7 | 8))
                .collect();
            if parsed_sections.is_empty() {
                return Err(anyhow!(
                    "no valid manpage sections in '{sections}' (use comma-separated digits from 1,5,6,7,8)"
                ));
            }
            let pack_name = name.unwrap_or_else(|| target.id().to_string());
            let dest = out.unwrap_or_else(|| corpus.pack_path(&pack_name));
            let is_default_dest = dest == corpus.pack_path(&pack_name);
            let info = fetch_corpus_pack(target, all, &parsed_sections, &pack_name, &dest)?;
            if is_default_dest {
                let _ = corpus.record_installed_file(&dest);
            }
            println!(
                "Fetched corpus '{}' ({}) -> {} ({} pages, {} bytes)",
                info.pack_name,
                info.os_label,
                info.path.display(),
                info.page_count,
                info.size_bytes
            );
        }
        CorpusAction::Build {
            input,
            name,
            os,
            out,
            use_mandoc,
        } => {
            let dest = out.unwrap_or_else(|| corpus.pack_path(&name));
            let is_default_dest = dest == corpus.pack_path(&name);
            let info = build_corpus_pack(&input, &name, &os, &dest, use_mandoc)?;
            if is_default_dest {
                let _ = corpus.record_installed_file(&dest);
            }
            println!(
                "Built corpus '{}' ({}) -> {} ({} pages, {} bytes)",
                info.pack_name,
                info.os_label,
                info.path.display(),
                info.page_count,
                info.size_bytes
            );
        }
        CorpusAction::Install { pack, from } => {
            let info = corpus.install(&pack, &from)?;
            println!(
                "Installed corpus '{pack}' ({}) -> {} ({} pages, {} bytes)",
                info.os_label,
                info.path.display(),
                info.page_count,
                info.size_bytes
            );
        }
        CorpusAction::List => {
            let packs = corpus.list()?;
            if packs.is_empty() {
                println!("No corpus packs installed in {}", corpus.dir().display());
            } else {
                for p in packs {
                    let status = if p.is_outdated() { "  [outdated]" } else { "" };
                    println!(
                        "{:<20} {:<16} {:>6} pages  {:>8} KB  {}{}",
                        p.pack_name,
                        p.os_label,
                        p.page_count,
                        p.size_bytes / 1024,
                        p.path.display(),
                        status
                    );
                }
            }
        }
        CorpusAction::Info { pack } => {
            let info = corpus.info(&pack)?;
            let status = if info.is_outdated() {
                format!(
                    "outdated; current {EXTRACTOR_FINGERPRINT} — run 'explain corpus rebuild {}'",
                    info.pack_name
                )
            } else {
                "current".to_string()
            };
            println!("pack_name:         {}", info.pack_name);
            println!("os_label:          {}", info.os_label);
            println!("schema_version:    {}", info.schema_version);
            println!("extractor_version: {} ({status})", info.extractor_version);
            println!("built_at:          {}", info.built_at);
            println!("page_count:        {}", info.page_count);
            println!("size_bytes:        {}", info.size_bytes);
            println!("path:              {}", info.path.display());
        }
        CorpusAction::Remove { pack } => {
            corpus.remove(&pack)?;
            println!("Removed corpus '{pack}'");
        }
        CorpusAction::Rebuild {
            pack,
            all,
            use_mandoc,
        } => {
            if all {
                let packs = corpus.list()?;
                if packs.is_empty() {
                    println!("No corpus packs installed in {}", corpus.dir().display());
                } else {
                    let mut failures = 0usize;
                    for p in packs {
                        match rebuild_corpus_pack(&p.path, use_mandoc) {
                            Ok(info) => {
                                let _ = corpus.record_installed_file(&p.path);
                                println!(
                                    "Rebuilt corpus '{}' ({}) -> {} ({} pages, {} bytes)",
                                    info.pack_name,
                                    info.os_label,
                                    info.path.display(),
                                    info.page_count,
                                    info.size_bytes
                                );
                            }
                            Err(err) => {
                                failures += 1;
                                eprintln!("error: {err:#}");
                            }
                        }
                    }
                    if failures > 0 {
                        return Err(anyhow!("failed to rebuild {failures} corpus pack(s)"));
                    }
                }
            } else if let Some(pack) = pack {
                let path = corpus.pack_path(&pack);
                if !path.is_file() {
                    return Err(anyhow!("corpus pack '{pack}' is not installed"));
                }
                let info = rebuild_corpus_pack(&path, use_mandoc)?;
                let _ = corpus.record_installed_file(&path);
                println!(
                    "Rebuilt corpus '{}' ({}) -> {} ({} pages, {} bytes)",
                    info.pack_name,
                    info.os_label,
                    info.path.display(),
                    info.page_count,
                    info.size_bytes
                );
            }
        }
    }
    Ok(())
}

fn handle_cache(action: CacheAction, cache: &LocalCache, remote_cache: &RemoteCache) -> Result<()> {
    match action {
        CacheAction::Stats => {
            let stats = cache.stats()?;
            let rstats = remote_cache.stats()?;
            println!(
                "Local cache:  {} ({} entries, {} bytes)\nRemote cache: {} ({} raw, {} parsed, {} bytes)",
                cache.dir().display(),
                stats.entry_count,
                stats.total_bytes,
                remote_cache.dir().display(),
                rstats.raw_count,
                rstats.parsed_count,
                rstats.total_bytes
            );
        }
        CacheAction::Clear => {
            let removed_local = cache.clear()?;
            let removed_remote = remote_cache.clear()?;
            println!("Cleared {removed_local} local and {removed_remote} remote cached entries");
        }
    }
    Ok(())
}
