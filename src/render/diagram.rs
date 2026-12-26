//! Column-aligned Unicode connector diagram renderer using `unicode-width`, right-to-left
//! non-crossing stems, word wrapping, and automatic footnote/plain fallback.
//!
//! Key entry point: `render_diagram`. See `docs/developer/rendering.md`.

use owo_colors::OwoColorize;
use unicode_width::UnicodeWidthStr;

use crate::model::{ExplainedSpan, Explanation, SpanKind};
use crate::render::{plain, RenderOptions};

const MIN_INLINE_DESC_COLS: usize = 32;
const MIN_DIAGRAM_WIDTH: usize = 50;

/// Renders an explainshell-style Unicode connector diagram with exact
/// `unicode-width` column alignment and right-to-left non-crossing stems.
///
/// Automatically degrades to:
/// - **Footnote mode** when inline stems leave fewer than `MIN_INLINE_DESC_COLS`
///   columns for description text.
/// - **Plain mode** when the command spans more than 3 lines or width < 50.
pub fn render_diagram(explanation: &Explanation, opts: RenderOptions) -> String {
    if opts.width < MIN_DIAGRAM_WIDTH {
        return plain::render_plain(explanation, opts);
    }

    let use_color = opts.should_use_color();
    let lines: Vec<&str> = explanation.input.split('\n').collect();
    if lines.len() > 3 {
        return plain::render_plain(explanation, opts);
    }

    // Group spans by line index in the original input.
    let mut line_starts = Vec::with_capacity(lines.len());
    let mut acc = 0usize;
    for l in &lines {
        line_starts.push((acc, acc + l.len()));
        acc += l.len() + 1;
    }

    let mut out = String::new();
    for (line_idx, (lstart, lend)) in line_starts.iter().enumerate() {
        if line_idx > 0 {
            out.push('\n');
        }
        let line_text = lines[line_idx];
        let mut line_spans: Vec<&ExplainedSpan> = explanation
            .spans
            .iter()
            .filter(|s| s.span.start >= *lstart && s.span.end <= *lend && s.span.start < s.span.end)
            .collect();
        line_spans.sort_by_key(|s| (s.span.start, s.span.end));

        if line_spans.is_empty() {
            out.push_str(line_text);
            out.push('\n');
            continue;
        }

        let display_units = build_display_units(line_text, *lstart, &line_spans);
        let cmd_width = UnicodeWidthStr::width(line_text);

        // If any display units overlap or the rightmost stem leaves too little room,
        // fall back cleanly to footnote mode.
        let rightmost_stem = display_units.iter().map(|u| u.stem_col).max().unwrap_or(0);
        let has_overlap = display_units
            .windows(2)
            .any(|w| w[0].col_end > w[1].col_start);
        let desc_budget = opts.width.saturating_sub(rightmost_stem + 3);

        if has_overlap || cmd_width + 4 > opts.width || desc_budget < MIN_INLINE_DESC_COLS {
            render_footnote_block(&mut out, line_text, &display_units, opts, use_color);
        } else {
            render_inline_block(&mut out, line_text, &display_units, opts, use_color);
        }
    }

    if !explanation.hints.is_empty() {
        out.push('\n');
        for hint in &explanation.hints {
            let prefix = if use_color {
                "hint:".yellow().bold().to_string()
            } else {
                "hint:".to_string()
            };
            out.push_str(&format!("{prefix} {}\n", hint.message));
            if let Some(ref suggested) = hint.suggested_command {
                out.push_str(&format!("      Re-run with: {suggested}\n"));
            }
        }
    }

    out
}

#[derive(Debug, Clone)]
struct DisplayUnit {
    col_start: usize,
    col_end: usize,
    stem_col: usize,
    label: String,
    full_label: Option<String>,
    kind: SpanKind,
    text: String,
    badge: String,
}

fn build_display_units(
    line_text: &str,
    line_start_byte: usize,
    spans: &[&ExplainedSpan],
) -> Vec<DisplayUnit> {
    let mut units: Vec<DisplayUnit> = Vec::new();
    let mut i = 0;

    while i < spans.len() {
        let s = spans[i];
        // Collapse grouped flag + argument pairs into one contiguous display bracket.
        if let Some(gid) = s.group_id {
            let mut end_idx = i;
            let mut byte_end = s.span.end;
            let mut primary = s;
            while end_idx + 1 < spans.len() && spans[end_idx + 1].group_id == Some(gid) {
                end_idx += 1;
                byte_end = byte_end.max(spans[end_idx].span.end);
                if matches!(primary.kind, SpanKind::FlagArgument)
                    && !matches!(spans[end_idx].kind, SpanKind::FlagArgument)
                {
                    primary = spans[end_idx];
                }
            }
            let rel_start = s.span.start - line_start_byte;
            let rel_end = byte_end - line_start_byte;
            let col_start = byte_to_display_col(line_text, rel_start);
            let col_end = byte_to_display_col(line_text, rel_end);
            let stem_col = compute_stem_col(col_start, col_end);
            units.push(DisplayUnit {
                col_start,
                col_end,
                stem_col,
                label: primary.summary.clone(),
                full_label: primary.description.clone(),
                kind: primary.kind,
                text: line_text[rel_start..rel_end.min(line_text.len())].to_string(),
                badge: format!("[{}]", primary.source.display_badge()),
            });
            i = end_idx + 1;
            continue;
        }

        let rel_start = s.span.start - line_start_byte;
        let rel_end = s.span.end - line_start_byte;
        let col_start = byte_to_display_col(line_text, rel_start);
        let col_end = byte_to_display_col(line_text, rel_end);
        let stem_col = compute_stem_col(col_start, col_end);
        units.push(DisplayUnit {
            col_start,
            col_end,
            stem_col,
            label: s.summary.clone(),
            full_label: s.description.clone(),
            kind: s.kind,
            text: s.text.clone(),
            badge: format!("[{}]", s.source.display_badge()),
        });
        i += 1;
    }

    units
}

fn byte_to_display_col(line: &str, byte_offset: usize) -> usize {
    let clamped = byte_offset.min(line.len());
    // Walk to nearest valid char boundary if needed.
    let mut end = clamped;
    while end > 0 && !line.is_char_boundary(end) {
        end -= 1;
    }
    UnicodeWidthStr::width(&line[..end])
}

fn compute_stem_col(col_start: usize, col_end: usize) -> usize {
    let width = col_end.saturating_sub(col_start);
    match width {
        0 | 1 => col_start,
        2 => col_end - 1,
        _ => (col_start + col_end - 1) / 2,
    }
}

fn render_inline_block(
    out: &mut String,
    line_text: &str,
    units: &[DisplayUnit],
    opts: RenderOptions,
    use_color: bool,
) {
    // 1. Command line
    out.push_str(&colorize_command_line(line_text, units, use_color));
    out.push('\n');

    // 2. Bracket row
    let max_col = units
        .iter()
        .map(|u| u.col_end)
        .max()
        .unwrap_or(0)
        .max(UnicodeWidthStr::width(line_text));
    let mut br = vec![' '; max_col];

    for u in units {
        let w = u.col_end.saturating_sub(u.col_start);
        match w {
            0 => {}
            1 => {
                br[u.col_start] = '│';
            }
            2 => {
                br[u.col_start] = '└';
                br[u.col_end - 1] = '┤';
            }
            _ => {
                br[u.col_start] = '└';
                br[u.col_end - 1] = '┘';
                for (k, cell) in br
                    .iter_mut()
                    .enumerate()
                    .take(u.col_end - 1)
                    .skip(u.col_start + 1)
                {
                    *cell = if k == u.stem_col { '┬' } else { '─' };
                }
            }
        }
    }
    let br_str: String = br.into_iter().collect();
    let br_str = br_str.trim_end();
    if use_color {
        out.push_str(&br_str.dimmed().to_string());
    } else {
        out.push_str(br_str);
    }
    out.push('\n');

    // 3. Right-to-left non-crossing stem termination rows
    let desc_col = units.iter().map(|u| u.stem_col).max().unwrap_or(0) + 3;
    let max_badge_len = units
        .iter()
        .map(|u| UnicodeWidthStr::width(u.badge.as_str()))
        .max()
        .unwrap_or(0);
    let max_label_len = units
        .iter()
        .map(|u| UnicodeWidthStr::width(u.label.as_str()))
        .max()
        .unwrap_or(0);

    // Try to align provenance badges in a right column if it fits within terminal width.
    let desired_badge_col = desc_col + max_label_len + 3;
    let align_badges = desired_badge_col + max_badge_len <= opts.width;
    let wrap_limit = if align_badges {
        max_label_len.max(24)
    } else {
        opts.width
            .saturating_sub(desc_col)
            .max(MIN_INLINE_DESC_COLS)
    };

    for i in (0..units.len()).rev() {
        let u = &units[i];
        let mut gutter = vec![' '; u.stem_col + 1];
        for prev in &units[..i] {
            gutter[prev.stem_col] = '│';
        }
        gutter[u.stem_col] = '└';
        let gutter_str: String = gutter.into_iter().collect();
        let gutter_styled = if use_color {
            format!("{} ", format!("{gutter_str}─").dimmed())
        } else {
            format!("{gutter_str}─ ")
        };

        let text_to_wrap = if opts.full {
            u.full_label.as_deref().unwrap_or(u.label.as_str())
        } else {
            u.label.as_str()
        };
        let wrapped = wrap_words(text_to_wrap, wrap_limit);
        let badge_styled = colorize_badge(&u.badge, u.kind, use_color);
        let badge_w = UnicodeWidthStr::width(u.badge.as_str());

        let mut cont_gutter_chars = vec![' '; u.stem_col + 1];
        for prev in &units[..i] {
            cont_gutter_chars[prev.stem_col] = '│';
        }
        let cont_gutter_raw: String = cont_gutter_chars.into_iter().collect();
        let cont_gutter = if use_color {
            cont_gutter_raw.dimmed().to_string()
        } else {
            cont_gutter_raw
        };

        for (line_idx, wline) in wrapped.iter().enumerate() {
            let is_last = line_idx + 1 == wrapped.len();
            let prefix = if line_idx == 0 {
                gutter_styled.as_str()
            } else {
                // Align continuation lines directly under first text char (`stem_col + 3`)
                &format!("{cont_gutter}  ")
            };
            let line_col_w = u.stem_col + 3 + UnicodeWidthStr::width(wline.as_str());

            if !is_last {
                out.push_str(&format!("{prefix}{wline}\n"));
            } else if align_badges {
                let pad = desired_badge_col.saturating_sub(line_col_w).max(2);
                out.push_str(&format!(
                    "{prefix}{wline}{}{badge_styled}\n",
                    " ".repeat(pad)
                ));
            } else if line_col_w + 2 + badge_w <= opts.width {
                out.push_str(&format!("{prefix}{wline}  {badge_styled}\n"));
            } else {
                out.push_str(&format!("{prefix}{wline}\n"));
                out.push_str(&format!("{cont_gutter}  {badge_styled}\n"));
            }
        }
    }
}

fn render_footnote_block(
    out: &mut String,
    line_text: &str,
    units: &[DisplayUnit],
    opts: RenderOptions,
    use_color: bool,
) {
    out.push_str(&colorize_command_line(line_text, units, use_color));
    out.push('\n');

    let cmd_width = UnicodeWidthStr::width(line_text);
    let mut anchors = vec![' '; cmd_width + 4];
    for (idx, u) in units.iter().enumerate() {
        let marker = format!("{}", idx + 1);
        let pos = u.stem_col.min(anchors.len().saturating_sub(marker.len()));
        if anchors[pos] == ' ' {
            for (k, ch) in marker.chars().enumerate() {
                if pos + k < anchors.len() {
                    anchors[pos + k] = ch;
                }
            }
        }
    }
    let anchor_str: String = anchors.into_iter().collect();
    let anchor_str = anchor_str.trim_end();
    if use_color {
        out.push_str(&anchor_str.dimmed().to_string());
    } else {
        out.push_str(anchor_str);
    }
    out.push_str("\n\n");

    let max_tok_w = units
        .iter()
        .map(|u| UnicodeWidthStr::width(u.text.as_str()))
        .max()
        .unwrap_or(0)
        .min(20);
    for (idx, u) in units.iter().enumerate() {
        let tok_w = UnicodeWidthStr::width(u.text.as_str());
        let pad = max_tok_w.saturating_sub(tok_w);
        let badge_styled = colorize_badge(&u.badge, u.kind, use_color);
        let prefix = format!("  [{:>2}] {}{}", idx + 1, u.text, " ".repeat(pad));
        let line = format!("{prefix}  {}  {badge_styled}", u.label);
        if UnicodeWidthStr::width(strip_ansi_basic(&line).as_str()) <= opts.width {
            out.push_str(&line);
            out.push('\n');
        } else {
            out.push_str(&format!("{prefix}  {}\n", u.label));
            out.push_str(&format!("       {badge_styled}\n"));
        }
    }
}

fn colorize_command_line(line: &str, units: &[DisplayUnit], use_color: bool) -> String {
    if !use_color {
        return line.to_string();
    }
    // Simple non-overlapping byte-range coloring on the command string.
    let mut out = String::new();
    let mut cursor = 0usize;
    for u in units {
        // Map display columns back conservatively by scanning char widths.
        let byte_start = display_col_to_byte(line, u.col_start);
        let byte_end = display_col_to_byte(line, u.col_end);
        if byte_start < cursor || byte_end <= byte_start || byte_end > line.len() {
            continue;
        }
        out.push_str(&line[cursor..byte_start]);
        let seg = &line[byte_start..byte_end];
        let styled = match u.kind {
            SpanKind::Command | SpanKind::Subcommand => seg.cyan().bold().to_string(),
            SpanKind::ShortFlag | SpanKind::LongFlag => seg.green().to_string(),
            SpanKind::Operator | SpanKind::Redirection => seg.yellow().to_string(),
            SpanKind::EnvAssignment => seg.magenta().to_string(),
            SpanKind::Unmatched => seg.red().underline().to_string(),
            _ => seg.to_string(),
        };
        out.push_str(&styled);
        cursor = byte_end;
    }
    out.push_str(&line[cursor..]);
    out
}

fn display_col_to_byte(line: &str, target_col: usize) -> usize {
    let mut col = 0usize;
    for (idx, ch) in line.char_indices() {
        if col >= target_col {
            return idx;
        }
        col += unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
    }
    line.len()
}

fn colorize_badge(badge: &str, kind: SpanKind, use_color: bool) -> String {
    if !use_color {
        return badge.to_string();
    }
    if kind == SpanKind::Unmatched {
        badge.red().to_string()
    } else if badge.starts_with("[corpus:") {
        badge.yellow().to_string()
    } else if badge.starts_with("[remote man:") {
        badge.cyan().to_string()
    } else if badge.starts_with("[local --help:") {
        badge.blue().to_string()
    } else {
        badge.dimmed().to_string()
    }
}

pub fn wrap_words(text: &str, max_width: usize) -> Vec<String> {
    if max_width == 0 {
        return vec![text.to_string()];
    }
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut cur_w = 0usize;

    for word in text.split_whitespace() {
        let w = UnicodeWidthStr::width(word);
        if current.is_empty() {
            current.push_str(word);
            cur_w = w;
        } else if cur_w + 1 + w <= max_width {
            current.push(' ');
            current.push_str(word);
            cur_w += 1 + w;
        } else {
            lines.push(std::mem::take(&mut current));
            current.push_str(word);
            cur_w = w;
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

fn strip_ansi_basic(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            for next in chars.by_ref() {
                if next == 'm' {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ByteSpan, SourceProvenance};
    use crate::render::{ColorPolicy, OutputFormat};

    fn make_tar_explanation() -> Explanation {
        let src = SourceProvenance::LocalMan {
            page: "tar".into(),
            section: 1,
            path: "/usr/share/man/man1/tar.1".into(),
            os_label: "macOS 15".into(),
        };
        let input = "tar -xzf app.tgz -C /opt".to_string();
        Explanation::new(
            input,
            vec![
                ExplainedSpan {
                    span: ByteSpan::new(0, 3),
                    text: "tar".into(),
                    kind: SpanKind::Command,
                    summary: "manipulate tape archives".into(),
                    description: None,
                    source: src.clone(),
                    group_id: None,
                    depth: 0,
                },
                ExplainedSpan {
                    span: ByteSpan::new(5, 6),
                    text: "x".into(),
                    kind: SpanKind::ShortFlag,
                    summary: "extract files from an archive".into(),
                    description: None,
                    source: src.clone(),
                    group_id: None,
                    depth: 0,
                },
                ExplainedSpan {
                    span: ByteSpan::new(6, 7),
                    text: "z".into(),
                    kind: SpanKind::ShortFlag,
                    summary: "filter the archive through gzip".into(),
                    description: None,
                    source: src.clone(),
                    group_id: None,
                    depth: 0,
                },
                ExplainedSpan {
                    span: ByteSpan::new(7, 8),
                    text: "f".into(),
                    kind: SpanKind::ShortFlag,
                    summary: "read/write archive file (app.tgz)".into(),
                    description: None,
                    source: src.clone(),
                    group_id: Some(1),
                    depth: 0,
                },
                ExplainedSpan {
                    span: ByteSpan::new(9, 16),
                    text: "app.tgz".into(),
                    kind: SpanKind::FlagArgument,
                    summary: "archive file operand".into(),
                    description: None,
                    source: src.clone(),
                    group_id: Some(1),
                    depth: 0,
                },
                ExplainedSpan {
                    span: ByteSpan::new(17, 19),
                    text: "-C".into(),
                    kind: SpanKind::ShortFlag,
                    summary: "change directory before unpacking".into(),
                    description: None,
                    source: src.clone(),
                    group_id: Some(2),
                    depth: 0,
                },
                ExplainedSpan {
                    span: ByteSpan::new(20, 24),
                    text: "/opt".into(),
                    kind: SpanKind::FlagArgument,
                    summary: "target directory".into(),
                    description: None,
                    source: src,
                    group_id: Some(2),
                    depth: 0,
                },
            ],
            vec![],
        )
    }

    #[test]
    fn diagram_stems_never_cross_and_align_exact() {
        let expl = make_tar_explanation();
        let out = render_diagram(
            &expl,
            RenderOptions {
                format: OutputFormat::Diagram,
                color: ColorPolicy::Never,
                width: 100,
                full: false,
                is_tty: true,
            },
        );
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[0], "tar -xzf app.tgz -C /opt");
        assert_eq!(lines[1], "└┬┘  ││└───┬───┘ └──┬──┘");
        let stems: Vec<usize> = lines[1]
            .chars()
            .enumerate()
            .filter_map(|(i, c)| matches!(c, '┬' | '┤' | '│').then_some(i))
            .collect();
        assert_eq!(stems, vec![1, 5, 6, 11, 20]);
        for (row_idx, &target) in stems.iter().rev().enumerate() {
            let chars: Vec<char> = lines[2 + row_idx].chars().collect();
            assert_eq!(chars[target], '└');
        }
    }

    #[test]
    fn triggers_footnote_mode_on_narrow_terminal() {
        let expl = make_tar_explanation();
        let out = render_diagram(
            &expl,
            RenderOptions {
                format: OutputFormat::Diagram,
                color: ColorPolicy::Never,
                width: 50,
                full: false,
                is_tty: true,
            },
        );
        assert!(out.contains("[ 1]"));
        assert!(out.contains("local man: tar(1)"));
    }

    #[test]
    fn handles_wide_cjk_display_columns() {
        let input = "echo 日本語 -n";
        let expl = Explanation::new(
            input.to_string(),
            vec![
                ExplainedSpan {
                    span: ByteSpan::new(0, 4),
                    text: "echo".into(),
                    kind: SpanKind::Command,
                    summary: "write args".into(),
                    description: None,
                    source: SourceProvenance::ShellBuiltin {
                        shell: "posix".into(),
                        name: "echo".into(),
                    },
                    group_id: None,
                    depth: 0,
                },
                ExplainedSpan {
                    span: ByteSpan::new(input.len() - 2, input.len()),
                    text: "-n".into(),
                    kind: SpanKind::ShortFlag,
                    summary: "no newline".into(),
                    description: None,
                    source: SourceProvenance::ShellBuiltin {
                        shell: "posix".into(),
                        name: "echo".into(),
                    },
                    group_id: None,
                    depth: 0,
                },
            ],
            vec![],
        );
        let out = render_diagram(
            &expl,
            RenderOptions {
                format: OutputFormat::Diagram,
                color: ColorPolicy::Never,
                width: 100,
                full: false,
                is_tty: true,
            },
        );
        let lines: Vec<&str> = out.lines().collect();
        // `echo ` (5) + `日本語` (width 6) + ` ` (1) = col 12; `-n` is width 2 -> `└┤` at cols 12..14
        let br_width = UnicodeWidthStr::width(lines[1]);
        assert_eq!(br_width, UnicodeWidthStr::width(input));
        assert!(lines[1].ends_with("└┤"));
    }
}
