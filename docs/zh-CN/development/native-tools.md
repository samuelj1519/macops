[English](../../development/native-tools.md) | 简体中文

# 原生命令接入参考

本文是适配器参考：每个原生工具读哪里、写用什么 argv、写后怎样读回。约定见[原生工具优先](../design/architecture.md#原生工具优先)和[共用命令形状](../design/interaction.md#共用命令形状)，红线测试见[安全红线契约](verification.md#安全红线契约)。版本号为已核对版本，其他版本先对照其帮助。

- **读**：直接读原生元数据文件，不建缓存，多来源用 `std::thread::scope` 并发；无稳定文件时才回退原生 CLI。需联网的查询先说明并可取消。
- **写**：对象键（管理器、原生标识、范围）必须唯一，目标放在 `--` 后或校验不以 `-` 开头。先预览原生命令及范围；有终端时交给原命令；不默认加 `--no-tty`、`--yes`、`--force`，查询用的选项不带进写命令。
- **启动前复核**只查三项：键仍唯一、路径仍在范围或 `destDir` 内、目标类型未变。
- **读回**：按同一对象键重读原生记录。读回不全标「待核验」，不自动重试；缺记录或查询失败不等于已卸载。

## 技能与插件

已核对 gh `2.103.2`、Vercel Skills CLI `1.10.0`（mo 经 `npx` 固定运行 `skills@1.10.1`）、Claude Code `2.1.332`、Codex `0.173.0`。技能只装到共享根 `ROOT`（`~/.agents/skills` 或 `<仓库>/.agents/skills`），插件按宿主各装，整包见[宿主能力包](../design/skills-and-plugins.md#宿主能力包)。

### 技能

读 `ROOT/*/SKILL.md` frontmatter；gh 安装时把来源元数据写进技能文件。Vercel 锁：全局 `$XDG_STATE_HOME/skills/.skill-lock.json`（未设时 `~/.agents/.skill-lock.json`），项目 `skills-lock.json`。成员、路径与锁中来源对应才归属该管理器，缺锁不等于未安装。回退：`gh skill list --dir ROOT --json skillName,sourceURL,scope,version,pinned,path`；`skills list [--global] --json`，本版按名称聚合，共享根与 Cursor 私有根的同名技能只返回一行。

| 动作 | argv 与限制 |
| --- | --- |
| gh 安装 | `gh skill install OWNER/REPO MEMBER --dir ROOT`，本地加 `--from-local`。只收一个成员，显式整包用 `--all` 替换 MEMBER |
| gh 升级 | `gh skill update MEMBER --dir ROOT`，会查上游（`--dry-run` 亦然）。本版没有卸载，不跨工具卸载 |
| Vercel 安装 | `skills add SOURCE --global --agent codex --skill MEMBER`，多选重复 `--skill`，glob 的匹配结果须等于预览集合，整包传字面量 `*`。不用 `--all`（选中全部宿主）；`--agent cursor`、`universal` 不是共享根。项目级走 gh。安装后可能问是否装 `find-skills`，预览标出。本地来源用 `skills add SOURCE --list` 列成员 |
| Vercel 移除 | `skills remove MEMBER --agent codex [--global]`，原生可能保留共享目录，读回核对 |
| Vercel 更新 | `skills update` 不能限定宿主，普通入口不代为执行；只通过 `mo pack native update` 交给 Vercel，预览说明可能影响其他宿主 |

[gh skill install](https://cli.github.com/manual/gh_skill_install) · [Vercel Skills CLI](https://github.com/vercel-labs/skills) · [Vercel 原生模式](../design/skills-and-plugins.md#vercel-原生模式)

### 宿主技能配置（只读）

mo 只发现并显示各宿主的调用配置，不生成启停计划，不改 `SKILL.md` 或 `agents/openai.yaml`。修改用 `mo config edit <路径>` 后单文件 apply，宿主新进程生效。见[宿主技能配置路径](../design/skills-and-plugins.md#宿主技能配置路径)。

| 宿主 | 位置与字段 |
| --- | --- |
| Codex 0.174.0 | `$CODEX_HOME/config.toml`（默认 `~/.codex`）的 `[[skills.config]]`，最后匹配项生效；`agents/openai.yaml` 的 `policy.allow_implicit_invocation` |
| Grok 2.0.15 | `$GROK_HOME/config.toml`（默认 `~/.grok`）的 `[skills].disabled`，按名称作用于全部工作树；frontmatter `disable-model-invocation`、`user-invocable` |
| agy 1.5.26 | frontmatter `disable-slash-command` |
| Kimi 2.9.0 | frontmatter `disableModelInvocation` 及两个别名、`type: flow` |
| MiMo 0.1.18 | frontmatter `disable-model-invocation`、`hidden`；不跑会迁移数据库的 `mimo debug skill` |
| ZCode 0.17.3 | `~/.zcode/cli/config.json` 的 `skills` 路径映射与 `enable`；不跑 `zcode skills list` |
| Claude Code | 各层 settings 的 `skillOverrides`，见下节 |

扫描 `~/.agents/skills` 的是 Codex、Grok、agy、ZCode、dsh、Kimi、MiMo；Claude Code（含 `claude-kimi`、`claude-mi`）不扫描。mo 不读 `~/.cursor`。

### Claude 插件

读配置目录 `C` 下的 `plugins/installed_plugins.json`、`plugins/known_marketplaces.json` 和 `settings.json` 的 `enabledPlugins`；project 层为仓库 `.claude/settings.json`，local 层为 `.claude/settings.local.json`。回退：`CLAUDE_CONFIG_DIR=C claude plugin list --json`（无 `--scope`，`--available` 才列候选）、`claude plugin marketplace list --json`。`plugin details` 无 JSON、不能选层，不用于定点。

写入：`CLAUDE_CONFIG_DIR=C claude plugin <install|update|uninstall|enable|disable> --scope <user|project|local> NAME@MARKET`，每次一个动词一个 ID。

- `CLAUDE_CONFIG_DIR` 只传给子进程；本版无 `--config-dir`，`--settings` 和 `--scope` 都不能替代它。
- 必须显式 `--scope`，省略会自动选层。project、local 只在真正的仓库中提供，家目录请求 project 直接拒绝。
- 不批量停用、不自动登记市场、不代答提示。市场只登记到本配置目录。
- 安装或启用可能连带依赖，卸载可能清理插件数据，更新可能要求重启，预览说明。依赖拒绝停用时保留原生状态，不代跑建议命令。

读回：按同一 ID 和层重读 `installed_plugins.json` 与该层 `enabledPlugins`。

2.1.332 的市场记录区分 `source` 与可能缺失的 `installLocation`，不把市场名或上游地址当本地位置。普通技能看带出处的 `skillOverrides`，「未配置」与「显式同值」分列。插件技能在 `followsSyncedSkillState` 不为真时只看 `enabledPlugins`，为真时按来源和名称匹配 `skillOverrides`；无法判断时标「待核验」。原生 `/skills` 菜单写入项目 local 层。[插件作用层](https://code.claude.com/docs/en/plugins/install#choose-an-install-scope) · [技能调用设置](https://code.claude.com/docs/en/skills#override-skill-visibility-from-settings)

### Codex 插件

查询：`codex plugin list --marketplace MARKET --json`，`installed[]` 的 `pluginId`、`marketplaceName`、`installed`、`enabled` 区分 ID 和状态，版本可能缺失；`--available` 才列候选。不限定市场时远端失败只在 stderr 警告并返回 0 和部分列表，遗漏项待核验。写入：`codex plugin add NAME@MARKET`、`codex plugin remove NAME@MARKET`，仅限已配置的本地市场；无单插件启停，remove 可能清缓存，remote-global 会改账号状态，不提供。[0.173.0 实现](https://github.com/openai/codex/blob/rust-v0.173.0/codex-rs/cli/src/plugin_cmd.rs)

## Claude Code

一份 mise 管理的 `aqua:anthropics/claude-code` 安装配合若干配置目录，见[三个入口，三条原生命令](../design/claude-code-instances.md#三个入口三条原生命令)。已核对 mise `2026.10.19`。

| 用途 | 原生调用 |
| --- | --- |
| 安装 | 读全局 mise 配置 `[tools]` 的请求，对应安装目录中实际的 `claude`。回退：中性目录 `mise ls --global --json` 与 `mise ls --installed --backend aqua --json`，均带 `aqua:anthropics/claude-code`。不用 PATH shim 代替 |
| 固定 | `mise --cd <中性目录> use --global --pin aqua:anthropics/claude-code@<完整版本>`；本版可能按 `write_targets.tools` 选文件，预览前查清 |
| 升级 | `mise --cd <中性目录> upgrade --global aqua:anthropics/claude-code`；`--global` 含系统请求，有同名系统请求时拒绝。不默认 `--bump`、`--prune`。退出 0 也可能仍是原版本，重读请求、版本和路径 |
| 配置 | 按[配置查询](#配置查询)确认成员；`chezmoi diff --recursive=false -- <目标>` 对未托管目标报 `not managed` 并退出 1，空 stdout 不代表无差异 |

## 应用生命周期

覆盖 Homebrew 和 npm、pnpm 全局直接安装项，不含项目依赖。写命令继承用户环境。

### Homebrew

已核对 `7.0.15-24-g1f8f55c`。由 `brew --cellar`、`--caskroom` 取根后直接读：formula 为 `<Cellar>/<名称>/<版本>/INSTALL_RECEIPT.json`（来源 `source.tap`）；cask 为 `<Caskroom>/<token>/.metadata/INSTALL_RECEIPT.json`（`source.version`）及 `.metadata/<版本>/<时间戳>/Casks/`。回退：`HOMEBREW_NO_AUTO_UPDATE=1 brew list --versions --json`，缺 jq 会转 Ruby，此时停止。

写入：`brew <install|upgrade|uninstall> --formula|--cask <限定名>`，每次一个包，写后按同一前缀、类型和名称重读。同名 formula 与 cask、多前缀、同 rack 多 keg 要区分；argv 无法限定所选 keg 时不写。`node@22` 可以是 formula 名，已装补丁版本不是。升级可能重装依赖方，卸载可能移除依赖，预览说明。[list.sh](https://github.com/Homebrew/brew/blob/1f8f55ce63f7fec6a65ecbf00d032a48d3b7ad80/Library/Homebrew/list.sh) · [cask tab.rb](https://github.com/Homebrew/brew/blob/1f8f55ce63f7fec6a65ecbf00d032a48d3b7ad80/Library/Homebrew/cask/tab.rb)

### npm 与 pnpm

**npm 12.2.2**（mise Node `26.13.1`；Homebrew 的 npm `11.20.0` 只读）：由 `npm prefix -g` 得到 `P`，读 `P/lib/node_modules/<名称>/package.json`，保留 `@scope/name`。回退 `npm ls -g --depth=0 --long --json --ignore-scripts`，本版该选项同时禁止加载 `.npm-extension.*`。写入：`npm install -g --prefix P <包[@版本]>`、`npm update -g --prefix P <包>`（取 wanted，可能降版）、`npm uninstall -g --prefix P <包>`。指向同一安装的两条 npm 按包路径去重。[ls.js](https://github.com/npm/cli/blob/v12.2.2/lib/commands/ls.js)

**pnpm 11.7.0**（独立版）：`pnpm root -g` 是全局布局根而非包路径，每个安装组有自己的 `package.json`；store-dir 须显式配置。回退 `pnpm list -g --depth=0 --json`。写入：`pnpm add -g <包[@版本]>`、`pnpm update -g <包>`（`--latest` 才跨约束）、`pnpm remove -g <包>`。原生按组处理：update 处理匹配 alias 的组，remove 删整组及 bin，add 可能替换同 alias 的组，还可能清理无引用目录。只对直接成员仅为所选 alias 的唯一组升级或移除。store 有缓存不代表已安装。[globalUpdate.ts](https://github.com/pnpm/pnpm/blob/v11.7.0/global/commands/src/globalUpdate.ts)

## mise 与 Node

已核对 `2026.10.19`。`DIR` 按 [mise 项目目录定位](../design/architecture.md#mise-项目目录定位)取得，`FILE` 是声明所在文件的绝对路径；全局对象用中性目录。

读配置文件 `[tools]` 的字面 `node` 请求（全局文件遵循 `MISE_CONFIG_DIR`、`MISE_GLOBAL_CONFIG_FILE`），安装读 `$MISE_DATA_DIR/installs/node/<版本>`。`config ls` 会求值变量和环境，回退时加 `--no-env --no-hooks` 并设 `MISE_OFFLINE=1`：

- `mise --cd DIR config ls --json`：`path`、`tools`、`override`；`override: false` 不证明属于项目。
- `config get --file FILE tools.node`：请求原文，仅 TOML。
- `ls --current --json node`、`ls --installed --backend core --json node`：生效请求与 `install_path`。

归属：中性目录查出的系统、全局、override 文件为基线，重定向到项目内仍按基线。项目入口 `L` 链接解析为 `T`，`T` 留在发现目录 `A` 内且请求唯一才可写，预览显示 `L` 与 `T`；否则显示「无法确定可编辑的 Node 配置声明」。系统、override、`.tool-versions` 和语言版本文件只读。

写入（`unuse` 与 `uninstall` 分开）：

- `mise --cd DIR unuse --no-prune --path FILE node@<请求原文>`。裸工具名会删光该文件的 Node 请求，省略 `--no-prune` 可能清理安装。
- `mise --cd DIR uninstall node@<完整版本>`，保留请求、影响所有引用者。版本缺失时原生会前缀匹配，启动前已装路径须恰为预览的那一条。不用前缀、裸名或 `--all`。

读回：分别重读文件请求和安装路径；删除后重建 shims 失败时报告原生失败及实际效果。[config ls](https://github.com/jdx/mise/blob/v2026.10.19/src/cli/config/ls.rs#L117-L144) · [uninstall](https://github.com/jdx/mise/blob/v2026.10.19/src/cli/uninstall.rs#L221)

## 配置查询

已核对 chezmoi `v2.73.3`。`D` 为无参数 `chezmoi target-path` 返回的 `destDir`，`P` 为 `D` 内目标的绝对路径，越界路径不传给原生命令。

| 用途 | 原生命令 |
| --- | --- |
| 全量列表 | `chezmoi managed --path-style=absolute --nul-path-separator`；全量 `status` 求值所有模板，不安全时标「差异待核验」 |
| 精确成员 | 同上加 `--include=files -- P`（目录用 `--include=dirs`），按完整路径匹配；目录有子项不证明它是文件 |
| 源与差异 | `chezmoi source-path -- P`；`chezmoi status --recursive=false -- P`，`diff` 同形 |

除 `target-path` 外，所有查询都会求值 `.chezmoiignore` 与 `.chezmoiignore.tmpl`。

写入：`chezmoi edit|re-add|add|forget -- P`，`chezmoi apply --destination D --include=files --recursive=false -- P`。保留原生编辑器和确认；dotfiles 的 git 提交不属于配置动作。

- `apply` 只接受 `D` 内单个已托管普通文件；无目标、全量和目录 `apply` 在解析时拒绝，不进界面，也不在无终端路径执行。
- 即使同用 `--include=files --recursive=false`，原生仍可能用源文件替换目标处的非空目录，因此启动前复核目标在 `D` 内且不是目录。启动后的并发替换与直接运行 chezmoi 一致，见[主线](../design/architecture.md#主线)。
- `forget` 以查询成功且成员消失为证据，区分「成员消失」「查询失败」「仍受管理」。本版无终端的 `forget` 会在 EOF 上反复提示。
