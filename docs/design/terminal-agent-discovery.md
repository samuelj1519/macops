English | [简体中文](../zh-CN/design/terminal-agent-discovery.md)

# Local Terminal Agent Discovery

`mo agent ls` lists terminal agents. Use `mo agent show codex` to inspect Codex. Interactive detail shows the launcher found on `PATH` and the executable path for each verified installation, when available. Scripts can read `launcher` and `installs` from `mo agent show codex --json`. The Codex menu also opens its plugins and marketplaces.

## Detection Criteria

| Observable Fact | List Display |
| --- | --- |
| A verified mise installation has an executable | Installed versions and manager |
| The launcher on `PATH` resolves to a verified installation | Active entry and matching version |
| Only an executable on `PATH` is visible | Launcher path with unknown version (`—`) |
| Only a declaration, a broken path or a launcher under `shims` or `cmux-cli-shims` exists | Omitted from the list |

Read the mise install directory even when the CLI is unavailable. Count a verified external `mise link` once and ignore automatic version aliases. Browsing never executes a candidate. An exact registered `mise_id` stays read-only even when absent. It cannot silently select a built-in alias. Equal exact matches across managers require selection or `--manager`.

## Built-In Tools

| Name | Install ID | Entrypoint |
| --- | --- | --- |
| Codex | `aqua:openai/codex` | `codex`, with local plugins and marketplaces in detail |
| Grok | `http:grok` | `grok` (install directory `http-grok`) |
| agy (Antigravity CLI) | `github:google-antigravity/antigravity-cli` | `agy` |
| Kimi, MiMo, dsh | `http:kimi`, `http:mimo`, `npm:@deepseek-ai/dsh` | `kimi`, `mimo`, `dsh` |
| omp (Oh My Pi) | `github:can1357/oh-my-pi` | `omp` |
| ZCode | `zcode` | `zcode` on `PATH` |

Names, entrypoints, native IDs, and skill-host declarations live in the [built-in agent catalog](../../crates/app/catalog/agents.json) shipped with `mo`.

For a verified built-in mise installation, upgrade runs `mise upgrade --global <id>`. Uninstall runs `mise --no-config uninstall <id>@<exact-version>` and keeps the configured request. Launchers found only on `PATH` have no upgrade or uninstall action. See [Plugins](skills-and-plugins.md#plugins) for Codex plugins and marketplaces. `mo` maintains terminal agents only and never reads Cursor desktop directories.

## Adding Local Tools

Create `~/.config/mo/agents.json` (or `$XDG_CONFIG_HOME/mo/agents.json` when `XDG_CONFIG_HOME` is an absolute path). Changes take effect the next time `mo agent` runs.

```json
{
  "schema_version": 1,
  "agents": [
    { "name": "My Agent", "executable": "my-agent", "mise_id": "http:my-agent" }
  ]
}
```

- `name` is the display name in lists; `executable` is the filename on `PATH` (ASCII letters, digits, `.`, `_`, and `-`, not starting with `-`).
- `mise_id` is optional and uses mise's native tool ID; when set, `mo` verifies the executable inside that version directory before displaying an installed version.
- An entry appears only when at least one detection fact holds. `executable` and `mise_id` must not collide with built-in or previously accepted entries (case-insensitive).
- Use a regular `agents.json` file up to 1 MiB. `mo` rejects symlinks. Invalid entries produce diagnostics while built-in tools and other valid entries remain available.

User entries are read-only. Browsing and filtering never execute these binaries. For a registration without `mise_id`, use `mo agent show --id my-agent --json` with its executable name and omit `--manager`. The JSON `id` is `null`.

To check an installed version of a registered mise tool, run `mo app show --id http:my-agent@2.0.0 --manager mise --json`. Only that exact version can match. A launcher alone cannot verify a requested version.

## Acceptance Scenarios

- Kimi and MiMo with real installs, multiple versions, and mise shims: show actual versions without guessing that the shim points to latest.
- ZCode with only a launcher script: show entry path with unknown version, never executing the script.
- A missing name on `mo agent show` is a usage error. An unknown name cannot select another application.
- Adding, editing, or removing user entries before listing: malformed configs, collisions, out-of-bounds links, and unsupported actions trigger no launches or writes, while built-in entries remain queryable.
