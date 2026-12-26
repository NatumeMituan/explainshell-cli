//! Curated special-syntax command quirks (`find`, `dd`, `tar`, `ps`, `chmod`).
//!
//! Key helpers: `find_primary`, `is_find_exec_trigger`, `dd_operand`, `is_legacy_tar_flags`,
//! `is_legacy_ps_flags`, and `chmod_mode`. See `docs/developer/parsing-and-matching.md`.

/// Known `find` single-dash multi-character primaries and whether they consume an argument.
pub fn find_primary(tok: &str) -> Option<(usize, &'static str)> {
    match tok {
        "-name" => Some((1, "match filename against shell wildcard pattern")),
        "-iname" => Some((1, "match filename case-insensitively against pattern")),
        "-path" | "-wholename" => Some((1, "match entire path against wildcard pattern")),
        "-ipath" => Some((1, "match entire path case-insensitively")),
        "-regex" => Some((1, "match entire path against regular expression")),
        "-type" => Some((1, "match file type (f=file, d=dir, l=symlink)")),
        "-mtime" => Some((1, "match files modified N days ago (+N older, -N newer)")),
        "-mmin" => Some((1, "match files modified N minutes ago")),
        "-atime" => Some((1, "match files accessed N days ago")),
        "-ctime" => Some((1, "match files whose status changed N days ago")),
        "-newer" => Some((1, "match files newer than reference file")),
        "-size" => Some((1, "match file size (e.g. +10M, -1G)")),
        "-perm" => Some((1, "match file permission mode bits")),
        "-user" => Some((1, "match files owned by user")),
        "-group" => Some((1, "match files owned by group")),
        "-maxdepth" => Some((1, "descend at most N directory levels")),
        "-mindepth" => Some((1, "skip matches above depth N")),
        "-inum" => Some((1, "match file inode number")),
        "-links" => Some((1, "match number of hard links")),
        "-empty" => Some((0, "match empty files and directories")),
        "-delete" => Some((0, "delete matched files or empty directories")),
        "-print" => Some((0, "print matched pathname followed by newline")),
        "-print0" => Some((0, "print matched pathname followed by NUL byte")),
        "-ls" => Some((0, "list matched files in ls -dils format")),
        "-prune" => Some((0, "do not descend into matched directory")),
        "-depth" => Some((0, "process directory contents before the directory itself")),
        "-follow" => Some((0, "dereference symbolic links")),
        "-xdev" | "-mount" => Some((0, "do not descend into directories on other filesystems")),
        "-not" => Some((0, "negate the following expression")),
        "-and" | "-a" => Some((0, "logical AND (both expressions must match)")),
        "-or" | "-o" => Some((0, "logical OR (either expression may match)")),
        "-exec" => Some((0, "execute command for each matched file (end with ; or +)")),
        "-execdir" => Some((0, "execute command from matched file's directory")),
        "-ok" => Some((0, "like -exec, but prompt user before running")),
        "-okdir" => Some((0, "like -execdir, but prompt user before running")),
        _ => None,
    }
}

/// Returns true if `cmd` is `find` and `tok` is one of its `-exec`-family triggers.
pub fn is_find_exec_trigger(tok: &str) -> bool {
    matches!(tok, "-exec" | "-execdir" | "-ok" | "-okdir")
}

/// Curated `dd` key=value operand explanations.
pub fn dd_operand(tok: &str) -> Option<String> {
    let (k, v) = tok.split_once('=')?;
    let msg = match k {
        "if" => format!("read input from file ({v})"),
        "of" => format!("write output to file ({v})"),
        "bs" => format!("set both input and output block size ({v})"),
        "ibs" => format!("set input block size ({v})"),
        "obs" => format!("set output block size ({v})"),
        "count" => format!("copy only {v} input blocks"),
        "skip" => format!("skip {v} input blocks before copying"),
        "seek" => format!("skip {v} output blocks before writing"),
        "conv" => format!("apply conversion(s) ({v})"),
        "status" => format!("control progress output level ({v})"),
        "oflag" => format!("apply output flags ({v})"),
        "iflag" => format!("apply input flags ({v})"),
        _ => return None,
    };
    Some(msg)
}

/// Detects old-style un-dashed `tar` function letter clusters (e.g. `tar xzf app.tgz`).
pub fn is_legacy_tar_flags(tok: &str) -> bool {
    if tok.is_empty() || tok.starts_with('-') || tok.len() > 8 {
        return false;
    }
    let has_action = tok
        .chars()
        .any(|c| matches!(c, 'x' | 'c' | 't' | 'r' | 'u'));
    has_action && tok.chars().all(|c| c.is_ascii_alphabetic())
}

/// Detects BSD un-dashed `ps` option clusters (e.g. `ps aux`, `ps ef`).
pub fn is_legacy_ps_flags(tok: &str) -> bool {
    matches!(tok, "aux" | "ef" | "ax" | "au" | "ux" | "alx" | "auxww")
}

/// Explains symbolic or octal `chmod` permission modes.
pub fn chmod_mode(tok: &str) -> Option<String> {
    if tok.len() >= 3 && tok.len() <= 4 && tok.chars().all(|c| ('0'..='7').contains(&c)) {
        return Some(format!("octal permission mode ({tok})"));
    }
    if tok.contains('+') || tok.contains('-') || tok.contains('=') {
        let valid_prefix = tok
            .chars()
            .take_while(|c| matches!(c, 'u' | 'g' | 'o' | 'a'))
            .count();
        let rest = &tok[valid_prefix..];
        if let Some(op) = rest.chars().next() {
            if matches!(op, '+' | '-' | '=') && rest.len() >= 2 {
                let perms = &rest[1..];
                if perms.chars().all(|c| {
                    matches!(
                        c,
                        'r' | 'w' | 'x' | 'X' | 's' | 't' | ',' | 'u' | 'g' | 'o' | '+' | '-' | '='
                    )
                }) {
                    let action = match op {
                        '+' => "add",
                        '-' => "remove",
                        '=' => "set exact",
                        _ => "change",
                    };
                    let who = if valid_prefix == 0 {
                        "default scope".to_string()
                    } else {
                        tok[..valid_prefix].to_string()
                    };
                    return Some(format!("{action} permissions ({perms}) for {who}"));
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_quirks() {
        assert_eq!(find_primary("-name").unwrap().0, 1);
        assert!(find_primary("-exec").is_some());
        assert!(dd_operand("if=/dev/zero").unwrap().contains("/dev/zero"));
        assert!(is_legacy_tar_flags("xzf"));
        assert!(!is_legacy_tar_flags("archive.tar"));
        assert!(chmod_mode("755").unwrap().contains("octal"));
        assert!(chmod_mode("u+x").unwrap().contains("add"));
    }
}
