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
| Grok | `http:grok`（兼容 `grok`、`aqua:x.ai/cli/grok`） | `grok` |
| agy (Antigravity CLI) | `github:google-antigravity/antigravity-cli`（兼容 `aqua:google-antigravity/antigravity-cli`） | `agy` |
| Kimi | `http:kimi`（兼容 `npm:@moonshot-ai/kimi-code`） | `kimi` |
| MiMo | `http:mimo`（兼容 `github:XiaomiMiMo/MiMo-Code`） | `mimo` |
| dsh | `npm:@deepseek-ai/dsh` | `dsh` |
| omp (Oh My Pi) | `github:can1357/oh-my-pi` | `omp` |

名称、入口、原生标识、备选 mise 后端（`mise_alternates`）和技能宿主声明维护在 [内置 Agent 目录](../../../crates/app/catalog/agents.json)，随 mo 发布。mo 也会直接只读读取各安装目录的 `.mise.backend.toml`（`short` / `full`），在不调用 `mise` 的前提下自动识别官方短名与备选后端。

对已核实的内置 mise 安装，升级默认运行 `mise upgrade --global <标识>`；传入 `--bump`（或在详情动作坞按 `b`）时运行 `mise upgrade --global --bump <标识>`，用于跨固定版本或版本范围升至新版并同步更新 mise 全局配置。同一 Agent 存在多个已安装的 mise 后端时，交互模式提示选择，无终端模式以退出码 `3` 列出可直接重跑的 `--manager mise --id <标识> --scope global` 参数。卸载运行 `mise --no-config uninstall <标识>@<完整版本>`，保留配置请求。只在 `PATH` 上发现的入口不提供升级或卸载。Codex 插件和市场入口见[技能与插件](skills-and-plugins.md#插件)。mo 只维护终端 Agent，不读取 Cursor 桌面的目录。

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
- 仅有启动脚本的用户登记 Agent：显示入口路径，版本未知，脚本不被执行。
- `mo agent show` 缺少目标时返回用法错误。未知名称不会选中其他应用。
- 用户条目增删改前后运行列表：错误配置、冲突、越界链接和不支持的动作不产生启动或写入，内置条目仍可查询。

## app 与 agent 目标选择方案（待实现）

本节是 `dbf8597` 之后的 S3 设计。该基线的 `mo app show codex` 可能把 Homebrew 安装与自身启动器算成两个目标。名称为 Codex 但实际缺席的登记项也可能让升级出现歧义。以下规则用于已有目标。首次安装按[原生包说明符和范围](../development/native-tools.md)处理。

### 发现依据与归属

`agent` 查询内置目录、用户登记、启动器及相关 mise 安装。只有已核实的内置 mise 安装能通过 `agent` 变更。`app` 还查询原生软件包。例如，`agent` 只看到启动器的那份安装，可能由 Homebrew 管理。从发现阶段就按显式管理器和范围限制查询。只有 mise 支持的 `unuse` 无需查询 npm。

适配器提供原生对象键、版本、安装路径与启动器归属依据。共用解析逻辑保留匹配原因，区分已确认存在、已确认缺席、查询不完整。对登记的 mise 工具，将 `mise --no-config ls --installed --json` 返回的 `install_path` 与解析后的安装根、版本目录和可执行文件核对。数据根的等价路径写法须得到相同结果，保留原路径用于展示。

### 选择规则

先限定入口、动作和显式筛选条件。确认身份后再判断写入资格。

| 条件 | 决策与恢复 |
| --- | --- |
| 精确原生 ID | 先匹配完整 ID，再按动作支持的格式解析版本后缀。保留 `npm:@deepseek-ai/dsh`。npm 包名精确命中时优先于内置别名。登记的精确 `mise_id` 即使缺席也保留只读含义。`app` 保留与之竞争的原生包供显式选择。 |
| 普通登记名称或可执行文件名 | 有安装或可见启动器时，登记项才参与竞争。确认缺席的别名不增加候选。可见登记没有 mise ID 时，`agent show --id <可执行文件名>` 可将它与另一项的显示名区分开。 |
| 启动器与软件包 | 仅在有归属证据时合并，例如启动器指向已核实的 Homebrew 版本目录下的 `bin` 程序或 npm 包的 `bin` 声明目标。独立安装与独立启动器分别保留。同名不能证明归属。只有启动器时无法确定版本，也不提供写动作。 |
| 查询不完整 | 显示已核实的事实和相关诊断。缺失证据可能改变唯一性时拒绝写入，提示缩小范围或重新查询。不能推断目标缺席。无关失败不阻断操作。单独查询仅靠 PATH 发现的用户登记 Agent 无需查询 mise。 |
| 指定版本 | 按完整版本筛选后再判断匹配数。其他版本或仅有的启动器都不能满足查询。指定版本的升级请求不得扩大到全局升级。 |
| 同级候选有多项 | 有终端时提供选择，取消则零写入。无终端时退出 3，列出可重跑的管理器、ID 和范围参数，或只读的 `agent show` 命令。不得通过删除只读候选选出可写项。 |

两个入口卸载 mise Agent 前都须明确选择版本。多版本时列出各完整 ID 供选择，无终端则退出 3。仅有一个版本也须明确选择。同版本的多个路径无法区分时拒绝执行。`action_targets` 给出的全局升级 ID 和精确卸载 ID 应能重现对应预览。

两个入口把选定的 mise 对象键交给同一适配器。最后一次查询后复核唯一性、范围和类型。发生偏移则退出 4，刷新后重新选择。写入一次后重读选定安装和各版本，保留原生状态并遵守[读回规则](interaction.md)。缺少 mise 时无法交付（退出 6），已核实的竞争安装仍须可见。

### 验收对照

- 为同一份 Homebrew Codex 或 npm Kimi 安装添加启动器，`app show` 仍只匹配一个包。为 Homebrew Codex 增加独立的 mise 安装，短名称须触发选择。
- 已有一份 mise Codex，另以 Codex 为显示名登记一个不存在的程序。按短名升级的预览保持不变。让该别名指向可见的独立入口，须消除歧义后才能继续。把登记的 `mise_id` 设为 `codex`，验证写入不会落到内置别名上。
- 保留两个版本，选择其中一个卸载，核对另一个版本及配置请求仍在。指定的版本无效或无法核实时，不得改选相邻版本。
