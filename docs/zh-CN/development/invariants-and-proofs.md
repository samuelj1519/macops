[English](../../development/invariants-and-proofs.md) | 简体中文

# 不变量、模型与属性测试

本页记录形式化模型的现状、模型与代码漂移的教训，以及全部历史缺陷与反例对应的自动化测试。测试要求见[安全红线契约](verification.md#安全红线契约)。

- 属性测试：[prop.rs](../../../crates/app/tests/unit/prop.rs)、[picker.rs](../../../crates/app/tests/unit/picker.rs)、[presentation.rs](../../../crates/app/tests/unit/presentation.rs)。使用 SplitMix64 `Rng` 与通用 `ddmin` 最小反例收缩器，支持十进制与 `0x` 十六进制 `MO_PROP_SEED` 回放，失败时打印种子与收缩结果。
- 穷举状态检验：[invariants.rs](../../../crates/app/tests/unit/invariants.rs)。每次 `cargo test` 遍历有限状态空间，检验安全性质、无死锁与终止性，3 个模型共验证 13 项负对照。
- 国际化守卫：[i18n.rs](../../../crates/app/tests/unit/i18n.rs)。校验 `crates/app/locales/{en,zh-CN}.toml` 键集合与占位符严格一致、语言优先级解析无误、源码静态键无缺失且反向无死词条。
- TLA+ 规范：[模型验证记录](../../development/models/README.md)，已冻结，仅供复核参考。

## 模型冻结与漂移教训

TLA+ 模型已冻结：不新增模型，不扩充现有模型和配置。行为变化统一由属性测试和契约测试保护；模型与代码存在历史偏差时记录于下表，不回改冻结模型。

| 位置 | 历史漂移 | 教训与 v0.1.0 处置 |
| --- | --- | --- |
| `invariants.rs` 的 `ClaudeScopesModel` | `ViewsAgree` 的两个视图曾由同一值克隆，性质恒真；对默认 `~/.claude` 证明了假命题。 | 一致性性质必须比较独立来源。v0.1.0 已解耦 `app`/`agent`/`config` 视图并配 3 项负对照。 |
| `HostedPack.tla` / `HostedPackModel` | `neighborIntact` 曾恒为 `TRUE`，且未建模多键碰撞。 | 没有负对照的性质不算证明。v0.1.0 已补充 `LeakProfileEnv` 与 `IgnoreLockCollision` 负对照。 |
| `ConfigFlow.tla` | 声明 `Terminates`，但真实 `chezmoi v2.73.3` 在无终端 `forget` 遇 EOF 时无限循环输出提示。 | 模型对原生工具的假设必须用真实工具实测，模型通过不能代替[真实入口场景](verification.md#真实入口场景)。 |
| 多入口实现 | 模型描述单一交付流程，旧代码却分散了 3 份 `handoff` 与 9 套浏览循环。 | 先收敛到共用引擎（`dispatch` / `terminal`），再谈一致证明。 |
| 属性测试 | 曾有 5 个 `prop_*` 不调用 `Rng`，实测 10 项变异全部逃逸。 | v0.1.0 全部升级为真实 `Rng` 生成与 `ddmin` 收缩，10/10 变异逃逸已清零。 |
| 测试迁移 | 早期精简曾误删 `mise/claude.rs` 的全部 `pin` 测试（`A26`）。 | 迁移或删除测试前必须标明受影响行为与替换保护；`A26` 已在 `mise_node.rs` 恢复。 |

仍然成立且持续受属性测试保护的纯逻辑证明：

- `presentation::wrapped_len`：对非空文本和 `cols >= 1`，每步至少推进一个合法 UTF-8 字符边界，因此必然终止、不丢字节且不越宽。
- `output::sanitize`、`chezmoi::lexical`、`skill::vercel::vercel_name`：输出落在不再被改写的字符集或规范形式内，因此幂等。
- `dispatch::path_chain`：先校验后缀全部组件为 `Component::Normal`，再逐级核对已存在前缀与叶节点 `nlink == 1`，因此 `..` 无法越过不存在的中间目录。

## 缺陷与属性测试映射

当前检查同时验证正常和拒绝路径。下列定向测试与[验收标准](verification.md)中的原生和 PTY 对照配合使用。后续历史编号对应早期审查。

| 行为 | 约定 | 代表测试 |
| --- | --- | --- |
| 对象选择 | 缺席登记不会改投内置别名。链接安装只计一次。卸载精确选版本。 | `native_apps.rs` · `registered_id_cannot_fall_back_to_builtin_even_when_missing`, `exact_agent_version_filters_before_selection_and_actions_roundtrip` |
| Node | 保留原配置层，最后一次查询后复核，保留其他请求。 | `mise_node.rs` · `neutral_config_identity_wins_over_project_spelling`, `unuse_rechecks_aliases_and_neighbors_after_last_current_query` |
| 输出 | 打印的命令能还原参数。失败的 JSON 查询不混入原生片段。 | `prop.rs` · `prop_printable_shell_args_restore_original_utf8_bytes` / `config.rs` · `final_printed_command_roundtrips_the_same_argv_as_json_and_handoff`, `failed_queries_do_not_write_native_fragments_to_json` |
| 共享技能 | 最后查询后核对所选路径。无关成员独立处理。逐项验证明确选择的成员。 | `cap_skills.rs` · `project_upgrade_rechecks_selected_worktree_after_picker`, `gh_install_proves_member_source_and_destination`, `shared_install_requires_each_requested_member_in_the_selected_source`, `targeted_changes_preserve_unreadable_unrelated_managed_skills` |
| 宿主包 | 用有效时间戳验证刷新前后冲突。原成员必须全部保留。 | `hosted_pack.rs` · `valid_host_timestamps_exercise_uniqueness_before_and_after_refresh`, `refresh_preserves_each_previously_owned_member_and_accepts_additions` |
| 插件 | 交付前保留工作树、层、市场来源和落点。标明部分结果。 | `plugins_markets.rs` · `codex_dock_keeps_selected_source_through_enter`, `claude_market_identity_includes_source_and_ignores_plugin_timestamp`, `claude_project_plugin_uses_worktree_identity_for_all_entrypoints` |
| 诊断 | 无效项目或宿主字段不能显示为正常。写入语言偏好时保留其他 TOML 内容。 | `cap_skills.rs` · `explicit_invalid_project_never_cleans_only_the_home`, `wrong_host_field_types_are_not_default_values` / `cli.rs` · `lang_replaces_only_the_top_level_toml_value` |
| CI | 按事件基线检查。缺历史时停止，首次推送逐段核对第一父链。 | `tools/tests/test_check_test_guard.py` |

| 编号 | 不变量 | 对应测试 | 状态 |
| --- | --- | --- | --- |
| B1.1–B1.3 | JSON 解析深度 ≤ 128、无重复键、严格 RFC 8259 数字与 `\u` 转义（基于 `serde_json` 严格封装） | `prop.rs`：`prop_json_strict_rfc8259_bounded_depth_and_unique_keys` | 已修 |
| B2.1 | 终端输出中和 C0/C1 控制符、BiDi 与行分隔符，且幂等 | `prop.rs`：`prop_output_sanitize_neutralizes_controls_bidi_linebreaks_and_is_idempotent` | 已修 |
| B3.1、B4.6 | shell 引号往返保真，空参数不消失 | `prop.rs`：`prop_shell_quote_handles_empty_spaces_metachars_consistently` | 已修 |
| B3.2 | 词法归一化保留相对路径前导 `..` 且幂等 | `prop.rs`：`prop_chezmoi_lexical_normalization_preserves_leading_parent_semantics` | 已修 |
| B3.3–B3.5、A1–A5 | chezmoi 源控制文件、`.tmpl` 大小写、路径换行与配置安全检查 | `prop.rs`：`prop_chezmoi_source_controls_and_status_paths`；`config.rs` | 已修 |
| B4.1–B4.5 | mise `dynamic_reason`、多版本请求、`resolve` 与 `uninstall_plan` | `prop.rs`：`prop_mise_dynamic_hooks_requests_and_resolve`；`mise_node.rs` | 已修 |
| B5.1 | 列表显示的 `--scope` 可原样复用 | `hosted_pack.rs`：`hosted_pack_aliases_exact_scope_and_skill_host_rejection` | 已修 |
| B6.1–B6.6 | 透传参数拒绝选项注入与控制字符；来源匹配不越界；`vercel_name` 幂等 | `prop.rs`：`prop_flag_injection_and_source_matching_invariants`、`prop_vercel_name_safe_bounded_and_idempotent` | 已修 |
| B7.1–B7.2 | 插件 ID 拒绝 `.`/`..` 且正例完备；`codex_plugin` 真实 TOML 解析且不含 `.cursor-plugin` | `prop.rs`：`prop_dispatch_scalar_and_claude_valid_id_reject_flags_and_traversal`、`prop_codex_plugin_toml_and_corresponds` | 已修 |
| A25–A29 | Claude 插件解析与官方 `~/.claude` 范围隔离 | `prop.rs`：`prop_claude_plugin_parser_profile_matching_and_drift_invariants`；`plugins_markets.rs`、`agent_claude.rs` | 已修 |
| B8.1–B8.4 | npm `@scope/` 跳过点文件与普通文件、pnpm scoped YAML、`brew.env` 键裁剪与 `safe_key` | `prop.rs`：`prop_native_app_specs_settings_scoped_dotfiles_and_brew_env`；`native_app/tests.rs` | 已修 |
| A6–A11 | 内置 Agent 目录拒绝越界与碰撞；`resolve` 与项目边界 | `prop.rs`：`prop_builtin_agent_catalog_rejects_traversal_and_collisions`；`mise_node.rs` | 已修 |
| B9.1–B9.3 | 折行推进、无字节丢失、列宽不越界、能力包列对齐不重复根目录 | `prop.rs` + `presentation.rs`：`prop_presentation_wrapping_*`、`prop_aligned_members_*` | 已修 |
| B11.1–B11.3 | 帮助默认英文且子命令完整本地化为简体中文、七领域扁平对齐、零未使用死词条 | `unit/help.rs`：`every_command_including_builtin_help_is_localized_in_chinese_and_defaults_to_english`、`root_index_is_flat_seven_domains_aligned_by_display_width`；`unit/i18n.rs` | 已修 |
| B12.1 | `path_chain` 拒绝越过缺失中间目录的 `..` 与符号链接 | `prop.rs`：`prop_dispatch_path_chain_blocks_traversal_past_missing_ancestors_and_symlinks` | 已修 |
| A30–A33 | 选择器模糊筛选保留已标记项；`fuzzy_score` 保持前缀命中 ⊆ 模糊命中 | `unit/picker.rs`：`prop_picker_filter_preserves_marked_indices_across_key_sequences`；`unit/util.rs` | 已修 |
| A26 | Claude 全局 `pin` 须通过干净 `chezmoi diff` 门禁，并仅在仍受管且新漂移时提示 `re-add` | `mise_node.rs`：`a26_claude_global_pin_enforces_clean_chezmoi_diff_and_scoped_readd_hint` | 已修 |
| CE-A1、CE-A2 | `CODEX_HOME`/`GROK_HOME`、私有 `~/.codex/skills` 与符号链接技能只读发现；移除脆弱写计划 | `prop.rs`：`prop_skill_invocation_frontmatter_and_discovery`；`cap_skills.rs` | 已修 |
| CE-B1、CE-B2 | 只读查询拦截 `modify_*`、`.chezmoitemplates`、`encrypted_*`、`textconv` 与 `diff.command` | `config.rs`：`ce_b1_*`、`control_templates_hooks_and_diff_command_stop_before_native_query` | 已修 |
| CE-B3、CE-B8、CE-B9 | 裸文件名不泄漏根外符号链接；`status` 传 `--exclude=none`；`pick` 失败返回非零退出码 | `config.rs`：`ce_b3_*`、`ce_b9_*`、`single_file_apply_*` | 已修 |
| CE-C1–CE-C4 | 拒绝链接至系统文件的全局 `mise` 配置；`--manager` 不被改投；TOML 1.0 全钩子拦截；缺失 `enabledPlugins` 判为未启用 | `mise_node.rs`：`ce_c1_*`、`ce_c3_*`；`native_apps.rs`：`ce_c2_*`；`plugins_markets.rs`：`ce_c4_*` | 已修 |
| CE-D1–CE-D6 | `skill::destination == vercel_name`；默认 `~/.claude` 市场跨配置隔离；`XDG_STATE_HOME` 锁路径；过期碰撞锁不泄漏 | `prop.rs` + `cap_skills.rs` + `hosted_pack.rs` + `plugins_markets.rs` | 已修 |
| CE-E1 | Brew 审计 `HOMEBREW_XDG_CONFIG_HOME` 重定向并从子进程剥离父进程 `HOMEBREW_PREFIX`、不泄漏环境噪声 | `native_apps.rs`：`ce_e1_brew_env_xdg_redirect_*`、`ce_e1_homebrew_deliver_strips_inherited_prefix_*` | 已修 |
| CE-F1–CE-F6 | `fit("\t中文", 3)` 不 panic；CLI 错误与无终端输出经 `output::sanitize`；`SIGINT` 等待读回；`shims` 规范路径拦截 | `unit/presentation.rs`、`unit/operation.rs`、`cli.rs`、`dispatch/tests.rs` | 已修 |
| UI-1–UI-3 | 主菜单循环（Esc 返回、`q` 退出）；`[--preview]` 加括号；七领域扁平 CLI、短别名与退役命令以退出码 2 拒绝 | `cli.rs`：`short_aliases_and_clean_subcommands_work_offline`、`retired_and_invalid_commands_exit_before_touching_native_tools` | 已修 |
| HC-1 | `mo skill doctor --fix` 查询 `chezmoi managed --include=symlinks,files` 保护受管软链，并在 `chezmoi` 查询失败时 fail-closed | `cap_skills.rs`：`doctor_skips_chezmoi_managed_symlinks_and_fails_closed_on_chezmoi_error` | 已修 |
