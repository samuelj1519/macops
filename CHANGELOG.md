# Changelog

All notable changes to `macops` (`mo`) are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.0]

### Added

- **Native-first architecture**: Unified `ObjectKey { manager, id, scope }` model and shared `Engine` pipeline (`resolve` -> `preview` -> `guard` -> `handoff` -> `readback`) across Homebrew, npm, pnpm, mise, `chezmoi`, `gh skill`, Vercel Skills CLI, `claude plugin`, and Codex plugins, with direct native metadata reads and `std::thread::scope` concurrency.
- **Zero-`ratatui` inline terminal UI**: Scrollback-preserving inline renderer built on `crossterm`, `unicode-width`, and `unicode-segmentation` with live resize reflow, breadcrumb navigation, `/` fuzzy filtering, detail action dock, comparison symbol matrices (skills x agents, plugins x Claude profiles), escape-sequence sanitization, and `NO_COLOR` support.
- **Top-level shortcuts & structured outputs**: Direct entries for `app`, `agent`, `skill`, `pack`, `plugin`, `market`, `config`, `lang`, and `tldr` (with permanent aliases `cap skill`, `cap pack`, `agent plugin`, `agent marketplace`), plus `--preview`, `--json`, and `--format tsv`.
- **Runtime localization (i18n)**: Default English (`en`) UI and CLI output with built-in Simplified Chinese (`zh-CN`) support via `mo lang [show|set <en|zh>]`, `--lang`, `MO_LANG`, and `~/.config/macops/config.toml` (respecting `XDG_CONFIG_HOME`).
- **Safety guardrails & uniform exit codes**: Single-file `config apply` enforcement within `chezmoi` `destDir`, separate mise `unuse` / `uninstall` semantics, positional / post-`--` flag-injection prevention, pre-write guard checks, Claude vs. `.agents/skills` scope isolation, and consistent exit codes (`0`, native passthrough, `2`, `3`, `4`, `5`, `6`).
- **Verification & repository tooling**: Property-based and state-machine invariant tests protecting all 12 safety redline contracts, offline contract tests, real-host/PTY acceptance suite (`just native`), `justfile` unified task runner, `cargo-deny` auditing (`just deny`), public-source hygiene check, and a dedicated AI agent skill (`skills/mo/SKILL.md`).
