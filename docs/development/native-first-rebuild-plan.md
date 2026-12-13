English | [简体中文](../zh-CN/development/native-first-rebuild-plan.md)

# mo Overall Implementation Plan

This page records the `v0.1.0` current baseline, settled decisions, phase completion status, and known limitations, maintained under DevNorm 4.0.0. See the [Product Design](../design/native-first-rebuild.md) for product behavior, [Architecture](../design/architecture.md) and [Native Command Reference](native-tools.md) for native-first invocation and write boundaries, and [Review and Acceptance Standards](verification.md#review-and-acceptance-standards) for acceptance criteria.

## Current Baseline

**Baseline `main@dbf8597`, package `v0.1.0`. Runtime acceptance remains open.** The product owner endorsed the native-first direction and incremental work by user task, authorizing bilingual design, planning and independent prior review only. Stop before coding. Match HEAD and the staged tree to the independent signature (`dn handoff`). Keep signatures separate from the candidate. Design approval applies only to that version and grants no permission to code, commit or operate on live data.

The three revisions below are `db61378` → `bb8aae7` → `dbf8597`. Numbers identify samples from this review. Previews and test doubles establish only mo's behavior. Earlier acceptance missed these combinations.

| Sample | Evidence and limits | Stage |
| --- | --- | --- |
| Terminal and test protection | The same test binary passed 2/6 cases with an 80-column controlling terminal and 6/6 detached or at 300 columns. Four positive checks also matched unchanged output. Counts cannot prove test logic. | S0 |
| 6, 7 | All three passed `--global` in an interactive case with unresolved project context. All exited 0 when only beta landed in the project and alpha already existed at user level. Native choices and partial-install frequency remain unknown. | S1 |
| 5, 8, 9 | All blocked the out-of-scope link with 1. Check gh name-derived paths and removal after losing the original root against controls. No native mistargeting established. | S2 |
| 1, 3, 4 | Owned launcher caused false ambiguity in details (0→0→3), absent registration in upgrade (0→3→3). All showed a ZCode launcher without mise. Another query lost the mise reason. | S3 |
| 14 | With an ordinary directory named `share`, npm/pnpm installation preview exited 0 and execution 4 on all three. | S4a |
| 2, 13 and config | Different spellings of one global file yielded `unuse` preview 0→4→4. Missing mise installations varied with returned `install_path` spelling. A HOME alias differing from the resolved target can cause false rejection too. | S4b, S4c |
| 10, 11, 12, 15, 16 | Counts cannot establish market field completeness. Unknown sources collided in previews. An absolute path depended on caller directory. Directory drift and command consistency remain conditional concerns without evidence of wrong execution. | S5 and each final check |
| Output | The second refactor changed `action` in Chinese plugin install previews. Bare `skill` JSON errors, doctor diagnostics, TSV details and missing subcommands differ across paths. | S6 |

### Historical Measurements

The table covers Phase 0–4 only. Measure each release candidate separately.

| Item | v0.1.0 Measured Baseline | vs. v0.8.0 (`32ea7ba`) |
| --- | --- | --- |
| Dependency graph (`Cargo.lock`) | `clap`, `crossterm`, `nix`, `serde`, `serde_json`, `signal-hook`, `toml`, `unicode-width`, `unicode-segmentation`; **59 crates** total, zero `ratatui`, zero dual `syn` | 46 fewer crates (-43.8%); all 9 hand-rolled parsers removed |
| Build and binary size | `[profile.release]` uses `opt-level = "z"`, `lto`, `strip`, `panic = "abort"`; release binary ~**1.20 MB** | 66.4% smaller (was 3.74 MB) |
| Read-only performance | Direct reads for Homebrew / npm / pnpm / mise / skill locks and first-4KB frontmatter + `std::thread::scope` concurrency; pure-Rust `worktree()` with no `git` subprocess | Homebrew / npm listing reduced to 0 subprocesses, millisecond response |
| Runtime i18n | `crates/app/src/i18n.rs` + embedded `crates/app/locales/{en,zh-CN}.toml`; English default, resolved in order `--lang` > `MO_LANG` > `~/.config/macops/config.toml` (configurable via `mo lang <en|zh>`) > English default | Lightweight bilingual runtime with zero extra external dependencies and bilingual doc mirrors |
| Tests and formal checks | Local checks at the phase baseline included property tests, 3 exhaustive models and 13 negative controls. Mutation results apply only to the tested changes. | Added regression checks for CE-A1..F3, localization, doctor and 10 missed mutations |
| Independent review | Independent review session exercised `./target/release/macops`, closed residual `CE-E1` env-passthrough issues, and ran PTY smoke checks | All 12 P1 counterexamples and 3 UI discrepancies resolved |

Items remaining for host acceptance and external release workflows:

- Trigger remote CI and GitHub Release publishing on demand.
- Run `just native` and same-starting-state cross-tool host comparisons (`chezmoi` / `mise` / `brew` / `codex` / PTY).

Known limitations (still in effect):

- Native Vercel `update` may add links or copies for other hosts for the same skill; `mo` only previews the native command and explains its scope.
- Queries against the original Codex config root may fail with `Operation not permitted`; local marketplaces remain read-only in that state, while writes still target the original config root.
- Multi-prefix Homebrew cleanup behavior is determined by Homebrew itself; acceptance compares against the identical native command.
- Node version switching is unavailable. `unuse` removes one selected project or global request and keeps the installation.
- Real `chezmoi v2.73.3` loops on prompts when hitting EOF during non-TTY `forget`; real-host tests must enforce a timeout.

## Settled Decisions

The following 7 decisions are approved and enforced as current rules:

1. **Dependencies**: Use `serde`, `serde_json`, `toml`, `unicode-width`, and `unicode-segmentation`; remove `ratatui` completely and use a `crossterm` inline renderer handling `Event::Resize`; no tokio—use `std::thread::scope` for concurrency.
2. **Defense-shell slimming**: Remove `sandbox-exec` around read-only queries, `/usr/bin/openssl` hashing, full-field inode/ctime pre-launch comparisons, and all `MO_*` production test hooks; read-only queries read native metadata directly with zero cache, and pre-launch checks verify only key uniqueness, path containment, and unchanged target type.
3. **All write-safety red lines preserved**: Single-file `chezmoi apply`, unique object keys, no flag injection, pre-write preview with native TTY handoff, no default `--no-tty` / `--yes` / `--force`, no access to `~/.local/state/macops`, never read `~/.cursor`, separate `unuse` and `uninstall`, and unified exit codes.
4. **Narrowed scope**: `skill/invocation.rs` remains a read-only host config path and matrix view folded directly into `mo skill show` (editing goes through `mo config edit` + single-file `apply`); see [Skills and Plugins](../design/skills-and-plugins.md). `recommend` is removed from the CLI and handled by the [dedicated mo Skill](../../skills/mo/SKILL.md).
5. **Interface and interaction**: Flat seven-domain CLI (`app`, `agent`, `skill`, `pack`, `plugin`, `market`, `config`) plus `lang [en|zh]` with short verb aliases (`ls`/`add`/`update`/`rm`); `/` fuzzy matching; main menu loop (Esc returns from sub-entries, `q` exits at root); action dock with "preview is focus"; pack members hoist common root above aligned columns; verified successful writes auto-return to browse; `--json` and `--format tsv`; non-empty `NO_COLOR` respected.
6. **Runtime i18n and bilingual docs**: `crates/app/build.rs` compiles `crates/app/locales/{en,zh-CN}.toml` into a sorted table for `crates/app/src/i18n.rs` with English as default and `zh-CN` configurable via `--lang`, `MO_LANG`, `~/.config/macops/config.toml`, and `mo lang <en|zh>`, guarded by `crates/app/tests/unit/i18n.rs` for key and placeholder parity. Documentation defaults to English under `docs/` with one-to-one Simplified Chinese mirrors under `docs/zh-CN/`.
7. **Regression checks**. TLA+ models are frozen (see [Model Freeze and Drift Lessons](invariants-and-proofs.md#model-freeze-and-drift-lessons)); every defect and safety red line is protected by real property or contract tests (see [Defect and Property-Test Mapping](invariants-and-proofs.md#defect-and-property-test-mapping)).

## Implementation Order

Start with independent prior review of user tasks and principles, alternatives and assumptions, decisions and recovery, independent expectations and stage checks. Hold dependent work for missing required evidence. Once authorized, migrate one independently verifiable user action at a time. A stage may span multiple commits. Each row must meet the [matching stage cases](decision-tests.md) and applicable [red-line contracts](verification.md#safety-red-line-contracts).

| Order | Responsibility and delivery scope | Exit condition |
| --- | --- | --- |
| S0 Test baseline | Test maintainers capture failing controls then handle PTY fixtures, outcome assertions and test migration checks separately. | Parent TTY no longer determines fixture outcomes. Verify narrow widths separately. Catch opposite messages, deleted tests and unapproved exemptions. |
| S1 Fixed and interactive installation | `skill/shared` and `skill/pack` take one skill installation through delivery, then packs. Introduce explicit project context and separate action ID, native status, readback and change at first use. | Independent expectations cover three project states, both choices and wildcard requests. No cross-root verification. |
| S2 Maintenance and diagnosis | `skill/change` and native adapters migrate upgrade and removal separately, then doctor and private packs. | Preserve actual paths, affected members and original-root evidence. Recheck each link before cleanup. |
| S3 Selection | `agent/resolve` and `app` and `agent` entrypoints adopt query, upgrade and removal decisions separately. | Distinguish ownership, eligibility and authority. Exact IDs round-trip without false ambiguity or silent redirect. |
| S4a Package managers | `native_app` reuses eligibility rules per Brew, npm and pnpm layout. | Preview and delivery agree on identical facts. First installs and group actions retain their scopes. |
| S4b Versions and declarations | `mise` handles installation discovery, declaration layers, request removal and uninstall separately. | Equivalent paths agree. Validate versions, declarations and neighbors independently. |
| S4c Configuration | `config` and `chezmoi` align root aliases using existing sessions and `blocked_write`. | Preserve the single-file boundary and interactions. |
| S5 Markets and plugins | `plugin/market` handles sources and inventory first. `plugin/codex` consumes the same config-root decision. | Verify local sources and targets. Relevant gaps stop delivery. Partial queries retain diagnostics. |
| S6 Interface review | Migrate machine output with each domain action. CLI, terminal and i18n maintainers check preferences, errors and both schemas together. | Both languages, scripts and interaction follow the same decision. Remove the last translated-label lookup and legacy paths. |
| S7 Combined acceptance | Non-author reviews the pinned combination. Product verifier follows the guide for authorized native scenarios. | Record `just ci`, implementation review, native controls and user tasks separately. Identify held claims. |

### Implementation and Recovery

- S0 comes first. S4a, equivalent paths in S4b and absolute sources in S5 can move earlier independently with their own acceptance cases. Demonstrate shared mechanisms in S1 and confirm reuse with a second actual caller. Start S6 output checks with the first action. Run S7 on the final combination.
- Follow the [architecture decision](../design/architecture.md). No new dependencies, state database, directory locks, transaction framework or user data migration. Retain frozen models and existing tests. Acceptance has no line budget. Add types only where existing records cannot express a decision.
- Identify old assertions and replacements before a specification migration. In `agents.rs`, `prop_app_candidates_round_trip_without_inventing_mise_ownership_or_versions` currently expects ambiguity even with the second registration absent. Supply a visible second launcher for the original ambiguity assertions. Keep the absent fixture separately to verify unique selection and exact IDs. `cap_skills.rs` already protects explicit user scope, removal with includes and wildcard success. Add implicit installation and limited coverage assertions while keeping verified same-source wildcard success. Two positive change assertions each in that file and `plugins_markets.rs` need strengthening.
- Test maintainers compare deletions and replacements to a trusted base and individually approved migrations. Distinguish current changes from first-push history. Before implementing the affected changes, obtain product owner confirmation of new script behavior (two-column TSV details and explicit previews, exit 2 for missing subcommands) and test migration scope. Preserve default destination, interactive choices and write authority. Changes to dependencies, defaults or data responsibility require separate confirmation.
- For each increment record the baseline, operation, expected behavior, actual artifact and failures in an isolated copy. Run focused checks and `dn guard tests`. Use `dn gate commit` when authorized to commit. Recheck changed combinations under DevNorm. On regression the action owner stops dependent migration, restores the last verified code combination and retains the counterexample. For unknown native effects query the original object only. No replay or automatic rollback. Update both designs and repeat independent review for changes in scope or guarantees.

## Historical Delivery

| Phase | Scope | Status |
| --- | --- | --- |
| Phase 0 Docs & build convergence | Remove `ratatui`, adopt `serde`/`toml`, configure `[profile.release]` | Done |
| Phase 1 Bleeding-stop fixes & real property tests | Fix all 12 P1s, CE-F1..F7, and 3 UI mismatches; upgrade `ddmin` shrinker and eliminate 10 escaping mutations and tautological proofs | Done |
| Phase 2 Dependency & parser slimming | Delete `json.rs`, `guide.rs`, `recommend.rs`, and hand-rolled parsers; migrate entire workspace to `serde_json` / `toml` | Done |
| Phase 3 Shared engine & direct-read speedup | Extract `util` / `object` / `dispatch` / `terminal`, remove defense shell and `MO_*` hooks, cut production code > 53%, switch reads to direct file access + concurrency | Done |
| Phase 4 UI redesign & independent review | Ship zero-`ratatui` TUI, shortcuts, action dock, matrices, pack column alignment, runtime i18n, and bilingual doc mirrors; pass independent review and full offline gates | Done |

See [Safety Red-Line Contracts](verification.md#safety-red-line-contracts) and [Real Entry Scenarios](verification.md#real-entry-scenarios) for contract and real-host acceptance criteria.

New dependencies require explicit approval and must pass `cargo-deny`.

### Earlier Audit Closure

All 12 P1 counterexamples (`CE-A1..E1`), 3 crash/injection defects (`CE-F1..F3`), and 3 UI discrepancies (`UI-1..UI-3`) recorded during the v0.8.0 audit have been fixed in v0.1.0 with automated regression guards; see [Defect and Property-Test Mapping](invariants-and-proofs.md#defect-and-property-test-mapping).
