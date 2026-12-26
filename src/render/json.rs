//! Pretty-printed JSON renderer for `model::Explanation` (`schema_version: 1`).
//!
//! Key entry point: `render_json`. See `docs/user/json-output.md` and `docs/developer/rendering.md`.

use crate::model::Explanation;

/// Renders the versioned (`schema_version: 1`) JSON explanation payload.
pub fn render_json(explanation: &Explanation) -> String {
    let mut s = serde_json::to_string_pretty(explanation).unwrap_or_else(|_| "{}".to_string());
    s.push('\n');
    s
}
