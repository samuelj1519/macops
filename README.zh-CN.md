[English](README.md) | 简体中文

# macops (`mo`)

[![CI](https://github.com/samuelj1519/macops/actions/workflows/ci.yml/badge.svg)](https://github.com/samuelj1519/macops/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![macOS: arm64](https://img.shields.io/badge/macOS-arm64-black.svg)](https://github.com/samuelj1519/macops)
[![Rust: 1.100+](https://img.shields.io/badge/rust-1.100%2B-orange.svg)](https://github.com/samuelj1519/macops)

`mo` 是面向 Apple Silicon macOS 的原生工具统一命令行与内联终端界面，用于集中查看和操作本机的命令行应用、终端 Agent、技能与能力包、插件与插件市场，以及 `chezmoi` 托管配置。

## 为什么选择 `mo`

- **一张表看清本机事实**：并发读取 Homebrew、npm、pnpm、mise、`chezmoi`、`gh skill`、Vercel Skills CLI、`claude plugin` 与 Codex 插件，不自建安装数据库。
- **原生工具优先**：只读查询直接读取原生元数据文件；每次写操作先预览可复制的语义原生命令与作用范围，再把真实终端交给原生工具执行，结束后按同一对象键读回结果。
- **没有隐蔽改写**：`mo` 不复制原生载荷，不直接改写工具配置，不叠加假确认框，也不默认注入 `--no-tty`、`--yes` 或 `--force`。
- **保留终端历史的内联界面**：基于 `crossterm`、`unicode-width` 与 `unicode-segmentation` 直接渲染（不依赖 `ratatui`，不切备用屏），命令与原生输出始终留在终端历史中，便于复制与回溯。

## 功能覆盖

| 入口 | 管理对象 | 底层原生工具 / 来源 |
| --- | --- | --- |
| `mo app` | 语言运行时与命令行应用 | Homebrew、npm、pnpm、mise |
| `mo agent` | 终端 Agent 安装与官方 Claude Code（`~/.claude`） | mise、`chezmoi` |
| `mo skill` | 单个技能（默认用户或项目 `.agents/skills`）、调用模式与悬空软链诊断 | `gh skill`、Vercel Skills CLI、本地 `.agents` |
| `mo pack` | 能力包（共享目录或显式单宿主私有根） | `gh skill`、Vercel Skills CLI |
| `mo plugin` | Claude Code（`~/.claude`）与 Codex（`~/.codex`）插件 | `claude plugin`、`codex plugin`、`~/.codex/config.toml` |
| `mo market` | Claude Code 与 Codex 插件市场 | `claude plugin`、`codex plugin` |
| `mo config` | `chezmoi` 受管文件查看、编辑、单文件应用与收回 | `chezmoi` |
| `mo lang` | 界面语言查看与持久化设置（`en` / `zh-CN`） | `~/.config/macops/config.toml` |

## 安装

运行环境要求为 Apple Silicon Mac（`arm64`）。从源码编译需要 Rust `1.100.0+`。

```sh
# 从 GitHub Releases 安装预编译产物到 ~/.local/bin/{mo,macops}
./install.sh --release

# 或从当前源码仓库编译并安装
./install.sh
```

确认 `~/.local/bin` 已加入 `PATH`：

```sh
export PATH="$HOME/.local/bin:$PATH"
```

安装完成后验证入口：

```sh
mo --version
mo --help
```

## 快速上手

直接运行 `mo` 进入内联交互主菜单（支持 `/` 模糊筛选、`Esc` 逐层返回、`q` 在根页面退出）：

```sh
mo                                              # 打开内联交互主菜单
mo app ls                                       # 并列列出 Homebrew / npm / pnpm / mise 应用
mo agent ls                                     # 查看终端 Agent 与官方 Claude Code
mo skill ls                                     # 查看技能、来源、调用模式（auto/manual）与安装落点
mo skill doctor                                 # 诊断 ~/.claude/skills 中的悬空符号链接
mo pack ls                                      # 查看已安装能力包
mo plugin ls                                    # 聚合查看 Claude Code 与 Codex 插件
mo market ls                                    # 聚合查看 Claude Code 与 Codex 插件市场
mo config ls                                    # 查看 chezmoi 受管文件与当次差异
mo pack --help                                  # 离线查看 pack 子命令用法
```

### 预览、脚本与结构化输出

- **只看不跑**：任何写操作附加 `--preview`，仅打印语义原生命令和作用范围，不启动底层工具。
- **无交互精确指定**：使用 `--manager`、`--id`、`--scope`（配置使用目标路径；插件使用 `--host claude|codex` 与 `--layer user|project|local`）消除歧义；无终端且存在歧义时以退出码 `3` 失败并列出候选。
- **高频短动词**：常用子命令同时支持 `ls`、`add`、`update`、`rm` 短别名与 `list`、`install`、`upgrade`、`uninstall`。
- **机器可读输出**：列表、详情与预览支持 `--json` 和 `--format tsv`（数据写入 stdout，诊断写入 stderr）。

```sh
mo config diff ~/.claude/settings.json
mo config apply ~/.claude/settings.json --preview
mo pack install mattpocock/skills --host claude --preview
mo skill ls --mode auto --json
mo plugin ls --host codex --json
mo app ls --format tsv
```

## 语言与配置

`mo` 默认使用英文（`en`），内置简体中文（`zh-CN`）界面文案。语言解析优先级从高到低如下：

1. 命令行参数：`--lang <en|zh>`（例如 `mo --lang zh app list`）
2. 环境变量：`MO_LANG=zh`（支持 `en`、`zh`、`zh-CN`）
3. 配置文件：`~/.config/macops/config.toml`（若 `XDG_CONFIG_HOME` 为绝对路径，则读取 `$XDG_CONFIG_HOME/macops/config.toml`）
4. 内置默认：`en`

使用 `mo lang` 查看或切换默认语言：

```sh
mo lang                      # 查看当前语言、生效来源和配置文件路径
mo lang --json               # 以 JSON 输出语言状态
mo lang zh --preview         # 预览向 config.toml 写入 lang = "zh-CN"
mo lang zh                   # 将默认语言持久化为简体中文
mo lang en                   # 切回默认英文
```

将 `NO_COLOR` 设为任意非空值时关闭 ANSI 色彩，但保留原有布局与状态符号（空值 `NO_COLOR=""` 不生效）。

## 安全红线与退出码

- **单文件 `config apply`**：`mo config apply` 必须指向实际 `chezmoi` `destDir` 内的单个文件；无目标、目录或全量 `apply` 在启动前以退出码 `4` 拒绝。
- **语义不混淆**：mise 的 `unuse`（移除配置请求）与 `uninstall`（删除已安装版本）保持独立；跨管理器同名对象并列展示，不静默合并。
- **防止参数注入**：用户提供的目标与标识始终按位置参数或 `--` 之后的值传递，不会被原生命令解析为选项。
- **严格范围隔离**：官方 Claude Code（`~/.claude`）不扫描 `~/.agents/skills`；`mo` 不读取 `~/.cursor`，也不读写旧状态目录 `~/.local/state/macops`。

脚本可用 `--json` 只读预览，直接读取 `argv` 和 `cwd`。对于有版本的 mise Agent，`mo app show --id <ID@VERSION> --manager mise --json` 在 `action_targets` 分列升级和卸载所用的对象键。核验失败时，`mo` 只读重查一次。退出 `5` 后请先查看原对象，再决定是否重新执行。

| 退出码 | 含义 |
| --- | --- |
| `0` | 成功，或交互浏览会话正常退出 |
| 原生退出码 | 原生命令已启动时原样透传其退出状态（例如 SIGINT 为 `130`） |
| `1` | 领域错误，包括技能参数不全、需要交互交接或卸载后确认技能仍在 |
| `2` | 用法或参数错误 |
| `3` | 对象存在歧义且无交互终端可供选择 |
| `4` | `mo` 写前保护拒绝执行（无目标或全量/目录 `apply`、路径越界、目标类型改变或对象键不再唯一） |
| `5` | 原生写入后读回仍待核验，或 `skill doctor --fix` 有未核验项或清理失败。此码不能证明已执行写入。 |
| `6` | 原生程序未能启动，或退出状态未知 |

## 面向 AI Agent 使用

仓库内置 [mo 专用 Skill](skills/mo/SKILL.md) 与 [命令参考](skills/mo/references/commands.md)。推荐能力由 Skill 承担，CLI 本身不提供 `recommend` 子命令：Agent 基于本机只读事实提出具体的 `mo` 或原生命令，先用 `--preview` 核对，经用户授权后执行并读回验证。

## 开发与验证

仓库使用 [`justfile`](justfile) 作为统一任务入口（未安装 `just` 时可直接运行 `justfile` 中对应的 `cargo` 与 `python3` 命令）：

```sh
just check          # 快速内循环：rustfmt 检查与严格 Clippy（-D warnings）
just test           # 全目标快速测试：单元、属性、状态机不变量、离线契约与文档测试
just health         # 架构边界、代码行数预算、workspace lint 继承与双语词表检查
just ci             # 本地完整 CI 门禁：check + test + health + 公开源码与工具脚本测试
just deny           # 依赖漏洞、禁止项、许可证与来源审计（cargo-deny）
just native         # 本机真实宿主与 PTY 验收测试（#[ignore = "native"]）
just release        # 构建优化后的 release 二进制
```

## 文档索引

- [简体中文文档目录](docs/zh-CN/README.md)（[English Docs Index](docs/README.md)）
- 产品与设计：[产品方案](docs/zh-CN/design/native-first-rebuild.md) · [界面与交互](docs/zh-CN/design/interaction.md) · [终端视觉与交互](docs/zh-CN/design/terminal-ui.md) · [技术架构](docs/zh-CN/design/architecture.md) · [技能与插件](docs/zh-CN/design/skills-and-plugins.md) · [Claude Code 实例](docs/zh-CN/design/claude-code-instances.md) · [终端 Agent 发现](docs/zh-CN/design/terminal-agent-discovery.md)
- 开发与验证：[实施计划](docs/zh-CN/development/native-first-rebuild-plan.md) · [复核与验收](docs/zh-CN/development/verification.md) · [不变量与属性测试](docs/zh-CN/development/invariants-and-proofs.md) · [原生命令参考](docs/zh-CN/development/native-tools.md)
- 项目治理（英文）：[Contributing](CONTRIBUTING.md) · [Security Policy](SECURITY.md) · [Changelog](CHANGELOG.md)

## 许可证

本项目基于 [MIT 许可证](LICENSE) 开源。
