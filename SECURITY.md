# Security Policy

## Supported Versions

| Version | Platform | Supported |
| --- | --- | --- |
| `0.1.x` | Apple Silicon macOS (`arm64`) | Yes |
| `< 0.1` | Any | No |

## Security Boundaries

`mo` is a local orchestration front end over native package, agent, skill, plugin, and configuration tools. It enforces the following security boundaries by design:

- **No shadow database or payload copying**: `mo` never maintains its own install ledger, never duplicates native payloads, and never directly rewrites native tool configuration files.
- **Single-file `chezmoi apply` enforcement**: `mo config apply` requires a concrete single-file target inside the active `chezmoi` `destDir`. Missing targets, directories, root paths, and full-tree applies are rejected before process launch (exit code `4`).
- **Pre-write guard**: Before handing off any write command, `mo` re-verifies that the object key is still unique, the target path remains within the resolved scope/`destDir`, and the target type has not changed (e.g., file replaced by directory).
- **No flag injection**: User-supplied targets and identifiers are passed in fixed positional slots or after `--`, preventing native tools from interpreting user input as CLI flags.
- **Safe config persistence**: `mo lang set` refuses to write through symlinks when updating `macops/config.toml` and writes via an atomic temporary file swap.
- **Strict directory isolation**: Claude Code profiles never scan `~/.agents/skills`; `mo` does not read `~/.cursor` and does not read or write the legacy `~/.local/state/macops` directory.
- **Terminal escape sanitization**: Untrusted metadata strings rendered in the inline terminal UI pass through a single sanitizer that neutralizes control characters, ANSI/OSC escape sequences, and bidirectional override characters.
- **No unsafe Rust**: The workspace sets `unsafe_code = "forbid"` in `Cargo.toml`.

## Reporting a Vulnerability

Please **do not** report security vulnerabilities through public GitHub issues.

Instead, report vulnerabilities privately through GitHub Security Advisories:

- <https://github.com/samuelj1519/macops/security/advisories>

When filing a report, please include:

- The `mo --version` output and macOS version.
- The exact command, flags, or input that reproduces the issue.
- The observed behavior versus the expected security boundary.
- Any proof-of-concept fixture or minimal reproduction steps (redacting personal paths, tokens, or secrets).

We will acknowledge receipt, assess the impact against the boundaries above, and coordinate a fix and disclosure timeline with you.
