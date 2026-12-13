[English](../../design/terminal-agent-discovery.md) | 简体中文

# 本机终端 Agent 发现

`mo agent ls` 列出终端 Agent。用 `mo agent show codex` 查看 Codex。交互详情显示在 `PATH` 找到的启动路径，以及每个已核实版本的可执行文件路径。脚本可读取 `mo agent show codex --json` 的 `launcher` 和 `installs` 字段。Codex 菜单还可打开插件和市场。

## 识别依据

| 可观察到的事实 | 列表显示 |
| --- | --- |
| mise 安装目录中有已核实的可执行文件 | 已安装的版本和管理器 |
| `PATH` 上的启动文件指向已核实的安装 | 当前入口和对应版本 |
| 只能核实 `PATH` 上的可执行文件 | 启动路径，版本显示 `—` |
| 只有配置声明、失效路径或 `shims`、`cmux-cli-shims` 下的入口 | 不列出 |

即使暂时找不到 mise 命令，也读取安装目录。已核实的外部 `mise link` 按一份安装计，忽略自动版本别名。浏览时不运行候选程序。用户登记的精确 `mise_id` 即使缺席也保留只读含义，不会转交给同名内置别名。多个管理器精确命中时，交互选择或指定 `--manager`。

## 内置工具

| 名称 | 安装标识 | 入口 |
| --- | --- | --- |
| Codex | `aqua:openai/codex` | `codex`，详情提供本地插件和本地市场 |
| Grok | `http:grok` | `grok`（安装目录为 `http-grok`） |
| agy (Antigravity CLI) | `github:google-antigravity/antigravity-cli` | `agy` |
| Kimi、MiMo、dsh | `http:kimi`、`http:mimo`、`npm:@deepseek-ai/dsh` | `kimi`、`mimo`、`dsh` |
| omp (Oh My Pi) | `github:can1357/oh-my-pi` | `omp` |
| ZCode | `zcode` | `PATH` 上的 `zcode` |

名称、入口、原生标识和技能宿主声明维护在 [内置 Agent 目录](../../../crates/app/catalog/agents.json)，随 mo 发布。

对已核实的内置 mise 安装，升级运行 `mise upgrade --global <标识>`。卸载运行 `mise --no-config uninstall <标识>@<完整版本>`，保留配置请求。只在 `PATH` 上发现的入口不提供升级或卸载。Codex 插件和市场入口见[技能与插件](skills-and-plugins.md#插件)。mo 只维护终端 Agent，不读取 Cursor 桌面的目录。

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
- `agents.json` 须为不超过 1 MiB 的普通文件。mo 拒绝符号链接。无效条目会产生诊断，内置工具和其他有效条目仍可查询。

用户条目只供查看，浏览和搜索不会运行这些程序。未填写 `mise_id` 时，用可执行文件名查询，例如 `mo agent show --id my-agent --json`。省略 `--manager`，返回的 `id` 为 `null`。

用 `mo app show --id http:my-agent@2.0.0 --manager mise --json` 查询已登记工具的特定版本。只返回精确匹配的安装记录。仅有启动路径无法证明指定版本已安装。

## 验收场景

- Kimi 和 MiMo 有真实安装、多个版本和 mise shim：显示实际版本，不把 shim 当前版本猜成最新。
- ZCode 只有脚本：显示入口路径，版本未知，脚本不被执行。
- `mo agent show` 缺少目标时返回用法错误。未知名称不会选中其他应用。
- 用户条目增删改前后运行列表：错误配置、冲突、越界链接和不支持的动作不产生启动或写入，内置条目仍可查询。
