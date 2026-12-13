[English](../../design/native-first-rebuild.md) | 简体中文

# mo 产品方案

`mo` 是个人 macOS 环境的原生工具统一入口：一张表回答「我有什么、在哪、谁管的」，一条命令回答「要动它，原生命令是什么、影响哪个范围」，然后把终端交给原工具，最后重新读一次这个对象。首要验收问题是「我选中的那一份发生了什么，其他对象有没有受到影响」。

## 功能范围

| 入口 | 用户任务 | 原生来源 |
| --- | --- | --- |
| `app` | 查看安装、版本和位置；安装、升级、卸载 | Homebrew、npm、pnpm、mise |
| `agent` | 识别启动入口与版本，维护支持的内置工具 | mise、`PATH` 和只读登记 |
| `skill`、`pack` | 查看和管理单个技能（含调用模式与软链诊断）与能力包 | `gh skill`、Vercel Skills CLI；默认落点为 `.agents/skills` |
| `plugin`、`market` | 管理 Codex 插件与市场 | `codex plugin` 和 `~/.codex/config.toml` |
| `config` | 列出受管文件和当次差异，查看、编辑、按文件应用、收回本机改动 | chezmoi |
| `lang` | 查看与持久化界面显示语言（默认 `en`，支持 `zh-CN`） | `~/.config/macops/config.toml` |

七个扁平顶层领域（`app`、`agent`、`skill`、`pack`、`plugin`、`market`、`config`）加上 `lang` 构成唯一命令树。入口只是视图，适配器按原工具划分，同一事实可以从多个入口看到。命令形状见 [界面与交互](interaction.md#共用命令形状)。

推荐不进入 CLI：`skills/mo` 专用 Skill 负责根据本机事实提出下一步，用户从普通入口执行。技能在各宿主中的调用开关只读展示配置路径，编辑走 `mo config edit`，见 [宿主技能配置路径](skills-and-plugins.md#宿主技能配置路径)。

## 关键用户任务

| 用户任务 | 可观察的完成条件 |
| --- | --- |
| 修改一份受管配置 | 能按目标路径看见差异；写操作只影响选中的文件，交付前取消时文件保持原样 |
| 处理同名软件 | mise 与 Homebrew 的 Node 并列可辨；移除项目请求（`unuse`）和移除已装版本（`uninstall`）各有动作、影响和读回 |
| 管理 Codex 插件 | 预览明确 Codex 配置根、插件 ID、市场与来源，写后核对同一选择。 |
| 安装选中的技能 | 预览来源、成员及已确定的落点，或说明谁会选择落点。不把部分成员扩大为整包。按实际落点核验选择。 |

一个来源暂时不可核实时，其他来源的可靠结果照常展示，缺证据的部分保留诊断。默认行为、发布范围或数据责任的调整由产品负责人确认，并按 [复核标准](../development/verification.md#开发复核与验收标准) 验明效果。

## 完成条件

**以下是基于 `dbf8597` 的下一轮设计目标。** 现存偏差和验收范围见[实施计划](../development/native-first-rebuild-plan.md)。以项目内选择同一来源的 `alpha` 与 `beta` 为例。项目只装成 `beta` 时，用户目录已有的 `alpha` 不能使项目安装变成完整。同理，多发现一个指向同一安装的启动入口，仍应只有一份可选安装。

| 用户要判断的事 | 必需证据 | 证据不足时 |
| --- | --- | --- |
| 这份对象能否操作 | 准确定位动作可用的对象和原生范围。首次安装使用明确的包说明符和目的地。 | 显示已核实的事实和限制，能明确定位时给出重试方式。不擅自切换管理器、版本或根目录。 |
| 命令会影响什么 | 预览参数和范围，指出操作是否涉及整组或留给原生工具继续选择。 | 项目归属未知时停止依赖它的隐式选择。确认在仓库外才适用约定的用户级默认值。 |
| 是否完成 | 保留原生状态，按[动作需要的证据](skills-and-plugins.md)逐一核实明确选中的成员及实际落点。 | 分根报告观察结果。只读重查一次后仍缺必需证据，原生失败保留原码，原生成功退出 `5`。 |
| 能否再试 | 重查原目标，区分未变、部分完成、未知与已确认的效果。 | 保留诊断。再次写入须由用户另行发起。 |

谁选**成员**与谁选**范围**是两个独立问题。预览明确还需原生工具决定什么，读回只承诺能核实的结果。已有文件不能证明本次新装。纯交接的 `pack native` 只承诺报告原生状态。其他入口参见[选择规则](terminal-agent-discovery.md)、[输出契约](interaction.md)和[测试设计](../development/decision-tests.md)。

保留七个入口、脚本命令、双语输出和本机或显式来源。不新增宿主、远程发现、自动重写或安装历史。本轮由 mo 自行落盘的业务仅限已有的语言偏好，以及显式清理已确认的本地悬空链接。包、插件和受管配置的变更仍交给对应原生工具。

## 配置

`config` 列出 chezmoi 托管的路径。用目标路径查看差异、编辑源码、套用单个文件或收回本地变更。新文件用 `add` 纳入管理。

配置对象键由 `chezmoi`、相对于目标根的路径和实际 `destDir` 组成。默认根等于 `$HOME`，可写 `~/.config/mise/config.toml`。自定义根时只接受该根内的目标，详情和预览显示根与绝对路径。`~` 始终指用户家目录，展开后仍须位于 `destDir` 内；越出目标根的路径在交给任何带目标的 chezmoi 命令前拒绝。

配置主线动作：列出（含当次差异）、`show`、`diff`、`edit`、按单个文件 `apply`、`re-add`、`add`、`forget`。入口使用家目录路径，不要求用户记住 `dot_`、`private_` 等源码名，屏幕上保留原动词。

`apply` 必须指定单个文件。chezmoi 在无目标时会对全部目标执行 `apply`；mo 不把无目标、全量、根目录或目录 `apply` 送进界面，也不在无终端路径下执行。源码和本机已有差异时，全量套用尤其危险。

保留现有模板和 chezmoi 的 `private_`、`executable_` 权限标记。mise 等工具改写本机托管文件后，核对差异，再用 `chezmoi re-add` 收回需要保留的变更。

不纳入 mo：加密与密码管理器集成、`run_once` 脚本、externals、自动 commit 或 push、`init`、`doctor`、`chattr`、系统偏好和二进制 plist、多机器模板。dotfiles 仓库的提交和推送不是配置动作。

模型和 Agent 维护配置时，经 mo 或 chezmoi 改源码、看差异、再按单个文件套用；不要直接改家目录里的活文件，也不要在已有差异时全量套用。

## 故障处理

原命令已启动时，保留它的输出和退出状态。mo 自己拒绝的情况（找不到程序、无目标 `apply`、范围不清、对象有歧义）用 mo 的说明和退出码，与原工具失败区分。不提供「重试整段事务」。

执行中断后，下一条命令正常处理自己的目标；要判断原操作是否完成，使用原生状态查询。mo 只清理自己的临时交互状态，不为原生命令加锁，也不记录进行中的操作。

chezmoi 的 `apply`、`add`、`edit`、`forget` 对持久状态库（默认 `~/.config/chezmoi/chezmoistate.boltdb`）加写锁，获取超时会报 `timeout obtaining persistent state lock`。mo 不另加目标文件锁。[chezmoi 故障排查](https://www.chezmoi.io/user-guide/frequently-asked-questions/troubleshooting/#chezmoi-reports-chezmoi-timeout-or-chezmoi-timeout-obtaining-persistent-state-lock)

## 开发边界

- 不创建安装数据库或清单，不复制原生载荷，不直接改写原生配置，不读写旧的 `~/.local/state/macops`。状态以原生读回为准。
- 内置终端 Agent 的版本维护由 mise 执行。用户注册项只读。
- 原生工具缺某项能力时，界面只提供它已支持的操作，例如查看配置或打开 chezmoi 编辑器。
- 每个动作先核对本机原生命令的参数、范围和结果；版本相关事实记在 [原生命令参考](../development/native-tools.md)。

[界面与交互](interaction.md) · [终端视觉](terminal-ui.md) · [技术架构](architecture.md) · [技能与插件](skills-and-plugins.md) · [实施计划](../development/native-first-rebuild-plan.md)
