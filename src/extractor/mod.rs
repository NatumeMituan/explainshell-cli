//! Manpage decompression (`.gz`, `.xz`, `.zst`), `.so` redirect resolution, backend dispatch
//! (`mandoc` with pure-Rust `roff` fallback), and structured option/subcommand extraction.
//!
//! Key entry points: `extract_manpage_file`, `extract_manpage_from_source`, and
//! `parse_rendered_manpage`. See `docs/developer/resolution-and-extraction.md`.

pub mod help;
pub mod mandoc;
pub mod roff;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{anyhow, Context, Result};
use flate2::read::GzDecoder;
use regex::Regex;
use xz2::read::XzDecoder;

use crate::model::{
    ArgCardinality, OptionSpec, ParsedDoc, SourceProvenance, SubcommandSpec, EXTRACTOR_FINGERPRINT,
};

const MAX_SO_DEPTH: usize = 4;

/// Reads a manpage file, decompressing `.gz`, `.xz`, or `.zst` transparently and
/// following `.so` pointer redirects up to `MAX_SO_DEPTH`.
pub fn read_manpage_source(path: &Path) -> Result<(String, PathBuf)> {
    let mut visited = HashSet::new();
    let mut current = path.to_path_buf();
    for _ in 0..=MAX_SO_DEPTH {
        let canonical = current.canonicalize().unwrap_or_else(|_| current.clone());
        if !visited.insert(canonical) {
            return Err(anyhow!(
                "detected .so redirect cycle at {}",
                current.display()
            ));
        }
        let raw_bytes = fs::read(&current)
            .with_context(|| format!("failed to read manpage {}", current.display()))?;
        let text = decompress_if_needed(&current, &raw_bytes)?;
        if let Some(target_rel) = detect_so_redirect(&text) {
            if let Some(resolved) = resolve_so_target(&current, &target_rel) {
                current = resolved;
                continue;
            }
        }
        return Ok((text, current));
    }
    Err(anyhow!(
        "exceeded max .so redirect depth from {}",
        path.display()
    ))
}

/// Decompresses raw bytes according to magic bytes or file extension.
pub fn decompress_if_needed(path: &Path, raw: &[u8]) -> Result<String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let is_gz = ext == "gz" || (raw.len() >= 2 && raw[0] == 0x1f && raw[1] == 0x8b);
    let is_xz = ext == "xz" || (raw.len() >= 6 && raw[..6] == [0xfd, b'7', b'z', b'X', b'Z', 0x00]);
    let is_zst = ext == "zst" || (raw.len() >= 4 && raw[..4] == [0x28, 0xb5, 0x2f, 0xfd]);

    let decoded = if is_gz {
        let mut decoder = GzDecoder::new(raw);
        let mut out = Vec::new();
        decoder
            .read_to_end(&mut out)
            .with_context(|| format!("failed to gzip-decompress {}", path.display()))?;
        out
    } else if is_xz {
        let mut decoder = XzDecoder::new(raw);
        let mut out = Vec::new();
        decoder
            .read_to_end(&mut out)
            .with_context(|| format!("failed to xz-decompress {}", path.display()))?;
        out
    } else if is_zst {
        zstd::decode_all(raw)
            .with_context(|| format!("failed to zstd-decompress {}", path.display()))?
    } else {
        raw.to_vec()
    };

    Ok(String::from_utf8_lossy(&decoded).into_owned())
}

/// Detects a manpage consisting purely of a `.so` redirect directive.
pub fn detect_so_redirect(text: &str) -> Option<String> {
    let mut non_comment_lines = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with(".\\\"") && !l.starts_with("'\\\""));
    let first = non_comment_lines.next()?;
    let target = first.strip_prefix(".so")?.trim();
    if target.is_empty() {
        return None;
    }
    // Only treat as a pure redirect when there is no real body after `.so`.
    if non_comment_lines.next().is_some() {
        return None;
    }
    Some(target.to_string())
}

fn resolve_so_target(current: &Path, target_rel: &str) -> Option<PathBuf> {
    // Typical layout: /usr/share/man/man1/egrep.1.gz with `.so man1/grep.1`
    let parent = current.parent()?; // .../man1
    let man_root = parent.parent()?; // .../man
    let candidates = [
        man_root.join(target_rel),
        man_root.join(format!("{target_rel}.gz")),
        man_root.join(format!("{target_rel}.xz")),
        man_root.join(format!("{target_rel}.zst")),
        parent.join(target_rel),
        parent.join(format!("{target_rel}.gz")),
    ];
    candidates.into_iter().find(|p| p.is_file())
}

/// Extracts a `ParsedDoc` from raw roff source text.
///
/// When `prefer_mandoc` is true and `mandoc` is available on the system, it is
/// used to render clean plain text prior to structural extraction; otherwise the
/// pure-Rust roff fallback runs.
pub fn extract_manpage_from_source(
    source_text: &str,
    fallback_name: &str,
    section: Option<u8>,
    provenance: SourceProvenance,
    prefer_mandoc: bool,
) -> ParsedDoc {
    let rendered = if prefer_mandoc {
        mandoc::render_with_mandoc(source_text).unwrap_or_else(|| roff::render_roff(source_text))
    } else {
        roff::render_roff(source_text)
    };
    let mut doc = parse_rendered_manpage(&rendered, fallback_name, section, provenance);
    // If mandoc yielded zero options (rare edge case), try pure-Rust roff as well.
    if prefer_mandoc && doc.options.is_empty() {
        let roff_rendered = roff::render_roff(source_text);
        let roff_doc = parse_rendered_manpage(
            &roff_rendered,
            fallback_name,
            section,
            doc.provenance.clone(),
        );
        if !roff_doc.options.is_empty() {
            doc.options = roff_doc.options;
        }
        if doc.summary.is_empty() {
            doc.summary = roff_doc.summary;
        }
        if doc.aliases.is_empty() {
            doc.aliases = roff_doc.aliases;
        }
    }
    doc
}

/// Extracts a `ParsedDoc` directly from a manpage file path.
pub fn extract_manpage_file(
    path: &Path,
    fallback_name: &str,
    section: Option<u8>,
    provenance: SourceProvenance,
    prefer_mandoc: bool,
) -> Result<(ParsedDoc, PathBuf)> {
    let (source_text, resolved_path) = read_manpage_source(path)?;
    let doc = extract_manpage_from_source(
        &source_text,
        fallback_name,
        section,
        provenance,
        prefer_mandoc,
    );
    Ok((doc, resolved_path))
}

/// Parses clean plain text (output of `mandoc -T ascii` or `roff::render_roff`)
/// into a normalized `ParsedDoc`.
pub fn parse_rendered_manpage(
    rendered: &str,
    fallback_name: &str,
    section: Option<u8>,
    provenance: SourceProvenance,
) -> ParsedDoc {
    let cleaned = strip_overstrikes(rendered);
    let sections = split_sections(&cleaned);

    let (parsed_name, aliases, summary) = parse_name_section(
        sections.get("NAME").map(String::as_str).unwrap_or(""),
        fallback_name,
    );
    let synopsis = sections
        .get("SYNOPSIS")
        .map(|s| normalize_whitespace(s))
        .filter(|s| !s.is_empty());

    let synopsis_arity = synopsis
        .as_deref()
        .map(infer_synopsis_arity)
        .unwrap_or_default();

    let mut options: Vec<OptionSpec> = Vec::new();
    let priority_keys = [
        "OPTIONS",
        "COMMAND OPTIONS",
        "GENERAL OPTIONS",
        "FLAGS",
        "PRIMARIES",
        "COMMANDS",
        "DESCRIPTION",
    ];
    for key in priority_keys {
        if let Some(body) = sections.get(key) {
            let parsed = parse_options_block(body, &synopsis_arity);
            merge_options(&mut options, parsed);
        }
    }
    // Also scan categorized option/flag sections (e.g. systemd's `FILTERING OPTIONS`,
    // `OUTPUT OPTIONS`, `SOURCE OPTIONS`, Cobra's `OPTIONS INHERITED FROM PARENT COMMANDS`,
    // or iptables' `TABLES`).
    let mut extra_keys: Vec<&String> = sections
        .keys()
        .filter(|k| {
            !priority_keys.contains(&k.as_str())
                && (k.ends_with(" OPTIONS")
                    || k.ends_with(" FLAGS")
                    || k.starts_with("OPTIONS ")
                    || k.starts_with("FLAGS ")
                    || *k == "TABLES")
        })
        .collect();
    extra_keys.sort();
    for key in extra_keys {
        if let Some(body) = sections.get(key) {
            let parsed = parse_options_block(body, &synopsis_arity);
            merge_options(&mut options, parsed);
        }
    }

    let mut subcommands: Vec<SubcommandSpec> = Vec::new();
    for key in [
        "COMMANDS",
        "SUBCOMMANDS",
        "PORCELAIN COMMANDS",
        "MAIN PORCELAIN COMMANDS",
    ] {
        if let Some(body) = sections.get(key) {
            for sub in parse_subcommands_block(body) {
                if !subcommands.iter().any(|s| s.name == sub.name) {
                    subcommands.push(sub);
                }
            }
        }
    }

    // Apply any subcommand links for git-style hyphenated docs if not already set.
    let final_summary = if summary.is_empty() {
        sections
            .get("DESCRIPTION")
            .map(|d| make_summary(d))
            .unwrap_or_default()
    } else {
        summary
    };

    ParsedDoc {
        name: if parsed_name.is_empty() {
            fallback_name.to_string()
        } else {
            parsed_name
        },
        section,
        aliases,
        summary: final_summary,
        synopsis,
        options,
        subcommands,
        provenance,
        extractor_version: EXTRACTOR_FINGERPRINT.to_string(),
    }
}

/// Strips TTY backspace overstrikes emitted by `mandoc`/`nroff` (`a\x08a`, `_\x08a`).
pub fn strip_overstrikes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if i + 1 < chars.len() && chars[i + 1] == '\u{0008}' {
            // Skip both the overwritten char and backspace, keeping the final glyph.
            i += 2;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn split_sections(text: &str) -> HashMap<String, String> {
    let mut sections: HashMap<String, String> = HashMap::new();
    let mut current: Option<String> = None;
    let mut buf = String::new();

    for line in text.lines() {
        if is_section_header(line) {
            if let Some(prev) = current.take() {
                sections
                    .entry(prev)
                    .and_modify(|e| {
                        e.push('\n');
                        e.push_str(&buf);
                    })
                    .or_insert_with(|| std::mem::take(&mut buf));
                buf.clear();
            }
            let header = line.trim().trim_end_matches(':').to_ascii_uppercase();
            current = Some(header);
        } else if current.is_some() {
            buf.push_str(line);
            buf.push('\n');
        }
    }

    if let Some(prev) = current {
        sections
            .entry(prev)
            .and_modify(|e| {
                e.push('\n');
                e.push_str(&buf);
            })
            .or_insert(buf);
    }

    sections
}

fn is_section_header(line: &str) -> bool {
    if line.is_empty() || line.starts_with(' ') || line.starts_with('\t') {
        return false;
    }
    let trimmed = line.trim();
    if trimmed.len() < 2 || trimmed.len() > 64 {
        return false;
    }
    // Exclude running headers/footers like `TAR(1)   General Commands Manual   TAR(1)`
    if trimmed.contains("   ") {
        return false;
    }
    let has_alpha = trimmed.chars().any(|c| c.is_ascii_alphabetic());
    has_alpha
        && trimmed
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || " -_/&():".contains(c))
}

fn parse_name_section(body: &str, fallback: &str) -> (String, Vec<String>, String) {
    let joined = normalize_whitespace(body);
    if joined.is_empty() {
        return (fallback.to_string(), vec![], String::new());
    }
    // Patterns: "tar — manipulate tape archives", "egrep, fgrep -- print lines..."
    let split = joined
        .split_once(" — ")
        .or_else(|| joined.split_once(" -- "))
        .or_else(|| joined.split_once(" - "))
        .or_else(|| joined.split_once(" – "));

    let (lhs, rhs) = match split {
        Some((l, r)) => (l.trim(), r.trim()),
        None => (fallback, joined.as_str()),
    };

    let names: Vec<String> = lhs
        .split(',')
        .map(|s| s.trim().split('(').next().unwrap_or("").trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    let canonical = names
        .first()
        .cloned()
        .unwrap_or_else(|| fallback.to_string());
    let aliases: Vec<String> = names.into_iter().skip(1).collect();
    let summary = make_summary(rhs);
    (canonical, aliases, summary)
}

fn infer_synopsis_arity(synopsis: &str) -> HashMap<String, ArgCardinality> {
    static RE_REQ: OnceLock<Regex> = OnceLock::new();
    let re = RE_REQ.get_or_init(|| {
        Regex::new(r"(-[A-Za-z0-9])\s+(?:[A-Z_][A-Z0-9_-]*|<[^>]+>|[a-z][a-z_-]{2,})")
            .expect("valid synopsis regex")
    });
    let mut map = HashMap::new();
    for cap in re.captures_iter(synopsis) {
        if let Some(flag) = cap.get(1) {
            let f = flag.as_str();
            // Avoid mistaking trailing prose words if any.
            let whole = cap.get(0).map(|m| m.as_str()).unwrap_or("");
            let arg_part = whole[f.len()..].trim();
            if !matches!(
                arg_part,
                "and" | "or" | "the" | "for" | "with" | "from" | "to"
            ) {
                map.insert(f.to_string(), ArgCardinality::Required);
            }
        }
    }
    map
}

pub fn parse_options_block(
    body: &str,
    synopsis_arity: &HashMap<String, ArgCardinality>,
) -> Vec<OptionSpec> {
    let lines: Vec<&str> = body.lines().collect();
    let mut specs: Vec<OptionSpec> = Vec::new();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        let indent = leading_spaces(line);
        let trimmed = line.trim();

        if trimmed.is_empty() || !trimmed.starts_with('-') {
            i += 1;
            continue;
        }

        // Case 1: Inline option + description (two-column format, or single-space
        // `.TP` output from `mandoc` when the flag tag is 6 chars wide).
        let inline_opt = split_two_column_option(trimmed)
            .and_then(|(header, desc)| {
                parse_option_header(header, synopsis_arity).map(|spec| (spec, desc))
            })
            .or_else(|| {
                split_single_space_tp_option(trimmed, indent, lines.get(i + 1).copied()).and_then(
                    |(header, desc)| {
                        parse_option_header(header, synopsis_arity).map(|spec| (spec, desc))
                    },
                )
            });
        if let Some((mut spec, inline_desc)) = inline_opt {
            let mut desc_lines = vec![inline_desc.to_string()];
            i += 1;
            while i < lines.len() {
                let next = lines[i];
                let next_trim = next.trim();
                if next_trim.is_empty() {
                    break;
                }
                let next_indent = leading_spaces(next);
                if next_indent > indent + 2 && !looks_like_option_start(next_trim) {
                    desc_lines.push(next_trim.to_string());
                    i += 1;
                } else {
                    break;
                }
            }
            let full = normalize_whitespace(&desc_lines.join(" "));
            spec.summary = make_summary(&full);
            spec.description = full;
            if !spec.summary.is_empty() {
                specs.push(spec);
            }
            continue;
        }

        // Case 2: Indented paragraph format (classic man/mandoc `.TP` / `.It Fl`)
        if let Some(mut spec) = parse_option_header(trimmed, synopsis_arity) {
            let mut desc_lines: Vec<String> = Vec::new();
            let mut j = i + 1;
            // Allow blank lines before the indented body, stopping if another option header appears.
            while j < lines.len() && lines[j].trim().is_empty() {
                j += 1;
            }
            let body_indent = if j < lines.len() {
                leading_spaces(lines[j])
            } else {
                0
            };
            if body_indent > indent {
                let mut blank_run = 0usize;
                while j < lines.len() {
                    let next = lines[j];
                    let next_trim = next.trim();
                    if next_trim.is_empty() {
                        blank_run += 1;
                        if blank_run >= 1 && !desc_lines.is_empty() {
                            // Peek ahead: only continue if next non-empty line is still body-indented
                            // and not starting a new option header.
                            let mut k = j + 1;
                            while k < lines.len() && lines[k].trim().is_empty() {
                                k += 1;
                            }
                            if k < lines.len()
                                && leading_spaces(lines[k]) >= body_indent
                                && !looks_like_option_start(lines[k].trim())
                            {
                                desc_lines.push("\n".to_string());
                                j = k;
                                blank_run = 0;
                                continue;
                            }
                            break;
                        }
                        j += 1;
                        continue;
                    }
                    blank_run = 0;
                    let next_indent = leading_spaces(next);
                    if next_indent >= body_indent {
                        desc_lines.push(next_trim.to_string());
                        j += 1;
                    } else {
                        break;
                    }
                }
                let joined = join_description_lines(&desc_lines);
                if !joined.is_empty() {
                    spec.summary = make_summary(&joined);
                    spec.description = joined;
                    specs.push(spec);
                    i = j;
                    continue;
                }
            }
        }

        i += 1;
    }

    specs
}

pub fn parse_subcommands_block(body: &str) -> Vec<SubcommandSpec> {
    static RE_SUB: OnceLock<Regex> = OnceLock::new();
    let re = RE_SUB.get_or_init(|| {
        Regex::new(r"^([a-z][a-z0-9_-]{1,30})(?:\s{2,}|\t+)(.+)$").expect("valid subcommand regex")
    });
    let mut out = Vec::new();
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('-') {
            continue;
        }
        if let Some(cap) = re.captures(trimmed) {
            let name = cap[1].to_string();
            let desc = normalize_whitespace(&cap[2]);
            if !desc.is_empty()
                && !matches!(name.as_str(), "usage" | "options" | "commands" | "flags")
            {
                out.push(SubcommandSpec {
                    name,
                    summary: make_summary(&desc),
                    doc_ref: None,
                });
            }
        }
    }
    out
}

fn split_single_space_tp_option<'a>(
    trimmed: &'a str,
    indent: usize,
    next_line: Option<&str>,
) -> Option<(&'a str, &'a str)> {
    let (flag_tok, rest) = trimmed.split_once(' ')?;
    if !record_flag_ok(flag_tok) {
        return None;
    }
    let inline_desc = rest.trim_start();
    if inline_desc.is_empty() {
        return None;
    }
    if inline_desc.starts_with(['-', ',', '|', '[', '(']) || inline_desc.starts_with("or ") {
        return None;
    }
    let first_word = inline_desc.split_whitespace().next()?;
    if first_word.ends_with(',') {
        return None;
    }
    if inline_desc.split_whitespace().count() < 2 {
        return None;
    }

    // Signal A: wrapped `.TP` continuation aligned exactly under `inline_desc`.
    let wrapped_tp = next_line.is_some_and(|nl| {
        !nl.trim().is_empty() && leading_spaces(nl) == indent + flag_tok.len() + 1
    });
    // Signal B: unwrapped single-line `.TP` item ending at EOF, blank line, or next option.
    let single_line_tp = next_line.is_none_or(|nl| {
        let nt = nl.trim();
        nt.is_empty() || looks_like_option_start(nt)
    }) && inline_desc
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_uppercase() || c.is_ascii_digit());

    if wrapped_tp || single_line_tp {
        Some((flag_tok, inline_desc))
    } else {
        None
    }
}

fn split_two_column_option(trimmed: &str) -> Option<(&str, &str)> {
    static RE_TWO_COL: OnceLock<Regex> = OnceLock::new();
    let re = RE_TWO_COL
        .get_or_init(|| Regex::new(r"^(.+?)(?:\s{2,}|\t+)(.+)$").expect("valid two-col regex"));
    let cap = re.captures(trimmed)?;
    let lhs = cap.get(1)?.as_str().trim();
    let rhs = cap.get(2)?.as_str().trim();
    if lhs.len() > 56 || rhs.is_empty() {
        return None;
    }
    if !lhs.starts_with('-') {
        return None;
    }
    Some((lhs, rhs))
}

fn looks_like_option_start(trimmed: &str) -> bool {
    if !trimmed.starts_with('-') {
        return false;
    }
    if let Some(rest) = trimmed.strip_prefix("--") {
        return rest
            .chars()
            .next()
            .map(|c| c.is_ascii_alphanumeric())
            .unwrap_or(false);
    }
    if let Some(rest) = trimmed.strip_prefix('-') {
        let first = rest.chars().next();
        matches!(first, Some(c) if c.is_ascii_alphanumeric() || c == '?')
            && rest
                .chars()
                .nth(1)
                .map(|c| c.is_whitespace() || c == ',' || c == '=' || c == '[')
                .unwrap_or(true)
    } else {
        false
    }
}

/// Parses an option header line such as:
/// `-f, --file=FILE`, `-C directory`, `--in-place[=SUFFIX]`, `-name pattern`
pub fn parse_option_header(
    header: &str,
    synopsis_arity: &HashMap<String, ArgCardinality>,
) -> Option<OptionSpec> {
    if !header.starts_with('-') || header.starts_with("---") {
        return None;
    }
    // Reject obvious prose lines that happen to start with a dash or flag.
    if header.len() > 72 || header.ends_with('.') {
        return None;
    }

    let mut short = Vec::new();
    let mut long = Vec::new();
    let mut arg_name: Option<String> = None;
    let mut arg_cardinality = ArgCardinality::None;

    // Split on comma or " | " or " or " separating aliases
    for part in split_option_aliases(header) {
        let p = part.trim();
        if p.is_empty() || !p.starts_with('-') {
            continue;
        }
        let flag_end = p
            .find(|c: char| c.is_whitespace() || c == '=' || c == '[')
            .unwrap_or(p.len());
        let flag_part = p[..flag_end].trim_end_matches(',');
        record_flag(flag_part, &mut short, &mut long)?;

        let rest = p[flag_end..].trim_start();
        if rest.is_empty() {
            continue;
        }

        // Check optional bracketed argument `--in-place[=SUFFIX]`, `-i[SUFFIX]`, or `--color [WHEN]`
        if let Some(inner) = unwrap_optional_bracket(rest) {
            let opt_arg = inner.trim_start_matches('=').trim();
            if !opt_arg.is_empty() {
                arg_name = Some(opt_arg.to_string());
                arg_cardinality = ArgCardinality::Optional;
            }
            continue;
        }

        // Check `--flag=VALUE`
        if let Some(after_eq) = rest.strip_prefix('=') {
            if let Some(val_tok) = after_eq.split_whitespace().next() {
                let val = val_tok.trim_matches(|c| matches!(c, '<' | '>' | ',' | ';'));
                if !val.is_empty() {
                    arg_name = Some(val.to_string());
                    arg_cardinality = ArgCardinality::Required;
                }
            }
            continue;
        }

        // Split whitespace: `-f file`, `--file FILE`, `-name pattern`, `--repo <[HOST/]OWNER/REPO>`
        if let Some(next_tok) = rest.split_whitespace().next() {
            // Avoid mistaking trailing parenthetical notes `(default)` for required arguments.
            if !next_tok.starts_with('(') {
                let clean = next_tok
                    .trim_matches(|c| matches!(c, '<' | '>' | ',' | ':' | ';'))
                    .to_string();
                if !clean.is_empty() && is_plausible_arg_name(&clean) {
                    arg_name = Some(clean);
                    arg_cardinality = ArgCardinality::Required;
                }
            }
        }
    }

    if short.is_empty() && long.is_empty() {
        return None;
    }

    if arg_cardinality == ArgCardinality::None {
        for s in &short {
            if let Some(c) = synopsis_arity.get(s) {
                arg_cardinality = *c;
                break;
            }
        }
    }

    Some(OptionSpec {
        short,
        long,
        arg_name,
        arg_cardinality,
        summary: String::new(),
        description: String::new(),
    })
}

fn unwrap_optional_bracket(s: &str) -> Option<&str> {
    if !s.starts_with('[') {
        return None;
    }
    let mut depth = 0usize;
    for (idx, ch) in s.char_indices() {
        match ch {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    let after = &s[idx + 1..];
                    return if after.is_empty() || after.starts_with(char::is_whitespace) {
                        Some(&s[1..idx])
                    } else {
                        None
                    };
                }
            }
            _ => {}
        }
    }
    None
}

fn split_option_aliases(header: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let bytes = header.as_bytes();
    let mut bracket_depth = 0usize;
    let mut angle_depth = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'[' => bracket_depth += 1,
            b']' => bracket_depth = bracket_depth.saturating_sub(1),
            b'<' => angle_depth += 1,
            b'>' => angle_depth = angle_depth.saturating_sub(1),
            b',' if bracket_depth == 0 && angle_depth == 0 => {
                parts.push(&header[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    parts.push(&header[start..]);
    parts
}

fn record_flag_ok(tok: &str) -> bool {
    if let Some(rest) = tok.strip_prefix("--") {
        !rest.is_empty()
            && rest
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    } else if let Some(rest) = tok.strip_prefix('-') {
        !rest.is_empty()
            && rest.len() <= 20
            && rest
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '?')
    } else {
        false
    }
}

fn record_flag(tok: &str, short: &mut Vec<String>, long: &mut Vec<String>) -> Option<()> {
    if !record_flag_ok(tok) {
        return None;
    }
    if tok.starts_with("--") {
        if !long.iter().any(|l| l == tok) {
            long.push(tok.to_string());
        }
    } else if !short.iter().any(|s| s == tok) {
        short.push(tok.to_string());
    }
    Some(())
}

fn is_plausible_arg_name(tok: &str) -> bool {
    if tok.starts_with('-') || tok.len() > 32 {
        return false;
    }
    tok.chars()
        .all(|c| c.is_ascii_alphanumeric() || "_-./=[]:".contains(c))
}

fn merge_options(target: &mut Vec<OptionSpec>, incoming: Vec<OptionSpec>) {
    for opt in incoming {
        let already = target.iter().any(|existing| {
            (!opt.short.is_empty() && opt.short.iter().all(|s| existing.short.contains(s)))
                || (!opt.long.is_empty() && opt.long.iter().all(|l| existing.long.contains(l)))
        });
        if !already {
            target.push(opt);
        }
    }
}

fn join_description_lines(lines: &[String]) -> String {
    let mut out = String::new();
    for part in lines {
        if part == "\n" {
            if !out.ends_with('\n') && !out.is_empty() {
                out.push('\n');
            }
            continue;
        }
        if !out.is_empty() && !out.ends_with('\n') {
            out.push(' ');
        }
        out.push_str(part.trim());
    }
    out.trim().to_string()
}

pub fn normalize_whitespace(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Produces a concise single-line summary from a full description paragraph.
pub fn make_summary(full: &str) -> String {
    let first_para = full.lines().next().unwrap_or(full);
    let norm = normalize_whitespace(first_para);
    if norm.is_empty() {
        return String::new();
    }

    // Cut at the first sentence terminator followed by whitespace or end-of-string.
    let bytes = norm.as_bytes();
    let mut cut = norm.len();
    for i in 0..bytes.len() {
        if bytes[i] == b'.' && (i + 1 == bytes.len() || bytes[i + 1] == b' ') {
            // Avoid cutting inside common abbreviations like `e.g.` or `i.e.`.
            let prefix = &norm[..i];
            if prefix.ends_with("e.g") || prefix.ends_with("i.e") || prefix.ends_with("etc") {
                continue;
            }
            if i >= 8 {
                cut = i;
                break;
            }
        }
    }

    let mut summary = norm[..cut].trim().trim_end_matches('.').to_string();
    const MAX_LEN: usize = 78;
    if summary.len() > MAX_LEN {
        // Trim cleanly on a UTF-8 word boundary.
        let mut end = MAX_LEN;
        while end > 0 && !summary.is_char_boundary(end) {
            end -= 1;
        }
        if let Some(space) = summary[..end].rfind(' ') {
            if space > 24 {
                end = space;
            }
        }
        summary.truncate(end);
        summary = summary.trim_end_matches([',', ';', ':', ' ']).to_string();
        summary.push('…');
    }
    summary
}

fn leading_spaces(line: &str) -> usize {
    let mut count = 0;
    for ch in line.chars() {
        match ch {
            ' ' => count += 1,
            '\t' => count += 8,
            _ => break,
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_so_redirect() {
        assert_eq!(
            detect_so_redirect(".so man1/grep.1\n"),
            Some("man1/grep.1".to_string())
        );
        assert_eq!(
            detect_so_redirect(".\\\" comment\n.so man1/test.1\n"),
            Some("man1/test.1".to_string())
        );
        assert_eq!(detect_so_redirect(".TH FOO 1\n.so bar\n"), None);
    }

    #[test]
    fn strips_overstrikes_and_parses_options() {
        let sample = "NAME\n     t\u{0008}ta\u{0008}ar — manipulate tape archives\n\nOPTIONS\n     -x      Extract files from an archive.\n     -f, --file=FILE\n             Read or write archive file FILE.\n";
        let doc = parse_rendered_manpage(sample, "tar", Some(1), SourceProvenance::Unmatched);
        assert_eq!(doc.name, "tar");
        assert_eq!(doc.summary, "manipulate tape archives");
        let x = doc.find_short_option("-x").unwrap();
        assert_eq!(x.summary, "Extract files from an archive");
        let f = doc.find_long_option("--file").unwrap();
        assert!(f.matches_short("-f"));
        assert_eq!(f.arg_cardinality, ArgCardinality::Required);
    }

    #[test]
    fn trims_long_summary_cleanly() {
        let long = "This is a very long first sentence describing a complicated flag option that keeps going well past seventy-eight characters to verify truncation. Second sentence.";
        let s = make_summary(long);
        assert!(s.ends_with('…'));
        assert!(s.len() <= 82);
    }

    #[test]
    fn parses_single_space_mandoc_tp_options_and_rejects_prose() {
        let sample = "\
DESCRIPTION
     --help-fallback never is set), installed packs
     remote fetches.

OPTIONS
     --full Show full option descriptions.  Takes effect in diagram output;
            json output always includes both fields.

     --json Emit versioned JSON output.

";
        let doc = parse_rendered_manpage(sample, "explain", Some(1), SourceProvenance::Unmatched);

        let full = doc
            .find_long_option("--full")
            .expect("missing wrapped single-space --full");
        assert_eq!(full.arg_cardinality, ArgCardinality::None);
        assert_eq!(
            full.description,
            "Show full option descriptions. Takes effect in diagram output; json output always includes both fields."
        );

        let json = doc
            .find_long_option("--json")
            .expect("missing single-line single-space --json");
        assert_eq!(json.arg_cardinality, ArgCardinality::None);
        assert_eq!(json.description, "Emit versioned JSON output.");

        assert!(
            doc.find_long_option("--help-fallback").is_none(),
            "prose line in DESCRIPTION must not be parsed as an option"
        );
    }

    #[test]
    fn parses_cobra_inherited_options_section_and_bracket_placeholder() {
        let sample = "\
NAME
     gh-secret-set - Create or update secrets

OPTIONS
     -a, --app <string>
            Set the application for a secret

OPTIONS INHERITED FROM PARENT COMMANDS
     -R, --repo <[HOST/]OWNER/REPO>
            Select another repository using the [HOST/]OWNER/REPO format
";
        let doc = parse_rendered_manpage(
            sample,
            "gh-secret-set",
            Some(1),
            SourceProvenance::Unmatched,
        );
        let r = doc
            .find_short_option("-R")
            .expect("missing inherited -R option");
        assert!(r.matches_long("--repo"));
        assert_eq!(r.arg_cardinality, ArgCardinality::Required);
        assert_eq!(r.arg_name.as_deref(), Some("[HOST/]OWNER/REPO"));
        assert_eq!(
            r.description,
            "Select another repository using the [HOST/]OWNER/REPO format"
        );
        assert!(r.summary.contains("Select another repository"));
        assert!(doc.find_long_option("--repo").is_some());
        assert!(doc.find_short_option("-a").is_some());
    }

    #[test]
    fn parses_option_headers_with_brackets_and_equals() {
        let empty = HashMap::new();

        let repo = parse_option_header("-R, --repo <[HOST/]OWNER/REPO>", &empty).unwrap();
        assert_eq!(repo.short, vec!["-R"]);
        assert_eq!(repo.long, vec!["--repo"]);
        assert_eq!(repo.arg_cardinality, ArgCardinality::Required);
        assert_eq!(repo.arg_name.as_deref(), Some("[HOST/]OWNER/REPO"));

        let repo_eq = parse_option_header("--repo=<[HOST/]OWNER/REPO>", &empty).unwrap();
        assert_eq!(repo_eq.long, vec!["--repo"]);
        assert_eq!(repo_eq.arg_cardinality, ArgCardinality::Required);
        assert_eq!(repo_eq.arg_name.as_deref(), Some("[HOST/]OWNER/REPO"));

        let env_eq = parse_option_header("-e, --env <KEY=VALUE>", &empty).unwrap();
        assert_eq!(env_eq.short, vec!["-e"]);
        assert_eq!(env_eq.long, vec!["--env"]);
        assert_eq!(env_eq.arg_cardinality, ArgCardinality::Required);
        assert_eq!(env_eq.arg_name.as_deref(), Some("KEY=VALUE"));

        let host_port = parse_option_header("-p [HOST:]PORT", &empty).unwrap();
        assert_eq!(host_port.short, vec!["-p"]);
        assert_eq!(host_port.arg_cardinality, ArgCardinality::Required);
        assert_eq!(host_port.arg_name.as_deref(), Some("[HOST:]PORT"));

        let in_place = parse_option_header("--in-place[=SUFFIX]", &empty).unwrap();
        assert_eq!(in_place.long, vec!["--in-place"]);
        assert_eq!(in_place.arg_cardinality, ArgCardinality::Optional);
        assert_eq!(in_place.arg_name.as_deref(), Some("SUFFIX"));

        let short_opt = parse_option_header("-i[SUFFIX]", &empty).unwrap();
        assert_eq!(short_opt.short, vec!["-i"]);
        assert_eq!(short_opt.arg_cardinality, ArgCardinality::Optional);
        assert_eq!(short_opt.arg_name.as_deref(), Some("SUFFIX"));

        let color = parse_option_header("--color [WHEN]", &empty).unwrap();
        assert_eq!(color.long, vec!["--color"]);
        assert_eq!(color.arg_cardinality, ArgCardinality::Optional);
        assert_eq!(color.arg_name.as_deref(), Some("WHEN"));

        let vis = parse_option_header(r#"-v, --visibility <string> (default "private")"#, &empty)
            .unwrap();
        assert_eq!(vis.short, vec!["-v"]);
        assert_eq!(vis.long, vec!["--visibility"]);
        assert_eq!(vis.arg_cardinality, ArgCardinality::Required);
        assert_eq!(vis.arg_name.as_deref(), Some("string"));
    }
}
