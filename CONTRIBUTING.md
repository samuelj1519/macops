# Contributing to macops (`mo`)

Thank you for your interest in contributing to `macops`. This repository follows a native-first architecture with strict safety contracts.

## Development Setup

### Prerequisites

- Apple Silicon macOS (`arm64`)
- Rust `1.100.0+` (Edition 2024; see [`Cargo.toml`](Cargo.toml))
- Python 3 (for public-source hygiene and tooling tests)
- Optional: [`just`](https://github.com/casey/just) and [`cargo-deny`](https://github.com/EmbarkStudios/cargo-deny)

### Local Verification Commands

The [`justfile`](justfile) defines the unified verification entry points (when `just` is not installed, run the exact `cargo` / `python3` commands from `justfile`):

```sh
just fmt            # Format all workspace Rust code
just check          # Fast inner loop: rustfmt --check + strict Clippy (-D warnings)
just test           # All workspace unit, property, contract, and doc tests
just health         # Architecture boundaries, and locale hygiene
just ci             # Full local CI gate: check + test + health + public-source & tools tests
just deny           # Dependency advisories, bans, licenses, and sources audit
just native         # Real local host and PTY acceptance tests (#[ignore = "native"])
```

See [Verification & Acceptance](docs/development/verification.md) for the complete review rubric and the 12 safety redline contracts.

## Coding & Architecture Standards

- **Native-first boundaries**: Do not introduce a shadow install database, copy native payloads, directly edit native tool configs, or read/write `~/.local/state/macops` or `~/.cursor`.
- **Workspace lints**: Workspace crates inherit `[lints] workspace = true` from root [`Cargo.toml`](Cargo.toml). Do not weaken `[workspace.lints]` (`unsafe_code = "forbid"`, `unwrap_used = "deny"`, `expect_used = "deny"`, `panic = "deny"`) or add `#[allow(...)]` without `reason = "..."`.
- **Dependencies**: Declare shared external crates in root `[workspace.dependencies]` and run `just deny` after any dependency change. Do not add an async runtime or `ratatui`.
- **Code structure**. Name fields for domain facts, keep each business decision in one place and share it between interactive and direct commands. Split modules at changes of responsibility.
- **Bug fixes**: Every bug fix must add a regression test (property test or contract test) that fails without the fix.

## Updating or Adding a Locale

Runtime translations live under `crates/app/locales/`:

- `crates/app/locales/en.toml` (primary English source of truth)
- `crates/app/locales/zh-CN.toml` (Simplified Chinese)

### Updating Existing Translations

1. Edit the corresponding keys in `crates/app/locales/en.toml` and `crates/app/locales/zh-CN.toml`.
2. Keep placeholder names (such as `{lang}`, `{path}`, `{cmd}`) identical across all locales.
3. Run `just test` to confirm locale parsing, key parity, and CLI help/error rendering tests pass.

### Adding a New Locale

1. Add `crates/app/locales/<locale>.toml` with every key present in `crates/app/locales/en.toml`.
2. Register the locale in `crates/app/build.rs` and `crates/app/src/i18n.rs`.
   - Load the catalog in the build script and include it in the test fixtures.
   - Add a variant to `Lang`, update `Lang::parse`, `Lang::code`, and the lookup table.
   - Add tests verifying key parity against `en.toml`, `Lang::parse`, and config round-tripping.
3. Update `README.md`, `README.zh-CN.md`, and `skills/mo/references/commands.md` if CLI accepted language codes change.
4. Run `just ci` to verify everything passes.

## Commit Style

Use [Conventional Commits](https://www.conventionalcommits.org/) with a 50/72 line-length discipline:

- Subject line: `<type>(<optional-scope>): <imperative summary>` (`<= 50` characters, no trailing period)
  - Common types: `feat`, `fix`, `docs`, `refactor`, `test`, `chore`, `ci`
- Body (optional): wrap at 72 characters, explaining **why** the change is needed and any verification performed.

## Pull Request Checklist

Before opening a pull request, confirm:

- [ ] `just ci` passes with zero warnings or errors.
- [ ] `just deny` passes if `Cargo.toml` or `Cargo.lock` changed.
- [ ] `just native` was run for changes affecting native command invocation, PTY handoff, or host discovery.
- [ ] Any bug fix includes a reproducing property or contract regression test.
- [ ] No literal local account home paths, personal email addresses, tokens, or private data appear in tracked files (`python3 -B tools/check_public_source.py` passes).
- [ ] User-facing changes update both English (`README.md`, `docs/`) and Simplified Chinese (`README.zh-CN.md`, `docs/zh-CN/`) documentation where applicable.
- [ ] Temporary build directories and stale files in `/private/tmp` are cleaned up.
