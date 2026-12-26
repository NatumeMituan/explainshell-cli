//! Output format selection, `NO_COLOR`-aware color policy, terminal width detection, and
//! dispatch to the `diagram`, `plain`, and `json` renderers.
//!
//! Key types and entry points: `OutputFormat`, `ColorPolicy`, `RenderOptions`,
//! `detect_terminal_width`, and `render`. See `docs/developer/rendering.md`.

pub mod diagram;
pub mod json;
pub mod plain;

use std::io::IsTerminal;

use crate::model::Explanation;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    Auto,
    Diagram,
    Plain,
    Json,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorPolicy {
    Auto,
    Always,
    Never,
}

#[derive(Debug, Clone, Copy)]
pub struct RenderOptions {
    pub format: OutputFormat,
    pub color: ColorPolicy,
    pub width: usize,
    pub full: bool,
    pub is_tty: bool,
}

impl RenderOptions {
    pub fn should_use_color(self) -> bool {
        match self.color {
            ColorPolicy::Always => true,
            ColorPolicy::Never => false,
            ColorPolicy::Auto => {
                if std::env::var_os("NO_COLOR").is_some() {
                    return false;
                }
                self.is_tty
            }
        }
    }

    pub fn effective_format(self, explanation: &Explanation) -> OutputFormat {
        match self.format {
            OutputFormat::Json => OutputFormat::Json,
            OutputFormat::Plain => OutputFormat::Plain,
            OutputFormat::Diagram => OutputFormat::Diagram,
            OutputFormat::Auto => {
                if !self.is_tty || self.width < 50 || explanation.input.lines().count() > 3 {
                    OutputFormat::Plain
                } else {
                    OutputFormat::Diagram
                }
            }
        }
    }
}

pub fn detect_terminal_width(override_width: Option<usize>) -> usize {
    if let Some(w) = override_width {
        return w.max(20);
    }
    #[cfg(unix)]
    unsafe {
        let mut ws: libc::winsize = std::mem::zeroed();
        if libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut ws) == 0 && ws.ws_col > 0 {
            return ws.ws_col as usize;
        }
    }
    if let Ok(cols) = std::env::var("COLUMNS") {
        if let Ok(w) = cols.parse::<usize>() {
            if w > 0 {
                return w.max(20);
            }
        }
    }
    100
}

pub fn stdout_is_tty() -> bool {
    std::io::stdout().is_terminal()
}

pub fn render(explanation: &Explanation, opts: RenderOptions) -> String {
    match opts.effective_format(explanation) {
        OutputFormat::Json => json::render_json(explanation),
        OutputFormat::Plain => plain::render_plain(explanation, opts),
        OutputFormat::Diagram | OutputFormat::Auto => diagram::render_diagram(explanation, opts),
    }
}
