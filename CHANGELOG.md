# Changelog

All notable changes to `macops` (`mo`) are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.1] - 2026-12-23

### Added

- **`mise --bump` upgrades & alternate agent backends**: Added `--bump` support to `mo agent upgrade` and `mo app upgrade` for mise-managed terminal agents to upgrade past configured version ranges and update global mise config, along with alternate mise agent backend discovery and target-scoped native scan notices.
- **Five-state upgrade verdict block**: Upgrade operations now open with a clear verdict line (`✓ Upgraded`, `= Not upgraded (unchanged)`, `✗ Upgrade failed`, `✗ Upgrade verification failed`, or `? Upgrade result unverified`), with unchanged reason notes and applicable `--bump` (mise) / `--latest` (pnpm) hints while preserving existing exit status and readback contract lines.
- **Richer upgrade readback diffs**: Added before/after version diffs for mise agents (single replacement, additive install, unchanged), per-member update summaries for `gh-skill` and hosted pack refreshes, and shared-root readback for targeted Vercel `skill` / `pack` upgrades.
- **Consistent detail version & config fields**: Added read-only `Global config` inspection for mise agents (supporting `config.toml`, `conf.d/*.toml`, `config.local.toml`, strings, integers, inline tables, and arrays), promoted `Version` (plus pnpm `Requested` range) in `app` detail views, and added `Version` in `skill` detail views.

### Changed

- **Option A interactive reload & banner**: In browse mode, verified changes automatically return to the refreshed detail view with a `Last action` banner at the top; unchanged, failed, anomalous, unverified, or readback-less results pause on `↵ Back` before refreshing.
- **Clearer mise upgrade action labels**: Renamed display labels to `Upgrade (within config)` / `Upgrade to latest & edit config (--bump)` (`按配置升级` / `升至最新并改配置（--bump）`) while keeping stable JSON preview `action` IDs (`Upgrade` / `Upgrade (--bump)`).

### Fixed

- Fixed `native_app` upgrade readback when the previous installation vanishes on exit `0` to return `ConfirmedFailure` (`exit 5`) instead of `exit 0`.
- Fixed mise global config inspection falsely returning `unverified` for static `[tools]` entries when unrelated sections (`[hooks]`, `[env]`, `[tasks]`) contain templates or includes; template checks now apply only to the matched tool's version value.

## [0.2.0] - 2026-12-13

### Changed

- **Seven-domain flat CLI & short aliases**: Simplified the command tree to `app`, `agent`, `skill`, `pack`, `plugin`, `market`, `config`, and `lang [en|zh] [--preview]`, with `ls` / `add` / `update` / `rm` aliases, hidden `--caller-dir`, and `--manager skills` default on `mo pack catalog`.
- **Structured readback & explicit operation identities**: Introduced explicit `ProjectContext`, `ReadbackOutcome` (distinguishing verified results, confirmed deviations with no retry, and unverified states with a single read-only retry), and explicit English `action_id` values on all operations (removing `i18n::canonical_label` reverse lookup).
- **Consistent machine output & TSV detail/preview format**: Unified `--format tsv` details and explicit `--preview` outputs to two-column `Field\tValue` compact JSON cells (keeping table headers/orders, headerless 3-column `mo lang --format tsv`, and normal TSV write execution without `--preview`). Aligned bare `mo skill` error handling with `mo skill ls` in JSON/TSV mode and exited `2` when `mo pack native` omits its required subcommand.
- Plugin and marketplace commands use Codex. Queries default to the active Codex home, direct writes require `--host codex`, and both omitted-host and `--host codex` TSV column orders are locked across EN/ZH.
- Agent and app commands share target resolution with package-owned launcher attribution (Homebrew Formula/Cask, npm, pnpm), absent user-registration filtering, and multi-version uninstall disambiguation (`exit 3`).
- Health checks enforce module boundaries, workspace lints, and locale consistency; test guards load exemptions only from trusted base revisions and count `check_prop(` assertions.

### Added

- **`mo skill doctor [--fix] [--preview]`**: Scans user and project `.agents/skills` roots for dangling symlinks, queries `chezmoi managed --include=symlinks,files` to skip managed symlinks, preserves stderr diagnostics across Text/JSON/TSV, and fails closed when `chezmoi` verification errors.
- **Skill invocation mode & `--all-agents`**: Added `Mode` (`auto` / `manual`) column and `--mode auto|manual` filter to `mo skill ls`; added `--all-agents` (`--agent '*'`) to `mo skill uninstall` / `mo pack uninstall`.
- **Direct Codex `[plugins.*]` reads**: Reads `$CODEX_HOME/config.toml` `[plugins.*]` and plugin cache versions directly alongside local Codex marketplaces.
- **Decision tests & PTY controlling-terminal isolation**: Added bilingual [decision-tests.md](docs/development/decision-tests.md) covering finite state matrices, readback counterexamples, and `TIOCSCTTY`-isolated narrow/80-column PTY tests.

### Fixed

- Fixed per-root skill/pack install readback (never merging user/project roots or claiming unverified native scope selection), `[include]` unverified Git project handling (`exit 4`), actual-path `gh` skill upgrade checks, symlink-escape `exit 4` refusal, and fail-closed `exit 1` when uninstall readback confirms a skill remains.
- Fixed Homebrew vs npm/pnpm initial install admission (`share` directory false positives), npm exact-version mismatch single-read `exit 5`, `mise` parent-only path normalization (blocking leaf-symlink cross-layer writes while accepting equivalent config/entry spellings and env/cli active sources), `mise unuse` sibling multiplicity readback, and `chezmoi` `HOME` / custom `destDir` alias handling.
- Fixed Codex marketplace omitted-optional vs malformed field validation, unknown-source non-equality, caller-dir-independent absolute paths with preserved trailing spaces, relative plugin source resolution against verified market roots, and single-read market refresh/remove readbacks.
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
