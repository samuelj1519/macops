[English](../../development/native-first-rebuild-plan.md) | 简体中文

# mo 整体实施计划

本页记录 `v0.1.0` 当前基线、已定决定、阶段完成情况、防膨胀预算与已知限制，按 DevNorm 4.0.0 维护。产品行为见[产品方案](../design/native-first-rebuild.md)，原生调用与写入边界见[原生工具优先](../design/architecture.md#原生工具优先)和[原生命令参考](native-tools.md)，验收口径见[复核与验收标准](verification.md#开发复核与验收标准)。

## 当前基线

当前版本为 **v0.1.0**，已完成 Phase 0–4 全链路重构、独立审查闭环、运行时国际化（英文默认、简体中文可配）与本地全量门禁验证。

| 项目 | v0.1.0 实测基线 | 相对 v0.8.0（`32ea7ba`） |
| --- | --- | --- |
| 生产代码规模（`crates/app/src`，不含模块测试文件） | 38 个文件，约 **12.5k 行**（含 `i18n.rs`、`skill/doctor.rs` 与 7 领域模块；单文件全部 ≤ 600 行） | 相对 v0.8.0 删减约 45%（原 22,661 生产行 / 23,704 总行） |
| 依赖图（`Cargo.lock`） | `clap`、`crossterm`、`nix`、`serde`、`serde_json`、`signal-hook`、`toml`、`unicode-width`、`unicode-segmentation`；共 **59 个 crate**，零 `ratatui`、零双 `syn` | 减少 46 个 crate（-43.8%），移除全部 9 套手写解析器 |
| 构建与体积 | `[profile.release]` 启用 `opt-level = "z"`、`lto`、`strip`、`panic = "abort"`；release 二进制约 **1.20 MB** | 体积缩减 66.4%（原 3.74 MB） |
| 只读性能 | Homebrew / npm / pnpm / mise / 技能锁与前 4KB frontmatter 直读 + `std::thread::scope` 并发；纯 Rust `worktree()` 无 `git` 子进程 | Homebrew / npm 列表降至 0 子进程、毫秒级响应 |
| 运行时国际化 | `crates/app/src/i18n.rs` + `crates/app/locales/{en,zh-CN}.toml`，默认英文，按 `--lang` > `MO_LANG` > `~/.config/macops/config.toml`（可通过 `mo lang <en|zh>` 配置）> 默认英文解析 | 新增零额外外部依赖的轻量双语运行时与双语文档镜像 |
| 测试与形式化校验 | `just ci` 全量通过（单元/属性/状态机/离线契约、`tests/unit/i18n.rs` 双向键与占位符守卫，加 `tools/check_health.py`、公开源码、文档链接与工具脚本测试）；17 组真实随机 `ddmin` 收缩属性测试，零变异逃逸；3 个非重言式穷举模型共 13 项负对照 | 补齐 `A26`、`CE-A1..F3`、双向 `i18n` 与 doctor/chezmoi 守卫及 10 项变异逃逸修复 |
| 独立复核 | 独立审查会话实测 `./target/release/macops` 并完成 `CE-E1` 残余环境透传闭环与 PTY 烟测 | 12 个 P1 反例与 3 处界面不符全部归零 |

仍待宿主机实机验收与外部配置的事项：

- 远程 CI 与 GitHub Release 发布流程待按需触发。
- `just native` 与跨工具同起点实机对照（`chezmoi` / `mise` / `brew` / `claude` / `codex` / PTY）。

已知限制（仍有效）：

- Vercel 原生 `update` 可能为同一技能新增其他宿主的链接或副本，`mo` 只显示原生命令与范围说明。
- Codex 原配置根查询可能报 `Operation not permitted`，此时本地市场只读，写操作仍用原配置根。
- Homebrew 多包前缀上的清理由 Homebrew 决定，验收对照同一原生命令的效果。
- 不提供 Node 版本切换，`unuse` 只移除当前项目的版本请求。
- 真实 `chezmoi v2.73.3` 在无终端 `forget` 时遇 EOF 会循环输出提示，真机测试需设置超时。

## 已定决定

以下 7 项已获批准并落地为现行规则：

1. **依赖**：使用 `serde`、`serde_json`、`toml`、`unicode-width`、`unicode-segmentation`；彻底移除 `ratatui`，终端界面采用 `crossterm` 内联渲染器并处理 `Event::Resize`；不用 tokio，并发使用 `std::thread::scope`。
2. **防御外壳瘦身**：移除只读查询的 `sandbox-exec`、`/usr/bin/openssl` 哈希、全字段 inode/ctime 启动前比对以及全部 `MO_*` 生产测试钩子；只读查询零缓存直读原生元数据文件，启动前只核对键唯一、路径未越界与目标类型未变。
3. **写安全红线全部保留**：单文件 `chezmoi apply`、对象键唯一、无参数注入、写前预览与原生终端交接、不默认 `--no-tty` / `--yes` / `--force`、不碰 `~/.local/state/macops`、Claude 不扫 `~/.agents`、不读 `~/.cursor`、`unuse`/`uninstall` 分离、统一退出码。
4. **范围收窄**：`skill/invocation.rs` 保持纯只读宿主配置路径与矩阵展示并合入 `mo skill show`（编辑走 `mo config edit` + 单文件 `apply`），见[宿主技能配置路径](../design/skills-and-plugins.md#宿主技能配置路径)；CLI 移除 `recommend`，由 [mo 专用 Skill](../../../skills/mo/SKILL.md) 承担。
5. **界面与交互**：扁平七领域 CLI（`app`、`agent`、`skill`、`pack`、`plugin`、`market`、`config`）加 `lang [en|zh]`，支持高频短别名（`ls`/`add`/`update`/`rm`）；仅管理单一官方 `~/.claude`；`/` 模糊匹配；主菜单循环（子入口 Esc 返回，根层 `q` 退出）；动作坞「预览即焦点」；能力包成员顶部提炼根目录 + 下方列对齐；写成功且已核验自动返回浏览；`--json` 与 `--format tsv`；`NO_COLOR` 非空生效。
6. **运行时国际化与双语文档**：运行时通过 `crates/app/src/i18n.rs` 加载内嵌 `crates/app/locales/{en,zh-CN}.toml`，默认英文，支持通过 `--lang`、`MO_LANG`、`~/.config/macops/config.toml` 及 `mo lang <en|zh>` 切换 `zh-CN`，由 `crates/app/tests/unit/i18n.rs` 保证双语键集合与占位符严格一致。文档默认提供英文版并在 `docs/zh-CN/` 维护一一对应的简体中文镜像。
7. **防膨胀治理**：按[防膨胀预算](#防膨胀预算)控制规模；TLA+ 模型冻结，教训见[模型冻结与漂移教训](invariants-and-proofs.md#模型冻结与漂移教训)；每个缺陷与安全红线由真属性测试或契约测试保护，见[缺陷与属性测试映射](invariants-and-proofs.md#缺陷与属性测试映射)。

## 实施顺序

| 阶段 | 内容 | 状态 |
| --- | --- | --- |
| Phase 0 文档与构建收敛 | 裁剪文档至每种语言 < 120 KB，移除 `ratatui`，引入 `serde`/`toml`，配置 `[profile.release]` | 已完成 |
| Phase 1 止血修复与真属性测试 | 修复全部 12 个 P1、CE-F1..F7 与 3 处界面不符；恢复 `A26`；升级 `ddmin` 收缩器并消灭 10 项变异逃逸与重言式证明 | 已完成 |
| Phase 2 依赖与解析器瘦身 | 删除 `json.rs`、`guide.rs`、`recommend.rs` 及手写解析器，全仓切换 `serde_json` / `toml` | 已完成 |
| Phase 3 统一引擎与直读提速 | 抽出 `util` / `object` / `dispatch` / `terminal`，移除防御外壳与 `MO_*` 钩子，生产代码删减 > 53%，只读查询切换直读与并发 | 已完成 |
| Phase 4 界面重设计与独立复核 | 落地零 `ratatui` 交互界面、快捷入口、动作坞、矩阵与能力包列对齐，完成运行时 i18n 与双语文档镜像，通过独立审查与全量离线门禁 | 已完成 |

真实入口场景与红线契约验收见[安全红线契约](verification.md#安全红线契约)和[真实入口场景](verification.md#真实入口场景)。

## 防膨胀预算

| 项目 | 上限 | 执行方式 |
| --- | --- | --- |
| 生产代码 `crates/app/src` | ≤ 13,000 行（含 i18n 与 7 领域模块，当前约 12.5k 行） | 由 `tools/check_health.py`（`dn health run`）自动检查 |
| 单个源码文件 | ≤ 600 行 | 由 `tools/check_health.py` 强制门禁，超出须拆分 |
| TLA+ 模型 | 冻结 | 不新增模型，不扩展现有模型 |
| `docs/` Markdown（不含冻结的 `docs/development/models/`） | 每种语言 < 120 KB | 英文与 `docs/zh-CN/` 分别计预算；只写现行约定，不保留逐步历史 |
| 依赖 | 已定决定所列 | 新增依赖须单独批准并通过 `cargo-deny` |

## 待修缺陷

v0.8.0 审计记录的全部 12 个 P1 反例（`CE-A1..E1`）、3 个崩溃/注入缺陷（`CE-F1..F3`）与 3 处界面不符（`UI-1..UI-3`）均已在 v0.1.0 修复并落地回归保护，具体测试映射见[缺陷与属性测试映射](invariants-and-proofs.md#缺陷与属性测试映射)。
