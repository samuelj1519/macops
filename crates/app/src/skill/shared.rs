//! Shared user and project skill discovery and Vercel write-set checks.
use super::vercel::{exact_pack_source, vercel_lock_at, vercel_name};
use super::{Context, GH, Res, Scope, Skill, VERCEL, gh_rows, launch, mutation_paths};
use crate::dispatch;
use crate::i18n::{t, tf1};
use crate::util::{self, jstr, need, ok_t};
use std::collections::BTreeSet;
use std::path::PathBuf;
type Opt<'a> = Option<&'a str>;
pub(super) fn project_context(ctx: Context<'_>) -> Res<(Scope, dispatch::ProjectContext)> {
    let home = dispatch::home()?;
    let proj = dispatch::project_context(ctx, &home);
    Ok((Scope::user(home), proj))
}
pub(super) fn resolve_scopes(val: Opt<'_>, ctx: Context<'_>) -> Res<(Vec<Scope>, Vec<String>)> {
    if let Some(v) = val {
        return Scope::resolve(v, ctx).map(|s| (vec![s], Vec::new()));
    }
    let (user, proj) = project_context(ctx)?;
    let mut out = vec![user];
    let mut notices = Vec::new();
    match proj {
        dispatch::ProjectContext::OutsideRepo => {}
        dispatch::ProjectContext::Verified(wt, start) => {
            out.push(Scope::from_worktree(*wt, start));
        }
        dispatch::ProjectContext::Unverified(e) => {
            if ctx.project.is_some() {
                return Err(e);
            }
            if ctx.caller.is_some_and(|c| c != "-") && dispatch::cwd(ctx).is_err() {
                return Err(e);
            }
            if ctx.caller != Some("-") {
                notices.push(e);
            }
        }
    }
    Ok((out, notices))
}
pub(super) fn check_mgr(val: Opt<'_>) -> Res<Option<&'static str>> {
    match val {
        None => Ok(None),
        Some(GH) => Ok(Some(GH)),
        Some(VERCEL) => Ok(Some(VERCEL)),
        _ => Err(t("cap_skills.err_invalid_manager").into()),
    }
}
pub(super) struct Records {
    pub(super) rows: Vec<Skill>,
    pub(super) notices: Vec<String>,
    pub(super) blocking: Vec<String>,
}
pub(super) fn records(scopes: &[Scope], value: Opt<'_>, member: Opt<'_>) -> Res<Records> {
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
                    let msg = format!("{bin} · {} · {e}", sc.skills.display());
                    if bin == VERCEL || mgr == Some(GH) || matches!(gh, Some(Ok(_))) {
                        blocking.push(msg.clone());
                    }
                    notices.push(msg);
                }
            }
        }
    }
    Ok(Records {
        rows,
        notices,
        blocking,
    })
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
        let path = sc.skills.join(&name);
        if super::skill_md_ok(&path)? {
            out.push(Skill::new(name, VERCEL, src, (path, sc.skills.clone())));
        }
    }
    Ok(out)
}
pub(super) fn vercel_lock_path(sc: &Scope) -> Res<(PathBuf, PathBuf)> {
    if sc.worktree.is_some() {
        return Ok((sc.cwd.path.clone(), sc.cwd.path.join("skills-lock.json")));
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
        sc.cwd.path.clone(),
        sc.cwd.path.join(".agents/.skill-lock.json"),
    ))
}
