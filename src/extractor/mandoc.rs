//! Primary manpage renderer delegating to the system `mandoc` binary when available.
//!
//! Checks availability once via `mandoc -T ascii` on null stdin (avoiding `-V`, which exits `5`
//! on macOS/BSD). See `docs/developer/resolution-and-extraction.md`.

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

/// Checks once per process whether `mandoc` is installed and executable.
pub fn is_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        // Note: macOS/BSD `mandoc` has no `-V` flag and exits 5 on unknown options;
        // invoking `mandoc -T ascii` with empty stdin exits 0 everywhere `mandoc` exists.
        Command::new("mandoc")
            .args(["-T", "ascii"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    })
}

/// Renders raw roff (`man` or `mdoc`) source via `mandoc -T ascii -O width=120`.
/// Returns `None` if `mandoc` is unavailable or fails.
pub fn render_with_mandoc(source: &str) -> Option<String> {
    if !is_available() {
        return None;
    }
    let mut child = Command::new("mandoc")
        .args(["-T", "ascii", "-O", "width=120", "-c"])
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    if let Some(mut stdin) = child.stdin.take() {
        // Ignore broken pipe if mandoc exits early on malformed input.
        let _ = stdin.write_all(source.as_bytes());
    }
    let output = child.wait_with_output().ok()?;
    if !output.status.success() && output.stdout.is_empty() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}
