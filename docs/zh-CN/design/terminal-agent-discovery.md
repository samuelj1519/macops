[English](../../design/terminal-agent-discovery.md) | 简体中文

# 本机终端 Agent 发现

`mo agent` 首页按应用列出终端 Agent，详情显示安装版本、入口路径和宿主功能。Claude Code 详情可进入配置目录列表，每个目录是一套 Claude Code 的设置与插件，例如 `~/.claude-kimi`。独立的 Kimi 和 MiMo 各占应用行。

## 识别依据

| 可观察到的事实 | 列表显示 |
| --- | --- |
| mise 安装目录下有该工具的版本目录和可执行文件 | 「已安装」、版本、管理器和实际路径；多个版本在详情逐个列出 |
| PATH 上的可执行文件能对上安装记录 | 标出「当前入口」，详情保留 PATH 路径和实际路径 |
| PATH 只有 shim 或启动脚本，无法验证最终程序 | 「入口可见」和路径，版本显示 `—`；不从 shim 推断生效版本 |
| 只有 mise 声明，或路径已失效 | 「配置已声明」或「入口失效」，不计入已安装数量 |

安装事实直接读取 mise 安装目录；需要时以 `mise --no-config ls --installed --json` 核对完整版本和路径。指向同一物理程序的符号链接合并展示。浏览只检查文件和元数据，不运行候选的 `--version`，也不解析脚本的控制流。

## 内置工具

| 名称 | 安装标识 | 入口 |
| --- | --- | --- |
| Claude Code | `aqua:anthropics/claude-code` | `claude`，详情关联各套配置 |
| Codex | `aqua:openai/codex` | `codex`，详情提供本地插件和本地市场 |
| Grok | `http:grok` | `grok`（安装目录为 `http-grok`） |
| agy (Antigravity CLI) | `github:google-antigravity/antigravity-cli` | `agy` |
| Kimi、MiMo、dsh | `http:kimi`、`http:mimo`、`npm:@deepseek-ai/dsh` | `kimi`、`mimo`、`dsh` |
| ZCode | 本机 `~/.local/bin/zcode` 启动脚本 | `zcode` |

名称、入口、原生标识和技能宿主声明维护在 [内置 Agent 目录](../../../crates/app/catalog/agents.json)，随 mo 发布。

已核实的 mise 安装提供「升级（按全局配置）」和「卸载一个安装版本」：升级用 `mise upgrade --global <标识>`，卸载用 `mise --no-config uninstall <标识>@<完整版本>` 并保留配置请求。只在 PATH 上发现的入口仅供查看。插件和市场入口见 [技能与插件](skills-and-plugins.md#插件)。mo 只维护终端 Agent，不读取 Cursor 桌面的目录。

## 添加本机工具

创建 `~/.config/mo/agents.json`；`XDG_CONFIG_HOME` 是绝对路径时使用该目录下的 `mo/agents.json`。重新运行 `mo agent` 后生效。

```json
{
  "schema_version": 1,
  "agents": [
    { "name": "My Agent", "executable": "my-agent", "mise_id": "http:my-agent" }
  ]
}
```

- `name` 是列表名称；`executable` 是 PATH 中的文件名，由英文字母、数字、点、下划线和连字符组成，不以连字符开头。
- `mise_id` 可选，取自 mise 的原生工具标识；填写后 mo 核对该版本内的可执行文件再显示已安装版本。
- 条目至少有一项发现依据才会显示。可执行文件名和 `mise_id` 不得与内置或已接受的条目重复（忽略大小写）。
- 文件可以是普通文件或指向普通文件的符号链接，上限 1 MiB。无效文件不影响内置工具，其他合法条目照常显示，诊断写入标准错误。

用户条目只供查看，浏览和搜索不会运行这些程序；升级、卸载和宿主操作只由内置条目和原生适配器提供。

## 验收场景

- Kimi 和 MiMo 有真实安装、多个版本和 mise shim：显示实际版本，不把 shim 当前版本猜成最新。
- ZCode 只有脚本：显示入口路径，版本未知，脚本不被执行。
- 同时有独立 Kimi 和 `claude-kimi`：两行可区分，`mo agent show claude-kimi` 和旧输入 `mo agent show kimi` 指向同一配置。
- 用户条目增删改前后运行列表：错误配置、冲突、越界链接和不支持的动作不产生启动或写入，内置条目仍可查询。
