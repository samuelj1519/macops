//! GitHub CLI (`gh skill`) single-member and pack installation.

use super::vercel::{read_head, same_source, skill_name};
use super::{
    GH, Io, Member, Res, Scope, Skill, catalog, dest, gh_inventory, launch, mutation_paths, query,
};
use crate::dispatch::{self, Identity, Operation};
use crate::native_app::execution::Launch;
use crate::plugin::codex as codex_plugin;
use crate::util::{disp, ok_or};
use crate::{i18n, object::ObjectKey};
use std::collections::BTreeSet;
use std::path::Path;

fn resolve_gh(
    ln: &Launch,
    sc: &Scope,
    s: (&str, Option<&Path>),
    reqs: &[String],
    all: bool,
) -> Res<Vec<Member>> {
    let ((src, loc), cat) = (s, catalog(ln, sc, GH, s.0)?);
    let mut sel = if all { cat.clone() } else { Vec::new() };
    for req in reqs.iter().filter(|_| !all) {
        let ex = req.matches('/').count() >= 2
            || req.split('/').any(|p| p == "skills")
            || req.ends_with("/SKILL.md");
        let name = if ex {
            let ok = req.split('/').all(dispatch::scalar);
            ok_or(ok, i18n::t("skill.err_member_exact"))?;
            if let Some(d) = loc {
                let p = if req.ends_with("/SKILL.md") {
                    d.join(req)
                } else {
                    d.join(req).join("SKILL.md")
                };
                dispatch::path_chain(d, &p)?;
                let hd = read_head(&p).ok().and_then(|t| skill_name(&t));
                hd.ok_or_else(|| i18n::t("skill.err_member_file_unverified"))?
            } else {
                let args = ["skill", "preview", src, req].map(str::to_owned);
                let pv = query(ln, sc, &args, true)?;
                ok_or(
                    pv.contains("── SKILL.md ──"),
                    i18n::t("skill.err_native_preview_incomplete"),
                )?;
                let first = pv.lines().find(|x| !x.trim().is_empty());
                let hd = first.and_then(|x| x.strip_suffix('/'));
                let leaf = hd.and_then(|s| s.rsplit('/').next());
                leaf.filter(|n| dispatch::scalar(n))
                    .ok_or_else(|| i18n::t("skill.err_preview_missing_dest"))?
                    .into()
            }
        } else {
            let hits: Vec<_> = cat.iter().filter(|(s, n)| s == req || n == req).collect();
            let [(_, nm)] = hits.as_slice() else {
                return Err(i18n::tf(
                    "skill.err_member_missing_or_ambiguous",
                    &[("member", req)],
                ));
            };
            nm.clone()
        };
        sel.push((req.clone(), name));
    }
    let mut ds = BTreeSet::new();
    let ok_s = |(_, n): &Member| dispatch::scalar(n) && ds.insert(dest(n, GH));
    ok_or(
        !sel.is_empty() && sel.iter().all(ok_s),
        i18n::t("skill.err_select_members_or_all"),
    )?;
    let single = all || sel.len() == 1;
    ok_or(single, i18n::t("skill.err_gh_single_or_all"))?;
    let loc_ok = loc.is_none() || all || cat.iter().filter(|(_, n)| *n == sel[0].1).count() == 1;
    ok_or(loc_ok, i18n::t("skill.err_local_source_ambiguous"))?;
    let ns: Vec<_> = sel.iter().map(|(_, n)| n.clone()).collect();
    mutation_paths(sc, &ns, GH)?;
    Ok(sel)
}
fn observed_gh(ln: &Launch, sc: &Scope, src: &str, ms: &[Member]) -> Res<Vec<Option<Skill>>> {
    let (rows, mut out) = (gh_inventory(ln, sc)?, Vec::with_capacity(ms.len()));
    for (_, mn) in ms {
        let d = dest(mn, GH);
        let mut it = rows.iter().filter(|r| {
            let same = r.0 == *mn || r.4.file_name().is_some_and(|n| n == d.as_str());
            same && same_source(&r.2, src)
        });
        let found = it.next().cloned();
        ok_or(
            it.next().is_none(),
            &i18n::tf("skill.err_source_readback_ambiguous", &[("name", mn)]),
        )?;
        out.push(found);
    }
    Ok(out)
}
pub(super) fn install_gh(
    src: &str,
    sc: &Scope,
    reqs: &[String],
    (all, pv): (bool, bool),
) -> Res<Io> {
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
    args.extend(["--dir".into(), disp(&sc.1)]);
    let before = if sc.1.exists() {
        observed_gh(&ln, sc, src, &ms).ok()
    } else {
        Some(vec![None; ms.len()])
    };
    let key = ObjectKey::new(GH, src, &sc.1.to_string_lossy());
    let sels: Vec<_> = ms.iter().map(|(s, _)| s.as_str()).collect();
    let tag = [i18n::t("skill.tag_member"), i18n::t("skill.tag_pack")][usize::from(all)];
    let imp = format!("{tag} · {}", sels.join(", "));
    let hd = (i18n::t("skill.op_install_skill"), &key, imp.as_str());
    let op = Operation::new(hd, (&ln, &sc.2.path, &args), (sc.3.is_some(), &[]));
    let verify = || {
        let same = resolve_gh(&ln, sc, (src, lp), reqs, all)? == ms;
        ok_or(same, i18n::t("skill.err_preview_changed"))
    };
    let read = || {
        let cur = observed_gh(&ln, sc, src, &ms)?;
        let n = cur.iter().filter(|s| s.is_some()).count();
        let chg = before.as_ref().is_some_and(|p| *p != cur);
        let msg = i18n::tf(
            "skill.confirmed_ratio",
            &[("done", &n.to_string()), ("total", &ms.len().to_string())],
        );
        Ok((chg, msg))
    };
    Ok(op.run(pv, verify, read, |ok| {
        if ok && let Some(s) = &local {
            codex_plugin::hint(&s.path, &sels)
        } else {
            Ok(())
        }
    }))
}
