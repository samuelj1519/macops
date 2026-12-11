# mo 命令参考

用 `mo --version` 核对本机产物。`mo --help` 按入口列出直接动作；`mo tldr [命令路径]` 和 `mo <命令> --help` 给出从命令树生成的离线用法，参数以本机 `--help` 为准。

顶层快捷入口 `skill`、`pack`、`plugin`、`market` 与 `cap skill`、`cap pack`、`agent plugin`、`agent marketplace` 等价；列表查询支持 `--json` 和 `--format tsv`。

## 只读查询入口

| 任务 | 只读入口 |
| --- | --- |
| 查看应用 | `mo app list`，可加 `--manager mise`、`homebrew`、`npm` 或 `pnpm` |
| 核对项目 Node 请求和已装版本 | 在实际项目运行 `mo app list --manager mise`，或传顶层 `--project-dir <目录>` |
| 查看终端 Agent 与 Claude 配置范围 | `mo agent list`；`mo agent show claude-kimi` 查看指定配置，`mo agent show codex` 查看 Codex 安装 |
| 查看宿主插件 | `mo plugin list --manager claude-plugin --scope ~/.claude-kimi`，或 `--manager codex-plugin` |
| 查看插件市场 | `mo market list --manager codex-plugin`（或 `--manager claude-plugin --scope ~/.claude-kimi`） |
| 查看技能 | `mo skill list`；同名对象按各自来源与范围区分 |
| 查看已装能力包与来源清单 | `mo pack list`；`mo pack catalog mattpocock/skills --manager gh-skill` |
| 查看受管配置和差异 | `mo config list`；`mo config show <目标路径>`、`mo config diff <目标路径>` |

## 常见建议

| 用户意图 | 先读的证据 | 建议的命令 |
| --- | --- | --- |
| 移除当前项目的 Node 22 请求 | `mo app list --manager mise` 中的请求来源文件 | `mo app unuse --manager mise --id node@22 --scope project --project-dir <项目>` |
| 删除一个已装 Node 版本 | 同上，取完整版本 | `mo app uninstall --manager mise --id node@<完整版本>` |
| 升级终端 Agent | `mo agent list` | `mo agent upgrade codex` |
| 修改受管配置 | `mo config diff <路径>` | `mo config edit <路径>`，再 `mo config apply <路径>` |
| 调整某宿主的技能调用配置 | 技能详情或 `mo skill configure` 中的宿主配置路径 | 配置受管时 `mo config edit <路径>` 后单文件 `apply`；否则使用宿主自身设置 |

`unuse` 只去掉配置请求，`uninstall` 删除实际安装，两者不互相替代。不提供 Node 版本切换。配置 `apply` 必须指定单个受管文件。Vercel 原生模式（`mo pack native ...`）可能影响其他宿主，以原生输出为准。

## 结果与恢复

原生命令启动后，原样保留它的输出和退出状态。统一退出码：

- `0`：成功，或浏览会话正常退出。
- 原生退出码：原生命令已启动时原样交还（如 SIGINT 为 `130`）。
- `2`：用法或参数错误。
- `3`：对象有歧义且无交互终端。
- `4`：`mo` 写前拒绝（无目标或全量 `apply`、路径越界、目标类型改变等）。
- `5`：写入已执行，但写后读回待核验。
- `6`：原生程序未能启动，或退出状态未知。

效果未知时对原目标运行只读查询，核实当前事实后再决定下一步写入。
