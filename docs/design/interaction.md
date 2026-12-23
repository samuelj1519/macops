English | [简体中文](../zh-CN/design/interaction.md)

# Interaction & CLI

Direct CLI commands and the interactive browser share the same object targeting, preview, and native handoff pipeline. Available verbs depend on the active version of each native command and its scope. Screen layout and keybindings are specified in [Terminal UI](terminal-ui.md).

## Two Usage Paths

- When you know the action, run it directly: `mo <entry> <action> [target] [qualifiers] [--preview]`.
- When you want to explore, run `mo` or `mo <entry>`: list -> detail and action dock -> native command -> readback result. Return automatically after verified completion. Pause for a keypress on failure, unmet intent, partial effects, unresolved evidence or interruption. If the object was removed, it returns to the parent list.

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
| Plugin host | `--host codex` | Required for direct plugin and marketplace writes. Optional for queries. |
| Project dir | `--project-dir <DIR>` | Base for mise project operations, project skills and relative paths in `market add`. Defaults to the caller directory. |
| Display language | `--lang <LANG>` | Override UI and help language for this invocation (`en` or `zh` / `zh-CN`) |
| Config target | Target path | Home-relative path by default, or a path inside custom `destDir` |

Targets and arguments after `--` are always treated as values and are never parsed as options by native commands. Launchers that switch into a stable directory first pass hidden top-level `--caller-dir <DIR>` (or `--caller-dir=-` when the caller directory is unknown, in which case project operations require an absolute `--project-dir`). Both flags are parsed solely by `mo`; see [mise Project Directory Resolution](architecture.md#mise-project-directory-resolution).

Every entry uses the same key of manager, native ID and scope. Configuration paths refer to the destination. For Codex plugins use `NAME@MARKET` and optionally `--scope DIR` to select the Codex home.

Configuration examples (default target root):

```sh
mo config                                   # List managed files and current diffs
mo config show ~/.config/mise/config.toml
mo config diff ~/.config/mise/config.toml
mo config edit ~/.config/mise/config.toml
mo config apply ~/.config/mise/config.toml --preview
mo config re-add <HOME_PATH>
mo config add <HOME_PATH>
mo config forget <HOME_PATH>
```

Full paths match exact raw names, preserving trailing spaces and shell metacharacters. Targetless, full-tree, root, and directory `apply` requests are rejected before handoff with exit code `4`, and detail views never expose them; a directory present in source but not yet on disk still counts as a directory, whereas a managed single file not yet materialized on disk can be applied individually.

mise example: `mo app unuse --manager mise --id node@22 --scope project --project-dir ./service`. Here `node@22` is the configured request. Preview shows the selected config file, mise's `--cd` directory, and the full command, executing only when the request is unique. When the same request appears in multiple project TOML files, interactive mode lists every source and marks the active one; non-interactive mode lists candidates and fails so scripts can pass the candidate's absolute config file path as `--scope`. When multiple install paths share the exact same version and cannot be distinguished by a single native command, `mo` reports that individual uninstall is not possible.

`mo app show --id <ID@VERSION> --manager mise --json` filters terminal agents by exact installed version. For managed built-in agents, `action_targets` gives the global ID for upgrade and the exact installed version for uninstall. Pass `--bump` to `mo app upgrade` or `mo agent upgrade` to upgrade a mise agent past a pinned version or range and update the global mise config (`--bump` conflicts with pnpm's `--latest` and is rejected for non-mise managers). [User registrations](terminal-agent-discovery.md#adding-local-tools) are read-only.

## Lists, Filtering, and Entry Ownership

Lists show items from all managers together by default; same-named items appear on separate rows and are never merged. Manager, scope, and status are filters rather than mandatory first steps. Installed items, configured-but-uninstalled requests, and explicit packages to install remain distinguishable.

Pressing `/` runs fuzzy + substring matching across name, ID, manager, scope, and path (case-insensitive, with matched characters highlighted). `/codex` finds Codex, and `/skills` finds `mattpocock/skills`. Multi-select counts include selected items currently hidden by a filter.

Items readable from native sources display normally; if a source fails, a single summary line appears in the footer and expands to show the reason. Lists re-read native sources on demand without cross-run caching.

| Object | Primary Entry | Also Visible In |
| --- | --- | --- |
| Language runtimes and CLI apps | `app` | — |
| Built-in mise agent installation | `agent` | `app` |
| Individual skill | `skill` | — |
| Capability pack | `pack` | — |
| Plugin | `plugin` | Codex detail |
| Plugin marketplace | `market` | Codex detail |
| `chezmoi`-managed file | `config` | — |

No matter which entry you open an object from, its available actions depend solely on the object and native capabilities. When an installation is visible from multiple entries, the same native adapter backs both.

For first-time installs, you can specify the manager, native package name/specifier, and target scope directly without searching first. Homebrew Cellar/Caskroom prefixes, npm prefixes, and pnpm global roots can disambiguate targets; `global` suffices only when that manager has a single concrete scope. When a native command can only act on an entire group of installs, selecting a single row cannot narrow the native command.

## Preview and Native Handoff

Before writing, show the native command and scope. Text previews preserve argument boundaries in zsh and bash. Control characters and bidirectional formatting use byte escapes inside `$'…'`. For scripts use the raw `argv` and `cwd` in `--json`. Read-only queries normally skip previews. Explain any download or network access first and allow cancellation.

When a terminal is attached, `mo` previews and then hands the terminal directly to the native command: the native tool's own prompts, pickers, and editors receive keyboard input directly, without fake confirmation dialogs or `--no-tty` defaults. After the command finishes, `mo` reads the same object back and displays the result.

Without a terminal, complete and unambiguous commands print the preview and execute immediately; `--preview` prints the same preview without executing (preview-only is never the silent non-TTY default). If a native tool cannot complete confirmation without a TTY, its failure is preserved rather than confirmed on its behalf. Non-interactive `app` writes require `--id`.

Cancellation before handoff performs no write. After handoff preserve native status and check observable effects, including partial changes on interruption.

## Output and Exit Codes

Use `--json` or `--format json` for lists, details and previews. Neither executes writes. Use `--format tsv` for tabular lists. TSV alone **does not prevent writes**. Use `--preview` to inspect a write. At `dbf8597` some TSV details still produce human text. Prefer JSON for those details.

On a failed JSON query, diagnostics and any native output fragments go to stderr. After a write, only unresolved required evidence triggers one read-only recheck of the selected object. If required evidence is still missing, exit `5`. A native nonzero exit takes precedence.

| Exit Code | Meaning |
| --- | --- |
| `0` | Requirements met, a known state reported as agreed, a successful pure handoff or a normal browse exit. Zero alone cannot establish change. |
| Native nonzero code | Returned unchanged, including `130` for `SIGINT`. Native zero is subject to required checks. |
| `1` | Domain error, such as incomplete skill arguments, a required interactive handoff or a skill still present after removal |
| `2` | Usage error |
| `3` | Ambiguous target with no interactive terminal |
| `4` | Refused by `mo`: targetless or full/directory `apply`, out-of-bounds path, invalidated plan |
| `5` | Required effect failed verification or remains unresolved, or `skill doctor --fix` found unverified items or cleanup failures. This code alone does not prove a write occurred. |
| `6` | Native program failed to start, or exit status unknown |

### Interface target for S6

| Entry | Contract |
| --- | --- |
| Queries | Preserve JSON keys, types and top-level shapes including grouped `pack show` arrays. Bare machine-mode `skill` follows `skill ls`. Failure without usable results leaves stdout empty. Partial results retain project, doctor and market diagnostics on stderr. |
| Previews | Preserve each command's fields and argument boundaries. Generate the existing English `action` (e.g. `Install plugin` or `Apply`) from a stable action ID. Localize `action_label` and explanatory text only. Explain delegated choices in the impact. Keep `lang_set` with path, language and content, and `skill_doctor_fix` with removable and unverified items. Neither local action needs a fictitious native command. |
| TSV | Preserve existing table headings, order, cell cleanup and the headerless `lang` row (language, source, path). For details and explicit previews falling back to text, use `Field` and `Value` columns. Emit each top-level JSON field with its compact JSON value, or one `result` row for a non-object. No raw tabs or newlines in cells. Use JSON for lossless argv. |
| Execution and help | TSV without explicit preview preserves write behavior and native output. Explicit help exits 0. Missing the required `pack native` subcommand exits 2 in all formats. Retain browser groups and single-file apply exceptions. |

Keep both Codex list schemas. The following order applies to TSV. JSON objects use the same field names with no key order requirement. In both languages headers stay English. Status values can be localized. Direct writes still require a host.

| List | Host omitted | `--host codex` |
| --- | --- | --- |
| `plugin ls` | `Host / Plugin / Scope / Status` | `Plugin / Version / State / Marketplace` |
| `market ls` | `Host / Marketplace / Source / Location` | `Marketplace / Source / Location` |

In the plugin list, `Scope` is the market name and `Plugin` is the full ID. Missing versions in the explicit-host list display `—`. The JSON detail field `version` retains its nullable type.

An invalidated plan exits 4. Incomplete skill business input remains 1. A failed launch or unknown wait returns 6 even if an observation finds effects. Confirmed retention after a successful skill removal command exits 1 without retry. Missing required evidence follows the single retry rule. [Judge fulfillment by action](architecture.md#decisions-after-native-success). Do not retry a confirmed mismatch. Record each action separately from the browser session exit.

## Results and Failures

Results present the native exit status and same-key readback separately: changed, unchanged, failed, or unverified. Upgrade actions open with a five-state verdict line (`✓ Upgraded`, `= Not upgraded (unchanged)`, `✗ Upgrade failed`, `✗ Upgrade verification failed`, or `? Upgrade result unverified`). When no version change is observed, exit status `0` is not styled as an upgrade; instead `mo` notes that the target may already be up to date or constrained, and hints at `--bump` for `mise` agents or `--latest` for `pnpm`. Targeted Vercel `skill` / `pack` upgrades perform a read-only check on the selected shared root while noting that other host directories are managed natively by Vercel. If an upgrade removes the previous installation with no replacement, readback reports a verification failure (exit code `5`). Failures preserve full native output, exit status, and any observed local state change; `mo`-side refusals use `mo`'s explanation so they remain distinct from native failures. Read-only query failures do not append "write command was not started".

Next-step hints appear only when applicable. For example, after editing a managed source, suggest single-file `apply` when readback shows a pending change.

Native `chezmoi forget` can exit `0` whether the user answers `no` or `yes`: readback checks the exact path and reports "still managed" vs. "forgotten", keeping the local file intact in both cases. When native succeeds but the required query still fails after a retry, `mo` preserves the write status, lists the query error separately, and marks the result unverified (exit code `5`). Without evidence of effect, `mo` never claims success, cancellation, or rollback, and never re-runs the write command.

## Status Words and Action Names

"Installed", "candidate", and "version unknown" describe local presence and version. "Verified", "unverified", and "reload needed" describe only the current readback and whether shell reload is recommended. `mo` never persists cross-command state: shell reload hints appear in that command's success output rather than in a status bar or local ledger.

When a native action has no clean single-word translation, expose the native verb with a brief gloss: mise `unuse` (remove config request) and `uninstall` (remove installed version) must never collapse into the same label.

## Configuration details

For directories, `re-add` and `forget` require managed membership. An unmanaged directory has no write actions.

Configuration detail views can inspect the local file with `cat` and edit the managed source through `chezmoi edit` (respecting existing editor configuration, defaulting to Vim). Plain managed files support read-only side-by-side diff in Vim comparing the local file against target content; targets requiring templates, decryption, or external commands explain why side-by-side comparison is unavailable.

## Skill and Plugin Inspection

`mo skill show <NAME>` displays [host settings](skills-and-plugins.md#host-skill-config-paths) read from configuration files or skill frontmatter. For hosts with a separate file it shows the path and examples of `mo config edit` and `mo config apply --preview`.

`mo skill doctor` checks the user and project `.agents/skills` roots for dangling symlinks. Preview cleanup with `--fix --preview`. Cleanup skips links managed by chezmoi.

`mo plugin ls` and `mo market ls` query Codex directly. Omitting `--host` preserves the host column in scripted lists. Direct plugin and marketplace writes require `--host codex`.

[Product Spec](native-first-rebuild.md) · [Architecture](architecture.md) · [Skills & Plugins](skills-and-plugins.md)
