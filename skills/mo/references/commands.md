# mo Command Reference

Verify the local binary with `mo --version`. `mo --help` lists all seven domains (`app`, `agent`, `skill`, `pack`, `plugin`, `market`, `config`) plus `lang`; `mo <command> --help` prints offline usage generated from the command tree. Always treat the local `--help` output as authoritative for flags.

Common subcommands support short aliases (`ls`, `add`, `update`, `rm`) alongside `list`, `install`, `upgrade`, and `uninstall`. List queries support `--json` and `--format tsv`.

## Display Language

Default display language is English (`en`). Override per invocation with `--lang <en|zh>` or `MO_LANG=<en|zh>`, or persist a default in `~/.config/macops/config.toml` (`$XDG_CONFIG_HOME/macops/config.toml` when set to an absolute path):

- `mo lang` — show active language, resolution source, and config path (supports `--json` and `--format tsv`).
- `mo lang <en|zh>` — save default language (supports `--preview`).

## Read-Only Query Entries

| Task | Read-Only Command |
| --- | --- |
| List local apps | `mo app ls`, optionally filtered with `--manager mise`, `homebrew`, `npm`, or `pnpm` |
| Inspect project Node requests and installed versions | Run `mo app ls --manager mise` in the project directory, or pass top-level `--project-dir <DIR>` |
| List terminal agents and official Claude Code (`~/.claude`) | `mo agent ls`; `mo agent show claude` or `mo agent show codex` |
| List host plugins (Claude Code + Codex) | `mo plugin ls` (pick a host in the terminal or use `--json` for both), or filter with `--host claude` / `--host codex` |
| List plugin marketplaces (Claude Code + Codex) | `mo market ls` (pick a host in the terminal or use `--json` for both), or filter with `--host claude` / `--host codex` |
| List skills and invocation mode | `mo skill ls`; filter with `--mode auto` or `--mode manual`; `mo skill show <NAME>` prints 6-agent config status & paths |
| Diagnose dangling `~/.claude/skills` symlinks | `mo skill doctor` (pass `--fix --preview` to preview cleanup, `--fix` to remove) |
| List installed capability packs and source catalogs | `mo pack ls`; `mo pack catalog mattpocock/skills` (defaults to `--manager skills`; pass `--manager gh-skill` for GitHub) |
| List managed config files and current diffs | `mo config ls`; `mo config show <TARGET_PATH>`, `mo config diff <TARGET_PATH>` |
| Inspect display language configuration | `mo lang` (or `mo lang --json`) |

## Common Recommendations

| User Intent | Read Evidence First | Recommended Command |
| --- | --- | --- |
| Remove Node 22 request from current project | Request source file in `mo app ls --manager mise` | `mo app unuse --manager mise --id node@22 --scope project --project-dir <DIR>` |
| Uninstall a specific installed Node version | Exact installed version from `mo app ls --manager mise` | `mo app uninstall --manager mise --id node@<EXACT_VERSION>` |
| Upgrade a terminal agent | `mo agent ls` | `mo agent upgrade codex` |
| Remove a shared skill across all hosts | `mo skill ls` | `mo skill uninstall <NAME> --all-agents` (use `--preview` first) |
| Install or enable a plugin | `mo plugin ls` / `mo market ls` | `mo plugin install <NAME@MARKET> --host claude --layer user` or `--host codex` |
| Edit a managed configuration file | `mo config diff <PATH>` | `mo config edit <PATH>`, then `mo config apply <PATH>` |
| Adjust a host's skill invocation config | Host config path printed by `mo skill show <NAME>` | If chezmoi-managed: `mo config edit <PATH>` then single-file `mo config apply <PATH>`; otherwise use the host's own settings |

`unuse` removes only a configured request, while `uninstall` removes an installed version; they do not substitute for each other. `mo` does not switch Node versions. `mo config apply` must target a single managed file. Vercel native mode (`mo pack native ...`) may affect other detected hosts; verify against native output.

For versioned mise Agents, use `mo app show --id <ID@VERSION> --manager mise --json` and read `action_targets`. Upgrade uses the global tool ID and uninstall requires the full installed version. Resolve equal matches with the user before choosing a manager. Preserve preview `argv`, `cwd` and scope.

## Results & Recovery

Once a native command starts, its output and exit status are preserved verbatim. Uniform exit codes:

- `0`: Success, or browse session exited normally.
- Native exit code: Passed through verbatim once the native command starts (for example, `130` on `SIGINT`).
- `1` can indicate a skill preflight error, a required handoff or a skill still present after removal.
- `2`: Usage or argument error.
- `3`: Ambiguous target with no interactive terminal available.
- `4`: Refused by `mo` pre-write guard (missing target or full/directory `apply`, out-of-root path, changed target type, or non-unique key).
- `5`: Native readback remains incomplete after one read-only recheck, or `skill doctor --fix` found unverified items or cleanup failures. Do not infer that a write occurred or repeat it automatically.
- `6`: Native program failed to start, or its exit status is unknown.

When the effect is unknown, run a read-only query against the same target to confirm current facts before proposing any further write.
