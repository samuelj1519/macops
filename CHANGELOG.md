# Changelog

All notable changes to `macops` (`mo`) are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed

- **Seven-domain flat CLI & short aliases**: Simplified the command tree to `app`, `agent`, `skill`, `pack`, `plugin`, `market`, `config`, and `lang [en|zh] [--preview]`, with `ls` / `add` / `update` / `rm` aliases, hidden `--caller-dir`, and `--manager skills` default on `mo pack catalog`.
- Plugin and marketplace commands use Codex. Queries default to the active Codex home. Direct writes require `--host codex` so an older command cannot silently write to a different host.
- Agent and app commands share target resolution. Terminal details include launchers and verified installation paths. User registrations remain read-only.
- Health checks enforce module boundaries, workspace lints and locale consistency. Source length and documentation size no longer determine acceptance.

### Added

- **`mo skill doctor [--fix] [--preview]`**: Scans user and project `.agents/skills` roots for dangling symlinks, queries `chezmoi managed --include=symlinks,files` to skip managed symlinks, and fails closed when `chezmoi` verification errors.
- **Skill invocation mode & `--all-agents`**: Added `Mode` (`auto` / `manual`) column and `--mode auto|manual` filter to `mo skill ls`; added `--all-agents` (`--agent '*'`) to `mo skill uninstall` / `mo pack uninstall`.
- **Direct Codex `[plugins.*]` reads**: Reads `$CODEX_HOME/config.toml` `[plugins.*]` and plugin cache versions directly alongside local Codex marketplaces.

### Fixed

- Fail closed with a non-zero exit code when `mo skill uninstall` / `mo pack uninstall` readback shows a skill is still present.
- Keep configuration-only plugins read-only and avoid guessing a version from multiple cache directories.
- Keep pack selection cancellation, local-source previews and actual update arguments consistent. Reject re-adding or forgetting unmanaged configuration directories.
- Silenced `gh-skill` stderr noise in repositories without `.agents/skills`, aligned `agy` and `MiMo` frontmatter invocation detection, reported exact missing `--agent <HOST>` flags on `mo pack native remove`, and fixed `--lang zh --help` subcommand localization.

### Removed

- Retired `mo cap`, `mo agent plugin`, `mo agent marketplace`, `mo skill configure`, `mo pack configure`, `mo pack doctor`, `mo tldr`, `mo lang show|set`, `--profile`, `--plugin-scope`, and the legacy plugin manager flags.
- Removed Claude Code integration, including dedicated version pinning, skill locations, plugin layers and marketplace commands.

## [0.1.0]

### Added

- **Native-first architecture**: Unified `ObjectKey { manager, id, scope }` model and shared `Engine` pipeline (`resolve` -> `preview` -> `guard` -> `handoff` -> `readback`) across Homebrew, npm, pnpm, mise, `chezmoi`, `gh skill`, Vercel Skills CLI, `claude plugin`, and Codex plugins, with direct native metadata reads and `std::thread::scope` concurrency.
- **Zero-`ratatui` inline terminal UI**: Scrollback-preserving inline renderer built on `crossterm`, `unicode-width`, and `unicode-segmentation` with live resize reflow, breadcrumb navigation, `/` fuzzy filtering, detail action dock, comparison symbol matrices (skills x agents, plugins x Claude profiles), escape-sequence sanitization, and `NO_COLOR` support.
- **Top-level shortcuts & structured outputs**: Direct entries for `app`, `agent`, `skill`, `pack`, `plugin`, `market`, `config`, `lang`, and `tldr` (with permanent aliases `cap skill`, `cap pack`, `agent plugin`, `agent marketplace`), plus `--preview`, `--json`, and `--format tsv`.
- **Runtime localization (i18n)**: Default English (`en`) UI and CLI output with built-in Simplified Chinese (`zh-CN`) support via `mo lang [show|set <en|zh>]`, `--lang`, `MO_LANG`, and `~/.config/macops/config.toml` (respecting `XDG_CONFIG_HOME`).
- **Safety guardrails & uniform exit codes**: Single-file `config apply` enforcement within `chezmoi` `destDir`, separate mise `unuse` / `uninstall` semantics, positional / post-`--` flag-injection prevention, pre-write guard checks, Claude vs. `.agents/skills` scope isolation, and consistent exit codes (`0`, native passthrough, `2`, `3`, `4`, `5`, `6`).
- **Verification & repository tooling**: Property-based and state-machine invariant tests protecting all 12 safety redline contracts, offline contract tests, real-host/PTY acceptance suite (`just native`), `justfile` unified task runner, `cargo-deny` auditing (`just deny`), public-source hygiene check, and a dedicated AI agent skill (`skills/mo/SKILL.md`).
