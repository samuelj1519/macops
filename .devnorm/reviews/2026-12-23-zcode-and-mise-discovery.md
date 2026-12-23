# Review: Ignore ZCode and Dynamic `mise` Backend Discovery

- **Date**: 2026-12-23
- **Role**: Independent Reviewer (DevNorm `source-and-assertion` clearance)
- **Verdict**: **PASS** (no blocking defects; minor stale-reference follow-ups noted below)

## Scope

Reviewed `git status -s` and full `git diff` across all 21 modified files against:

- **Requirement A**: Remove built-in `ZCode` terminal agent and stop reading `~/.zcode/cli/config.json`, switching the skill invocation matrix from 6 agents to 5 (`Codex`, `Grok`, `agy`, `Kimi`, `MiMo`). Keep `docs/development/native-first-rebuild-plan.md` historical Phase 0 log untouched (confirmed: unmodified).
- **Requirement B**: Discover `mise` registry short names and alternate backends dynamically from each install directory's `.mise.backend.toml` (`short` / `full`) directly from disk with zero `mise` subprocesses, and decouple Codex plugin/market detail actions in `crates/app/src/agent.rs` from `aqua:openai/codex`.

## Modified Production, Catalog, Locale, and Doc Audit

- `crates/app/catalog/agents.json`: Removes built-in `ZCode` and its `skill_hosts.shared` entry; adds `npm:@openai/codex` (`npm-openai-codex`) as a `mise_alternates` entry for `Codex`.
- `crates/app/src/agent.rs`: Changes the plugin/market action gate from `s.id == "aqua:openai/codex"` to `s.executable.eq_ignore_ascii_case("codex")`.
- `crates/app/src/catalog.rs`: Exposes `is_mise_id` as `pub(crate)` and reuses it across built-in/user validation and backend metadata parsing.
- `crates/app/src/mise/agents.rs`:
  - Adds `parse_backend_meta` (`toml::from_str`, validates both `short` and `full` with `catalog::is_mise_id`).
  - Adds `scan_install_backends` using `util::read_dir_checked`, `dispatch::scalar(&dir)`, `symlink_metadata().is_ok_and(|m| m.is_dir())`, and `util::read_regular_limited(&meta_path, 64 * 1024)` (`O_NOFOLLOW | O_NONBLOCK`, regular-file check, 64 KiB cap, UTF-8 check). Results are deterministically sorted by `(short, dir)`. Zero `mise` subprocesses.
  - Updates `find_source`, `managed`, `versioned`, `hit_builtin`, `installed`, `builtins`, and `deliver_report` to use owned `(String, String)` sources and dynamic discovery while keeping `scan_source` executable verification and `find_dynamic_source` non-empty-install filtering.
- `crates/app/src/agent/resolve.rs`: Updates `is_exact_non_alias`, `choose_uninstall_version`, `resolve_pinned_source`, `recognize_builtin`, and `recognize`'s `exact_id` check to consult `agents::find_source`. User `mise_id: "codex"` still sets `precise = true`, matches `users` ahead of built-in alias lookup, and keeps `spec = None` so writes never fall through to built-in `codex`.
- `crates/app/src/skill/invocation.rs`: Removes `SkillAgent::Zcode`, `.zcode/cli/config.json` path/JSON parsing, and unused `serde_json::Value` import; shrinks `ALL` to 5 agents.
- `crates/app/locales/en.toml` and `crates/app/locales/zh-CN.toml`: Updates `title_agent_matrix` (5 agents) and `legend`, removes unused `glyph_global_off`, `state_json_unverified`, and `state_global_off` keys (verified by `tools/check_health.py`: 819 active keys).
- `AGENTS.md` and mirrored docs (`docs/design/skills-and-plugins.md`, `docs/design/terminal-agent-discovery.md`, `docs/development/decision-tests.md`, `docs/development/native-tools.md`, and `docs/zh-CN/` mirrors): Consistently synced to exclude ZCode/`~/.zcode` and document `.mise.backend.toml` discovery.

## Test-Guard `source-and-assertion` Audit (4 Flagged Files)

No tests or assertions were deleted or weakened. Runner discovery is intact (`#[test]` signatures preserved or cleanly split/renamed).

1. **`crates/app/tests/agents.rs`**
   - Splits `path_only_user_agent_is_viewable_and_zcode_is_ignored` out of `uninstalled_codex_with_shims_and_config_dir_is_omitted_from_agent_list` (keeping original uninstalled-Codex assertions intact). Adds negative regression assertions that `mo agent show zcode` fails in both `--json` (even with `MISE_DATA_DIR=relative/bad`) and text modes.
   - `prop_path_only_agent_and_json_queries_need_no_global_declaration`: migrates positive PATH-only target to user-registered `CustomCli` (`customcli`), retains `zcode` on `PATH` as a negative control, and asserts neither `Codex` nor `ZCode` appears.
   - `s3_brew_codex_and_npm_kimi_own_launcher_unique_and_independent_entries_ambiguous`: spec-migrates npm ownership case from removed `ZCode` to built-in `Kimi`; Homebrew Codex and exit-3 ambiguity assertions intact.
   - `s3_absent_alias_exact_id_multi_version_uninstall_and_path_only_user_agent_without_mise`: spec-migrates PATH-only no-mise check to user-registered `SoloCli`; absent-alias, multi-version uninstall, `action_targets` round-trip, and `MISE_DATA_DIR=relative/bad` stderr diagnostic assertions intact.
   - Adds `dynamic_mise_backend_metadata_discovers_short_names_and_supports_write_preview`: verifies discovery of `agy`, `codex`, and `oh-my-pi`, exclusion of unrelated `codex-other` (`bin/one`), exclusion of symlinked `.mise.backend.toml` (`evil/9.9.9/bin/grok`), `agent show oh-my-pi --json`, and write previews for `agent upgrade`, `agent uninstall`, and `app uninstall`.
2. **`crates/app/tests/cap_skills.rs`**
   - `skill_show_displays_readonly_five_agent_guidance_and_retired_configure_exits_2`: verifies all 5 agents, config hints, retired-command exit 2, zero writes (including `.zcode/cli/config.json` non-existence), and adds negative assertions for `ZCode` / `.zcode/cli/config.json`.
   - `zcode_config_is_ignored_and_codex_path_rule_overrides_name`: populates `.zcode/cli/config.json` as negative control alongside Codex name-vs-path override, asserting Codex `enabled in config` and absence of `ZCode` / `.zcode/cli/config.json`.
   - `skill_show_reports_five_agent_config_states_and_paths`: retains `.zcode/cli/config.json` fixture as negative control, checks all 5 agents' exact state lines, and asserts ZCode exclusion.
   - `review_regressions_corrupt_lock_gh_unchanged_and_ssh`: replaces `ZCode · not configured` with `Grok · auto + manual` and adds `!text(&sshow).contains("ZCode")`.
   - `wrong_host_field_types_are_not_default_values`: retains malformed `.zcode/cli/config.json` fixtures as negative controls, checks Codex/Grok `TOML unverified` and Kimi/agy `auto + manual`, and asserts `ZCode` is absent.
   - `prop_host_fields_and_absence_remain_distinct_from_enabled`: retains malformed `.zcode/cli/config.json` (`bad == 2` now doubles as valid-Codex/valid-Grok + ignored-ZCode case), checks Codex/Grok exact match, `hosts.len() == 5`, `Kimi · auto + manual`, absent Codex `not configured`, and `!states.contains("ZCode") && !states.contains(".zcode")`.
3. **`crates/app/tests/unit/presentation.rs`**
   - `five_agent_matrix_stays_a_grid_at_80_columns_and_becomes_cards_when_narrow`: updates 6 -> 5 columns (`Codex`, `Grok`, `agy`, `Kimi`, `MiMo`), checks header contains `MiMo`, and tightens card-height bound from `< 6 * rows.len()` to `< 5 * rows.len()`. All width and alignment assertions preserved.
4. **`crates/app/tests/unit/prop.rs`**
   - `prop_skill_invocation_frontmatter_and_five_agent_configs`: still writes randomized `.zcode/cli/config.json` across 60 iterations, checks `lines.len() == 5`, Codex last-rule-wins, Grok multiline TOML, frontmatter-only `lines[2..5]` (`auto + manual`), absence of `ZCode` and `.zcode`, and `mo config edit` guidance.
   - `prop_builtin_agent_catalog_rejects_traversal_and_collisions` (case 8): strengthened to explicitly set `arr[0]["mise_directory"] = null` and attach `mise_alternates` instead of relying on ZCode existing or falling back to `schema_version`.
   - Adds `prop_mise_backend_metadata_rejects_unsafe_ids_and_symlinks`: 48 randomized cases covering valid `short`/`full`, rejection of leading `-`, `.`, `/`, space, `\n`, `\t`, and rejection of symlinked `.mise.backend.toml`.

## Security and Edge-Case Audit

- **Symlinked metadata / install directories**: Rejected (`symlink_metadata().is_ok_and(|m| m.is_dir())` and `read_regular_limited` using `O_NOFOLLOW | O_NONBLOCK` + `is_file()`).
- **Unsafe / flag-like / path-traversal IDs**: Rejected via `dispatch::scalar(&dir)` on install directory names and `catalog::is_mise_id` on both `short` and `full`.
- **Unrelated tool directories**: `codex-other` (`bin/one`) is rejected. Note (non-blocking): `dynamic_sources_from` in `crates/app/src/mise/agents.rs` matches `short.eq_ignore_ascii_case(&spec.executable)` even when `full` differs from `spec.mise_sources()` — intentional for registry short-name resolution across backend changes (e.g., `agy`), and gated by matching executable presence inside the install directory; a hypothetical third-party tool with the exact same `short` name and executable name would still match.
- **User `mise_id: "codex"` contract**: Preserved (`crates/app/tests/native_apps.rs` passes; `resolve.rs` treats user `mise_id` as `precise = true` and leaves `spec = None`).
- **Minor non-blocking observations**:
  - `crates/app/src/agent.rs` (`agent_fields`): when `tool.installs` is empty, `global_config_requests` falls back to static `spec.mise_sources()` (benign when uninstalled).
  - `crates/app/src/agent/resolve.rs`: `agents::find_source` invokes `scan_install_backends` inside per-agent closures in `recognize` without per-call caching (correctness unaffected; minor redundant directory reads).

## Non-Blocking Follow-Ups (Stale References Found Outside Diff)

1. `docs/development/invariants-and-proofs.md:72` and `docs/zh-CN/development/invariants-and-proofs.md:72` still reference the renamed test name `prop_skill_invocation_frontmatter_and_six_agent_configs` instead of `prop_skill_invocation_frontmatter_and_five_agent_configs`.
2. `skills/mo/references/commands.md:23` still says `mo skill show <NAME>` prints `6-agent config status & paths`.
3. `crates/app/tests/unit/prop.rs:1331` section comment still reads `// 13. Skill Invocation 6-Agent Read-Only Discovery & Frontmatter (CE-A1, CE-A3, C5-C8)`.

## Verification Commands & Results

All verification commands exited `0`:

| Command | Result |
| --- | --- |
| `cargo fmt --all --check` | PASS (exit 0) |
| `cargo clippy --workspace --all-targets --all-features --locked --offline -- -D warnings` | PASS (exit 0) |
| `cargo test --workspace --all-targets --all-features --locked --offline --quiet` | PASS (exit 0; 339 passed, 0 failed, 13 ignored) |
| `cargo test --workspace --doc --all-features --locked --offline` | PASS (exit 0; 0 passed, 0 failed) |
| `python3 -B tools/check_health.py` | PASS (`health ok: 40 production files, 819 active locale keys, 0 boundary violations`) |
| `python3 -B tools/check_public_source.py` | PASS (exit 0) |
| `python3 -B -m unittest discover -s tools/tests -p 'test_*.py'` | PASS (`Ran 34 tests in 5.723s — OK`) |
| `python3 -B tools/check_test_guard.py --base HEAD` | PASS (`test-guard ok: 4 guarded test file(s) checked, 0 violations`) |
