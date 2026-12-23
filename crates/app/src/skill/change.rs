//! Resolve one installed skill or pack and recheck that selection before native handoff.
use super::shared::{Records, Selection, records, resolve_scopes, vercel_lock_path, vercel_rows};
use super::vercel::{
    Npx, VERCEL_PACKAGE, exact_pack_source, native_value, read_head, skill_name, source_id,
    vercel_lock_at, vercel_name,
};
use super::{
    Context, GH, Io, Res, Scope, Skill, VERCEL, disk, gh_rows, launch, mutation_skill_paths,
};
use crate::cli::ObjectArgs;
use crate::dispatch::{self, ExecutionReport, Operation, ReadbackOutcome};
use crate::i18n::{self, t, tf, tf1};
use crate::native_app::execution::Launch;
use crate::terminal::operation::stop_code;
use crate::terminal::picker::{self, ActionItem};
use crate::terminal::{operation, presentation::tty};
use crate::util::{self, disp, need, ok_or, ok_t};
use crate::{help, object::ObjectKey};
use std::cell::Cell;
use std::collections::HashSet;
use std::io;
use std::path::Path;
use std::process::ExitCode;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Target {
    Skill,
    Pack,
}
#[derive(Clone, Copy)]
pub(super) enum Change {
    Upgrade,
    Uninstall { all_agents: bool },
}

struct Group<'a> {
    scope: &'a Scope,
    manager: &'static str,
    members: Vec<Skill>,
}

#[derive(Clone, Copy)]
enum Editor<'a> {
    Upgrade(&'a Launch),
    Remove { npx: &'a Npx, all_agents: bool },
}

fn filter_rows<'a>(rows: &'a [Skill], target: Target, id: &str) -> Vec<&'a Skill> {
    let hit = |r: &&Skill| {
        if target == Target::Pack {
            exact_pack_source(&r.source, id)
        } else {
            r.name == id
        }
    };
    let mut sel: Vec<_> = rows.iter().filter(hit).collect();
    sel.sort_by(|a, b| (&a.name, &a.path).cmp(&(&b.name, &b.path)));
    sel
}
fn stop_report_code(code: u8, reason: &str) -> io::Result<ExecutionReport> {
    stop_code(code, reason).map(|exit_code| ExecutionReport {
        exit_code,
        verified_changed: None,
        banner: None,
    })
}
pub(super) fn change(
    selector: &ObjectArgs,
    target: Target,
    action: Change,
    pv: bool,
    ctx: Context<'_>,
) -> Res<Io> {
    change_report(selector, target, action, pv, ctx).map(|r| r.map(|rep| rep.exit_code))
}
pub(super) fn change_report(
    selector: &ObjectArgs,
    target: Target,
    action: Change,
    pv: bool,
    ctx: Context<'_>,
) -> Res<io::Result<ExecutionReport>> {
    let id = need(selector.id.as_deref(), "cap_skills.err_need_target")?;
    let valid = match target {
        Target::Skill => dispatch::scalar(id),
        Target::Pack => source_id(id),
    };
    ok_t(valid, "cap_skills.err_invalid_target")?;
    let pv = crate::cli::preview_only(pv);
    let (mgr, _, scope) = selector.parts();
    let (scopes, scope_notices) = resolve_scopes(scope, ctx)?;
    let Records {
        rows,
        mut notices,
        mut blocking,
    } = records(&scopes, mgr, (target == Target::Skill).then_some(id))?;
    let matching = filter_rows(&rows, target, id);
    let wanted: Vec<_> = if target == Target::Pack {
        matching.iter().map(|r| r.name.clone()).collect()
    } else {
        vec![id.to_owned()]
    };
    for sc in &scopes {
        scan_disk_blocking(sc, &wanted, &rows, &mut blocking);
    }
    notices.extend(scope_notices.iter().cloned());
    blocking.extend(scope_notices);
    let mut groups = Vec::new();
    for sc in &scopes {
        for mgr in [GH, VERCEL] {
            let here = |r: &&Skill| r.manager == mgr && r.root == sc.skills;
            let hit: Vec<_> = matching.iter().copied().filter(here).cloned().collect();
            if !hit.is_empty() {
                groups.push(Group {
                    scope: sc,
                    manager: mgr,
                    members: hit,
                });
            }
        }
    }
    if groups.is_empty() {
        let key = "cap_skills.err_not_found_with_notices";
        return Err(if notices.is_empty() {
            tf1("cap_skills.err_not_found", "id", id)
        } else {
            crate::i18n::tf2(key, "id", id, "notices", &notices.join(" / "))
        });
    }
    if !blocking.is_empty() {
        let notices = blocking.join(" / ");
        let msg = tf1("cap_skills.err_unverified_scopes", "notices", &notices);
        return Ok(stop_report_code(4, &msg));
    }
    let fmt = |g: &Group<'_>| {
        let (d, c) = (disp(&g.scope.skills), g.members.len().to_string());
        let vs = [("manager", g.manager), ("dir", &d), ("count", &c)];
        tf("cap_skills.scope_choice_label", &vs)
    };
    let group = if groups.len() == 1 {
        &groups[0]
    } else if tty() {
        let tbl: Vec<_> = groups.iter().map(|g| vec![fmt(g)]).collect();
        let hdr = [t("cap_skills.col_install_scope")];
        let res = picker::choose_one(&hdr, &tbl, t("cap_skills.title_pick_scope"), 0);
        let Some(i) = res.map_err(|e| e.to_string())? else {
            return Ok(Ok(ExecutionReport {
                exit_code: ExitCode::SUCCESS,
                verified_changed: None,
                banner: None,
            }));
        };
        &groups[i]
    } else {
        let choices = groups.iter().map(fmt).collect::<Vec<_>>().join(" / ");
        let msg = tf1("cap_skills.err_multiple_scopes", "choices", &choices);
        return Ok(stop_report_code(3, &msg));
    };
    match (group.manager, action) {
        (VERCEL, Change::Upgrade) => vercel_update(group, id, target, pv),
        (GH, Change::Uninstall { .. }) => Err(t("cap_skills.err_gh_no_uninstall").into()),
        (GH, Change::Upgrade) => {
            let gh = launch(GH, group.scope, None)?;
            edit_group(group, id, target, pv, Editor::Upgrade(&gh))
        }
        (VERCEL, Change::Uninstall { all_agents }) => {
            let npx = Npx::open(&group.scope.cwd.path)?;
            edit_group(
                group,
                id,
                target,
                pv,
                Editor::Remove {
                    npx: &npx,
                    all_agents,
                },
            )
        }
        _ => Err(t("cap_skills.err_invalid_manager").into()),
    }
}

fn select_edit(
    sc: &Scope,
    rows: &[Skill],
    id: &str,
    target: Target,
    editor: Editor<'_>,
) -> Res<Vec<Skill>> {
    let sel = filter_rows(rows, target, id);
    let key = |r: &Skill| r.name.to_ascii_lowercase();
    if matches!(editor, Editor::Upgrade(_)) {
        let phys = disk(&sc.skills, "disk", &HashSet::new());
        let by_name = super::unique_by(&phys, key);
        let clash = |r: &Skill| {
            by_name
                .get(&key(r))
                .is_some_and(|v| v.is_none_or(|c| c.path != r.path))
        };
        ok_t(
            !sel.iter().copied().any(clash),
            "cap_skills.err_shared_name_clash",
        )?;
    }
    let by_name = super::unique_by(rows, key);
    let valid =
        |r: &Skill| dispatch::scalar(&r.name) && matches!(by_name.get(&key(r)), Some(Some(_)));
    ok_t(
        sel.iter().copied().all(valid),
        "cap_skills.err_skill_ambiguous_or_unsafe",
    )?;
    Ok(sel.into_iter().cloned().collect())
}
fn edit_group(
    group: &Group<'_>,
    id: &str,
    target: Target,
    pv: bool,
    editor: Editor<'_>,
) -> Res<io::Result<ExecutionReport>> {
    let (sc, mgr, exp) = (group.scope, group.manager, &group.members);
    let names: Vec<_> = exp.iter().map(|r| r.name.clone()).collect();
    let exp_paths: Vec<&Path> = exp.iter().map(|r| r.path.as_path()).collect();
    if let Err(e) = mutation_skill_paths(sc, exp_paths.iter().copied(), mgr) {
        return Ok(stop_report_code(4, &e));
    }
    let cur_sel = || {
        let rows = match editor {
            Editor::Upgrade(l) => gh_rows(l, sc, false)?,
            Editor::Remove { .. } => vercel_rows(
                sc,
                Selection::Write(&names, (target == Target::Pack).then_some(id)),
            )?,
        };
        select_edit(sc, &rows, id, target, editor)
    };
    let first = cur_sel()?;
    if first != *exp {
        return Ok(stop_report_code(4, t("cap_skills.err_selection_changed")));
    }
    let rm = matches!(editor, Editor::Remove { .. });
    let all_ag = matches!(
        editor,
        Editor::Remove {
            all_agents: true,
            ..
        }
    );
    let args = match editor {
        Editor::Remove { all_agents, .. } => remove_args(&names, all_agents, sc.worktree.is_none()),
        Editor::Upgrade(_) => upgrade_args(&names, &sc.skills),
    };
    let key = ObjectKey::new(mgr, id, &sc.skills.to_string_lossy());
    let joined = names.join(t("cap_skills.list_sep"));
    let imp_k = [
        "cap_skills.impact_selected_skills",
        "cap_skills.impact_selected_skills_all_agents",
    ][usize::from(all_ag)];
    let (imp, proj) = (tf1(imp_k, "names", &joined), sc.worktree.is_some());
    let op = match editor {
        Editor::Remove { npx, .. } => npx
            .op(
                (t("cap_skills.op_uninstall_skill"), &key, &imp),
                &args,
                proj,
            )
            .with_action_id(i18n::t_en("cap_skills.op_uninstall_skill")),
        Editor::Upgrade(ln) => {
            let hd = (t("cap_skills.op_upgrade_skill"), &key, imp.as_str());
            Operation::new(hd, (ln, &sc.cwd.path, &args), (proj, &[]))
                .with_action_id(i18n::t_en("cap_skills.op_upgrade_skill"))
                .with_upgrade(None)
        }
    };
    let before_md = if rm || pv {
        Vec::new()
    } else {
        read_manifests(&first)?
    };
    let still = Cell::new(false);
    let read = || {
        if rm {
            let outcome = read_removed_group(sc, &first);
            if matches!(
                outcome,
                ReadbackOutcome::ConfirmedFailure { exit_code: 1, .. }
            ) {
                still.set(true);
            }
            return outcome;
        }
        read_upgraded_group(sc, mgr, &first, &before_md, &cur_sel)
    };
    let check = || {
        if let Editor::Remove { npx, .. } = editor {
            npx.check()?;
        }
        let cur = cur_sel()?;
        ok_t(cur == first, "cap_skills.err_changed_after_preview")?;
        mutation_skill_paths(sc, cur.iter().map(|r| r.path.as_path()), mgr)
    };
    let res = op.exec_report(pv, check, read);
    Ok(res.inspect(|_| {
        if !pv && rm && still.get() && !all_ag {
            let _ = operation::warning(t("cap_skills.hint_still_present_all_agents"));
        }
    }))
}

fn read_manifests(rs: &[Skill]) -> Res<Vec<Vec<u8>>> {
    rs.iter().map(|r| super::manifest(&r.path)).collect()
}

fn format_upgrade_members_diff(
    before: &[Skill],
    before_md: &[Vec<u8>],
    after: &[Skill],
    after_md: &[Vec<u8>],
) -> (bool, String) {
    let mut updated = Vec::new();
    let total = after.len();
    for (new_r, new_md) in after.iter().zip(after_md) {
        let prev = before
            .iter()
            .zip(before_md)
            .find(|(old_r, _)| old_r.name == new_r.name && old_r.path == new_r.path);
        match prev {
            Some((old_r, old_md)) => {
                if old_r.version != new_r.version
                    && !old_r.version.is_empty()
                    && !new_r.version.is_empty()
                {
                    updated.push(format!(
                        "{}: {} → {}",
                        new_r.name, old_r.version, new_r.version
                    ));
                } else if old_r != new_r || old_md != new_md {
                    updated.push(new_r.name.clone());
                }
            }
            None => updated.push(new_r.name.clone()),
        }
    }
    if updated.is_empty() {
        let cnt = total.to_string();
        (
            false,
            tf1("cap_skills.upgrade_unchanged_count", "count", &cnt),
        )
    } else {
        let members = updated.join(t("cap_skills.list_sep"));
        let vs = [
            ("updated", updated.len().to_string()),
            ("total", total.to_string()),
            ("members", members),
        ];
        let refs: Vec<(&str, &str)> = vs.iter().map(|(k, v)| (*k, v.as_str())).collect();
        (true, tf("cap_skills.upgrade_updated_members", &refs))
    }
}

fn read_upgraded_group(
    sc: &Scope,
    mgr: &str,
    first: &[Skill],
    before_md: &[Vec<u8>],
    cur_sel: &dyn Fn() -> Res<Vec<Skill>>,
) -> ReadbackOutcome {
    let after = match cur_sel() {
        Ok(v) => v,
        Err(e) => return ReadbackOutcome::Unverified(e),
    };
    if let Err(e) = mutation_skill_paths(sc, after.iter().map(|r| r.path.as_path()), mgr) {
        return ReadbackOutcome::Unverified(e);
    }
    let eq = |(a, b): (&Skill, &Skill)| a.name == b.name && a.path == b.path;
    let same = after.len() == first.len() && after.iter().zip(first).all(eq);
    if !same {
        return ReadbackOutcome::ConfirmedFailure {
            exit_code: 5,
            changed: true,
            facts: t("cap_skills.err_readback_incomplete").into(),
        };
    }
    let after_md = match read_manifests(&after) {
        Ok(v) => v,
        Err(e) => return ReadbackOutcome::Unverified(e),
    };
    let (changed, facts) = format_upgrade_members_diff(first, before_md, &after, &after_md);
    ReadbackOutcome::Verified { changed, facts }
}

pub(super) fn remove_args(names: &[String], all_agents: bool, global: bool) -> Vec<String> {
    let mut args = vec!["remove".into()];
    args.extend_from_slice(names);
    args.extend([
        "--agent".into(),
        if all_agents { "*" } else { "codex" }.into(),
    ]);
    args.extend(global.then(|| "--global".into()));
    args
}
pub(super) fn upgrade_args(names: &[String], root: &Path) -> Vec<String> {
    let mut args = vec!["skill".into(), "update".into()];
    args.extend_from_slice(names);
    args.extend(["--dir".into(), disp(root)]);
    args
}
pub(super) fn vercel_update_args(name: Option<&str>, src: &str, project: bool) -> Vec<String> {
    let mut args = vec!["update".into()];
    args.extend(name.map(str::to_owned));
    let flag = if project { "--project" } else { "--global" };
    args.extend([flag.into(), "--source".into(), src.into()]);
    args
}
// Keep local lock spelling (file URLs and trailing separators) in both previews and argv.
pub(super) fn update_source<'a>(id: &'a str, rows: &'a [Skill]) -> &'a str {
    if Path::new(id).is_absolute() {
        return rows
            .iter()
            .min_by_key(|r| (&r.name, &r.path))
            .map_or(id, |r| &r.source);
    }
    id
}

fn read_vercel_updated(
    sc: &Scope,
    id: &str,
    target: Target,
    names: &[String],
    rows: &[Skill],
    before_md: &[Vec<u8>],
) -> ReadbackOutcome {
    let pack = target == Target::Pack;
    let cur = match vercel_rows(sc, Selection::Write(names, pack.then_some(id))) {
        Ok(v) => v,
        Err(e) => return ReadbackOutcome::Unverified(e),
    };
    let after: Vec<Skill> = filter_rows(&cur, target, id).into_iter().cloned().collect();
    let all_kept = rows.iter().all(|orig| {
        after
            .iter()
            .any(|r| r.name == orig.name && r.path == orig.path)
    });
    if !all_kept {
        return ReadbackOutcome::ConfirmedFailure {
            exit_code: 5,
            changed: true,
            facts: t("cap_skills.err_readback_incomplete").into(),
        };
    }
    let after_md = match read_manifests(&after) {
        Ok(v) => v,
        Err(e) => return ReadbackOutcome::Unverified(e),
    };
    let (changed, base) = format_upgrade_members_diff(rows, before_md, &after, &after_md);
    ReadbackOutcome::Verified {
        changed,
        facts: tf1("cap_skills.upgrade_shared_root_note", "facts", &base),
    }
}

fn vercel_update(
    group: &Group<'_>,
    id: &str,
    target: Target,
    pv: bool,
) -> Res<io::Result<ExecutionReport>> {
    let (sc, rows, pack) = (group.scope, &group.members, target == Target::Pack);
    ok_or(
        pack || rows.len() == 1,
        &tf1("cap_skills.err_vercel_clash", "id", id),
    )?;
    let (row, proj) = (&rows[0], sc.worktree.is_some());
    let src = if pack {
        update_source(id, rows)
    } else {
        row.source.as_str()
    };
    let names: Vec<_> = rows.iter().map(|r| r.name.clone()).collect();
    let check = || {
        let cur = vercel_rows(sc, Selection::Write(&names, pack.then_some(id)))?;
        let current: HashSet<_> = cur.iter().collect();
        let ok = rows.iter().all(|r| current.contains(r));
        ok_t(ok, "cap_skills.err_install_record_changed")
    };
    if let Err(e) = check() {
        return Ok(stop_report_code(4, &e));
    }
    let sl = crate::i18n::pick(proj, "cap_skills.scope_user", "cap_skills.scope_project");
    let target_label = if pack { src } else { row.name.as_str() };
    if !pack {
        ok_t(native_value(&row.name), "cap_skills.err_invalid_skill_name")?;
    }
    ok_t(native_value(src), "cap_skills.err_invalid_source")?;
    let args = vercel_update_args((!pack).then_some(&row.name), src, proj);
    if !pv && !tty() {
        let q = util::shell_arg(&sc.cwd.path.to_string_lossy());
        let cwd = if proj {
            format!("cd -- {q} && ")
        } else {
            String::new()
        };

        let note = help::vercel_update_scope();
        let msg = tf1("cap_skills.vercel_update_not_started", "note", note);
        let cmd = super::command(&format!("{cwd}npx {VERCEL_PACKAGE}"), &args);
        return Ok(
            operation::native_required(&msg, &cmd).map(|()| ExecutionReport {
                exit_code: ExitCode::FAILURE,
                verified_changed: None,
                banner: None,
            }),
        );
    }
    let before_md = if pv {
        Vec::new()
    } else {
        read_manifests(rows)?
    };
    if !pv {
        let pg = [
            format!("{target_label} · {sl} · {}", sc.skills.display()),
            help::vercel_update_scope().into(),
        ];
        let act = [ActionItem::new(t("cap_skills.act_vercel_native_upgrade"))];
        let picked = picker::dock(&pg, &act, t("cap_skills.title_upgrade_mode"));
        if picked.map_err(|e| e.to_string())?.is_none() {
            return Ok(Ok(ExecutionReport {
                exit_code: ExitCode::SUCCESS,
                verified_changed: None,
                banner: None,
            }));
        }
    }
    let npx = Npx::open(&sc.cwd.path)?;
    let key = ObjectKey::new(
        VERCEL,
        target_label,
        &format!("{sl} · {}", sc.cwd.path.display()),
    );
    let hd = (
        t("cap_skills.native_op_title"),
        &key,
        t("cap_skills.native_op_impact"),
    );
    let read = || read_vercel_updated(sc, id, target, &names, rows, &before_md);
    Ok(npx
        .op(hd, &args, true)
        .with_action_id(i18n::t_en("cap_skills.native_op_title"))
        .with_upgrade(None)
        .exec_report(
            pv,
            || {
                npx.check()?;
                check()
            },
            read,
        ))
}
fn scan_disk_blocking(sc: &Scope, wanted: &[String], rows: &[Skill], out: &mut Vec<String>) {
    let entries = match util::read_dir_checked(&sc.skills) {
        Ok(Some(es)) => es,
        Ok(None) => return,
        Err(e) => return out.push(format!("{} · {e}", disp(&sc.skills))),
    };
    let known: HashSet<_> = rows.iter().map(|r| &r.path).collect();
    let exact: HashSet<_> = wanted.iter().collect();
    let folded: HashSet<_> = wanted.iter().map(|n| n.to_ascii_lowercase()).collect();
    for e in entries {
        let (p, fname) = (e.path(), e.file_name().to_string_lossy().into_owned());
        if let Err(err) = p.symlink_metadata() {
            out.push(format!("{} · {err}", disp(&p)));
            continue;
        }
        let mf = p.join("SKILL.md");
        let hit = |txt: &str| {
            folded.contains(&fname.to_ascii_lowercase())
                || skill_name(txt).is_some_and(|n| exact.contains(&n))
        };
        match super::skill_md_ok(&p) {
            Err(err) => out.push(err),
            Ok(true) if !known.contains(&p) => match read_head(&mf) {
                Err(err) => out.push(format!("{} · {err}", disp(&mf))),
                Ok(txt) if hit(&txt) => {
                    out.push(format!("{} · {}", disp(&p), t("skill.unverified")));
                }
                Ok(_) => {}
            },
            Ok(_) => {}
        }
    }
}
fn read_removed_group(sc: &Scope, first: &[Skill]) -> ReadbackOutcome {
    if let Some(wt) = &sc.worktree {
        let ok_wt = dispatch::home()
            .and_then(|h| dispatch::worktree(&sc.start.path, &h.path))
            .is_ok_and(|cur| cur == *wt);
        if !ok_wt {
            return ReadbackOutcome::Unverified(t("cap_skills.err_changed_after_preview").into());
        }
    }
    if let Err(e) = dispatch::check_leaf(&sc.cwd.path, &sc.skills, true) {
        return ReadbackOutcome::Unverified(e);
    }
    let (base, lock) = match vercel_lock_path(sc) {
        Ok(v) => v,
        Err(e) => return ReadbackOutcome::Unverified(e),
    };
    let tr = match vercel_lock_at(&base, &lock) {
        Ok(v) => v,
        Err(e) => return ReadbackOutcome::Unverified(e),
    };
    let recorded: HashSet<_> = tr.keys().map(|n| vercel_name(n)).collect();
    let (mut rem, mut unverified) = (Vec::new(), None);
    for r in first {
        match util::present(&r.path) {
            Ok(true) => rem.push(r.name.as_str()),
            Ok(false) => {
                if recorded.contains(&r.name) && unverified.is_none() {
                    unverified = Some(t("cap_skills.err_native_record_remains").to_owned());
                }
            }
            Err(e) => {
                if unverified.is_none() {
                    unverified = Some(e);
                }
            }
        }
    }
    if !rem.is_empty() {
        let ns = rem.join(t("cap_skills.list_sep"));
        return ReadbackOutcome::ConfirmedFailure {
            exit_code: 1,
            changed: rem.len() != first.len(),
            facts: tf1("cap_skills.still_present", "names", &ns),
        };
    }
    if let Some(err) = unverified {
        return ReadbackOutcome::Unverified(err);
    }
    ReadbackOutcome::Verified {
        changed: true,
        facts: t("cap_skills.all_removed").into(),
    }
}
