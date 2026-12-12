//! Skill pack commands (`mo pack`), shared pack mutation, and Vercel lockfile observation.
use super::pack_browse::{read_packs, scan_disk_blocking, vercel_update};
use super::vercel::{
    Npx, ask_source, display_source, exact_pack_source, source_id, vercel_lock_at, vercel_name,
};
use super::{Ctx, GH, Io, Res, Scope, Skill, VERCEL, disk, gh_rows, hosted, install_gh};
use super::{launch, mutation_paths, package};
use crate::cli::{ObjectArgs, PackCommand};
use crate::dispatch::{self, Operation};
use crate::i18n::{t, tf, tf1};
use crate::terminal::{picker, presentation::tty};
use crate::util::{self, disp, jstr, need, ok_or, ok_t};
use crate::{app, object::ObjectKey};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;
use std::process::ExitCode;
type Packs<'a> = BTreeMap<(String, &'a str, PathBuf), Vec<Skill>>;
type Opt<'a> = Option<&'a str>;
type ChangeFlags = (bool, bool, bool, bool);
pub(super) fn res_scopes_checked(val: Opt<'_>, ctx: Ctx<'_>) -> Res<(Vec<Scope>, Vec<String>)> {
    if let Some(v) = val {
        return Scope::resolve(v, ctx).map(|s| (vec![s], Vec::new()));
    }
    let mut out = vec![Scope::resolve("user", ctx)?];
    let mut notices = Vec::new();
    match Scope::resolve("project", ctx) {
        Ok(sc) => out.push(sc),
        Err(e) if ctx.1.is_some() => return Err(e),
        Err(e) => match dispatch::cwd(ctx.0, ctx.1) {
            Err(ce) if ctx.0.is_some_and(|c| c != "-") => return Err(ce),
            Ok(c) if dispatch::home().is_ok_and(|h| dispatch::has_git_marker(&c.path, &h.path)) => {
                notices.push(e);
            }
            _ => {}
        },
    }
    Ok((out, notices))
}
pub(crate) fn run(cmd: Option<&PackCommand>, caller: Opt<'_>, proj: Opt<'_>) -> Io {
    let ctx = (caller, proj);
    let Some(inner) = cmd else {
        let opts = [
            vec![t("cap_skills.scope_shared").into()],
            vec![t("cap_skills.scope_host").into()],
        ];
        let hdr = [t("cap_skills.col_scope")];
        if tty() && picker::choose_one(&hdr, &opts, t("cap_skills.title_packs"), 0)? == Some(1) {
            return hosted::browse();
        }
        return read_packs(&ObjectArgs::default(), false, ctx).unwrap_or_else(|e| app::stop(&e));
    };
    let tgt = match inner {
        PackCommand::Native { preview, command } => {
            return super::vercel::run_native(command, *preview, ctx)
                .unwrap_or_else(|r| app::stop(&r));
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
            return go().unwrap_or_else(|e| app::stop(&e));
        }
        PackCommand::List(t) | PackCommand::Show(t) => t,
        PackCommand::Install { pack, .. }
        | PackCommand::Upgrade(pack)
        | PackCommand::Uninstall { pack, .. } => &pack.target,
    };
    if tgt.host.is_some() {
        return hosted::run(inner, tgt);
    }
    let sel = tgt.args.resolve();
    let res = match inner {
        PackCommand::List(_) => read_packs(&sel, false, ctx),
        PackCommand::Show(_) => read_packs(&sel, true, ctx),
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
        _ => Err(t("cap_skills.err_invalid_manager").into()),
    }
}
type Records = (Vec<Skill>, Vec<String>, Vec<String>);
fn records(scopes: &[Scope], value: Opt<'_>, member: Opt<'_>) -> Res<Records> {
    let (mut rows, mut notices, mut blocking) = (Vec::new(), Vec::new(), Vec::new());
    let mgr = check_mgr(value)?;
    let gh = (mgr != Some(VERCEL)).then(|| dispatch::executable("gh", &["shims"]));
    for sc in scopes {
        for bin in [GH, VERCEL] {
            if mgr.is_some_and(|req| req != bin) {
                continue;
            }
            let read = match bin {
                GH => launch(GH, sc, gh.as_ref().and_then(|r| r.as_ref().ok()))
                    .and_then(|l| gh_rows(&l, sc, false)),
                _ => vercel_rows(sc, Selection::Read(member)),
            };
            match read {
                Ok(v) => rows.extend(v),
                Err(e) => {
                    let msg = format!("{bin} · {} · {e}", sc.1.display());
                    if bin == VERCEL || mgr == Some(GH) || matches!(gh, Some(Ok(_))) {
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
    let (items, notices, _) = records(scopes, mgr, None)?;
    let mut groups: Packs<'static> = BTreeMap::new();
    for r in items {
        if id.is_none_or(|s| exact_pack_source(&r.2, s)) {
            let key = (display_source(&r.2), r.1, r.5.clone());
            groups.entry(key).or_default().push(r);
        }
    }
    Ok((groups, notices))
}
#[derive(Clone, Copy)]
pub(super) enum Selection<'a> {
    Read(Opt<'a>),
    Write(&'a [String], Opt<'a>),
}
pub(super) fn vercel_rows(sc: &Scope, filter: Selection<'_>) -> Res<Vec<Skill>> {
    let (base, lock) = vercel_lock_path(sc)?;
    let recs = vercel_lock_at(&base, &lock)?;
    let mut targets = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let clash = |n: &str| tf1("cap_skills.err_vercel_name_collision", "name", n);
    if let Selection::Write(names, src) = filter {
        for n in names {
            if !targets.insert(vercel_name(n)) {
                return Err(clash(n));
            }
        }
        if let Some(s) = src {
            let related = |(k, v): (&String, &serde_json::Value)| {
                exact_pack_source(jstr(v, "source")?, s).then(|| vercel_name(k))
            };
            targets.extend(recs.iter().filter_map(related));
        }
        mutation_paths(sc, &targets, VERCEL)?;
    }
    let mut out = Vec::new();
    for (k, v) in recs {
        let name = vercel_name(&k);
        match filter {
            // Keep other managed paths recognizable during the disk scan.
            Selection::Read(Some(id)) if name != id && jstr(&v, "source").is_none() => continue,
            Selection::Write(..) if !targets.contains(&name) => continue,
            Selection::Write(..) if !seen.insert(name.clone()) => return Err(clash(&name)),
            _ => {}
        }
        let src = need(jstr(&v, "source"), "cap.err_vercel_lock_format")?.to_owned();
        let path = sc.1.join(&name);
        if super::skill_md_ok(&path)? {
            out.push(Skill::new(name, VERCEL, src, (path, sc.1.clone())));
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
        None => return Err(t("cap_skills.err_need_skill_and_source").into()),
    };
    let (src, mems) = if pack {
        ok_t(s.is_none(), "cap_skills.err_pack_pos_has_source")?;
        (id, ms.to_vec())
    } else {
        let ok = dispatch::scalar(id) && !all && ms.is_empty();
        ok_t(ok, "cap_skills.err_single_skill_args")?;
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
    let ok = pv || tty() || ((!mems.is_empty() || all) && chosen.is_some());
    ok_t(ok, "cap_skills.err_non_tty_install")?;
    let scopes = match chosen {
        Some(v) => vec![v],
        None => res_scopes_checked(None, ctx)?.0,
    };
    install_vercel(&scopes, src, &mems, (all, pv))
}
fn install_vercel(scopes: &[Scope], src: &str, mems: &[String], fl: (bool, bool)) -> Res<Io> {
    let (all, pv) = fl;
    let primary = need(scopes.last(), "cap_skills.err_no_shared_scope")?;
    let npx = Npx::open(&primary.0.path)?;
    let mut args = ["add", src, "--agent", "codex"].map(str::to_owned).to_vec();
    args.extend(primary.3.is_none().then(|| "--global".into()));
    if all {
        args.extend(["--skill".into(), "*".into()]);
    } else if !mems.is_empty() {
        args.push("--skill".into());
        args.extend_from_slice(mems);
    }
    let obs = || -> Res<Vec<Skill>> {
        let mut out = Vec::new();
        let source = mems.is_empty().then_some(src);
        for sc in scopes {
            out.extend(vercel_rows(sc, Selection::Write(mems, source))?);
        }
        out.retain(|r| exact_pack_source(&r.2, src));
        Ok(out)
    };
    let before = match obs() {
        Ok(v) => v,
        Err(e) => return Ok(app::stop_code(4, &e)),
    };
    let dirs: Vec<_> = scopes.iter().map(|s| disp(&s.1)).collect();
    let key = ObjectKey::new(VERCEL, src, &dirs.join(" / "));
    let hd = (
        t("cap_skills.op_install_skill"),
        &key,
        t("cap_skills.impact_shared_only"),
    );
    let op = npx.op(hd, &args, primary.3.is_some());
    let read = || {
        let a = obs()?;
        let names: HashSet<_> = a.iter().map(|r| &r.0).collect();
        let complete = mems.iter().all(|m| names.contains(&vercel_name(m)));
        ok_t(complete, "cap_skills.err_readback_incomplete")?;
        let c = a.len().to_string();
        Ok((a != before, tf1("cap_skills.verified_count", "count", &c)))
    };
    Ok(op.exec(pv, || npx.check().and_then(|()| obs().map(drop)), read))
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
pub(super) fn change(
    target: &ObjectArgs,
    (pack, rm, pv, all_ag): ChangeFlags,
    ctx: Ctx<'_>,
) -> Res<Io> {
    let id = need(target.id.as_deref(), "cap_skills.err_need_target")?;
    let valid = [dispatch::scalar(id), source_id(id)][usize::from(pack)];
    ok_t(valid, "cap_skills.err_invalid_target")?;
    let pv = crate::cli::preview_only(pv);
    let (mgr, _, scope) = target.parts();
    let (scopes, scope_notices) = res_scopes_checked(scope, ctx)?;
    let (rows, mut notices, mut blocking) = records(&scopes, mgr, (!pack).then_some(id))?;
    let matching = filter_rows(&rows, pack, id);
    let wanted: Vec<_> = if pack {
        matching.iter().map(|r| r.0.clone()).collect()
    } else {
        vec![id.to_owned()]
    };
    for sc in &scopes {
        scan_disk_blocking(sc, &wanted, &rows, &mut blocking);
    }
    notices.extend(scope_notices.iter().cloned());
    blocking.extend(scope_notices);
    let mut groups = Vec::new();
    for sc in scopes {
        for mgr in [GH, VERCEL] {
            let here = |r: &&Skill| r.1 == mgr && r.5 == sc.1;
            let hit: Vec<_> = matching.iter().filter(here).cloned().collect();
            if !hit.is_empty() {
                groups.push((sc.clone(), mgr, hit));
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
        return Ok(app::stop_code(4, &msg));
    }
    let fmt = |(s, m, r): &(Scope, &str, Vec<Skill>)| {
        let (d, c) = (disp(&s.1), r.len().to_string());
        let vs = [("manager", *m), ("dir", &d), ("count", &c)];
        tf("cap_skills.scope_choice_label", &vs)
    };
    let (sc, mgr, first) = if groups.len() == 1 {
        &groups[0]
    } else if tty() {
        let tbl: Vec<_> = groups.iter().map(|g| vec![fmt(g)]).collect();
        let hdr = [t("cap_skills.col_install_scope")];
        let res = picker::choose_one(&hdr, &tbl, t("cap_skills.title_pick_scope"), 0);
        let Some(i) = res.map_err(|e| e.to_string())? else {
            return Ok(Ok(ExitCode::SUCCESS));
        };
        &groups[i]
    } else {
        let choices = groups.iter().map(fmt).collect::<Vec<_>>().join(" / ");
        let msg = tf1("cap_skills.err_multiple_scopes", "choices", &choices);
        return Ok(app::stop_code(3, &msg));
    };
    match (*mgr, rm) {
        (VERCEL, false) => vercel_update(sc, first, id, (pack, pv)),
        (GH, true) => Err(t("cap_skills.err_gh_no_uninstall").into()),
        _ => edit_group(sc, mgr, first, id, (pack, rm, pv, all_ag)),
    }
}
fn select_edit(sc: &Scope, rows: &[Skill], id: &str, (pack, rm): (bool, bool)) -> Res<Vec<Skill>> {
    let sel = filter_rows(rows, pack, id);
    let key = |r: &Skill| r.0.to_ascii_lowercase();
    if !rm {
        let phys = disk(&sc.1, "disk", &HashSet::new());
        let by_name = super::unique_by(&phys, key);
        let clash = |r: &Skill| {
            by_name
                .get(&key(r))
                .is_some_and(|v| v.is_none_or(|c| c.4 != r.4))
        };
        ok_t(!sel.iter().any(clash), "cap_skills.err_shared_name_clash")?;
    }
    let by_name = super::unique_by(rows, key);
    let valid = |r: &Skill| dispatch::scalar(&r.0) && matches!(by_name.get(&key(r)), Some(Some(_)));
    ok_t(
        sel.iter().all(valid),
        "cap_skills.err_skill_ambiguous_or_unsafe",
    )?;
    Ok(sel)
}
fn edit_group(sc: &Scope, mgr: &'static str, exp: &[Skill], id: &str, fl: ChangeFlags) -> Res<Io> {
    let (pack, rm, pv, all_ag) = fl;
    let npx = rm.then(|| Npx::open(&sc.0.path)).transpose()?;
    let gh = (!rm).then(|| launch(GH, sc, None)).transpose()?;
    let names: Vec<_> = exp.iter().map(|r| r.0.clone()).collect();
    let cur_sel = || {
        let rows = match &gh {
            Some(l) => gh_rows(l, sc, false)?,
            None => vercel_rows(sc, Selection::Write(&names, pack.then_some(id)))?,
        };
        select_edit(sc, &rows, id, (pack, rm))
    };
    let first = cur_sel()?;
    ok_or(first == exp, t("cap_skills.err_selection_changed"))?;
    if let Err(e) = mutation_paths(sc, &names, mgr) {
        return Ok(app::stop_code(4, &e));
    }
    let base: &[&str] = [&["skill", "update"][..], &["remove"][..]][usize::from(rm)];
    let mut args: Vec<String> = base.iter().map(|&s| s.into()).collect();
    args.extend_from_slice(&names);
    if rm {
        args.extend(["--agent".into(), if all_ag { "*" } else { "codex" }.into()]);
        args.extend(sc.3.is_none().then(|| "--global".into()));
    } else {
        args.extend(["--dir".into(), disp(&sc.1)]);
    }
    let key = ObjectKey::new(mgr, id, &sc.1.to_string_lossy());
    let joined = names.join(t("cap_skills.list_sep"));
    let imp_k = [
        "cap_skills.impact_selected_skills",
        "cap_skills.impact_selected_skills_all_agents",
    ][usize::from(rm && all_ag)];
    let (imp, proj) = (tf1(imp_k, "names", &joined), sc.3.is_some());
    let op = match (&npx, &gh) {
        (Some(n), _) => n.op(
            (t("cap_skills.op_uninstall_skill"), &key, &imp),
            &args,
            proj,
        ),
        (_, Some(ln)) => {
            let hd = (t("cap_skills.op_upgrade_skill"), &key, imp.as_str());
            Operation::new(hd, (ln, &sc.0.path, &args), (proj, &[]))
        }
        _ => return Err(t("cap_skills.err_executor_uninit").into()),
    };
    let md = |rs: &[Skill]| {
        rs.iter()
            .map(|r| super::manifest(&r.4))
            .collect::<Res<Vec<_>>>()
    };
    let before_md = if rm || pv { Vec::new() } else { md(&first)? };
    let still = Cell::new(false);
    let read = || {
        if rm {
            let (chg, rem, msg) = super::pack_browse::read_removed_group(sc, &first)?;
            still.set(rem);
            return Ok((chg, msg));
        }
        let after = cur_sel()?;
        mutation_paths(sc, &names, mgr)?;
        let eq = |(a, b): (&Skill, &Skill)| a.0 == b.0 && a.4 == b.4;
        let same = after.len() == first.len() && after.iter().zip(&first).all(eq);
        ok_t(same, "cap_skills.err_readback_incomplete")?;
        let (after_md, cnt) = (md(&after)?, after.len().to_string());
        let msg = tf1("cap_skills.verified_count", "count", &cnt);
        Ok((after != first || after_md != before_md, msg))
    };
    let check = || {
        npx.as_ref().map_or(Ok(()), Npx::check)?;
        ok_t(cur_sel()? == first, "cap_skills.err_changed_after_preview")?;
        mutation_paths(sc, &names, mgr)
    };
    let res = op.exec(pv, check, read);
    Ok(res.map(|c| {
        if !pv && rm {
            super::pack_browse::finish_remove(sc, &names, all_ag, still.get(), c)
        } else {
            c
        }
    }))
}
