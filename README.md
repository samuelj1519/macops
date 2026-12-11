# macops (`mo`)

`mo` 是面向 Apple Silicon macOS 的本机开发工具统一入口，用于集中查看和操作本机的命令行应用、终端 Agent、技能与能力包、插件与插件市场，以及 `chezmoi` 托管配置。

`mo` 不自建安装数据库，不复制原生载荷，也不直接改写工具配置。所有状态来自当次原生读回；每次写操作先展示可复制的语义原生命令与作用范围，再把终端交给原生工具执行，结束后按同一对象键读回结果。

## 覆盖范围

| 入口 | 管理对象 | 底层原生工具 / 来源 | 别名 |
| --- | --- | --- | --- |
| `mo app` | 语言运行时与命令行应用 | Homebrew、npm、pnpm、mise | — |
| `mo agent` | 终端 Agent 安装与 Claude Code 多配置范围 | mise、chezmoi | — |
| `mo skill` | 单个技能（默认用户或项目 `.agents/skills`） | `gh skill`、Vercel Skills CLI、本地 `.agents` | `mo cap skill` |
| `mo pack` | 能力包（共享目录或指定宿主私有根） | `gh skill`、Vercel Skills CLI | `mo cap pack` |
| `mo plugin` | Claude Code / Codex 插件 | `claude plugin`、`codex plugin` | `mo agent plugin` |
| `mo market` | Claude Code / Codex 插件市场 | `claude plugin`、`codex plugin` | `mo agent marketplace` |
| `mo config` | `chezmoi` 受管文件查看、编辑、单文件应用与收回 | `chezmoi` | — |
| `mo tldr` | 任意子命令的离线用法速查 | 内置命令树（离线零启动） | — |

## 安装

需要 Apple Silicon Mac（`arm64`）与 Rust 工具链（从源码构建）：

```sh
# 从当前源码编译并安装到 ~/.local/bin/{mo,macops}
./install.sh

# 或从 GitHub Releases 安装预编译产物
./install.sh --release
```

安装完成后运行 `mo --version` 与 `mo --help` 验证入口。

## 快速上手

直接运行 `mo` 进入内联交互主菜单（不切备用屏，保留终端历史；支持 `/` 模糊搜索、`Esc` 逐层返回、`q` 在根页退出）：

```sh
mo                                              # 打开交互主菜单
mo app list                                     # 并列列出 Homebrew / npm / pnpm / mise 应用
mo agent list                                   # 查看终端 Agent 与 Claude Code 配置范围
mo skill list                                   # 查看技能、来源与落点
mo pack list                                    # 查看已安装能力包
mo plugin list --manager codex-plugin           # 查看 Codex 插件
mo market list --manager codex-plugin           # 查看 Codex 插件市场
mo config list                                  # 查看 chezmoi 受管文件与当次差异
mo tldr pack                                    # 离线查看 pack 子命令用法
```

### 预览、脚本与结构化输出

- **只看不跑**：任何写操作加 `--preview` 仅打印语义原生命令和作用范围，不启动原工具。
- **脚本精确指定**：用 `--manager`、`--id`、`--scope`（配置用目标路径，Claude 插件另可用 `--profile`、`--plugin-scope`）消除歧义；无终端且存在歧义时以退出码 `3` 失败并列出候选。
- **机器可读输出**：列表与预览支持 `--json` 和 `--format tsv`（stdout 输出数据，诊断写 stderr）。

```sh
mo config diff ~/.claude-kimi/settings.json
mo config apply ~/.claude-kimi/settings.json --preview
mo pack install mattpocock/skills --profile claude-kimi --preview
mo app list --json
```

## 设计边界与安全红线

- **原生工具优先**：只读列表优先直读原生元数据文件并用 `std::thread::scope` 并发，写操作将终端直接交还原生命令，不叠假确认框，不默认注入 `--no-tty` / `--yes` / `--force`。
- **单文件 `config apply`**：`apply` 必须指向实际 `destDir` 内的单个文件；无目标、目录或全量 `apply` 在启动前以退出码 `4` 拒绝。
- **语义不混淆**：mise 的 `unuse`（去掉配置请求）与 `uninstall`（删除已装版本）保持独立；同名对象跨管理器并列展示，不静默合并。
- **范围隔离**：Claude 入口（含 `claude-kimi`、`claude-mi` 等配置）不扫描 `~/.agents/skills`；不读取 `~/.cursor`；不读写旧状态目录 `~/.local/state/macops`。
- **统一退出码**：`0` 成功；原生命令已启动时原样透传原生退出码；`2` 用法错误；`3` 无终端且有歧义；`4` `mo` 拒绝执行；`5` 已写入但读回待核验；`6` 原生未启动或状态未知。

## 面向 AI Agent 使用

仓库内置 [mo 专用 Skill](skills/mo/SKILL.md) 及[命令参考](skills/mo/references/commands.md)，用于指导 Agent 基于本机只读事实推荐并核验 `mo` / 原生命令，CLI 本身不含 `recommend` 子命令。

## 开发与验证

仓库使用 [`justfile`](justfile) 作为统一任务入口（未安装 `just` 时可直接运行 `justfile` 中对应的 `cargo` / `python3` 命令）：

```sh
just check          # 快速内循环：rustfmt 与严格 Clippy（-D warnings）
just test           # 全目标快速测试：单元、属性、状态机不变量与离线契约
just ci             # 本地完整 CI 门禁：check + test + 公开源码与工具脚本测试
just deny           # 依赖漏洞、禁止项、许可证与来源审计（cargo-deny）
just native         # 本机真实宿主与 PTY 验收（#[ignore = "native"]）
just release        # 构建优化后的 release 二进制
```

## 文档索引

- [项目文档总目录](docs/README.md)
- [产品方案](docs/design/native-first-rebuild.md) · [界面与交互](docs/design/interaction.md) · [终端视觉与交互](docs/design/terminal-ui.md) · [技术架构](docs/design/architecture.md)
- [实施基线与防膨胀预算](docs/development/native-first-rebuild-plan.md) · [复核与验收标准](docs/development/verification.md) · [不变量与属性测试](docs/development/invariants-and-proofs.md)
- [MIT 许可证](LICENSE)
