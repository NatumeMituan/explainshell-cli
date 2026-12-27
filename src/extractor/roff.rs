//! Pure-Rust fallback renderer for legacy `man` and BSD `mdoc` roff sources.
//!
//! Used when `mandoc` is unavailable and as the fast default backend during `corpus build`.
//! See `docs/developer/resolution-and-extraction.md`.

/// Pure-Rust fallback renderer for both legacy `man` and BSD `mdoc` roff sources.
///
/// Produces clean plain-text sections matching the indentation conventions that
/// `extractor::parse_rendered_manpage` expects (unindented uppercase section headers,
/// 5-space option headers, 12-space wrapped option bodies).
pub fn render_roff(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut in_mdoc_name: Option<String> = None;
    let mut expecting_tp_tag = false;
    let mut in_option_body = false;
    let mut paragraph_buf = Vec::new();
    let mut in_list_indent = false;

    let flush_para = |out: &mut String, buf: &mut Vec<String>, indent: usize| {
        if buf.is_empty() {
            return;
        }
        let text = buf.join(" ");
        buf.clear();
        let pad = " ".repeat(indent);
        out.push_str(&pad);
        out.push_str(text.trim());
        out.push('\n');
    };

    for raw_line in source.lines() {
        let line = raw_line.trim_end();
        if line.is_empty() {
            flush_para(
                &mut out,
                &mut paragraph_buf,
                if in_option_body { 12 } else { 5 },
            );
            out.push('\n');
            continue;
        }

        // Comments & ignored control lines
        if line.starts_with(".\\\"") || line.starts_with("'\\\"") || line == "." {
            continue;
        }

        if line.starts_with('.') {
            let (macro_name, args) = split_macro(line);
            match macro_name {
                "TH" | "Dt" | "Dd" | "Os" | "ds" | "nr" | "de" | "if" | "ie" | "el" | "ne"
                | "hy" | "nh" | "ad" | "na" | "ll" | "in" | "ti" | "br" | "nf" | "fi" | "RS"
                | "RE" | "Bl" | "El" | "Bd" | "Ed" | "Xc" | "Xo" | "sp" | "PD" | "PP" | "LP"
                | "P" | "Pp" | "Ex" | "Sx" => {
                    if matches!(macro_name, "PP" | "LP" | "P" | "Pp" | "RE" | "El") {
                        flush_para(
                            &mut out,
                            &mut paragraph_buf,
                            if in_option_body { 12 } else { 5 },
                        );
                        in_option_body = false;
                        expecting_tp_tag = false;
                        if macro_name == "El" {
                            in_list_indent = false;
                        }
                        out.push('\n');
                    } else if macro_name == "Bl" {
                        in_list_indent = true;
                    } else if macro_name == "br" {
                        flush_para(
                            &mut out,
                            &mut paragraph_buf,
                            if in_option_body { 12 } else { 5 },
                        );
                    }
                    continue;
                }
                "SH" | "Sh" => {
                    flush_para(
                        &mut out,
                        &mut paragraph_buf,
                        if in_option_body { 12 } else { 5 },
                    );
                    in_option_body = false;
                    expecting_tp_tag = false;
                    let title = unquote_roff_arg(args).to_ascii_uppercase();
                    out.push('\n');
                    out.push_str(&title);
                    out.push('\n');
                }
                "SS" | "Ss" => {
                    flush_para(
                        &mut out,
                        &mut paragraph_buf,
                        if in_option_body { 12 } else { 5 },
                    );
                    in_option_body = false;
                    expecting_tp_tag = false;
                    out.push('\n');
                    out.push_str("   ");
                    out.push_str(&unquote_roff_arg(args));
                    out.push('\n');
                }
                "Nm" => {
                    let name = unquote_roff_arg(args);
                    if !name.is_empty() {
                        if in_mdoc_name.is_none() {
                            in_mdoc_name = Some(name.clone());
                        }
                        paragraph_buf.push(name);
                    } else if let Some(ref saved) = in_mdoc_name {
                        paragraph_buf.push(saved.clone());
                    }
                }
                "Nd" => {
                    let desc = clean_escapes(&render_mdoc_inline(args));
                    paragraph_buf.push(format!("— {desc}"));
                    flush_para(&mut out, &mut paragraph_buf, 5);
                }
                "TP" | "TQ" | "HP" => {
                    flush_para(
                        &mut out,
                        &mut paragraph_buf,
                        if in_option_body { 12 } else { 5 },
                    );
                    expecting_tp_tag = true;
                    in_option_body = false;
                }
                "IP" => {
                    flush_para(
                        &mut out,
                        &mut paragraph_buf,
                        if in_option_body { 12 } else { 5 },
                    );
                    let toks = tokenize_roff_args(args);
                    if let Some(tag) = toks.first() {
                        let cleaned = clean_escapes(tag);
                        if !cleaned.is_empty() {
                            out.push_str("     ");
                            out.push_str(&cleaned);
                            out.push('\n');
                            in_option_body = true;
                        }
                    } else if expecting_tp_tag {
                        // help2man pattern: `.HP` followed by flag line, then bare `.IP` before body
                        in_option_body = true;
                    }
                    expecting_tp_tag = false;
                }
                "It" => {
                    flush_para(
                        &mut out,
                        &mut paragraph_buf,
                        if in_option_body { 12 } else { 5 },
                    );
                    let tag = clean_escapes(&render_mdoc_it(args));
                    if !tag.is_empty() {
                        out.push_str("     ");
                        out.push_str(&tag);
                        out.push('\n');
                        in_option_body = true;
                    } else if in_list_indent {
                        in_option_body = true;
                    }
                    expecting_tp_tag = false;
                }
                "B" | "I" | "BI" | "BR" | "IB" | "IR" | "RI" | "RB" | "SM" | "SB" => {
                    let text = clean_escapes(&join_font_macro(args));
                    if expecting_tp_tag {
                        out.push_str("     ");
                        out.push_str(&text);
                        out.push('\n');
                        expecting_tp_tag = false;
                        in_option_body = true;
                    } else if !text.is_empty() {
                        paragraph_buf.push(text);
                    }
                }
                "Fl" | "Ar" | "Cm" | "Op" | "Pa" | "Va" | "Ev" | "Ql" | "Dq" | "Sq" | "Li"
                | "Ic" | "Em" | "Sy" | "Xr" => {
                    let text = clean_escapes(&render_mdoc_macro(macro_name, args));
                    if expecting_tp_tag {
                        out.push_str("     ");
                        out.push_str(&text);
                        out.push('\n');
                        expecting_tp_tag = false;
                        in_option_body = true;
                    } else if !text.is_empty() {
                        paragraph_buf.push(text);
                    }
                }
                _ => {
                    let text = clean_escapes(args);
                    if !text.is_empty() && expecting_tp_tag {
                        out.push_str("     ");
                        out.push_str(&text);
                        out.push('\n');
                        expecting_tp_tag = false;
                        in_option_body = true;
                    }
                }
            }
            continue;
        }

        let text = clean_escapes(line);
        if expecting_tp_tag {
            out.push_str("     ");
            out.push_str(&text);
            out.push('\n');
            expecting_tp_tag = false;
            in_option_body = true;
        } else {
            paragraph_buf.push(text);
        }
    }

    flush_para(
        &mut out,
        &mut paragraph_buf,
        if in_option_body { 12 } else { 5 },
    );
    out
}

fn split_macro(line: &str) -> (&str, &str) {
    let rest = &line[1..];
    let rest = rest.trim_start();
    match rest.find(char::is_whitespace) {
        Some(idx) => (&rest[..idx], rest[idx..].trim()),
        None => (rest, ""),
    }
}

fn unquote_roff_arg(args: &str) -> String {
    clean_escapes(args.trim().trim_matches('"'))
}

fn join_font_macro(args: &str) -> String {
    tokenize_roff_args(args).join("")
}

fn tokenize_roff_args(args: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = args.chars().peekable();
    while let Some(&ch) = chars.peek() {
        if ch.is_whitespace() {
            chars.next();
            continue;
        }
        if ch == '"' {
            chars.next();
            let mut buf = String::new();
            for c in chars.by_ref() {
                if c == '"' {
                    break;
                }
                buf.push(c);
            }
            out.push(buf);
        } else {
            let mut buf = String::new();
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() {
                    break;
                }
                buf.push(c);
                chars.next();
            }
            out.push(buf);
        }
    }
    out
}

fn render_mdoc_it(args: &str) -> String {
    render_mdoc_inline(args)
}

fn render_mdoc_inline(args: &str) -> String {
    let toks = tokenize_roff_args(args);
    let mut parts = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        match toks[i].as_str() {
            "Fl" => {
                i += 1;
                if i < toks.len() {
                    let v = &toks[i];
                    // In mdoc, `Fl` always prepends a single `-`: `Fl z` -> `-z`, `Fl -gzip` -> `--gzip`.
                    parts.push(format!("-{v}"));
                    i += 1;
                } else {
                    parts.push("-".to_string());
                }
            }
            "Ar" | "Cm" | "Pa" | "Va" | "Ev" | "Li" | "Ic" | "Em" | "Sy" => {
                i += 1;
                if i < toks.len() {
                    parts.push(toks[i].clone());
                    i += 1;
                }
            }
            "Dq" => {
                i += 1;
                if i < toks.len() {
                    parts.push(format!("\"{}\"", toks[i]));
                    i += 1;
                }
            }
            "Sq" | "Ql" => {
                i += 1;
                if i < toks.len() {
                    parts.push(format!("'{}'", toks[i]));
                    i += 1;
                }
            }
            "No" | "Cm," => {
                i += 1;
            }
            "Ns" => {
                // No space between adjacent items — merge next token if possible.
                i += 1;
                if i < toks.len() {
                    let next = &toks[i];
                    if let Some(last) = parts.last_mut() {
                        if next == "=" {
                            last.push('=');
                            i += 1;
                            if i < toks.len() {
                                last.push_str(&toks[i]);
                                i += 1;
                            }
                            continue;
                        }
                        if next != "Ar" && next != "Fl" && next != "Cm" {
                            last.push_str(next);
                            i += 1;
                            continue;
                        }
                    }
                }
            }
            "Op" => {
                i += 1;
                let inner = render_mdoc_inline(&toks[i..].join(" "));
                parts.push(format!("[{inner}]"));
                break;
            }
            other if other == "," || other == "." || other == ";" || other == ":" => {
                if let Some(last) = parts.last_mut() {
                    last.push_str(other);
                }
                i += 1;
            }
            other => {
                parts.push(other.to_string());
                i += 1;
            }
        }
    }
    parts.join(" ")
}

fn render_mdoc_macro(macro_name: &str, args: &str) -> String {
    match macro_name {
        "Fl" => render_mdoc_inline(&format!("Fl {args}")),
        "Op" => format!("[{}]", render_mdoc_inline(args)),
        "Dq" => format!("\"{}\"", render_mdoc_inline(args)),
        "Sq" | "Ql" => format!("'{}'", render_mdoc_inline(args)),
        "Xr" => {
            let toks = tokenize_roff_args(args);
            if toks.len() >= 2 {
                format!("{}({})", toks[0], toks[1])
            } else {
                toks.join("")
            }
        }
        _ => render_mdoc_inline(args),
    }
}

/// Removes common roff inline escapes such as `\fB`, `\fI`, `\fR`, `\fP`, `\-`, `\e`, `\&`.
pub fn clean_escapes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() {
            match chars[i + 1] {
                'f' => {
                    // Skip `\fB`, `\fI`, `\fR`, `\fP`, or `\f(CW`
                    if i + 2 < chars.len() && chars[i + 2] == '(' {
                        i += 5;
                    } else {
                        i += 3;
                    }
                    continue;
                }
                '(' => {
                    // Common special char glyphs like `\(em`, `\(en`, `\(aq`, `\(dq`
                    if i + 3 < chars.len() {
                        let code: String = chars[i + 2..i + 4].iter().collect();
                        match code.as_str() {
                            "em" => out.push('—'),
                            "en" => out.push('–'),
                            "aq" => out.push('\''),
                            "dq" => out.push('"'),
                            "bu" => out.push('•'),
                            "-" => out.push('-'),
                            _ => {}
                        }
                        i += 4;
                        continue;
                    }
                }
                '-' | '~' => {
                    out.push(if chars[i + 1] == '-' { '-' } else { ' ' });
                    i += 2;
                    continue;
                }
                'e' => {
                    out.push('\\');
                    i += 2;
                    continue;
                }
                '&' | '^' | '|' | '!' | '/' => {
                    i += 2;
                    continue;
                }
                ' ' => {
                    out.push(' ');
                    i += 2;
                    continue;
                }
                's' => {
                    // Point-size escape `\s-1` / `\s+0` / `\s0`
                    i += 2;
                    if i < chars.len() && (chars[i] == '+' || chars[i] == '-') {
                        i += 1;
                    }
                    while i < chars.len() && chars[i].is_ascii_digit() {
                        i += 1;
                    }
                    continue;
                }
                other => {
                    out.push(other);
                    i += 2;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extractor::parse_rendered_manpage;
    use crate::model::SourceProvenance;

    #[test]
    fn parses_legacy_man_macros() {
        let roff = r#"
.TH GREP 1 "2024" "GNU grep" "User Commands"
.SH NAME
grep \- print lines that match patterns
.SH OPTIONS
.TP
\fB\-i\fR, \fB\-\-ignore\-case\fR
Ignore case distinctions in patterns and input data.
.TP
\fB\-n\fR, \fB\-\-line\-number\fR
Prefix each line of output with the 1-based line number.
"#;
        let rendered = render_roff(roff);
        let doc = parse_rendered_manpage(&rendered, "grep", Some(1), SourceProvenance::Unmatched);
        assert_eq!(doc.name, "grep");
        assert!(doc.summary.contains("print lines"));
        assert!(doc.find_short_option("-i").is_some());
        assert!(doc.find_long_option("--ignore-case").is_some());
        assert!(doc.find_short_option("-n").is_some());
    }

    #[test]
    fn parses_bsd_mdoc_macros() {
        let mdoc = r#"
.Dd March 1, 2024
.Dt TAR 1
.Os
.Sh NAME
.Nm tar
.Nd manipulate tape archives
.Sh DESCRIPTION
.Bl -tag -width Ds
.It Fl x
Extract files from an archive.
.It Fl f Ar file
Read or write archive file.
.El
"#;
        let rendered = render_roff(mdoc);
        let doc = parse_rendered_manpage(&rendered, "tar", Some(1), SourceProvenance::Unmatched);
        assert_eq!(doc.name, "tar");
        assert_eq!(doc.summary, "manipulate tape archives");
        assert!(doc.find_short_option("-x").is_some());
        assert!(doc.find_short_option("-f").is_some());
    }

    #[test]
    fn parses_bsd_mdoc_comma_separated_flag_aliases() {
        let mdoc = r#"
.Dd March 1, 2024
.Dt TAR 1
.Os
.Sh NAME
.Nm tar
.Nd manipulate tape archives
.Sh DESCRIPTION
.Bl -tag -width Ds
.It Fl z , Fl -gzip
Compress the resulting archive with gzip.
.It Fl C Ar directory , Fl -cd Ar directory
Change to directory before processing remaining files.
.El
"#;
        let rendered = render_roff(mdoc);
        let doc = parse_rendered_manpage(&rendered, "tar", Some(1), SourceProvenance::Unmatched);
        let z = doc.find_short_option("-z").expect("missing -z");
        assert!(z.matches_long("--gzip"));
        assert_eq!(z.arg_cardinality, crate::model::ArgCardinality::None);
        let c = doc.find_short_option("-C").expect("missing -C");
        assert!(c.matches_long("--cd"));
        assert_eq!(c.arg_cardinality, crate::model::ArgCardinality::Required);
    }

    #[test]
    fn parses_cobra_inherited_options_from_roff() {
        let roff = r#"
.TH "GH-SECRET-SET" "1" "Dec 2026" "GitHub CLI 2.108.0" "GitHub CLI manual"
.SH NAME
gh-secret-set - Create or update secrets
.SH OPTIONS INHERITED FROM PARENT COMMANDS
.TP
\fB-R\fR, \fB--repo\fR \fB<[HOST/]OWNER/REPO>\fR
Select another repository using the [HOST/]OWNER/REPO format
"#;
        let rendered = render_roff(roff);
        let doc = parse_rendered_manpage(
            &rendered,
            "gh-secret-set",
            Some(1),
            SourceProvenance::Unmatched,
        );
        let r = doc.find_short_option("-R").expect("missing -R");
        assert!(r.matches_long("--repo"));
        assert_eq!(r.arg_cardinality, crate::model::ArgCardinality::Required);
        assert_eq!(r.arg_name.as_deref(), Some("[HOST/]OWNER/REPO"));
        assert!(r.summary.contains("Select another repository"));
    }
}
