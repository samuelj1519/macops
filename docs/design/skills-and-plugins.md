English | [简体中文](../zh-CN/design/skills-and-plugins.md)

# Skills & Plugins

Skills install by default into user-level `~/.agents/skills` or project-level `.agents/skills` as a single copy. Explicit host-targeted capability pack operations write only to that host's single native skill root. Plugins install per host. `mo` invokes native tools and reads back the selected scope; when same-named items exist, detail views display each source and location without merging or deleting them.

| Native Source | Capability Boundary |
| --- | --- |
| `gh skill`, Vercel Skills CLI | Each interprets its own sources and members; writes are scoped to the selected shared root or host-private root; disk entries with unknown provenance show only verifiable state |
| Claude Code | Targeted by config directory, full plugin ID, and `user` / `project` / `local` layer; project layer requires a valid working tree |
| Codex | Executes `add` and `remove` by full plugin ID within configured local marketplaces; candidates and installed items are read back separately |

When granularity or scope cannot be verified, detail views show only verifiable facts and explain why.

## Skills

Skill installation uses `npx skills` or `gh skill`. Hosts that scan `~/.agents/skills` are Codex, Grok, agy, ZCode, and terminal tools dsh, Kimi, and MiMo — they all read that single copy. `mo` does not maintain Cursor desktop and never reads `~/.cursor`.

Official Claude Code (`~/.claude`) does **not** scan `.agents`. `~/.claude/skills/` manages automatic, manual-only (`user-invocable-only`), and disabled (`off`) invocation via links or official `skillOverrides`. Dangling symlinks in `~/.claude/skills/` can be diagnosed and cleaned with `mo skill doctor [--fix]` (skipping chezmoi-managed links). Never treat `skill-profiles.json` as a control plane, and never edit `SKILL.md` inside `.agents` to toggle invocation: installer updates typically overwrite fields written there.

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

Skill detail views list each host's skill configuration file path and raw values read on this run (read-only), without guessing runtime effective state or generating toggle plans:

| Host | Read Fields |
| --- | --- |
| Codex | Skill configuration in `config.toml` |
| Grok, agy, Kimi, MiMo, ZCode | Respective user config files and invocation fields in skill frontmatter |
| Claude Code | `skillOverrides` in `~/.claude/settings.json` |

Raw values are not effective runtime results; when global rules, permissions, same-name shadowing, or plugin overrides cannot be ruled out, status is marked "unverified". Exact host paths follow the [built-in agent catalog](../../crates/app/catalog/agents.json) and respect native environment variables such as `CODEX_HOME`.

To change invocation behavior, detail views show the file path and copyable commands: if managed by `chezmoi`, run `mo config edit <path>` followed by single-file `mo config apply <path>`; otherwise use the host's own settings mechanism. `mo` never writes these config files directly.

### Host Capability Packs

In `mo pack`, you can pick a specific host interactively, or pass `--host <claude|agy|continue|windsurf>` directly. Preview shows the concrete skill directory while the native UI handles installation, auditing, and confirmation.

| Host | User-Level Skill Directory |
| --- | --- |
| `claude` | Official `~/.claude/skills` |
| `agy` | `~/.gemini/config/skills` (shared by Antigravity CLI and desktop) |
| `continue` | `~/.continue/skills` |
| `windsurf` | `~/.codeium/windsurf/skills` |

Example: `mo pack install mattpocock/skills --host claude --preview`. `install` uses Vercel CLI to copy the whole pack from source. `upgrade` refreshes the pack from the same source, overwriting existing members and adding new ones while preserving local members removed upstream. Vercel stores per-host install records under that host's `.local/state/skills/.skill-lock.json`; skills lacking a recorded source can be adopted via one explicit install.

`uninstall` selects the exact recorded members belonging to that pack. If a same-named shared skill exists, uninstall stops because native cleanup may also touch the shared copy. Because the native tool can retain provenance entries even after private files are removed, listings also cross-check actual files and directory creation timestamps; if a same-named directory was recreated after the lockfile updated, run an explicit pack install first to establish provenance before refreshing or uninstalling.

Hosted refresh must account for every previously verified member, even when the upstream removed one. New members are allowed. A missing or conflicting lock record, a replacement directory without a current record or a missing manifest leaves the result unverified.

## Plugins

Plugins are keyed by `manager + native id + scope`. `claude plugin` targets the official `~/.claude` directory with an explicit `user`, `project`, or `local` `--layer`. `project` and `local` are offered only when the working directory is an actual repository; requesting `project` layer from `$HOME` fails immediately. Marketplace paths are registered inside `~/.claude/plugins/marketplaces/`.

`mo plugin ls` and `mo market ls` prompt for a host in an interactive terminal and combine Claude Code and Codex by default in scripts. Limit the query with `--host claude` or `--host codex`. Read local records first and use native queries when needed. Missing or conflicting state stays unverified. Claude project and local layers match worktree identity. Before launch, verify the selected marketplace origin and location, even when only the repository changed. Codex requires one local marketplace for a plugin write. A partial query keeps its diagnostics.

`mo plugin` manages plugins. `mo market` adds, refreshes and removes marketplaces. Adding the same name can replace a source. Removal can also uninstall plugins, so the preview lists known installations. Codex refresh applies to Git marketplaces.

Post-install hints appear only when the next step is genuinely applicable (for example, noting that Codex still requires installing the plugin itself) and never auto-chain writes.

## Read-Only Inspection

`mo skill show` and `mo plugin show` display read-only host status and provenance (see [Skill and Plugin Inspection](interaction.md#skill-and-plugin-inspection)). Skill detail shows 6 shared-discovery hosts (Codex, Grok, agy, Kimi, MiMo, ZCode) together with native config paths, copyable `mo config edit` / `mo config apply --preview` guidance, official `~/.claude` `skillOverrides`, and symlink checks. `mo skill ls` includes the `Mode` column (`auto` / `manual`) and supports `--mode auto|manual` filtering.

Raw `skillOverrides` distinguishes unset, `on`, `name-only`, `user-invocable-only`, and `off` without computing effective results. Inspecting Claude details reads only `~/.claude` settings, plugins, and skill locations without following links to enumerate shared skill directories. See [Claude skill visibility settings](https://code.claude.com/docs/en/skills#override-skill-visibility-from-settings).

Codex does not merge same-named skills and may list duplicates simultaneously; Grok deduplicates by directory precedence. Read-only status reports provenance rather than making a product guarantee about which directory a host will load.

## Scope Boundaries

- No cross-tool "install to many hosts at once" transactions and no automatic cross-tool syncing.
- Never write skill packs into `~/.cursor/skills` or `~/.codex/skills`, and never copy or link local installs for Cloud Agents.
- Never edit `SKILL.md` in `.agents` to toggle invocation, and never use `skill-profiles.json` as a control plane.
- Never directly rewrite native configs or copy plugin payloads.
- Available verbs, member granularity, and config fields follow the active native command version.

[Product Spec](native-first-rebuild.md) · [Interaction & CLI](interaction.md) · [Claude Code Instances](claude-code-instances.md) · [Native Tools Reference](../development/native-tools.md)
