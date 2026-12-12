English | [简体中文](../zh-CN/development/invariants-and-proofs.md)

# Invariants, Models, and Property Tests

This page documents the status of formal models, lessons from model-to-code drift, and the automated tests covering every historical defect and counterexample. See [Safety Red-Line Contracts](verification.md#safety-red-line-contracts) for testing requirements.

- Property tests: [prop.rs](../../crates/app/tests/unit/prop.rs), [picker.rs](../../crates/app/tests/unit/picker.rs), [presentation.rs](../../crates/app/tests/unit/presentation.rs). Powered by a SplitMix64 `Rng` and generic `ddmin` minimal-counterexample shrinker; replayable via decimal or `0x`-hex `MO_PROP_SEED`, printing both seed and shrunk input on failure.
- Exhaustive state checks: [invariants.rs](../../crates/app/tests/unit/invariants.rs). Every `cargo test` explores finite state spaces for safety, deadlock freedom, and termination across 3 models with 13 negative controls.
- Localization guards: [i18n.rs](../../crates/app/tests/unit/i18n.rs). Verifies identical keys and placeholders across `crates/app/locales/{en,zh-CN}.toml`, language resolution precedence, static key coverage across source files, and reverse reachability (zero dead locale keys).
- TLA+ specifications: [Model Verification Record](models/README.md) — frozen, kept for reference only.

## Model Freeze and Drift Lessons

TLA+ models are frozen: do not add new models or expand existing specs and configs. Behavior changes are protected by property tests and contract tests; historical divergences between models and code are recorded below rather than retroactively editing frozen models.

| Location | Historical drift | Lesson and v0.1.0 resolution |
| --- | --- | --- |
| `ClaudeScopesModel` in `invariants.rs` | Both views in `ViewsAgree` were cloned from the same value, making the invariant tautological and proving a false claim for default `~/.claude`. | Consistency invariants must compare independent sources. v0.1.0 decoupled `app`/`agent`/`config` views and added 3 negative controls. |
| `HostedPack.tla` / `HostedPackModel` | `neighborIntact` was identically `TRUE`, and multi-key collisions were unmodeled. | A property without negative controls is not a proof. v0.1.0 added `LeakProfileEnv` and `IgnoreLockCollision` negative controls. |
| `ConfigFlow.tla` | Claimed `Terminates`, whereas real `chezmoi v2.73.3` loops forever printing prompts on EOF during non-TTY `forget`. | Assumptions about native tools must be verified against real binaries; model checks cannot replace [Real Entry Scenarios](verification.md#real-entry-scenarios). |
| Multi-entry implementations | The model described one delivery pipeline while legacy code duplicated 3 `handoff` paths and 9 browse loops. | Converge on a shared engine (`dispatch` / `terminal`) before claiming unified proofs. |
| Property tests | 5 `prop_*` tests never called `Rng`; 10 out of 10 tested mutations escaped. | v0.1.0 upgraded all to real `Rng` generation with `ddmin` shrinking; escaping mutations dropped to 0/10. |
| Test migration | Early slimming accidentally deleted all `pin` tests for `mise/claude.rs` (`A26`). | Before migrating or deleting tests, document affected behaviors and replacement guards; `A26` was restored in `mise_node.rs`. |

Pure-logic proofs that remain valid and continuously checked by property tests:

- `presentation::wrapped_len`: for non-empty text and `cols >= 1`, each step advances by at least one valid UTF-8 character boundary, guaranteeing termination, zero dropped bytes, and width bounds.
- `output::sanitize`, `chezmoi::lexical`, `skill::vercel::vercel_name`: outputs land inside a fixed canonical alphabet/form and are therefore idempotent.
- `dispatch::path_chain`: verifies every suffix component is `Component::Normal` before checking each existing prefix and leaf `nlink == 1`, preventing `..` from traversing past missing intermediate directories.

## Defect and Property-Test Mapping

Current checks pair successful and rejected cases. Run the named tests with the native and PTY comparisons in [verification](verification.md). The historical IDs below refer to the original audit.

| Behavior | Contract | Representative tests |
| --- | --- | --- |
| Object selection | An absent registered tool never selects a built-in alias. Count linked installs only once. Uninstall selects an exact version. | `native_apps.rs` · `registered_id_cannot_fall_back_to_builtin_even_when_missing`, `exact_agent_version_filters_before_selection_and_actions_roundtrip` |
| Node | Keep the original layer, recheck after the final query and retain sibling requests. | `mise_node.rs` · `neutral_config_identity_wins_over_project_spelling`, `unuse_rechecks_aliases_and_neighbors_after_last_current_query` |
| Output | The printed command restores argv. Failed JSON queries keep stdout clean. | `prop.rs` · `prop_printable_shell_args_restore_original_utf8_bytes` / `config.rs` · `final_printed_command_roundtrips_the_same_argv_as_json_and_handoff`, `failed_queries_do_not_write_native_fragments_to_json` |
| Shared skills | Check selected paths after the last query, keep unrelated members independent and verify all requested members. | `cap_skills.rs` · `project_upgrade_rechecks_selected_worktree_after_picker`, `gh_install_proves_member_source_and_destination`, `shared_install_requires_each_requested_member_in_the_selected_source`, `targeted_changes_preserve_unreadable_unrelated_managed_skills` |
| Host packs | Check collisions with valid timestamps before and after refresh. Preserve all previous members. | `hosted_pack.rs` · `valid_host_timestamps_exercise_uniqueness_before_and_after_refresh`, `refresh_preserves_each_previously_owned_member_and_accepts_additions` |
| Plugins | Retain worktree, layer, market source and destination through handoff. Keep partial results distinct. | `plugins_markets.rs` · `codex_dock_keeps_selected_source_through_enter`, `claude_market_identity_includes_source_and_ignores_plugin_timestamp`, `claude_project_plugin_uses_worktree_identity_for_all_entrypoints` |
| Diagnostics | Invalid project and host data cannot become a clean result. Preserve unrelated TOML when saving language. | `cap_skills.rs` · `explicit_invalid_project_never_cleans_only_the_home`, `wrong_host_field_types_are_not_default_values` / `cli.rs` · `lang_replaces_only_the_top_level_toml_value` |
| CI | Use the event base, stop on unavailable history and check each first-parent step for an initial push. | `tools/tests/test_check_test_guard.py` |

| ID | Invariant | Guarding tests | Status |
| --- | --- | --- | --- |
| B1.1–B1.3 | JSON parse depth ≤ 128, no duplicate keys, strict RFC 8259 numbers and `\u` escapes (strict wrapper over `serde_json`) | `prop.rs`: `prop_json_strict_rfc8259_bounded_depth_and_unique_keys` | Fixed |
| B2.1 | Terminal output neutralizes C0/C1 controls, BiDi, and line separators idempotently | `prop.rs`: `prop_output_sanitize_neutralizes_controls_bidi_linebreaks_and_is_idempotent` | Fixed |
| B3.1, B4.6 | Shell quoting round-trips faithfully without dropping empty arguments | `prop.rs`: `prop_shell_quote_handles_empty_spaces_metachars_consistently` | Fixed |
| B3.2 | Lexical normalization preserves leading relative `..` and is idempotent | `prop.rs`: `prop_chezmoi_lexical_normalization_preserves_leading_parent_semantics` | Fixed |
| B3.3–B3.5, A1–A5 | chezmoi source control files, `.tmpl` casing, path newlines, and config safety checks | `prop.rs`: `prop_chezmoi_source_controls_and_status_paths`; `config.rs` | Fixed |
| B4.1–B4.5 | mise `dynamic_reason`, multi-version requests, `resolve`, and `uninstall_plan` | `prop.rs`: `prop_mise_dynamic_hooks_requests_and_resolve`; `mise_node.rs` | Fixed |
| B5.1 | Listed `--scope` values are reusable verbatim | `hosted_pack.rs`: `hosted_pack_aliases_exact_scope_and_skill_host_rejection` | Fixed |
| B6.1–B6.6 | Passthrough args reject flag injection and control chars; source matching stays in bounds; `vercel_name` is idempotent | `prop.rs`: `prop_flag_injection_and_source_matching_invariants`, `prop_vercel_name_safe_bounded_and_idempotent` | Fixed |
| B7.1–B7.2 | Plugin IDs reject `.`/`..` with complete positive coverage; `codex_plugin` uses real TOML parsing and ignores `.cursor-plugin` | `prop.rs`: `prop_dispatch_scalar_and_claude_valid_id_reject_flags_and_traversal`, `prop_codex_plugin_toml_and_corresponds` | Fixed |
| A25–A29 | Claude plugin parsing and official `~/.claude` scope isolation | `prop.rs`: `prop_claude_plugin_parser_profile_matching_and_drift_invariants`; `plugins_markets.rs`, `agent_claude.rs` | Fixed |
| B8.1–B8.4 | npm `@scope/` skips dotfiles and regular files; pnpm scoped YAML; `brew.env` key trimming and `safe_key` | `prop.rs`: `prop_native_app_specs_settings_scoped_dotfiles_and_brew_env`; `native_app/tests.rs` | Fixed |
| A6–A11 | Built-in agent catalog rejects traversal and collisions; `resolve` and project boundaries | `prop.rs`: `prop_builtin_agent_catalog_rejects_traversal_and_collisions`; `mise_node.rs` | Fixed |
| B9.1–B9.3 | Wrapping progresses without losing bytes or exceeding width; pack column alignment does not repeat root dirs | `prop.rs` + `presentation.rs`: `prop_presentation_wrapping_*`, `prop_aligned_members_*` | Fixed |
| B11.1–B11.3 | Help defaults to English with full Simplified Chinese per-subcommand localization, flat seven-domain alignment, and zero unused locale keys | `unit/help.rs`: `every_command_including_builtin_help_is_localized_in_chinese_and_defaults_to_english`, `root_index_is_flat_seven_domains_aligned_by_display_width`; `unit/i18n.rs` | Fixed |
| B12.1 | `path_chain` rejects `..` traversing past missing intermediate directories and symlinks | `prop.rs`: `prop_dispatch_path_chain_blocks_traversal_past_missing_ancestors_and_symlinks` | Fixed |
| A30–A33 | Picker fuzzy filtering preserves marked items; `fuzzy_score` keeps prefix hits ⊆ fuzzy hits | `unit/picker.rs`: `prop_picker_filter_preserves_marked_indices_across_key_sequences`; `unit/util.rs` | Fixed |
| A26 | Claude global `pin` enforces a clean `chezmoi diff` gate and hints `re-add` only when still managed and newly drifted | `mise_node.rs`: `a26_claude_global_pin_enforces_clean_chezmoi_diff_and_scoped_readd_hint` | Fixed |
| CE-A1, CE-A2 | Read-only discovery for `CODEX_HOME`/`GROK_HOME`, private `~/.codex/skills`, and symlinked skills; fragile write plans removed | `prop.rs`: `prop_skill_invocation_frontmatter_and_discovery`; `cap_skills.rs` | Fixed |
| CE-B1, CE-B2 | Read-only queries block `modify_*`, `.chezmoitemplates`, `encrypted_*`, `textconv`, and `diff.command` | `config.rs`: `ce_b1_*`, `control_templates_hooks_and_diff_command_stop_before_native_query` | Fixed |
| CE-B3, CE-B8, CE-B9 | Bare filenames do not leak out-of-root symlinks; `status` passes `--exclude=none`; `pick` failures return non-zero | `config.rs`: `ce_b3_*`, `ce_b9_*`, `single_file_apply_*` | Fixed |
| CE-C1–CE-C4 | Reject global `mise` config symlinked to system file; never reroute `--manager`; block all TOML 1.0 hooks; missing `enabledPlugins` treated as disabled | `mise_node.rs`: `ce_c1_*`, `ce_c3_*`; `native_apps.rs`: `ce_c2_*`; `plugins_markets.rs`: `ce_c4_*` | Fixed |
| CE-D1–CE-D6 | `skill::destination == vercel_name`; default `~/.claude` marketplace isolation; `XDG_STATE_HOME` lock path; stale colliding lockfiles do not leak | `prop.rs` + `cap_skills.rs` + `hosted_pack.rs` + `plugins_markets.rs` | Fixed |
| CE-E1 | Brew audits `HOMEBREW_XDG_CONFIG_HOME` redirects and strips inherited `HOMEBREW_PREFIX` from child processes without leaking env noise | `native_apps.rs`: `ce_e1_brew_env_xdg_redirect_*`, `ce_e1_homebrew_deliver_strips_inherited_prefix_*` | Fixed |
| CE-F1–CE-F6 | `fit("\t中文", 3)` never panics; CLI error and non-TTY outputs pass through `output::sanitize`; `SIGINT` waits for readback; canonical `shims` path blocked | `unit/presentation.rs`, `unit/operation.rs`, `cli.rs`, `dispatch/tests.rs` | Fixed |
| UI-1–UI-3 | Main menu loop (Esc back, `q` quit); bracketed `[--preview]`; flat seven-domain CLI with short aliases and retired legacy commands failing with exit 2 | `cli.rs`: `short_aliases_and_clean_subcommands_work_offline`, `retired_and_invalid_commands_exit_before_touching_native_tools` | Fixed |
| HC-1 | `mo skill doctor --fix` queries `chezmoi managed --include=symlinks,files`, preserves managed symlinks, and fails closed on `chezmoi` query errors | `cap_skills.rs`: `doctor_skips_chezmoi_managed_symlinks_and_fails_closed_on_chezmoi_error` | Fixed |
