English | [简体中文](../zh-CN/development/native-first-rebuild-plan.md)

# mo Overall Implementation Plan

This page records the `v0.1.0` current baseline, settled decisions, phase completion status, anti-bloat budget, and known limitations, maintained under DevNorm 4.0.0. See the [Product Design](../design/native-first-rebuild.md) for product behavior, [Architecture](../design/architecture.md) and [Native Command Reference](native-tools.md) for native-first invocation and write boundaries, and [Review and Acceptance Standards](verification.md#review-and-acceptance-standards) for acceptance criteria.

## Current Baseline

The current version is **v0.1.0**, with Phase 0–4 end-to-end rebuilding, independent review closure, runtime internationalization (English default, configurable Simplified Chinese), and full local gate verification complete.

| Item | v0.1.0 Measured Baseline | vs. v0.8.0 (`32ea7ba`) |
| --- | --- | --- |
| Production code size (`crates/app/src`, excluding module test files) | 38 files, ~**12.5k lines** (including `i18n.rs`, `skill/doctor.rs`, and 7-domain modules; max file ≤ 600 lines) | ~45% reduction vs. legacy v0.8.0 (was 22,661 prod / 23,704 total lines) |
| Dependency graph (`Cargo.lock`) | `clap`, `crossterm`, `nix`, `serde`, `serde_json`, `signal-hook`, `toml`, `unicode-width`, `unicode-segmentation`; **59 crates** total, zero `ratatui`, zero dual `syn` | 46 fewer crates (-43.8%); all 9 hand-rolled parsers removed |
| Build and binary size | `[profile.release]` uses `opt-level = "z"`, `lto`, `strip`, `panic = "abort"`; release binary ~**1.20 MB** | 66.4% smaller (was 3.74 MB) |
| Read-only performance | Direct reads for Homebrew / npm / pnpm / mise / skill locks and first-4KB frontmatter + `std::thread::scope` concurrency; pure-Rust `worktree()` with no `git` subprocess | Homebrew / npm listing reduced to 0 subprocesses, millisecond response |
| Runtime i18n | `crates/app/src/i18n.rs` + embedded `crates/app/locales/{en,zh-CN}.toml`; English default, resolved in order `--lang` > `MO_LANG` > `~/.config/macops/config.toml` (configurable via `mo lang <en|zh>`) > English default | Lightweight bilingual runtime with zero extra external dependencies and bilingual doc mirrors |
| Tests and formal checks | Full `just ci` passing (unit/property/state-machine/offline contract tests, `tests/unit/i18n.rs` bidirectional key & placeholder guards, plus `tools/check_health.py`, public-source, doc-link, and tooling script tests); 17 real-RNG `ddmin`-shrinking property tests with zero surviving mutations; 3 non-tautological exhaustive models with 13 negative controls | Restored `A26`, closed `CE-A1..F3`, added bidirectional `i18n` & doctor/chezmoi guards, and fixed 10 escaping mutations |
| Independent review | Independent review session exercised `./target/release/macops`, closed residual `CE-E1` env-passthrough issues, and ran PTY smoke checks | All 12 P1 counterexamples and 3 UI discrepancies resolved |

Items remaining for host acceptance and external release workflows:

- Trigger remote CI and GitHub Release publishing on demand.
- Run `just native` and same-starting-state cross-tool host comparisons (`chezmoi` / `mise` / `brew` / `claude` / `codex` / PTY).

Known limitations (still in effect):

- Native Vercel `update` may add links or copies for other hosts for the same skill; `mo` only previews the native command and explains its scope.
- Queries against the original Codex config root may fail with `Operation not permitted`; local marketplaces remain read-only in that state, while writes still target the original config root.
- Multi-prefix Homebrew cleanup behavior is determined by Homebrew itself; acceptance compares against the identical native command.
- Node version switching is not provided; `unuse` only removes the current project's version request.
- Real `chezmoi v2.73.3` loops on prompts when hitting EOF during non-TTY `forget`; real-host tests must enforce a timeout.

## Settled Decisions

The following 7 decisions are approved and enforced as current rules:

1. **Dependencies**: Use `serde`, `serde_json`, `toml`, `unicode-width`, and `unicode-segmentation`; remove `ratatui` completely and use a `crossterm` inline renderer handling `Event::Resize`; no tokio—use `std::thread::scope` for concurrency.
2. **Defense-shell slimming**: Remove `sandbox-exec` around read-only queries, `/usr/bin/openssl` hashing, full-field inode/ctime pre-launch comparisons, and all `MO_*` production test hooks; read-only queries read native metadata directly with zero cache, and pre-launch checks verify only key uniqueness, path containment, and unchanged target type.
3. **All write-safety red lines preserved**: Single-file `chezmoi apply`, unique object keys, no flag injection, pre-write preview with native TTY handoff, no default `--no-tty` / `--yes` / `--force`, no access to `~/.local/state/macops`, Claude never scans `~/.agents`, never read `~/.cursor`, separate `unuse` and `uninstall`, and unified exit codes.
4. **Narrowed scope**: `skill/invocation.rs` remains a read-only host config path and matrix view folded directly into `mo skill show` (editing goes through `mo config edit` + single-file `apply`); see [Skills and Plugins](../design/skills-and-plugins.md). `recommend` is removed from the CLI and handled by the [dedicated mo Skill](../../skills/mo/SKILL.md).
5. **Interface and interaction**: Flat seven-domain CLI (`app`, `agent`, `skill`, `pack`, `plugin`, `market`, `config`) plus `lang [en|zh]` with short verb aliases (`ls`/`add`/`update`/`rm`); single official `~/.claude` scope; `/` fuzzy matching; main menu loop (Esc returns from sub-entries, `q` exits at root); action dock with "preview is focus"; pack members hoist common root above aligned columns; verified successful writes auto-return to browse; `--json` and `--format tsv`; non-empty `NO_COLOR` respected.
6. **Runtime i18n and bilingual docs**: At runtime, `crates/app/src/i18n.rs` loads embedded `crates/app/locales/{en,zh-CN}.toml` with English as default and `zh-CN` configurable via `--lang`, `MO_LANG`, `~/.config/macops/config.toml`, and `mo lang <en|zh>`, guarded by `crates/app/tests/unit/i18n.rs` for key and placeholder parity. Documentation defaults to English under `docs/` with one-to-one Simplified Chinese mirrors under `docs/zh-CN/`.
7. **Anti-bloat governance**: Control size under the [Anti-Bloat Budget](#anti-bloat-budget); TLA+ models are frozen (see [Model Freeze and Drift Lessons](invariants-and-proofs.md#model-freeze-and-drift-lessons)); every defect and safety red line is protected by real property or contract tests (see [Defect and Property-Test Mapping](invariants-and-proofs.md#defect-and-property-test-mapping)).

## Implementation Order

| Phase | Scope | Status |
| --- | --- | --- |
| Phase 0 Docs & build convergence | Trim docs to < 120 KB per language, remove `ratatui`, adopt `serde`/`toml`, configure `[profile.release]` | Done |
| Phase 1 Bleeding-stop fixes & real property tests | Fix all 12 P1s, CE-F1..F7, and 3 UI mismatches; restore `A26`; upgrade `ddmin` shrinker and eliminate 10 escaping mutations and tautological proofs | Done |
| Phase 2 Dependency & parser slimming | Delete `json.rs`, `guide.rs`, `recommend.rs`, and hand-rolled parsers; migrate entire workspace to `serde_json` / `toml` | Done |
| Phase 3 Shared engine & direct-read speedup | Extract `util` / `object` / `dispatch` / `terminal`, remove defense shell and `MO_*` hooks, cut production code > 53%, switch reads to direct file access + concurrency | Done |
| Phase 4 UI redesign & independent review | Ship zero-`ratatui` TUI, shortcuts, action dock, matrices, pack column alignment, runtime i18n, and bilingual doc mirrors; pass independent review and full offline gates | Done |

See [Safety Red-Line Contracts](verification.md#safety-red-line-contracts) and [Real Entry Scenarios](verification.md#real-entry-scenarios) for contract and real-host acceptance criteria.

## Anti-Bloat Budget

| Item | Cap | Enforcement |
| --- | --- | --- |
| Production code `crates/app/src` | ≤ 13,000 lines (post-i18n + 7-domain baseline ~12.5k) | Checked automatically by `tools/check_health.py` (`dn health run`) |
| Single source file | ≤ 600 lines | Enforced by `tools/check_health.py`; split if exceeded |
| TLA+ models | Frozen | Do not add new models or expand existing ones |
| `docs/` Markdown (excluding frozen `docs/development/models/`) | < 120 KB per language | Budgeted separately for English and `docs/zh-CN/`; record current contracts only, not step-by-step history |
| Dependencies | Only those in Settled Decisions | New dependencies require explicit approval and must pass `cargo-deny` |

## Open Defects

All 12 P1 counterexamples (`CE-A1..E1`), 3 crash/injection defects (`CE-F1..F3`), and 3 UI discrepancies (`UI-1..UI-3`) recorded during the v0.8.0 audit have been fixed in v0.1.0 with automated regression guards; see [Defect and Property-Test Mapping](invariants-and-proofs.md#defect-and-property-test-mapping).
