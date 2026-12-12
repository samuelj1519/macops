English | [简体中文](../zh-CN/design/interaction.md)

# Interaction & CLI

Direct CLI commands and the interactive browser share the same object targeting, preview, and native handoff pipeline. Available verbs depend on the active version of each native command and its scope. Screen layout and keybindings are specified in [Terminal UI](terminal-ui.md).

## Two Usage Paths

- When you know the action, run it directly: `mo <entry> <action> [target] [qualifiers] [--preview]`.
- When you want to explore, run `mo` or `mo <entry>`: list -> detail and action dock -> native command -> readback result. When a write succeeds and readback is verified, the UI returns automatically to the object; on failure, unverified readback, or interruption, it pauses for a keypress. If the object was removed, it returns to the parent list.

## Help

`mo --help` starts with common examples, then lists the seven top-level domains (`app`, `agent`, `skill`, `pack`, `plugin`, `market`, `config`) plus `lang` with concise descriptions. `mo <command path> --help` prints usage generated from the command tree first, followed by argument and option descriptions. Group commands without positional arguments also accept a trailing `help`, such as `mo app help`.

Usage line rules:

- `--preview` is shown as `[--preview]`; the header notes that passing `--preview` prints commands without executing them.
- Required positional paths use descriptive placeholders such as `mo config apply <HOME_PATH> [--preview]`.
- Mutually exclusive required choices are written as `(--a | --b)`.
- Constraints not obvious from the command tree are attached uniformly by help: `unuse`'s `--id` is a configured request; mise `uninstall`'s `--id` takes an exact version; Vercel native `update` may create skill links or copies in other detected host directories.

Common subcommands also accept short aliases (`ls`, `add`, `update`, `rm`) alongside `list`, `install`, `upgrade`, and `uninstall`. `clap` errors are rendered in the active display language (`en` by default, `zh-CN` supported) while preserving spelling suggestions.

Missing arguments and parameter errors detectable up front are reported before starting any native query or write. A capability pack target is a source (such as `mattpocock/skills`), and a plugin target is the full `NAME@MARKET`.

## Display Language

`mo` defaults to English (`en`) and ships with Simplified Chinese (`zh-CN`) localization. Active language is resolved once at startup in the following order:

1. Global flag: `--lang <en|zh>` (accepted anywhere before `--`).
2. Environment variable: `MO_LANG` (accepts `en`, `zh`, `zh-CN`, etc.).
3. Config file: the `lang` key in `~/.config/macops/config.toml` (or `$XDG_CONFIG_HOME/macops/config.toml` when `XDG_CONFIG_HOME` is an absolute path).
4. Built-in default: `en`.

Run `mo lang` to inspect the active language, resolution source, and config file path (supports `--json` and `--format tsv`). Run `mo lang <en|zh>` to persist the default preference (supports `--preview`); writing refuses symlink targets and updates the file via atomic temporary-file replacement.

## Shared Command Shape

For interactive users, duplicate names or multiple installations open a selector so nobody has to assemble object keys by hand. For scripts, flags uniquely identify the target: when parameters are complete and unambiguous, `mo` does not prompt; when input is ambiguous without a terminal, `mo` exits with code `3` and lists candidates plus rerunnable commands rather than silently picking one or hanging on stdin.

| Field | Flag / Argument | Description |
| --- | --- | --- |
| Target | Positional argument | The human-memorable word. Matched in order: exact ID -> name -> executable name -> unique substring; plugins use `NAME@MARKET`. Mutually exclusive with `--id`; omitting never picks a default object |
| Manager | `--manager` | Native tool name in `mo`, such as `mise`, `homebrew`, `skills`, or `gh-skill`. Optional when the target is unique |
| Identifier | `--id` | Native identifier within that manager, copyable from `list` |
| Scope | `--scope` | Global, project, config directory, or install path. Optional when unique |
| Plugin host | `--host` | Plugin or marketplace host: `claude` or `codex` (interactive lists prompt for a host, non-interactive lists combine both by default) |
| Plugin layer | `--layer` | Claude plugin layer: `user`, `project`, or `local` |
| Project dir | `--project-dir <DIR>` | For mise project operations and project-level skills/plugins; defaults to caller directory, explicit path wins |
| Display language | `--lang <LANG>` | Override UI and help language for this invocation (`en` or `zh` / `zh-CN`) |
| Config target | Target path | Home-relative path by default, or a path inside custom `destDir` |

Targets and arguments after `--` are always treated as values and are never parsed as options by native commands. Launchers that switch into a stable directory first pass hidden top-level `--caller-dir <DIR>` (or `--caller-dir=-` when the caller directory is unknown, in which case project operations require an absolute `--project-dir`). Both flags are parsed solely by `mo`; see [mise Project Directory Resolution](architecture.md#mise-project-directory-resolution).

The object key is shared across all entries: `manager + native id + scope`. Configuration extends scope with the target path; Claude plugins target the official `~/.claude` directory and explicit plugin layer. Never invent per-entry private keys.

Configuration examples (default target root):

```sh
mo config                                   # List managed files and current diffs
mo config show ~/.claude/settings.json
mo config diff ~/.claude/settings.json
mo config edit ~/.claude/settings.json
mo config apply ~/.claude/settings.json --preview
mo config re-add <HOME_PATH>
mo config add <HOME_PATH>
mo config forget <HOME_PATH>
```

Full paths match exact raw names, preserving trailing spaces and shell metacharacters. Targetless, full-tree, root, and directory `apply` requests are rejected before handoff with exit code `4`, and detail views never expose them; a directory present in source but not yet on disk still counts as a directory, whereas a managed single file not yet materialized on disk can be applied individually.

mise example: `mo app unuse --manager mise --id node@22 --scope project --project-dir ./service`. Here `node@22` is the configured request. Preview shows the selected config file, mise's `--cd` directory, and the full command, executing only when the request is unique. When the same request appears in multiple project TOML files, interactive mode lists every source and marks the active one; non-interactive mode lists candidates and fails so scripts can pass the candidate's absolute config file path as `--scope`. When multiple install paths share the exact same version and cannot be distinguished by a single native command, `mo` reports that individual uninstall is not possible.

For versioned mise Agents, `mo app show --id <ID@VERSION> --manager mise --json` includes `action_targets`. Upgrade uses the global tool ID. Uninstall uses the exact installed version. Pick a version before copying an uninstall command.

## Lists, Filtering, and Entry Ownership

Lists show items from all managers together by default; same-named items appear on separate rows and are never merged. Manager, scope, and status are filters rather than mandatory first steps. Installed items, configured-but-uninstalled requests, and explicit packages to install remain distinguishable.

Pressing `/` runs fuzzy + substring matching across name, ID, manager, scope, and path (case-insensitive, with matched characters highlighted). `/claude` finds Claude Code, and `/skills` finds `mattpocock/skills`. Multi-select counts include selected items currently hidden by a filter.

Items readable from native sources display normally; if a source fails, a single summary line appears in the footer and expands to show the reason. Lists re-read native sources on demand without cross-run caching.

| Object | Primary Entry | Also Visible In |
| --- | --- | --- |
| Language runtimes and CLI apps | `app` | — |
| Terminal agent installation | `agent` | `app` |
| Individual skill | `skill` | Agent detail |
| Capability pack | `pack` | — |
| Plugin | `plugin` | Agent detail |
| Plugin marketplace | `market` | Agent detail |
| `chezmoi`-managed file | `config` | Agent detail |

No matter which entry you open an object from, its available actions depend solely on the object and native capabilities. When an installation is visible from multiple entries, the same native adapter backs both.

For first-time installs, you can specify the manager, native package name/specifier, and target scope directly without searching first. Homebrew Cellar/Caskroom prefixes, npm prefixes, and pnpm global roots can disambiguate targets; `global` suffices only when that manager has a single concrete scope. When a native command can only act on an entire group of installs, selecting a single row cannot narrow the native command.

## Preview and Native Handoff

Before writing, show the native command and scope. Text previews preserve argument boundaries in zsh and bash. Control characters and bidirectional formatting use byte escapes inside `$'…'`. For scripts use the raw `argv` and `cwd` in `--json`. Read-only queries normally skip previews. Explain any download or network access first and allow cancellation.

When a terminal is attached, `mo` previews and then hands the terminal directly to the native command: the native tool's own prompts, pickers, and editors receive keyboard input directly, without fake confirmation dialogs or `--no-tty` defaults. After the command finishes, `mo` reads the same object back and displays the result.

Without a terminal, complete and unambiguous commands print the preview and execute immediately; `--preview` prints the same preview without executing (preview-only is never the silent non-TTY default). If a native tool cannot complete confirmation without a TTY, its failure is preserved rather than confirmed on its behalf. Non-interactive `app` writes require `--id`.

Cancellation leaves targets untouched across all entries.

## Output and Exit Codes

Interactive terminals display the inline UI and colored transcripts. `--json` outputs stable JSON to stdout for lists, details, previews, and results while writing diagnostics to stderr; preview JSON includes `argv`, `cwd`, environment deltas, and scope. `--format tsv` outputs a headered tab-separated list. Like `--preview`, `--json` never executes writes.

On a failed JSON query, diagnostics and any native output fragments go to stderr. After a successful write, failed verification triggers one read-only recheck of the selected object. If required evidence is still missing, exit `5`. A native nonzero exit takes precedence.

| Exit Code | Meaning |
| --- | --- |
| `0` | Success, or interactive browse session exited normally |
| Native code | Native command started; its exit status is returned verbatim (e.g., `130` for `SIGINT`) |
| `1` | Domain error, such as incomplete skill arguments, a required interactive handoff or a skill still present after removal |
| `2` | Usage error |
| `3` | Ambiguous target with no interactive terminal |
| `4` | Refused by `mo`: targetless or full/directory `apply`, out-of-bounds path, invalidated plan |
| `5` | Readback remains unverified after a native write, or `skill doctor --fix` found unverified items or cleanup failures. This code alone does not prove a write occurred. |
| `6` | Native program failed to start, or exit status unknown |

## Results and Failures

Results present the native exit status and same-key readback separately: changed, unchanged, failed, or unverified. Failures preserve full native output and exit status; `mo`-side refusals use `mo`'s explanation so they remain distinct from native failures. Read-only query failures do not append "write command was not started".

Next-step hints appear only when actually applicable, showing both the rerunnable `mo` command and its native equivalent (for example, suggesting `re-add` only when the mise config is actually managed by `chezmoi`).

Native `chezmoi forget` can exit `0` whether the user answers `no` or `yes`: readback checks the exact path and reports "still managed" vs. "forgotten", keeping the local file intact in both cases. When a write succeeds but readback fails, `mo` preserves the write status, lists the query error separately, and marks the result unverified (exit code `5`). Without evidence of effect, `mo` never claims success, cancellation, or rollback, and never re-runs the write command.

## Status Words and Action Names

"Installed", "candidate", and "version unknown" describe local presence and version. "Verified", "unverified", and "reload needed" describe only the current readback and whether shell reload is recommended. `mo` never persists cross-command state: shell reload hints appear in that command's success output rather than in a status bar or local ledger.

When a native action has no clean single-word translation, expose the native verb with a brief gloss: mise `unuse` (remove config request) and `uninstall` (remove installed version) must never collapse into the same label.

## Claude and Configuration Presentation

- In `app`, Claude Code appears as a single mise installation object.
- In `agent`, Claude Code (`~/.claude`) and standalone terminal agents (`codex`, `grok`, `kimi`, `mimo`, `agy`, `zcode`, etc.) each occupy their own row.
- In `config`, `~/.claude/settings.json` appears under its home-relative path when managed by `chezmoi`.

Official Claude Code (`~/.claude`) never scans `~/.agents/skills`, and Claude entries never inspect that directory. Plugin `project` and `local` layers are offered only when the working directory is an actual repository; requesting `project` layer from `$HOME` fails immediately.

Configuration detail views can inspect the local file with `cat` and edit the managed source through `chezmoi edit` (respecting existing editor configuration, defaulting to Vim). Plain managed files support read-only side-by-side diff in Vim comparing the local file against target content; targets requiring templates, decryption, or external commands explain why side-by-side comparison is unavailable.

## Skill and Plugin Inspection

`mo skill show <NAME>` prints read-only host invocation status across shared-discovery hosts (Codex, Grok, agy, Kimi, MiMo, ZCode) together with native config file paths and copyable `mo config edit` / `mo config apply --preview` guidance, plus official `~/.claude` `skillOverrides` and symlink checks. `mo skill doctor` checks for dangling symlinks in `~/.claude/skills` and cleans them with `--fix` (skipping chezmoi-managed symlinks). Cells and status lines show only raw values read on this run along with their source; unverifiable configs are marked "unverified" rather than crashing read-only discovery.

`mo plugin ls` and `mo market ls` prompt for a host in an interactive terminal. In non-interactive mode or with `--json`, both commands combine Claude Code and Codex by default. Pass `--host claude` or `--host codex` for one host.

[Product Spec](native-first-rebuild.md) · [Architecture](architecture.md) · [Skills & Plugins](skills-and-plugins.md) · [Claude Code Instances](claude-code-instances.md)
