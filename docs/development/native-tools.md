English | [简体中文](../zh-CN/development/native-tools.md)

# Native Command Integration Reference

This page is the adapter reference: where each native tool reads from, what argv it executes on write, and how it reads back after a write. See [Architecture](../design/architecture.md) and [Interaction Design](../design/interaction.md) for shared conventions, and [Safety Red-Line Contracts](verification.md#safety-red-line-contracts) for red-line tests. Listed versions are the verified versions; check `--help` first for other versions.

- **Read**: Read native metadata files directly without building a cache, using `std::thread::scope` across multiple sources; fall back to the native CLI only when no stable file exists. Explain network-accessing queries beforehand and keep them cancellable.
- **Write**: Object keys `(manager, native_id, scope)` must be unique; place targets after `--` or validate that they do not start with `-`. Preview the native command and scope first; hand the terminal directly to the native command when a TTY is present; never add `--no-tty`, `--yes`, or `--force` by default, and never leak query-only flags into write commands.
- **Pre-launch verification** checks only three things: the key is still unique, the path stays within its scope or `destDir`, and the target type has not changed.
- **Readback**: Re-read native records using the same object key. Incomplete readback is marked "unverified" with no automatic retry; a missing record or failed query does not prove uninstallation.

## Skills and Plugins

Verified with gh `2.103.2`, Vercel Skills CLI `1.10.0` (`mo` pins `skills@1.10.1` via `npx`), Claude Code `2.1.332`, and Codex `0.173.0`. Skills install only into the shared root `ROOT` (`~/.agents/skills` or `<repo>/.agents/skills`); plugins install per host; pack operations are covered in [Skills and Plugins](../design/skills-and-plugins.md).

### Skills

Read `ROOT/*/SKILL.md` frontmatter; `gh` writes source metadata into skill files on install. Vercel lockfiles: globally `$XDG_STATE_HOME/skills/.skill-lock.json` (or `~/.agents/.skill-lock.json` when unset), and `skills-lock.json` per project. A skill belongs to a manager only when member, path, and lockfile source match; a missing lockfile does not mean uninstalled. Fallbacks: `gh skill list --dir ROOT --json skillName,sourceURL,scope,version,pinned,path`; `skills list [--global] --json` (this version aggregates by name, returning only one row when both the shared root and Cursor's private root have a same-named skill).

| Action | argv and constraints |
| --- | --- |
| gh install | `gh skill install OWNER/REPO MEMBER --dir ROOT` (add `--from-local` for local sources). Takes one member; explicit whole-pack install replaces `MEMBER` with `--all` |
| gh update | `gh skill update MEMBER --dir ROOT`; queries upstream (even with `--dry-run`). No uninstall in this version; never uninstall cross-tool |
| Vercel install | `skills add SOURCE --global --agent codex --skill MEMBER`; repeat `--skill` for multi-select; glob matches must equal the previewed set; pass literal `*` for a full pack. Do not use `--all` (selects all hosts); `--agent cursor` and `universal` are not the shared root. Project-level installs use `gh`. Post-install may prompt for `find-skills`—note in preview. List local members with `skills add SOURCE --list` |
| Vercel remove | `skills remove MEMBER --agent codex [--global]`; native tool may leave the shared directory behind—verify via readback |
| Vercel update | `skills update` cannot restrict hosts, so normal entries do not run it; only `mo pack native update` delegates to Vercel, with a preview warning that other hosts may be affected |

[gh skill install](https://cli.github.com/manual/gh_skill_install) · [Vercel Skills CLI](https://github.com/vercel-labs/skills) · [Skills and Plugins](../design/skills-and-plugins.md)

### Host Skill Configuration (Read-Only)

`mo` only discovers and displays each host's invocation config; it does not generate toggle plans or modify `SKILL.md` or `agents/openai.yaml`. Edits go through `mo config edit <path>` followed by single-file `apply`, taking effect in new host processes. See [Skills and Plugins](../design/skills-and-plugins.md).

| Host | Location and fields |
| --- | --- |
| Codex 0.174.0 | `[[skills.config]]` in `$CODEX_HOME/config.toml` (default `~/.codex`), last match wins; `policy.allow_implicit_invocation` in `agents/openai.yaml` |
| Grok 2.0.15 | `[skills].disabled` in `$GROK_HOME/config.toml` (default `~/.grok`), applies by name across all worktrees; frontmatter `disable-model-invocation`, `user-invocable` |
| agy 1.5.26 | frontmatter `disable-slash-command` |
| Kimi 2.9.0 | frontmatter `disableModelInvocation` and its two aliases, `type: flow` |
| MiMo 0.1.18 | frontmatter `disable-model-invocation`, `hidden`; never run `mimo debug skill` (migrates database) |
| ZCode 0.17.3 | `skills` path mapping and `enable` in `~/.zcode/cli/config.json`; never run `zcode skills list` |
| Claude Code | `skillOverrides` across settings layers; see next section |

Hosts that scan `~/.agents/skills`: Codex, Grok, agy, ZCode, dsh, Kimi, and MiMo. Claude Code (including `claude-kimi` and `claude-mi`) does not scan it. `mo` never reads `~/.cursor`.

### Claude Plugins

Read `plugins/installed_plugins.json`, `plugins/known_marketplaces.json`, and `enabledPlugins` in `settings.json` under config directory `C`; the `project` layer is `<repo>/.claude/settings.json` and the `local` layer is `<repo>/.claude/settings.local.json`. Fallbacks: `CLAUDE_CONFIG_DIR=C claude plugin list --json` (no `--scope`; `--available` lists candidates) and `claude plugin marketplace list --json`. `plugin details` has no JSON output and cannot select a layer, so it is not used for targeted lookups.

Write: `CLAUDE_CONFIG_DIR=C claude plugin <install|update|uninstall|enable|disable> --scope <user|project|local> NAME@MARKET`, one verb and one ID per invocation.

- Pass `CLAUDE_CONFIG_DIR` only to the child process; this version has no `--config-dir`, and neither `--settings` nor `--scope` replaces it.
- Always pass `--scope` explicitly; omitting it lets the CLI auto-pick a layer. `project` and `local` are offered only inside an actual repository; requesting `project` in `$HOME` is rejected outright.
- Never bulk-disable, auto-register marketplaces, or auto-answer prompts. Marketplaces are registered only in the selected config directory.
- Install/enable may pull dependencies, uninstall may clear plugin data, and update may require a restart—state these in the preview. When dependencies block disable, preserve native state and do not auto-run suggested commands.

Readback: Re-read `installed_plugins.json` and that layer's `enabledPlugins` for the same ID and scope.

In `2.1.332`, marketplace records separate `source` from a potentially missing `installLocation`; do not treat marketplace names or upstream URLs as local paths. Regular skills inspect provenance-tagged `skillOverrides`, distinguishing "unconfigured" from "explicitly set to the same value". Plugin skills check only `enabledPlugins` when `followsSyncedSkillState` is not true, and match `skillOverrides` by source and name when it is true; mark "unverified" when indeterminate. The native `/skills` menu writes to the project `local` layer. [Plugin scopes](https://code.claude.com/docs/en/plugins/install#choose-an-install-scope) · [Skill visibility overrides](https://code.claude.com/docs/en/skills#override-skill-visibility-from-settings)

### Codex Plugins

Query: `codex plugin list --marketplace MARKET --json`. `installed[]` fields `pluginId`, `marketplaceName`, `installed`, and `enabled` distinguish identity and state (version may be absent); `--available` lists candidates. Without `--marketplace`, remote failures only warn on stderr and exit 0 with a partial list, leaving omitted items unverified. Write: `codex plugin add NAME@MARKET` and `codex plugin remove NAME@MARKET`, restricted to configured local marketplaces; no single-plugin enable/disable, `remove` may clear caches, and `remote-global` mutates account state so it is not exposed. [0.173.0 implementation](https://github.com/openai/codex/blob/rust-v0.173.0/codex-rs/cli/src/plugin_cmd.rs)

## Claude Code

One mise-managed `aqua:anthropics/claude-code` installation paired with multiple configuration directories; see [Claude Code Instances](../design/claude-code-instances.md). Verified with mise `2026.10.19`.

| Purpose | Native invocation |
| --- | --- |
| Installation | Read `[tools]` requests from global mise config and resolve the actual `claude` binary under the install dir. Fallback: run `mise ls --global --json` and `mise ls --installed --backend aqua --json` in a neutral directory, both filtered for `aqua:anthropics/claude-code`. Do not substitute PATH shims |
| Pin | `mise --cd <neutral-dir> use --global --pin aqua:anthropics/claude-code@<full-version>`; this version may choose target files via `write_targets.tools`—resolve before preview |
| Upgrade | `mise --cd <neutral-dir> upgrade --global aqua:anthropics/claude-code`; `--global` includes system requests, so refuse if a same-named system request exists. Do not default to `--bump` or `--prune`. Exit 0 may still keep the previous version—re-read request, version, and path |
| Config | Confirm membership via [Configuration Queries](#configuration-queries); `chezmoi diff --recursive=false -- <target>` prints `not managed` and exits 1 for unmanaged targets—empty stdout does not imply no diff |

## App Lifecycle

Covers direct global installations in Homebrew, npm, and pnpm (excluding project dependencies). Write commands inherit the user environment.

### Homebrew

Verified with `7.0.15-24-g1f8f55c`. Resolve roots via `brew --cellar` and `brew --caskroom`, then read directly: formulae from `<Cellar>/<name>/<version>/INSTALL_RECEIPT.json` (`source.tap`), and casks from `<Caskroom>/<token>/.metadata/INSTALL_RECEIPT.json` (`source.version`) plus `.metadata/<version>/<timestamp>/Casks/`. Fallback: `HOMEBREW_NO_AUTO_UPDATE=1 brew list --versions --json`; if missing `jq` causes a Ruby fallback, stop.

Write: `brew <install|upgrade|uninstall> --formula|--cask <qualified-name>`, one package per call, re-reading by the same prefix, type, and name afterward. Distinguish same-named formulae vs. casks, multiple prefixes, and multiple kegs in one rack; do not write if argv cannot unambiguously target the chosen keg. `node@22` can be a formula name; an installed patch version is not. Upgrade may reinstall dependents and uninstall may remove dependencies—note in preview. [list.sh](https://github.com/Homebrew/brew/blob/1f8f55ce63f7fec6a65ecbf00d032a48d3b7ad80/Library/Homebrew/list.sh) · [cask tab.rb](https://github.com/Homebrew/brew/blob/1f8f55ce63f7fec6a65ecbf00d032a48d3b7ad80/Library/Homebrew/cask/tab.rb)

### npm and pnpm

**npm 12.2.2** (mise Node `26.13.1`; Homebrew's npm `11.20.0` is read-only): obtain `P` via `npm prefix -g`, read `P/lib/node_modules/<name>/package.json`, preserving `@scope/name`. Fallback: `npm ls -g --depth=0 --long --json --ignore-scripts` (in this version, `--ignore-scripts` also disables `.npm-extension.*`). Write: `npm install -g --prefix P <pkg[@version]>`, `npm update -g --prefix P <pkg>` (updates to wanted, which may downgrade), `npm uninstall -g --prefix P <pkg>`. Deduplicate two npm binaries pointing to the same installation by package path. [ls.js](https://github.com/npm/cli/blob/v12.2.2/lib/commands/ls.js)

**pnpm 11.7.0** (standalone): `pnpm root -g` is the global layout root rather than a package path; each install group has its own `package.json`, and `store-dir` must be configured explicitly. Fallback: `pnpm list -g --depth=0 --json`. Write: `pnpm add -g <pkg[@version]>`, `pnpm update -g <pkg>` (`--latest` crosses constraints), `pnpm remove -g <pkg>`. Native commands operate by group: `update` acts on groups matching the alias, `remove` deletes the whole group and its bins, and `add` may replace a same-alias group and prune unreferenced directories. Upgrade or remove only a unique group whose sole direct member is the chosen alias. A cached entry in the store does not mean installed. [globalUpdate.ts](https://github.com/pnpm/pnpm/blob/v11.7.0/global/commands/src/globalUpdate.ts)

## mise and Node

Verified with `2026.10.19`. Obtain `DIR` per [Architecture](../design/architecture.md), where `FILE` is the absolute path of the declaring config file; global objects use a neutral directory.

Read literal `node` requests under `[tools]` in config files (global files respect `MISE_CONFIG_DIR` and `MISE_GLOBAL_CONFIG_FILE`), and read installs from `$MISE_DATA_DIR/installs/node/<version>`. Because `config ls` evaluates variables and env, fallbacks pass `--no-env --no-hooks` with `MISE_OFFLINE=1`:

- `mise --cd DIR config ls --json`: `path`, `tools`, `override`; `override: false` does not prove project ownership.
- `config get --file FILE tools.node`: raw request string (TOML only).
- `ls --current --json node`, `ls --installed --backend core --json node`: active request and `install_path`.

Ownership: system, global, and override files discovered from a neutral directory form the baseline—even if redirected into a project, they remain baseline. A project entry `L` resolving via symlink to `T` is writable only when `T` stays inside discovery directory `A` and the request is unique (preview displays both `L` and `T`); otherwise report that no editable Node config declaration could be determined. System, override, `.tool-versions`, and language version files are read-only.

Write (`unuse` and `uninstall` are strictly separate):

- `mise --cd DIR unuse --no-prune --path FILE node@<raw-request>`. A bare tool name deletes all Node requests in that file, and omitting `--no-prune` may remove installations.
- `mise --cd DIR uninstall node@<full-version>`: keeps config requests and affects all callers. When the version is missing, native mise performs prefix matching, so the pre-launch installed path must be the exact previewed one. Never pass prefixes, bare names, or `--all`.

Readback: Re-read the config request and installed path separately; if shim rebuilding fails after deletion, report both the native failure and the actual filesystem effect. [config ls](https://github.com/jdx/mise/blob/v2026.10.19/src/cli/config/ls.rs#L117-L144) · [uninstall](https://github.com/jdx/mise/blob/v2026.10.19/src/cli/uninstall.rs#L221)

## Configuration Queries

Verified with chezmoi `v2.73.3`. `D` is the `destDir` returned by bare `chezmoi target-path`, and `P` is the absolute path of a target inside `D`; out-of-bounds paths are never passed to native commands.

| Purpose | Native command |
| --- | --- |
| Full list | `chezmoi managed --path-style=absolute --nul-path-separator`; full `status` evaluates all templates—mark "diff unverified" when unsafe |
| Exact member | Same with `--include=files -- P` (or `--include=dirs` for dirs), matched by full path; a directory having children does not prove it is a file |
| Source & diff | `chezmoi source-path -- P`; `chezmoi status --recursive=false -- P` (`diff` has the same shape) |

Every query except `target-path` evaluates `.chezmoiignore` and `.chezmoiignore.tmpl`.

Write: `chezmoi edit|re-add|add|forget -- P` and `chezmoi apply --destination D --include=files --recursive=false -- P`. Preserve the native editor and confirmation prompts; committing dotfiles in git is outside config actions.

- `apply` accepts only a single managed regular file inside `D`; missing target, full-tree, and directory `apply` are rejected at parse time—never entering the UI and never executing non-interactively.
- Even with `--include=files --recursive=false`, native chezmoi may still replace a non-empty directory at the target with a source file, so pre-launch checks verify the target is inside `D` and is not a directory. Concurrent swaps after launch match running chezmoi directly; see [Architecture](../design/architecture.md).
- `forget` requires a successful query showing the member disappeared, distinguishing "member removed", "query failed", and "still managed". In this version, non-TTY `forget` loops on prompts at EOF.
