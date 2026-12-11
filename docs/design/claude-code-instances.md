English | [简体中文](../zh-CN/design/claude-code-instances.md)

# Claude Code Instances

Local Claude Code uses a "one installation + multiple config scopes" layout. Daily sessions launch via `claude-glm`, `claude-kimi`, `claude-mi`, `claude-zen`, and `claudectl`. `mo agent` inspects these configuration profiles and hands off supported maintenance actions; keychain access and launch-time credential injection remain with the existing launch scripts.

## One Installation, Multiple Scopes

All instances share the single `aqua:anthropics/claude-code` binary managed by mise and isolate sessions, plugins, and `settings.json` via distinct `CLAUDE_CONFIG_DIR` directories (such as `~/.claude-kimi`). Credentials come from each profile's official `apiKeyHelper` pointing to `claude-key-helper`, which reads from the macOS Keychain.

These names are configuration scopes, not separate binary installations. Upgrading, pinning, and rolling back happen once and update the binary for every profile together. Edits to `settings.json` go through `chezmoi`; plugins go through `claude plugin` scoped to that config directory.

Object keys follow the shared structure: the installation is `mise`, `aqua:anthropics/claude-code`, global; each profile adds its config directory. Any future "one binary, multiple configs" tool uses this same scope model (with scope count `1` when only one config exists).

## Three Entries, Three Native Commands

The same underlying facts appear across `app`, `config`, and `agent`, still backed directly by mise, `chezmoi`, and `claude plugin` without an all-in-one wrapper adapter:

- `app`: Claude Code appears as a mise installation object with drill-down into its configuration scopes.
- `config`: Lists exact `chezmoi`-managed file members by target path; each managed `settings.json` occupies its own row.
- `agent`: Selects a profile by full name (such as `claude-kimi`), displays its config directory alongside, and dispatches plugin actions to `claude plugin` in that scope.

Profiles are discovered from `~/.claude-<name>`. Full profile names retain the `claude-` prefix and drop the leading dot: `mo agent show claude-kimi` and `mo pack list --profile claude-kimi` use the same name, while legacy short names like `kimi` are still accepted as input (use the absolute directory path if multiple match). Capability pack commands display the default `~/.claude` profile as `claude` and also accept the legacy alias `default`. Standalone terminal tools Kimi and MiMo use their own app names and identifiers.

Scopes are discovered by taking the union of two sources keyed by full config directory path:

- `chezmoi`'s active target list contains the directory itself or managed members beneath it. `<dir>/settings.json` is listed as a config file only when `settings.json` itself is managed.
- The directory contains an actual regular file named `settings.json`. Empty directories, similarly named regular files, or a directory named `settings.json` do not establish a profile on their own.

Each scope row reports whether the directory/members are managed, whether `settings.json` is managed, and whether `settings.json` exists on disk (e.g., "managed, not yet applied" or "present locally, unmanaged"). If one source fails to query, that column shows "unverified" with the reason while preserving verified rows from the other source. Newly created profiles appear automatically without registration.

`mo` determines the active `destDir` first with bare `chezmoi target-path`, then compares managed targets against `$HOME`. Same-named directories under a custom target root are never merged with `$HOME` by suffix alone. Local files outside `destDir` can still form a Claude scope, but cannot be passed to targeted `chezmoi` commands (see [Configuration](native-first-rebuild.md#configuration)).

## Skills and Plugins

Claude Code (including `claude-kimi`, `claude-mi`, and other profiles) does not scan `~/.agents/skills`. Each profile's `skills/` manages invocation through links or official `skillOverrides`. Plugins run through `claude plugin` with the profile's config directory and an explicit `user`, `project`, or `local` layer; marketplace paths are registered only inside that profile's own `plugins/marketplaces/`. See [Skills & Plugins](skills-and-plugins.md) for the full rules.

## Upgrading, Pinning, and Rollback

Use mise to inspect, upgrade, and pin the shared binary. Before pinning, `mo` checks that the active mise config file is managed by `chezmoi` and that a targeted diff exits `0` with no differences; when pinning succeeds and the same managed file now has a re-addable diff, `mo` suggests a standalone `re-add`.

Manual native equivalents (always verify against `mo`'s preview):

```bash
mise latest aqua:anthropics/claude-code
mise use --global --pin aqua:anthropics/claude-code@<version>
mise upgrade --global aqua:anthropics/claude-code
chezmoi edit ~/.<profile>/settings.json
chezmoi apply ~/.<profile>/settings.json
```

## Capabilities Outside macops

The following responsibilities stay in `claudectl`: Keychain reads/writes, launch-time credential injection, generating temporary settings passed to `--settings` with `--setting-sources project,local`, and paid `canary` runs. Until official `apiKeyHelper` alone is verified to replace launch-time injection completely, that launcher logic stays out of `macops`.

`~/.local/state/claudectl` is kept for historical reference only; simplified scripts neither write to it nor delete existing records.

[Product Spec](native-first-rebuild.md) · [Interaction & CLI](interaction.md) · [Skills & Plugins](skills-and-plugins.md) · [Native Tools Reference](../development/native-tools.md)
