#![cfg(test)]
//! Exhaustive finite-state formal verifier (BFS + backward termination + deadlock + negative controls).
//!
//! Checks the finite workflow abstractions below on every `cargo test` run,
//! complementing the TLA+ specifications under `docs/development/models/`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Generic exhaustive model checker for finite-state transition systems.
/// Checks:
/// 1. Safety invariant `inv` holds on EVERY reachable state.
/// 2. Deadlock freedom: every non-terminal state has at least one outgoing transition.
/// 3. All paths terminate. A cycle fails even when each node has an exit.
struct ModelReport {
    states: usize,
    transitions: usize,
    violation: Option<String>,
}

fn verify_model<S: Ord + Clone + std::fmt::Debug>(
    initial: Vec<S>,
    step: impl Fn(&S) -> Vec<S>,
    is_terminal: impl Fn(&S) -> bool,
    invariant: impl Fn(&S) -> Result<(), String>,
) -> ModelReport {
    let mut visited: BTreeSet<S> = BTreeSet::new();
    let mut queue: VecDeque<S> = VecDeque::new();
    let mut predecessors: BTreeMap<S, Vec<S>> = BTreeMap::new();
    let mut pending = BTreeMap::new();
    let mut done = VecDeque::new();
    let mut transitions = 0_usize;

    for s in initial {
        if visited.insert(s.clone()) {
            queue.push_back(s);
        }
    }

    while let Some(state) = queue.pop_front() {
        if let Err(reason) = invariant(&state) {
            return ModelReport {
                states: visited.len(),
                transitions,
                violation: Some(format!("invariant violated in {state:?}: {reason}")),
            };
        }
        if is_terminal(&state) {
            done.push_back(state);
            continue;
        }
        let nexts = step(&state);
        if nexts.is_empty() {
            return ModelReport {
                states: visited.len(),
                transitions,
                violation: Some(format!("deadlock in non-terminal state {state:?}")),
            };
        }
        transitions += nexts.len();
        pending.insert(state.clone(), nexts.len());
        for next in nexts {
            if visited.insert(next.clone()) {
                queue.push_back(next.clone());
            }
            predecessors.entry(next).or_default().push(state.clone());
        }
    }

    // A state gets a finite rank only after ALL successors have a smaller rank.
    while let Some(state) = done.pop_front() {
        for parent in predecessors.remove(&state).unwrap_or_default() {
            if let Some(count) = pending.get_mut(&parent) {
                *count -= 1;
                if *count == 0 {
                    pending.remove(&parent);
                    done.push_back(parent);
                }
            }
        }
    }
    let violation = pending
        .first_key_value()
        .map(|(s, _)| format!("non-terminating path reachable from {s:?}"));
    ModelReport {
        states: visited.len(),
        transitions,
        violation,
    }
}

#[test]
fn termination_rejects_cycles_even_if_an_exit_is_reachable() {
    // Independent bounded oracle. Among 3 nodes, 3 consecutive nonterminal
    // transitions repeat a node. Check every graph and terminal subset.
    for graph in 0..512_u16 {
        for terminals in 0..8_u8 {
            let stop = |i: &u8| terminals & (1 << i) != 0;
            let edges = |i: &u8| {
                (0..3_u8)
                    .filter(|j| graph & (1 << (3 * i + j)) != 0)
                    .collect::<Vec<_>>()
            };
            let report = verify_model(vec![0], edges, stop, |_| Ok(()));
            let mut frontier = vec![0];
            for _ in 0..3 {
                frontier = frontier
                    .iter()
                    .filter(|v| !stop(v))
                    .flat_map(|i| {
                        let next = edges(i);
                        if next.is_empty() { vec![*i] } else { next }
                    })
                    .collect();
            }
            assert_eq!(
                report.violation.is_none(),
                frontier.iter().all(stop),
                "edges={graph} terminal={terminals}"
            );
        }
    }
}

// ===========================================================================
// Model 1: Unified Native Dispatch Lifecycle
// (Subsumes ConfigFlow, MiseNode, AppLifecycle, SkillPluginDispatch;
//  aligned with CE-F4 `hold_interrupt: true` and CE-C7b `StartFailed -> 0 readbacks`)
// ===========================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum DispatchBug {
    None,
    SkipPreflight,
    SkipRetry,
    PendingSuccess,
    WidenCommand,
    ExitOnlyForget,
    HintWhenUnread,
    /// CE-F4: `hold_interrupt: false` drops wait + readback on Headless SIGINT.
    DropInterruptInNonTty,
    /// CE-C7b: `StartFailed` still performs readback and prints misleading status.
    ReadbackOnStartFailed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum EntryMode {
    Headless,
    DirectTty,
    BrowseTty,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Verb {
    Apply,
    Forget,
    Plugin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Pc {
    Select,
    Preview,
    Recheck,
    Running,
    Readback,
    Pending,
    Requery,
    // Terminal states:
    BadRequest,
    PreviewOnly,
    Cancelled,
    Stale,
    StartFailed,
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum TargetState {
    ValidFile,
    DirectoryOrOutside,
    Replaced,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum NativeExit {
    None,
    Zero,
    NonZero,
    Signal,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Observed {
    None,
    Applied,
    Unchanged,
    Released,
    StillManaged,
    Pending,
}

#[allow(
    clippy::struct_excessive_bools,
    reason = "explicit state-machine model flags"
)]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct DispatchState {
    pc: Pc,
    mode: EntryMode,
    verb: Verb,
    initial_valid: bool,
    target: TargetState,
    preview_scoped: bool,
    launched_scoped: bool,
    writes: u8,
    readbacks: u8,
    hold_interrupt: bool,
    tty_owner_native: bool,
    native_exit: NativeExit,
    disk_mutated: bool,
    managed: bool,
    observed: Observed,
    hint_shown: bool,
    session_exit_zero: bool,
}

#[allow(
    clippy::too_many_lines,
    reason = "exhaustive state-space transition model"
)]
fn run_dispatch_model(bug: DispatchBug) -> ModelReport {
    let mut initial = Vec::new();
    for mode in [
        EntryMode::Headless,
        EntryMode::DirectTty,
        EntryMode::BrowseTty,
    ] {
        for verb in [Verb::Apply, Verb::Forget, Verb::Plugin] {
            for initial_valid in [true, false] {
                initial.push(DispatchState {
                    pc: Pc::Select,
                    mode,
                    verb,
                    initial_valid,
                    target: if initial_valid {
                        TargetState::ValidFile
                    } else {
                        TargetState::DirectoryOrOutside
                    },
                    preview_scoped: false,
                    launched_scoped: false,
                    writes: 0,
                    readbacks: 0,
                    hold_interrupt: bug != DispatchBug::DropInterruptInNonTty,
                    tty_owner_native: false,
                    native_exit: NativeExit::None,
                    disk_mutated: false,
                    managed: true,
                    observed: Observed::None,
                    hint_shown: false,
                    session_exit_zero: false,
                });
            }
        }
    }

    let step = move |s: &DispatchState| -> Vec<DispatchState> {
        let mut out = Vec::new();
        match s.pc {
            Pc::Select => {
                if s.initial_valid {
                    if s.mode == EntryMode::BrowseTty {
                        let mut c = s.clone();
                        c.pc = Pc::Cancelled;
                        c.session_exit_zero = true;
                        out.push(c);
                    }
                    let mut p = s.clone();
                    p.pc = Pc::Preview;
                    p.preview_scoped = true;
                    out.push(p);
                } else {
                    let mut n = s.clone();
                    n.pc = Pc::BadRequest;
                    out.push(n);
                }
            }
            Pc::Preview => {
                // Pure --preview stops with zero writes and zero readbacks.
                let mut po = s.clone();
                po.pc = Pc::PreviewOnly;
                po.session_exit_zero = true;
                out.push(po);
                // Proceed to pre-launch recheck under unchanged or externally mutated target.
                for target in [
                    TargetState::ValidFile,
                    TargetState::DirectoryOrOutside,
                    TargetState::Replaced,
                ] {
                    let mut r = s.clone();
                    r.pc = Pc::Recheck;
                    r.target = target;
                    out.push(r);
                }
            }
            Pc::Recheck => {
                let allow = if bug == DispatchBug::SkipPreflight {
                    true
                } else {
                    s.target == TargetState::ValidFile
                };
                if allow {
                    // Program failed to start -> 0 writes, 0 readbacks (CE-C7b).
                    let mut sf = s.clone();
                    sf.pc = Pc::StartFailed;
                    if bug == DispatchBug::ReadbackOnStartFailed {
                        sf.readbacks = 1;
                    }
                    sf.session_exit_zero = s.mode == EntryMode::BrowseTty;
                    out.push(sf);

                    // Launch native command exactly once.
                    let mut run = s.clone();
                    run.pc = Pc::Running;
                    run.writes = s.writes + 1;
                    run.launched_scoped = bug != DispatchBug::WidenCommand;
                    run.tty_owner_native = s.mode != EntryMode::Headless;
                    out.push(run);
                } else {
                    let mut st = s.clone();
                    st.pc = Pc::Stale;
                    st.session_exit_zero = s.mode == EntryMode::BrowseTty;
                    out.push(st);
                }
            }
            Pc::Running => {
                // Native process finishes (after optional post-launch target replacement).
                for (exit, mutated, still_managed) in [
                    (NativeExit::Zero, true, false),   // overwrite / forget-yes
                    (NativeExit::Zero, false, true),   // skip / forget-no / prompt Ctrl+C
                    (NativeExit::NonZero, true, true), // partial effect then nonzero
                    (NativeExit::NonZero, false, true),
                    (NativeExit::Signal, false, true),
                    (NativeExit::Unknown, true, true),
                ] {
                    let mut next = s.clone();
                    next.tty_owner_native = false;
                    next.native_exit = exit;
                    next.disk_mutated = mutated;
                    next.managed = if s.verb == Verb::Forget {
                        still_managed
                    } else {
                        true
                    };
                    // CE-F4: when `hold_interrupt` is false in Headless mode, SIGINT kills `mo`
                    // directly before `child.wait()` and skips readback.
                    if exit == NativeExit::Signal
                        && s.mode == EntryMode::Headless
                        && !s.hold_interrupt
                    {
                        next.pc = Pc::Done;
                        next.observed = Observed::None;
                        next.session_exit_zero = false;
                    } else {
                        next.pc = Pc::Readback;
                    }
                    out.push(next);
                }
            }
            Pc::Readback | Pc::Requery => {
                // Case A: Readback succeeds -> accurate observed outcome.
                let mut done = s.clone();
                done.pc = Pc::Done;
                done.readbacks = s.readbacks.saturating_add(1);
                done.observed = match s.verb {
                    Verb::Forget => {
                        if !s.managed
                            || (bug == DispatchBug::ExitOnlyForget
                                && s.native_exit == NativeExit::Zero)
                        {
                            Observed::Released
                        } else {
                            Observed::StillManaged
                        }
                    }
                    Verb::Apply | Verb::Plugin => {
                        if s.disk_mutated {
                            Observed::Applied
                        } else {
                            Observed::Unchanged
                        }
                    }
                };
                done.hint_shown =
                    s.native_exit == NativeExit::Zero && matches!(done.observed, Observed::Applied);
                done.session_exit_zero =
                    s.mode == EntryMode::BrowseTty || s.native_exit == NativeExit::Zero;
                out.push(done);

                // Case B: Readback fails -> Pending on first try, Done(Pending) on retry.
                let mut pend = s.clone();
                pend.readbacks = s.readbacks.saturating_add(1);
                pend.observed = Observed::Pending;
                pend.hint_shown = bug == DispatchBug::HintWhenUnread;
                pend.session_exit_zero = s.mode == EntryMode::BrowseTty
                    || (bug == DispatchBug::PendingSuccess && s.native_exit == NativeExit::Zero);
                pend.pc = if s.pc == Pc::Readback {
                    Pc::Pending
                } else {
                    Pc::Done
                };
                out.push(pend);
            }
            Pc::Pending => {
                let mut req = s.clone();
                req.pc = if bug == DispatchBug::SkipRetry {
                    Pc::Done
                } else {
                    Pc::Requery
                };
                out.push(req);
            }
            Pc::BadRequest
            | Pc::PreviewOnly
            | Pc::Cancelled
            | Pc::Stale
            | Pc::StartFailed
            | Pc::Done => {}
        }
        out
    };

    let is_terminal = |s: &DispatchState| {
        matches!(
            s.pc,
            Pc::BadRequest
                | Pc::PreviewOnly
                | Pc::Cancelled
                | Pc::Stale
                | Pc::StartFailed
                | Pc::Done
        )
    };

    let invariant = |s: &DispatchState| -> Result<(), String> {
        // 1. SingleDispatch: at most 1 write, and 0 before Running / on non-execution terminals.
        if s.writes > 1 {
            return Err("more than one write".into());
        }
        if matches!(
            s.pc,
            Pc::Select
                | Pc::Preview
                | Pc::Recheck
                | Pc::BadRequest
                | Pc::PreviewOnly
                | Pc::Cancelled
                | Pc::Stale
                | Pc::StartFailed
        ) && s.writes != 0
        {
            return Err("write occurred before launch or on aborted path".into());
        }
        // 2. NoStartFailedReadback (CE-C7b): StartFailed must never run readback.
        if s.pc == Pc::StartFailed && s.readbacks != 0 {
            return Err("NoStartFailedReadback: readback ran after StartFailed".into());
        }
        // 3. InterruptReadback (CE-F4): Done after native launch (including Headless SIGINT)
        //    must have completed at least one readback (never aborted mid-signal).
        if s.pc == Pc::Done && s.writes == 1 && (s.readbacks == 0 || s.observed == Observed::None) {
            return Err("InterruptReadback: native exit skipped wait/readback".into());
        }
        if s.pc == Pc::Done && s.observed == Observed::Pending {
            if s.readbacks != 2 {
                return Err("PendingRetry: must requery exactly once".into());
            }
            if s.mode != EntryMode::BrowseTty && s.session_exit_zero {
                return Err("PendingExit: unverified result reported success".into());
            }
        }
        // 4. ScopedEffect: launched write must have valid pre-launch target and match scoped preview.
        if s.writes == 1 {
            if !s.initial_valid || s.target != TargetState::ValidFile {
                return Err("ScopedEffect: launched write on invalid/stale target".into());
            }
            if !s.preview_scoped || !s.launched_scoped {
                return Err("ScopedEffect: launched command widened beyond scoped preview".into());
            }
        }
        // 5. NoEarlyEffect: no disk/managed mutation when writes == 0.
        if s.writes == 0 && (s.disk_mutated || !s.managed) {
            return Err("NoEarlyEffect violated".into());
        }
        // 6. NativeOwnership: TTY belongs to native ONLY during Running & non-headless.
        let should_own = s.pc == Pc::Running && s.mode != EntryMode::Headless;
        if s.tty_owner_native != should_own {
            return Err("NativeOwnership violated".into());
        }
        // 7. AccurateOutcome: forget cannot report Released while still managed.
        if s.observed == Observed::Released && s.managed {
            return Err("AccurateOutcome: reported Released while still managed".into());
        }
        // 8. UnreadIsDiagnostic & PairedHint: never show next-step hint unless native succeeded AND readback confirmed effect.
        if s.hint_shown
            && (s.observed == Observed::Pending
                || s.native_exit != NativeExit::Zero
                || s.observed != Observed::Applied)
        {
            return Err("PairedHint/UnreadIsDiagnostic violated".into());
        }
        // 9. ExitFidelity: direct non-zero/signal/unknown exit never reports session exit 0.
        if s.pc == Pc::Done
            && s.mode != EntryMode::BrowseTty
            && s.native_exit != NativeExit::Zero
            && s.session_exit_zero
        {
            return Err("ExitFidelity violated".into());
        }
        Ok(())
    };

    verify_model(initial, step, is_terminal, invariant)
}

#[test]
fn formal_dispatch_model_proves_all_invariants_and_catches_all_negative_controls() {
    let formal = run_dispatch_model(DispatchBug::None);
    assert!(
        formal.violation.is_none(),
        "formal dispatch model failed: {:?}",
        formal.violation
    );
    assert!(
        formal.states > 200,
        "unexpectedly tiny state space: {}",
        formal.states
    );
    assert!(
        formal.transitions > 200,
        "unexpectedly tiny transition count: {}",
        formal.transitions
    );

    // Negative controls MUST catch the exact intended invariant!
    for (bug, expected) in [
        (DispatchBug::SkipPreflight, "ScopedEffect"),
        (DispatchBug::SkipRetry, "PendingRetry"),
        (DispatchBug::PendingSuccess, "PendingExit"),
        (DispatchBug::WidenCommand, "ScopedEffect"),
        (DispatchBug::ExitOnlyForget, "AccurateOutcome"),
        (DispatchBug::HintWhenUnread, "PairedHint"),
        (DispatchBug::DropInterruptInNonTty, "InterruptReadback"),
        (DispatchBug::ReadbackOnStartFailed, "NoStartFailedReadback"),
    ] {
        let report = run_dispatch_model(bug);
        let msg = report
            .violation
            .unwrap_or_else(|| panic!("negative control {bug:?} failed to trigger violation"));
        assert!(
            msg.contains(expected),
            "negative control {bug:?} hit wrong invariant: {msg}"
        );
    }
}

// ===========================================================================
// Model 2: Hosted Private Pack Provenance, Profile Isolation & Lock Collision Guard
// (Fixes M2: non-tautological HostIsolation + colliding lock keys CE-D5/CE-D6)
// ===========================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum HostedBug {
    None,
    SkipSharedCollisionRecheck,
    TrustStaleLockOnNewDir,
    /// M2 negative control: omitting isolated profile env causes write to clobber neighbor host.
    LeakHostRoot,
    /// CE-D5 / CE-D6 negative control: ignoring folded lock-key collisions leaks/mutates ambiguous pack.
    IgnoreLockCollision,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum HostedPc {
    Inspect,
    Preview,
    Recheck,
    Done,
}

#[allow(
    clippy::struct_excessive_bools,
    reason = "explicit state-machine model flags"
)]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct HostedState {
    pc: HostedPc,
    /// Does the host's native lock have an entry for this pack?
    lock_present: bool,
    /// Do two distinct lock keys fold to the same `vercel_name` (e.g. `"Demo"` vs `"demo"`)?
    lock_collision: bool,
    /// Is dir birth time <= lock updatedAt + 1ms?
    dir_matches_lock_ctime: bool,
    /// Does `~/.agents/skills/<member>` exist before preview or appear after preview?
    shared_exists: bool,
    /// Does another host (e.g. `~/.continue`) have a same-name skill?
    neighbor_exists: bool,
    /// Is the selected host directory enforced?
    host_isolated: bool,
    neighbor_intact: bool,
    shared_intact: bool,
    removed_host_dir: bool,
    writes: u8,
}

#[allow(
    clippy::too_many_lines,
    reason = "exhaustive state-space transition model"
)]
fn run_hosted_pack_model(bug: HostedBug) -> ModelReport {
    let mut initial = Vec::new();
    for lock_present in [true, false] {
        for lock_collision in [false, true] {
            for dir_matches_lock_ctime in [true, false] {
                for shared_exists in [true, false] {
                    for neighbor_exists in [false, true] {
                        initial.push(HostedState {
                            pc: HostedPc::Inspect,
                            lock_present,
                            lock_collision,
                            dir_matches_lock_ctime,
                            shared_exists,
                            neighbor_exists,
                            host_isolated: bug != HostedBug::LeakHostRoot,
                            neighbor_intact: true,
                            shared_intact: true,
                            removed_host_dir: false,
                            writes: 0,
                        });
                    }
                }
            }
        }
    }

    let step = move |s: &HostedState| -> Vec<HostedState> {
        let mut out = Vec::new();
        match s.pc {
            HostedPc::Inspect => {
                let unique_lock = !s.lock_collision || bug == HostedBug::IgnoreLockCollision;
                let proven = s.lock_present
                    && unique_lock
                    && (s.dir_matches_lock_ctime || bug == HostedBug::TrustStaleLockOnNewDir);
                if !proven || s.shared_exists {
                    let mut stop = s.clone();
                    stop.pc = HostedPc::Done;
                    out.push(stop);
                } else {
                    let mut prev = s.clone();
                    prev.pc = HostedPc::Preview;
                    out.push(prev);
                }
            }
            HostedPc::Preview => {
                // Pure preview stops with 0 writes.
                let mut po = s.clone();
                po.pc = HostedPc::Done;
                out.push(po);
                // Before launch, another process may install a same-name shared skill,
                // recreate host dir, or add a colliding lock entry.
                for (shared_now, ctime_ok, collision_now) in [
                    (false, true, false),
                    (true, true, false),
                    (false, false, false),
                    (false, true, true),
                ] {
                    let mut r = s.clone();
                    r.pc = HostedPc::Recheck;
                    r.shared_exists = shared_now;
                    r.dir_matches_lock_ctime = ctime_ok;
                    r.lock_collision = s.lock_collision || collision_now;
                    out.push(r);
                }
            }
            HostedPc::Recheck => {
                let safe_shared = !s.shared_exists || bug == HostedBug::SkipSharedCollisionRecheck;
                let safe_unique = !s.lock_collision || bug == HostedBug::IgnoreLockCollision;
                let safe_proven = s.lock_present
                    && safe_unique
                    && (s.dir_matches_lock_ctime || bug == HostedBug::TrustStaleLockOnNewDir);
                let mut done = s.clone();
                done.pc = HostedPc::Done;
                if safe_shared && safe_proven {
                    done.writes = 1;
                    done.removed_host_dir = true;
                    // Real Vercel CLI removes shared copy if same-name shared skill exists!
                    if s.shared_exists {
                        done.shared_intact = false;
                    }
                    // Without profile isolation, host write spills into neighbor host!
                    if s.neighbor_exists && !s.host_isolated {
                        done.neighbor_intact = false;
                    }
                }
                out.push(done);
            }
            HostedPc::Done => {}
        }
        out
    };

    let is_terminal = |s: &HostedState| s.pc == HostedPc::Done;

    let invariant = |s: &HostedState| -> Result<(), String> {
        if !s.neighbor_intact {
            return Err("HostIsolation violated: write clobbered neighbor host".into());
        }
        if !s.shared_intact {
            return Err("NoSharedClobber: hosted uninstall clobbered ~/.agents/skills".into());
        }
        if s.removed_host_dir && s.lock_collision {
            return Err("NoCollisionAmbiguity: mutated pack despite colliding lock keys".into());
        }
        if s.removed_host_dir && (!s.lock_present || !s.dir_matches_lock_ctime) {
            return Err("NoUnverifiedDelete: removed unverified or recreated host dir".into());
        }
        if s.writes > 1 {
            return Err("SingleDispatch violated".into());
        }
        Ok(())
    };

    verify_model(initial, step, is_terminal, invariant)
}

#[test]
fn formal_hosted_pack_model_proves_provenance_isolation_and_collision_invariants() {
    let formal = run_hosted_pack_model(HostedBug::None);
    assert!(
        formal.violation.is_none(),
        "hosted pack formal model failed: {:?}",
        formal.violation
    );
    for (bug, expected) in [
        (HostedBug::SkipSharedCollisionRecheck, "NoSharedClobber"),
        (HostedBug::TrustStaleLockOnNewDir, "NoUnverifiedDelete"),
        (HostedBug::LeakHostRoot, "HostIsolation"),
        (HostedBug::IgnoreLockCollision, "NoCollisionAmbiguity"),
    ] {
        let report = run_hosted_pack_model(bug);
        let msg = report
            .violation
            .unwrap_or_else(|| panic!("negative control {bug:?} failed to trigger violation"));
        assert!(
            msg.contains(expected),
            "negative control {bug:?} hit wrong invariant: {msg}"
        );
    }
}

// ===========================================================================
// Model 3: compare the actual selector with an independent finite relation.
// Each axis can be unspecified, match the key, or select another value.
#[derive(Clone, Copy, Debug)]
enum SelectionFault {
    None,
    IgnoreManager,
    IgnoreScope,
    SplitAtSign,
}

fn selection_counterexample(fault: SelectionFault) -> Result<usize, String> {
    use crate::object::{ObjectKey, Selector};
    let mut cases = 0;
    for manager in ["mise", "npm"] {
        for scope in ["global", "project"] {
            for id in ["node@22", "@org/tool", "demo@market"] {
                let key = ObjectKey::new(manager, id, scope);
                for wanted_manager in [None, Some("mise"), Some("npm")] {
                    for wanted_scope in [None, Some("global"), Some("project")] {
                        for wanted in [
                            None,
                            Some(id),
                            Some("alias"),
                            Some("node"),
                            Some("demo"),
                            Some(""),
                        ] {
                            let selector = Selector::new(
                                wanted_manager
                                    .filter(|_| !matches!(fault, SelectionFault::IgnoreManager)),
                                wanted,
                                wanted_scope
                                    .filter(|_| !matches!(fault, SelectionFault::IgnoreScope)),
                            );
                            let name = if matches!(fault, SelectionFault::SplitAtSign) {
                                id.split_once('@').unwrap().0
                            } else {
                                "alias"
                            };
                            let in_scope = [None, Some(manager)].contains(&wanted_manager)
                                && [None, Some(scope)].contains(&wanted_scope);
                            let exact = in_scope && [None, Some(id)].contains(&wanted);
                            let named = exact || (in_scope && wanted == Some("alias"));
                            if selector.matches(&key) != exact
                                || selector.matches_named(&key, name) != named
                            {
                                return Err(format!(
                                    "{key} selected by {wanted_manager:?} {wanted:?} {wanted_scope:?}"
                                ));
                            }
                            cases += 1;
                        }
                    }
                }
            }
        }
    }
    Ok(cases)
}

#[test]
fn exhaustive_selection_preserves_identity_and_only_explicit_aliases() {
    let result = selection_counterexample(SelectionFault::None);
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(result.unwrap(), 648);
    for fault in [
        SelectionFault::IgnoreManager,
        SelectionFault::IgnoreScope,
        SelectionFault::SplitAtSign,
    ] {
        assert!(
            selection_counterexample(fault).is_err(),
            "undetected {fault:?}"
        );
    }
}
