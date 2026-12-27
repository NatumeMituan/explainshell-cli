//! Shell integration widget generator for Bash, Zsh, and Fish.
//!
//! Emits self-contained shell scripts via `explain init <shell>` that bind a key
//! (default `alt-e`) to explain the current command buffer inline without executing it.
//! Buffers are piped via stdin (`explain -`) so they are never shell-expanded and stdout
//! stays attached to the terminal TTY for diagram/color/width auto-detection.

use anyhow::{anyhow, Result};
use clap::ValueEnum;

/// Default portable keybinding used when `--key` is omitted.
pub const DEFAULT_KEY: &str = "alt-e";

/// Target shell for `explain init`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum InitShell {
    Bash,
    Zsh,
    Fish,
}

/// Options controlling shell integration script generation.
#[derive(Debug, Clone, Copy)]
pub struct InitOptions<'a> {
    /// Portable chord notation (e.g. `alt-e`, `ctrl-x e`) or raw shell escape sequence.
    pub key: &'a str,
    /// When `true`, emit the widget function without calling `bind`/`bindkey`.
    pub no_bind: bool,
}

/// Generates a shell integration script for `shell`.
pub fn generate_init(shell: InitShell, opts: &InitOptions<'_>) -> Result<String> {
    let seq = if opts.no_bind {
        None
    } else {
        Some(format_key_for_shell(opts.key, shell)?)
    };

    Ok(match shell {
        InitShell::Bash => render_bash(seq.as_deref()),
        InitShell::Zsh => render_zsh(seq.as_deref()),
        InitShell::Fish => render_fish(seq.as_deref()),
    })
}

/// Translates a portable key chord (or validated raw shell sequence) into the
/// key syntax expected by `shell`.
pub fn format_key_for_shell(raw: &str, shell: InitShell) -> Result<String> {
    if raw
        .chars()
        .any(|c| !c.is_ascii() || (c < ' ' && c != '\t') || c == '\x7f')
    {
        return Err(anyhow!(
            "invalid --key '{raw}': key sequence must contain only printable ASCII characters"
        ));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("invalid --key: key sequence cannot be empty"));
    }

    // Raw shell sequence mode (e.g. `\ee`, `^Xe`, `\C-xe`, `\e?`).
    if trimmed.starts_with('\\') || trimmed.starts_with('^') {
        if trimmed.chars().any(char::is_whitespace) {
            return Err(anyhow!(
                "invalid --key '{raw}': raw escape sequences cannot contain whitespace"
            ));
        }
        validate_raw_sequence(trimmed, raw, shell)?;
        return Ok(trimmed.to_string());
    }

    let tokens = split_chord_tokens(trimmed);
    if tokens.is_empty() {
        return Err(anyhow!("invalid --key: key sequence cannot be empty"));
    }

    let mut out = String::new();
    for token in tokens {
        out.push_str(&translate_chord_token(token, raw, shell)?);
    }
    Ok(out)
}

fn validate_raw_sequence(seq: &str, raw: &str, shell: InitShell) -> Result<()> {
    let forbidden: &[char] = match shell {
        InitShell::Bash => &['\'', '"'],
        InitShell::Zsh => &['\''],
        InitShell::Fish => &[';', '&', '|', '<', '>', '$', '(', ')', '`', '\'', '"'],
    };
    if let Some(ch) = seq.chars().find(|c| forbidden.contains(c)) {
        return Err(anyhow!(
            "invalid --key '{raw}': character '{ch}' is not allowed in a raw {} key sequence",
            shell_label(shell)
        ));
    }
    Ok(())
}

fn split_chord_tokens(input: &str) -> Vec<&str> {
    let bytes = input.as_bytes();
    let mut tokens = Vec::new();
    let mut start: Option<usize> = None;

    for (i, &b) in bytes.iter().enumerate() {
        let is_sep = b.is_ascii_whitespace() || (b == b',' && (i == 0 || bytes[i - 1] != b'-'));
        if is_sep {
            if let Some(s) = start.take() {
                tokens.push(&input[s..i]);
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(s) = start {
        tokens.push(&input[s..]);
    }
    tokens
}

fn translate_chord_token(token: &str, raw: &str, shell: InitShell) -> Result<String> {
    let invalid = || {
        anyhow!(
            "invalid --key '{raw}': unrecognized key chord '{token}'. Examples: 'alt-e', 'ctrl-x e', 'ctrl-g', or a shell sequence like '\\ee'"
        )
    };

    if token.len() == 1 {
        let ch = token.chars().next().unwrap();
        if !is_safe_chord_char(ch) {
            return Err(invalid());
        }
        return Ok(escape_char_for_shell(ch, shell));
    }

    let lower = token.to_ascii_lowercase();

    for prefix in ["ctrl-alt-", "alt-ctrl-", "c-m-", "m-c-"] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            if rest.len() == 1 {
                let ch = rest.as_bytes()[0] as char;
                if ch.is_ascii_alphabetic() {
                    let lo = ch.to_ascii_lowercase();
                    let up = ch.to_ascii_uppercase();
                    return Ok(match shell {
                        InitShell::Bash => format!("\\e\\C-{lo}"),
                        InitShell::Zsh => format!("\\e^{up}"),
                        InitShell::Fish => format!("\\e\\c{lo}"),
                    });
                }
            }
            return Err(invalid());
        }
    }

    for prefix in ["alt-", "meta-", "m-"] {
        if lower.starts_with(prefix) {
            let rest = &token[prefix.len()..];
            if rest.len() == 1 {
                let ch = rest.chars().next().unwrap();
                if is_safe_chord_char(ch) {
                    return Ok(format!("\\e{}", escape_char_for_shell(ch, shell)));
                }
            }
            return Err(invalid());
        }
    }

    for prefix in ["ctrl-", "c-"] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            if rest.len() == 1 {
                let ch = rest.as_bytes()[0] as char;
                let valid =
                    ch.is_ascii_alphabetic() || matches!(ch, '@' | '[' | ']' | '^' | '_' | '?');
                if valid {
                    let lo = ch.to_ascii_lowercase();
                    let up = ch.to_ascii_uppercase();
                    return Ok(match shell {
                        InitShell::Bash => format!("\\C-{lo}"),
                        InitShell::Zsh => format!("^{up}"),
                        InitShell::Fish => match lo {
                            '@' => "\\x00".to_string(),
                            '[' => "\\x1b".to_string(),
                            ']' => "\\x1d".to_string(),
                            '^' => "\\x1e".to_string(),
                            '_' => "\\x1f".to_string(),
                            '?' => "\\x7f".to_string(),
                            _ => format!("\\c{lo}"),
                        },
                    });
                }
            }
            return Err(invalid());
        }
    }

    Err(invalid())
}

fn is_safe_chord_char(ch: char) -> bool {
    ch.is_ascii_graphic() && ch != '\'' && ch != '"'
}

fn escape_char_for_shell(ch: char, shell: InitShell) -> String {
    match shell {
        InitShell::Bash | InitShell::Zsh => {
            if ch == '\\' {
                "\\\\".to_string()
            } else {
                ch.to_string()
            }
        }
        InitShell::Fish => {
            if ch.is_ascii_alphanumeric() || "-_./:=@+!,".contains(ch) {
                ch.to_string()
            } else {
                format!("\\{ch}")
            }
        }
    }
}

fn shell_label(shell: InitShell) -> &'static str {
    match shell {
        InitShell::Bash => "bash",
        InitShell::Zsh => "zsh",
        InitShell::Fish => "fish",
    }
}

fn render_bash(key: Option<&str>) -> String {
    let mut s = String::from(
        "# explainshell-cli shell integration widget for Bash (requires Bash 4.0+)\n\
         # Add to ~/.bashrc: eval \"$(explain init bash)\"\n",
    );
    if key.is_none() {
        s.push_str("# Bind manually: bind -x '\"\\ee\": _explain_buffer_widget'\n");
    }
    s.push_str(
        r#"if (( BASH_VERSINFO[0] < 4 )); then
    printf 'explain: bash 4.0+ is required for the shell widget (found %s)\n' "$BASH_VERSION" >&2
else
    _explain_buffer_widget() {
        local rc=$?
        local buf="${READLINE_LINE:-}"
        if [[ -z "${buf//[[:space:]]/}" ]]; then
            return "$rc"
        fi
        printf '\n'
        local -a extra_opts=()
        if [[ -n "${EXPLAIN_WIDGET_OPTS:-}" ]]; then
            read -r -a extra_opts <<< "$EXPLAIN_WIDGET_OPTS"
        fi
        if (( ${#extra_opts[@]} > 0 )); then
            printf '%s' "$buf" | command explain "${extra_opts[@]}" - || true
        else
            printf '%s' "$buf" | command explain - || true
        fi
        return "$rc"
    }
"#,
    );
    if let Some(k) = key {
        s.push_str(&format!(
            "    if [[ $- == *i* ]]; then\n\
             \x20       bind -m emacs -x '\"{k}\": _explain_buffer_widget'\n\
             \x20       bind -m vi-insert -x '\"{k}\": _explain_buffer_widget'\n\
             \x20       bind -m vi-command -x '\"{k}\": _explain_buffer_widget'\n\
             \x20   fi\n"
        ));
    }
    s.push_str("fi\n");
    s
}

fn render_zsh(key: Option<&str>) -> String {
    let mut s = String::from(
        "# explainshell-cli shell integration widget for Zsh\n\
         # Add to ~/.zshrc: eval \"$(explain init zsh)\"\n",
    );
    if key.is_none() {
        s.push_str("# Bind manually: bindkey '\\ee' explain-buffer\n");
    }
    s.push_str(
        r#"_explain_buffer_widget() {
    emulate -L zsh
    [[ -z "${BUFFER//[[:space:]]/}" ]] && return 0
    local -a extra_opts
    if [[ -n "${EXPLAIN_WIDGET_OPTS:-}" ]]; then
        extra_opts=(${(Q)${(z)EXPLAIN_WIDGET_OPTS}})
    fi
    zle -I
    printf '%s' "$BUFFER" | command explain "${extra_opts[@]}" - || true
    return 0
}
zle -N explain-buffer _explain_buffer_widget
"#,
    );
    if let Some(k) = key {
        s.push_str(&format!(
            "bindkey -M emacs '{k}' explain-buffer\n\
             bindkey -M viins '{k}' explain-buffer\n\
             bindkey -M vicmd '{k}' explain-buffer\n"
        ));
    }
    s
}

fn render_fish(key: Option<&str>) -> String {
    let mut s = String::from(
        "# explainshell-cli shell integration widget for Fish\n\
         # Add to ~/.config/fish/config.fish: explain init fish | source\n",
    );
    if key.is_none() {
        s.push_str("# Bind manually: bind \\ee _explain_buffer_widget\n");
    }
    s.push_str(
        r#"function _explain_buffer_widget --description 'Explain the current command buffer inline without executing it'
    set -l buf (commandline | string collect)
    if not string match -qr '\S' -- "$buf"
        return 0
    end
    set -l extra_opts
    if set -q EXPLAIN_WIDGET_OPTS
        if test (count $EXPLAIN_WIDGET_OPTS) -gt 1
            set extra_opts $EXPLAIN_WIDGET_OPTS
        else if test -n "$EXPLAIN_WIDGET_OPTS"
            set extra_opts (string split --no-empty ' ' -- "$EXPLAIN_WIDGET_OPTS")
        end
    end
    set -l line (commandline --line)
    set -l total (count (commandline))
    set -l down (math "$total - $line + 1")
    if test "$down" -gt 0
        string >&2 repeat -N \n --count=$down
    end
    printf '\e[J' >&2
    printf '%s' "$buf" | command explain $extra_opts - >&2
    if functions -q fish_prompt
        set -l prompt_lines (count (fish_prompt))
        if test "$prompt_lines" -gt 1
            string >&2 repeat -N \n --count=(math "$prompt_lines - 1")
        end
    end
    if test "$line" -gt 1
        string >&2 repeat -N \n --count=(math "$line - 1")
    end
    commandline -f repaint
    return 0
end
"#,
    );
    if let Some(k) = key {
        s.push_str(&format!(
            "if status is-interactive\n\
             \x20   for mode in default insert\n\
             \x20       bind -M $mode {k} _explain_buffer_widget\n\
             \x20   end\n\
             end\n"
        ));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_portable_chords_across_shells() {
        let cases = [
            ("alt-e", "\\ee", "\\ee", "\\ee"),
            ("alt-?", "\\e?", "\\e?", "\\e\\?"),
            ("meta-h", "\\eh", "\\eh", "\\eh"),
            ("ctrl-g", "\\C-g", "^G", "\\cg"),
            ("ctrl-x e", "\\C-xe", "^Xe", "\\cxe"),
            ("ctrl-x,e", "\\C-xe", "^Xe", "\\cxe"),
            ("ctrl-x ?", "\\C-x?", "^X?", "\\cx\\?"),
            ("ctrl-x ctrl-e", "\\C-x\\C-e", "^X^E", "\\cx\\ce"),
            ("ctrl-alt-e", "\\e\\C-e", "\\e^E", "\\e\\ce"),
            ("ctrl-?", "\\C-?", "^?", "\\x7f"),
            ("ctrl-_", "\\C-_", "^_", "\\x1f"),
            ("ctrl-]", "\\C-]", "^]", "\\x1d"),
            ("alt-,", "\\e,", "\\e,", "\\e,"),
        ];

        for (input, bash, zsh, fish) in cases {
            assert_eq!(
                format_key_for_shell(input, InitShell::Bash).unwrap(),
                bash,
                "bash mismatch for {input}"
            );
            assert_eq!(
                format_key_for_shell(input, InitShell::Zsh).unwrap(),
                zsh,
                "zsh mismatch for {input}"
            );
            assert_eq!(
                format_key_for_shell(input, InitShell::Fish).unwrap(),
                fish,
                "fish mismatch for {input}"
            );
        }
    }

    #[test]
    fn passes_through_safe_raw_sequences() {
        for raw in ["\\ee", "^Xe", "\\C-xe", "\\e?"] {
            assert_eq!(format_key_for_shell(raw, InitShell::Bash).unwrap(), raw);
            assert_eq!(format_key_for_shell(raw, InitShell::Zsh).unwrap(), raw);
            assert_eq!(format_key_for_shell(raw, InitShell::Fish).unwrap(), raw);
        }
    }

    #[test]
    fn rejects_invalid_and_unsafe_keys() {
        let common_bad = [
            "", "   ", "alt-e\n", "alt-e\r", "alt-'", "\"", "super-e", "foo",
        ];
        for bad in common_bad {
            assert!(
                format_key_for_shell(bad, InitShell::Bash).is_err(),
                "expected bash error for {bad:?}"
            );
            assert!(
                format_key_for_shell(bad, InitShell::Zsh).is_err(),
                "expected zsh error for {bad:?}"
            );
            assert!(
                format_key_for_shell(bad, InitShell::Fish).is_err(),
                "expected fish error for {bad:?}"
            );
        }

        assert!(format_key_for_shell("\\ee;echo", InitShell::Fish).is_err());
        assert!(format_key_for_shell("\\ee$(id)", InitShell::Fish).is_err());
        assert!(format_key_for_shell("\\ee\"x", InitShell::Bash).is_err());
        assert!(format_key_for_shell("\\ee'x", InitShell::Bash).is_err());
        assert!(format_key_for_shell("\\ee'x", InitShell::Zsh).is_err());
        assert!(format_key_for_shell("\\e e", InitShell::Zsh).is_err());
    }

    #[test]
    fn generate_init_respects_key_and_no_bind() {
        for shell in [InitShell::Bash, InitShell::Zsh, InitShell::Fish] {
            let default_script = generate_init(
                shell,
                &InitOptions {
                    key: DEFAULT_KEY,
                    no_bind: false,
                },
            )
            .unwrap();
            assert!(default_script.contains("_explain_buffer_widget"));
            assert!(default_script.contains("EXPLAIN_WIDGET_OPTS"));
            assert!(default_script.contains("command explain"));

            let custom = generate_init(
                shell,
                &InitOptions {
                    key: "ctrl-x e",
                    no_bind: false,
                },
            )
            .unwrap();
            match shell {
                InitShell::Bash => {
                    assert!(
                        custom.contains(r#"bind -m emacs -x '"\C-xe": _explain_buffer_widget'"#)
                    );
                    assert!(custom
                        .contains(r#"bind -m vi-insert -x '"\C-xe": _explain_buffer_widget'"#));
                    assert!(custom
                        .contains(r#"bind -m vi-command -x '"\C-xe": _explain_buffer_widget'"#));
                }
                InitShell::Zsh => {
                    assert!(custom.contains("bindkey -M emacs '^Xe' explain-buffer"));
                    assert!(custom.contains("bindkey -M viins '^Xe' explain-buffer"));
                    assert!(custom.contains("bindkey -M vicmd '^Xe' explain-buffer"));
                }
                InitShell::Fish => {
                    assert!(custom.contains("bind -M $mode \\cxe _explain_buffer_widget"));
                }
            }

            let unbound = generate_init(
                shell,
                &InitOptions {
                    key: DEFAULT_KEY,
                    no_bind: true,
                },
            )
            .unwrap();
            let active_lines: Vec<&str> = unbound
                .lines()
                .filter(|l| !l.trim_start().starts_with('#'))
                .collect();
            let active_body = active_lines.join("\n");
            assert!(!active_body.contains("bind -m"));
            assert!(!active_body.contains("bind -M"));
            assert!(!active_body.contains("bindkey -M"));
        }
    }
}
