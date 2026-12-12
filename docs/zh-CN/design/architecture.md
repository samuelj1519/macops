[English](../../design/architecture.md) | 简体中文

# mo 技术架构

本页定义原生工具、共用引擎与入口的职责。迁移顺序和当前状态见 [实施计划](../development/native-first-rebuild-plan.md#实施顺序)。

## 原生工具优先

mo 提供统一的对象名称、动作和范围选择。安装、卸载、插件市场、配置与原生状态由实际管理这些对象的工具处理：Homebrew、npm、pnpm、mise、chezmoi、`gh skill`、Vercel Skills CLI、`claude plugin`、Codex 插件命令。适配器按原工具划分，负责读取事实、生成原生 argv 和读回结果。`app`、`agent`、`skill`、`pack`、`plugin`、`market`、`config` 只是对适配器的筛选视图，不要按类别再做一层抽象管理器，也不要为 `app` 和 `agent` 各写一套 mise 调用。

mo 不替原生工具做它们本来负责的事：不给只读查询套沙箱，不对程序或目录树做哈希，不在启动前比对 inode 和 ctime，不为原生命令加锁或事务。mise 的配置解析、brew 的锁、chezmoi 的状态库锁都留给原工具。mo 只保留会导致写错目标的写前拒绝（见 [写前拒绝](#写前拒绝)）。

面向用户的动作是薄薄一层：允许不同类别露出不同原动词，对不上一个中文词时露出原动词并加短释义。不必为 Claude 发明一套动词。

```mermaid
flowchart LR
  A["CLI 或浏览界面"] --> B["Engine.resolve"]
  B --> C["适配器：list / verbs / guard"]
  C --> D["Engine.preview"]
  D --> E["Engine.handoff：原生命令"]
  E --> F["Engine.readback：同键读回"]
  F --> A
```

## 对象身份

用户和脚本指定「这一份对象」的键是 `ObjectKey { manager, id, scope }`。范围可以是全局、项目、配置目录或安装路径；配置和 Claude 插件在这组字段上扩展范围，不另造私有键。

- Node 可同时出现在 Homebrew 和 mise 中，按管理器、版本和安装路径区分。
- Claude Code 使用单一 mise 托管二进制（键为 `mise`、`aqua:anthropics/claude-code`、全局）与单一官方 `~/.claude` 配置目录。见 [Claude Code 实例与配置范围](claude-code-instances.md)。
- Homebrew 的标识含 formula/cask 类型和包名，范围带前缀及安装位置。npm、pnpm 保留完整包名（含 `@scope/name`），范围指向实际 npm prefix 或 pnpm 全局根。
- 配置的键是 `chezmoi`、相对目标路径和实际 `destDir`。
- 技能的用户级范围是 `~/.agents/skills`，项目级是仓库的 `.agents/skills`；宿主私有根只用于显式选择宿主的整包操作。插件的范围带宿主配置目录和作用层。

只指定名称而某个来源未能核实是否命中时，不以剩下的一行推断唯一。写入只分派给所选适配器一次，不回退到其他管理器。

## 主线

共用代码分两层：

| 层 | 内容 |
| --- | --- |
| Model | `ObjectKey`、`Item`（键、名称、版本、路径、事实、可用动作）、`Plan`（程序、argv、cwd、环境差异、范围说明）、`Verb`、`Error` |
| Engine | `resolve`（选择器或歧义失败）、`preview`（语义命令和范围）、`handoff`（唯一一份终端交接）、`readback`（已变化 / 未变化 / 已移除 / 待核验） |

适配器声明 `list`、`verbs` 和可选的 `guard`。新增一个动作就是在适配器的 `verbs` 里加一项；浏览、直达、预览、交接和读回都走引擎，不在入口里重写。动作集只由对象和原生能力决定，与从哪个入口进入无关。

| 主线 | 流程 |
| --- | --- |
| 查询 | 并发读取各来源 → 合并成跨管理器列表 → 筛选与详情 |
| 写入 | 选动作和对象 → 适配器生成 `Plan` → 预览 → `guard` → 交出终端 → 同键读回 |
| 故障 | 显示原生结果和退出状态 → 按需只读重查；不提供重试整段事务 |

先完成必要的原生查询，再就地核对所选对象、工作树和路径类型，随后交付一次。读回失败时允许按原键再读一次。纯原生交接仅报告原生结果。

跨工具的多步流程由人按顺序执行。mo 只提供可单独执行的原生动作，成功提示只在下一步确实适用时出现。不把多步流程做成带中间状态的自动事务，也不记录进行中的操作。

## 读取原生事实

只读查询优先直接读取原生工具的稳定元数据文件：Homebrew 的 receipt 和 Cellar/Caskroom 目录、mise 的安装目录与配置文件、npm/pnpm 全局包的 `package.json`、`SKILL.md` 的 frontmatter、Claude 的 `settings.json` 与插件记录、Codex 的配置。不建缓存，每次运行重新读取。各来源用 `std::thread::scope` 并发读取。没有稳定文件可读时才调用原生 CLI 的只读子命令，并优先使用不执行用户模板或插件的参数。各来源的读取位置见 [原生命令参考](../development/native-tools.md)。

JSON 用 `serde_json`、TOML 用 `toml`、frontmatter 用 `serde` 派生结构解析，不手写解析器。某个来源失败时单独报告原因，其他来源的结果照常展示。

## 写前拒绝

预览和启动使用同一份 `Plan`。启动前只重查会导致写错目标的事实：

- 对象键仍唯一，没有出现第二个匹配。
- 路径仍在所选范围内，配置目标仍在实际 `destDir` 内。
- 目标类型未变：要写的文件没有变成目录。

任一不成立时以退出码 4 结束本次操作，说明实际变化，不重选也不重放。启动后由原工具处理并发和锁；mo 的检查截止于启动前，与用户直接运行同一命令相同。

单文件 `chezmoi apply` 显式传 `--destination` 指定目标根，用 `--include=files --recursive=false` 限制源条目，参数中只传选中的目标路径。无目标、全量、根目录和目录 `apply`（含等价目录写法）一律拒绝；即使源条目是文件，只要当前目标已是目录也拒绝。

用户输入的目标和标识放在原生参数的固定位置，必要时放在 `--` 之后，不会被原生命令当作选项解析。

## 运行时本地化

界面文案、帮助与错误提示支持运行时本地化，语言包以 TOML 文件嵌入二进制（`crates/app/locales/en.toml` 与 `crates/app/locales/zh-CN.toml`），默认语言为英文（`en`）。

启动时按 `--lang` > `MO_LANG` > `~/.config/macops/config.toml`（若 `XDG_CONFIG_HOME` 为绝对路径则使用 `$XDG_CONFIG_HOME/macops/config.toml`）> 默认 `en` 解析一次并缓存于进程状态。`mo lang <en|zh>` 在写入前拒绝符号链接路径，并通过临时文件原子替换更新 `lang` 项，不改写其他原生工具配置。

## 依赖与运行时

| 用途 | 依赖 |
| --- | --- |
| 命令行 | `clap` |
| 终端 | `crossterm`、`unicode-width`、`unicode-segmentation`（不使用 `ratatui`） |
| 解析 | `serde`、`serde_json`、`toml` |
| 进程与信号 | `nix`、`signal-hook` |

不引入异步运行时；并发用 `std::thread::scope`。生产代码不含测试钩子：测试通过在 PATH 前放置假程序或注入内存适配器验证行为，不留 `MO_*` 一类改变产品逻辑的测试环境变量（`MO_LANG` 仅用于面向用户的显示语言选择）。新增依赖须经许可证白名单和任务授权。

## 实现约定

- 原生进程继承终端。有终端时写操作先预览，再交出终端；不用假的确认框隔开原工具，不把 `--no-tty` 当作适配器默认。无终端且参数齐全、无歧义时打印预览后执行；`--preview` 只看不跑。
- 状态以原生读回为准。mo 不创建安装数据库、不复制原生载荷、不直接改写原生配置。
- 是否交互、是否着色与显示语言只在启动时判断一次，所有输出共用该结果。
- 内置 Agent 目录 [agents.json](../../../crates/app/catalog/agents.json) 维护发现映射和技能宿主声明。用户配置只补充只读发现条目，见 [终端 Agent 发现](terminal-agent-discovery.md)。
- 新版命令不读、不写旧版状态目录 `~/.local/state/macops`（包括 `--state-dir`、`XDG_STATE_HOME` 指向的位置），也不根据其中的 `active.json`、`operations/`、`receipts.json` 重新执行任何操作。

### mise 项目目录定位

直接调用 `mo` 或 `macops` 时使用进程工作目录。会先切换工作目录的启动器使用顶层 `--caller-dir`：切换前取得了调用目录就传绝对路径，没有取得就传 `--caller-dir=-`。

显式 `--project-dir` 优先。绝对路径直接使用，相对路径以调用目录解析。调用目录未知且没有显式绝对路径时，项目操作失败并提示传入绝对路径。稳定启动目录、`PWD` 和可执行文件所在目录都不用于补全未知来源。

把选定目录解析为绝对路径 `DIR`，取得 mise 从该目录向上实际加载的配置，定位、预览和读回都使用该目录，写入时传 `--cd DIR`。项目声明保留 mise 报告的入口路径、具体配置层以及解析链接后的实际目标；生效版本单列。全局 override 遮蔽项目请求时，项目 TOML 中的声明仍可选择。Node 只由系统、全局或 override 声明时，项目 `unuse` 说明来源并拒绝写入。

全局操作使用中性目录。Node 的项目和全局 `unuse` 均先核对入口归属与链接目标，再用 `--no-prune --path FILE` 指定实际配置文件。原生标识区分请求原文（如 `node@22`）和完整安装版本（如 `node@22.14.0`）。`uninstall` 要求仍有且仅有一份已安装实例与完整版本精确相等；只剩前缀相同的版本或同版本多个路径时拒绝。

### 配置查询的作用范围

| 阶段 | 查询内容 | 处理 |
| --- | --- | --- |
| 列表 | 无参数 `target-path` 取根，`managed` 取成员；需要当次差异时才用全量 `status` | 全量差异可能运行模板；不能安全求值时保留成员，差异标为待核验 |
| 单目标解析 | 在真实根内按完整路径核对 `managed` 的文件和目录成员 | 只在需要时查该目标的 `source-path` |
| 预览 | 复用同一根、成员和类型生成 argv | 不为预览调用 `status` 或 `diff` |
| 读回 | 按同一根和键查询 `managed`；需要内容差异时对该文件运行非递归 `status` 或 `diff` | 严格差异使用 chezmoi 内置 diff，不执行用户配置的 `diff.command` 或 `textconv`；失败时保留写状态并标为待核验 |

参数和版本相关事实见 [原生命令参考](../development/native-tools.md#配置查询)。

[产品方案](native-first-rebuild.md) · [界面与交互](interaction.md) · [技能与插件](skills-and-plugins.md) · [复核与验收](../development/verification.md)
