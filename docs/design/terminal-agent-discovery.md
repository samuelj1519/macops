English | [简体中文](../zh-CN/design/terminal-agent-discovery.md)

# Local Terminal Agent Discovery

The `mo agent` top-level list shows terminal agents by application, and detail views display installed versions, entry paths, and host capabilities. Claude Code's detail view drills into its config directory list, where each directory holds one Claude Code profile's settings and plugins (for example `~/.claude-kimi`). Standalone Kimi and MiMo occupy their own application rows.

## Detection Criteria

| Observable Fact | List Display |
| --- | --- |
| Version directory and executable exist under mise's install directory | "Installed", version, manager, and real path; multiple versions listed individually in detail |
| Executable on `PATH` resolves to an install record | Marked "active entry"; detail keeps both `PATH` entry and real path |
| `PATH` has only a shim or wrapper script and final binary cannot be verified | "Entry visible" and path, version shown as `—`; never guesses active version from a shim |
| Only a mise declaration exists, or path is broken | "Configured" or "broken entry"; not counted toward installed total |

Installation facts are read directly from mise's install directory; when needed, `mise --no-config ls --installed --json` confirms exact versions and paths. Symlinks resolving to the same physical binary are deduplicated for display. Browsing checks files and metadata only — it never executes candidate `--version` commands or parses wrapper script control flow.

## Built-In Tools

| Name | Install ID | Entrypoint |
| --- | --- | --- |
| Claude Code | `aqua:anthropics/claude-code` | `claude`, linked to config profiles in detail |
| Codex | `aqua:openai/codex` | `codex`, with local plugins and marketplaces in detail |
| Grok | `http:grok` | `grok` (install directory `http-grok`) |
| agy (Antigravity CLI) | `github:google-antigravity/antigravity-cli` | `agy` |
| Kimi, MiMo, dsh | `http:kimi`, `http:mimo`, `npm:@deepseek-ai/dsh` | `kimi`, `mimo`, `dsh` |
| ZCode | Local `~/.local/bin/zcode` launcher script | `zcode` |

Names, entrypoints, native IDs, and skill-host declarations live in the [built-in agent catalog](../../crates/app/catalog/agents.json) shipped with `mo`.

Verified mise installs expose "upgrade (global config)" and "uninstall an installed version": upgrade runs `mise upgrade --global <id>`, and uninstall runs `mise --no-config uninstall <id>@<exact-version>` while keeping the configured request intact. Entries found only on `PATH` are read-only. See [Plugins](skills-and-plugins.md#plugins) for plugin and marketplace entries. `mo` maintains terminal agents only and never reads Cursor desktop directories.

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
- The file may be a regular file or a symlink to a regular file, up to 1 MiB. Invalid files never affect built-in tools; remaining valid entries display normally and diagnostics go to stderr.

User entries are read-only: browsing and filtering never execute these binaries. Upgrade, uninstall, and host actions come strictly from built-in entries and native adapters.

## Acceptance Scenarios

- Kimi and MiMo with real installs, multiple versions, and mise shims: show actual versions without guessing that the shim points to latest.
- ZCode with only a launcher script: show entry path with unknown version, never executing the script.
- Standalone Kimi alongside `claude-kimi`: two distinct rows; `mo agent show claude-kimi` and legacy input `mo agent show kimi` resolve to the same Claude profile.
- Adding, editing, or removing user entries before listing: malformed configs, collisions, out-of-bounds links, and unsupported actions trigger no launches or writes, while built-in entries remain queryable.
