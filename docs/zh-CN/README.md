[English](../README.md) | 简体中文

# mo 项目文档

本目录维护 `macops`（`mo` v0.2.0）的现行产品约定、架构边界、原生工具参考和开发验收标准。

## 快速入口

- 首次了解安装与日常用法：先读仓库根目录 [README.zh-CN.md](../../README.zh-CN.md)。
- 为 AI Agent 提供只读查询与建议指引：见 [mo 专用 Skill](../../skills/mo/SKILL.md) 与 [命令参考](../../skills/mo/references/commands.md)。
- 查看当前基线、已定规则与已知限制：见 [当前基线](development/native-first-rebuild-plan.md#当前基线)。

## 产品与设计

- [产品方案](design/native-first-rebuild.md)：产品定位、功能范围、配置主线和开发边界。
- [界面与交互](design/interaction.md)：共用命令形状、对象指定、筛选、语言切换、预览与原生交付、输出格式和退出码。
- [终端视觉与交互](design/terminal-ui.md)：无 `ratatui` 内联渲染、导航、动作坞、能力包列对齐、操作记录、色彩与宽度。
- [技术架构](design/architecture.md)介绍原生工具优先、对象身份、共用流程、写前检查、本地化与依赖约定。
- [技能与插件](design/skills-and-plugins.md)介绍技能共享目录、宿主能力包、Codex 插件与市场，以及宿主设置的只读对照。
- [终端 Agent 发现](design/terminal-agent-discovery.md)：内置与用户目录条目的识别和展示规则。

## 开发与验证

- [实施计划](development/native-first-rebuild-plan.md)区分 `dbf8597` 基线、目标变更、评审范围与实施顺序。
- [决策与验收用例](development/decision-tests.md)列出各项变更的独立预期、反例和验法。
- [复核与验收](development/verification.md#开发复核与验收标准)：角色分工、Cargo 检查门禁、12 条安全红线契约和真实宿主场景。
- [不变量与属性测试](development/invariants-and-proofs.md)：模型冻结与漂移教训、纯逻辑证明和历史缺陷到测试的映射。
- [原生命令参考](development/native-tools.md)：各原生工具的直读元数据位置、写命令和读回方式。
- [形式化模型](../development/models/README.md)：已冻结的 TLA+ 模型与验证记录（仅供复核参考）。
- [DevNorm 4.0.0 使用记录](development/devnorm-4-feedback.md)：仍可执行的流程改进建议。
