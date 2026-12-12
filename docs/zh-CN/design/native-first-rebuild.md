[English](../../design/native-first-rebuild.md) | 简体中文

# mo 产品方案

`mo` 是个人 macOS 环境的原生工具统一入口：一张表回答「我有什么、在哪、谁管的」，一条命令回答「要动它，原生命令是什么、影响哪个范围」，然后把终端交给原工具，最后重新读一次这个对象。首要验收问题是「我选中的那一份发生了什么，其他对象有没有受到影响」。

## 功能范围

| 入口 | 用户任务 | 原生来源 |
| --- | --- | --- |
| `app` | 查看安装、版本和位置；安装、升级、卸载 | Homebrew、npm、pnpm、mise |
| `agent` | 查看终端 Agent 安装与官方 Claude Code（`~/.claude`） | mise、`chezmoi` |
| `skill`、`pack` | 查看和管理单个技能（含调用模式与软链诊断）与能力包 | `gh skill`、Vercel Skills CLI；默认落点为 `.agents/skills` |
| `plugin`、`market` | 管理 Claude Code 与 Codex 插件与插件市场（交互时选宿主，非交互默认汇总） | `claude plugin`、Codex 插件命令与 `~/.codex/config.toml` |
| `config` | 列出受管文件和当次差异，查看、编辑、按文件应用、收回本机改动 | chezmoi |
| `lang` | 查看与持久化界面显示语言（默认 `en`，支持 `zh-CN`） | `~/.config/macops/config.toml` |

七个扁平顶层领域（`app`、`agent`、`skill`、`pack`、`plugin`、`market`、`config`）加上 `lang` 构成唯一命令树。入口只是视图，适配器按原工具划分，同一事实可以从多个入口看到。命令形状见 [界面与交互](interaction.md#共用命令形状)。

推荐不进入 CLI：`skills/mo` 专用 Skill 负责根据本机事实提出下一步，用户从普通入口执行。技能在各宿主中的调用开关只读展示配置路径，编辑走 `mo config edit`，见 [宿主技能配置路径](skills-and-plugins.md#宿主技能配置路径)。

## 关键用户任务

| 用户任务 | 可观察的完成条件 |
| --- | --- |
| 修改一份受管配置 | 能按目标路径看见差异；写操作只影响选中的文件，取消时文件保持原样 |
| 处理同名软件 | mise 与 Homebrew 的 Node 并列可辨；移除项目请求（`unuse`）和移除已装版本（`uninstall`）各有动作、影响和读回 |
| 管理 Claude Code 或 Codex 插件 | 官方 `~/.claude` 与 `~/.codex` 插件与市场清晰可辨；作用层（`--layer`）与宿主（`--host`）显式区分，命令只交给选中的宿主上下文 |
| 安装来源中的一个技能成员 | 能辨认包和成员，预览给出确切落点与粒度；不支持单成员时回到整包选择 |

一个来源暂时不可核实时，其他来源的可靠结果照常展示，缺证据的部分保留诊断。默认行为、发布范围或数据责任的调整由产品负责人确认，并按 [复核标准](../development/verification.md#开发复核与验收标准) 验明效果。

## 配置

`config` 是已纳入 chezmoi 的文件的期望状态入口。它统一列出、查看、编辑、套用和收回这些动作，不是懂各应用配置项的设置中心：mise 仍是 TOML，Claude 仍是 `settings.json`。没纳入的文件不会被找出来。

配置对象键由 `chezmoi`、相对于目标根的路径和实际 `destDir` 组成。默认根等于 `$HOME`，可写 `~/.claude/settings.json`。自定义根时只接受该根内的目标，详情和预览显示根与绝对路径。`~` 始终指用户家目录，展开后仍须位于 `destDir` 内；越出目标根的路径在交给任何带目标的 chezmoi 命令前拒绝。

配置主线动作：列出（含当次差异）、`show`、`diff`、`edit`、按单个文件 `apply`、`re-add`、`add`、`forget`。入口使用家目录路径，不要求用户记住 `dot_`、`private_` 等源码名，屏幕上保留原动词。

`apply` 必须指定单个文件。chezmoi 在无目标时会对全部目标执行 `apply`；mo 不把无目标、全量、根目录或目录 `apply` 送进界面，也不在无终端路径下执行。源码和本机已有差异时，全量套用尤其危险。

保持 chezmoi 默认的 `file` 模式，用 `private_`、`executable_` 管权限，现有模板保留。mise、Claude 等工具可能原子重写配置，修改本机文件后用独立的 `chezmoi re-add` 收回。Claude 全局 pin 只在实际 mise 配置文件受管、定点 diff 退出 0 且为空时开放；pin 成功且有可收回差异时才提示 `re-add`。

不纳入 mo：加密与密码管理器集成、`run_once` 脚本、externals、自动 commit 或 push、`init`、`doctor`、`chattr`、系统偏好和二进制 plist、多机器模板。dotfiles 仓库的提交和推送不是配置动作。

模型和 Agent 维护配置时，经 mo 或 chezmoi 改源码、看差异、再按单个文件套用；不要直接改家目录里的活文件，也不要在已有差异时全量套用。

## 故障处理

原命令已启动时，保留它的输出和退出状态。mo 自己拒绝的情况（找不到程序、无目标 `apply`、范围不清、对象有歧义）用 mo 的说明和退出码，与原工具失败区分。不提供「重试整段事务」。

执行中断后，下一条命令正常处理自己的目标；要判断原操作是否完成，使用原生状态查询。mo 只清理自己的临时交互状态，不为原生命令加锁，也不记录进行中的操作。

chezmoi 的 `apply`、`add`、`edit`、`forget` 对持久状态库（默认 `~/.config/chezmoi/chezmoistate.boltdb`）加写锁，获取超时会报 `timeout obtaining persistent state lock`。mo 不另加目标文件锁。[chezmoi 故障排查](https://www.chezmoi.io/user-guide/frequently-asked-questions/troubleshooting/#chezmoi-reports-chezmoi-timeout-or-chezmoi-timeout-obtaining-persistent-state-lock)

## 开发边界

- 不创建安装数据库或清单，不复制原生载荷，不直接改写原生配置，不读写旧的 `~/.local/state/macops`。状态以原生读回为准。
- 终端 Agent 只通过 mise 安装且只保留一份；Claude Code 仅维护官方 `~/.claude` 范围，见 [Claude Code 实例与配置范围](claude-code-instances.md)。
- 原生工具缺某项能力时，界面只提供它已支持的操作，例如查看配置或打开 chezmoi 编辑器。
- 每个动作先核对本机原生命令的参数、范围和结果；版本相关事实记在 [原生命令参考](../development/native-tools.md)。
- 代码规模受 [防膨胀预算](../development/native-first-rebuild-plan.md#防膨胀预算) 约束。

[界面与交互](interaction.md) · [终端视觉](terminal-ui.md) · [技术架构](architecture.md) · [技能与插件](skills-and-plugins.md) · [实施计划](../development/native-first-rebuild-plan.md)
