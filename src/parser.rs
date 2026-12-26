//! Shell tokenization, POSIX/Bash grammar validation (`brush-parser`), segment grouping,
//! process-substitution merging, and nested string reparsing (for `sh -c` and friends).
//!
//! Key entry points: `parse_command_line` and `parse_nested_command_line`.
//! See `docs/developer/parsing-and-matching.md`.

use brush_parser::{parse_tokens, tokenize_str, ParseError, ParserOptions, Token};

use crate::model::ByteSpan;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedToken {
    pub span: ByteSpan,
    pub text: String,
    pub is_operator: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimpleCommandSpan {
    pub env_assignments: Vec<ParsedToken>,
    pub words: Vec<ParsedToken>,
    pub redirections: Vec<ParsedToken>,
    pub depth: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Segment {
    Command(SimpleCommandSpan),
    Operator(ParsedToken),
    Redirection(ParsedToken),
    Keyword(ParsedToken),
}

#[derive(Debug, Clone)]
pub struct ParsedInput {
    pub segments: Vec<Segment>,
}

#[derive(Debug, Clone)]
pub struct SyntaxError {
    pub message: String,
    pub line: usize,
    pub column: usize,
    pub input: String,
}

impl SyntaxError {
    /// Formats a user-facing caret diagnostic pointing to the failing position.
    pub fn format_diagnostic(&self) -> String {
        let mut out = format!("syntax error: {}\n", self.message);
        if let Some(line_text) = self.input.lines().nth(self.line.saturating_sub(1)) {
            out.push_str(&format!("  {line_text}\n"));
            let caret_pad = self.column.saturating_sub(1);
            out.push_str(&format!("  {}^\n", " ".repeat(caret_pad)));
        }
        out
    }
}

/// Parses a shell command string using `brush-parser` for full POSIX/Bash syntax
/// validation and exact `SourceSpan` byte offsets.
pub fn parse_command_line(input: &str) -> Result<ParsedInput, SyntaxError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Ok(ParsedInput {
            segments: Vec::new(),
        });
    }

    let tokens = tokenize_str(input).map_err(|err| SyntaxError {
        message: err.to_string(),
        line: 1,
        column: 1,
        input: input.to_string(),
    })?;

    // Validate full POSIX/Bash grammar via brush-parser AST builder.
    let opts = ParserOptions::default();
    if let Err(err) = parse_tokens(&tokens, &opts) {
        let (msg, line, col) = match err {
            ParseError::ParsingNear(ref pos) => (err.to_string(), pos.line, pos.column),
            ParseError::Tokenizing { ref position, .. } => {
                if let Some(p) = position {
                    (err.to_string(), p.line, p.column)
                } else {
                    (err.to_string(), 1, 1)
                }
            }
            _ => (err.to_string(), 1, input.len().max(1)),
        };
        return Err(SyntaxError {
            message: msg,
            line,
            column: col,
            input: input.to_string(),
        });
    }

    let parsed_tokens = convert_tokens(&tokens, input);
    let segments = group_segments(parsed_tokens, 0);
    Ok(ParsedInput { segments })
}

/// Parses an inner literal command string (e.g. from `sh -c '...'`) and shifts
/// every resulting `ByteSpan` by `base_offset` into the outer command string.
pub fn parse_nested_command_line(
    inner: &str,
    base_offset: usize,
    depth: u8,
) -> Option<Vec<Segment>> {
    let tokens = tokenize_str(inner).ok()?;
    let opts = ParserOptions::default();
    parse_tokens(&tokens, &opts).ok()?;
    let converted: Vec<ParsedToken> = convert_tokens(&tokens, inner)
        .into_iter()
        .map(|mut t| {
            t.span = t.span.offset(base_offset);
            t
        })
        .collect();
    Some(group_segments(converted, depth))
}

fn convert_tokens(tokens: &[Token], input: &str) -> Vec<ParsedToken> {
    let mut out = Vec::with_capacity(tokens.len());
    for tok in tokens {
        let loc = tok.location();
        let start = loc.start.byte_offset.min(input.len());
        let end = loc.end.byte_offset.min(input.len()).max(start);
        if start == end {
            continue;
        }
        let raw_text = input[start..end].to_string();
        let is_operator = matches!(tok, Token::Operator(_, _));
        // Ignore pure newline tokens in single-command grouping.
        if is_operator && raw_text == "\n" {
            continue;
        }
        out.push(ParsedToken {
            span: ByteSpan::new(start, end),
            text: raw_text,
            is_operator,
        });
    }
    out
}

fn group_segments(tokens: Vec<ParsedToken>, depth: u8) -> Vec<Segment> {
    let mut segments = Vec::new();
    let mut cur_env: Vec<ParsedToken> = Vec::new();
    let mut cur_words: Vec<ParsedToken> = Vec::new();
    let mut cur_redirs: Vec<ParsedToken> = Vec::new();
    let mut i = 0;

    let flush_cmd = |segments: &mut Vec<Segment>,
                     cur_env: &mut Vec<ParsedToken>,
                     cur_words: &mut Vec<ParsedToken>,
                     cur_redirs: &mut Vec<ParsedToken>| {
        if !cur_env.is_empty() || !cur_words.is_empty() || !cur_redirs.is_empty() {
            if !cur_env.is_empty() || !cur_words.is_empty() {
                segments.push(Segment::Command(SimpleCommandSpan {
                    env_assignments: std::mem::take(cur_env),
                    words: std::mem::take(cur_words),
                    redirections: std::mem::take(cur_redirs),
                    depth,
                }));
            } else {
                for r in cur_redirs.drain(..) {
                    segments.push(Segment::Redirection(r));
                }
            }
        }
    };

    while i < tokens.len() {
        let tok = &tokens[i];

        // Handle command separators & pipe operators.
        if tok.is_operator {
            // Merge adjacent process substitution `<(...)` / `>(...)` into a single word token
            // so the matcher emits `SpanKind::Substitution` cleanly.
            if matches!(tok.text.as_str(), "<" | ">")
                && i + 1 < tokens.len()
                && tokens[i + 1].is_operator
                && tokens[i + 1].text == "("
                && tokens[i + 1].span.start == tok.span.end
            {
                let mut depth_parens = 1usize;
                let mut j = i + 2;
                while j < tokens.len() && depth_parens > 0 {
                    if tokens[j].is_operator {
                        if tokens[j].text == "(" {
                            depth_parens += 1;
                        } else if tokens[j].text == ")" {
                            depth_parens -= 1;
                        }
                    }
                    j += 1;
                }
                if depth_parens == 0 {
                    let start = tok.span.start;
                    let end = tokens[j - 1].span.end;
                    let mut text = String::new();
                    let mut prev_end = start;
                    for t in &tokens[i..j] {
                        if t.span.start > prev_end {
                            text.push_str(&" ".repeat(t.span.start - prev_end));
                        }
                        text.push_str(&t.text);
                        prev_end = t.span.end;
                    }
                    cur_words.push(ParsedToken {
                        span: ByteSpan::new(start, end),
                        text,
                        is_operator: false,
                    });
                    i = j;
                    continue;
                }
            }

            if is_redir_operator(&tok.text) {
                let mut start = tok.span.start;
                let mut end = tok.span.end;
                let mut text = tok.text.clone();
                // Attach leading fd word like `2` in `2>/dev/null` when immediately adjacent
                // and last word is a pure small fd number attached directly to this operator.
                if let Some(fd) = cur_words.pop_if(|prev| {
                    prev.span.end == tok.span.start
                        && prev.text.len() <= 2
                        && prev.text.bytes().all(|b| b.is_ascii_digit())
                }) {
                    start = fd.span.start;
                    text = format!("{}{text}", fd.text);
                }
                // Consume redirection target word (unless dup/close like `2>&-`).
                if i + 1 < tokens.len() && !tokens[i + 1].is_operator {
                    let target = &tokens[i + 1];
                    if target.span.start == end {
                        text.push_str(&target.text);
                    } else {
                        text.push(' ');
                        text.push_str(&target.text);
                    }
                    end = target.span.end;
                    i += 1;
                }
                cur_redirs.push(ParsedToken {
                    span: ByteSpan::new(start, end),
                    text,
                    is_operator: true,
                });
                i += 1;
                continue;
            }

            if matches!(tok.text.as_str(), "|" | "|&" | "&&" | "||" | ";" | "&") {
                flush_cmd(&mut segments, &mut cur_env, &mut cur_words, &mut cur_redirs);
                segments.push(Segment::Operator(tok.clone()));
                i += 1;
                continue;
            }

            if matches!(tok.text.as_str(), "(" | ")" | "{" | "}") {
                flush_cmd(&mut segments, &mut cur_env, &mut cur_words, &mut cur_redirs);
                segments.push(Segment::Keyword(tok.clone()));
                i += 1;
                continue;
            }

            // Other operators (e.g. `;;`)
            flush_cmd(&mut segments, &mut cur_env, &mut cur_words, &mut cur_redirs);
            segments.push(Segment::Operator(tok.clone()));
            i += 1;
            continue;
        }

        // Shell pipeline negation `!` before a command word.
        if cur_words.is_empty() && cur_env.is_empty() && tok.text == "!" {
            segments.push(Segment::Operator(tok.clone()));
            i += 1;
            continue;
        }

        // Shell reserved keywords at command start position.
        if cur_words.is_empty()
            && cur_env.is_empty()
            && crate::builtins::lookup_keyword(&tok.text).is_some()
        {
            segments.push(Segment::Keyword(tok.clone()));
            i += 1;
            continue;
        }

        // Leading environment variable assignments (`FOO=1 cmd ...`).
        if cur_words.is_empty() && is_env_assignment(&tok.text) {
            cur_env.push(tok.clone());
            i += 1;
            continue;
        }

        cur_words.push(tok.clone());
        i += 1;
    }

    flush_cmd(&mut segments, &mut cur_env, &mut cur_words, &mut cur_redirs);
    segments
}

fn is_redir_operator(op: &str) -> bool {
    matches!(
        op,
        ">" | ">>" | "<" | "<>" | ">|" | ">&" | "<&" | "&>" | "&>>" | "<<<" | "<<" | "<<-"
    )
}

pub fn is_env_assignment(word: &str) -> bool {
    let Some((name, _val)) = word.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Removes one layer of matching outer single or double quotes for token lookup.
pub fn unquote_token(raw: &str) -> String {
    let bytes = raw.as_bytes();
    if bytes.len() >= 2
        && ((bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\'')
            || (bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"'))
    {
        return raw[1..raw.len() - 1].to_string();
    }
    raw.to_string()
}

/// Returns `(unquoted_inner, inner_byte_offset_within_token)` for a quoted token.
pub fn strip_outer_quotes_with_offset(raw: &str) -> (&str, usize) {
    let bytes = raw.as_bytes();
    if bytes.len() >= 2
        && ((bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\'')
            || (bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"'))
    {
        (&raw[1..raw.len() - 1], 1)
    } else {
        (raw, 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pipeline_with_env_and_redirection() {
        let input = "FOO=1 sudo -u www-data find /var/log -name '*.log' 2>/dev/null | wc -l";
        let parsed = parse_command_line(input).unwrap();
        assert_eq!(parsed.segments.len(), 3);
        let Segment::Command(first) = &parsed.segments[0] else {
            panic!("expected command");
        };
        assert_eq!(first.env_assignments.len(), 1);
        assert_eq!(first.env_assignments[0].text, "FOO=1");
        assert_eq!(first.words[0].text, "sudo");
        assert_eq!(first.redirections.len(), 1);
        assert_eq!(first.redirections[0].text, "2>/dev/null");
        assert_eq!(first.redirections[0].span.slice(input), "2>/dev/null");
        let Segment::Operator(op) = &parsed.segments[1] else {
            panic!("expected operator");
        };
        assert_eq!(op.text, "|");
    }

    #[test]
    fn reports_syntax_error_with_caret() {
        let err = parse_command_line("echo 'unterminated").unwrap_err();
        let diag = err.format_diagnostic();
        assert!(diag.contains("syntax error:"));
        assert!(diag.contains('^'));
    }

    #[test]
    fn preserves_exact_byte_spans_for_utf8() {
        let input = "echo 日本語 && ls -la";
        let parsed = parse_command_line(input).unwrap();
        for seg in &parsed.segments {
            match seg {
                Segment::Command(cmd) => {
                    for w in &cmd.words {
                        assert_eq!(w.span.slice(input), w.text);
                    }
                }
                Segment::Operator(op) => assert_eq!(op.span.slice(input), op.text),
                Segment::Redirection(r) => assert_eq!(r.span.slice(input), r.text),
                Segment::Keyword(k) => assert_eq!(k.span.slice(input), k.text),
            }
        }
    }
}
