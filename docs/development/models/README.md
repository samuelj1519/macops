# 模型验证记录

> 模型已冻结，不再扩充。已知漂移见[模型冻结与漂移教训](../invariants-and-proofs.md#模型冻结与漂移教训)。

项目同时维护两层形式化状态模型校验：

1. **常驻 Rust 穷举状态空间检验器**（[invariants.rs](../../../crates/app/tests/unit/invariants.rs)）：每次 `cargo test` 在毫秒级执行完整 BFS 可达状态遍历、死锁检查、终止性证明与负对照缺陷注入，无需外部 Java/TLC 监听端口即可在任何离线/沙箱环境和 CI 中持续运行。
2. **TLA+ 规范资产**（本目录）：保留供 DevNorm §3.2.1 独立人工复审与 TLC 复核。

| 模型 | 覆盖范围 | 现状与负对照 |
| --- | --- | --- |
| [配置主线](config-flow/README.md) | Step 2 单文件 `apply` / `forget` 预览、交付、中断与读回 | 对齐。3 个负对照（`SkipPreflight`、`WidenCommand`、`ExitOnly`）由 TLA+ 与 `invariants.rs` 双重覆盖。 |
| [应用生命周期](app-lifecycle/README.md) | 跨管理器多键消歧、无终端/直达/浏览交付与读回 | 仅保留路径与证据表，内联规范已移除。 |
| [Claude 配置范围](claude-scopes/README.md) | 多入口 `app`/`agent`/`config` 列表一致性与隔离 | `Listing` 已在 `invariants.rs` 中扩展至含默认 `~/.claude` 与多套命名配置（128 状态穷举通过）。 |
| [技能与插件](skill-plugin-dispatch/README.md) | `Scope` 与 `Readback` 范围绑定、读回诊断与漂移对照 | 已移除恒真空转的 `UnrelatedFacts.cfg`。 |
| [宿主能力包](hosted-pack/README.md) | v0.8.0 `hosted_pack` 原生锁 `ctime` 归属、共享技能冲突预检与邻套隔离 | 新增模型；`invariants.rs` 穷举证明全部不变量并验证 `SkipSharedCollisionRecheck` 与 `TrustStaleLockOnNewDir` 两个负对照。 |

缺陷与测试的对应关系见[缺陷与属性测试映射](../invariants-and-proofs.md#缺陷与属性测试映射)。
