[English](../../design/claude-code-instances.md) | 简体中文

# Claude Code 实例与配置范围

本机 Claude Code 仅使用单一官方配置目录 `~/.claude`，底层由 mise 托管 `aqua:anthropics/claude-code` 安装。`mo` 不再支持多自定义 Claude 配置目录（`~/.claude-*` 与 `claudectl`）。

## 一份安装与官方范围

Claude Code 通过 mise（`aqua:anthropics/claude-code`）安装，设置、技能和插件全部位于官方 `~/.claude` 目录：

- `app`：Claude Code 作为一个 mise 安装对象展示。
- `agent`：Claude Code 作为独立终端 Agent 行（`claude`）展示，可直接进入插件、市场与 `~/.claude/settings.json` 管理。
- `config`：按精确的 chezmoi 文件成员列出目标路径，`~/.claude/settings.json` 受管时单独成行。
- `plugin` / `market`：通过 `--host claude` 操作 `~/.claude`（`mo plugin ls` 与 `mo market ls` 非交互时默认汇总 Claude Code 与 Codex）。任何指向自定义 `.claude-*` 目录的请求都会在启动原生命令前拒绝。

## 技能与插件

官方 Claude Code（`~/.claude`）不扫描 `~/.agents/skills`。面向 Claude 显式安装的技能位于 `~/.claude/skills/`，可在 `~/.claude/settings.json` 中通过官方 `skillOverrides` 管理调用方式；`~/.claude/skills/` 下的悬空软链可用 `mo skill doctor [--fix]` 诊断与清理。

插件与市场的只读查询直接读取 `~/.claude/settings.json`、`~/.claude/plugins/installed_plugins.json` 与 `~/.claude/plugins/known_marketplaces.json`，不调用 `mise` 或 `claude`。插件写操作通过 `claude plugin` 并显式指定 `--layer user|project|local` 执行。完整约定见 [技能与插件](skills-and-plugins.md)。

## 升级、固定版本与回滚

用 mise 查看、升级和固定（pin）共享二进制。固定前核对实际 mise 配置文件受 chezmoi 管理且定点 diff 退出 0、无差异；pin 成功、同一文件仍受管且有可收回差异时，mo 提示可单独执行的 `re-add`。

手工原生命令（mo 的实际调用以预览为准）：

```bash
mise latest aqua:anthropics/claude-code
mise use --global --pin aqua:anthropics/claude-code@<version>
mise upgrade --global aqua:anthropics/claude-code
chezmoi edit ~/.claude/settings.json
chezmoi apply ~/.claude/settings.json
```

[产品方案](native-first-rebuild.md) · [界面与交互](interaction.md) · [技能与插件](skills-and-plugins.md) · [原生命令参考](../development/native-tools.md#claude-code)
