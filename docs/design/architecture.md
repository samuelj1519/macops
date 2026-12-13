English | [简体中文](../zh-CN/design/architecture.md)

# mo Architecture

This document defines the responsibilities of native tools, shared modules and user-facing commands. See the [Implementation Plan](../development/native-first-rebuild-plan.md) for migration order and current baseline.

## Native-First Principle

`mo` provides uniform object naming, action discovery, and scope selection. Installation, removal, plugin marketplaces, configuration, and persistent state belong to the native tools that actually own those objects: Homebrew, npm, pnpm, mise, `chezmoi`, `gh skill`, Vercel Skills CLI, and Codex plugin commands. Adapters are partitioned by native tool and are responsible for reading facts, generating native `argv`, and reading results back. `app`, `agent`, `skill`, `pack`, `plugin`, `market`, and `config` are filtered views over those adapters — never add an intermediate category manager layer or duplicate mise invocations separately for `app` and `agent`.

Native tools own configuration resolution, locks and writes. No query sandbox wrapper, hashing of executables or directory trees, snapshot-wide inode/time comparison, extra locks or transactions. Recheck only [identity, containment and target type](#pre-write-refusal). The path rules below distinguish evidence of identity from a change to unrelated metadata.

Expose the native verb with a short gloss when users need to tell similar actions apart.

```mermaid
flowchart LR
  A["Command or menu"] --> B["Resolve object and action"]
  B --> C["Preview native command and scope"]
  C --> D["Recheck target"]
  D --> E["Hand off to native tool"]
  E --> F["Read back the same object when supported"]
```

## Object Identity

Interactive and direct commands identify an object with `ObjectKey { manager, id, scope }`. A selector only accepts aliases supplied by its adapter. The shared matcher treats `@` as part of the native ID.

- Node may appear in both Homebrew and mise simultaneously, distinguished by manager, version, and install path.
- `app` and `agent` resolve exact IDs before aliases in `agent/resolve.rs`. Resolution takes the requested action and entry point. A read-only registration cannot become a writable built-in by alias.
- Homebrew IDs include formula/cask kind and package name, with prefix and install location in scope. npm and pnpm preserve full package names (including `@scope/name`) with the active npm prefix or pnpm global root in scope.
- Configuration keys use `chezmoi`, the relative target path and the active `destDir`. A session observes the managed kind, on-disk type and source path. Details, the action menu and execution share the same write checks.
- User-level skills use `~/.agents/skills`, project-level skills use the repository's `.agents/skills`, and host-private roots are used only for explicit host pack operations. Codex plugin keys use `NAME@MARKET` and the selected Codex home.

When a user specifies only a name and one source fails to verify whether it matched, `mo` does not assume the remaining row is unique. Writes dispatch once to the chosen adapter and never fall back to another manager.

## Core Pipeline

### Design boundary

The target below replaces the inconsistent decisions recorded against `dbf8597`. It describes the next implementation. Keep the current [native command contracts](../development/native-tools.md) and [dependencies](#dependencies-and-runtime).

| Option | Consequence | Decision |
| --- | --- | --- |
| Patch each caller, retaining name lists and strings | Smallest diff, but preview and final check can still apply different installation rules. A shared retry cannot recover a lost root. | Use only for isolated corrections with no shared decision. |
| Introduce a single generic manager and universal action plan | Forces first installs, configuration edits, multi-member selection and native-only handoff into one schema. Duplicates ownership. | Reject. |
| Keep per-action decisions next to the native records and reuse the existing runner | Selection, preview, final check and readback consume the same bound choice. Only process mechanics and output are shared. | Adopt incrementally. Remove duplicate candidate scans, checks and label lookups with their last callers. |

### Facts and decisions

These are responsibilities, not a required set of new types. Reuse existing records where they carry the evidence. Prefer named fields and exhaustive variants for decisions that can change the target. Keep raw CLI arguments at the boundary.

| Owner | Input and result | Invariant |
| --- | --- | --- |
| CLI and picker | Verb, exact ID or user text, supplied filters and starting directory | Preserve explicit choices and omitted arguments. Return the selected record, never a display string. |
| Native adapter | Current records and gaps, each attached to a source, root or member | Distinguish present, known absent and unverified. A verified absence requires a complete relevant query. |
| Domain resolver | Eligible sources for this verb, observed aliases, groups, versions and registrations | Produce no match, a unique choice with capability, genuine alternatives or an unresolved choice. Read-only exact matches never fall through to a writable alias. |
| Domain action | Selection, affected members, provenance, fixed or delegated scope, expected facts and native invocation | One invocation-local plan. A fixed choice uses the shared key. For native scope selection keep the candidate roots separate until identified. Never turn their joined display value into an object key. |
| `dispatch::Operation` and `terminal::handoff` | Plan's machine action ID, label, impact, program, argv, cwd and environment delta | Render the same invocation for preview and execution. Only the chosen native writer may perform the requested change. |
| Adapter and result renderer | Fresh observation under that plan, independent native status, business result and observed change | Adapter establishes facts. Runner controls retry count and exit precedence. Renderer never infers outcomes from a translated description. |

1. Restrict discovery by action and explicit constraints **before** querying. Do not load npm for mise-only `unuse`. Keep unrelated diagnostics local. If a gap could conceal another match, retain the uncertainty even if one row is visible. Read-only views may show partial results with diagnostics.
2. Bind a selection or first-install spec. Distinguish a target, an affected native group and a choice delegated to the tool. If the native command cannot express the requested granularity, stop before launch. Do not expand a subset, split it into independent writes or substitute another manager.
3. The menu and direct entry share the domain eligibility rule. Run it on the initial facts, then on fresh relevant facts after the last required external query. Compare with the original selection. Recheck the three [refusal conditions](#pre-write-refusal) immediately before the writer. A changed selection stops this attempt. Refresh starts a new decision. Preserve native prompts and cancellation.
4. Only start the write once. Separate **native status** (not started, status unknown, exited with code), **verification** (satisfied, confirmed other result, unverified, handoff only) and **change** (observed, unchanged, unknown). Partial effects can coexist with failure. An explicit outcome replaces hidden state passed alongside a `(changed, text)` result. Call the observation with the original action plan on every attempt.
5. Retry only an unverified required observation once, without a second write. Never turn absence in an unreadable root into a successful removal. Known retention after skill removal is a domain failure. Known retention after `forget` can be a valid native answer. [Exit precedence](interaction.md#output-and-exit-codes) stays independent of changed or unchanged. Interruptions restore the terminal. Re-query before any new action.

No background job, saved transaction or cross-tool sequence is needed. `lang` updates only its preference file. `skill doctor --fix` may remove only identified local dangling links. They preview their own effects without inventing a native invocation.

Use Rust enums where needed for `ProjectContext` (outside, verified worktree, unverified with reason), `ActionId` (stable operation) and `ReadbackOutcome` (verdict and supporting evidence). Retain native records and required fields for exhaustive matching at decision points. Prefer existing path helpers. Keep syntax validation in clap and business validation in the domain. Keep existing metadata parsers, standard library concurrency and inline terminal rendering. An async runtime, second parser stack or UI framework cannot recover discarded selection evidence.

### Decisions after native success

Each plan declares whether to **verify a required effect** or **report the state after native handling**. Both need an observable original target. Native failure or lost status takes [exit precedence](interaction.md#output-and-exit-codes). Report any verified partial effects separately. The owning adapter applies the following rules after native zero.

| Condition | Result and exit | Extra query |
| --- | --- | --- |
| All required effects hold | 0. Report the verified effects and separately whether anything changed. | None |
| A named install member is absent from a complete inventory at the selected root, upgrade lost a known member, the installed package differs from the exact requested version, or `unuse` provably reduced a neighbor count | Verification failed, 5. Keep the compatible `readback unverified` marker and identify the proven discrepancy and affected items. No substitution from adjacent installs or other roots. | None |
| At least one selected skill is confirmed present after shared or private pack removal | 1. Report retained and removed skills individually. Apply [host rules](skills-and-plugins.md) for a residual private source lock alone. | None |
| The action promises a state report and that state is known | 0. Retained, unchanged or absent can be reported. Claim fulfillment only when the requested effect was observed. | None |
| Required query failed, actual scope is unknown, source or path evidence conflicts, or identity is unresolved | Diagnose and classify fresh facts again. If still unknown, report pending verification and 5. | One read-only retry of the original plan |

**Which promise applies.** Targeted skill installs, whole-pack requests and upgrades require the S1 and S2 inventory and source checks. Absence in a complete inventory is a known missing member. Missing locks or fields, conflicting paths or a gh row with inconsistent origin leave identity unverified. Report per-root observations for delegated members. `pack native` is handoff only. Market registration and refresh require a matching registration. Confirmed absence from a complete inventory fails verification (5, no retry).

App and agent lifecycle actions report the selected installation's actual state, with separate verification of explicit exact package versions. For mise `unuse` report whether the request remains and protect neighbors. Report config file and management status in the same root. Still managed after `forget` is valid. Plugins report the actual installed state of the same ID. A complete `market remove` query showing the same registration reports still registered (0, no retry). Only confirmed absence warrants a removal claim. A different source under the same name leaving identity uncertain requires the unknown branch.

For multiple members retain each result. A proven required-effect mismatch takes precedence over other unknowns, with confirmed retention on skill removal taking priority at 1. A terminal verdict does not retry due to another unknown member. Otherwise retry unknowns once. For unmet, partial or unknown outcomes show the original target and how to check it read-only. Pause for inspection in interactive mode. Never initiate a corrective write on a nonzero result.

### Paths and ownership

| Question | Required information |
| --- | --- |
| What did the user specify? | Preserve original spelling, whitespace and argument boundaries. Resolve relative paths against the documented caller or project root. A fully absolute marketplace path requires no caller lookup. Do not trim a valid name into another target. |
| Are these two existing locations the same? | Compare resolved paths, and where needed local file identity, after checking whether the native operation addresses a link or its target. Never derive a target directory from the display name when a native record supplies the path. |
| To which layer does it belong? | Keep native entry path, declaration layer and resolved target separately. A global mise entry linked to a project remains global. Compare equivalent spellings of `MISE_GLOBAL_CONFIG_FILE`, `MISE_DATA_DIR` and reported paths consistently. |
| Can this leaf be created? | For a permitted missing leaf use a verified existing parent and the exact remaining components. Distinguish missing from inaccessible. Verify containment and type. Do not require the future file to exist. |
| What may be printed? | Display shortening and localization occur after selection. A formatted path, missing key or translated label cannot establish equality. |

`dbf8597` already records device and inode for directories and additional size/time data for files in `dispatch::Identity`. This differs from the former blanket wording. The design permits identity evidence where it determines the actual selected object or scope. Metadata drift alone adds no fourth refusal rule. Audit existing comparisons against their consumers before changing them. Preserve tests for meaningful target changes. No guarantee extends across process launch.

### Native admission and readback

- Homebrew uses its prefix, kind, rack and native package ID. Only its install check interprets a matching rack directory as occupied. npm uses its package metadata under the selected prefix. pnpm uses the actual direct-member group. A top-level `share` directory alone cannot occupy an npm or pnpm package. Apply the same predicate at planning and recheck. If the native group is not uniquely addressable, stop and show the actual scope.
- For mise keep the requested spelling, declaring layer and installed version distinct. Limit Node discovery to relevant sources. An unrelated Python selector cannot invalidate a verified Node request. An environmental override may leave the active origin unknown. Retain other confirmed rows. To remove a request compare the selected file and the multiplicity of neighboring requests. To uninstall compare exact installed paths and keep declarations.
- For chezmoi retain the lexical target relative to the verified destination. Resolve home aliases without accepting unrelated roots. Preserve the one-file boundary, the shared `blocked_write` decision and the no-write behavior of a refused target. See [configuration query scope](#configuration-query-scope).
- For [terminal agents](terminal-agent-discovery.md) and [skills and plugins](skills-and-plugins.md), domain decisions define which records compete. Query one fresh inventory per required observation. Reuse its indexes only inside that observation.

## Reading Native Facts

Read-only queries read stable native metadata files directly wherever possible: Homebrew receipts and Cellar/Caskroom directories, mise install directories and config files, npm/pnpm global `package.json` files, `SKILL.md` frontmatter, and Codex config files. No cross-run cache is kept; each run reads fresh state using `std::thread::scope` concurrency. Only when no stable metadata file exists does `mo` invoke a read-only native CLI subcommand, preferring flags that avoid executing user templates or plugins. Exact metadata paths are documented in [Native Tools Reference](../development/native-tools.md).

JSON and TOML records use `serde` with `serde_json` and `toml`. For `SKILL.md`, `skill/vercel.rs` extracts top-level scalar fields from a bounded prefix. Unsupported or unreadable data can leave a skill's status unverified. Other sources remain visible.

## Pre-Write Refusal

Preview and execution use the same native command and scope. Immediately before launch, `mo` checks the following facts.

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
