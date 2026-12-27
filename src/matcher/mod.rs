//! Matches parsed shell segments against resolved documentation, handling flag clustering,
//! `group_id` pairing, `--` end-of-options, substitutions, wrapper unwrapping, and quirks.
//!
//! Key entry point: `match_input`. See `docs/developer/parsing-and-matching.md`.

pub mod rules;
pub mod wrappers;

use crate::builtins;
use crate::model::{
    ArgCardinality, ByteSpan, ExplainedSpan, Hint, OptionSpec, ParsedDoc, SourceProvenance,
    SpanKind,
};
use crate::parser::{
    is_env_assignment, parse_nested_command_line, strip_outer_quotes_with_offset, unquote_token,
    ParsedInput, ParsedToken, Segment, SimpleCommandSpan,
};
use crate::resolver::{ResolveContext, Resolver};
use wrappers::WrapperKind;

const MAX_RECURSION_DEPTH: u8 = 4;

/// Matches every parsed segment against resolved documentation and returns
/// the complete `Explanation` model including explicit provenance and hints.
pub fn match_input(
    parsed: &ParsedInput,
    input: &str,
    resolver: &Resolver,
    ctx: &ResolveContext,
) -> (Vec<ExplainedSpan>, Vec<Hint>) {
    let mut spans = Vec::new();
    let mut hints = Vec::new();
    let mut next_group_id = 1usize;

    match_segments(
        &parsed.segments,
        input,
        resolver,
        ctx,
        &mut spans,
        &mut hints,
        &mut next_group_id,
    );

    spans.sort_by_key(|s| (s.span.start, s.span.end));
    dedup_hints(&mut hints);
    (spans, hints)
}

fn match_segments(
    segments: &[Segment],
    full_input: &str,
    resolver: &Resolver,
    ctx: &ResolveContext,
    spans: &mut Vec<ExplainedSpan>,
    hints: &mut Vec<Hint>,
    next_group_id: &mut usize,
) {
    for seg in segments {
        match seg {
            Segment::Operator(tok) => {
                let summary = builtins::lookup_operator(&tok.text)
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("shell operator ({})", tok.text));
                spans.push(ExplainedSpan {
                    span: tok.span,
                    text: tok.text.clone(),
                    kind: SpanKind::Operator,
                    summary,
                    description: None,
                    source: SourceProvenance::ShellGrammar {
                        topic: tok.text.clone(),
                    },
                    group_id: None,
                    depth: 0,
                });
            }
            Segment::Redirection(tok) => {
                push_redirection(tok, 0, spans);
            }
            Segment::Keyword(tok) => {
                let summary = match tok.text.as_str() {
                    "(" => "start subshell execution group".to_string(),
                    ")" => "end subshell execution group".to_string(),
                    "{" => "start command brace group in current shell".to_string(),
                    "}" => "end command brace group".to_string(),
                    other => builtins::lookup_keyword(other)
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("shell keyword ({other})")),
                };
                spans.push(ExplainedSpan {
                    span: tok.span,
                    text: tok.text.clone(),
                    kind: SpanKind::Operator,
                    summary,
                    description: None,
                    source: SourceProvenance::ShellGrammar {
                        topic: "grammar".to_string(),
                    },
                    group_id: None,
                    depth: 0,
                });
            }
            Segment::Command(cmd) => {
                match_simple_command(
                    cmd,
                    full_input,
                    resolver,
                    ctx,
                    spans,
                    hints,
                    next_group_id,
                    None,
                );
            }
        }
    }
}

fn push_redirection(tok: &ParsedToken, depth: u8, spans: &mut Vec<ExplainedSpan>) {
    spans.push(ExplainedSpan {
        span: tok.span,
        text: tok.text.clone(),
        kind: SpanKind::Redirection,
        summary: builtins::explain_redirection(&tok.text),
        description: None,
        source: SourceProvenance::ShellGrammar {
            topic: "grammar".to_string(),
        },
        group_id: None,
        depth,
    });
}

#[allow(clippy::too_many_arguments)]
fn match_simple_command(
    cmd: &SimpleCommandSpan,
    full_input: &str,
    resolver: &Resolver,
    ctx: &ResolveContext,
    spans: &mut Vec<ExplainedSpan>,
    hints: &mut Vec<Hint>,
    next_group_id: &mut usize,
    find_exec_source: Option<&SourceProvenance>,
) {
    // 1. Leading env assignments (`FOO=1 cmd ...`)
    for env in &cmd.env_assignments {
        let var = env.text.split('=').next().unwrap_or(&env.text);
        spans.push(ExplainedSpan {
            span: env.span,
            text: env.text.clone(),
            kind: SpanKind::EnvAssignment,
            summary: format!("set environment variable {var} for this command"),
            description: None,
            source: SourceProvenance::ShellGrammar {
                topic: "grammar".to_string(),
            },
            group_id: None,
            depth: cmd.depth,
        });
    }

    // 2. Trailing/inline redirections belonging to this simple command
    for redir in &cmd.redirections {
        push_redirection(redir, cmd.depth, spans);
    }

    if cmd.words.is_empty() {
        return;
    }

    let cmd_word = &cmd.words[0];
    let cmd_name = unquote_token(&cmd_word.text);
    let base_name = cmd_name.rsplit('/').next().unwrap_or(cmd_name.as_str());

    // Handle `sh -c '...'` / `bash -c '...'` recursive parse of literal inner string.
    if cmd.depth < MAX_RECURSION_DEPTH
        && WrapperKind::from_command_name(base_name) == Some(WrapperKind::ShellDashC)
    {
        if let Some(c_idx) = cmd.words[1..].iter().position(|w| w.text == "-c") {
            let abs_c = 1 + c_idx;
            if abs_c + 1 < cmd.words.len() {
                let inner_tok = &cmd.words[abs_c + 1];
                let (inner_src, inner_offset) = strip_outer_quotes_with_offset(&inner_tok.text);
                if let Some(inner_segs) = parse_nested_command_line(
                    inner_src,
                    inner_tok.span.start + inner_offset,
                    cmd.depth + 1,
                ) {
                    let shell_doc = resolver.resolve_command(base_name, &[], ctx);
                    let shell_src = shell_doc
                        .as_ref()
                        .map(|d| d.provenance.clone())
                        .unwrap_or(SourceProvenance::Unmatched);
                    let shell_sum = shell_doc
                        .as_ref()
                        .map(|d| d.summary.clone())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| format!("invoke {base_name} shell interpreter"));
                    spans.push(ExplainedSpan {
                        span: cmd_word.span,
                        text: cmd_word.text.clone(),
                        kind: SpanKind::Command,
                        summary: shell_sum,
                        description: None,
                        source: shell_src.clone(),
                        group_id: None,
                        depth: cmd.depth,
                    });
                    // Match flags before `-c` and `-c` itself
                    for tok in &cmd.words[1..abs_c] {
                        spans.push(ExplainedSpan {
                            span: tok.span,
                            text: tok.text.clone(),
                            kind: SpanKind::ShortFlag,
                            summary: format!("shell option ({})", tok.text),
                            description: None,
                            source: shell_src.clone(),
                            group_id: None,
                            depth: cmd.depth,
                        });
                    }
                    spans.push(ExplainedSpan {
                        span: cmd.words[abs_c].span,
                        text: cmd.words[abs_c].text.clone(),
                        kind: SpanKind::ShortFlag,
                        summary: "read and execute commands from the following string".to_string(),
                        description: None,
                        source: shell_src,
                        group_id: None,
                        depth: cmd.depth,
                    });
                    match_segments(
                        &inner_segs,
                        full_input,
                        resolver,
                        ctx,
                        spans,
                        hints,
                        next_group_id,
                    );
                    return;
                }
            }
        }
    }

    // 3. Resolve multi-level subcommands (`git commit`, `docker compose up`, ...).
    let (doc_opt, consumed_sub_count) =
        resolver.resolve_with_subcommands(&cmd_name, &cmd.words[1..], ctx);

    let cmd_source = doc_opt
        .as_ref()
        .map(|d| d.provenance.clone())
        .unwrap_or(SourceProvenance::Unmatched);

    let cmd_span_end = if consumed_sub_count > 0 {
        cmd.words[consumed_sub_count].span.end
    } else {
        cmd_word.span.end
    };
    let cmd_span_text = ByteSpan::new(cmd_word.span.start, cmd_span_end).slice(full_input);
    let cmd_summary = doc_opt
        .as_ref()
        .map(|d| d.summary.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if matches!(cmd_source, SourceProvenance::Unmatched) {
                format!("no documentation found for '{base_name}'")
            } else {
                format!("{cmd_span_text} command")
            }
        });

    spans.push(ExplainedSpan {
        span: ByteSpan::new(cmd_word.span.start, cmd_span_end),
        text: cmd_span_text.to_string(),
        kind: if consumed_sub_count > 0 {
            SpanKind::Subcommand
        } else {
            SpanKind::Command
        },
        summary: cmd_summary,
        description: doc_opt
            .as_ref()
            .and_then(|d| (!d.summary.is_empty()).then(|| d.summary.clone())),
        source: cmd_source.clone(),
        group_id: None,
        depth: cmd.depth,
    });

    if doc_opt.is_none() {
        resolver.maybe_add_unmatched_command_hint(base_name, full_input, ctx, hints);
    }

    // 4. Match remaining arguments (handling wrappers, quirks, clustering, `--`, positionals).
    let wrapper = if cmd.depth < MAX_RECURSION_DEPTH {
        WrapperKind::from_command_name(base_name).filter(|w| *w != WrapperKind::ShellDashC)
    } else {
        None
    };

    let mut i = 1 + consumed_sub_count;
    let mut end_of_options = false;
    let mut wrapper_positionals_seen = 0usize;
    let mut unmatched_flags = Vec::new();

    while i < cmd.words.len() {
        let tok = &cmd.words[i];
        let tok_text = unquote_token(&tok.text);

        // Inside `find -exec ...`, `{}` and terminator `;`/`+` inherit `find`'s provenance.
        if let Some(find_src) = find_exec_source {
            if tok_text == "{}" {
                spans.push(ExplainedSpan {
                    span: tok.span,
                    text: tok.text.clone(),
                    kind: SpanKind::Positional,
                    summary: "replaced with matched pathname(s)".to_string(),
                    description: None,
                    source: find_src.clone(),
                    group_id: None,
                    depth: cmd.depth,
                });
                i += 1;
                continue;
            }
            if tok_text == "+" || tok_text == ";" {
                let msg = if tok_text == "+" {
                    "batch matched paths into one invocation"
                } else {
                    "terminate -exec command (run once per match)"
                };
                spans.push(ExplainedSpan {
                    span: tok.span,
                    text: tok.text.clone(),
                    kind: SpanKind::Operator,
                    summary: msg.to_string(),
                    description: None,
                    source: find_src.clone(),
                    group_id: None,
                    depth: cmd.depth,
                });
                i += 1;
                continue;
            }
        }

        // End-of-options sentinel `--`
        if !end_of_options && tok_text == "--" {
            end_of_options = true;
            spans.push(ExplainedSpan {
                span: tok.span,
                text: tok.text.clone(),
                kind: SpanKind::Operator,
                summary: "end of command options; treat remaining tokens as operands".to_string(),
                description: None,
                source: SourceProvenance::ShellGrammar {
                    topic: "grammar".to_string(),
                },
                group_id: None,
                depth: cmd.depth,
            });
            i += 1;
            continue;
        }

        // Special quirk: `find` single-dash multi-char primaries & `-exec` unwrapping
        if base_name == "find" && !end_of_options {
            if let Some((arg_count, desc)) = rules::find_primary(&tok_text) {
                let group_id = if arg_count > 0 && i + 1 < cmd.words.len() {
                    let g = *next_group_id;
                    *next_group_id += 1;
                    Some(g)
                } else {
                    None
                };
                let src = doc_opt
                    .as_ref()
                    .and_then(|d| {
                        d.find_short_option(&tok_text)
                            .or_else(|| d.find_long_option(&tok_text))
                            .map(|_| d.provenance.clone())
                    })
                    .unwrap_or_else(|| cmd_source.clone());
                spans.push(ExplainedSpan {
                    span: tok.span,
                    text: tok.text.clone(),
                    kind: SpanKind::LongFlag,
                    summary: desc.to_string(),
                    description: None,
                    source: src.clone(),
                    group_id,
                    depth: cmd.depth,
                });
                if arg_count > 0 && i + 1 < cmd.words.len() {
                    let arg = &cmd.words[i + 1];
                    spans.push(ExplainedSpan {
                        span: arg.span,
                        text: arg.text.clone(),
                        kind: SpanKind::FlagArgument,
                        summary: format!("argument for {tok_text}"),
                        description: None,
                        source: src,
                        group_id,
                        depth: cmd.depth,
                    });
                    i += 2;
                    continue;
                }
                i += 1;
                if rules::is_find_exec_trigger(&tok_text) && cmd.depth < MAX_RECURSION_DEPTH {
                    // Slice inner command up to `;` or `+` (inclusive)
                    let mut end = i;
                    while end < cmd.words.len() {
                        let w = unquote_token(&cmd.words[end].text);
                        if w == ";" || w == "+" {
                            end += 1;
                            break;
                        }
                        end += 1;
                    }
                    if end > i {
                        let inner = SimpleCommandSpan {
                            env_assignments: vec![],
                            words: cmd.words[i..end].to_vec(),
                            redirections: vec![],
                            depth: cmd.depth + 1,
                        };
                        match_simple_command(
                            &inner,
                            full_input,
                            resolver,
                            ctx,
                            spans,
                            hints,
                            next_group_id,
                            Some(&cmd_source),
                        );
                        i = end;
                    }
                }
                continue;
            }
        }

        // Special quirk: `dd` key=value operands
        if base_name == "dd" {
            if let Some(desc) = rules::dd_operand(&tok_text) {
                spans.push(ExplainedSpan {
                    span: tok.span,
                    text: tok.text.clone(),
                    kind: SpanKind::LongFlag,
                    summary: desc,
                    description: None,
                    source: cmd_source.clone(),
                    group_id: None,
                    depth: cmd.depth,
                });
                i += 1;
                continue;
            }
        }

        // Wrapper unwrapping: first non-flag token (after mandatory wrapper positionals) starts inner command.
        if let Some(wk) = wrapper {
            let is_env_assign = wk == WrapperKind::Env && is_env_assignment(&tok_text);
            if is_env_assign {
                let var = tok_text.split('=').next().unwrap_or(&tok_text);
                spans.push(ExplainedSpan {
                    span: tok.span,
                    text: tok.text.clone(),
                    kind: SpanKind::EnvAssignment,
                    summary: format!("set environment variable {var} for wrapped command"),
                    description: None,
                    source: cmd_source.clone(),
                    group_id: None,
                    depth: cmd.depth,
                });
                i += 1;
                continue;
            }

            if end_of_options || (!tok_text.starts_with('-') || tok_text == "-") {
                if wrapper_positionals_seen < wk.leading_positionals() {
                    wrapper_positionals_seen += 1;
                    spans.push(ExplainedSpan {
                        span: tok.span,
                        text: tok.text.clone(),
                        kind: SpanKind::Positional,
                        summary: format!("{base_name} argument ({tok_text})"),
                        description: None,
                        source: cmd_source.clone(),
                        group_id: None,
                        depth: cmd.depth,
                    });
                    i += 1;
                    continue;
                }
                // Recursively match the wrapped command!
                let inner = SimpleCommandSpan {
                    env_assignments: vec![],
                    words: cmd.words[i..].to_vec(),
                    redirections: vec![],
                    depth: cmd.depth + 1,
                };
                match_simple_command(
                    &inner,
                    full_input,
                    resolver,
                    ctx,
                    spans,
                    hints,
                    next_group_id,
                    find_exec_source,
                );
                return;
            }
        }

        // Special quirk: legacy un-dashed `tar xzf app.tgz`
        if base_name == "tar" && i == 1 && rules::is_legacy_tar_flags(&tok_text) {
            i = match_short_cluster(
                tok,
                0,
                &tok_text,
                &cmd.words,
                i,
                doc_opt.as_ref(),
                &cmd_source,
                wrapper,
                spans,
                next_group_id,
                &mut unmatched_flags,
                cmd.depth,
            );
            continue;
        }

        // Special quirk: BSD un-dashed `ps aux`
        if base_name == "ps" && i == 1 && rules::is_legacy_ps_flags(&tok_text) {
            i = match_short_cluster(
                tok,
                0,
                &tok_text,
                &cmd.words,
                i,
                doc_opt.as_ref(),
                &cmd_source,
                wrapper,
                spans,
                next_group_id,
                &mut unmatched_flags,
                cmd.depth,
            );
            continue;
        }

        // Special quirk: `chmod` symbolic/octal mode
        if base_name == "chmod" && !tok_text.starts_with('-') {
            if let Some(desc) = rules::chmod_mode(&tok_text) {
                spans.push(ExplainedSpan {
                    span: tok.span,
                    text: tok.text.clone(),
                    kind: SpanKind::Positional,
                    summary: desc,
                    description: None,
                    source: cmd_source.clone(),
                    group_id: None,
                    depth: cmd.depth,
                });
                i += 1;
                continue;
            }
        }

        // Long flag (`--flag` or `--flag=value`)
        if !end_of_options && tok_text.starts_with("--") && tok_text.len() > 2 {
            let (flag_name, inline_val) = match tok_text.split_once('=') {
                Some((f, v)) => (f, Some(v)),
                None => (tok_text.as_str(), None),
            };
            let spec = doc_opt.as_ref().and_then(|d| d.find_long_option(flag_name));
            let wrapper_takes_arg = wrapper
                .map(|w| w.flag_takes_arg(flag_name))
                .unwrap_or(false);
            let takes_sep_arg = inline_val.is_none()
                && (wrapper_takes_arg
                    || spec
                        .map(|s| s.arg_cardinality == ArgCardinality::Required)
                        .unwrap_or(false));

            if let Some(spec) = spec {
                let group_id = if takes_sep_arg && i + 1 < cmd.words.len() {
                    let g = *next_group_id;
                    *next_group_id += 1;
                    Some(g)
                } else {
                    None
                };
                spans.push(ExplainedSpan {
                    span: tok.span,
                    text: tok.text.clone(),
                    kind: SpanKind::LongFlag,
                    summary: decorate_arg_summary(spec, inline_val),
                    description: Some(spec.description.clone()),
                    source: cmd_source.clone(),
                    group_id,
                    depth: cmd.depth,
                });
                if takes_sep_arg && i + 1 < cmd.words.len() {
                    let arg = &cmd.words[i + 1];
                    spans.push(ExplainedSpan {
                        span: arg.span,
                        text: arg.text.clone(),
                        kind: SpanKind::FlagArgument,
                        summary: format!("argument for {flag_name}"),
                        description: None,
                        source: cmd_source.clone(),
                        group_id,
                        depth: cmd.depth,
                    });
                    i += 2;
                    continue;
                }
            } else {
                unmatched_flags.push(flag_name.to_string());
                spans.push(ExplainedSpan {
                    span: tok.span,
                    text: tok.text.clone(),
                    kind: SpanKind::Unmatched,
                    summary: format!("unknown option '{flag_name}'"),
                    description: None,
                    source: SourceProvenance::Unmatched,
                    group_id: None,
                    depth: cmd.depth,
                });
            }
            i += 1;
            continue;
        }

        // Short flag or short flag cluster (`-x`, `-xzf app.tgz`, `-C/opt`)
        if !end_of_options && tok_text.starts_with('-') && tok_text.len() >= 2 {
            let chars_str = &tok_text[1..];
            i = match_short_cluster(
                tok,
                1,
                chars_str,
                &cmd.words,
                i,
                doc_opt.as_ref(),
                &cmd_source,
                wrapper,
                spans,
                next_group_id,
                &mut unmatched_flags,
                cmd.depth,
            );
            continue;
        }

        // Regular positional argument (or command/process substitution)
        if let Some(sub_desc) = describe_substitution(&tok.text) {
            spans.push(ExplainedSpan {
                span: tok.span,
                text: tok.text.clone(),
                kind: SpanKind::Substitution,
                summary: sub_desc,
                description: None,
                source: SourceProvenance::ShellGrammar {
                    topic: "grammar".to_string(),
                },
                group_id: None,
                depth: cmd.depth,
            });
            i += 1;
            continue;
        }

        let pos_summary = if let Some(ref doc) = doc_opt {
            if !doc.name.is_empty() {
                format!("operand ({tok_text}) for {}", doc.name)
            } else {
                format!("operand ({tok_text})")
            }
        } else {
            format!("argument ({tok_text})")
        };
        spans.push(ExplainedSpan {
            span: tok.span,
            text: tok.text.clone(),
            kind: SpanKind::Positional,
            summary: pos_summary,
            description: None,
            source: cmd_source.clone(),
            group_id: None,
            depth: cmd.depth,
        });
        i += 1;
    }

    // Check for OS-mismatch or shell-mismatch hints if some flags were unmatched.
    if let Some(ref doc) = doc_opt {
        if !unmatched_flags.is_empty() {
            if doc.provenance.is_local_doc() {
                resolver.maybe_add_os_mismatch_hints(
                    base_name,
                    &doc.provenance,
                    &unmatched_flags,
                    full_input,
                    ctx,
                    hints,
                );
            } else if matches!(doc.provenance, SourceProvenance::ShellBuiltin { .. }) {
                resolver.maybe_add_shell_mismatch_hints(
                    base_name,
                    &doc.provenance,
                    &unmatched_flags,
                    full_input,
                    ctx,
                    hints,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn match_short_cluster(
    tok: &ParsedToken,
    prefix_offset: usize,
    cluster: &str,
    words: &[ParsedToken],
    word_idx: usize,
    doc: Option<&ParsedDoc>,
    cmd_source: &SourceProvenance,
    wrapper: Option<WrapperKind>,
    spans: &mut Vec<ExplainedSpan>,
    next_group_id: &mut usize,
    unmatched_flags: &mut Vec<String>,
    depth: u8,
) -> usize {
    let chars: Vec<(usize, char)> = cluster.char_indices().collect();
    let single_flag_tok = chars.len() == 1 && prefix_offset == 1;

    for (ci, &(rel_byte, ch)) in chars.iter().enumerate() {
        let flag_key = format!("-{ch}");
        let is_last = ci + 1 == chars.len();
        let spec = doc.and_then(|d| d.find_short_option(&flag_key));
        let wrapper_takes_arg = wrapper
            .map(|w| w.flag_takes_arg(&flag_key))
            .unwrap_or(false);

        let needs_arg = wrapper_takes_arg
            || spec
                .map(|s| s.arg_cardinality == ArgCardinality::Required)
                .unwrap_or(false);

        // Byte span for this flag character (include leading `-` when single flag `-C`).
        let f_start = if single_flag_tok {
            tok.span.start
        } else {
            tok.span.start + prefix_offset + rel_byte
        };
        let f_end = tok.span.start + prefix_offset + rel_byte + ch.len_utf8();

        if let Some(spec) = spec {
            if needs_arg && !is_last {
                // Attached value in same token, e.g. `-C/opt`
                let val_start = f_end;
                let val_end = tok.span.end;
                let val_text = &cluster[rel_byte + ch.len_utf8()..];
                let gid = *next_group_id;
                *next_group_id += 1;
                spans.push(ExplainedSpan {
                    span: ByteSpan::new(f_start, f_end),
                    text: if single_flag_tok {
                        format!("-{ch}")
                    } else {
                        ch.to_string()
                    },
                    kind: SpanKind::ShortFlag,
                    summary: decorate_arg_summary(spec, Some(val_text)),
                    description: Some(spec.description.clone()),
                    source: cmd_source.clone(),
                    group_id: Some(gid),
                    depth,
                });
                spans.push(ExplainedSpan {
                    span: ByteSpan::new(val_start, val_end),
                    text: val_text.to_string(),
                    kind: SpanKind::FlagArgument,
                    summary: format!("argument for {flag_key}"),
                    description: None,
                    source: cmd_source.clone(),
                    group_id: Some(gid),
                    depth,
                });
                return word_idx + 1;
            }

            if needs_arg && is_last && word_idx + 1 < words.len() {
                // Separate argument token, e.g. `-f app.tgz` or `-C /opt`
                let arg = &words[word_idx + 1];
                let arg_unq = unquote_token(&arg.text);
                let gid = *next_group_id;
                *next_group_id += 1;
                spans.push(ExplainedSpan {
                    span: ByteSpan::new(f_start, f_end),
                    text: if single_flag_tok {
                        format!("-{ch}")
                    } else {
                        ch.to_string()
                    },
                    kind: SpanKind::ShortFlag,
                    summary: decorate_arg_summary(spec, Some(&arg_unq)),
                    description: Some(spec.description.clone()),
                    source: cmd_source.clone(),
                    group_id: Some(gid),
                    depth,
                });
                spans.push(ExplainedSpan {
                    span: arg.span,
                    text: arg.text.clone(),
                    kind: SpanKind::FlagArgument,
                    summary: format!("argument for {flag_key}"),
                    description: None,
                    source: cmd_source.clone(),
                    group_id: Some(gid),
                    depth,
                });
                return word_idx + 2;
            }

            spans.push(ExplainedSpan {
                span: ByteSpan::new(f_start, f_end),
                text: if single_flag_tok {
                    format!("-{ch}")
                } else {
                    ch.to_string()
                },
                kind: SpanKind::ShortFlag,
                summary: spec.summary.clone(),
                description: Some(spec.description.clone()),
                source: cmd_source.clone(),
                group_id: None,
                depth,
            });
        } else {
            unmatched_flags.push(flag_key.clone());
            spans.push(ExplainedSpan {
                span: ByteSpan::new(f_start, f_end),
                text: if single_flag_tok {
                    format!("-{ch}")
                } else {
                    ch.to_string()
                },
                kind: SpanKind::Unmatched,
                summary: format!("unknown flag '{flag_key}'"),
                description: None,
                source: SourceProvenance::Unmatched,
                group_id: None,
                depth,
            });
        }
    }

    word_idx + 1
}

fn decorate_arg_summary(spec: &OptionSpec, value: Option<&str>) -> String {
    match value {
        Some(v) if !v.is_empty() && !spec.summary.contains(v) => {
            format!("{} ({v})", spec.summary)
        }
        _ => spec.summary.clone(),
    }
}

fn describe_substitution(raw: &str) -> Option<String> {
    if let Some(inner) = raw.strip_prefix("$(").and_then(|s| s.strip_suffix(')')) {
        return Some(format!(
            "command substitution: runs '{inner}' and inserts stdout"
        ));
    }
    if let Some(inner) = raw.strip_prefix("<(").and_then(|s| s.strip_suffix(')')) {
        return Some(format!(
            "process substitution: runs '{inner}' and passes its stdout as a readable file"
        ));
    }
    if let Some(inner) = raw.strip_prefix(">(").and_then(|s| s.strip_suffix(')')) {
        return Some(format!(
            "process substitution: passes a writable file connected to stdin of '{inner}'"
        ));
    }
    if raw.len() >= 2 && raw.starts_with('`') && raw.ends_with('`') {
        let inner = &raw[1..raw.len() - 1];
        return Some(format!(
            "command substitution: runs '{inner}' and inserts stdout"
        ));
    }
    None
}

fn dedup_hints(hints: &mut Vec<Hint>) {
    let mut seen = Vec::new();
    hints.retain(|h| {
        let key = (h.code.clone(), h.message.clone());
        if seen.contains(&key) {
            false
        } else {
            seen.push(key);
            true
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extractor::help::HelpFallbackPolicy;
    use crate::parser::parse_command_line;
    use crate::remote::RemoteCache;
    use crate::resolver::SourceMode;
    use crate::storage::corpus::CorpusManager;
    use crate::storage::local_cache::LocalCache;

    #[test]
    fn matches_command_and_process_substitutions() {
        let tmp = tempfile::tempdir().unwrap();
        let resolver = Resolver::new(
            LocalCache::new(tmp.path().join("cache")),
            RemoteCache::new(tmp.path().join("remote")),
            CorpusManager::new(tmp.path().join("corpora")),
        );
        let ctx = ResolveContext {
            source_mode: SourceMode::Local,
            pinned_corpus: None,
            corpus_order: vec![],
            help_policy: HelpFallbackPolicy::Never,
            use_cache: false,
            os_label: "TestOS".to_string(),
            target_os: None,
            host_os: None,
            offline: true,
            shell: builtins::ShellDialect::Posix,
        };

        let input = "echo $(date -u)";
        let parsed = parse_command_line(input).unwrap();
        let (spans, _) = match_input(&parsed, input, &resolver, &ctx);
        let sub = spans.iter().find(|s| s.text == "$(date -u)").unwrap();
        assert_eq!(sub.kind, SpanKind::Substitution);
        assert!(matches!(sub.source, SourceProvenance::ShellGrammar { .. }));
        assert!(sub.summary.contains("date -u"));

        let input2 = "diff <(ls a) <(ls b)";
        let parsed2 = parse_command_line(input2).unwrap();
        let (spans2, _) = match_input(&parsed2, input2, &resolver, &ctx);
        let psubs: Vec<_> = spans2
            .iter()
            .filter(|s| s.kind == SpanKind::Substitution)
            .collect();
        assert_eq!(psubs.len(), 2);
        assert!(psubs[0].summary.contains("process substitution"));
        assert!(psubs[0].summary.contains("ls a"));
        assert!(psubs[1].summary.contains("ls b"));
    }
}
