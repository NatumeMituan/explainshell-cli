//! Line-oriented `plain` renderer suited for pipes, CI logs, and narrow terminals.
//!
//! Collapses grouped flag + argument spans and appends `hint:` diagnostics.
//! Key entry point: `render_plain`. See `docs/developer/rendering.md`.

use owo_colors::OwoColorize;
use unicode_width::UnicodeWidthStr;

use crate::model::{ExplainedSpan, Explanation, SpanKind};
use crate::render::RenderOptions;

/// Renders line-oriented output suited for pipes, CI logs, and narrow terminals.
pub fn render_plain(explanation: &Explanation, opts: RenderOptions) -> String {
    let use_color = opts.should_use_color();
    let mut out = String::new();
    out.push_str(&explanation.input);
    out.push_str("\n\n");

    let items = collapse_grouped(&explanation.spans);
    let max_tok_w = items
        .iter()
        .map(|item| UnicodeWidthStr::width(item.display_text.as_str()))
        .max()
        .unwrap_or(0)
        .min(24);

    let max_desc_w = items
        .iter()
        .map(|item| UnicodeWidthStr::width(item.text.as_str()))
        .max()
        .unwrap_or(0)
        .min(52);

    for item in &items {
        let tok_w = UnicodeWidthStr::width(item.display_text.as_str());
        let tok_pad = max_tok_w.saturating_sub(tok_w);
        let tok_styled = if use_color {
            match item.kind {
                SpanKind::Command | SpanKind::Subcommand => {
                    item.display_text.cyan().bold().to_string()
                }
                SpanKind::ShortFlag | SpanKind::LongFlag => item.display_text.green().to_string(),
                SpanKind::Operator | SpanKind::Redirection => {
                    item.display_text.yellow().to_string()
                }
                SpanKind::Unmatched => item.display_text.red().to_string(),
                _ => item.display_text.clone(),
            }
        } else {
            item.display_text.clone()
        };

        let desc_w = UnicodeWidthStr::width(item.text.as_str());
        let desc_pad = max_desc_w.saturating_sub(desc_w);
        let badge = format!("[{}]", item.badge);
        let badge_styled = if use_color {
            if item.kind == SpanKind::Unmatched {
                badge.red().to_string()
            } else if badge.starts_with("[corpus:") {
                badge.yellow().to_string()
            } else if badge.starts_with("[remote man:") {
                badge.cyan().to_string()
            } else {
                badge.dimmed().to_string()
            }
        } else {
            badge
        };

        let indent = "  ".repeat(item.depth as usize);
        out.push_str(&format!(
            "  {indent}{tok_styled}{}  {}{}  {badge_styled}\n",
            " ".repeat(tok_pad),
            item.text,
            " ".repeat(desc_pad),
        ));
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

struct PlainItem {
    display_text: String,
    text: String,
    kind: SpanKind,
    badge: String,
    depth: u8,
}

fn collapse_grouped(spans: &[ExplainedSpan]) -> Vec<PlainItem> {
    let mut items = Vec::new();
    let mut i = 0;
    while i < spans.len() {
        let s = &spans[i];
        if let Some(gid) = s.group_id {
            let mut end_idx = i;
            let mut joined = s.text.clone();
            let mut primary = s;
            while end_idx + 1 < spans.len() && spans[end_idx + 1].group_id == Some(gid) {
                end_idx += 1;
                joined.push(' ');
                joined.push_str(&spans[end_idx].text);
                if primary.kind == SpanKind::FlagArgument
                    && spans[end_idx].kind != SpanKind::FlagArgument
                {
                    primary = &spans[end_idx];
                }
            }
            let display = if primary.kind == SpanKind::ShortFlag && !joined.starts_with('-') {
                format!("-{joined}")
            } else {
                joined
            };
            items.push(PlainItem {
                display_text: display,
                text: primary.summary.clone(),
                kind: primary.kind,
                badge: primary.source.display_badge(),
                depth: primary.depth,
            });
            i = end_idx + 1;
            continue;
        }
        let display = if s.kind == SpanKind::ShortFlag && !s.text.starts_with('-') {
            format!("-{}", s.text)
        } else {
            s.text.clone()
        };
        items.push(PlainItem {
            display_text: display,
            text: s.summary.clone(),
            kind: s.kind,
            badge: s.source.display_badge(),
            depth: s.depth,
        });
        i += 1;
    }
    items
}
