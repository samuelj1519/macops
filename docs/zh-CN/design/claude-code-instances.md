[English](../../design/claude-code-instances.md) | 简体中文

# Claude Code 实例

本机 Claude Code 采用「一份安装 + 若干配置范围」。日常会话由 `claude-glm`、`claude-kimi`、`claude-mi`、`claude-zen` 和 `claudectl` 启动。mo 的 `agent` 入口查看配置范围并交付受支持的维护动作；钥匙串和启动注入由原启动工具负责。

## 一份安装与若干范围

各实例共用 mise 中的 `aqua:anthropics/claude-code` 二进制，用不同的 `CLAUDE_CONFIG_DIR`（如 `~/.claude-kimi`）隔离会话、插件和 `settings.json`。凭证由各配置中的官方 `apiKeyHelper` 指向 `claude-key-helper`，从钥匙串读取。

这些名称只是范围，不是独立安装。升级、固定版本和回滚只做一次，所有配置一起用上新二进制。改 `settings.json` 走 chezmoi，插件走带上配置目录的 `claude plugin`。

对象键沿用共用结构：安装是 `mise`、`aqua:anthropics/claude-code`、全局；某一套配置再加上配置目录。以后遇到「一份程序、多套配置」的工具使用同一个范围模型，只有一套配置时范围数量为 1。

## 三个入口，三条原生命令

同一份事实可从 `app`、`config` 和 `agent` 看到，底层仍是 mise、chezmoi 和 `claude plugin` 三条原生命令，不做包办的 Agent 适配器。

- `app`：Claude Code 是一个 mise 安装对象，可进入它的配置范围。
- `config`：按精确的 chezmoi 文件成员列出目标路径，各份 `settings.json` 受管时各占一行。
- `agent`：用配置全称（如 `claude-kimi`）选择实例，另列配置目录；插件动作转给该范围下的 `claude plugin`。

以家目录下的 `.claude-<名称>` 发现配置。配置全称保留 `claude-` 前缀并省略目录名前的点；`mo agent show claude-kimi` 与 `mo pack list --profile claude-kimi` 使用同一名称，旧短名 `kimi` 仍可输入，命中多份时用绝对目录指定。能力包入口把默认的 `~/.claude` 显示为 `claude`，也接受旧别名 `default`。终端工具 Kimi、MiMo 使用各自的应用名称和标识。

范围有两个来源，按配置目录的完整路径取并集：

- chezmoi 的实际目标清单中，该目录本身是成员或其下有受管成员。只有 `<目录>/settings.json` 本身受管时才把它列为配置文件。
- 该目录中实际有 `settings.json` 普通文件。空目录、名字相似的普通文件或名为 `settings.json` 的目录都不能独自建立证据。

范围行同时给出「目录或成员受管」「`settings.json` 是否受管」「`settings.json` 是否存在」，例如「已托管、尚未落地」或「本机已有、文件未托管」。查询失败的一列显示「待核验」及原因，保留另一侧已证实的行。新出现的配置无需登记。

先用无参数 `chezmoi target-path` 确定实际 `destDir`，再把受管目标与家目录对照。自定义目标根下的同名目录不会凭后缀与家目录合并。越出 `destDir` 的本机文件可以构成 Claude 范围，但不能传给带目标的 chezmoi 命令，见 [配置目标根约定](native-first-rebuild.md#配置)。

## 技能与插件

Claude Code（包括 `claude-kimi`、`claude-mi` 等配置范围）不扫描 `~/.agents/skills`。各套配置的 `skills/` 用链接或官方 `skillOverrides` 管理调用方式。插件走带上配置目录的 `claude plugin`，并明确 `user`、`project` 或 `local` 层；市场路径只登记在该套自己的 `plugins/marketplaces/`。完整约定见 [技能与插件](skills-and-plugins.md)。

## 升级、固定版本与回滚

用 mise 查看、升级和固定（pin）共享二进制。固定前核对实际 mise 配置文件受 chezmoi 管理且定点 diff 退出 0、无差异；pin 成功、同一文件仍受管且有可收回差异时，mo 提示可单独执行的 `re-add`。

手工原生命令（mo 的实际调用以预览为准）：

```bash
mise latest aqua:anthropics/claude-code
mise use --global --pin aqua:anthropics/claude-code@<version>
mise upgrade --global aqua:anthropics/claude-code
chezmoi edit ~/.<配置名>/settings.json
chezmoi apply ~/.<配置名>/settings.json
```

## 不进入 macops 的能力

以下能力留在 `claudectl`：钥匙串存取、启动时注入凭证、生成临时 `settings` 并传给 `--settings` 与 `--setting-sources project,local`、付费 `canary`。在验证「只靠官方 `apiKeyHelper`」能完全替代启动注入之前，不把这套启动逻辑拆进 macops。

`~/.local/state/claudectl` 仅供历史查阅，精简后的脚本不再写入，也不删除已有记录。

[产品方案](native-first-rebuild.md) · [界面与交互](interaction.md) · [技能与插件](skills-and-plugins.md) · [原生命令参考](../development/native-tools.md#claude-code)
