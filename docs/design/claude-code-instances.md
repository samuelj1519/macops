English | [简体中文](../zh-CN/design/claude-code-instances.md)

# Claude Code Scope

Local Claude Code uses the single official configuration directory `~/.claude` backed by the mise-managed `aqua:anthropics/claude-code` installation. Custom multi-profile Claude directories (`~/.claude-*` and `claudectl`) are no longer supported in `mo`.

## One Installation, Official Scope

Claude Code is installed via mise (`aqua:anthropics/claude-code`) and stores its settings, skills, and plugins under the official `~/.claude` directory:

- `app`: Claude Code appears as a mise installation object.
- `agent`: Claude Code appears as a single terminal agent row (`claude`) with direct drill-down to its plugins, marketplaces, and `~/.claude/settings.json`.
- `config`: Lists exact `chezmoi`-managed file members by target path; `~/.claude/settings.json` occupies its own row when managed.
- `plugin` / `market`: Operates on `~/.claude` via `--host claude` (and includes Codex by default in non-interactive output on `mo plugin ls` / `mo market ls`). Requests targeting custom `.claude-*` directories are refused before launching any native command.

## Skills and Plugins

Official Claude Code (`~/.claude`) does not scan `~/.agents/skills`. Skills installed directly for Claude live under `~/.claude/skills/` and may use official `skillOverrides` in `~/.claude/settings.json`; dangling symlinks in `~/.claude/skills/` can be diagnosed and cleaned with `mo skill doctor [--fix]`.

Read-only plugin and marketplace queries read `~/.claude/settings.json`, `~/.claude/plugins/installed_plugins.json`, and `~/.claude/plugins/known_marketplaces.json` directly without invoking `mise` or `claude`. Plugin mutations run through `claude plugin` with an explicit `user`, `project`, or `local` `--layer`. See [Skills & Plugins](skills-and-plugins.md) for full rules.

## Upgrading, Pinning, and Rollback

Use mise to inspect, upgrade, and pin the binary. Before pinning, `mo` checks that the active mise config file is managed by `chezmoi` and that a targeted diff exits `0` with no differences; when pinning succeeds and the same managed file now has a re-addable diff, `mo` suggests a standalone `re-add`.

Manual native equivalents (always verify against `mo`'s preview):

```bash
mise latest aqua:anthropics/claude-code
mise use --global --pin aqua:anthropics/claude-code@<version>
mise upgrade --global aqua:anthropics/claude-code
chezmoi edit ~/.claude/settings.json
chezmoi apply ~/.claude/settings.json
```

[Product Spec](native-first-rebuild.md) · [Interaction & CLI](interaction.md) · [Skills & Plugins](skills-and-plugins.md) · [Native Tools Reference](../development/native-tools.md)
