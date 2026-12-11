# 宿主能力包（v0.8.0 Hosted Pack）状态模型

> 模型已冻结，不再扩充。已知漂移见[模型冻结与漂移教训](../../invariants-and-proofs.md#模型冻结与漂移教训)。

本模型形式化校验 [skill/hosted.rs](../../../../crates/app/src/skill/hosted.rs) 的卸载与刷新边界：

- **来源归属（`NoUnverifiedDelete`）**：仅当宿主原生锁记录存在且目标目录创建时间满足 `created <= updatedAt + 1ms`（`dirMatchesCtime`）时，才允许执行原生刷新或卸载；保留锁后手工新建的同名目录必须拦截。
- **共享技能冲突预检（`NoSharedClobber`）**：预览阶段和交付前均复查 `~/.agents/skills/<name>`；若期间出现同名共享技能，则停止交付（零写），防止 Vercel 原生清理误删共享副本。
- **邻套隔离（`ProfileIsolation`）** 与 **至多一次写（`SingleDispatch`）** 与 **必然终止（`Terminates`）**。

同构的 Rust 穷举状态空间模型检验器位于 [invariants.rs](../../../../crates/app/tests/unit/invariants.rs)（`formal_hosted_pack_model_proves_provenance_and_shared_collision_invariants`），每次 `cargo test` 在毫秒级自动验证正式配置与两个负对照（`SkipSharedCollisionRecheck` 必触发 `NoSharedClobber`、`TrustStaleLockOnNewDir` 必触发 `NoUnverifiedDelete`）。
