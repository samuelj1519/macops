# mo Command Reference

Verify the local binary with `mo --version`. `mo --help` lists direct actions grouped by entry; `mo tldr [command path]` and `mo <command> --help` print offline usage generated from the command tree. Always treat the local `--help` output as authoritative for flags.

Top-level shortcuts `skill`, `pack`, `plugin`, and `market` are permanent aliases for `cap skill`, `cap pack`, `agent plugin`, and `agent marketplace`. List queries support `--json` and `--format tsv`.

## Display Language

Default display language is English (`en`). Override per invocation with `--lang <en|zh>` or `MO_LANG=<en|zh>`, or persist a default in `~/.config/macops/config.toml` (`$XDG_CONFIG_HOME/macops/config.toml` when set to an absolute path):

- `mo lang` / `mo lang show` — show active language, resolution source, and config path (supports `--json` and `--format tsv`).
- `mo lang set <en|zh>` — save default language (supports `--preview`).

## Read-Only Query Entries

| Task | Read-Only Command |
| --- | --- |
| List local apps | `mo app list`, optionally filtered with `--manager mise`, `homebrew`, `npm`, or `pnpm` |
| Inspect project Node requests and installed versions | Run `mo app list --manager mise` in the project directory, or pass top-level `--project-dir <DIR>` |
| List terminal agents and Claude Code profiles | `mo agent list`; `mo agent show claude-kimi` for a profile, `mo agent show codex` for Codex install |
| List host plugins | `mo plugin list --manager claude-plugin --scope ~/.claude-kimi`, or `--manager codex-plugin` |
| List plugin marketplaces | `mo market list --manager codex-plugin` (or `--manager claude-plugin --scope ~/.claude-kimi`) |
| List skills | `mo skill list`; same-named entries are distinguished by source and scope |
| List installed capability packs and source catalogs | `mo pack list`; `mo pack catalog mattpocock/skills --manager gh-skill` |
| List managed config files and current diffs | `mo config list`; `mo config show <TARGET_PATH>`, `mo config diff <TARGET_PATH>` |
| Inspect display language configuration | `mo lang show` (or `mo lang show --json`) |

## Common Recommendations

| User Intent | Read Evidence First | Recommended Command |
| --- | --- | --- |
| Remove Node 22 request from current project | Request source file in `mo app list --manager mise` | `mo app unuse --manager mise --id node@22 --scope project --project-dir <DIR>` |
| Uninstall a specific installed Node version | Exact installed version from `mo app list --manager mise` | `mo app uninstall --manager mise --id node@<EXACT_VERSION>` |
| Upgrade a terminal agent | `mo agent list` | `mo agent upgrade codex` |
| Edit a managed configuration file | `mo config diff <PATH>` | `mo config edit <PATH>`, then `mo config apply <PATH>` |
| Adjust a host's skill invocation config | Host config path from skill detail or `mo skill configure` | If chezmoi-managed: `mo config edit <PATH>` then single-file `mo config apply <PATH>`; otherwise use the host's own settings |

`unuse` removes only a configured request, while `uninstall` removes an installed version; they do not substitute for each other. `mo` does not switch Node versions. `mo config apply` must target a single managed file. Vercel native mode (`mo pack native ...`) may affect other detected hosts; verify against native output.

## Results & Recovery

Once a native command starts, its output and exit status are preserved verbatim. Uniform exit codes:

- `0`: Success, or browse session exited normally.
- Native exit code: Passed through verbatim once the native command starts (for example, `130` on `SIGINT`).
- `2`: Usage or argument error.
- `3`: Ambiguous target with no interactive terminal available.
- `4`: Refused by `mo` pre-write guard (missing target or full/directory `apply`, out-of-root path, changed target type, or non-unique key).
- `5`: Write completed, but post-write readback could not be verified.
- `6`: Native program failed to start, or its exit status is unknown.

When the effect is unknown, run a read-only query against the same target to confirm current facts before proposing any further write.
