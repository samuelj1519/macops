# Agent instructions

按 DevNorm 4.0.0 和 [项目文档](docs/zh-CN/README.md)（英文主版见 [docs/README.md](docs/README.md)）开发，以 `docs/` 的现行产品约定为准。改入口前读 [界面与交互](docs/zh-CN/design/interaction.md)。安排工作前核对 [当前基线和实施顺序](docs/zh-CN/development/native-first-rebuild-plan.md#当前基线)。提交候选验收前读 [复核与验收标准](docs/zh-CN/development/verification.md#开发复核与验收标准)。保留已有工作和归档边界。

已定边界（不要在实现时改回旧做法）：

- 不自建安装库或清单，不复制原生载荷，不直接改写原生配置，也不读、不写旧的 `~/.local/state/macops` 状态目录。
- 对象键是共用结构（管理器、原生标识、范围），不要做成各入口私有键。配置用目标路径指定，默认是家目录路径，范围以 chezmoi 的实际 `destDir` 为准。
- 技能默认装到用户级或项目的 `.agents/skills`。显式选择宿主的整包操作按[宿主能力包](docs/zh-CN/design/skills-and-plugins.md#宿主能力包)限定一个原生落点。插件按宿主各装。
- `apply` 必须点到具体文件；无目标或全量 `apply` 不进入界面，也不在无终端路径下执行。
- 写操作先预览原生命令及其范围。有终端时把终端交给原命令，不要用假的确认框把原工具隔开，也不要把 `--no-tty` 当作适配器默认。无终端且参数齐全、无歧义时，打印预览后执行；只看不跑走预览路径。用户给出的目标只作为值传给原命令，不会被解析成选项。
- 只读查询直接读原生元数据文件，必要时才调用原生 CLI；不套 `sandbox-exec`，不做程序或目录哈希，生产代码不留 `MO_*` 测试钩子。写前只拒绝键不再唯一、路径越界和目标类型改变。解析用 `serde`、`serde_json`、`toml`，终端界面用 `crossterm`、`unicode-width`、`unicode-segmentation`，不用 `ratatui`。
- CLI 不含 `recommend`，推荐由 [mo 专用 Skill](skills/mo/SKILL.md) 承担。宿主技能调用配置只读展示路径，编辑走 `mo config edit` 和单文件 `apply`。
- 界面文案全部通过 `crates/app/src/i18n.rs` 与 `crates/app/locales/{en,zh-CN}.toml` 管理，默认英文（`en`），支持 `--lang` > `MO_LANG` > `~/.config/macops/config.toml`（仅存 UI 语言偏好，只读运行绝不自动创建；可用 `mo lang <en|zh>` 持久化）切换中文；生产 Rust 源码不得残留硬编码中文文案。文档保持英文主版与 `docs/zh-CN/`、`README.zh-CN.md` 同步镜像。
- 遵守[防膨胀预算](docs/zh-CN/development/native-first-rebuild-plan.md#防膨胀预算)：生产代码 ≤ 13,000 行（含运行时双语 i18n 与 7 领域模块），单文件 ≤ 600 行（由 `tools/check_health.py` 自动守护）；TLA+ 模型冻结，缺陷和红线由属性测试与契约测试保护。
- 会扫描 `~/.agents/skills` 的是 Codex、Grok、agy、ZCode，以及终端工具 dsh、Kimi、MiMo。官方 Claude Code（`~/.claude`）不扫描 `.agents`。不要让 Claude 入口去扫该目录。mo 仅管理官方 `~/.claude`，不维护多自定义 Claude profile，不维护 Cursor 桌面，也不读取 `~/.cursor`。
- 本轮处理本机和显式来源。原生查询的访问范围、技能动作的粒度和模型入口按目标版本核对。远程来源搜索留待后续。

开始一项设计或实现前，先核对该动作对应的原生命令或 API、作用范围，以及如何验证结果。由原生工具保管自己的记录，用 `mo` 把流程做一致。选择实现或审查改动时，遵循 [原生工具优先](docs/zh-CN/design/architecture.md#原生工具优先)。

编辑前先确认仓库、分支、已有改动、任务范围、授权和项目规范。保留其他人的工作，并遵循范围内的 AGENTS.md。若有 CONTRIBUTING.md，维护前先读。

DevNorm 门禁由 `.devnorm/config.json` 与 `dn gate <commit|push>` 驱动（离线且不依赖 `just`），本地 `pre-commit`/`pre-push` hooks 通过 `dn init` 安装；`justfile` 提供等价人工快捷入口：内循环 `just check`，完整门禁 `just ci`（含 `tools/check_health.py`、`tools/check_public_source.py` 与 `tools/tests`），依赖变更 `just deny`，本机真实宿主与 PTY 对照 `just native`（手动，不进隔离 CI）。保留现有测试和断言（CI 通过 `tools/check_test_guard.py` 守护 Rust/Python 测试不被削弱，`.sh` 脚本由 `tools/tests/test_install.py` 行为覆盖）；每修复一个缺陷须补充对应属性测试或契约回归，属性测试使用真实随机生成并能捕获变异（见[安全红线契约](docs/zh-CN/development/verification.md#安全红线契约)）。规格变化导致测试迁移时，先标明受影响的行为和替换保护。`config apply` 已按单文件边界验收。不要在只改文档的任务里改测试或代码。

工作区成员通过 `[lints] workspace = true` 继承根 `Cargo.toml` 的 lint 策略，共享外部依赖统一声明在根 `[workspace.dependencies]`；不得削弱 `[workspace.lints]` 或添加无 `reason = "..."` 的 `#[allow(...)]`。依赖、许可证白名单、安装、提交、集成、远程操作、发布和真实数据，都按该任务的授权执行。使用常规 hooks；降低质量门槛或改写历史须得到明确批准。

使用合成夹具和独立的源码、构建目录。验证实际编译并执行的产物。异步操作等到明确完成；结果未知时先查询，再决定是否重试。

非平凡改动使用新的、独立的审查会话。在任务或审查记录中记下决定、验证、失败和待检查项。运行日志和构建输出放到 Git 排除的产物目录。指南只写当前用法和约束。

每项任务结束后清理：删除系统临时目录中与本次相关的过期文件（macOS 上为 `/private/tmp`），过期的 `*-build` 和 `*-target` 子目录，以及编译残留；`artifacts/` 只在审查期间保留。
