//! Compound wrapper command unwrapping registry (`env`, `sudo`, `doas`, `timeout`, `xargs`, etc.).
//!
//! Key type: `WrapperKind` with `from_command_name`, `flag_takes_arg`, and `leading_positionals`.
//! See `docs/developer/parsing-and-matching.md`.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WrapperKind {
    Env,
    Sudo,
    Doas,
    Time,
    Nice,
    Nohup,
    Command,
    Builtin,
    Exec,
    Timeout,
    Watch,
    Xargs,
    ShellDashC,
}

impl WrapperKind {
    pub fn from_command_name(name: &str) -> Option<Self> {
        match name {
            "env" => Some(Self::Env),
            "sudo" => Some(Self::Sudo),
            "doas" => Some(Self::Doas),
            "time" => Some(Self::Time),
            "nice" => Some(Self::Nice),
            "nohup" => Some(Self::Nohup),
            "command" => Some(Self::Command),
            "builtin" => Some(Self::Builtin),
            "exec" => Some(Self::Exec),
            "timeout" => Some(Self::Timeout),
            "watch" => Some(Self::Watch),
            "xargs" => Some(Self::Xargs),
            "sh" | "bash" | "zsh" | "dash" | "ksh" => Some(Self::ShellDashC),
            _ => None,
        }
    }

    /// Flags known to take a required separate argument when unwrapping.
    pub fn flag_takes_arg(self, flag: &str) -> bool {
        match self {
            Self::Env => matches!(
                flag,
                "-u" | "-C" | "-S" | "--unset" | "--chdir" | "--split-string"
            ),
            Self::Sudo => matches!(
                flag,
                "-u" | "-g"
                    | "-h"
                    | "-p"
                    | "-r"
                    | "-t"
                    | "-U"
                    | "-C"
                    | "-D"
                    | "--user"
                    | "--group"
                    | "--host"
                    | "--prompt"
                    | "--chdir"
            ),
            Self::Doas => matches!(flag, "-u" | "-C"),
            Self::Nice => matches!(flag, "-n" | "--adjustment"),
            Self::Timeout => matches!(flag, "-s" | "-k" | "--signal" | "--kill-after"),
            Self::Watch => matches!(flag, "-n" | "--interval"),
            Self::Xargs => matches!(
                flag,
                "-I" | "-L"
                    | "-l"
                    | "-n"
                    | "-P"
                    | "-s"
                    | "-d"
                    | "-a"
                    | "-E"
                    | "-J"
                    | "--replace"
                    | "--max-lines"
                    | "--max-args"
                    | "--max-procs"
                    | "--delimiter"
                    | "--arg-file"
                    | "--eof"
            ),
            Self::Exec => matches!(flag, "-a"),
            Self::ShellDashC => matches!(flag, "-c" | "-o" | "+o"),
            _ => false,
        }
    }

    /// Number of mandatory positional operands before the wrapped command begins
    /// (e.g. `timeout 5s cmd` has 1 mandatory positional: duration).
    pub fn leading_positionals(self) -> usize {
        match self {
            Self::Timeout => 1,
            _ => 0,
        }
    }
}
