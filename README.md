English | [简体中文](README.zh-CN.md)

# macops (`mo`)

[![CI](https://github.com/samuelj1519/macops/actions/workflows/ci.yml/badge.svg)](https://github.com/samuelj1519/macops/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![macOS: arm64](https://img.shields.io/badge/macOS-arm64-black.svg)](https://github.com/samuelj1519/macops)
[![Rust: 1.100+](https://img.shields.io/badge/rust-1.100%2B-orange.svg)](https://github.com/samuelj1519/macops)

`mo` is a native-first CLI and inline terminal interface for Apple Silicon macOS. It gives you one consistent surface to inspect and operate local CLI applications, terminal AI agents, skills, capability packs, agent plugins, marketplaces, and `chezmoi`-managed configuration files.

## Why `mo`

- **One table for what you have**: Query Homebrew, npm, pnpm, mise, `chezmoi`, `gh skill`, Vercel Skills CLI, `claude plugin`, and Codex plugins concurrently without maintaining a shadow database.
- **Native-first execution**: Read-only queries read native metadata files directly. Every write previews the exact copyable native command and scope, hands the real terminal to the native tool, and reads the same object key back afterwards.
- **No hidden magic**: `mo` never copies native payloads, rewrites native config files behind your back, wraps tools in fake confirmation dialogs, or injects `--no-tty` / `--yes` / `--force` by default.
- **Scrollback-friendly inline TUI**: Built directly on `crossterm`, `unicode-width`, and `unicode-segmentation` (no `ratatui`, no alternate screen) so command history and native output stay selectable in your terminal.

## Capabilities

| Entry | Managed Objects | Native Sources / Tools |
| --- | --- | --- |
| `mo app` | Language runtimes and CLI apps | Homebrew, npm, pnpm, mise |
| `mo agent` | Terminal agent installs and official Claude Code (`~/.claude`) | mise, `chezmoi` |
| `mo skill` | Individual skills (default user or project `.agents/skills`), invocation mode & symlink doctor | `gh skill`, Vercel Skills CLI, local `.agents` |
| `mo pack` | Skill capability packs (shared root or explicit single-host root) | `gh skill`, Vercel Skills CLI |
| `mo plugin` | Claude Code (`~/.claude`) and Codex (`~/.codex`) plugins | `claude plugin`, `codex plugin`, `~/.codex/config.toml` |
| `mo market` | Claude Code and Codex plugin marketplaces | `claude plugin`, `codex plugin` |
| `mo config` | `chezmoi`-managed file inspection, edit, single-file apply, re-add | `chezmoi` |
| `mo lang` | Display language inspection and persistence (`en` / `zh-CN`) | `~/.config/macops/config.toml` |

## Installation

Requires Apple Silicon macOS (`arm64`). Building from source requires Rust `1.100.0+`.

```sh
# Install the prebuilt release binary from GitHub Releases to ~/.local/bin/{mo,macops}
./install.sh --release

# Or build and install from the local source checkout
./install.sh
```

Make sure `~/.local/bin` is on your `PATH`:

```sh
export PATH="$HOME/.local/bin:$PATH"
```

Verify the installation:

```sh
mo --version
mo --help
```

## Quick Start

Run `mo` with no arguments to open the inline interactive menu (`/` fuzzy filter, `Esc` step back, `q` quit at root):

```sh
mo                                              # Open the inline interactive menu
mo app ls                                       # List Homebrew / npm / pnpm / mise apps side by side
mo agent ls                                     # List terminal agents and official Claude Code
mo skill ls                                     # List skills, sources, mode (auto/manual), and install roots
mo skill doctor                                 # Check for dangling symlinks in ~/.claude/skills
mo pack ls                                      # List installed capability packs
mo plugin ls                                    # List Claude Code and Codex plugins together
mo market ls                                    # List Claude Code and Codex plugin marketplaces together
mo config ls                                    # List chezmoi-managed files and current diffs
mo pack --help                                  # Print offline usage for `pack`
```

### Preview, Scripting, and Structured Output

- **Preview without executing**: Append `--preview` to any write command to print the semantic native command and scope without running the underlying tool.
- **Unambiguous non-interactive targeting**: Pass `--manager`, `--id`, and `--scope` (target path for `config`; `--host claude|codex` and `--layer user|project|local` for plugins). When non-interactive input is ambiguous, `mo` exits with code `3` and prints concrete candidates.
- **Short verbs**: Common subcommands accept short aliases (`ls`, `add`, `update`, `rm`) alongside `list`, `install`, `upgrade`, and `uninstall`.
- **Machine-readable output**: Lists, details, and previews support `--json` and `--format tsv` (data on stdout, diagnostics on stderr).

```sh
mo config diff ~/.claude/settings.json
mo config apply ~/.claude/settings.json --preview
mo pack install mattpocock/skills --host claude --preview
mo skill ls --mode auto --json
mo plugin ls --host codex --json
mo app ls --format tsv
```

## Language & Configuration

`mo` defaults to English (`en`) and includes built-in Simplified Chinese (`zh-CN`) localization. Resolution precedence is:

1. CLI flag: `--lang <en|zh>` (e.g., `mo --lang zh app list`)
2. Environment variable: `MO_LANG=zh` (accepts `en`, `zh`, `zh-CN`)
3. Config file: `~/.config/macops/config.toml` (or `$XDG_CONFIG_HOME/macops/config.toml` when `XDG_CONFIG_HOME` is an absolute path)
4. Built-in default: `en`

Manage the saved preference with `mo lang`:

```sh
mo lang                      # Show active language, resolution source, and config path
mo lang --json               # Inspect language state as JSON
mo lang zh --preview         # Preview writing `lang = "zh-CN"` to config.toml
mo lang zh                   # Switch default language to Simplified Chinese
mo lang en                   # Switch default language back to English
```

Setting `NO_COLOR` to any non-empty value disables ANSI colors while keeping the same layout and semantic symbols (`NO_COLOR=""` has no effect).

## Safety Guardrails & Exit Codes

- **Single-file `config apply`**: `mo config apply` must target a single file inside the actual `chezmoi` `destDir`. Empty targets, directories, or full-tree `apply` are refused before launch with exit code `4`.
- **Distinct mise verbs**: `unuse` (remove a config request) and `uninstall` (remove an installed version) remain separate actions; same-named tools across managers are shown side by side and never silently merged.
- **No flag injection**: User targets and identifiers are passed as positional values or after `--` so native tools never parse them as options.
- **Strict scope isolation**: Claude Code (official `~/.claude`) never scans `~/.agents/skills`; `mo` never reads `~/.cursor` and never reads or writes the legacy `~/.local/state/macops` directory.

For scripts use `--json` to inspect a preview without writing. Read `argv` and `cwd` directly. For a versioned mise Agent, `mo app show --id <ID@VERSION> --manager mise --json` includes separate upgrade and uninstall keys in `action_targets`. If verification fails, `mo` performs one read-only recheck. After exit `5` inspect the selected object before deciding on another write.

| Exit Code | Meaning |
| --- | --- |
| `0` | Success, or interactive browse session exited normally |
| Native code | Native command was launched; its exit status is passed through verbatim (e.g., `130` for `SIGINT`) |
| `1` | Domain error, including an incomplete skill request, a required interactive handoff or a skill confirmed still present after removal |
| `2` | Usage or argument error |
| `3` | Ambiguous target with no interactive terminal available |
| `4` | Refused by `mo` pre-write guard (missing target, full/directory `apply`, out-of-root path, changed target type, or non-unique key) |
| `5` | Readback remains unverified after a native write, or `skill doctor --fix` found unverified items or cleanup failures. This code alone does not prove a write occurred. |
| `6` | Native program failed to start, or its exit status is unknown |

## AI Agent Skill

This repository ships a dedicated [mo Agent Skill](skills/mo/SKILL.md) and [command reference](skills/mo/references/commands.md). Recommendation logic lives in the skill rather than in the CLI (there is no `mo recommend` subcommand): agents inspect live read-only evidence, propose concrete `mo` / native commands, preview with `--preview`, and verify readback after user authorization.

## Development & Verification

Tasks are unified through [`justfile`](justfile) (if `just` is not installed, run the underlying `cargo` and `python3` commands listed in `justfile`):

```sh
just check          # Fast inner loop: rustfmt check + strict Clippy (-D warnings)
just test           # Full fast suite: unit, property, state-machine invariants, offline contracts, doctests
just health         # Architecture boundaries, LOC budgets, lint inheritance, and locale hygiene
just ci             # Local CI gate: check + test + health + public-source hygiene & tool tests
just deny           # Dependency advisories, bans, licenses, and source audit (cargo-deny)
just native         # Local real-host and PTY acceptance tests (#[ignore = "native"])
just release        # Build the optimized release binary
```

## Documentation

- [Documentation Index](docs/README.md) ([简体中文文档目录](docs/zh-CN/README.md))
- Design: [Product Spec](docs/design/native-first-rebuild.md) · [Interaction](docs/design/interaction.md) · [Terminal UI](docs/design/terminal-ui.md) · [Architecture](docs/design/architecture.md) · [Skills & Plugins](docs/design/skills-and-plugins.md) · [Claude Code Instances](docs/design/claude-code-instances.md) · [Terminal Agent Discovery](docs/design/terminal-agent-discovery.md)
- Development: [Implementation Plan](docs/development/native-first-rebuild-plan.md) · [Verification](docs/development/verification.md) · [Invariants & Proofs](docs/development/invariants-and-proofs.md) · [Native Tools Reference](docs/development/native-tools.md)
- Governance: [Contributing](CONTRIBUTING.md) · [Security Policy](SECURITY.md) · [Changelog](CHANGELOG.md)

## License

Licensed under the [MIT License](LICENSE).
