[Docs home](../README.md) › User guide › Configuration

# Configuration

`explain` works out of the box with no configuration file. If you want persistent defaults, create an optional `config.toml` file.

## Where files are stored

`explain` honors `XDG_CONFIG_HOME`, `XDG_CACHE_HOME`, and `XDG_DATA_HOME` on **all** platforms (including macOS). When those variables are unset, platform defaults are used:

| Purpose | Linux (default) | macOS (default) | Env override |
|---|---|---|---|
| Config file | `~/.config/explainshell-cli/config.toml` | `~/Library/Application Support/explainshell-cli/config.toml` | `$XDG_CONFIG_HOME/explainshell-cli/config.toml` |
| Local parse cache | `~/.cache/explainshell-cli/local/` | `~/Library/Caches/explainshell-cli/local/` | `$XDG_CACHE_HOME/explainshell-cli/local/` |
| Remote page cache | `~/.cache/explainshell-cli/remote/` | `~/Library/Caches/explainshell-cli/remote/` | `$XDG_CACHE_HOME/explainshell-cli/remote/` |
| Corpus packs | `~/.local/share/explainshell-cli/corpora/` | `~/Library/Application Support/explainshell-cli/corpora/` | `$XDG_DATA_HOME/explainshell-cli/corpora/` |

> **Tip:** Run `explain cache stats` to print the exact cache paths in use, and `explain corpus list` (when no packs are installed) to print the exact corpora path. No command currently prints the active `config.toml` path.

## Example `config.toml`

```toml
# Priority order for installed corpus packs when --corpus is not passed.
corpus_order = ["ubuntu"]

# Allow on-demand remote manpage fetches.
# Set to false to run offline by default (no CLI flag can re-enable fetching).
online_fallback = true

# Sandboxed --help probing when a local man page is missing:
# "auto" | "always" | "never"
help_fallback = "auto"

# Default shell dialect for builtin resolution:
# "auto" | "posix" | "bash" | "zsh" | "fish"
shell = "auto"

# Default output format:
# "auto" | "diagram" | "plain" | "json"
default_format = "auto"

# Optional override for local provenance badges (auto-detected if omitted).
# os_label = "macOS 27"
```

## Configuration keys

| Key | Type | Allowed values | Default | Equivalent CLI flag |
|---|---|---|---|---|
| `corpus_order` | array of strings | installed pack names | `[]` | `--corpus <pack>` (pins one pack) |
| `help_fallback` | string | `"auto"`, `"always"`, `"never"` | `"auto"` | `--help-fallback` |
| `default_format` | string | `"auto"`, `"diagram"`, `"plain"`, `"json"` | `"auto"` | `--format` |
| `shell` | string | `"auto"`, `"posix"`, `"bash"`, `"zsh"`, `"fish"` | `"auto"` | `--shell` |
| `os_label` | string | any label | auto-detected (`macOS <major>` or `/etc/os-release` `PRETTY_NAME`) | *(none)* |
| `online_fallback` | boolean | `true`, `false` | `true` (unset) | `--offline` (when `false`) |

There are no `color` or `width` keys in `config.toml`; control those with `--color`, `NO_COLOR`, `--width`, or `COLUMNS`.

### Precedence and important caveats

1. **Precedence:** CLI flag > `config.toml` > built-in default.
2. **Silent fallback on errors:** If `config.toml` is unreadable, contains invalid TOML, or has a wrong field type, `explain` **silently ignores the file** and uses defaults without printing an error. Unrecognized string values for `default_format`, `help_fallback`, or `shell` also silently fall back to `"auto"`.
3. **`online_fallback = false` cannot be overridden on the CLI:** `explain` combines `--offline` and `online_fallback = false` with logical OR. When `online_fallback = false`, upstream HTTP fetches are disabled for normal `explain` runs (though cached pages in `remote/` are still read unless `--no-cache` is passed, and explicit `explain corpus fetch` / `install` commands are unaffected). There is no `--online` flag.

## Environment variables

| Variable | Effect |
|---|---|
| `XDG_CONFIG_HOME` | Overrides the base config directory on all platforms. |
| `XDG_CACHE_HOME` | Overrides the base cache directory on all platforms. |
| `XDG_DATA_HOME` | Overrides the base data (corpora) directory on all platforms. |
| `NO_COLOR` | When set (to **any** value, including empty string), disables ANSI colors under `--color auto`. |
| `COLUMNS` | Fallback terminal width when stdout is not a TTY and `--width` is not passed (minimum `20`). |
| `EXPLAIN_WIDGET_OPTS` | Optional extra flags passed to `explain` by the `explain init` shell widget (e.g., `"--full --offline"`). |
| `SHELL` | Fallback shell path used to detect the active shell dialect when the parent process is not a recognized shell (also used by `explain setup`). |
| `MANPATH` | Colon-separated directories searched for local man pages before `/opt/homebrew/share/man`, `/usr/local/share/man`, and `/usr/share/man`. |
| `PATH` | Searched to locate binaries for `--help` probing (and forwarded to `--help` subprocesses). |
| `HOME` | Forwarded to `--help` subprocesses when set. |

## Files `explain` writes

| Path (under base dirs above) | Purpose |
|---|---|
| `local/<sha256>.json` | Cached parsed local man pages and `--help` output. Automatically swept when `local/.extractor_fingerprint` mismatches the current binary, and invalidated per entry when the source file's modification time or size changes. |
| `remote/raw/<os>/<name>.json` | Cached raw man page sources fetched from upstream servers. Kept across extractor upgrades so previously fetched pages stay usable offline. |
| `remote/parsed/<os>/<name>.json` | Cached parsed remote man pages. Automatically swept when `remote/parsed/.extractor_fingerprint` mismatches and reparsed locally from `remote/raw/`. |
| `remote/misses/<os>/<name>.json` | Cached negative entries for confirmed upstream man page misses (HTTP 404/410 or CGI no-results) with a 24-hour TTL. Cleared on a subsequent positive fetch or `explain cache clear`. |
| `corpora/<pack>.db` | Installed read-only SQLite corpus packs (schema v2 embeds raw sources for offline `explain corpus rebuild`). |
| `corpora/manifest.json` | Metadata index updated by `corpus install`, `corpus remove`, `corpus rebuild`, and default-destination `corpus fetch`/`build`. |

## Managing the cache

Inspect cache locations, entry counts, and sizes:

```sh
explain cache stats
```

Delete all cached files from **both** the local cache and the remote cache:

```sh
explain cache clear
```

Skip reading from **both** the local and remote JSON caches for a single run (fresh results are still written back to the cache):

```sh
explain --no-cache "tar -xzf app.tgz -C /opt"
```

## See also

- [CLI reference](cli-reference.md) — every flag and subcommand
- [Documentation sources & corpus packs](doc-sources-and-corpus-packs.md) — how caching, corpora, and remote fetches interact
- [Troubleshooting](troubleshooting.md) — what to check if your config is ignored or results look stale
- [Storage & corpus packs](../developer/storage-and-corpus.md) — optional deep-dive into cache envelopes and SQLite schema
