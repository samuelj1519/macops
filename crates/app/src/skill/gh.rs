//! GitHub CLI (`gh skill`) single-member and pack installation.
use super::vercel::{read_head, same_source, skill_name};
use super::{
    GH, Io, Member, Res, Scope, Skill, catalog, dest, gh_rows, launch, mutation_paths, query,
};
use crate::dispatch::{self, Identity, Operation, ReadbackOutcome};
use crate::i18n::{self, t, tf1, tf2};
use crate::native_app::execution::Launch;
use crate::object::ObjectKey;
use crate::plugin::codex as codex_plugin;
use crate::util::{disp, need, ok_t};
use std::collections::BTreeSet;
use std::path::Path;
fn resolve_gh(
    ln: &Launch,
    sc: &Scope,
    s: (&str, Option<&Path>),
    reqs: &[String],
    all: bool,
) -> Res<Vec<Member>> {
    let ((src, loc), mut cat) = (s, catalog(ln, sc, GH, s.0)?);
    let mut sel = if all {
        std::mem::take(&mut cat)
    } else {
        Vec::new()
    };
    for req in reqs.iter().filter(|_| !all) {
        let name = if is_path(req) {
            ok_t(
                req.split('/').all(dispatch::scalar),
                "skill.err_member_exact",
            )?;
            if let Some(d) = loc {
                local_member(d, &d.join(req.trim_end_matches("/SKILL.md")))?
            } else {
                let args = ["skill", "preview", src, req].map(str::to_owned);
                let pv = query(ln, sc, &args, true)?;
                let ok = pv.contains("── SKILL.md ──");
                ok_t(ok, "skill.err_native_preview_incomplete")?;
                let first = pv.lines().find(|x| !x.trim().is_empty());
                let leaf = first.and_then(|x| x.strip_suffix('/')?.rsplit('/').next());
                need(
                    leaf.filter(|n| dispatch::scalar(n)),
                    "skill.err_preview_missing_dest",
                )?
                .into()
            }
        } else {
            let hits: Vec<_> = cat.iter().filter(|(s, n)| s == req || n == req).collect();
            let [(_, nm)] = hits.as_slice() else {
                return Err(tf1("skill.err_member_missing_or_ambiguous", "member", req));
            };
            nm.clone()
        };
        sel.push((req.clone(), name));
    }
    let mut ds = BTreeSet::new();
    let ok_s = |(_, n): &Member| dispatch::scalar(n) && ds.insert(dest(n, GH));
    let ok = !sel.is_empty() && sel.iter().all(ok_s);
    ok_t(ok, "skill.err_select_members_or_all")?;
    ok_t(all || sel.len() == 1, "skill.err_gh_single_or_all")?;
    let loc_ok = loc.is_none() || all || cat.iter().filter(|(_, n)| *n == sel[0].1).count() == 1;
    ok_t(loc_ok, "skill.err_local_source_ambiguous")?;
    mutation_paths(sc, sel.iter().map(|(_, n)| n), GH)?;
    Ok(sel)
}
fn is_path(req: &str) -> bool {
    req.matches('/').count() >= 2
        || req.split('/').any(|p| p == "skills")
        || req.ends_with("/SKILL.md")
}
fn local_member(root: &Path, dir: &Path) -> Res<String> {
    let file = dir.join("SKILL.md");
    dispatch::path_chain(root, &file)?;
    need(
        skill_name(&read_head(&file)?),
        "skill.err_member_file_unverified",
    )
}
fn member_origin(src: &str, actual: &str, (sel, name): &Member) -> bool {
    if !same_source(actual, src) {
        return false;
    }
    let id = sel.trim_end_matches("/SKILL.md");
    if !Path::new(src).is_absolute() {
        let target = actual.split_once("/tree/").map(|(_, path)| Path::new(path));
        return target.map_or(!is_path(sel), |p| p.ends_with(id));
    }
    let dir = Path::new(actual.strip_prefix("file://").unwrap_or(actual));
    (!is_path(sel) || Path::new(src).join(id) == dir)
        && local_member(Path::new(src), dir).as_ref() == Ok(name)
}
#[derive(Clone, Debug, PartialEq, Eq)]
enum GhObserved {
    Verified(Skill),
    Missing(String),
    Conflict(String),
}
fn observed_gh(ln: &Launch, sc: &Scope, src: &str, ms: &[Member]) -> Res<Vec<GhObserved>> {
    let rows = gh_rows(ln, sc, true)?;
    let by_name = super::unique_by(&rows, |r| &r.name);
    let by_path = super::unique_by(&rows, |r| &r.path);
    let read = |member: &Member| {
        let n = &member.1;
        let path = sc.skills.join(n);
        dispatch::path_chain(&sc.cwd.path, &path.join("SKILL.md"))?;
        let conflict =
            || GhObserved::Conflict(tf1("skill.err_source_readback_ambiguous", "name", n));
        Ok(match (by_name.get(n), by_path.get(&path)) {
            (Some(Some(a)), Some(Some(b))) if a == b => {
                if member_origin(src, &a.source, member) {
                    GhObserved::Verified((*a).clone())
                } else {
                    conflict()
                }
            }
            (None, None) => GhObserved::Missing(n.clone()),
            _ => conflict(),
        })
    };
    ms.iter().map(read).collect()
}
pub(super) fn install_gh(src: &str, sc: &Scope, reqs: &[String], all: bool, pv: bool) -> Res<Io> {
    let sp = Path::new(src);
    let local = sp
        .is_absolute()
        .then(|| Identity::directory(sp))
        .transpose()?;
    let ln = launch(GH, sc, None)?;
    let lp = local.as_ref().map(|d| d.path.as_path());
    let ms = resolve_gh(&ln, sc, (src, lp), reqs, all)?;
    let one = [&ms[0].0, &ms[0].1][usize::from(local.is_some())];
    let pick = [one.as_str(), "--all"][usize::from(all)];
    let mut args = ["skill", "install", src, pick].map(str::to_owned).to_vec();
    args.extend(local.is_some().then(|| "--from-local".into()));
    args.extend(["--dir".into(), disp(&sc.skills)]);
    let before = if crate::cli::preview_only(pv) {
        None
    } else {
        observed_gh(&ln, sc, src, &ms).ok()
    };
    let key = ObjectKey::new(GH, src, &sc.skills.to_string_lossy());
    let sels: Vec<_> = ms.iter().map(|(s, _)| s.as_str()).collect();
    let tag = crate::i18n::pick(all, "skill.tag_member", "skill.tag_pack");
    let imp = format!("{tag} · {}", sels.join(", "));
    let hd = (t("skill.op_install_skill"), &key, imp.as_str());
    let op = Operation::new(hd, (&ln, &sc.cwd.path, &args), (sc.worktree.is_some(), &[]))
        .with_action_id(i18n::t_en("skill.op_install_skill"));
    let verify = || {
        let same = resolve_gh(&ln, sc, (src, lp), reqs, all)? == ms;
        ok_t(same, "skill.err_preview_changed")
    };
    let read = || {
        let cur = match observed_gh(&ln, sc, src, &ms) {
            Ok(v) => v,
            Err(e) => return ReadbackOutcome::Unverified(e),
        };
        let chg = before.as_ref().is_some_and(|p| *p != cur);
        let missing: Vec<_> = cur
            .iter()
            .filter_map(|o| match o {
                GhObserved::Missing(n) => Some(n.as_str()),
                _ => None,
            })
            .collect();
        if !missing.is_empty() {
            let names = missing.join(t("cap_skills.list_sep"));
            return ReadbackOutcome::ConfirmedFailure {
                exit_code: 5,
                changed: chg,
                facts: tf1("cap_skills.err_missing_members", "names", &names),
            };
        }
        let conflicts: Vec<_> = cur
            .iter()
            .filter_map(|o| match o {
                GhObserved::Conflict(err) => Some(err.as_str()),
                _ => None,
            })
            .collect();
        if !conflicts.is_empty() {
            return ReadbackOutcome::Unverified(conflicts.join(" / "));
        }
        let tot = ms.len().to_string();
        let msg = tf2("skill.confirmed_ratio", "done", &tot, "total", &tot);
        ReadbackOutcome::Verified {
            changed: chg,
            facts: msg,
        }
    };
    Ok(op.run_outcome(pv, verify, read, |ok| match (ok, &local) {
        (true, Some(s)) => codex_plugin::hint(&s.path, &sels),
        _ => Ok(()),
    }))
}
