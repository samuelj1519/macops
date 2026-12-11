use super::invocation::{self, SkillAgent};
use super::{Ctx, GH, Io, Res, Scope, Skill, VERCEL, disk, gh_inventory, install_gh, inventory};
use super::{launch, mutation_paths, open_skill, package, source_id, view_inventory};
use crate::cap::vercel_lock_at;
use crate::cap::{Npx, VERCEL_PACKAGE, ask_source, display_source, run_native, selector};
pub(crate) use crate::cap::{exact_pack_source, native_value, vercel_name};
use crate::cli::{self, CapPacks, CapSkills, ObjectArgs};
use crate::dispatch::{self, Operation};
use crate::terminal::{
    operation,
    picker::{self, ActionItem, Flow},
    presentation::{self, tty},
};
use crate::util::{self, disp, jstr, ok_or};
use crate::{app, help, i18n, object::ObjectKey};
use std::path::{Path, PathBuf};
use std::{collections::BTreeMap, process::ExitCode};

type Packs<'a> = BTreeMap<(String, &'a str, PathBuf), Vec<Skill>>;
type Opt<'a> = Option<&'a str>;
type Flags = (bool, bool, bool);
#[path = "hosted_pack.rs"]
pub(crate) mod hosted_pack;

fn res_scopes(val: Opt<'_>, ctx: Ctx<'_>) -> Res<Vec<Scope>> {
    if let Some(v) = val {
        return Scope::resolve(v, ctx).map(|s| vec![s]);
    }
    let mut out = vec![Scope::resolve("user", ctx)?];
    match Scope::resolve("project", ctx) {
        Ok(sc) => out.push(sc),
        Err(e) if ctx.1.is_some() => return Err(e),
        Err(_) => {}
    }
    Ok(out)
}
pub(crate) fn run_pack(cmd: Option<&CapPacks>, caller: Opt<'_>, proj: Opt<'_>) -> Io {
    let ctx = (caller, proj);
    match cmd {
        Some(CapPacks::Native { preview, command }) => {
            run_native(command, *preview, ctx).unwrap_or_else(|r| app::stop(&r))
        }
        Some(CapPacks::Catalog {
            source,
            manager,
            scope,
        }) => {
            let go = || {
                ok_or(source_id(source), i18n::t("cap_skills.err_need_source_id"))?;
                package(manager, source, &Scope::resolve(scope, ctx)?)
            };
            go().unwrap_or_else(|e| app::stop(&e))
        }
        Some(CapPacks::Skills(inner)) => run(Some(inner), true, caller, proj),
        None => run(None, true, caller, proj),
    }
}
pub(crate) fn run(c: Option<&CapSkills>, pack: bool, caller: Opt<'_>, proj: Opt<'_>) -> Io {
    let ctx = (caller, proj);
    let Some(inner) = c else {
        let opts = [
            vec![i18n::t("cap_skills.scope_shared").into()],
            vec![i18n::t("cap_skills.scope_host").into()],
        ];
        let hdr = [i18n::t("cap_skills.col_scope")];
        if pack
            && tty()
            && picker::choose_one(&hdr, &opts, i18n::t("cap_skills.title_packs"), 0)? == Some(1)
        {
            return hosted_pack::browse();
        }
        return match read(None, false, pack, ctx) {
            Ok(code) => code,
            Err(e) if !pack => {
                let msg = i18n::tf("cap_skills.source_unverified", &[("err", &e)]);
                dispatch::print(&msg).map(|()| ExitCode::SUCCESS)
            }
            Err(e) => app::stop(&e),
        };
    };
    let tgt = match inner {
        CapSkills::List(t) | CapSkills::Show(t) => t,
        CapSkills::Install { cap: w, .. }
        | CapSkills::Configure { cap: w, .. }
        | CapSkills::Upgrade(w)
        | CapSkills::Uninstall(w) => &w.target,
    };
    if tgt.host.is_some() || tgt.profile.is_some() {
        return if pack {
            hosted_pack::run(inner, tgt)
        } else {
            app::stop(i18n::t("cap_skills.err_use_cap_pack_for_host"))
        };
    }
    let sel = selector(tgt);
    let res = match inner {
        CapSkills::List(_) => read(Some(&sel), false, pack, ctx),
        CapSkills::Show(_) => read(Some(&sel), true, pack, ctx),
        CapSkills::Install {
            cap,
            source,
            member,
            all_members,
        } => install_cap(
            &sel,
            source.as_deref(),
            member,
            (*all_members, cap.preview, pack),
            ctx,
        ),
        CapSkills::Configure { agent, .. } => configure_cap(&sel, pack, *agent, ctx),
        CapSkills::Upgrade(w) => change(&sel, (pack, false, w.preview), ctx),
        CapSkills::Uninstall(w) => change(&sel, (pack, true, w.preview), ctx),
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
fn records(scopes: &[Scope], value: Opt<'_>) -> Res<(Vec<Skill>, Vec<String>)> {
    let (mgr, mut rows, mut notices) = (check_mgr(value)?, Vec::new(), Vec::new());
    for sc in scopes {
        for bin in [GH, VERCEL] {
            if mgr.is_some_and(|req| req != bin) {
                continue;
            }
            match observed(sc, bin) {
                Ok(v) => rows.extend(v),
                Err(e) => notices.push(format!("{bin} · {} · {e}", sc.1.display())),
            }
        }
    }
    Ok((rows, notices))
}
fn pack_groups(scopes: &[Scope], mgr: Opt<'_>, id: Opt<'_>) -> Res<(Packs<'static>, Vec<String>)> {
    let (items, notices) = records(scopes, mgr)?;
    let mut groups: Packs<'static> = BTreeMap::new();
    for r in items {
        if id.is_none_or(|s| exact_pack_source(&r.2, s)) {
            let key = (display_source(&r.2), r.1, r.5.clone());
            groups.entry(key).or_default().push(r);
        }
    }
    Ok((groups, notices))
}
pub(super) fn read(target: Option<&ObjectArgs>, show: bool, pack: bool, ctx: Ctx<'_>) -> Res<Io> {
    let empty = ObjectArgs::default();
    let tgt = target.unwrap_or(&empty);
    let sc = tgt.scope.as_deref();
    if !pack {
        let bad = tgt
            .id
            .as_deref()
            .is_some_and(|n| n.is_empty() || n.contains('/'));
        ok_or(!bad, i18n::t("cap_skills.err_find_by_skill_name"))?;
        let abs = sc.is_some_and(|s| Path::new(s).is_absolute());
        if let Some(s) = sc.filter(|_| !abs && show) {
            Scope::resolve(s, ctx)?;
        }
        let mut scopes = res_scopes(if abs || show { None } else { sc }, ctx)?;
        if let Some(p) = sc.filter(|_| abs && !show) {
            scopes.retain(|x| x.1 == Path::new(p));
        }
        return Ok(view_inventory(
            tgt,
            &scopes,
            &dispatch::home()?.path,
            show,
            ctx,
        ));
    }
    let ok = (!show || tgt.id.is_some()) && tgt.id.as_deref().is_none_or(source_id);
    ok_or(ok, i18n::t("cap_skills.err_pack_source_format"))?;
    let scopes = res_scopes(sc, ctx)?;
    if !show && tty() {
        return Ok(browse_packs(tgt, &scopes, ctx));
    }
    let (groups, notices) = pack_groups(&scopes, tgt.manager.as_deref(), tgt.id.as_deref())?;
    Ok((|| {
        if !show && !tty() {
            let one = |((s, m, d), v): (&(String, &str, PathBuf), &Vec<Skill>)| {
                vec![s.clone(), (*m).into(), disp(d), v.len().to_string()]
            };
            let tbl: Vec<_> = groups.iter().map(one).collect();
            let hdr = [
                i18n::t("cap_skills.col_source"),
                i18n::t("cap_skills.col_manager"),
                i18n::t("cap_skills.col_scope"),
                i18n::t("cap_skills.col_skill_count"),
            ];
            if cli::output_format().emit(&hdr, &tbl)? {
                return Ok(ExitCode::SUCCESS);
            }
        }
        if groups.is_empty() {
            notices.iter().try_for_each(|n| dispatch::print(n))?;
            dispatch::print(i18n::t("cap_skills.empty_packs"))?;
            return Ok(ExitCode::from(u8::from(show)));
        }
        for ((s, m, d), ms) in &groups {
            let line = i18n::tf(
                "cap_skills.pack_summary_line",
                &[
                    ("source", s),
                    ("manager", m),
                    ("dir", &d.display().to_string()),
                    ("count", &ms.len().to_string()),
                ],
            );
            dispatch::print(&line)?;
            if show {
                ms.iter().try_for_each(|r| dispatch::print(&r.line()))?;
            }
        }
        Ok(ExitCode::SUCCESS)
    })())
}
fn browse_packs(tgt: &ObjectArgs, scopes: &[Scope], ctx: Ctx<'_>) -> Io {
    let home = match dispatch::home() {
        Ok(h) => h.path,
        Err(r) => return app::stop(&r),
    };
    let load = || {
        let gs = pack_groups(scopes, tgt.manager.as_deref(), tgt.id.as_deref());
        Ok(gs.map_or_else(|_| Vec::new(), |(g, _)| g.into_iter().collect()))
    };
    let cell = |((s, m, d), v): &((String, &str, PathBuf), Vec<Skill>)| {
        vec![s.clone(), (*m).into(), disp(d), v.len().to_string()]
    };
    let open = |((src, mgr, dir), ms): &((String, &str, PathBuf), Vec<Skill>)| {
        let pairs: Vec<_> = ms
            .iter()
            .map(|r| {
                (
                    r.0.clone(),
                    if r.3 == "—" {
                        String::new()
                    } else {
                        r.3.clone()
                    },
                )
            })
            .collect();
        let (meta, w) = (
            i18n::tf(
                "cap_skills.pack_meta",
                &[("manager", mgr), ("count", &ms.len().to_string())],
            ),
            presentation::table_width(),
        );
        let notes = presentation::aligned_members(&disp(dir), &meta, &pairs, w);
        let acts = [
            ActionItem::new(i18n::t("cap_skills.act_upgrade_pack")).key('u'),
            ActionItem::new(i18n::t("cap_skills.act_uninstall_pack"))
                .key('d')
                .danger(),
            ActionItem::new(i18n::t("cap_skills.act_agent_matrix")).key('i'),
            ActionItem::new(i18n::t("cap_skills.act_view_members")).key('m'),
            ActionItem::new(i18n::t("cap_skills.act_back")),
        ];
        while let Some(i) = picker::dock(&notes, &acts, src)? {
            match i {
                0 | 1 => {
                    let s = ObjectArgs::of(mgr, src, &disp(dir));
                    let c =
                        change(&s, (true, i == 1, false), ctx).unwrap_or_else(|e| app::stop(&e))?;
                    operation::return_if_needed(c == ExitCode::SUCCESS)?;
                    return Ok(Flow::Reload);
                }
                2 => {
                    let rs: Vec<_> = ms.iter().collect();
                    picker::message(
                        i18n::t("cap_skills.title_agent_matrix"),
                        &invocation::matrix(&rs, &home, w),
                    )?;
                }
                3 => {
                    let rs: Vec<_> = ms.iter().map(|r| vec![r.0.clone(), r.3.clone()]).collect();
                    let mhdr = [
                        i18n::t("cap_skills.col_skill"),
                        i18n::t("cap_skills.col_version"),
                    ];
                    if let Some(j) = picker::choose_one(&mhdr, &rs, src, 0)?
                        && open_skill(&ms[j], &home, ctx)? == Flow::Reload
                    {
                        return Ok(Flow::Reload);
                    }
                }
                _ => break,
            }
        }
        Ok(Flow::Stay)
    };
    let hdr = [
        i18n::t("cap_skills.col_source"),
        i18n::t("cap_skills.col_manager"),
        i18n::t("cap_skills.col_scope"),
        i18n::t("cap_skills.col_skill_count"),
    ];
    picker::browse_table(
        i18n::t("cap_skills.title_packs"),
        &hdr,
        false,
        load,
        cell,
        open,
    )?;
    Ok(ExitCode::SUCCESS)
}
fn configure_cap(target: &ObjectArgs, pack: bool, agent: SkillAgent, ctx: Ctx<'_>) -> Res<Io> {
    let home = dispatch::home()?;
    let id = target
        .id
        .as_deref()
        .ok_or_else(|| i18n::t("cap_skills.err_need_target"))?;
    let cdir = invocation::codex_skills_dir(&home.path);
    let ccan = cdir.canonicalize().ok();
    let is_cx = |s: &str| {
        let d = Path::new(s);
        d == cdir
            || d == home.path.join(".codex/skills")
            || (ccan.is_some() && d.canonicalize().ok() == ccan)
    };
    let scopes = if !pack && target.scope.as_deref().is_some_and(is_cx) {
        Vec::new()
    } else {
        res_scopes(target.scope.as_deref(), ctx)?
    };
    let owned = if pack {
        ok_or(source_id(id), i18n::t("cap_skills.err_pack_source_format"))?;
        let (groups, _) = pack_groups(&scopes, target.manager.as_deref(), Some(id))?;
        ok_or(
            groups.len() == 1,
            i18n::t("cap_skills.err_pack_missing_or_ambiguous"),
        )?;
        groups.into_values().next().unwrap_or_default()
    } else {
        ok_or(
            !id.is_empty() && !id.contains('/'),
            i18n::t("cap_skills.err_need_skill_name"),
        )?;
        let all = inventory(&scopes, &home.path, target.manager.as_deref()).0;
        let hits: Vec<_> = all
            .into_iter()
            .filter(|r| r.matches(target, &scopes))
            .collect();
        ok_or(
            hits.len() == 1,
            i18n::t("cap_skills.err_skill_missing_or_ambiguous"),
        )?;
        hits
    };
    let refs: Vec<_> = owned.iter().collect();
    let lines = invocation::guidance(Some(agent), &refs, &home.path)?;
    let pr = lines.iter().try_for_each(|l| dispatch::print(l));
    Ok(pr.map(|()| ExitCode::SUCCESS))
}
pub(super) fn observed(sc: &Scope, mgr: &'static str) -> Res<Vec<Skill>> {
    if mgr == GH {
        return gh_inventory(&launch(GH, sc, None)?, sc);
    }
    let (base, lock) = vercel_lock_path(sc)?;
    let out = vercel_lock_at(&base, &lock)?
        .into_iter()
        .filter_map(|(k, v)| {
            let (src, name) = (jstr(&v, "source")?.to_owned(), vercel_name(&k));
            let path = sc.1.join(&name);
            path.join("SKILL.md")
                .is_file()
                .then(|| Skill::new(name, VERCEL, src, (path, sc.1.clone())))
        })
        .collect();
    Ok(out)
}
pub(super) fn vercel_lock_path(sc: &Scope) -> Res<(PathBuf, PathBuf)> {
    if sc.3.is_some() {
        return Ok((sc.0.path.clone(), sc.0.path.join("skills-lock.json")));
    }
    if let Some(dir) = util::env_path("XDG_STATE_HOME") {
        ok_or(dir.is_absolute(), i18n::t("cap_skills.err_xdg_state_abs"))?;
        let base = dir.ancestors().find(|p| p.is_dir());
        let base = base.ok_or_else(|| i18n::t("cap_skills.err_lock_parent"))?;
        return Ok((base.into(), dir.join("skills/.skill-lock.json")));
    }
    let lock = sc.0.path.join(".agents/.skill-lock.json");
    Ok((sc.0.path.clone(), lock))
}
fn install_cap(tgt: &ObjectArgs, s: Opt<'_>, ms: &[String], fl: Flags, ctx: Ctx<'_>) -> Res<Io> {
    let (all, pv, pack) = fl;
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
        ok_or(s.is_none(), i18n::t("cap_skills.err_pack_pos_has_source"))?;
        (id, ms.to_vec())
    } else {
        let ok = dispatch::scalar(id) && !all && ms.is_empty();
        ok_or(ok, i18n::t("cap_skills.err_single_skill_args"))?;
        (
            s.ok_or_else(|| i18n::t("cap_skills.err_single_skill_source"))?,
            vec![id.into()],
        )
    };
    ok_or(source_id(src), i18n::t("cap_skills.err_source_format"))?;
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
    ok_or(!is_proj, i18n::t("cap_skills.err_vercel_add_user_only"))?;
    let ok_m = mems.iter().all(|n| dispatch::scalar(n));
    ok_or(ok_m, i18n::t("cap_skills.err_member_needs_name"))?;
    let ready = pv || tty() || ((!mems.is_empty() || all) && chosen.is_some());
    ok_or(ready, i18n::t("cap_skills.err_non_tty_install"))?;
    let scopes = chosen.map_or_else(|| res_scopes(None, ctx), |v| Ok(vec![v]))?;
    install_vercel(&scopes, src, &mems, (all, pv))
}
fn install_vercel(scopes: &[Scope], src: &str, mems: &[String], fl: (bool, bool)) -> Res<Io> {
    let (all, pv) = fl;
    let primary = scopes
        .last()
        .ok_or_else(|| i18n::t("cap_skills.err_no_shared_scope"))?;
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
pub(super) fn change(target: &ObjectArgs, (pack, rm, pv): Flags, ctx: Ctx<'_>) -> Res<Io> {
    let id = target
        .id
        .as_deref()
        .ok_or_else(|| i18n::t("cap_skills.err_need_target"))?;
    let valid = [dispatch::scalar(id), source_id(id)][usize::from(pack)];
    ok_or(valid, i18n::t("cap_skills.err_invalid_target"))?;
    let scopes = res_scopes(target.scope.as_deref(), ctx)?;
    let (rows, notices) = records(&scopes, target.manager.as_deref())?;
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
    let fmt = |(s, m, r): &(Scope, &str, Vec<Skill>)| {
        i18n::tf(
            "cap_skills.scope_choice_label",
            &[
                ("manager", m),
                ("dir", &s.1.display().to_string()),
                ("count", &r.len().to_string()),
            ],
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
        return Err(i18n::tf(
            "cap_skills.err_multiple_scopes",
            &[("choices", &joined)],
        ));
    };
    match (*mgr, rm) {
        (VERCEL, false) => vercel_update(sc, first, id, (pack, pv)),
        (GH, true) => Err(i18n::t("cap_skills.err_gh_no_uninstall").into()),
        _ => edit_group(sc, mgr, first, id, (pack, rm, pv)),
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
        ok_or(
            native_value(&row.0),
            i18n::t("cap_skills.err_invalid_skill_name"),
        )?;
        args.push(row.0.clone());
    }
    ok_or(native_value(src), i18n::t("cap_skills.err_invalid_source"))?;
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
        ok_or(
            rows.iter().all(|r| cur.contains(r)),
            i18n::t("cap_skills.err_install_record_changed"),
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
        ok_or(
            !sel.iter().any(clash),
            i18n::t("cap_skills.err_shared_name_clash"),
        )?;
    }
    let dup = |r: &Skill| {
        let eq = |c: &&Skill| c.0.eq_ignore_ascii_case(&r.0);
        !dispatch::scalar(&r.0) || rows.iter().filter(eq).count() != 1
    };
    ok_or(
        !sel.iter().any(dup),
        i18n::t("cap_skills.err_skill_ambiguous_or_unsafe"),
    )?;
    Ok(sel)
}
fn edit_group(sc: &Scope, mgr: &'static str, exp: &[Skill], id: &str, fl: Flags) -> Res<Io> {
    let (pack, rm, pv) = fl;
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
        args.extend(["--agent".into(), "codex".into()]);
        args.extend(sc.3.is_none().then(|| "--global".into()));
    } else {
        args.extend(["--dir".into(), disp(&sc.1)]);
    }
    let key = ObjectKey::new(mgr, id, &sc.1.to_string_lossy());
    let joined_names = names.join(i18n::t("cap_skills.list_sep"));
    let (imp, proj) = (
        i18n::tf(
            "cap_skills.impact_selected_skills",
            &[("names", &joined_names)],
        ),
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
    let read = || {
        if rm {
            let (base, lock) = vercel_lock_path(sc)?;
            let (tr, mut rem) = (vercel_lock_at(&base, &lock)?, Vec::new());
            for r in &first {
                if r.4.symlink_metadata().is_ok() {
                    rem.push(r.0.as_str());
                } else {
                    let gone = !tr.keys().any(|n| vercel_name(n) == r.0);
                    ok_or(gone, i18n::t("cap_skills.err_native_record_remains"))?;
                }
            }
            let msg = if rem.is_empty() {
                i18n::t("cap_skills.all_removed").into()
            } else {
                let left = rem.join(i18n::t("cap_skills.list_sep"));
                i18n::tf("cap_skills.still_present", &[("names", &left)])
            };
            return Ok((rem.len() != first.len(), msg));
        }
        let after = cur_sel()?;
        ok_or(
            after.len() == first.len(),
            i18n::t("cap_skills.err_readback_incomplete"),
        )?;
        let msg = i18n::tf(
            "cap_skills.verified_count",
            &[("count", &after.len().to_string())],
        );
        Ok((true, msg))
    };
    let check = || {
        npx.as_ref().map_or(Ok(()), Npx::check)?;
        mutation_paths(sc, &names, mgr)?;
        ok_or(
            cur_sel()? == first,
            i18n::t("cap_skills.err_changed_after_preview"),
        )
    };
    Ok(op.exec(pv, check, read))
}
