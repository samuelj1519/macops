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
| Grok | `http:grok` (also `grok`, `aqua:x.ai/cli/grok`) | `grok` |
| agy (Antigravity CLI) | `github:google-antigravity/antigravity-cli` (also `aqua:google-antigravity/antigravity-cli`) | `agy` |
| Kimi | `http:kimi` (also `npm:@moonshot-ai/kimi-code`) | `kimi` |
| MiMo | `http:mimo` (also `github:XiaomiMiMo/MiMo-Code`) | `mimo` |
| dsh | `npm:@deepseek-ai/dsh` | `dsh` |
| omp (Oh My Pi) | `github:can1357/oh-my-pi` | `omp` |

Names, entrypoints, native IDs, alternate mise backends (`mise_alternates`), and skill-host declarations live in the [built-in agent catalog](../../crates/app/catalog/agents.json) shipped with `mo`. `mo` also discovers registry short names and alternate backends directly from each install directory's `.mise.backend.toml` (`short` / `full`) without running `mise`.

For a verified built-in mise installation, upgrade runs `mise upgrade --global <id>`. Pass `--bump` (or press `b` in the detail dock) to run `mise upgrade --global --bump <id>`, which upgrades past pinned versions or ranges and updates the version in global mise config. When multiple mise backends are installed for the same agent, interactive mode prompts you to choose and non-interactive mode exits `3` with replayable `--manager mise --id <id> --scope global` selectors. Uninstall runs `mise --no-config uninstall <id>@<exact-version>` and keeps the configured request. Launchers found only on `PATH` have no upgrade or uninstall action. See [Plugins](skills-and-plugins.md#plugins) for Codex plugins and marketplaces. `mo` maintains terminal agents only and never reads Cursor desktop directories.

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
- A PATH-only user-registered agent with only a launcher script: show entry path with unknown version, never executing the script.
- A missing name on `mo agent show` is a usage error. An unknown name cannot select another application.
- Adding, editing, or removing user entries before listing: malformed configs, collisions, out-of-bounds links, and unsupported actions trigger no launches or writes, while built-in entries remain queryable.

## Planned target selection for app and agent

This is the S3 design after `dbf8597`. At that baseline, `mo app show codex` can count a Homebrew installation and its own launcher twice. An absent registration called Codex can also make an upgrade ambiguous. The following rules apply to existing targets. First installation uses the [native package specification and scope](../development/native-tools.md).

### Evidence and ownership

`agent` searches the catalog, registrations, launchers and relevant mise installs. Only verified built-in mise installs support writes through `agent`. `app` also considers native packages. For example, Homebrew can manage an installation that `agent` sees only as a launcher. An explicit manager or scope limits discovery from the start. Never query npm to decide a mise-only `unuse`.

The adapter supplies the native key, version, installation path and evidence of launcher ownership. The shared resolver retains the match reason and distinguishes confirmed presence, confirmed absence and an incomplete query. For a registered mise tool, verify `install_path` from `mise --no-config ls --installed --json` against the resolved installs root, version directory and executable. Equivalent spellings of the data root must agree. Preserve the original paths for display.

### Selection rules

Apply the entrypoint, action and explicit filters first. Resolve identity before checking whether a write is allowed.

| Condition | Decision and recovery |
| --- | --- |
| Exact native ID | Match the whole ID before parsing a supported version suffix. Preserve `npm:@deepseek-ai/dsh`. An exact npm package wins over a built-in alias. An exact registered `mise_id` reserves its read-only meaning even when absent. Retain competing native packages in `app` for explicit selection. |
| Ordinary registration name or executable | A registration competes only with evidence of an installation or visible launcher. A known absent alias adds no candidate. For a visible registration without a mise ID, `agent show --id <executable>` disambiguates it from another display name. |
| Launcher and package | Attach the launcher only with evidence of ownership, such as a target in the verified Homebrew keg's `bin` or the npm package's declared `bin` target. Preserve distinct installs and independent launchers. Names alone prove no relationship. A launcher grants neither a version nor a write action. |
| Incomplete discovery | Show verified facts with the relevant diagnostic. If missing evidence can change uniqueness, refuse the write and suggest a narrower selector or a fresh query. Do not infer absence. Unrelated failures cannot block the action. A PATH-only user-registered agent alone needs no mise query. |
| Requested version | Filter by exact version before counting matches. A different version or launcher alone cannot satisfy the query. Never widen a version-specific upgrade request to a global upgrade. |
| Multiple equal candidates | Offer a terminal choice. Cancellation makes no write. Without a terminal, return 3 and print replayable selectors with manager, ID and scope or a read-only `agent show` command. Never drop a read-only match to obtain a writable one. |

For both entrypoints, require an explicit version choice before uninstalling a mise agent. With multiple versions, offer each full ID or return 3 without a terminal. Even a sole version needs explicit selection. Reject indistinguishable paths for the same version. Each `action_targets` entry must reproduce the corresponding preview, using the global ID for upgrades and the full versioned ID for removals.

Both entrypoints hand the selected mise key to one adapter. Recheck uniqueness, scope and type after the last query. On drift return 4 and refresh before choosing again. After one write, reread the selected installation and its versions. Preserve the native status and apply the [readback rules](interaction.md). Missing mise prevents delivery (6) but cannot hide a verified competing installation.

### Acceptance contrasts

- Add a launcher for the same Homebrew Codex or npm Kimi installation. `app show` must still find one package. Add a separate mise Codex alongside Homebrew and the short name must require selection.
- Register a missing executable under the display name Codex beside one installed mise Codex. The short-name upgrade preview must stay the same. Make the alias independently visible and require disambiguation. Set its registered `mise_id` to `codex` and verify that no write falls through to the built-in alias.
- Keep two versions, select one for removal and check that the other and the configured request survive. An invalid or unverifiable requested version must never select its neighbor.
