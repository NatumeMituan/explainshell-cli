[Docs home](../README.md) › User guide › Usage

# Usage

`explain` parses a shell command line, resolves documentation for every command, flag, builtin, and operator, and prints where each explanation came from.

## Three ways to pass a command

### 1. Quoted command string (recommended)

Quote the whole command line whenever it contains pipes (`|`), operators (`&&`, `||`, `;`), redirections (`2>/dev/null`), or variables. This prevents your shell from executing or expanding them.

```sh
explain "FOO=1 sudo -u www-data find /var/log -name '*.log' -exec rm -f {} + 2>/dev/null"
```

### 2. Argument passthrough (`--`)

Use `--` when you do not want to quote a simple command and its arguments:

```sh
explain -- grep -rn "TODO" src/
```

Note that your shell still expands globs and interprets pipes/redirections before `explain` sees them.

### 3. Standard input (`-`)

Pipe a command into `explain -`:

```sh
echo "sed -i 's/foo/bar/g' file.txt" | explain -
```

## Put global options before the command

Always place `explain`'s own flags **before** the command string:

```sh
# Correct
explain --format plain --width 100 "tar -xzf app.tgz -C /opt"

# Wrong — --format and diagram are explained as part of the command
explain "tar -xzf app.tgz -C /opt" --format diagram
```

## Shell integration widget

Add a keybinding to explain the command currently typed in your prompt **inline without executing it**. Your buffer is preserved so you can inspect the explanation and keep editing.

```sh
# Zsh (~/.zshrc)
eval "$(explain init zsh)"

# Bash 4.0+ (~/.bashrc)
eval "$(explain init bash)"

# Fish (~/.config/fish/config.fish)
explain init fish | source
```

Press **`Alt-E`** (default) on a non-empty command line to render the explanation directly below your prompt. Pressing it on an empty prompt is a no-op.

- **Custom keybinding:** Pass `--key` using portable chord notation (for example, `explain init zsh --key 'ctrl-x e'`, useful on macOS if Option is not mapped to Meta/Esc — see [Troubleshooting](troubleshooting.md#why-doesnt-alt-e-trigger-the-shell-widget)) or a raw shell escape sequence (`\ee`, `^Xe`).
- **Bind manually:** Pass `--no-bind` to define `_explain_buffer_widget` (and Zsh's `explain-buffer` widget) without registering any keybinding.
- **Extra `explain` flags:** Set `EXPLAIN_WIDGET_OPTS` in your shell environment, e.g. `export EXPLAIN_WIDGET_OPTS="--full --offline"` (or `set -gx EXPLAIN_WIDGET_OPTS --full --offline` in Fish).
- **Bash version note:** macOS ships `/bin/bash` 3.2, which lacks `READLINE_LINE`; the Bash widget requires Bash 4.0+ and prints a clear message instead of breaking shell startup on older versions.

## Output formats

Choose a format with `--format`:

- **`auto` (default):** picks `diagram` when stdout is a TTY, the terminal width is at least `50` columns, and the input has at most `3` lines. Otherwise it uses `plain` (so piping output stays clean).
- **`diagram`:** Unicode connector diagram beneath the command line. Automatically degrades to footnote mode when lines would be too narrow or overlap, and falls back to `plain` if width < `50` or input has > `3` lines.
- **`plain`:** line-oriented summary table suited for pipes, logs, and narrow terminals.
- **`json`:** pretty-printed, machine-readable JSON (`schema_version: 1`). See [JSON output](json-output.md).

## Reading the diagram

Captured on macOS (`explain --offline --help-fallback never --format diagram --width 100 "tar -xzf app.tgz -C /opt"`):

```text
tar -xzf app.tgz -C /opt
└┬┘  ││└───┬───┘ └──┬──┘
 │   ││    │        └─ In c and r mode, this changes the directory before adding the following files
 │   ││    │           (/opt)  [local man: tar(1) · macOS]
 │   ││    └─ Read the archive from or write the archive to the specified file (app.tgz)
 │   ││       [local man: tar(1) · macOS]
 │   │└─ (c mode only) Compress the resulting archive with gzip(1)  [local man: tar(1) · macOS]
 │   └─ Extract to disk from the archive  [local man: tar(1) · macOS]
 └─ manipulate tape archives  [local man: tar(1) · macOS]
```

- **Brackets and stems:** Each token (or clustered flag letter like `x` and `z`) connects straight down to its description. Stems terminate strictly right-to-left, so lines never cross.
- **Grouped flags and arguments:** Flags that consume an argument (like `-f app.tgz` and `-C /opt`) share a single bracket spanning both tokens, with the argument appended in parentheses.
- **Footnote mode:** When a command is too wide for inline stems, `explain` prints numbered anchors below the command line and lists explanations underneath.

Example of footnote mode (captured on macOS with `explain --offline --help-fallback never --format diagram --width 100 "FOO=1 sudo -u www-data find /var/log -name '*.log' -exec rm -f {} + 2>/dev/null"`):

```text
FOO=1 sudo -u www-data find /var/log -name '*.log' -exec rm -f {} + 2>/dev/null
  1    2        3       4      5           6         7    8  9  1011     12

  [ 1] FOO=1          set environment variable FOO for this command  [shell: grammar]
  [ 2] sudo           execute a command as another user  [local man: sudo(8) · macOS]
  [ 3] -u www-data    Run the command as a user other than the default target user (usually root) (www-data)
       [local man: sudo(8) · macOS]
  [ 4] find           walk a file hierarchy  [local man: find(1) · macOS]
  [ 5] /var/log       operand (/var/log) for find  [local man: find(1) · macOS]
  [ 6] -name '*.log'  match filename against shell wildcard pattern  [local man: find(1) · macOS]
  [ 7] -exec          execute command for each matched file (end with ; or +)
       [local man: find(1) · macOS]
  [ 8] rm             remove directory entries  [local man: rm(1) · macOS]
  [ 9] -f             Attempt to remove the files without prompting for confirmation, regardless of…
       [local man: rm(1) · macOS]
  [10] {}             replaced with matched pathname(s)  [local man: find(1) · macOS]
  [11] +              batch matched paths into one invocation  [local man: find(1) · macOS]
  [12] 2>/dev/null    redirect stderr to /dev/null (discard error output)  [shell: grammar]
```

## Reading the plain format

Captured on macOS (`explain --offline --help-fallback never --format plain "tar -xzf app.tgz -C /opt"`):

```text
tar -xzf app.tgz -C /opt

  tar         manipulate tape archives                              [local man: tar(1) · macOS]
  -x          Extract to disk from the archive                      [local man: tar(1) · macOS]
  -z          (c mode only) Compress the resulting archive with gzip(1)  [local man: tar(1) · macOS]
  -f app.tgz  Read the archive from or write the archive to the specified file (app.tgz)  [local man: tar(1) · macOS]
  -C /opt     In c and r mode, this changes the directory before adding the following files (/opt)  [local man: tar(1) · macOS]
```

## Source provenance badges

Every span ends with a bracketed badge showing exactly where the explanation came from:

| Badge | Meaning |
|---|---|
| `[shell: &&]` / `[shell: grammar]` | Built-in shell operator, keyword, redirection, env assignment, or substitution. |
| `[shell builtin: set (posix)]` | Built-in shell command (POSIX, Bash, Zsh, or Fish) bundled with `explain`. |
| `[local man: tar(1) · macOS]` | Man page installed on your machine (matches your actual OS flags). |
| `[local --help: docker compose up]` | Parsed from the installed binary's `--help` output. |
| `[corpus: ubuntu-24.04 · systemctl(1)]` | Loaded from an installed offline SQLite corpus pack. |
| `[remote man: ubuntu · systemctl(1)]` | Fetched on demand from an official upstream manpage server (or its local cache). |
| `[unmatched]` | No documentation was found for this token (tokens are never silently dropped). |

## Hints

When a command or flag cannot be matched locally, `explain` may print a `hint:` line beneath the output with a suggested follow-up command:

Captured on macOS (`explain --offline --help-fallback never --format plain "systemctl restart nginx"`):

```text
systemctl restart nginx

  systemctl  no documentation found for 'systemctl'  [unmatched]
  restart    argument (restart)                      [unmatched]
  nginx      argument (nginx)                        [unmatched]

hint: 'systemctl' was not found on macOS 27. If this command is for another OS, specify --os (ubuntu, arch, freebsd, macos).
      Re-run with: explain --os ubuntu "systemctl restart nginx"
```

When an installed corpus pack defines a flag that your local man page does not (for example, GNU `sed --in-place` on macOS), `explain` emits an `os_mismatch` hint suggesting `explain --corpus <pack> "<command>"`.

When a shell builtin flag is missing from the active shell dialect but defined in another (for example, running `explain --shell posix "type -q git"` when `-q` belongs to Fish's `type`), `explain` emits a `shell_mismatch` hint suggesting `explain --shell <dialect> "<command>"`.

## Display options

- **`--full`:** expands full option descriptions instead of concise single-line summaries in inline `diagram` mode (and `json` always includes both). Footnote diagrams and `plain` output always show single-line summaries.
- **`--width <N>`:** overrides detected terminal width (minimum `20`).
- **`--color auto|always|never`:** controls ANSI colors. In `auto` mode, color is enabled only on a TTY and disabled if `NO_COLOR` is set (even to an empty value).

## Exit codes

| Code | Meaning |
|---|---|
| `0` | Success (even when some tokens are `[unmatched]`). |
| `1` | Runtime error (for example, empty command or unsupported `--os`). |
| `2` | Shell syntax error (prints a caret diagnostic to stderr) or invalid CLI flags. |

Example syntax error:

```text
$ explain "echo 'unterminated"
syntax error: unterminated single quote at 1,6
  echo 'unterminated
  ^
```

## Common recipes

```sh
# Explain a pipeline with explicit width
explain --format diagram --width 120 "ls -la | wc -l"

# Show full man-page option descriptions
explain --full --format diagram --width 100 "tar -xzf app.tgz -C /opt"

# Query Ubuntu docs from macOS (skips local man pages)
explain --os ubuntu "systemctl restart nginx && journalctl -u nginx -f"

# Stay completely offline and never probe --help
explain --offline --source local --help-fallback never "tar -xzf app.tgz"

# Pipe JSON into jq to list unmatched flags
explain --format json "sed --in-place 's/foo/bar/g' file.txt" | jq '.spans[] | select(.kind == "unmatched")'
```

## See also

- [CLI reference](cli-reference.md) — every flag and subcommand
- [Configuration](configuration.md) — persistent defaults and cache management
- [Documentation sources & corpus packs](doc-sources-and-corpus-packs.md) — cross-OS lookup and offline packs
- [Troubleshooting](troubleshooting.md) — answers to common problems
- [Rendering](../developer/rendering.md) — optional deep-dive into diagram layout internals
