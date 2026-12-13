[English](../../design/skills-and-plugins.md) | 简体中文

# 技能与插件

技能默认装到用户级 `~/.agents/skills` 或项目的 `.agents/skills`，只装一份。显式选择宿主的整包操作只落到该宿主的一个原生技能根。插件由选中的 Codex 配置根管理。mo 调用原生工具并读回所选范围；同名时详情显示各份来源和位置，不合并、不删除。

| 原生来源 | 能力边界 |
| --- | --- |
| `gh skill`、Vercel Skills CLI | 各自解释来源和成员；写入以选定的共享根或宿主私有根为范围；来源不明的磁盘条目只显示可证实的状态 |
| Codex | 在已配置的本地市场内按完整插件 ID 执行 `add`、`remove`；候选和已安装分别读回 |

未确认粒度或范围时，详情只展示可证实的状态并说明原因。

## 技能

技能安装走 `npx skills` 或 `gh skill`。会扫描 `~/.agents/skills` 的是 Codex、Grok、agy、ZCode，以及终端工具 dsh、Kimi、MiMo，它们都读这一份。mo 不维护 Cursor 桌面，不读取 `~/.cursor`。

`mo skill doctor` 检查用户与项目 `.agents/skills` 下的悬空软链。用 `--fix --preview` 预览清理范围，清理会跳过 chezmoi 托管的链接。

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

`mo skill show <名称>` 只读展示本次查询到的六个宿主的设置。矩阵反映当前可核实的状态。运行时行为还可能受权限、全局规则或同名技能影响。

| 宿主 | 读取内容 |
| --- | --- |
| Codex | `$CODEX_HOME/config.toml` 中的 `[[skills.config]]`，默认路径为 `~/.codex/config.toml` |
| Grok | `$GROK_HOME/config.toml` 中的 `[skills].disabled` 和技能 frontmatter，默认配置路径为 `~/.grok/config.toml` |
| ZCode | `~/.zcode/cli/config.json` 中的技能设置 |
| agy、Kimi、MiMo | 只读 `SKILL.md` 的 frontmatter 调用字段 |

独立配置文件已由 chezmoi 管理时，用 `mo config edit <路径>` 编辑，再用 `mo config apply <路径> --preview` 预览，确认后单独应用该文件。未受管的文件用宿主自己的设置入口。mo 不直接写这些配置。

### 宿主能力包

`mo pack` 可先选「指定宿主」，直达命令用 `--host <agy|continue|windsurf>`。预览显示实际技能目录，原生界面继续处理安装、审计和确认。

| 宿主 | 用户级技能目录 |
| --- | --- |
| `agy` | `~/.gemini/config/skills`，供 Antigravity CLI 与桌面版使用 |
| `continue` | `~/.continue/skills` |
| `windsurf` | `~/.codeium/windsurf/skills` |

例如 `mo pack install mattpocock/skills --host continue --preview`。`install` 用 Vercel CLI 从来源复制整包。`upgrade` 从同一来源刷新整包，覆盖现有成员并添加新成员，保留上游已移除的本地成员。Vercel 按宿主保存安装记录，位于该宿主目录的 `.local/state/skills/.skill-lock.json`；记录中没有来源的技能，可用一次显式安装加入管理。

`uninstall` 选择记录中属于该包的确切成员。存在同名共享技能时停止，因为原生清理也可能触及共享副本。原生工具可能在移除私有文件后仍保留来源记录；列表同时核对实际文件和目录的创建时间，同名目录在记录更新后重建时，先显式安装整包确认来源，再刷新或卸载。

宿主包刷新后须逐个核对原先已确认的成员，包括上游已删除、本地应保留的项。允许新增成员。锁记录缺失或冲突、目录被替换而无有效新记录、清单缺失时，结果待核验。

## 插件

`mo plugin ls` 和 `mo market ls` 直接查询 Codex。脚本列表省略 `--host` 时保留宿主列。直接写入插件或市场必须传 `--host codex`。

查询和写入都可用 `--scope DIR` 指定 Codex 配置根，默认取 `$CODEX_HOME`，未设置时使用 `~/.codex`。插件列表包含已装插件和可安装的候选。当市场查询不完整、插件标识重复或只有配置记录时，详情仅供查看。仅凭缓存判断版本时，必须只有一个候选目录。多个版本并存时，JSON 返回 `version: null` 和缓存根路径。

使用 `mo plugin show NAME@MARKET --json` 查看插件。用 `mo plugin install NAME@MARKET --host codex --preview` 或 `mo plugin uninstall NAME@MARKET --host codex --preview` 预览写入。市场与插件都须唯一。启动前核对选中的 Codex 配置根、市场根和来源。部分查询失败时保留诊断。

`mo plugin` 管理插件，`mo market` 登记、刷新或移除市场。登记同名市场可能替换来源，移除市场可能连带卸载插件，预览列出能查到的安装项。Codex 刷新适用于 Git 市场。

装完只在下一步确实适用时提示，例如「Codex 还需安装对应插件」，不自动连做。

## 只读检查

宿主配置与来源见[技能与插件检查](interaction.md#技能与插件检查)。`mo skill ls` 显示调用模式并支持 `--mode auto|manual`。

Codex 对同名技能不合并，选择列表里可同时出现；Grok 按目录优先级去重。只读状态标明来源，不把「一定读某一目录」写成产品保证。

## 方案边界

- 不做「一次装到多家」的跨工具事务，也不做跨工具自动同步。
- 不把技能包写入 `~/.cursor/skills` 或 `~/.codex/skills`，不为 Cloud Agent 复制或链接本地安装。
- 不改 `.agents` 里的 `SKILL.md` 来开关调用方式，不以 `skill-profiles.json` 为控制面。
- 不直接改写原生配置，不复制插件载荷。
- 各宿主开放的动词、成员粒度和配置字段以当版原生命令为准。

[产品方案](native-first-rebuild.md) · [界面与交互](interaction.md) · [原生命令参考](../development/native-tools.md#技能与插件)
