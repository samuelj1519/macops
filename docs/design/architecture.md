English | [简体中文](../zh-CN/design/architecture.md)

# mo Architecture

This document defines the responsibilities of native tools, the shared engine, and user-facing entries. See the [Implementation Plan](../development/native-first-rebuild-plan.md) for migration order and current baseline.

## Native-First Principle

`mo` provides uniform object naming, action discovery, and scope selection. Installation, removal, plugin marketplaces, configuration, and persistent state belong to the native tools that actually own those objects: Homebrew, npm, pnpm, mise, `chezmoi`, `gh skill`, Vercel Skills CLI, `claude plugin`, and Codex plugin commands. Adapters are partitioned by native tool and are responsible for reading facts, generating native `argv`, and reading results back. `app`, `agent`, `skill`, `pack`, `plugin`, `market`, and `config` are filtered views over those adapters — never add an intermediate category manager layer or duplicate mise invocations separately for `app` and `agent`.

`mo` does not duplicate responsibilities native tools already own: no sandboxing around read-only queries, no hashing of binaries or directory trees, no pre-launch inode/ctime diffing, and no locks or transactions around native commands. mise config resolution, Homebrew locks, and `chezmoi` state DB locks remain with the native tools. `mo` enforces only the pre-write refusals needed to prevent acting on the wrong target (see [Pre-Write Refusal](#pre-write-refusal)).

User-facing actions stay thin: different domains may expose native verbs directly with a short gloss when no single translated word fits. Do not invent synthetic verb sets for tools like Claude.

```mermaid
flowchart LR
  A["CLI or Browse UI"] --> B["Engine.resolve"]
  B --> C["Adapter: list / verbs / guard"]
  C --> D["Engine.preview"]
  D --> E["Engine.handoff: native command"]
  E --> F["Engine.readback: same-key query"]
  F --> A
```

## Object Identity

Both interactive users and scripts identify a concrete item with `ObjectKey { manager, id, scope }`. `scope` may be global, project, a config directory, or an install path; configuration and Claude plugins extend these fields rather than inventing private per-entry keys.

- Node may appear in both Homebrew and mise simultaneously, distinguished by manager, version, and install path.
- Claude Code uses the single mise-managed binary (`mise`, `aqua:anthropics/claude-code`, global) and the single official `~/.claude` configuration directory (see [Claude Code Scope](claude-code-instances.md)).
- Homebrew IDs include formula/cask kind and package name, with prefix and install location in scope. npm and pnpm preserve full package names (including `@scope/name`) with the active npm prefix or pnpm global root in scope.
- Configuration keys use `chezmoi`, the relative target path, and the active `destDir`.
- User-level skills use `~/.agents/skills`, project-level skills use the repository's `.agents/skills`, and host-private roots are used only for explicit host pack operations. Plugin scopes carry host config directory and plugin layer.

When a user specifies only a name and one source fails to verify whether it matched, `mo` does not assume the remaining row is unique. Writes dispatch once to the chosen adapter and never fall back to another manager.

## Core Pipeline

Shared code is split into two layers:

| Layer | Contents |
| --- | --- |
| Model | `ObjectKey`, `Item` (key, name, version, path, facts, available actions), `Plan` (program, argv, cwd, env deltas, scope description), `Verb`, `Error` |
| Engine | `resolve` (picker or ambiguity failure), `preview` (semantic command and scope), `handoff` (single terminal handoff implementation), `readback` (changed / unchanged / removed / unverified) |

Adapters declare `list`, `verbs`, and an optional `guard`. Adding an action means adding an entry to an adapter's `verbs`; browsing, direct CLI execution, preview, handoff, and readback all flow through the engine rather than being re-implemented per entry. Available actions depend solely on the object and native capabilities, regardless of entry point.

| Flow | Steps |
| --- | --- |
| Query | Read sources concurrently -> merge into cross-manager list -> filter & detail |
| Write | Select action and object -> adapter builds `Plan` -> preview -> `guard` -> terminal handoff -> same-key readback |
| Failure | Show native output and exit status -> re-query read-only as needed; no "retry whole transaction" |

Finish native discovery before the final local checks. Revalidate the selected object, worktree and path types, then hand off once. A failed readback permits one more read of the same key. Native handoff without readback reports only the native outcome.

Multi-step cross-tool workflows are executed step by step by the user. `mo` exposes standalone native actions and prints next-step hints only when actually applicable — never stateful automatic cross-tool transactions or in-flight journals.

## Reading Native Facts

Read-only queries read stable native metadata files directly wherever possible: Homebrew receipts and Cellar/Caskroom directories, mise install directories and config files, npm/pnpm global `package.json` files, `SKILL.md` frontmatter, Claude `settings.json` and plugin records, and Codex config files. No cross-run cache is kept; each run reads fresh state using `std::thread::scope` concurrency. Only when no stable metadata file exists does `mo` invoke a read-only native CLI subcommand, preferring flags that avoid executing user templates or plugins. Exact metadata paths are documented in [Native Tools Reference](../development/native-tools.md).

Parsing uses `serde_json` for JSON, `toml` for TOML, and `serde`-derived structs for frontmatter — no hand-rolled parsers. If one source fails, its reason is reported independently while other sources render normally.

## Pre-Write Refusal

Preview and execution share the exact same `Plan`. Immediately before launch, `mo` re-checks only facts that could cause acting on the wrong target:

- The object key is still unique (no second match appeared).
- The path remains within the chosen scope, and config targets remain inside the active `destDir`.
- The target type has not changed (e.g., a file to be written did not become a directory).

If any check fails, `mo` exits with code `4`, explains what changed, and neither re-selects nor replays. Once the native command starts, concurrency and locking belong to the native tool — matching what happens when the user runs the same command directly.

Single-file `chezmoi apply` explicitly passes `--destination` for the target root, restricts source entries with `--include=files --recursive=false`, and passes only the selected target path. Targetless, full-tree, root-directory, and directory `apply` (including equivalent path spellings) are always refused; even when the source entry is a file, apply is refused if the current target on disk is already a directory.

User-supplied targets and identifiers are placed in fixed positional slots or after `--` so native commands never parse them as options.

## Runtime Localization

UI copy, help output, and diagnostics support runtime localization backed by TOML locale tables embedded in the binary (`crates/app/locales/en.toml` and `crates/app/locales/zh-CN.toml`), defaulting to English (`en`).

At startup, language is resolved once in order: `--lang` > `MO_LANG` > `~/.config/macops/config.toml` (or `$XDG_CONFIG_HOME/macops/config.toml` when `XDG_CONFIG_HOME` is an absolute path) > default `en`. `mo lang <en|zh>` refuses to write through symlinks and updates `lang` atomically via a temporary file without touching any other native tool's config.

## Dependencies and Runtime

| Purpose | Dependencies |
| --- | --- |
| CLI parsing | `clap` |
| Terminal UI | `crossterm`, `unicode-width`, `unicode-segmentation` (no `ratatui`) |
| Serialization | `serde`, `serde_json`, `toml` |
| Process & signals | `nix`, `signal-hook` |

No async runtime is used; concurrency uses `std::thread::scope`. Production code contains no test hooks: tests verify behavior by prepending fake binaries on `PATH` or injecting in-memory adapters rather than reading `MO_*` test environment switches (`MO_LANG` is strictly the user-facing display language override). New dependencies require license allowlist checks (`just deny`) and explicit task authorization.

## Implementation Conventions

- Native processes inherit the terminal. Interactive writes preview and then hand off the terminal directly without fake confirmation dialogs or `--no-tty` adapter defaults. Non-interactive writes with complete, unambiguous arguments print the preview and execute; `--preview` prints without executing.
- State comes solely from native readback. `mo` never creates an install database, copies native payloads, or directly edits native configs.
- Interactivity, color mode, and display language are resolved once at startup and shared across all output.
- The built-in agent catalog [agents.json](../../crates/app/catalog/agents.json) maintains discovery mappings and skill-host declarations. User configuration adds read-only discovery entries only (see [Terminal Agent Discovery](terminal-agent-discovery.md)).
- `mo` never reads or writes the legacy state directory `~/.local/state/macops` (including via `--state-dir` or `XDG_STATE_HOME`) and never replays `active.json`, `operations/`, or `receipts.json`.

### mise Project Directory Resolution

Direct `mo` or `macops` invocations use the process working directory. Launchers that switch into a stable directory first pass top-level `--caller-dir`: an absolute path if the caller directory was captured beforehand, or `--caller-dir=-` if unknown.

Explicit `--project-dir` takes precedence: absolute paths are used directly, and relative paths resolve against the caller directory. When the caller directory is unknown and no explicit absolute path is given, project operations fail and ask for an absolute path. Stable launcher directories, `PWD`, and the executable's directory are never used to backfill an unknown caller directory.

The selected directory resolves to an absolute path `DIR` used to determine the mise config hierarchy loaded upwards from `DIR`. Targeting, preview, and readback all use `DIR`, and writes pass `--cd DIR`. Project declarations preserve the entry path reported by mise, the concrete config layer, and the symlink-resolved target; the effective version is shown separately. When a global override shadows a project request, the declaration in the project TOML remains selectable. When Node is declared only at system, global, or override level, project `unuse` explains the source and refuses to write.

Global operations run from a neutral directory. Node `unuse` passes `--no-prune --path FILE` for the verified config file in either scope. Classify the entry before checking its resolved target. Native identifiers distinguish configured requests (e.g., `node@22`) from exact installed versions (e.g., `node@22.14.0`). `uninstall` requires exactly one installed instance matching the exact version; prefix-only matches or multiple paths for the same version are refused.

### Configuration Query Scope

| Stage | Query | Handling |
| --- | --- | --- |
| List | Bare `target-path` for root, `managed` for members; full `status` only when current diffs are needed | Full diff may evaluate templates; if unsafe to evaluate, keep members and mark diffs unverified |
| Single-target resolve | Match exact full path against file and directory members of `managed` inside the real root | Query `source-path` for that target only when needed |
| Preview | Reuse the same root, member, and type to build `argv` | Never invoke `status` or `diff` just for preview |
| Readback | Query `managed` under the same root and key; run non-recursive `status` or `diff` on that file when content diff is needed | Strict diff uses `chezmoi`'s built-in diff without executing user `diff.command` or `textconv`; on failure, preserve write status and mark unverified |

See [Native Tools Reference](../development/native-tools.md) for version-specific flags and commands.

[Product Spec](native-first-rebuild.md) · [Interaction & CLI](interaction.md) · [Skills & Plugins](skills-and-plugins.md) · [Verification & Acceptance](../development/verification.md)
