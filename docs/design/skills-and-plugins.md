English | [简体中文](../zh-CN/design/skills-and-plugins.md)

# Skills & Plugins

Skills install by default into user-level `~/.agents/skills` or project-level `.agents/skills` as a single copy. Explicit host pack operations target one native skill root. Codex manages plugins in the selected Codex home. `mo` invokes native tools and reads back the selected scope. Details show the source and location of each same-named item.

| Native Source | Capability Boundary |
| --- | --- |
| `gh skill`, Vercel Skills CLI | Each interprets its own sources and members; writes are scoped to the selected shared root or host-private root; disk entries with unknown provenance show only verifiable state |
| Codex | Executes `add` and `remove` by full plugin ID within configured local marketplaces; candidates and installed items are read back separately |

When granularity or scope cannot be verified, detail views show only verifiable facts and explain why.

## Skills

Skill installation uses `npx skills` or `gh skill`. Hosts that scan `~/.agents/skills` are Codex, Grok, agy, ZCode, and terminal tools dsh, Kimi, and MiMo — they all read that single copy. `mo` does not maintain Cursor desktop and never reads `~/.cursor`.

`mo skill doctor` checks the user and project `.agents/skills` roots for dangling symlinks. Preview cleanup with `--fix --preview`. Cleanup skips links managed by chezmoi.

An invalid explicit project directory stops `mo skill doctor --fix` before any cleanup, including in HOME. Invalid host setting types appear as unverified. Other hosts remain visible.

`mo pack install OWNER/REPO` delegates member selection to Vercel CLI, with `--scope user` pinning user-level scope. Outside a repository, user shared root is the default. Targeted project installs require `--scope project` and a member, defaulting to GitHub CLI. `mo skill uninstall` / `mo pack uninstall` pass `--agent codex` by default (pass `--all-agents` for `--agent '*'`), and fail closed with a non-zero exit code if readback shows the skill is still present.

`mo skill upgrade` updates GitHub CLI-installed skills via `gh skill update`; `mo pack upgrade` updates installed members from the same source. For Vercel installs, ordinary entries show source, scope, and host impact; interactive users can hand off to Vercel, while scripts can explicitly invoke `mo pack native update`.

For a targeted action, check every selected destination and any competing record for that name. A known unrelated member cannot block it. A full pack includes all known destinations from that source. Recheck the worktree from the original caller and run from the selected root. On install, verify each explicitly selected member against its source and actual path. When the native tool picked the members, report only what can be confirmed.

### Vercel Native Mode

`mo pack native` invokes Vercel Skills CLI 1.10.1. Native operations may modify multiple host directories; actual affected members and hosts follow native output.

| Command | Behavior |
| --- | --- |
| `mo pack native add` | Prompts for required source first, then lets Vercel handle selection; supports `--global`, `--agent`, and `--skill` preselection |
| `mo pack native update --source mattpocock/skills` | Updates only installed skills from that source; omitting `--global` or `--project` lets Vercel prompt for scope |
| `mo pack native remove --global` | Lets Vercel pick user-level skills to uninstall; omitting `--global` searches project-level skills from the caller directory |

Scripted runs must pass `--yes` explicitly. Install and remove require specifying `--global`, host and member or removal target; update requires `--source` and a scope. Use `--preview` to inspect arguments passed to the native command. Vercel Skills CLI 1.10.1's Cursor target still uses `.agents/skills` via the shared entry.

### Host Skill Config Paths

`mo skill show <NAME>` reports the settings observed on this run for six hosts. The matrix describes the available evidence. Runtime behavior can also depend on permissions, global rules or other copies of the skill.

| Host | Read Fields |
| --- | --- |
| Codex | `[[skills.config]]` in `$CODEX_HOME/config.toml` (default `~/.codex/config.toml`) |
| Grok | `[skills].disabled` in `$GROK_HOME/config.toml` (default `~/.grok/config.toml`) and skill frontmatter |
| ZCode | Skill settings in `~/.zcode/cli/config.json` |
| agy, Kimi, MiMo | Invocation fields in `SKILL.md` frontmatter only |

For a separate config file managed by chezmoi, run `mo config edit <path>` and review `mo config apply <path> --preview` before applying that file. For an unmanaged file, use the host's settings. `mo` never writes these settings directly.

### Host Capability Packs

In `mo pack`, you can pick a specific host interactively, or pass `--host <agy|continue|windsurf>` directly. Preview shows the concrete skill directory while the native UI handles installation, auditing, and confirmation.

| Host | User-Level Skill Directory |
| --- | --- |
| `agy` | `~/.gemini/config/skills` (shared by Antigravity CLI and desktop) |
| `continue` | `~/.continue/skills` |
| `windsurf` | `~/.codeium/windsurf/skills` |

Example: `mo pack install mattpocock/skills --host continue --preview`. `install` uses Vercel CLI to copy the whole pack from source. `upgrade` refreshes the pack from the same source, overwriting existing members and adding new ones while preserving local members removed upstream. Vercel stores per-host install records under that host's `.local/state/skills/.skill-lock.json`; skills lacking a recorded source can be adopted via one explicit install.

`uninstall` selects the exact recorded members belonging to that pack. If a same-named shared skill exists, uninstall stops because native cleanup may also touch the shared copy. Because the native tool can retain provenance entries even after private files are removed, listings also cross-check actual files and directory creation timestamps; if a same-named directory was recreated after the lockfile updated, run an explicit pack install first to establish provenance before refreshing or uninstalling.

Hosted refresh must account for every previously verified member, even when the upstream removed one. New members are allowed. A missing or conflicting lock record, a replacement directory without a current record or a missing manifest leaves the result unverified.

## Plugins

`mo plugin ls` and `mo market ls` query Codex directly. Omitting `--host` preserves the host column in scripted lists. Direct plugin and marketplace writes require `--host codex`.

Use `--scope DIR` to choose a Codex home for both queries and writes. The default is `$CODEX_HOME` or `~/.codex`. The plugin list includes installed plugins and available candidates. Incomplete marketplace queries, duplicate plugin IDs and configuration-only records produce read-only details. When the cache is the only version evidence, a single directory identifies the candidate. Multiple directories yield `version: null` and the common cache path in JSON.

Use `mo plugin show NAME@MARKET --json` to inspect a plugin. To preview a write, run `mo plugin install NAME@MARKET --host codex --preview` or `mo plugin uninstall NAME@MARKET --host codex --preview`. The marketplace and plugin must each resolve uniquely. The selected Codex home, market root and source must still match at launch. Partial queries keep their diagnostics.

`mo plugin` manages plugins. `mo market` adds, refreshes and removes marketplaces. Adding the same name can replace a source. Removal can also uninstall plugins, so the preview lists known installations. Codex refresh applies to Git marketplaces.

Post-install hints appear only when the next step is genuinely applicable (for example, noting that Codex still requires installing the plugin itself) and never auto-chain writes.

## Read-Only Inspection

See [Skill and Plugin Inspection](interaction.md#skill-and-plugin-inspection) for host settings and provenance. `mo skill ls` shows invocation mode and supports `--mode auto|manual`.

Codex does not merge same-named skills and may list duplicates simultaneously; Grok deduplicates by directory precedence. Read-only status reports provenance rather than making a product guarantee about which directory a host will load.

## Scope Boundaries

- No cross-tool "install to many hosts at once" transactions and no automatic cross-tool syncing.
- Never write skill packs into `~/.cursor/skills` or `~/.codex/skills`, and never copy or link local installs for Cloud Agents.
- Never edit `SKILL.md` in `.agents` to toggle invocation, and never use `skill-profiles.json` as a control plane.
- Never directly rewrite native configs or copy plugin payloads.
- Available verbs, member granularity, and config fields follow the active native command version.

## Target behavior for the next implementation

These decisions guide [S1, S2 and S5](../development/native-first-rebuild-plan.md) and their [acceptance cases](../development/decision-tests.md). At `dbf8597`, installation can drop the project diagnostic and pool names across roots. The terminal handoff returns a process status with no receipt identifying the user's choice. Treat the following as design requirements pending implementation.

### S1 · Install into the intended root

For `mo pack install owner/repo --member alpha --member beta`, an existing user copy of `alpha` cannot complete a project install that contains only `beta`. Preserve the selected manager, original source and requested members. Keep each possible root and its records separate, including in the preview. Never use a display string joining two roots as the identity of a destination.

| Context | Decision before handoff |
| --- | --- |
| Explicit user scope | Use the user root. No project inference is needed. |
| Explicit project scope | Require a verified project. Use gh for one member or the whole pack. Vercel does not provide this targeted project action here. Reject unsupported subsets without splitting the write or expanding it to the entire pack. |
| Default Vercel scope, confirmed outside a repository | Use the user root and pass `--global`. |
| Default Vercel scope, verified project | Preview both possible roots. In a terminal, leave the choice to Vercel and omit `--global`. |
| Default scope depends on an unverified project | Explain why the worktree could not be established. Stop with 4 before generating a global write. Offer explicit user scope or a verified project. A Git include alone does not establish that the caller is outside a repository. |

For noninteractive shared installation via Vercel, check first for explicit user scope and a member selection (one or more names or `--all-members`). Missing input returns 1. Preview can still show possible roots. Decide member selection independently of root selection.

| Root | Members specified by the caller | Members chosen by the native tool |
| --- | --- | --- |
| Fixed | Require each member's native record, source and actual destination in this root. An unchanged complete set is valid. | Report observed members and changes in this root. Do not infer a requested count or cancellation. |
| Delegated | Require evidence of the actual choice before applying the fixed-root check. A complete set in one root or a difference between snapshots does not identify the choice. | Report observations separately for each root. Leave the choice unknown without a receipt. |

`--all-members` requests the entire pack. Check the full set when the native catalog establishes it, as for gh. Vercel's `--skill '*'` conveys intent. Without a complete source inventory, require an established root, at least one verified same-source record and verification of all known same-source destinations. Report the coverage limit. Native success with those checks satisfied can return 0 without claiming upstream completeness. Do not add a network lookup to infer the set.

When native chooses the members, native zero with observations available per root can return 0 even if nothing changed. Retry a failed required query of the original candidate roots. Explicit members or a whole-pack request require evidence of the actual scope. Explain the potential for uncertain verification before interactive scope selection. For verifiable named members choose a supported scope explicitly as above.

After the last lookup, recheck the chosen scope or allowed roots, the worktree if relevant and each target's uniqueness and type. Stop a stale plan with 4. [Distinguish confirmed absence from insufficient evidence](architecture.md#decisions-after-native-success) after handoff. A confirmed missing member in a complete inventory yields 5 without retry. Requery the same candidate roots once, read-only, only for insufficient evidence. After native success, unresolved evidence yields 5. Preserve native failures even if some files changed. Never retry the write or select another manager. `pack native` remains a direct handoff.

### S2 · Update, remove and clean up

- Group records by manager and root. Resolve ties interactively or return 3 without a terminal. A confirmed unrelated entry cannot block a targeted action. An unreadable possible competitor for the same destination precludes a unique choice. For a pack, include all known members from the selected source in that root.
- Use the recorded directory for gh updates even when it differs from the skill name. Check that the native selector identifies that record uniquely. Recheck the original worktree, destination and type after the last query. Refuse an invalidated plan with 4. Read back the same members, paths and source. gh provides no uninstall here.
- For Vercel updates, keep the recorded source, selected scope and known host impact in the preview. Preserve native handoff. For shared removal, confirm that the **original** root is still observable and that the selected paths and corresponding lock entries are absent. After native success, a confirmed remaining skill gives 1 without a retry. Conflicting or unavailable evidence follows the one-read retry and exit 5 rule. A different empty root cannot establish removal. Host-private packs use the separate lock and file rules above.
- `skill doctor` preserves project and chezmoi diagnostics on stderr in text, JSON and TSV. An invalid explicit project directory permits no cleanup. If chezmoi ownership cannot be checked, refuse cleanup with 4. Before unlinking, verify that each previewed entry is still the same unmanaged dangling link in the selected root. Skip managed links. Report unresolved entries or failed cleanup with 5.

### S5 · Operate on one Codex home

Keep both list formats compatible, including the host column when the caller omits `--host`. Browsing and direct commands must agree on the selected home, market, plugin ID, local source and permitted action. Retain the explicit host requirement for direct writes.

| Task | Required evidence |
| --- | --- |
| Install or remove a plugin | A complete market identity list, a unique local market and one matching `NAME@MARKET` with a usable local source. A relative source needs a verified native base. Recheck the selected home, market root, source and action before dispatch. Afterwards report the installed state for that ID separately from enabled state and version. |
| Add a market | Match a comparable source uniquely or establish that it is new. Two unknown sources never match. Resolve absolute local paths independently of the caller directory. Resolve relative ones against the project or caller. Preserve significant spaces. Verify the registration by source afterwards. |
| Refresh or remove a market | Match a unique name and source. Refresh requires a Git market. Preview known affected plugins and disclose gaps in the impact list. Check the same registration after refresh. Report removal only when a complete query confirms absence. If the same registration remains, report still registered and return 0 without retry after native success. |

Distinguish an optional field omitted by Codex from a malformed value. Keep diagnostics for unrelated fields. If any row could change target identity or uniqueness, show read-only details and withhold the write. Config fallback cannot prove absence. After handoff, missing required evidence follows the same retry and exit rules as S1.

[Product Spec](native-first-rebuild.md) · [Interaction & CLI](interaction.md) · [Native Tools Reference](../development/native-tools.md)
