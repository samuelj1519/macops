# 第 6 步技能与插件的预览、交付和读回

> 模型已冻结，不再扩充。已知漂移见[模型冻结与漂移教训](../../invariants-and-proofs.md#模型冻结与漂移教训)。

预览后，所选仓库可能失效，另一个宿主也可能新装了同名能力。前者可能使原命令失去目标，后者只影响详情中的观察事实。原命令退出后，其他进程还可能改变插件启用状态或市场记录。事件顺序影响能否交付、能显示哪些事实，以及是否还有适用的下一步，适用 DevNorm §3.2.1。[模型输入](SkillPluginDispatch.tla) · [真实入口场景](../../verification.md#真实入口场景)

当前检查结果见[模型验证记录](../README.md)。

## 一次操作的边界

用户从已核实支持的动作中选一个对象。mo 绑定「管理器、原生标识、范围」并显示预览，目标有效时只向该原生工具交付一次。外部进程可在预览后改变仓库和读取到的其他宿主事实。交付前已知目标失效时结束本次操作，用户可重新选择并预览。交付后由原工具处理执行期间的变化，无目标锁。mo 等候原命令退出，再从原键只读核实结果。模型中的状态只描述这一次动作，不保存到本机。

| 配置 | 初态和有限输入 | 要在官方结果中核对的相反路径 |
| --- | --- | --- |
| [Scope.cfg](Scope.cfg) | 用户技能以 Skills CLI 的来源及成员指定，项目技能以 gh skill 的来源及成员指定。Claude 的 user/project/local 和 Codex 用户范围分别选中本宿主的插件。项目 A、项目 B、家目录和普通目录可区分。Claude 的两个目录以 `kimi`、`mi` 表示。 | 真仓库中的项目请求能预览。家目录或普通目录的项目请求直接进入 `badRequest`。只预览为零次交付。预览后仓库身份不变则原键只交付一次。变为另一仓库、不能证实仓库、目标超界或无法定位、用户或项目的技能根在同路径下已被替换、Claude 配置目录指向另一套或同路径下已换为另一目录时，已预览的相关写入为零。单纯改变与用户层无关的仓库归属，用户目标与命令仍相同时，用户层动作照常交付。 |
| [Readback.cfg](Readback.cfg) | 固定一项已可定点的 Claude 项目插件动作。两个配置分别读出同一插件的安装、启用及市场路径，另读各套中一项普通技能的 `skillOverrides`。逐套比较插件自带技能的原值和有效结果，在[真实入口场景](../../verification.md#真实入口场景)核对跟随与未跟随同步技能状态的两支。 | 原生成功、同键效果已核实、下一步可执行时才显示一对命令。原生非零但部分效果可见、退出状态未知、目标未变、下一步已完成或无法确定时，均保留各自结果且无写命令提示。原目录已替换时保持待核验。首次读不到原键时可停止，也可只读重查。重查仍不可读时只留诊断；取得新结果后按本次读到的效果和下一步适用性判断。各分支累计只交付一次。 |

`ScopePreserved` 对照初始请求的层、预览键、实际交付键和交付次数，同时检查已拒绝的输入及已经失效的目标。启动前核对和交接用一个模型动作表示，未假定两者之间有文件系统原子性。（原 `UnrelatedFacts.cfg` 因 `s.shown` 恒为空集属空转不变量，已移除；无关同名隔离由集成契约测试直接验收。）

`SameKeyReadback` 检查查询键仍是交付键，并分别核对原生退出状态和同键效果。首次读不到原键（`unread`）时进入 `pending`。若选 `Requery`，环境给出一次新读回结果。仍不可读或原目录已替换时，经 `ReadUnknown` 以 `unverified` 结束。读到原键时，只有 `ReadOK` 能把新结果记入 `observed`。已知原目录被替换时，重查替代目录不能恢复原键身份。重查沿用原生写命令的退出状态。`UnreadIsDiagnostic` 要求原键不可核实时始终没有写命令提示，且不能标为已核实；待核验时不展示漂移结论。`PairedHint` 检查已核实的效果、原生退出状态和下一步适用性，条件齐全才出现指向同一独立动作的 mo 用法和原生命令。

`FreshComparison` 仅在原键效果有可读结果时核对两套详情及来源。邻项新卸载或停用、普通技能的 `skillOverrides` 改为关闭、市场指向另一套的目录，刷新后应分别出现对应的差异。若只有邻项的普通技能调用方式不可读，该字段显示未知，其余可读字段仍可见。邻项的市场路径不可核实时，单列该套为未知，不计作指错。两套市场各指向自己的目录都正常；两套最终指向同一路径时，仍能指出指错的那套。工作流在终态才有自环，运行时假定原生进程最终退出、已可进行的步骤最终推进；三组分别检查非终态死锁与 `Terminates`。

范围以解析后的身份表示。模型固定了原生版本、调用方式、可执行文件、选中的插件或技能及可查询的目录，不规定参数拼写。Scope 中的「家目录」包含家目录无论被标成何种项目时都不允许的项目请求。「目标超界」表示已经发现所选技能落点越界，或所选插件动作无法维持其预览范围。「另一个配置」表示解析到了有效但没有选中的配置。预览时已存在并已绑定身份的共享技能根或 Claude 配置目录被同路径替换，各自有对应事件；此时三元键的可读路径相同，原目录身份已经失效。尚不存在的技能目录可由原工具在合法落点新建。UnrelatedFacts 只枚举对所选动作没有因果影响的同名或对应关系。Readback 用两套 Claude 代表所选范围与同名邻项，独立变更可发生在两次查询之间。读回成功且无需下一步、查询失败及原生命令失败的代表路径不展开为所有取值的笛卡尔积。丢失目录身份时，即使对替代目录的查询能成功，也不能据此确认原对象的效果。

## 官方终端运行与留证

在能使用项目既有 Java 和 TLC 的官方终端，从仓库根运行下列命令。每次创建新的隔离目录，记录输入指纹、环境、各配置的完整输出和退出码。

```sh
(
  set -eu
  model_dir="$PWD/docs/development/models/skill-plugin-dispatch"
  run_dir=$(mktemp -d /private/tmp/macops-skill-plugin-dispatch.XXXXXX)
  cd "$run_dir"
  cp "$model_dir/SkillPluginDispatch.tla" "$model_dir/Scope.cfg" "$model_dir/Readback.cfg" "$model_dir/view.mjs" .
  shasum -a 256 SkillPluginDispatch.tla Scope.cfg Readback.cfg view.mjs > inputs.sha256
  export JAVA="$HOME/.local/share/mise/installs/java/temurin-25.0.5+8.0.LTS/bin/java"
  export TLA2TOOLS="$HOME/.local/share/mise/installs/http-tla2tools/1.7.4/tla2tools.jar"
  entry="${DEVNORM_SKILL_DIR:-$HOME/.agents/skills/devnorm}/references/methods/statechart/scripts/statechart"
  printf '结果目录 %s\n' "$run_dir"
  sh "$entry" --check-environment > environment.log 2>&1
  result=0
  for part in Scope Readback; do
    rc=0
    sh "$entry" SkillPluginDispatch.tla --config "$part.cfg" --view view.mjs --out "$run_dir/$part" > "$part.log" 2>&1 || rc=$?
    printf '%s\t%s\n' "$part" "$rc" >> exits.tsv
    if [ "$rc" -ne 0 ]; then result=1; fi
  done
  exit "$result"
)
```

每组保留 TLC 原始输出、性质结果和运行状态。状态图合并时，对照事件顺序和原始状态核对可达路径。图超过预算时记录限制。

实际路径及链接、仓库判断、Skills CLI 的包和成员选择器、各宿主具体命令与原生设置、进程和文件副作用、正式终端归还和退出码须在隔离真实入口中对照。详见[真实入口场景](../../verification.md#真实入口场景)。
