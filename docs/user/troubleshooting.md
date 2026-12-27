[Docs home](../README.md) › User guide › Troubleshooting

# Troubleshooting & FAQ

## Common issues

### Why are my flags ignored (`--format`, `--width`, `--os`, …)?

Global options must come **before** the command string. Everything after the first positional argument is treated as part of the command to explain.

```sh
# Wrong — explains --format and diagram as part of the command
explain "tar -xzf app.tgz" --format diagram

# Right
explain --format diagram "tar -xzf app.tgz"
```

### Why does a token show `[unmatched]`?

`explain` never silently drops tokens it cannot explain. Common causes:

1. **Command belongs to another OS** (for example, `systemctl` on macOS). Re-run with `--os ubuntu` (or install an offline pack with `explain corpus fetch ubuntu`).
2. **Offline mode blocked fetching** (`--offline` or `online_fallback = false`). Run online once to cache it, or install a corpus pack.
3. **No local man page and `--help` probing is disabled or blocked.** See the `--help` question below.
4. **Custom or wrapper script** without documentation.

### Why does a shell builtin flag show `[unmatched]` (e.g., `type -q git`)?

Builtin flags differ across shells (for example, `-q` is a Fish `type` flag, `-w` is a Zsh `type` flag, and `-P` is a Bash/Fish `type` flag). `explain` auto-detects the active shell from its parent process first and then `$SHELL`, falling back to `posix`. When a flag belongs to another dialect, `explain` prints a `shell_mismatch` hint. Override detection explicitly with `--shell`:

```sh
explain --shell fish "type -q git"
explain --shell bash "type -P git"
```

### Why do BSD and GNU flags differ (e.g., `sed --in-place` on macOS)?

By default, `explain` uses your **local** man pages so explanations match the tool actually installed on your machine. On macOS, BSD `sed` does not have `--in-place`:

```text
sed --in-place 's/foo/bar/g' file.txt

  sed            stream editor                  [local man: sed(1) · macOS]
  --in-place     unknown option '--in-place'    [unmatched]
  's/foo/bar/g'  operand (s/foo/bar/g) for sed  [local man: sed(1) · macOS]
  file.txt       operand (file.txt) for sed     [local man: sed(1) · macOS]
```

If you want GNU/Linux semantics instead, pass `--os ubuntu`:

```sh
explain --os ubuntu "sed --in-place 's/foo/bar/g' file.txt"
```

If you have an `ubuntu` corpus pack installed locally, `explain` will automatically print an `os_mismatch` hint suggesting `explain --corpus <pack> "<command>"`.

### I'm in a minimal Docker image with no `man` pages. What happens?

`explain` still resolves shell builtins and tries safe `--help` probing first. If neither matches and you are online, it fetches your host OS's man page on demand and caches it under `remote/`. If you must run offline in the container, pre-fetch or build a corpus pack (`explain corpus fetch ubuntu` or `explain corpus build`) and copy the `.db` file into the image's corpora directory.

### How do I keep `explain` completely offline?

- Pass `--offline` per command, or set `online_fallback = false` in `config.toml` (note: no CLI flag can re-enable fetching while that is `false`).
- Add `--source local` to skip corpus packs as well.
- Add `--help-fallback never` to skip probing local binaries.
- Note that `explain corpus fetch` and `explain corpus install --from https://...` are explicit user actions and still use the network when invoked.

### Results look stale or odd after upgrading a tool or `explain`

When `explain`'s extractor fingerprint changes, `local/` and `remote/parsed/` entries are swept automatically on the next run (remote pages are reparsed offline from `remote/raw/` without re-fetching). Local entries also invalidate automatically when a source file's modification time or size changes. Remote raw sources have no time-based expiry. Confirmed upstream misses cached under `remote/misses/` expire automatically after 24 hours (or immediately via `explain --no-cache` or `explain cache clear`).

For installed corpus packs marked `[outdated]` in `explain corpus list`, rebuild them offline in place (schema v2 packs):

```sh
explain corpus rebuild <pack>   # or --all
```

To force a fresh cache read:

```sh
# Bypass reading both local and remote caches for one run
explain --no-cache "tar -xzf app.tgz -C /opt"

# Or wipe both caches completely (including remote/raw/)
explain cache clear
```

### I get exit code `2` with `syntax error:` and a `^`

`explain` validates POSIX/Bash grammar before explaining. Unclosed quotes, trailing pipes, or malformed syntax exit with code `2`:

```text
$ explain "echo 'unterminated"
syntax error: unterminated single quote at 1,6
  echo 'unterminated
  ^
```

Make sure you quoted the whole command string properly (for example, wrap commands containing single quotes in double quotes, or pipe via `echo ... | explain -`).

### Why are there no colors (or why are ANSI codes in piped output)?

- Under `--color auto` (default), colors are enabled **only** when stdout is a TTY and `NO_COLOR` is unset. Any value of `NO_COLOR`—even an empty string (`NO_COLOR=""`)—disables color.
- To force colors into a pager like `less -R`, pass `--color always`.
- To disable colors everywhere, pass `--color never` or export `NO_COLOR=1`.

### Why did the output switch to numbered footnotes (or plain text)?

- **Footnote mode** activates automatically when a command is too wide for inline stems, spans overlap, or fewer than 32 columns remain for descriptions. Pass a larger `--width <N>` to force inline mode if your terminal can fit it.
- **Plain fallback** activates automatically when stdout is not a TTY (piped), width is below `50`, or the input spans more than `3` lines.

### My `config.toml` changes aren't taking effect

Check these three things:

1. **Wrong path on macOS:** Unless `XDG_CONFIG_HOME` is set, macOS reads `~/Library/Application Support/explainshell-cli/config.toml`—**not** `~/.config/explainshell-cli/config.toml`.
2. **Invalid TOML or wrong type:** `explain` silently ignores unreadable or malformed `config.toml` files and falls back to defaults without printing an error. Unrecognized string values for `default_format`, `help_fallback`, or `shell` also silently fall back to `"auto"`.
3. **Key name or unsupported key:** Only `corpus_order`, `help_fallback`, `default_format`, `shell`, `os_label`, and `online_fallback` exist. There are no `color` or `width` keys.

See [Configuration](configuration.md) for the exact table and example file.

### Why wasn't `--help` used for a command that supports `--help`?

In default `--help-fallback auto` mode, `explain` refuses to probe a binary if:

- You passed a relative or explicit path containing `/` (like `./mytool` or `/opt/bin/mytool`).
- The binary lives in a directory under `/tmp`, `/var/tmp`, `/private/tmp`, or a world-writable directory without the sticky bit.
- The command name is in the 20-command safety denylist (such as `rm`, `dd`, `kill`, `passwd`, `shutdown`, `reboot`, `yes`). That denylist is enforced even under `--help-fallback always` for bare command names.
- The probe timed out after 500 ms or produced nothing recognizable.

If you trust a local tool outside standard `$PATH` directories (and it is not on the denylist), run with `--help-fallback always`.

### Why doesn't Alt-E trigger the shell widget?

If pressing **`Alt-E`** does not run the widget (from `explain init`), the cause is usually how your terminal or shell handles the `Alt`/`Option` key:

1. **macOS (`Option+E` types `´` instead of sending `\ee`):**
   - **Quick workaround (no config):** press **`Esc`**, release, then press **`e`**.
   - **Configure Option as Meta / `Esc+`:**
     - **Terminal.app:** Settings → Profiles → Keyboard → check **Use Option as Meta key**
     - **iTerm2:** Settings → Profiles → Keys → **Left Option key: `Esc+`**
     - **Ghostty:** `macos-option-as-alt = true` (or `left`)
     - **Alacritty:** `[window] option_as_alt = "OnlyLeft"` (or `"Both"`)
     - **Kitty:** `macos_option_as_alt yes` (or `left`)
2. **Linux GUI terminals (`Alt+E` opens the Edit menu):**
   - Disable menu-bar mnemonics/accelerators in your terminal preferences, or rebind the widget with `--key`.
3. **Use a different keybinding (one flag):**
   - Pass `--key` using portable chord notation (for example, `eval "$(explain init zsh --key 'ctrl-x e')"`) or pass `--no-bind` to bind `_explain_buffer_widget` (Zsh: `explain-buffer`) manually.
4. **Bash 3.2 on macOS:**
   - `/bin/bash` 3.2 lacks `READLINE_LINE`, so the widget prints a warning instead of binding. Install Bash 4.0+ (e.g., `brew install bash`) to use the Bash widget.

## See also

- [Usage](usage.md) — input modes, diagrams, and exit codes
- [Configuration](configuration.md) — paths, `config.toml`, and cache management
- [Documentation sources & corpus packs](doc-sources-and-corpus-packs.md) — lookup order and `--help` safety rules
- [CLI reference](cli-reference.md) — complete option list
