# 第 5 步 Claude Code 范围模型

> 模型已冻结，不再扩充。已知漂移见[模型冻结与漂移教训](../../invariants-and-proofs.md#模型冻结与漂移教训)。

三入口每次查询都读取原生事实。列出范围后，另一进程可能更换配置目录，也可能只改变该范围的发现来源。两种变化对已预览命令的影响不同，适用 DevNorm §3.2.1。[ClaudeScopes.tla](ClaudeScopes.tla) 用两个有限配置分别检查列表与一次原生交付。复跑结果见[模型验证记录](../README.md)。

## 列表的两项来源

[Listing.cfg](Listing.cfg) 固定一份已由 mise 证实的全局安装，以及同一合成家目录下的四个不同配置目录。取这次查询的原生事实为输入，三个入口各自生成用户可见的行。模型将三套配置保持为「文件受管且已落地」，对第四套 `kimi` 枚举下列组合。实际验收还应在两次独立查询之间增删目录，证明发现规则适用于新增配置。[第 5 步验收](../../verification.md)

| 事实 | 模型取值及含义 |
| --- | --- |
| chezmoi 证据 | `settings` 表示精确的 `settings.json` 文件受管；`treeOnly` 表示目录本身或其下其他成员受管，但该文件不受管；`none` 表示成功查询后无受管证据；`unread` 表示查询失败或不足。 |
| 本机文件 | `yes`、`no`、`unread` 表示核实存在、核实缺失、无法核实。目录与文件身份、类型和越界的具体检查见方案与真实入口验收。 |

`ViewsAgree` 检查 `app` 的父安装键唯一，各范围行给出配置名和目录，`agent` 的每个配置都带同一安装键与对应目录，二者按至少一个肯定来源显示范围。`config` 的这组文件只列精确受管的目标键。因此源码有文件而磁盘尚无文件时仍可列出该目标。目录下仅有其他成员或仅在磁盘上发现文件时，不能由范围行制造一条受管文件记录。`EvidenceVisible` 检查行内分别保留范围托管、文件托管、磁盘存在三项证据。某一来源未知时仍报告该项查询诊断，即使没有足够证据显示范围。稳定夹具下可逐项比较三个入口。分别查询时原生事实可以变化，无须原子读取两项来源，也不维护跨命令快照。

## 预览、交付与读回

[Dispatch.cfg](Dispatch.cfg) 选定 `kimi` 配置内一项已安装、已启用且能在 `user` 层定点的插件，同名插件也存在于 `mi`。预览绑定共享可执行文件、工作目录、原生插件标识、配置目录及其身份和原生 `user` 层，命令为 `CLAUDE_CONFIG_DIR=<claude-kimi 的绝对目录> claude plugin disable --scope user demo@fixture`。两套配置足以区分写往原目标和误写邻项。

| 事件顺序 | 核对的模型路径及预期结果 |
| --- | --- |
| 范围全部符合、仅目录受管、仅磁盘有文件、来源查询失败 | `List` 后分别核对 `app`、`agent`、`config`、`unread`。可展示一方已查实的事实；查询未知不能当作确认缺失，列举差异不产生修复写入。 |
| 显示预览后只看；或两项来源只余其一，目录和插件仍可定点；或只有邻项变化 | `PreviewOnly` 的写次数为零。`BeforeStart` 取 `stable`、`onlyManaged`、`onlyDisk`、`neighbor` 时，`Dispatch` 按原预览仅交付一次。邻项仅会出现外部进程自己的变化。 |
| 两项发现依据都消失、插件变为多项或查不全、配置名指向另一目录、同路径下目录被替换、可执行文件或工作目录改变 | `BeforeStart` 后必须走 `Refuse`。原写调用为零，不能改目标、沿同一路径写到替代目录或尝试其他配置。 |
| 原命令结束，原键仍可查；或读回失败、同路径已换目录 | `NativeReturns` 将退出状态、实际启用状态及原目录身份是否仍成立分开枚举。`ReadOK` 只呈现原键实际效果；`Unread` 后待核验，可结束或 `Requery` 只读一次。原键已失效时只能保留待核验。 |

`ExactDispatch` 检查允许与拒绝的相反结果、实际交付的命令和键、写次数及邻项。`SameKeyReadback` 检查读回对象、实际可见的效果，以及界面是否保留原生退出状态。启动前的最后一次核对与交付合为一个模型动作。交付后原生程序按实际情况执行，无目标锁。模型假定已能继续的步骤最终推进、已启动的原生命令最终结束；两组配置只允许终态自环，并检查非终态死锁和 `Terminates`。一次读回失败后再查一次代表用户只读恢复。本模型不限定用户日后再次查询的次数。

此处固定已核实的共享安装、默认且与家目录相同的目标根、一个可定点的 `user` 动作。配置来源不同根、路径与链接解析、原生程序是否真正按目录分隔、CLI 输出、网络与文件副作用以及 TTY 行为须由隔离真实入口验证。全局 pin 和独立的 `re-add` 按方案另做命令记录及前后对照。终端归还和退出码其余分支沿用[应用生命周期模型](../app-lifecycle/README.md)。模型对某次查询失败采用整项未知，真实入口须保留已证明的逐项证据。

## 官方终端运行方法

从仓库根目录运行，每次创建新的空目录。以下命令使用本机既有工具，复制并记录三个模型输入及视图的指纹，分别保留两组运行的日志与退出码。

```sh
(
  set -eu
  model_dir="$PWD/docs/development/models/claude-scopes"
  run_dir=$(mktemp -d /private/tmp/macops-claude-scopes.XXXXXX)
  cd "$run_dir"
  cp "$model_dir/ClaudeScopes.tla" "$model_dir/Listing.cfg" "$model_dir/Dispatch.cfg" "$model_dir/view.mjs" .
  shasum -a 256 ClaudeScopes.tla Listing.cfg Dispatch.cfg view.mjs > inputs.sha256
  export JAVA="$HOME/.local/share/mise/installs/java/temurin-25.0.5+8.0.LTS/bin/java"
  export TLA2TOOLS="$HOME/.local/share/mise/installs/http-tla2tools/1.7.4/tla2tools.jar"
  entry="${DEVNORM_SKILL_DIR:-$HOME/.agents/skills/devnorm}/references/methods/statechart/scripts/statechart"
  printf '结果目录 %s\n' "$run_dir"
  sh "$entry" --check-environment > environment.log 2>&1
  result=0
  for part in Listing Dispatch; do
    rc=0
    sh "$entry" ClaudeScopes.tla --config "$part.cfg" --view view.mjs --out "$run_dir/$part" > "$part.log" 2>&1 || rc=$?
    printf '%s\t%s\n' "$part" "$rc" >> exits.tsv
    if [ "$rc" -ne 0 ]; then result=1; fi
  done
  exit "$result"
)
```

分别核对两组的 `tlc.out`、报告、性质清单和运行状态。视图按阶段合并显示，分支的来源、目录、动作和结果仍在原始状态中。按上表核对正常、拒绝及只读恢复分支的可达证据。若图因预算省略或合并后无法辨认分支，保留限制并从原始状态图或定向可达性见证取证。反例及修订后的运行各用新目录。沿图复核和真实入口验收分别记录。


## 官方 TLC 记录

按本页命令运行 DevNorm 4.0.0。当前结果见[模型验证记录](../README.md)。
