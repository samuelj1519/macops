//! Skill pack commands (`mo pack`), shared pack mutation, and Vercel lockfile observation.

use super::pack_browse::read_packs;
use super::vercel::{
    Npx, VERCEL_PACKAGE, ask_source, display_source, exact_pack_source, native_value, run_native,
    source_id, vercel_lock_at, vercel_name,
};
use super::{Ctx, GH, Io, Res, Scope, Skill, VERCEL, disk, gh_inventory, hosted, install_gh};
use super::{launch, mutation_paths, package};
use crate::cli::{ObjectArgs, PackCommand};
use crate::dispatch::{self, Operation};
use crate::terminal::{operation, picker, presentation::tty};
use crate::util::{self, disp, jstr, need, ok_or, ok_t};
use crate::{app, help, i18n, object::ObjectKey};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

type Packs<'a> = BTreeMap<(String, &'a str, PathBuf), Vec<Skill>>;
type Opt<'a> = Option<&'a str>;
type ChangeFlags = (bool, bool, bool, bool);

pub(super) fn res_scopes_checked(val: Opt<'_>, ctx: Ctx<'_>) -> Res<(Vec<Scope>, Vec<String>)> {
    if let Some(v) = val {
        return Scope::resolve(v, ctx).map(|s| (vec![s], Vec::new()));
    }
    let user = Scope::resolve("user", ctx)?;
    let mut out = vec![user];
    let mut notices = Vec::new();
    match Scope::resolve("project", ctx) {
        Ok(sc) => out.push(sc),
        Err(e) if ctx.1.is_some() => return Err(e),
        Err(e) => {
            if let (Ok(cwd), Ok(home)) = (dispatch::cwd(ctx.0, ctx.1), dispatch::home())
                && dispatch::has_git_marker(&cwd.path, &home.path)
            {
                notices.push(e);
            }
        }
    }
    Ok((out, notices))
}
pub(super) fn res_scopes(val: Opt<'_>, ctx: Ctx<'_>) -> Res<Vec<Scope>> {
    res_scopes_checked(val, ctx).map(|(s, _)| s)
}
pub(crate) fn run(cmd: Option<&PackCommand>, caller: Opt<'_>, proj: Opt<'_>) -> Io {
    let ctx = (caller, proj);
    let Some(inner) = cmd else {
        let opts = [
            vec![i18n::t("cap_skills.scope_shared").into()],
            vec![i18n::t("cap_skills.scope_host").into()],
        ];
        let hdr = [i18n::t("cap_skills.col_scope")];
        if tty()
            && picker::choose_one(&hdr, &opts, i18n::t("cap_skills.title_packs"), 0)? == Some(1)
        {
            return hosted::browse();
        }
        return read_packs(None, false, ctx).unwrap_or_else(|e| app::stop(&e));
    };
    match inner {
        PackCommand::Native { preview, command } => {
            return run_native(command, *preview, ctx).unwrap_or_else(|r| app::stop(&r));
        }
        PackCommand::Catalog {
            source,
            manager,
            scope,
        } => {
            let go = || {
                ok_or(source_id(source), i18n::t("cap_skills.err_need_source_id"))?;
                package(manager, source, &Scope::resolve(scope, ctx)?)
            };
            return go().unwrap_or_else(|e| app::stop(&e));
        }
        _ => {}
    }
    let tgt = match inner {
        PackCommand::List(t) | PackCommand::Show(t) => t,
        PackCommand::Install { pack, .. }
        | PackCommand::Upgrade(pack)
        | PackCommand::Uninstall { pack, .. } => &pack.target,
        PackCommand::Catalog { .. } | PackCommand::Native { .. } => return Ok(ExitCode::SUCCESS),
    };
    if tgt.host.is_some() {
        return hosted::run(inner, tgt);
    }
    let sel = tgt.args.resolve();
    let res = match inner {
        PackCommand::List(_) => read_packs(Some(&sel), false, ctx),
        PackCommand::Show(_) => read_packs(Some(&sel), true, ctx),
        PackCommand::Install {
            pack,
            member,
            all_members,
        } => install_cap(&sel, None, member, (*all_members, pack.preview, true), ctx),
        PackCommand::Upgrade(w) => change(&sel, (true, false, w.preview, false), ctx),
        PackCommand::Uninstall { pack, all_agents } => {
            change(&sel, (true, true, pack.preview, *all_agents), ctx)
        }
        PackCommand::Catalog { .. } | PackCommand::Native { .. } => Ok(Ok(ExitCode::SUCCESS)),
    };
    res.unwrap_or_else(|e| app::stop(&e))
}
fn check_mgr(val: Opt<'_>) -> Res<Option<&'static str>> {
    match val {
        None => Ok(None),
        Some(GH) => Ok(Some(GH)),
        Some(VERCEL) => Ok(Some(VERCEL)),
        _ => Err(i18n::t("cap_skills.err_invalid_manager").into()),
    }
}
fn records(scopes: &[Scope], value: Opt<'_>) -> Res<(Vec<Skill>, Vec<String>, Vec<String>)> {
    let (mgr, mut rows, mut notices, mut blocking) =
        (check_mgr(value)?, Vec::new(), Vec::new(), Vec::new());
    let has_gh = mgr == Some(GH) || dispatch::executable("gh", &["shims"]).is_ok();
    for sc in scopes {
        for bin in [GH, VERCEL] {
            if mgr.is_some_and(|req| req != bin) {
                continue;
            }
            match observed(sc, bin) {
                Ok(v) => rows.extend(v),
                Err(e) => {
                    let msg = format!("{bin} · {} · {e}", sc.1.display());
                    if bin == VERCEL || has_gh {
                        blocking.push(msg.clone());
                    }
                    notices.push(msg);
                }
            }
        }
    }
    Ok((rows, notices, blocking))
}
pub(super) fn pack_groups(
    scopes: &[Scope],
    mgr: Opt<'_>,
    id: Opt<'_>,
) -> Res<(Packs<'static>, Vec<String>)> {
    let (items, notices, _) = records(scopes, mgr)?;
    let mut groups: Packs<'static> = BTreeMap::new();
    for r in items {
        if id.is_none_or(|s| exact_pack_source(&r.2, s)) {
            let key = (display_source(&r.2), r.1, r.5.clone());
            groups.entry(key).or_default().push(r);
        }
    }
    Ok((groups, notices))
}
pub(super) fn observed(sc: &Scope, mgr: &'static str) -> Res<Vec<Skill>> {
    if mgr == GH {
        return gh_inventory(&launch(GH, sc, None)?, sc);
    }
    let (base, lock) = vercel_lock_path(sc)?;
    let mut out = Vec::new();
    for (k, v) in vercel_lock_at(&base, &lock)? {
        let src = need(jstr(&v, "source"), "cap.err_vercel_lock_format")?.to_owned();
        let name = vercel_name(&k);
        let path = sc.1.join(&name);
        let mf = path.join("SKILL.md");
        match mf.metadata() {
            Ok(m) if m.is_file() => out.push(Skill::new(name, VERCEL, src, (path, sc.1.clone()))),
            Ok(_) => {}
            Err(e) if super::doctor::is_dangling_err(&e) => {}
            Err(e) => return Err(format!("{} · {e}", disp(&mf))),
        }
    }
    Ok(out)
}
pub(super) fn vercel_lock_path(sc: &Scope) -> Res<(PathBuf, PathBuf)> {
    if sc.3.is_some() {
        return Ok((sc.0.path.clone(), sc.0.path.join("skills-lock.json")));
    }
    if let Some(dir) = util::env_path("XDG_STATE_HOME") {
        ok_t(dir.is_absolute(), "cap_skills.err_xdg_state_abs")?;
        let base = need(
            dir.ancestors().find(|p| p.is_dir()),
            "cap_skills.err_lock_parent",
        )?;
        return Ok((base.into(), dir.join("skills/.skill-lock.json")));
    }
    Ok((
        sc.0.path.clone(),
        sc.0.path.join(".agents/.skill-lock.json"),
    ))
}
pub(super) fn install_cap(
    tgt: &ObjectArgs,
    s: Opt<'_>,
    ms: &[String],
    (all, pv, pack): (bool, bool, bool),
    ctx: Ctx<'_>,
) -> Res<Io> {
    let prompted;
    let id = match tgt.id.as_deref() {
        Some(v) => v,
        None if pack => {
            prompted = ask_source(tty()).map_err(|e| e.to_string())?;
            let Some(v) = prompted.as_deref() else {
                return Ok(Ok(ExitCode::SUCCESS));
            };
            v
        }
        None => return Err(i18n::t("cap_skills.err_need_skill_and_source").into()),
    };
    let (src, mems) = if pack {
        ok_t(s.is_none(), "cap_skills.err_pack_pos_has_source")?;
        (id, ms.to_vec())
    } else {
        ok_t(
            dispatch::scalar(id) && !all && ms.is_empty(),
            "cap_skills.err_single_skill_args",
        )?;
        (
            need(s, "cap_skills.err_single_skill_source")?,
            vec![id.into()],
        )
    };
    ok_t(source_id(src), "cap_skills.err_source_format")?;
    let chosen = tgt
        .scope
        .as_deref()
        .map(|v| Scope::resolve(v, ctx))
        .transpose()?;
    let is_proj = chosen.as_ref().is_some_and(|v| v.3.is_some());
    let def_m = [VERCEL, GH][usize::from(is_proj)];
    if check_mgr(tgt.manager.as_deref())?.unwrap_or(def_m) == GH {
        let sc = chosen.unwrap_or(Scope::resolve("user", ctx)?);
        return install_gh(src, &sc, &mems, (all, pv));
    }
    ok_t(!is_proj, "cap_skills.err_vercel_add_user_only")?;
    ok_t(
        mems.iter().all(|n| dispatch::scalar(n)),
        "cap_skills.err_member_needs_name",
    )?;
    let pv = crate::cli::preview_only(pv);
    let ready = pv || tty() || ((!mems.is_empty() || all) && chosen.is_some());
    ok_t(ready, "cap_skills.err_non_tty_install")?;
    let scopes = chosen.map_or_else(|| res_scopes(None, ctx), |v| Ok(vec![v]))?;
    install_vercel(&scopes, src, &mems, (all, pv))
}
fn install_vercel(scopes: &[Scope], src: &str, mems: &[String], fl: (bool, bool)) -> Res<Io> {
    let (all, pv) = fl;
    let primary = need(scopes.last(), "cap_skills.err_no_shared_scope")?;
    let npx = Npx::open(&primary.2.path)?;
    let mut args = ["add", src, "--agent", "codex"].map(str::to_owned).to_vec();
    args.extend(primary.3.is_none().then(|| "--global".into()));
    if all {
        args.extend(["--skill".into(), "*".into()]);
    } else if !mems.is_empty() {
        args.push("--skill".into());
        args.extend_from_slice(mems);
    }
    let chk = || {
        scopes
            .iter()
            .try_for_each(|s| mutation_paths(s, mems, VERCEL))
    };
    chk()?;
    let obs = || -> Res<Vec<Skill>> {
        let mut out = Vec::new();
        for sc in scopes {
            let hit = |r: &Skill| {
                let eq = |n: &String| vercel_name(n) == vercel_name(&r.0);
                exact_pack_source(&r.2, src) && (mems.is_empty() || mems.iter().any(eq))
            };
            out.extend(observed(sc, VERCEL)?.into_iter().filter(hit));
        }
        Ok(out)
    };
    let (before, dirs) = (
        obs()?,
        scopes.iter().map(|s| disp(&s.1)).collect::<Vec<_>>(),
    );
    let key = ObjectKey::new(VERCEL, src, &dirs.join(" / "));
    let op = npx.op(
        (
            i18n::t("cap_skills.op_install_skill"),
            &key,
            i18n::t("cap_skills.impact_shared_only"),
        ),
        &args,
        primary.3.is_some(),
    );
    let read = || {
        obs().map(|a| {
            let msg = i18n::tf(
                "cap_skills.verified_count",
                &[("count", &a.len().to_string())],
            );
            (a != before, msg)
        })
    };
    Ok(op.exec(pv, || npx.check().and_then(|()| chk()), read))
}
fn filter_rows(rows: &[Skill], pack: bool, id: &str) -> Vec<Skill> {
    let hit = |r: &&Skill| {
        if pack {
            exact_pack_source(&r.2, id)
        } else {
            r.0 == id
        }
    };
    let mut sel: Vec<_> = rows.iter().filter(hit).cloned().collect();
    sel.sort_by(|a, b| (&a.0, &a.4).cmp(&(&b.0, &b.4)));
    sel
}
fn check_vercel_unique(sc: &Scope, rows: &[Skill]) -> Res {
    let (base, lock) = vercel_lock_path(sc)?;
    let recs = vercel_lock_at(&base, &lock)?;
    for r in rows {
        let n = recs.keys().filter(|k| vercel_name(k) == r.0).count();
        let msg = i18n::tf("cap_skills.err_vercel_name_collision", &[("name", &r.0)]);
        ok_or(vercel_name(&r.0) == r.0 && n == 1, &msg)?;
    }
    Ok(())
}
pub(super) fn change(
    target: &ObjectArgs,
    (pack, rm, pv, all_ag): ChangeFlags,
    ctx: Ctx<'_>,
) -> Res<Io> {
    let id = need(target.id.as_deref(), "cap_skills.err_need_target")?;
    ok_t(
        [dispatch::scalar(id), source_id(id)][usize::from(pack)],
        "cap_skills.err_invalid_target",
    )?;
    let pv = crate::cli::preview_only(pv);
    let (scopes, scope_notices) = res_scopes_checked(target.scope.as_deref(), ctx)?;
    let (rows, mut notices, mut blocking) = records(&scopes, target.manager.as_deref())?;
    notices.extend(scope_notices.iter().cloned());
    blocking.extend(scope_notices);
    let mut groups = Vec::new();
    for sc in scopes {
        for mgr in [GH, VERCEL] {
            let keep = |r: &&Skill| r.1 == mgr && r.5 == sc.1;
            let in_sc: Vec<_> = rows.iter().filter(keep).cloned().collect();
            let hit = filter_rows(&in_sc, pack, id);
            if !hit.is_empty() {
                groups.push((sc.clone(), mgr, hit));
            }
        }
    }
    let miss = if notices.is_empty() {
        i18n::tf("cap_skills.err_not_found", &[("id", id)])
    } else {
        i18n::tf(
            "cap_skills.err_not_found_with_notices",
            &[("id", id), ("notices", &notices.join(" / "))],
        )
    };
    ok_or(!groups.is_empty(), &miss)?;
    if !blocking.is_empty() {
        let m = i18n::tf(
            "cap_skills.err_unverified_scopes",
            &[("notices", &blocking.join(" / "))],
        );
        return Ok(app::stop_code(4, &m));
    }
    let fmt = |(s, m, r): &(Scope, &str, Vec<Skill>)| {
        let c = r.len().to_string();
        i18n::tf(
            "cap_skills.scope_choice_label",
            &[("manager", m), ("dir", &disp(&s.1)), ("count", &c)],
        )
    };
    let labels: Vec<_> = groups.iter().map(fmt).collect();
    let (sc, mgr, first) = if groups.len() == 1 {
        &groups[0]
    } else if tty() {
        let tbl: Vec<_> = labels.iter().map(|l| vec![l.clone()]).collect();
        let shdr = [i18n::t("cap_skills.col_install_scope")];
        let res = picker::choose_one(&shdr, &tbl, i18n::t("cap_skills.title_pick_scope"), 0);
        let Some(i) = res.map_err(|e| e.to_string())? else {
            return Ok(Ok(ExitCode::SUCCESS));
        };
        &groups[i]
    } else {
        let joined = labels.join(" / ");
        return Ok(app::stop_code(
            3,
            &i18n::tf("cap_skills.err_multiple_scopes", &[("choices", &joined)]),
        ));
    };
    match (*mgr, rm) {
        (VERCEL, false) => vercel_update(sc, first, id, (pack, pv)),
        (GH, true) => Err(i18n::t("cap_skills.err_gh_no_uninstall").into()),
        _ => edit_group(sc, mgr, first, id, (pack, rm, pv, all_ag)),
    }
}
fn vercel_update(sc: &Scope, rows: &[Skill], id: &str, (pack, pv): (bool, bool)) -> Res<Io> {
    let clash = i18n::tf("cap_skills.err_vercel_clash", &[("id", id)]);
    ok_or(pack || rows.len() == 1, &clash)?;
    check_vercel_unique(sc, rows)?;
    let (row, proj) = (&rows[0], sc.3.is_some());
    let (sl, flag) = [
        (i18n::t("cap_skills.scope_user"), "--global"),
        (i18n::t("cap_skills.scope_project"), "--project"),
    ][usize::from(proj)];
    let src = [row.2.as_str(), id][usize::from(pack && !Path::new(id).is_absolute())];
    let target = [row.0.as_str(), src][usize::from(pack)];
    let mut args = vec!["update".into()];
    if !pack {
        ok_t(native_value(&row.0), "cap_skills.err_invalid_skill_name")?;
        args.push(row.0.clone());
    }
    ok_t(native_value(src), "cap_skills.err_invalid_source")?;
    args.extend([flag.into(), "--source".into(), src.into()]);
    if !pv && !tty() {
        let qcwd = util::quote(&sc.2.path.to_string_lossy());
        let cwd = if proj {
            format!("cd -- {qcwd} && ")
        } else {
            String::new()
        };
        let qargs: Vec<_> = args.iter().map(|a| util::quote(a)).collect();
        let msg = i18n::tf(
            "cap_skills.vercel_update_not_started",
            &[("note", help::vercel_update_scope())],
        );
        let cmd = format!("{cwd}npx {VERCEL_PACKAGE} {}", qargs.join(" "));
        return Ok(operation::native_required(&msg, &cmd).map(|()| ExitCode::FAILURE));
    }
    if !pv {
        let hdr = format!("{target} · {sl} · {}", sc.1.display());
        let page = [hdr, help::vercel_update_scope().into()];
        let act = [i18n::t("cap_skills.act_vercel_native_upgrade").into()];
        let chosen = picker::page(&page, &act, i18n::t("cap_skills.title_upgrade_mode"))
            .map_err(|e| e.to_string())?;
        if chosen.is_none() {
            return Ok(Ok(ExitCode::SUCCESS));
        }
    }
    let npx = Npx::open(&sc.2.path)?;
    let sc_s = format!("{sl} · {}", sc.2.path.display());
    let key = ObjectKey::new(VERCEL, target, &sc_s);
    let head = (
        i18n::t("cap_skills.native_op_title"),
        &key,
        i18n::t("cap_skills.native_op_impact"),
    );
    let op = npx.op(head, &args, true);
    Ok(op.run_native(pv, || {
        npx.check()?;
        let cur = observed(sc, VERCEL)?;
        ok_t(
            rows.iter().all(|r| cur.contains(r)),
            "cap_skills.err_install_record_changed",
        )
    }))
}
fn select_edit(sc: &Scope, rows: &[Skill], id: &str, (pack, rm): (bool, bool)) -> Res<Vec<Skill>> {
    let sel = filter_rows(rows, pack, id);
    if rm {
        check_vercel_unique(sc, &sel)?;
    } else {
        let phys = disk(&sc.1, "disk");
        let clash = |r: &Skill| {
            phys.iter()
                .any(|c| c.4 != r.4 && c.0.eq_ignore_ascii_case(&r.0))
        };
        ok_t(!sel.iter().any(clash), "cap_skills.err_shared_name_clash")?;
    }
    let dup = |r: &Skill| {
        let eq = |c: &&Skill| c.0.eq_ignore_ascii_case(&r.0);
        !dispatch::scalar(&r.0) || rows.iter().filter(eq).count() != 1
    };
    ok_t(
        !sel.iter().any(dup),
        "cap_skills.err_skill_ambiguous_or_unsafe",
    )?;
    Ok(sel)
}
fn edit_group(sc: &Scope, mgr: &'static str, exp: &[Skill], id: &str, fl: ChangeFlags) -> Res<Io> {
    let (pack, rm, pv, all_ag) = fl;
    let npx = rm.then(|| Npx::open(&sc.2.path)).transpose()?;
    let gh = (!rm).then(|| launch(GH, sc, None)).transpose()?;
    let cur_sel = || {
        let rows = gh
            .as_ref()
            .map_or_else(|| observed(sc, mgr), |l| gh_inventory(l, sc))?;
        select_edit(sc, &rows, id, (pack, rm))
    };
    let first = cur_sel()?;
    ok_or(first == exp, i18n::t("cap_skills.err_selection_changed"))?;
    let names: Vec<_> = first.iter().map(|r| r.0.clone()).collect();
    mutation_paths(sc, &names, mgr)?;
    let base: &[&str] = [&["skill", "update"][..], &["remove"][..]][usize::from(rm)];
    let mut args: Vec<String> = base.iter().map(|&s| s.into()).collect();
    args.extend_from_slice(&names);
    if rm {
        let agent = if all_ag { "*" } else { "codex" };
        args.extend(["--agent".into(), agent.into()]);
        args.extend(sc.3.is_none().then(|| "--global".into()));
    } else {
        args.extend(["--dir".into(), disp(&sc.1)]);
    }
    let key = ObjectKey::new(mgr, id, &sc.1.to_string_lossy());
    let joined_names = names.join(i18n::t("cap_skills.list_sep"));
    let imp_key = if rm && all_ag {
        "cap_skills.impact_selected_skills_all_agents"
    } else {
        "cap_skills.impact_selected_skills"
    };
    let (imp, proj) = (
        i18n::tf(imp_key, &[("names", &joined_names)]),
        sc.3.is_some(),
    );
    let op = match (&npx, &gh) {
        (Some(n), _) => n.op(
            (i18n::t("cap_skills.op_uninstall_skill"), &key, &imp),
            &args,
            proj,
        ),
        (_, Some(ln)) => Operation::new(
            (i18n::t("cap_skills.op_upgrade_skill"), &key, &imp),
            (ln, &sc.2.path, &args),
            (proj, &[]),
        ),
        _ => return Err(i18n::t("cap_skills.err_executor_uninit").into()),
    };
    let md = |rs: &[Skill]| -> Res<Vec<Vec<u8>>> {
        rs.iter()
            .map(|r| {
                let p = r.4.join("SKILL.md");
                std::fs::read(&p).map_err(|e| format!("{} · {e}", disp(&p)))
            })
            .collect()
    };
    let before_md = if rm || pv { Vec::new() } else { md(&first)? };
    let still_present = Cell::new(false);
    let read = || {
        if rm {
            let (changed, rem, msg) = read_removed_group(sc, &first)?;
            still_present.set(rem);
            return Ok((changed, msg));
        }
        let after = cur_sel()?;
        ok_t(
            after.len() == first.len(),
            "cap_skills.err_readback_incomplete",
        )?;
        let after_md = md(&after)?;
        let c = after.len().to_string();
        Ok((
            after != first || after_md != before_md,
            i18n::tf("cap_skills.verified_count", &[("count", &c)]),
        ))
    };
    let check = || {
        npx.as_ref().map_or(Ok(()), Npx::check)?;
        mutation_paths(sc, &names, mgr)?;
        ok_t(cur_sel()? == first, "cap_skills.err_changed_after_preview")
    };
    let res = op.exec(pv, check, read);
    Ok(res.map(|code| {
        if !pv && rm {
            super::pack_browse::finish_remove(sc, &names, all_ag, still_present.get(), code)
        } else {
            code
        }
    }))
}
fn read_removed_group(sc: &Scope, first: &[Skill]) -> Res<(bool, bool, String)> {
    let (base, lock) = vercel_lock_path(sc)?;
    let (tr, mut rem) = (vercel_lock_at(&base, &lock)?, Vec::new());
    for r in first {
        if util::present(&r.4)? {
            rem.push(r.0.as_str());
        } else {
            ok_or(
                !tr.keys().any(|n| vercel_name(n) == r.0),
                i18n::t("cap_skills.err_native_record_remains"),
            )?;
        }
    }
    let msg = if rem.is_empty() {
        i18n::t("cap_skills.all_removed").into()
    } else {
        i18n::tf(
            "cap_skills.still_present",
            &[("names", &rem.join(i18n::t("cap_skills.list_sep")))],
        )
    };
    Ok((rem.len() != first.len(), !rem.is_empty(), msg))
}
