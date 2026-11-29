# macops 全产品流程与复杂度审计

**建议把日常使用收敛为三件事：找到一份对象、对选中的对象做一次改动、查清上一次操作。** 软件、配置、Agent 和能力是清单的四种视图。用户从任何视图进来，都应得到相同的对象身份、可做的事、变更理由和结果。现有代码已经有观察快照、原生适配器和操作存储，最有价值的改造是删掉围绕它们多次选择对象、解释目标和判定结果的代码。[完整重构方案](product-flow-refactor.md)

## 调查范围与依据

审计基线为 `11066791e6c533a3c4e4be054706acee97a86116`。从 Clap 命令树、真实二进制帮助、业务流程、持久数据和实际写入入口交叉追踪。下面的定位指这个提交下的函数。统计用 `git ls-files 'crates/app/src/*.rs'` 所列文件逐一计算物理行，含注释与空行。一个 workspace 成员内有 184 个生产 Rust 文件、81,511 行。较集中的目录为 agent（25 个文件、13,691 行）、capability（17 个、9,214 行）、config（14 个、7,647 行）。这些数字用来界定调查面积；判定重复需要两个调用方承担同一决定的证据。[命令语法](../../crates/app/src/cli.rs) · [现状模块图](architecture.md) · [数据位置](storage.md)

本轮用已安装的 0.6.0 二进制、空的临时 HOME 和重定向输入观察了根帮助、history、recover、dirs 及四种 resources。四种资源查询已经返回同形快照，包括 resources、coverage、incomplete，查询结束后临时 HOME 仍为空。初次用 shell 启动器并替换 HOME 时找不到该 HOME 下的后端；直接用已安装的可执行文件复验。另一个可复现的文档偏差是重定向裸 `mo` 打印帮助，当前查询指南把它写成清单。此处以运行结果和源码为兼容基线。其余路径主要依据源码、已有行为测试和仓库内验收记录，未对真实软件、配置或凭据逐项做写入试验。[入口](../../crates/app/src/lib.rs) · [查询指南](../commands/utility.md) · [上一轮技能升级实测](../development/unified-skill-upgrade-task.md)

**实际反例。** 在独立合成 HOME 中，用仓库的假 chezmoi 提供 cfg001 至 cfg081，以实际 0.6.0 可执行文件执行 `config enroll` 和 `config list --refresh`。刷新报告 count=81、shown=80、truncated=true、incomplete=false。缓存确有 cfg081。`config where cfg080` 命中 1 项，`cfg081` 和不存在的 `cfg082` 却都返回 0 项，均 exit 0。三次搜索均未改变缓存或新增原生调用。首次沙箱内原生进程组观察受限，完整复现来自宿主权限下的同类隔离夹具。执行文件 SHA-256 为 `97d17190d8b02efda8a8960d2cd1d63c8fa47adb49f76111f43f4d89305123cf`。原因是 `cache_result` 先把路径限制为 80 项，`Config::Where` 再从 `candidates.shown` 过滤。这是展示决定改变业务结果的直接证据。[配置查询](../../crates/app/src/config/chezmoi_native.rs) · [限量函数](../../crates/app/src/policy/metadata.rs) · [原生夹具](../../crates/app/tests/cli/chezmoi_native.rs)

## 用户实际在做什么

**查找**以证据或手动指引结束。**变更**以一个具体目标的预演、取消、已满足或执行结果结束。**核对**以原操作的结果、仍待处理的原因或可另行确认的下一步结束。一个命令可跨越两条主线，例如推荐先提供选项，用户选中可执行项后才进入变更。表中命令是现有覆盖面，不是新 CLI 草案。

| 用户场景与现有入口 | 主线与实际责任 | 必须保留的区别 |
| --- | --- | --- |
| 到陌生机器上找工具或配置。裸命令、`search`、直接输入名称、四类列表、详情、`resources`、`dirs` | 查找。投影本机对象、声明、安装目录与观察范围，按名称筛候选或按 ID 定位 | 同名可以有多份，项目视图可以只声明依赖。目录不在已扫描范围不能报“未安装” |
| 看到公开仓库或软件名，想知道怎么装。推荐、本机 evidence、GitHub、可选模型、市场查询 | 查找 → 选择后变更。推荐解释证据，选中的可执行安装交回对应适配器；仅有说明时给原生操作指引 | 用户文档和模型文本无执行权限。Cursor 在线市场查询是显式动作，可能更新原生缓存 |
| 核对或更新一批软件。`app discover/doctor/refresh/outdated/install/upgrade/uninstall` | 查找或变更。刷新写索引；outdated 消费索引；单项操作解析具体管理器与安装位置，批量对可维护实例逐项安排 | 安装、当前激活、可用版本和固定版本是不同事实；预演批量时不触发真实刷新 |
| 保留不同渠道的软件。Brew formula/cask、npm、mise、Bun、Cargo、本地命令配方；uv、rustup、conda、本机 bundle/管理器 | 查找 → 支持时变更。Brew、npm、mise 按根绑定；已声明配方按限定动作执行。环境、观察项可只提供详情与指引 | uv 仅被动观察或接管基线，零 uv/Python 调用；观察到应用束不等于可卸载；命令配方保留独立 argv |
| 把已经装好的包纳入管理。`app adopt`、`--id`、`--bind-recipe`、`skill adopt` | 变更 mo 自有记录。核对身份与现状后保存基线；绑定受支持的维护配方另有条件 | 接管不代表重新安装，也不自动扩大权限。相同 npm 包名的两个 prefix 是两份对象 |
| 操作系统服务。`app service list/check`、`app start/stop` | 查找或变更。当前是已声明的 PostgreSQL 服务；Homebrew 提供观测及执行，mo 限制用户域并复查 | 展示 running 不足以认定整个 start/stop 后置条件成立 |
| 共用一个 Claude CLI、维护多套配置。`agent tools/add/install/upgrade/launch/uninstall`、`--local` | 查找运行版和配置；变更指定工具、登记/归档档案；launch 交接给实际客户端 | 工具、入口名、原生 profile 和配置目录分开。无参数 agent upgrade 目前检查配置差异；归档只针对 mo 管理的单独配置 |
| 配置认证或推荐模型。`agent credential list/check/add/activate`、`recommend --setup` | 前者查元信息或给原生工具指引；后者变更 mo 自己的推荐设置与钥匙串绑定 | 模型连接测试、保存、绑定/轮换和中断收口有独立授权与锁，凭据值不进入通用结果 |
| 想给所选 Agent 安装、更新或移除同一个仓库。`skill install/upgrade/uninstall`、`--agent`、`--shared`、`@REF`、`--revision` | 变更。用户选消费方；mo 识别实际安装、解析来源、预演影响；Skills CLI 或客户端实施 | 共享目录每个变化成员一次；独立 profile 各自核验；仓库目标和按成员维护的固定配方有不同意图 |
| 已装插件要启停、换市场或续装。`skill enable/disable`、`--switch-source`、`agent resume` | 变更或核对后继续。先核验当前注册、载荷、来源和目标 profile，适配器决定所需原生步骤 | 已声明、目录可见、已安装、启用和会话已加载分别有证据；换源和更新插件是两个外部效果 |
| 审核现有来源、定制技能和共享字段。`skill doctor/refresh/outdated/sync/policy`、`--recipe`、`--only/--all`、`skill plugins list/check/upgrade` | 查找、变更或核对。分别涉及索引、固定配方、受管链接、调用策略、共享配置字段、历史来源和受限本地插件重装 | 选 Agent 和选成员是两条不同的选择轴。显式本地插件配方有固定实例、版本和重装资格，不能复用通用安装授权 |
| 想知道文件从哪里来、是否有差异。`config enroll/list/where/source-path/status/diff/verify` | 登记范围是变更；列表可读缓存；显式刷新写索引；原生查询由 chezmoi 解释配置 | 来源文件与实际目标分开；静态扫描不能解释模板、过滤和 hooks。覆盖不全要可见 |
| 应用一项配置、接管文件或去掉管理。`config apply/adopt/forget/restore/reconcile` | 裸 reconcile 只查配置差异，指定 TOOL 才请求对账。其余维护动作进入变更；chezmoi 执行适用的原生行为，mo 管理特定源文件的发布与旧备份 | forget 保留本地目标；旧 restore 的对象是有备份的事务；原生 apply 不能承诺通用撤销 |
| 终端关闭后想知道改成了没有。`history`、`recover [ID]`、`--mark-failed`、原命令重试 | 核对。回到原操作、原作用域和原适配器，复查进程与后置证据。需要继续执行的新步骤另进变更 | 人工确认记为失败、补写已完成回执、允许继续下一步，是三种不同结果 |
| 在另一环境核对声明或处理旧数据。`manifest export/plan/replay`、`migrate preflight/run/verify/recover`、`cleanup` | export/plan/preflight/verify 查找；replay/run/cleanup 变更；原迁移恢复走核对 | 当前 replay 只允许符合条件的单个 npm 项。迁移和缓存均有 mo 自有归属；用户原目录和待恢复材料不能当缓存删 |

公开命令、兼容别名、高级选项及退出码以 [命令参考](../commands/README.md) 和各域帮助为准。内部 worker、原生 worker 和 npm 观察入口属于进程协议。安装脚本、制品校验、CI、快进集成和发布属于交付工具链，位于日常三条主线之外。[原生配方契约](../commands/native-plugin-recipes.md) · [工程入口](../development/verification.md)

## 已定位到代码的复杂度

下表给出可以动手核实的决策点。优先级按对用户的影响、能否局部替换以及错误写入的风险排列。“合并”指去掉一处重复决定；“隔离”指继续使用专门实现并收窄调用入口。需要新增能力支持或用户授权才能删除的路径单列在后。

| 优先级、现象 | 代码中的触发原因 | 处理及防止误删的例子 |
| --- | --- | --- |
| 首先修，DevNorm 同一变更显示两种解释 | portfolio 的 `apply_sites` 先调用 `preview` 再补共享行；`perform_with` 有 shared 和 physical 两种回填；`batch_text` 有版本优先、SHA 后备逻辑。native_skills 的共享计划从成员 `SKILL.md` 汇总版本，换提交不取目标发布版本。原生插件走 `Offer::plugin_info` | 当前/目标各构造一次带来源的版本事实。显示同一模型；同版本不同提交可更新。混合成员保留明细，具体算法见方案。 [批量流程](../../crates/app/src/skills/portfolio.rs) · [共享计划](../../crates/app/src/skills/native_skills.rs) · [插件清单](../../crates/app/src/agent/plugin_install.rs) |
| 首先修，写结果受输出模式影响 | `lib::report_result_versions` 仅在部分非 JSON 实际操作中调用；`operations::report_result_versions` 从结果/证据补版本；`policy::cli` 依据命令和 JSON 键判断是否需处理。终端和普通文本又分别归纳状态 | 操作产生一次类型明确的结果；程序退出码、人类视图和 JSON 投影都取该结果。保留现有脚本包装和退出码。 [入口](../../crates/app/src/lib.rs) · [输出](../../crates/app/src/output.rs) · [状态映射](../../crates/app/src/policy/cli.rs) |
| 优先合并，入口决定谁写 | `lib::run_pipeline` 连续向多个处理器询问能否处理；`portfolio::routed/run` 分别解释交互、选择和兼容参数。TUI 有直接写路径，`run_inventory_command` 又重建 Cli。推荐也有单独的分支选择 | 在输入边界完成语法归一，将具体用户选择传给一个领域入口；按资源来源选 owner。保留终端补选、非交互缺参数拒绝、旧成员选择和推荐的手动指引。 [入口](../../crates/app/src/lib.rs) · [终端](../../crates/app/src/terminal.rs) · [推荐](../../crates/app/src/recommend/mod.rs) |
| 优先合并，操作资格散在多份命令表 | `may_request_confirmation`、`writes_managed_state`、`repeats_resource` 和恢复入口分别重述命令组合；同一个动词还可能表示查看、接管或重放 | 请求解析后绑定具体意图、目标和副作用。恢复等价性由原处理器按绑定比较。迁移屏障、确认和锁内复查作用时间不同，分别保留。 [命令受理](../../crates/app/src/lib.rs) · [恢复](../../crates/app/src/operations/recovery.rs) |
| 优先合并，批量软件升级读取展示数据决定写入 | `catalog::updates::outdated` 给出查询数据；`lib::upgrade_rows/refresh_upgrade_sources/upgrade_all` 再读取或改写 installed/status/available 字段，native 与 indexed 候选各有判断 | 用有类型的“当前观察、可用目标、是否可升级”同时服务列表与批量计划；Brew 的实际匹配仍交给其适配器。过期索引、不可指定版本、缺失和未知不能合并为“已有更新”。 [索引](../../crates/app/src/catalog/updates.rs) · [批量调用方](../../crates/app/src/lib.rs) |
| 优先合并，服务查与写各知道一套 PostgreSQL | `lib::service_read` 构造 formula 和查询 argv 并按 running 输出；`software::rules::service` 另定义 package、当前用户校验和 running/loaded/registered 的目标条件 | 让 list/check/control 共用同一份服务声明与观察；查询可读性和变更资格分别解释。用三项信号不一致的服务作为回归例。 [查询](../../crates/app/src/lib.rs) · [服务规则](../../crates/app/src/software/rules/service.rs) |
| 合并，查找、盘点和写前解析重走不同路径 | `catalog::target::resolve`、`lib::run_search/application_detail` 和各资源快照各自匹配；manager discover 与 resource_software 中有重复的渠道读取/解释。catalog 是声明与回执的集合，Resource 是观察视图 | 共用特定渠道的观察和规范身份；清单可以返回多个候选，执行才要求唯一绑定。只对本次观察复用，不把缓存或路径别名当作写权限。 [选择](../../crates/app/src/catalog/target.rs) · [清单](../../crates/app/src/catalog/inventory.rs) · [软件视图](../../crates/app/src/software/resource_software.rs) |
| 合并重复步骤，不合并不同默认行为 | `agent::profile_install::execute` 按选择逐项登记/安装，遇失败或未确认会停；`skills::portfolio::perform_with` 允许确定失败后的独立项继续；app 批量有自己的停止策略 | 物理目标归并、回填和“未知停止”共用一处。已公布的停批策略是操作输入。未开始项不得预登记；换源按配置跳过保留。 [逐档案安装](../../crates/app/src/agent/profile_install.rs) · [能力批次](../../crates/app/src/skills/portfolio.rs) |
| 收窄，多阶段 Agent 安装有相似但不同的后验 | claude_install、codex_install 各负责获取并校验原生结果，plugin_target 还需向真实 profile 发布。原生插件的市场换源、固定本地配方重装又有不同输入 | 共用选择、确认、批次和已完成步骤的表达；保留客户端格式、市场/缓存证明和发布顺序。在原生进程成功但目标 profile 未发布的夹具上验证“待继续”。 [目标发布](../../crates/app/src/agent/plugin_target.rs) · [换源](../../crates/app/src/agent/plugin_source_switch.rs) · [重装](../../crates/app/src/agent/native_plugin_tx.rs) |
| 收窄，调用策略与链接同步有重复事务步骤 | capability_sync 和 capability_tx 分别完成观察、预演、确认、加锁、复查和存档；源字段/链接与调用元数据的原值及权限却各有语义 | 先让两者消费同一变更入口；确认同一不变量后才合并执行骨架。只改声明拥有的字段，最后一个 owner 离开时恢复原值。 [同步](../../crates/app/src/capability/capability_sync.rs) · [元数据事务](../../crates/app/src/capability/capability_tx.rs) |
| 隔离，恢复靠多处识别原操作 | `lib::native_callbacks` 与 `operations::recovery` 分别从原计划辨认 writer，再送进 guard、after、recover；旧记录有多个格式及指纹 | 每份旧计划由一个识别入口路由到原处理器，收窄其他模块对历史格式的知识。进程组、启动许可、写前确认和回执不是重复数据。 [原生 worker](../../crates/app/src/operations/native_runner.rs) · [恢复路由](../../crates/app/src/operations/recovery.rs) |
| 隔离，通用对象承担了历史和专有状态 | domain 的 Provider 同时表示包管理器、治理清单、服务和仅观察实例，Plan/Receipt/Journal 还是持久格式。把新 UI 字段塞进 Plan 会牵动指纹与旧恢复 | 首先在内存中组合 Resource、已绑定计划和结果；沿用旧序列化。只在确有存储需求时引入带版本的新记录。 [公共资源](../../crates/app/src/domain/resource.rs) · [持久类型](../../crates/app/src/domain/mod.rs) |
| 校准投入，工程检查本身有维护面 | 基线的 docs/models 下有 34 个 TLA 文件；项目 full 和 integrate 对不同对象、普通/插桩构建分别验证。重跑数量本身不能说明某项检查无用 | 每项性质对应实际故障和负责模块；小改先定向，合入对精确组合执行现行门禁。如以后复用结果，需证实输入、构建和基线完全相同。 [模型索引](../models/README.md) · [验证](../development/verification.md) |

## 哪些重量由产品承诺决定

| 可缩薄的外层 | 必须有归属的真实效果 | 后续裁剪的条件 |
| --- | --- | --- |
| 软件身份查找、通用选项、重复的目标比较 | Formula 与 cask 的来源和写入资格不同；npm prefix 及授权配方分开；mise 只移除允许的非活动版本 | 用重复名字、两个独立根、活动版本和原路径被替换等夹具证明新的查找及维护边界 |
| Agent CLI 显示、profile 选择、登记提示 | CLI 二进制、运行版、live pin 和管理源 pin 是不同事实；已有配置登记与 mo 创建的隔离配置归档不同 | 先迁同一入口的调用方；保留只改本机和管理源漂移提示。凭据元信息与 Keychain 密钥分别归各自 owner |
| 内容查询、计划、状态和投影 | chezmoi 解释模板、hooks 和过滤；静态源加文件、删除源条目、老配置还原有专门语义与明文写入风险 | 保留原生和静态源测试。用 forget 之后 live 文件仍在，以及源/目标并发变化作反例 |
| 旧规则入口和新业务之间的交叉路由 | 旧来源接管、五项账本收口、派生文件和许可证、共享字段、旧写入者检测都有仍可识别的记录 | 冻结旧写入口的扩展。只有所有现行调用方已迁、存量未决记录可核对、回退版本可用，才退役某个 writer；可继续保留只读及恢复器。不能从目录名推断整目录无用 |
| 面向人的异常术语与调试输出 | 缓存可重建；已确认的操作目标、阶段与回执承担恢复。推荐文档不可直接执行 | 列表优先显示动作与下一步，详情/JSON 承载证据。cleanup 仅针对可证明归属的对象；不合并清理缓存与清理历史 |
| 发布与安装步骤中相似的文件复制 | macops 自身源码/正式包安装、原子替换、启动器验证与远端发布有独立授权 | 独立于运行时重构。评估保留训练/测试负担时，应先给出可替代的用户保障 |

**审计判定。** 可以直接开始设计迁移的是重复的业务决定和界面回推逻辑。可以安排成专门维护路径的是 mo 自有数据的事务。能否撤掉某种适配器、某种历史数据支持或一个公开入口，现有源码无法给出使用率和存量分布；此类决定需要迁移证据或明确的产品取舍。下篇方案给出每一步的删除对象和判断办法。
