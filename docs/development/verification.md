English | [简体中文](../zh-CN/development/verification.md)

# Development Verification

This page specifies review and acceptance standards, unified check commands, test requirements for safety red lines, and real-host entry scenarios requiring live evidence. Only current rules are documented here; verification run logs go under `artifacts/` rather than this page.

## Review and Acceptance Standards

Every increment corresponds to a task in the [Implementation Order](native-first-rebuild-plan.md#implementation-order). Starting from user actions and allowed changes, list the evidence that could change the verdict.

Use the [decision tests](decision-tests.md) for the next design. Match each expectation to its implementation stage. Record approval against the exact design tree separately from implementation and product acceptance.

| Role | Required judgments | Hold conditions |
| --- | --- | --- |
| Design & test design (non-author) | Verify real tasks, native capabilities, and settled boundaries. Define independent expectations and observation points for success, rejection, failure, and recovery. | Hold affected implementation when key semantics or required evidence are missing. |
| Implementation review (non-author) | Pin the complete baseline and candidate file sets, including untracked files. Replay key paths at real entrypoints, checking preview, actual argv, TTY, write count, effects, and neighbors. | Confirmed violation of a required rule, or failure of a required check. |
| Product acceptance | Run `mo` and the native command with the target tool versions from identical starting states; compare before/after state, targets, neighbors, and exit codes. | Native capability, execution environment, or required effect is not yet proven. |
| Integration & delivery | Run checks on the exact baseline + candidate combination. Releases additionally verify artifacts, permissions, entrypoints, and readback. | Gate failure, unclear combination, or missing operational authorization. |

- **Independent review**: Non-trivial changes require a fresh, independent review session; authors do not lead-review their own changes. Review records must log decisions, verifications, failures, and open checks.
- **Verdicts**: Use `Fail`, `Pending`, or `Pass`. Confirmed required-rule violations or failed required checks yield `Fail`; otherwise missing required evidence yields `Pending`; all checks satisfied yields `Pass`. Each blocker records the rule, observed behavior, held action, and responsible role; optional suggestions are labeled non-blocking.
- Use the actual compiled binary, isolated source and build directories and synthetic inputs. Record unstarted cases as `not_run` and keep the exit status of a failed preflight. When a write outcome is unknown, check the original key without replaying the write.
- **Reuse**: Before reusing prior results, confirm the artifacts remain readable and that call paths, data, rules, tools, and baseline are unaffected by the change. Run a comparison when impact is uncertain. For previously failed combinations, diagnose and change the failure condition before re-running.
- **Quality gates**: No arbitrary line-coverage percentage gate; primary gates are contract tests, real-RNG shrinking property tests, exhaustive state models, i18n guards (`crates/app/tests/unit/i18n.rs`), and strict Clippy (including `unsafe_code = "forbid"` and `unwrap_used`/`expect_used`/`panic = "deny"`).

## Unified Check Entrypoint

The repository uses [`justfile`](../../justfile) as the shared entrypoint for developers, agents, and CI (if `just` is not installed locally, run the corresponding `cargo` / `python3` commands from `justfile` directly):

| Command | Scope |
| --- | --- |
| `just check` | Fast inner loop: formatting check and strict Clippy (`--all-targets --all-features --locked -- -D warnings`). |
| `just test` | All-target fast tests (unit, property, formal invariants, `i18n.rs` catalog guards, and business contracts) plus doc tests. |
| `just health` | Architecture boundaries, workspace lint inheritance, and locale reachability (`tools/check_health.py`). |
| `just public-source` | Public-source sanitization and sensitive-file checks, plus `tools/tests/` script tests (including `test_docs.py` for Markdown relative links and bilingual mirror parity). |
| `just ci` | Full local gate matching GitHub Actions `checks` (`check` + `test` + `health` + `public-source`). |
| `just deny` | Audit dependencies for advisories, bans, license allowlists, and sources via `cargo-deny`. |
| `just native` | Run local real-host and PTY acceptance tests marked `#[ignore = "native"]`. |
| `just release` | Build the size-optimized release binary with `--locked`. |

To run a targeted test binary or case, invoke Cargo directly (for example, `cargo test --workspace --all-targets --locked --offline -- prop_` or `cargo test --workspace --locked --test cli -- help_`). The GitHub Actions `audit` job also verifies that every workspace member inherits `[lints] workspace = true`.

The build checks both TOML catalogs and embeds the sorted rows. Runtime localization lives in `crates/app/src/i18n.rs` with embedded catalogs `crates/app/locales/{en,zh-CN}.toml` (English default; `zh-CN` configurable via `--lang`, `MO_LANG`, `~/.config/macops/config.toml`, or `mo lang <en|zh>`). `crates/app/tests/unit/i18n.rs` verifies that English and Simplified Chinese catalogs have identical key sets and placeholders, that language precedence resolves accurately, and that every static key referenced in source exists in `en.toml`.

Standard tests must be repeatable, offline and independent of host tools and parent TTY. S0 addresses a known parent TTY dependency. `native` tests probe local `chezmoi`, `mise`, `brew`, and terminal capabilities dynamically, recording `not_run` when prerequisites are absent. Place run logs and build outputs in Git-excluded `artifacts/` or `target/`; keep `artifacts/` only during review.

## Safety Red-Line Contracts

Every red line requires at least one contract test and one property test:

- **Contract tests** execute through real entrypoints. Native binaries are substituted with fake programs on `PATH` or in-memory fake adapters recording argv, working directory, and invocation counts. Never use `MO_*` production test hooks.
- **Property tests** generate inputs with a real `Rng`, replay via `MO_PROP_SEED`, and shrink failures to a minimal counterexample. Fixed examples that do not draw from `Rng` count only as contract tests.
- **Mutations must be caught**: removing a guard or inverting a predicate must fail the corresponding test. Review notes record the mutations applied and which tests failed.
- Every bug fix adds a corresponding property test or contract regression; see [Defect and Property-Test Mapping](invariants-and-proofs.md#defect-and-property-test-mapping).

| Red line | Contract test must assert | Property-test generation domain |
| --- | --- | --- |
| Single-file `chezmoi apply` | Delivers at most once for a single file inside actual `destDir`; directory, out-of-root, missing-target, or full `apply` has zero launches and never enters the UI. | Random paths: `..`, symlinks, trailing spaces, literal `~`, alternating directories and files. |
| Unique object keys | Key is `(manager, native_id, scope)`. Non-TTY ambiguity exits 3 listing candidates with zero writes. | Random collections of same-named objects with partial parameters. |
| No flag injection | Targets follow `--` or are validated so native tools never parse them as options. | Leading whitespace + `-`, control characters, newlines. |
| Pre-write preview | Every write first displays a semantic native command and scope matching actual argv. | Preview equals argv across random verbs, objects, and scopes. |
| TTY handoff to native command | On a TTY, all three standard streams pass to the native command with no fake confirmation box; default argv never includes `--no-tty`, `--yes`, or `--force`. | Random entry paths (direct, browse) produce argv without those options. |
| Non-TTY execution & `--preview` | Non-TTY with complete, unambiguous args prints preview then executes once; `--preview` prints identical output with zero writes. | Random argument completeness and TTY states. |
| Pre-launch verification | Zero launches if the key becomes non-unique, path leaves scope/`destDir`, or file becomes a directory after preview. | Random mutation sequences between preview and launch. |
| Legacy state directory | No entrypoint reads or writes `~/.local/state/macops`. | File-access trace across random command sequences. |
| Explicit plugin writes | Direct writes require `--host codex`. An unsupported or missing host never starts the native program. | Vary host, home directory, marketplace, ID and action. |
| Never read `~/.cursor` | No entrypoint accesses `~/.cursor`. | File-access trace across random command sequences. |
| Separate `unuse` and `uninstall` | `unuse` removes only the chosen config request and keeps installs; `uninstall` removes only the exact full version and keeps config requests. | Random combinations of requests and installed versions. |
| Exit codes | Preserve native nonzero. After native zero apply the [exit contract](../design/interaction.md#output-and-exit-codes), including confirmed skill retention (1) and failed or unresolved required verification (5). Refusal, ambiguity, usage error and launch or status failure exit 4, 3, 2 and 6. | Random native exit codes and failure points. |

## Real Entry Scenarios

Formal acceptance uses two isolated fixtures starting from identical state: one runs the compiled `mo` binary, and the other runs the target native command directly. Point `HOME`, XDG, and tool roots at the fixtures and scrub environment variables referencing real configs. Record tool versions, argv, working directory, write count, exit code, readback, and neighbors. Automate suitable scenarios in `just native`, collect manual evidence for the rest, and record `not_run` when prerequisites are missing.

| Domain | Scenario | Acceptance criteria |
| --- | --- | --- |
| Config | Set `destDir` to `HOME` and another directory; submit in-root, out-of-root, directory, and colliding paths. | Only an in-root single file is accepted; out-of-bounds has zero launches; collisions open picker on TTY and exit 3 without TTY. |
| Config | After file drift, run `apply` in a PTY and choose overwrite, skip, or Ctrl+C at chezmoi's prompt; also interrupt a running command. | Overwrite updates only the target; skip preserves drift; terminal restores and target re-reads; exit codes match the unified table. |
| Config | Non-TTY `apply` on a clean file, then `apply` on a drifted file and `forget` on a managed file. | Clean `apply` prints preview and runs once; the other two preserve native failure without `mo` answering prompts. Real `chezmoi v2.73.3` loops on EOF during non-TTY `forget`—set a timeout and record it. |
| Config | Answer no and yes to `forget` in a PTY. | Native chezmoi may exit 0 in both cases; determine unmanaged state via `managed` membership readback. |
| mise | Invoke from a project subdirectory, with `--caller-dir` and `--project-dir`, and from a directory where no project can be resolved. | Config set matches `mise config ls --json`; argv passes `--cd` to the chosen directory; zero writes when unresolved. |
| mise | Compare project and global declarations, a same-directory project link, a linked global directory whose config targets the project, and a second Node key appearing in the final query. | `unuse --no-prune --path FILE node@REQUEST` changes only the selected request. Cross-layer or ambiguous cases launch no write. |
| mise | Two installed versions; `uninstall` one exact version. | argv contains full `node@<version>`; only that version disappears and config requests remain. |
| Apps | Both Homebrew and mise provide Node; submit same name with incomplete scope non-interactively; pass explicit `--manager homebrew`. | List shows both rows; non-TTY exits 3; explicit manager is never rerouted to another manager. |
| Apps | Homebrew uninstall with default environment and with `HOMEBREW_NO_AUTOREMOVE=1`. | Environment passes through untouched to `brew`; cascading cleanup matches native output. |
| Apps | Global npm and pnpm install, update, and uninstall with a same-named package in another prefix or group. | Only the chosen prefix or group is affected; zero writes when results are incomplete. |
| Codex selection | Use the same plugin ID under two isolated Codex homes and select one. Compare the dock preview with the direct command. | Only the selected market and home may change. Omitted host on a direct write stops before launch. |
| Skills | User-level and project-level installs with sentinel files in `~/.cursor/skills` and `~/.codex/skills`. | Installs land only in `~/.agents/skills` or `<repo>/.agents/skills`; private directories remain untouched. |
| Plugins | `codex plugin add` and `remove` on a Codex local marketplace. | Only the chosen plugin is installed/removed; readback matches full ID. |
| Readback | Use the [readback cases](decision-tests.md#readback-counterexamples) to simulate known mismatches, missing evidence, native failure and unknown status. | At most one write. No retry on a known outcome. Retry only missing evidence once under the original plan. Preserve native nonzero. Unknown status or launch failure exits 6. |
