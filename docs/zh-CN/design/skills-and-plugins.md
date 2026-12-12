[English](../../design/skills-and-plugins.md) | 简体中文

# 技能与插件

技能默认装到用户级 `~/.agents/skills` 或项目的 `.agents/skills`，只装一份。显式选择宿主的整包操作只落到该宿主的一个原生技能根。插件按宿主各装。mo 调用原生工具并读回所选范围；同名时详情显示各份来源和位置，不合并、不删除。

| 原生来源 | 能力边界 |
| --- | --- |
| `gh skill`、Vercel Skills CLI | 各自解释来源和成员；写入以选定的共享根或宿主私有根为范围；来源不明的磁盘条目只显示可证实的状态 |
| Claude Code | 以配置目录、完整插件 ID 和 `user`、`project`、`local` 层定位；项目层绑定有效工作树 |
| Codex | 在已配置的本地市场内按完整插件 ID 执行 `add`、`remove`；候选和已安装分别读回 |

未确认粒度或范围时，详情只展示可证实的状态并说明原因。

## 技能

技能安装走 `npx skills` 或 `gh skill`。会扫描 `~/.agents/skills` 的是 Codex、Grok、agy、ZCode，以及终端工具 dsh、Kimi、MiMo，它们都读这一份。mo 不维护 Cursor 桌面，不读取 `~/.cursor`。

官方 Claude Code（`~/.claude`）不扫描 `.agents`。`~/.claude/skills/` 用链接或官方 `skillOverrides` 管理自动、仅手动（`user-invocable-only`）和关闭（`off`）；悬空软链可用 `mo skill doctor [--fix]` 诊断与清理（跳过 chezmoi 托管链接）。不要把 `skill-profiles.json` 当作控制面，也不要改 `.agents` 里的 `SKILL.md` 来开关调用方式：安装器更新或覆盖目录时，写在该文件里的字段通常会丢失。

显式项目目录无效时，`mo skill doctor --fix` 在清理前停止，家目录也保持原样。宿主设置的已知字段类型错误时标为待核验，其他宿主仍可查看。

`mo pack install OWNER/REPO` 把成员选择交给 Vercel CLI，`--scope user` 固定用户级范围。仓库外默认使用用户共享根。定点项目安装须指定 `--scope project` 和成员，默认走 GitHub CLI。`mo skill uninstall` / `mo pack uninstall` 默认传 `--agent codex`（传入 `--all-agents` 可改传 `--agent '*'`），并在写后回读发现仍存在时以非零退出码 fail-closed。

`mo skill upgrade` 用 `gh skill update` 更新 GitHub CLI 安装的技能；`mo pack upgrade` 更新同一来源的已装成员。对 Vercel 安装，普通入口显示来源、范围和宿主影响，终端中可选择交给 Vercel，脚本可显式使用 `mo pack native update`。

定点操作检查所选落点和同落点的竞争记录，已知无关的成员不阻断该操作。整包操作还要检查同一来源的全部已知落点。从原调用目录复核工作树，在选中的根目录执行。安装后逐项核对明确选择的成员、来源与实际路径。若由原生工具选择成员，只报告能确认的结果。

### Vercel 原生模式

`mo pack native` 使用 Vercel Skills CLI 1.10.1。原生操作可能变更多个宿主的目录，实际处理的成员和宿主以原生输出为准。

| 命令 | 行为 |
| --- | --- |
| `mo pack native add` | 先输入必填来源，其余由 Vercel 选择；可用 `--global`、`--agent`、`--skill` 预选 |
| `mo pack native update --source mattpocock/skills` | 只升级该来源已装的技能；省略 `--global` 或 `--project` 时由 Vercel 询问范围 |
| `mo pack native remove --global` | 由 Vercel 选择要卸载的用户级技能；省略 `--global` 时从调用目录查找项目级技能 |

脚本执行须显式传 `--yes`。安装和卸载要指定 `--global`、宿主与成员或卸载目标；升级要指定 `--source` 和一个范围。用 `--preview` 查看传入原生命令的参数。Vercel Skills CLI 1.10.1 的 Cursor 目标仍使用 `.agents/skills`，从共享入口安装。

### 宿主技能配置路径

技能详情只读列出各宿主的技能配置文件路径和当次读到的原值，不推断运行期有效结果，也不生成启停计划：

| 宿主 | 读取内容 |
| --- | --- |
| Codex | `config.toml` 中的技能配置 |
| Grok、agy、Kimi、MiMo、ZCode | 各自的用户配置文件和技能 frontmatter 中的调用字段 |
| Claude Code | `~/.claude/settings.json` 中的 `skillOverrides` |

原值不等于有效结果；无法排除全局规则、权限、同名覆盖或插件影响时标为「待核验」。各宿主的具体路径以 [内置技能宿主声明](../../../crates/app/catalog/agents.json) 为准，并尊重 `CODEX_HOME` 等原生环境变量。

需要更改调用方式时，详情给出该配置文件的路径和可复制的命令：受 chezmoi 管理时用 `mo config edit <路径>` 修改源文件，再用单文件 `mo config apply <路径>` 套用；未受管的文件用宿主自己的设置入口。mo 不直接写这些配置。

### 宿主能力包

`mo pack` 可先选「指定宿主」，直达命令用 `--host <claude|agy|continue|windsurf>`。预览显示实际技能目录，原生界面继续处理安装、审计和确认。

| 宿主 | 用户级技能目录 |
| --- | --- |
| `claude` | 官方 `~/.claude/skills` |
| `agy` | `~/.gemini/config/skills`，供 Antigravity CLI 与桌面版使用 |
| `continue` | `~/.continue/skills` |
| `windsurf` | `~/.codeium/windsurf/skills` |

例如 `mo pack install mattpocock/skills --host claude --preview`。`install` 用 Vercel CLI 从来源复制整包。`upgrade` 从同一来源刷新整包，覆盖现有成员并添加新成员，保留上游已移除的本地成员。Vercel 按宿主保存安装记录，位于该宿主目录的 `.local/state/skills/.skill-lock.json`；记录中没有来源的技能，可用一次显式安装加入管理。

`uninstall` 选择记录中属于该包的确切成员。存在同名共享技能时停止，因为原生清理也可能触及共享副本。原生工具可能在移除私有文件后仍保留来源记录；列表同时核对实际文件和目录的创建时间，同名目录在记录更新后重建时，先显式安装整包确认来源，再刷新或卸载。

宿主包刷新后须逐个核对原先已确认的成员，包括上游已删除、本地应保留的项。允许新增成员。锁记录缺失或冲突、目录被替换而无有效新记录、清单缺失时，结果待核验。

## 插件

插件对象按「管理器 + 原生标识 + 范围」区分。`claude plugin` 固定面向官方 `~/.claude` 目录，并显式指定 `user`、`project` 或 `local` 层（`--layer`）。project 和 local 只在当前目录是真正仓库时提供；在家目录请求 project 层直接报错。市场路径登记在 `~/.claude/plugins/marketplaces/` 内。

`mo plugin ls` 与 `mo market ls` 在交互终端先选宿主，非交互时默认汇总 Claude Code 和 Codex，可用 `--host claude` 或 `--host codex` 限定宿主。先读本机记录，必要时回退原生查询。状态缺证或冲突时标为待核验。Claude 的 project 和 local 层按实际工作树匹配。启动前核对选中市场的来源和落点，即使目录相同也不能换仓库。Codex 插件写入要求唯一的本地市场。部分查询失败时保留诊断。

`mo plugin` 管理插件，`mo market` 登记、刷新或移除市场。登记同名市场可能替换来源，移除市场可能连带卸载插件，预览列出能查到的安装项。Codex 刷新适用于 Git 市场。

装完只在下一步确实适用时提示，例如「Codex 还需安装对应插件」，不自动连做。

## 只读检查

`mo skill show` 与 `mo plugin show` 提供只读的宿主状态与来源核查（见 [技能与插件检查](interaction.md#技能与插件检查)）。技能详情展示 6 个共享发现宿主（Codex、Grok、agy、Kimi、MiMo、ZCode）的状态、原生配置路径与可复制的 `mo config edit` / `mo config apply --preview` 指引，同时检查官方 `~/.claude` 的 `skillOverrides` 与软链状态。`mo skill ls` 包含 `Mode` 列（`auto` / `manual`）并支持 `--mode auto|manual` 过滤。

`skillOverrides` 原值区分未配置、`on`、`name-only`、`user-invocable-only` 和 `off`，只展示原值，不计算有效结果。查询 Claude 详情时只读 `~/.claude` 下的设置、插件和技能位置，不沿链接枚举共享技能目录。[Claude 技能调用设置](https://code.claude.com/docs/en/skills#override-skill-visibility-from-settings)

Codex 对同名技能不合并，选择列表里可同时出现；Grok 按目录优先级去重。只读状态标明来源，不把「一定读某一目录」写成产品保证。

## 方案边界

- 不做「一次装到多家」的跨工具事务，也不做跨工具自动同步。
- 不把技能包写入 `~/.cursor/skills` 或 `~/.codex/skills`，不为 Cloud Agent 复制或链接本地安装。
- 不改 `.agents` 里的 `SKILL.md` 来开关调用方式，不以 `skill-profiles.json` 为控制面。
- 不直接改写原生配置，不复制插件载荷。
- 各宿主开放的动词、成员粒度和配置字段以当版原生命令为准。

[产品方案](native-first-rebuild.md) · [界面与交互](interaction.md) · [Claude Code 实例](claude-code-instances.md) · [原生命令参考](../development/native-tools.md#技能与插件)
