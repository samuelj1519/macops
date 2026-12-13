[English](../../development/invariants-and-proofs.md) | 简体中文

# 不变量、模型与属性测试

本页记录形式化模型的现状、模型与代码漂移的教训，以及缺陷回归、反例和证明边界。测试要求见[安全红线契约](verification.md#安全红线契约)。

- 属性测试：[prop.rs](../../../crates/app/tests/unit/prop.rs)、[picker.rs](../../../crates/app/tests/unit/picker.rs)、[presentation.rs](../../../crates/app/tests/unit/presentation.rs)。单元和 CLI 测试共用 SplitMix64。用十进制或十六进制 `MO_PROP_SEED` 回放。`check_prop` 最多尝试 2,000 步收缩，不保证全局最小。
- [invariants.rs](../../../crates/app/tests/unit/invariants.rs) 检查两个有限流程的安全性、死锁和终止性。另用 648 组键与筛选条件直接核对生产选择器。三组检查含 15 项负对照。
- 国际化守卫：[i18n.rs](../../../crates/app/tests/unit/i18n.rs)。校验 `crates/app/locales/{en,zh-CN}.toml` 键集合与占位符严格一致、语言优先级解析无误、源码静态键无缺失且反向无死词条。
- TLA+ 规范：[模型验证记录](../../development/models/README.md)，已冻结，仅供复核参考。

## 模型冻结与漂移教训

TLA+ 模型已冻结：不新增模型，不扩充现有模型和配置。行为变化统一由属性测试和契约测试保护；模型与代码存在历史偏差时记录于下表，不回改冻结模型。

| 位置 | 历史漂移 | 教训与 v0.1.0 处置 |
| --- | --- | --- |
| 对象选择 | 两个视图从同一结果复制，比较必然相等。 | 用独立关系检查生产选择器。三项负对照分别忽略管理器、忽略范围、按 `@` 截断 ID。 |
| `HostedPack.tla` / `HostedPackModel` | `neighborIntact` 曾恒为 `TRUE`，且未建模多键碰撞。 | 没有负对照的性质不算证明。v0.1.0 已补充 `LeakHostRoot` 与 `IgnoreLockCollision` 负对照。 |
| `ConfigFlow.tla` | 声明 `Terminates`，但真实 `chezmoi v2.73.3` 在无终端 `forget` 遇 EOF 时无限循环输出提示。 | 模型对原生工具的假设必须用真实工具实测，模型通过不能代替[真实入口场景](verification.md#真实入口场景)。 |
| 多入口实现 | 模型描述单一交付流程，旧代码却分散了 3 份 `handoff` 与 9 套浏览循环。 | 先收敛到共用引擎（`dispatch` / `terminal`），再谈一致证明。 |
| 属性测试 | 曾有 5 个 `prop_*` 不调用 `Rng`，实测 10 项变异全部逃逸。 | 输入需由生成器产生，变异验证只适用于实际检查过的分支。 |
| 测试迁移 | 移除适配器可能连带丢失共享行为检查。 | 把身份、预览和读回契约迁移至现行适配器，验证已撤销命令在原生启动前停止。 |

## 证明与反例

- **终止性**。在封闭有限图中，首次到达终态即停止。先拒绝可达的非终态死锁。终态的秩为 0。某个状态的所有后继都有秩后，令其秩等于后继最大秩加一。每步都使自然数严格递减，所以路径必然终止。反过来，每个未标记状态至少还有一个未标记后继，有限图中必有可达环。旧算法会放过同时存在的 `A → A` 和 `A → Done`。另用三步展开穷举 512 张三节点图与 8 种终态集合，独立对照算法。
- **读回**。假设诊断输出成功且原生命令返回，首次读到确定状态就返回，仅未知时重查一次。两次均未知时，原生成功改为退出 5，原生失败保留原码。旧模型允许首次未知就结束，或两次未知仍报成功。两项负对照分别拦截这两条路径。`dispatch/tests.rs` 用 3 × 3 种观测组合检查实际实现。
- **对象身份**。单次读取的 `skill::unique_by` 从空表开始。首次遇到键存入唯一记录，第二次改为歧义，此后再遇到仍为歧义。重新读取就要重建索引。仅比较集合会漏掉 Node 相邻请求从 `[24,24]` 变成 `[24]`，读回须比较重数。别名也可能与原生 ID 同名，须先按管理器筛选和匹配精确 ID，再统一选择。
- **范围**。`dispatch::path_chain` 在检查现有路径前缀前先核对每段后缀，缺失的父级不能掩盖 `..`。此检查无法约束启动后的变化。
- **输出**。列宽为正时，`wrapped_len` 每步取非空 UTF-8 前缀，剩余字节数严格递减，拼接各段还原原文。单列放不下宽两列的“中”，此时优先保证推进。插值只遍历一次模板，保留参数中的字面量 `{scope}`。
- **限制**。有限检查只覆盖明确定义的状态。实际程序还需用独立元数据、原生夹具和 PTY 验证。外部进程可能一直不返回。

## 缺陷与属性测试映射

当前检查同时验证正常和拒绝路径。下列定向测试与[验收标准](verification.md)中的原生和 PTY 对照配合使用。后续历史编号对应早期审查。

| 行为 | 约定 | 代表测试 |
| --- | --- | --- |
| 对象选择 | 缺席登记不会改投内置别名。链接安装只计一次。卸载精确选版本。 | `native_apps.rs` · `registered_id_cannot_fall_back_to_builtin_even_when_missing`, `exact_agent_version_filters_before_selection_and_actions_roundtrip` |
| 终端 Agent | 名称有歧义时，提示中的 ID 可用于重试。PATH 入口不能代替指定安装版本。 | `agents.rs` · `prop_app_candidates_round_trip_without_inventing_mise_ownership_or_versions` |
| 配置目录 | 终端动作和直接预览采用相同的托管状态判定。 | `config.rs` · `prop_config_directory_actions_match_direct_previews_and_require_membership` |
| 能力包 | 取消选宿主不加载共享包。升级预览保留原生来源。 | `cap_skills.rs` · `pack_menu_escape_never_loads_shared_packs`, `pack_menu_matches_native_local_source_including_file_url_and_suffix` |
| 插件回退 | 市场未核实或记录重复时不展示卸载。缓存候选不唯一时不推断版本。 | `terminal_props.rs` · `prop_unverified_markets_and_duplicate_plugin_ids_never_offer_removal` / `plugins_markets.rs` · `prop_config_fallback_preserves_the_selected_home_and_cache_version` |
| Node | 保留原配置层，最后一次查询后复核，保留其他请求。 | `mise_node.rs` · `neutral_config_identity_wins_over_project_spelling`, `unuse_rechecks_aliases_and_neighbors_after_last_current_query` |
| 输出 | 打印的命令能还原参数。失败的 JSON 查询不混入原生片段。 | `prop.rs` · `prop_printable_shell_args_restore_original_utf8_bytes` / `config.rs` · `final_printed_command_roundtrips_the_same_argv_as_json_and_handoff`, `failed_queries_do_not_write_native_fragments_to_json` |
| 共享技能 | 最后查询后核对所选路径。无关成员独立处理。逐项验证明确选择的成员。 | `cap_skills.rs` · `project_upgrade_rechecks_selected_worktree_after_picker`, `gh_install_proves_member_source_and_destination`, `shared_install_requires_each_requested_member_in_the_selected_source`, `targeted_changes_preserve_unreadable_unrelated_managed_skills` |
| 宿主包 | 用有效时间戳验证刷新前后冲突。原成员必须全部保留。 | `hosted_pack.rs` · `valid_host_timestamps_exercise_uniqueness_before_and_after_refresh`, `refresh_preserves_each_previously_owned_member_and_accepts_additions` |
| 插件 | 交付前保持选中的 Codex 根、市场与插件来源，保留部分结果和诊断。 | `plugins_markets.rs` · `prop_codex_dock_pins_both_market_and_plugin`, `prop_partial_market_list_keeps_local_codex_rows_and_diagnostics` |
| 诊断 | 无效项目或宿主字段不能显示为正常。写入语言偏好时保留其他 TOML 内容。 | `cap_skills.rs` · `explicit_invalid_project_never_cleans_only_the_home`, `wrong_host_field_types_are_not_default_values` / `cli.rs` · `lang_replaces_only_the_top_level_toml_value` |
| CI | 按事件基线检查。缺历史时停止，首次推送逐段核对第一父链。 | `tools/tests/test_check_test_guard.py` |

| 编号 | 不变量 | 对应测试 | 状态 |
| --- | --- | --- | --- |
| B1.1–B1.3 | JSON 解析深度 ≤ 128、无重复键、严格 RFC 8259 数字与 `\u` 转义（基于 `serde_json` 严格封装） | `prop.rs`：`prop_json_strict_rfc8259_bounded_depth_and_unique_keys` | 已修 |
| B2.1 | 终端输出中和 C0/C1 控制符、BiDi 与行分隔符，且幂等 | `prop.rs`：`prop_output_sanitize_neutralizes_controls_c1_bidi_linebreaks_and_is_idempotent` | 已修 |
| B3.1、B4.6 | shell 引号往返保真，空参数不消失 | `prop.rs`：`prop_util_quote_handles_empty_spaces_metachars_and_roundtrips` | 已修 |
| B3.2 | 词法归一化保留相对路径前导 `..` 且幂等 | `prop.rs`：`prop_chezmoi_lexical_normalization_preserves_leading_parent_semantics` | 已修 |
| B3.3–B3.5、A1–A5 | chezmoi 源控制文件、`.tmpl` 大小写、路径换行与配置安全检查 | `prop.rs`：`prop_chezmoi_path_ok_and_scan_source_invariants`；`config.rs` | 已修 |
| B4.1–B4.5 | mise `dynamic_reason`、多版本请求、`resolve` 与 `uninstall_plan` | `prop.rs`：`prop_mise_dynamic_reason_catches_all_toml10_forms_and_resolve_rejects_empty_project`, `prop_mise_node_requests_and_uninstall_plan_invariants`；`mise_node.rs` | 已修 |
| B5.1 | 列表显示的 `--scope` 可原样复用 | `hosted_pack.rs`：`hosted_pack_aliases_exact_scope_and_skill_host_rejection` | 已修 |
| B6.1–B6.6 | 透传参数拒绝选项注入与控制字符；来源匹配不越界；`vercel_name` 幂等 | `prop.rs`：`prop_skill_sources_names_and_flag_injection_invariants`、`prop_vercel_name_equals_skill_dest_safe_bounded_and_idempotent` | 已修 |
| B7.1–B7.2 | 插件 ID 拒绝 `.`/`..` 并接受合法样例；`codex_plugin` 真实 TOML 解析且不含 `.cursor-plugin` | `prop.rs`：`prop_dispatch_scalar_and_plugin_id_reject_adversarial_and_accept_valid`、`prop_codex_local_checkouts_and_corresponds_skill_md` | 已修 |
| 插件记录 | 市场与 ID 同时匹配，状态字段必须是布尔值。 | `prop_codex_records_require_consistent_market_and_typed_state` | 已覆盖 |
| B8.1–B8.4 | npm `@scope/` 跳过点文件与普通文件、pnpm scoped YAML、`brew.env` 键裁剪与 `safe_key` | `prop.rs`：`prop_native_app_specs_settings_safe_key_npm_names_pnpm_shim_and_brew_env`；`native_app/tests.rs` | 已修 |
| A6–A11 | 内置 Agent 目录拒绝越界与碰撞；`resolve` 与项目边界 | `prop.rs`：`prop_builtin_agent_catalog_rejects_traversal_and_collisions`；`mise_node.rs` | 已修 |
| B9.1–B9.3 | 折行推进、无字节丢失、首字素可容纳时不越宽、能力包列对齐不重复根目录 | `prop.rs` + `presentation.rs`：`prop_soft_wrap_is_lossless_and_stops_at_the_requested_page`、`prop_aligned_members_hoists_root_and_aligns_within_budget` | 已修 |
| B11.1–B11.3 | 帮助默认英文且子命令完整本地化为简体中文、七领域扁平对齐、零未使用死词条 | `unit/help.rs`：`every_command_including_builtin_help_is_localized_in_chinese_and_defaults_to_english`、`root_index_is_flat_seven_domains_aligned_by_display_width`；`unit/i18n.rs` | 已修 |
| B12.1 | `path_chain` 拒绝越过缺失中间目录的 `..` 与符号链接 | `prop.rs`：`prop_dispatch_path_chain_blocks_traversal_past_missing_ancestors_and_symlinks` | 已修 |
| A30–A33 | 选择器模糊筛选保留已标记项；`fuzzy_score` 保持前缀命中 ⊆ 模糊命中 | `unit/picker.rs`：`prop_picker_filter_preserves_marked_indices_across_key_sequences`；`prop.rs` · `prop_util_fuzzy_score_prefix_subset_and_subsequence` | 已修 |
| 直达与交互动作 | 目录只有受管时才可收回或解除管理。 | `prop_config_directory_actions_match_direct_previews_and_require_membership` | 已覆盖 |
| CE-A1、CE-A2 | `CODEX_HOME`/`GROK_HOME`、私有 `~/.codex/skills` 与符号链接技能只读发现；移除脆弱写计划 | `prop.rs`：`prop_skill_invocation_frontmatter_and_six_agent_configs`；`cap_skills.rs` | 已修 |
| CE-B1、CE-B2 | 只读查询拦截 `modify_*`、`.chezmoitemplates`、`encrypted_*`、`textconv` 与 `diff.command` | `config.rs`：`ce_b1_*`、`control_templates_hooks_and_diff_command_stop_before_native_query` | 已修 |
| CE-B3、CE-B8、CE-B9 | 裸文件名不泄漏根外符号链接；`status` 传 `--exclude=none`；`pick` 失败返回非零退出码 | `config.rs`：`ce_b3_*`、`ce_b9_*`、`single_file_apply_*` | 已修 |
| CE-C1–CE-C3 | 拒绝全局配置链接到系统配置，保持管理器选择，识别动态 TOML 钩子。 | `mise_node.rs` · `ce_c1_*`、`ce_c3_*` 与 `native_apps.rs` · `ce_c2_*` | 已修复 |
| 技能路径 | 按 Vercel 名称和 `XDG_STATE_HOME` 定位，锁记录冲突时保留其他宿主。 | `prop.rs`、`cap_skills.rs`、`hosted_pack.rs` | 已覆盖 |
| CE-E1 | Brew 审计 `HOMEBREW_XDG_CONFIG_HOME` 重定向并从子进程剥离父进程 `HOMEBREW_PREFIX`、不泄漏环境噪声 | `native_apps.rs`：`ce_e1_brew_env_xdg_redirect_*`、`ce_e1_homebrew_deliver_strips_inherited_prefix_*` | 已修 |
| CE-F1–CE-F6 | `fit("\t中文", 3)` 不 panic；CLI 错误与无终端输出经 `output::sanitize`；`SIGINT` 等待读回；`shims` 规范路径拦截 | `unit/presentation.rs`、`unit/operation.rs`、`cli.rs`、`dispatch/tests.rs` | 已修 |
| UI-1–UI-3 | 主菜单循环（Esc 返回、`q` 退出）；`[--preview]` 加括号；七领域扁平 CLI、短别名与退役命令以退出码 2 拒绝 | `cli.rs`：`short_aliases_and_clean_subcommands_work_offline`、`retired_and_invalid_commands_exit_before_touching_native_tools` | 已修 |
| HC-1 | `mo skill doctor --fix` 查询 `chezmoi managed --include=symlinks,files` 保护受管软链，并在 `chezmoi` 查询失败时 fail-closed | `cap_skills.rs`：`doctor_skips_chezmoi_managed_symlinks_and_fails_closed_on_chezmoi_error` | 已修 |
