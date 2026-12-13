//! Skill pack commands (`mo pack`), shared skill and pack installation.
use super::change::{Change, Target, change};
use super::pack_browse::read_packs;
use super::shared::{Selection, check_mgr, project_context, vercel_rows};
use super::vercel::{Npx, ask_source, exact_pack_source, source_id, vercel_name};
use super::{Context, GH, Io, Res, Scope, Skill, VERCEL, hosted, install_gh, package};
use crate::cli::{ObjectArgs, PackCommand};
use crate::dispatch::{self, ProjectContext, ReadbackOutcome};
use crate::i18n::{self, t, tf1, tf2};
use crate::object::ObjectKey;
use crate::terminal::operation::{stop, stop_code};
use crate::terminal::{picker, presentation::tty};
use crate::util::{disp, need, ok_or, ok_t};
use std::collections::HashSet;
use std::process::ExitCode;
type Opt<'a> = Option<&'a str>;
#[derive(Clone, Copy)]
pub(super) enum Request<'a> {
    List,
    Show,
    Install {
        members: &'a [String],
        all: bool,
        preview: bool,
    },
    Change {
        action: Change,
        preview: bool,
    },
}
#[derive(Clone, Copy)]
pub(super) enum Install<'a> {
    Skill(Opt<'a>),
    Pack { members: &'a [String], all: bool },
}

pub(crate) fn run(cmd: Option<&PackCommand>, ctx: Context<'_>) -> Io {
    let Some(inner) = cmd else {
        let opts = [
            vec![t("cap_skills.scope_shared").into()],
            vec![t("cap_skills.scope_host").into()],
        ];
        let hdr = [t("cap_skills.col_scope")];
        if tty() {
            match picker::choose_one(&hdr, &opts, t("cap_skills.title_packs"), 0)? {
                Some(0) => {}
                Some(_) => return hosted::browse(),
                None => return Ok(ExitCode::SUCCESS),
            }
        }
        return read_packs(&ObjectArgs::default(), false, ctx).unwrap_or_else(|e| stop(&e));
    };
    let (tgt, request) = match inner {
        PackCommand::Native { preview, command } => {
            return super::vercel::run_native(command, *preview, ctx).unwrap_or_else(|r| stop(&r));
        }
        PackCommand::Catalog {
            source,
            manager,
            scope,
        } => {
            let go = || {
                ok_or(source_id(source), t("cap_skills.err_need_source_id"))?;
                package(manager, source, &Scope::resolve(scope, ctx)?)
            };
            return go().unwrap_or_else(|e| stop(&e));
        }
        PackCommand::List(t) => (t, Request::List),
        PackCommand::Show(t) => (t, Request::Show),
        PackCommand::Install {
            pack,
            member,
            all_members,
        } => (
            &pack.target,
            Request::Install {
                members: member,
                all: *all_members,
                preview: pack.preview,
            },
        ),
        PackCommand::Upgrade(pack) => (
            &pack.target,
            Request::Change {
                action: Change::Upgrade,
                preview: pack.preview,
            },
        ),
        PackCommand::Uninstall { pack, all_agents } => (
            &pack.target,
            Request::Change {
                action: Change::Uninstall {
                    all_agents: *all_agents,
                },
                preview: pack.preview,
            },
        ),
    };
    let sel = tgt.args.resolve();
    if let Some(host) = tgt.host {
        return hosted::run(request, host, &sel);
    }
    let res = match request {
        Request::List => read_packs(&sel, false, ctx),
        Request::Show => read_packs(&sel, true, ctx),
        Request::Install {
            members,
            all,
            preview,
        } => install_cap(&sel, Install::Pack { members, all }, preview, ctx),
        Request::Change { action, preview } => change(&sel, Target::Pack, action, preview, ctx),
    };
    res.unwrap_or_else(|e| stop(&e))
}
pub(super) fn install_cap(
    tgt: &ObjectArgs,
    request: Install<'_>,
    pv: bool,
    ctx: Context<'_>,
) -> Res<Io> {
    let prompted;
    let (src, mems, all) = match request {
        Install::Skill(source) => {
            let id = need(tgt.id.as_ref(), "cap_skills.err_need_skill_and_source")?;
            ok_t(dispatch::scalar(id), "cap_skills.err_single_skill_args")?;
            (
                need(source, "cap_skills.err_single_skill_source")?,
                std::slice::from_ref(id),
                false,
            )
        }
        Install::Pack { members, all } => {
            let src = if let Some(id) = tgt.id.as_deref() {
                id
            } else {
                prompted = ask_source(tty()).map_err(|e| e.to_string())?;
                let Some(v) = prompted.as_deref() else {
                    return Ok(Ok(ExitCode::SUCCESS));
                };
                v
            };
            (src, members, all)
        }
    };
    ok_t(source_id(src), "cap_skills.err_source_format")?;
    let chosen = tgt
        .scope
        .as_deref()
        .map(|v| Scope::resolve(v, ctx))
        .transpose()?;
    let is_proj = chosen.as_ref().is_some_and(|v| v.worktree.is_some());
    let def_m = if is_proj { GH } else { VERCEL };
    if check_mgr(tgt.manager.as_deref())?.unwrap_or(def_m) == GH {
        let sc = match chosen {
            Some(sc) => sc,
            None => Scope::resolve("user", ctx)?,
        };
        return install_gh(src, &sc, mems, all, pv);
    }
    ok_t(!is_proj, "cap_skills.err_vercel_add_user_only")?;
    ok_t(
        mems.iter().all(|n| dispatch::scalar(n)),
        "cap_skills.err_member_needs_name",
    )?;
    let pv = crate::cli::preview_only(pv);
    let ok = pv || tty() || ((!mems.is_empty() || all) && chosen.is_some());
    ok_t(ok, "cap_skills.err_non_tty_install")?;
    let target = match chosen {
        Some(v) => InstallScope::Fixed(Box::new(v)),
        None => match project_context(ctx)? {
            (user, ProjectContext::OutsideRepo) => InstallScope::Fixed(Box::new(user)),
            (user, ProjectContext::Verified(wt, start)) => InstallScope::NativeChoice {
                user: Box::new(user),
                project: Box::new(Scope::from_worktree(*wt, start)),
            },
            (_, ProjectContext::Unverified(reason)) => {
                let msg = tf1(
                    "cap_skills.err_project_unverified_install",
                    "reason",
                    &reason,
                );
                return Ok(stop_code(4, &msg));
            }
        },
    };
    let member_plan = if all {
        MemberPlan::AllMembers
    } else if !mems.is_empty() {
        MemberPlan::Explicit(mems)
    } else {
        MemberPlan::NativeChosen
    };
    install_vercel(&target, src, member_plan, pv)
}

enum InstallScope {
    Fixed(Box<Scope>),
    NativeChoice {
        user: Box<Scope>,
        project: Box<Scope>,
    },
}

#[derive(Clone, Copy)]
enum MemberPlan<'a> {
    Explicit(&'a [String]),
    AllMembers,
    NativeChosen,
}

#[derive(Clone, PartialEq, Eq)]
struct RootSnap {
    rows: Vec<Skill>,
    manifests: Vec<Vec<u8>>,
}

fn observe_root(sc: &Scope, src: &str, plan: MemberPlan<'_>) -> Res<RootSnap> {
    let (mems, source) = match plan {
        MemberPlan::Explicit(ms) => (ms, None),
        MemberPlan::AllMembers | MemberPlan::NativeChosen => (&[][..], Some(src)),
    };
    let mut rows = vercel_rows(sc, Selection::Write(mems, source))?;
    rows.retain(|r| exact_pack_source(&r.source, src));
    rows.sort_by(|a, b| (&a.name, &a.path).cmp(&(&b.name, &b.path)));
    let manifests = rows
        .iter()
        .map(|r| super::manifest(&r.path))
        .collect::<Res<Vec<_>>>()?;
    Ok(RootSnap { rows, manifests })
}

fn root_label(sc: &Scope, snap: &Result<RootSnap, String>) -> String {
    let dir = disp(&sc.skills);
    match snap {
        Ok(s) if s.rows.is_empty() => format!("{dir}: 0"),
        Ok(s) => {
            let names: Vec<_> = s.rows.iter().map(|r| r.name.as_str()).collect();
            format!("{dir}: {}", names.join(", "))
        }
        Err(e) => format!("{dir}: {e}"),
    }
}

fn evaluate_fixed(
    sc: &Scope,
    src: &str,
    plan: MemberPlan<'_>,
    before: &RootSnap,
    after: Res<RootSnap>,
) -> ReadbackOutcome {
    let after = match after {
        Ok(v) => v,
        Err(e) => return ReadbackOutcome::Unverified(e),
    };
    let changed = after != *before;
    match plan {
        MemberPlan::Explicit(mems) => {
            let present: HashSet<_> = after.rows.iter().map(|r| r.name.as_str()).collect();
            let missing: Vec<_> = mems
                .iter()
                .filter(|m| !present.contains(vercel_name(m).as_str()))
                .map(String::as_str)
                .collect();
            if !missing.is_empty() {
                let names = missing.join(t("cap_skills.list_sep"));
                return ReadbackOutcome::ConfirmedFailure {
                    exit_code: 5,
                    changed,
                    facts: tf1("cap_skills.err_missing_members", "names", &names),
                };
            }
            let c = after.rows.len().to_string();
            ReadbackOutcome::Verified {
                changed,
                facts: tf1("cap_skills.verified_count", "count", &c),
            }
        }
        MemberPlan::AllMembers => {
            let scope = disp(&sc.skills);
            if after.rows.is_empty() {
                return ReadbackOutcome::ConfirmedFailure {
                    exit_code: 5,
                    changed,
                    facts: tf2(
                        "cap_skills.err_no_same_source_members",
                        "source",
                        src,
                        "scope",
                        &scope,
                    ),
                };
            }
            let c = after.rows.len().to_string();
            ReadbackOutcome::Verified {
                changed,
                facts: tf2(
                    "cap_skills.verified_all_limited",
                    "count",
                    &c,
                    "scope",
                    &scope,
                ),
            }
        }
        MemberPlan::NativeChosen => {
            let c = after.rows.len().to_string();
            ReadbackOutcome::Verified {
                changed,
                facts: tf1("cap_skills.observed_root_count", "count", &c),
            }
        }
    }
}

fn evaluate_native_choice(
    user: &Scope,
    project: &Scope,
    plan: MemberPlan<'_>,
    before: &(RootSnap, RootSnap),
    after: (Res<RootSnap>, Res<RootSnap>),
) -> ReadbackOutcome {
    let summary = format!(
        "{}; {}",
        root_label(user, &after.0),
        root_label(project, &after.1)
    );
    match plan {
        MemberPlan::Explicit(_) | MemberPlan::AllMembers => ReadbackOutcome::Unverified(tf1(
            "cap_skills.err_scope_choice_unverified",
            "summary",
            &summary,
        )),
        MemberPlan::NativeChosen => match (after.0, after.1) {
            (Ok(u), Ok(p)) => ReadbackOutcome::Verified {
                changed: u != before.0 || p != before.1,
                facts: summary,
            },
            (Err(e), _) | (_, Err(e)) => ReadbackOutcome::Unverified(e),
        },
    }
}

fn install_vercel(target: &InstallScope, src: &str, plan: MemberPlan<'_>, pv: bool) -> Res<Io> {
    let primary = match target {
        InstallScope::Fixed(sc) => sc,
        InstallScope::NativeChoice { project, .. } => project,
    };
    let npx = Npx::open(&primary.cwd.path)?;
    let mut args = ["add", src, "--agent", "codex"].map(str::to_owned).to_vec();
    if matches!(target, InstallScope::Fixed(sc) if sc.worktree.is_none()) {
        args.push("--global".into());
    }
    match plan {
        MemberPlan::AllMembers => args.extend(["--skill".into(), "*".into()]),
        MemberPlan::Explicit(mems) => {
            args.push("--skill".into());
            args.extend_from_slice(mems);
        }
        MemberPlan::NativeChosen => {}
    }
    let scope_text = match target {
        InstallScope::Fixed(sc) => disp(&sc.skills),
        InstallScope::NativeChoice { user, project } => {
            format!("{} / {}", disp(&user.skills), disp(&project.skills))
        }
    };
    let impact = match (target, plan) {
        (InstallScope::Fixed(_), MemberPlan::AllMembers) => {
            t("cap_skills.impact_shared_all_limited")
        }
        (InstallScope::NativeChoice { .. }, MemberPlan::Explicit(_) | MemberPlan::AllMembers) => {
            t("cap_skills.impact_native_scope_unverified")
        }
        (InstallScope::NativeChoice { .. }, MemberPlan::NativeChosen) => {
            t("cap_skills.impact_native_scope_members")
        }
        _ => t("cap_skills.impact_shared_only"),
    };
    let before = match target {
        InstallScope::Fixed(sc) => match observe_root(sc, src, plan) {
            Ok(v) => (v, None),
            Err(e) => return Ok(stop_code(4, &e)),
        },
        InstallScope::NativeChoice { user, project } => {
            let u = match observe_root(user, src, plan) {
                Ok(v) => v,
                Err(e) => return Ok(stop_code(4, &e)),
            };
            let p = match observe_root(project, src, plan) {
                Ok(v) => v,
                Err(e) => return Ok(stop_code(4, &e)),
            };
            (u, Some(p))
        }
    };
    let key = ObjectKey::new(VERCEL, src, &scope_text);
    let hd = (t("cap_skills.op_install_skill"), &key, impact);
    let op = npx
        .op(hd, &args, primary.worktree.is_some())
        .with_action_id(i18n::t_en("cap_skills.op_install_skill"));
    let check = || {
        npx.check()?;
        match target {
            InstallScope::Fixed(sc) => observe_root(sc, src, plan).map(drop),
            InstallScope::NativeChoice { user, project } => {
                observe_root(user, src, plan)?;
                observe_root(project, src, plan).map(drop)
            }
        }
    };
    let read = || match target {
        InstallScope::Fixed(sc) => {
            evaluate_fixed(sc, src, plan, &before.0, observe_root(sc, src, plan))
        }
        InstallScope::NativeChoice { user, project } => {
            let Some(ref bp) = before.1 else {
                return ReadbackOutcome::Unverified(t("cap_skills.err_readback_incomplete").into());
            };
            let pair = (before.0.clone(), bp.clone());
            evaluate_native_choice(
                user,
                project,
                plan,
                &pair,
                (
                    observe_root(user, src, plan),
                    observe_root(project, src, plan),
                ),
            )
        }
    };
    Ok(op.exec_outcome(pv, check, read))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dispatch::Identity;
    use std::path::PathBuf;

    fn fake_scope(dir: &str) -> Scope {
        let tmp = std::env::temp_dir()
            .canonicalize()
            .unwrap_or_else(|_| PathBuf::from("/private/tmp"));
        let cwd = Identity::directory(&tmp).unwrap_or_else(|_| unreachable!());
        Scope {
            cwd: cwd.clone(),
            skills: PathBuf::from(dir),
            start: cwd,
            worktree: None,
        }
    }

    fn snap(root: &str, names: &[&str]) -> RootSnap {
        let rows = names
            .iter()
            .map(|n| {
                Skill::new(
                    (*n).into(),
                    VERCEL,
                    "owner/repo".into(),
                    (PathBuf::from(root).join(n), PathBuf::from(root)),
                )
            })
            .collect();
        let manifests = names.iter().map(|n| n.as_bytes().to_vec()).collect();
        RootSnap { rows, manifests }
    }

    #[test]
    fn exhaustive_16_two_root_states_never_merge_or_accept_unverified_choice() {
        let subsets: [&[&str]; 4] = [&[], &["alpha"], &["beta"], &["alpha", "beta"]];
        let mems = vec!["alpha".to_owned(), "beta".to_owned()];
        let user = fake_scope("/fixture/home/.agents/skills");
        let project = fake_scope("/fixture/repo/.agents/skills");
        let empty = snap("/fixture/repo/.agents/skills", &[]);
        let mut fixed_project_ok = 0usize;
        let mut native_choice_ok = 0usize;
        let mut native_chosen_ok = 0usize;
        for u in subsets {
            for p in subsets {
                let u_snap = snap("/fixture/home/.agents/skills", u);
                let p_snap = snap("/fixture/repo/.agents/skills", p);
                // Fixed project root: ONLY the 4 states where project has both alpha & beta pass,
                // and flipping user-root contents never alters the fixed-project verdict.
                let fixed_res = evaluate_fixed(
                    &project,
                    "owner/repo",
                    MemberPlan::Explicit(&mems),
                    &empty,
                    Ok(p_snap.clone()),
                );
                let expect_ok = p.len() == 2;
                assert_eq!(
                    matches!(fixed_res, ReadbackOutcome::Verified { .. }),
                    expect_ok,
                    "user={u:?} project={p:?} -> {fixed_res:?}"
                );
                if expect_ok {
                    fixed_project_ok += 1;
                } else {
                    assert!(matches!(
                        fixed_res,
                        ReadbackOutcome::ConfirmedFailure { exit_code: 5, .. }
                    ));
                }
                // Native-selected scope with explicit members: ALWAYS unverified across all 16 states!
                let native_res = evaluate_native_choice(
                    &user,
                    &project,
                    MemberPlan::Explicit(&mems),
                    &(empty.clone(), empty.clone()),
                    (Ok(u_snap.clone()), Ok(p_snap.clone())),
                );
                if matches!(native_res, ReadbackOutcome::Verified { .. }) {
                    native_choice_ok += 1;
                }
                assert!(matches!(native_res, ReadbackOutcome::Unverified(_)));
                // Native-chosen members & scope: reports per-root observations without inferring completeness.
                let chosen_res = evaluate_native_choice(
                    &user,
                    &project,
                    MemberPlan::NativeChosen,
                    &(empty.clone(), empty.clone()),
                    (Ok(u_snap), Ok(p_snap)),
                );
                if let ReadbackOutcome::Verified { changed, .. } = chosen_res {
                    native_chosen_ok += 1;
                    assert_eq!(changed, !u.is_empty() || !p.is_empty());
                } else {
                    assert!(
                        matches!(chosen_res, ReadbackOutcome::Verified { .. }),
                        "NativeChosen expected Verified, got {chosen_res:?}"
                    );
                }
            }
        }
        assert_eq!(fixed_project_ok, 4);
        assert_eq!(native_choice_ok, 0);
        assert_eq!(native_chosen_ok, 16);
    }
}
