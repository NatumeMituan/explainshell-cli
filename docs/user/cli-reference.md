[Docs home](../README.md) › User guide › CLI reference

# CLI reference

Complete reference for the `explain` command, its global flags, and every subcommand.

```text
explain [OPTIONS] [ARGS]... [COMMAND]
```

> **Important:** Put global options **before** the command string. Because `[ARGS]...` captures trailing arguments, `explain "tar -xzf app.tgz" --format diagram` explains `--format diagram` as part of the command instead of passing it to `explain`. Always write:
>
> ```sh
> explain --format diagram "tar -xzf app.tgz"
> ```

## Positional arguments

| Argument | Description |
|---|---|
| `"<command>"` | A single quoted shell command string (recommended for pipes, redirections, and operators). |
| `-- <cmd> <args...>` | Argument passthrough. `explain` shell-quotes arguments as needed and explains the reconstructed command. |
| `-` | Read the command string from standard input (trailing `\r`/`\n` stripped). |

## Global options

All global options apply to the main explain mode and are accepted by clap on subcommands as well (they have no effect on `cache`, `corpus`, `completions`, `init`, `manpage`, or `setup` unless noted). `--shell` is top-level only so it does not collide with `explain setup --shell`.

| Option | Values | Default | Description |
|---|---|---|---|
| `--format <FORMAT>` | `auto`, `diagram`, `plain`, `json` | `auto` (or `default_format` in `config.toml`) | Output format. `auto` uses `diagram` when stdout is a TTY, width ≥ 50, and input has ≤ 3 lines; otherwise `plain`. |
| `--color <COLOR>` | `auto`, `always`, `never` | `auto` | ANSI color policy. `auto` enables color only on a TTY when `NO_COLOR` is unset. |
| `--width <WIDTH>` | positive integer | TTY width, then `$COLUMNS`, then `100` | Target terminal column width override (clamped to a minimum of `20`). |
| `--source <SOURCE>` | `auto`, `local`, `corpus` | `auto` | Restricts documentation lookup mode: `local` stops at local docs (no corpus or remote fetches); `corpus` skips local `man` and `--help`. |
| `--corpus <CORPUS>` | `<pack-name>` | configured `corpus_order` | Pin or prioritize a specific installed corpus pack (e.g., `ubuntu-24.04`). |
| `--os <OS>` | see aliases below | host OS | Target OS manpage source. When different from the host OS, local docs are skipped completely. |
| `--shell <SHELL>` | `auto`, `posix` (`sh`, `dash`), `bash`, `zsh`, `fish` | `auto` (or `shell` in `config.toml`) | Target shell dialect for builtin resolution and dialect-specific man pages. `auto` checks the parent shell process first, then `$SHELL`, defaulting to `posix`. *(Top-level only — not global, because `explain setup` defines its own `--shell` flag.)* |
| `--offline` | flag | off | Disable all remote manpage fetches (uses local docs, caches, and installed corpora only). Also forced if `online_fallback = false` in `config.toml`. |
| `--help-fallback <HELP_FALLBACK>` | `auto`, `always`, `never` | `auto` (or `help_fallback` in `config.toml`) | Policy for sandboxed `--help` subprocess probing when a local man page is missing. `always` relaxes the untrusted-path check. |
| `--full` | flag | off | Show full option descriptions instead of concise single-line summaries (takes effect in `diagram` output; `json` always includes both fields). |
| `--no-cache` | flag | off | Bypass reading from the local and remote JSON caches for this run (still writes through new results). |
| `-h`, `--help` | flag | — | Print help information and exit. |
| `-V`, `--version` | flag | — | Print version (`explain 0.1.0`) and exit. |

### Accepted `--os` values and aliases

Matching is case-insensitive and whitespace-trimmed:

| Canonical ID | Accepted aliases | Label |
|---|---|---|
| `ubuntu` | `ubuntu`, `ubuntu-noble`, `ubuntu-24.04`, `ubuntu24`, `debian` | Ubuntu 24.04 |
| `arch` | `arch`, `archlinux`, `arch-linux` | Arch Linux |
| `freebsd` | `freebsd`, `bsd` | FreeBSD |
| `macos` | `macos`, `mac`, `darwin`, `osx` | macOS |

## Subcommands

### `explain corpus`

Manage offline SQLite manpage corpus packs stored in the corpora directory.

#### `explain corpus fetch <OS>`

Fetch manpages from an official upstream server and build a local SQLite pack.

```text
explain corpus fetch [OPTIONS] <OS>
```

| Argument / Option | Values / Default | Description |
|---|---|---|
| `<OS>` | `ubuntu`, `arch`, `freebsd`, `macos` (or alias) | Target OS to fetch from. |
| `--all` | flag (default: off) | Fetch the full section index instead of the curated core command set (**`ubuntu` only**). |
| `--sections <SECTIONS>` | comma-separated digits (default: `1,8,6,5`) | Manpage sections to fetch. Allowed digits: `1`, `5`, `6`, `7`, `8`. |
| `--name <NAME>` | defaults to OS canonical ID (e.g., `ubuntu`) | Corpus pack identifier. |
| `--out <OUT>` | defaults to `<corpora-dir>/<name>.db` | Custom output `.db` path. If custom, the pack is not registered in `manifest.json`. |

> Note: There is no `--core` flag. Without `--all`, `corpus fetch` automatically fetches the built-in core preset (139 common utilities).

#### `explain corpus build --name <NAME> <INPUT>`

Build a SQLite corpus pack from a local directory tree of manpages or a tarball.

```text
explain corpus build [OPTIONS] --name <NAME> <INPUT>
```

| Argument / Option | Values / Default | Description |
|---|---|---|
| `<INPUT>` | path | Directory tree or `.tar`, `.tar.gz`, `.tar.xz`, `.tar.zst` archive. |
| `--name <NAME>` | required | Corpus pack identifier (e.g., `ubuntu-24.04`). |
| `--os <OS>` | default: `Linux` | Human-readable OS label recorded in pack metadata. |
| `--out <OUT>` | defaults to `<corpora-dir>/<name>.db` | Custom output `.db` path. |
| `--use-mandoc` | flag (default: off) | Use `mandoc` when available during extraction (slower than the default pure-Rust roff extractor). |

#### `explain corpus install --from <FROM> <PACK>`

Install a corpus pack (`.db` or `.db.zst`) from a local file path or HTTP(S) URL.

```text
explain corpus install [OPTIONS] --from <FROM> <PACK>
```

| Argument / Option | Description |
|---|---|
| `<PACK>` | Pack name to install under `<corpora-dir>/<pack>.db`. |
| `--from <FROM>` | Required. Local file path or HTTP(S) URL to a `.db` or `.db.zst` file. Local files with a companion `<file>.sha256` sidecar are verified automatically. |

#### `explain corpus list`

List installed corpus packs with their OS label, page count, size (KB), and path. Packs built with an older extractor fingerprint are flagged with `[outdated]`. When none are installed, prints the corpora directory path.

#### `explain corpus info <PACK>`

Show metadata for an installed corpus pack (`pack_name`, `os_label`, `schema_version`, `extractor_version` with `current`/`outdated` status, `built_at`, `page_count`, `size_bytes`, `path`).

#### `explain corpus remove <PACK>`

Remove an installed corpus pack and update `manifest.json`.

#### `explain corpus rebuild <PACK> | --all`

Reparse installed schema v2 corpus pack(s) offline in place using the current extractor fingerprint (reads stored raw sources; no network access or original tarball required).

```text
explain corpus rebuild [OPTIONS] <PACK | --all>
```

| Argument / Option | Description |
|---|---|
| `<PACK>` | Installed corpus pack name to rebuild (conflicts with `--all`). |
| `--all` | Rebuild all installed corpus packs. |
| `--use-mandoc` | Use `mandoc` when available during extraction (slower than the default pure-Rust roff extractor). |

Legacy schema v1 packs do not contain raw sources and return an error instructing you to re-run `explain corpus fetch`, `build`, or `install` once.

### `explain cache`

Manage the flat JSON documentation caches.

#### `explain cache stats`

Print the path, entry counts (raw and parsed for the remote cache), and total size in bytes for both the local cache and the remote cache.

#### `explain cache clear`

Delete all cached files in both the local cache and the remote cache and report how many entries were removed.

### `explain completions <SHELL>`

Emit a shell completion script to stdout.

| Argument | Possible values |
|---|---|
| `<SHELL>` | `bash`, `elvish`, `fish`, `powershell`, `zsh` |

### `explain init <SHELL>`

Print a shell integration script that binds a key to explain the current command buffer inline without executing it. The widget pipes the raw command buffer to `explain -` via stdin so it is never shell-expanded, while keeping stdout attached to the terminal TTY. Extra flags can be passed via `EXPLAIN_WIDGET_OPTS`.

```text
explain init [OPTIONS] <SHELL>
```

| Argument / Option | Values / Default | Description |
|---|---|---|
| `<SHELL>` | `bash`, `zsh`, `fish` | Target shell. Bash requires 4.0+ (`READLINE_LINE`); older versions (such as macOS `/bin/bash` 3.2) print a warning to stderr without aborting shell startup. |
| `--key <KEY>` | default: `alt-e` | Keybinding to trigger the widget. Accepts portable chord notation or a raw shell sequence starting with `\` or `^`. Conflicts with `--no-bind`. |
| `--no-bind` | flag | Define the widget function (`_explain_buffer_widget`, plus Zsh ZLE widget `explain-buffer`) without binding any key. Conflicts with `--key`. |

Portable `--key` notation examples:

| Portable chord | Bash | Zsh | Fish |
|---|---|---|---|
| `alt-e` (default) | `\ee` | `\ee` | `\ee` |
| `alt-?` | `\e?` | `\e?` | `\e\?` |
| `ctrl-g` | `\C-g` | `^G` | `\cg` |
| `ctrl-x e` (or `ctrl-x,e`) | `\C-xe` | `^Xe` | `\cxe` |
| `ctrl-x ctrl-e` | `\C-x\C-e` | `^X^E` | `\cx\ce` |
| `ctrl-alt-e` | `\e\C-e` | `\e^E` | `\e\ce` |

### `explain manpage`

Emit the `explain(1)` manual page in `man(7)` roff format to stdout.

### `explain setup`

Install or remove shell completions and the embedded `explain(1)` man page. Never edits shell RC files (`~/.zshrc`, `~/.bashrc`, etc.); on install, prints read-only setup hints if `manpath` or Zsh `fpath` does not yet include the installed directory, along with a link to the shell-integration docs.

```text
explain setup [OPTIONS]
```

| Option | Description |
|---|---|
| `--uninstall` | Remove installed `explain` completion files and the man page (never deletes shared parent directories). |
| `--dry-run` | Print planned actions without creating directories, writing files, or removing files. |
| `--shell <SHELL>` | Target specific shell(s) (`bash`, `elvish`, `fish`, `powershell`, `zsh`). Repeatable; overrides auto-detection. Conflicts with `--all-shells`. |
| `--all-shells` | Target all supported Unix shells (`bash`, `zsh`, `fish`, `elvish`). Conflicts with `--shell`. |
| `--no-manpage` | Skip installing or removing the `explain(1)` man page. |
| `--no-completions` | Skip installing or removing shell completions. |
| `--prefix <DIR>` | Install/remove under `<DIR>/share/...` instead of user-local XDG/home directories. |

When neither `--shell` nor `--all-shells` is given, `explain setup` auto-detects shells from `$SHELL`, `PATH`, and existing config files/directories.

## Exit codes

| Code | Meaning |
|---|---|
| `0` | Success (including commands that contain `[unmatched]` spans or hints). |
| `1` | Runtime error (for example, no command provided, invalid `--os`, or corpus build/install failure). |
| `2` | Shell syntax error (prints a caret diagnostic to stderr) or invalid CLI flags/arguments (clap usage error). |

## See also

- [Usage](usage.md) — practical guide to input modes, reading diagrams, and recipes
- [Configuration](configuration.md) — persistent defaults in `config.toml` and environment variables
- [Documentation sources & corpus packs](doc-sources-and-corpus-packs.md) — lookup order and corpus workflows
- [JSON output](json-output.md) — `schema_version: 1` reference for `--format json`
