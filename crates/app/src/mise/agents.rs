//! mise installation inventory and upgrade/uninstall execution for terminal agents.
use super::{Res, Session, claude, err, find_mise, unverified, valid_version, verified};
use crate::catalog::{self, BuiltinAgent, UserAgent};
use crate::i18n::{t, tf1};
use crate::native_app::execution::Launch;
use crate::{app, cli::ObjectArgs, dispatch::Operation, object::ObjectKey};
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::{env, fs, io, process::ExitCode};
pub(crate) type Installed = (String, claude::Program);
pub(crate) type Inventory = BTreeMap<String, Vec<Installed>>;
pub(crate) fn managed(id: &str) -> Option<&'static BuiltinAgent> {
    catalog::builtin()
        .ok()?
        .agents
        .iter()
        .find(|s| s.id == id && s.mise_directory.is_some())
}
fn strip_ver(tok: &str, ver: bool) -> &str {
    ver.then(|| tok.rsplit_once('@').map(|(b, _)| b))
        .flatten()
        .unwrap_or(tok)
}
pub(crate) fn hit_builtin(s: &BuiltinAgent, t: &str) -> bool {
    s.id == t || s.executable.eq_ignore_ascii_case(t) || s.name.eq_ignore_ascii_case(t)
}
fn hit_user_id(u: &UserAgent, tok: &str, base: &str) -> bool {
    u.mise_id.as_deref().is_some_and(|m| m == tok || m == base)
}
fn find_builtin_rec(
    agents: &[BuiltinAgent],
    sel: &ObjectArgs,
    tok: &str,
    ver_ok: bool,
) -> Result<Option<ObjectArgs>, String> {
    let split = || {
        tok.rsplit_once('@')
            .filter(|(n, v)| ver_ok && !v.is_empty() && agents.iter().any(|s| hit_builtin(s, n)))
    };
    let (name, ver) = if agents.iter().any(|s| hit_builtin(s, tok)) {
        (tok, None)
    } else if let Some((n, v)) = split() {
        (n, Some(v))
    } else {
        (tok, None)
    };
    let hits: Vec<_> = agents.iter().filter(|s| hit_builtin(s, name)).collect();
    let [spec] = hits.as_slice() else {
        if hits.is_empty() {
            return Ok(None);
        }
        let xs: Vec<_> = hits
            .iter()
            .map(|s| format!("{} · {}", s.name, s.id))
            .collect();
        let ms = xs.join("\n");
        return Err(tf1("mise_agents.err.ambiguous_target", "matches", &ms));
    };
    let mut out = sel.clone();
    out.id = Some(ver.map_or_else(|| spec.id.clone(), |v| format!("{}@{v}", spec.id)));
    if spec.mise_directory.is_some() {
        out.manager.get_or_insert_with(|| "mise".into());
        out.scope.get_or_insert_with(|| "global".into());
    }
    Ok(Some(out))
}
pub(crate) fn recognize(sel: &ObjectArgs, versioned: bool) -> Result<ObjectArgs, String> {
    let ok_m = sel.manager.as_deref().is_none_or(|m| m == "mise");
    let Some(tok) = sel.id.as_deref().filter(|_| ok_m) else {
        return Ok(sel.clone());
    };
    let builtin = catalog::builtin().map_err(str::to_owned)?;
    let (users, base) = (catalog::user(builtin).0, strip_ver(tok, versioned));
    if users.iter().any(|u| hit_user_id(u, tok, base)) {
        return Ok(sel.clone());
    }
    Ok(find_builtin_rec(&builtin.agents, sel, tok, versioned)?.unwrap_or_else(|| sel.clone()))
}
fn base_id(rid: &str) -> &str {
    managed(rid).map_or_else(|| rid.rsplit_once('@').map_or(rid, |(b, _)| b), |_| rid)
}
fn collect_mise_keys(
    users: &[UserAgent],
    u_hits: &[&UserAgent],
    rec: Option<&ObjectArgs>,
    (ver, wr): (bool, bool),
) -> Result<(Vec<ObjectKey>, bool, bool), (u8, String)> {
    let (mut keys, mut has_u, mut has_b) = (Vec::new(), false, false);
    let mut add_u = |u: &UserAgent| {
        has_u = true;
        keys.push(ObjectKey::new(
            "mise",
            u.mise_id.as_deref().unwrap_or(&u.executable),
            "global",
        ));
    };
    let s = match super::open(None) {
        Ok(s) => s,
        Err(e) if wr && !matches!(e, super::MiseError::NotFound) => {
            return Err((4, claude::reason(&e)));
        }
        Err(_) => {
            u_hits
                .iter()
                .filter(|u| launcher(&u.executable).is_some())
                .for_each(|u| add_u(u));
            return Ok((keys, has_u, has_b));
        }
    };
    if !u_hits.is_empty() {
        let (uinv, uerrs) = s.agent_inventory(users);
        if wr && !uerrs.is_empty() {
            return Err((4, uerrs.join(" / ")));
        }
        let seen = |u: &UserAgent| {
            u.mise_id
                .as_deref()
                .and_then(|k| uinv.get(k))
                .is_some_and(|v| !v.is_empty())
                || launcher(&u.executable).is_some()
        };
        u_hits.iter().filter(|u| seen(u)).for_each(|u| add_u(u));
    }
    if let Some(rid) = rec.and_then(|r| r.id.as_deref())
        && let base = base_id(rid)
        && let Some(spec) = managed(base)
    {
        let inst = s.agent_checked(spec).map_err(|e| (4, claude::reason(&e)))?;
        let cl = base == claude::ID && s.claude().map_err(|e| (4, claude::reason(&e)))?.is_some();
        if !inst.is_empty() || cl {
            has_b = true;
            if ver && !inst.is_empty() {
                keys.extend(
                    inst.iter()
                        .map(|r| ObjectKey::new("mise", &format!("{base}@{}", r.0), "global")),
                );
            } else {
                keys.push(ObjectKey::new("mise", rid, "global"));
            }
        }
    }
    Ok((keys, has_u, has_b))
}
pub(crate) fn resolve_app_target(
    raw: &ObjectArgs,
    ver: bool,
    force_mise: bool,
    wr: bool,
) -> Result<ObjectArgs, (u8, String)> {
    if force_mise || raw.manager.as_deref() == Some("mise") {
        return recognize(raw, ver).map_err(|e| (3, e));
    }
    let Some(tok) = raw.id.as_deref().filter(|_| raw.manager.is_none()) else {
        return Ok(raw.clone());
    };
    let builtin = catalog::builtin().map_err(|e| (4, e.to_owned()))?;
    let (users, base) = (catalog::user(builtin).0, strip_ver(tok, ver));
    let u_match = |u: &&UserAgent| {
        hit_user_id(u, tok, base)
            || u.executable.eq_ignore_ascii_case(tok)
            || u.name.eq_ignore_ascii_case(tok)
    };
    let u_hits: Vec<_> = users.iter().filter(u_match).collect();
    let rec = find_builtin_rec(&builtin.agents, raw, tok, ver).map_err(|e| (3, e))?;
    if u_hits.is_empty() && rec.is_none() {
        return Ok(raw.clone());
    }
    if u_hits.is_empty()
        && let Some(r) = &rec
        && r.id
            .as_deref()
            .is_some_and(|rid| tok == base_id(rid) || tok == rid)
    {
        return Ok(r.clone());
    }
    let inv = crate::native_app::Inventory::scan(None);
    let nat = inv.rows(Some(tok), raw.scope.as_deref());
    if nat.iter().any(|(s, i)| s.records[*i].key.id == tok) {
        return Ok(raw.clone());
    }
    let (mut keys, has_u, has_b) = if raw.scope.as_deref().is_none_or(|s| s == "global") {
        collect_mise_keys(&users, &u_hits, rec.as_ref(), (ver, wr))?
    } else {
        (Vec::new(), false, false)
    };
    keys.extend(nat.iter().map(|(s, i)| s.records[*i].key.clone()));
    if keys.len() > 1 {
        let fmt = |k: &ObjectKey| format!("{}  {}  {}  {}", k.manager, k.id, k.scope, k.flags());
        let joined = keys.iter().map(fmt).collect::<Vec<_>>().join("\n");
        return Err((3, tf1("app.err.ambiguous", "items", &joined)));
    }
    if has_u && !has_b && nat.is_empty() {
        return if wr {
            Err((4, t("mise_agents.err.not_managed").into()))
        } else {
            Ok(raw.clone())
        };
    }
    if !nat.is_empty() {
        return Ok(raw.clone());
    }
    if wr && inv.notices.iter().any(|n| n.2) {
        return Err((4, t("app.err.query_incomplete").into()));
    }
    Ok(rec.unwrap_or_else(|| raw.clone()))
}
pub(crate) type StandaloneRow = (&'static BuiltinAgent, ObjectKey, String);
pub(crate) fn standalone_list(ses: Option<&Session>) -> (Vec<StandaloneRow>, Option<String>) {
    let (mut out, mut err) = (Vec::new(), None);
    let owned = ses.is_none().then(|| super::open(None).ok()).flatten();
    let Some((ms, cat)) = ses.or(owned.as_ref()).zip(catalog::builtin().ok()) else {
        return (out, err);
    };
    for sp in cat
        .agents
        .iter()
        .filter(|s| s.id != claude::ID && s.mise_directory.is_some())
    {
        match ms.agent_checked(sp) {
            Ok(vs) => {
                for (v, _) in vs {
                    out.push((
                        sp,
                        ObjectKey::new("mise", &format!("{}@{v}", sp.id), "global"),
                        v,
                    ));
                }
            }
            Err(e) => _ = err.get_or_insert_with(|| format!("{} · {}", sp.id, claude::reason(&e))),
        }
    }
    (out, err)
}
const SHIM_DIRS: &[&str] = &["shims", "cmux-cli-shims"];
fn is_shim_path(path: &Path) -> bool {
    path.components()
        .any(|c| SHIM_DIRS.iter().any(|s| c.as_os_str() == *s))
}
pub(crate) fn launcher_in(raw: &OsStr, exe: &str) -> Option<PathBuf> {
    let exec = |p: &PathBuf| {
        fs::metadata(p).is_ok_and(|m| m.is_file() && m.mode() & 0o111 != 0)
            && p.canonicalize().is_ok_and(|c| !is_shim_path(&c))
    };
    env::split_paths(raw)
        .filter(|d| d.is_absolute() && !is_shim_path(d))
        .map(|d| d.join(exe))
        .find(exec)
}
pub(crate) fn launcher(exe: &str) -> Option<PathBuf> {
    launcher_in(&env::var_os("PATH")?, exe)
}
fn scan_one(p: &Path, version: String, exe: &str) -> Res<Option<Installed>> {
    if !valid_version(&version) {
        return Ok(None);
    }
    let rerr = |at: &Path, e: &io::Error| err(super::read_file_msg(at, e));
    if p.symlink_metadata().map_err(|e| rerr(p, &e))?.is_symlink()
        || p.canonicalize().map_err(|e| rerr(p, &e))? != p
    {
        return Ok(None);
    }
    for d in [p.join("bin"), p.to_path_buf(), p.join("node_modules/.bin")] {
        let cand = d.join(exe);
        let c = match cand.symlink_metadata().and_then(|_| cand.canonicalize()) {
            Ok(c) => c,
            Err(e) if crate::skill::doctor::is_dangling_err(&e) => continue,
            Err(e) => return Err(rerr(&cand, &e)),
        };
        if c.starts_with(p) {
            return Ok(Some((version, claude::Program::at(&c)?)));
        }
        return Err(unverified(t("mise_claude.err.not_regular_exec")));
    }
    Ok(None)
}
impl Session {
    pub(crate) fn agent_checked(&self, spec: &BuiltinAgent) -> Res<Vec<Installed>> {
        let Some(dir) = spec.mise_directory.as_deref() else {
            return Ok(Vec::new());
        };
        let root = self.4.join("installs").join(dir);
        let rerr = |p: &Path, e: &io::Error| err(super::read_file_msg(p, e));
        let Some(entries) = crate::util::read_dir_checked(&root).map_err(|e| rerr(&root, &e))?
        else {
            return Ok(Vec::new());
        };
        let mut rows = Vec::new();
        for e in entries {
            let p = e.path();
            p.symlink_metadata().map_err(|err| rerr(&p, &err))?;
            if let Ok(v) = e.file_name().into_string()
                && let Some(r) = scan_one(&p, v, &spec.executable)?
            {
                rows.push(r);
            }
        }
        rows.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(rows)
    }
    pub(crate) fn agent_inventory(&self, users: &[UserAgent]) -> (Inventory, Vec<String>) {
        let (installs, mut inv, mut errs) = (self.4.join("installs"), Inventory::new(), Vec::new());
        if let Ok(cat) = catalog::builtin() {
            for spec in &cat.agents {
                if spec.mise_directory.is_some() {
                    match self.agent_checked(spec) {
                        Ok(v) => _ = inv.insert(spec.id.clone(), v),
                        Err(e) => errs.push(format!("{} · {}", spec.id, claude::reason(&e))),
                    }
                }
            }
        }
        let um: Vec<_> = users
            .iter()
            .filter_map(|u| Some((u.mise_id.as_deref()?, u.executable.as_str())))
            .collect();
        if um.is_empty() {
            return (inv, errs);
        }
        let val = match self.json(&["--no-config", "ls", "--installed", "--json"]) {
            Ok(v) => v,
            Err(e) => {
                errs.push(claude::reason(&e));
                return (inv, errs);
            }
        };
        let Some(map) = val.as_object() else {
            errs.push(t("mise_agents.err.inventory_format").into());
            return (inv, errs);
        };
        for (id, exe) in um {
            let mut rows = Vec::new();
            let list = map.get(id).and_then(serde_json::Value::as_array);
            for r in list.into_iter().flatten() {
                let Some(ver) = r["version"].as_str().filter(|_| r["installed"] == true) else {
                    continue;
                };
                let Some(p) = r["install_path"].as_str().map(Path::new) else {
                    continue;
                };
                let under = p.parent().and_then(Path::parent) == Some(installs.as_path());
                if !under || p.file_name() != Some(OsStr::new(ver)) {
                    continue;
                }
                match scan_one(p, ver.into(), exe) {
                    Ok(Some(item)) => rows.push(item),
                    Ok(None) => {}
                    Err(e) => errs.push(format!("{id} · {}", claude::reason(&e))),
                }
            }
            inv.insert(id.to_owned(), rows);
        }
        (inv, errs)
    }
}
pub(crate) fn deliver(sel: &ObjectArgs, uninstall: bool, preview: bool) -> io::Result<ExitCode> {
    let Some(id) = sel.id.as_deref() else {
        return app::stop(t("mise_agents.err.need_tool_id"));
    };
    if sel.manager.as_deref() != Some("mise") || sel.scope.as_deref() != Some("global") {
        return app::stop(t("mise_agents.err.need_manager_scope"));
    }
    let (tool, ver) = match (uninstall, id.rsplit_once('@')) {
        (true, Some((t_id, v))) => (t_id, Some(v)),
        (true, None) => return app::stop(t("mise_agents.err.uninstall_need_ver")),
        (false, _) => (id, None),
    };
    let Some(spec) = managed(tool) else {
        return app::stop(t("mise_agents.err.not_managed"));
    };
    let vers = |rs: &[Installed]| {
        rs.iter()
            .map(|r| r.0.as_str())
            .collect::<Vec<_>>()
            .join(t("mise_agents.list_sep"))
    };
    let prep = || -> Res<_> {
        let (s, bin) = (super::open(None)?, claude::Program::at(&find_mise()?)?);
        let before = s.agent_checked(spec)?;
        let ok = !before.is_empty()
            && ver.is_none_or(|v| before.iter().filter(|r| r.0 == v).count() == 1);
        verified(ok, t("mise_agents.err.target_unverified"))?;
        Ok((s, bin, before))
    };
    let (s, bin, before) = match prep() {
        Ok(v) => v,
        Err(e) => return app::adapt(e),
    };
    let (vstr, mut args) = (vers(&before), vec!["--cd".into(), crate::util::disp(&s.1)]);
    let (action, impact) = if let Some(v) = ver {
        args.extend([
            "--no-config".into(),
            "uninstall".into(),
            format!("{}@{v}", spec.id),
        ]);
        (
            t("mise_agents.action.uninstall"),
            t("mise_agents.impact.uninstall"),
        )
    } else {
        args.extend(["upgrade".into(), "--global".into(), spec.id.clone()]);
        (
            t("mise_agents.action.upgrade"),
            t("mise_agents.impact.upgrade"),
        )
    };
    let (key, pair) = (
        ObjectKey::new("mise", id, "global"),
        (OsString::from("MISE_CEILING_PATHS"), s.0.clone().into()),
    );
    let launch = Launch::with_env(s.2.clone(), BTreeMap::from([pair]));
    let env_k: &[&str] = &["MISE_CEILING_PATHS"];
    let op = Operation::new(
        (action, &key, impact),
        (&launch, &s.1, &args),
        (false, env_k),
    );
    let check = || {
        let ok = find_mise().is_ok_and(|p| p == s.2)
            && claude::Program::at(&s.2).is_ok_and(|p| p == bin)
            && s.agent_checked(spec).is_ok_and(|a| a == before);
        crate::util::ok_or(ok, t("mise_agents.err.changed_after_preview"))
    };
    let read = || {
        let after = s.agent_checked(spec).map_err(|e| claude::reason(&e))?;
        let gone = ver.is_some_and(|v| !after.iter().any(|r| r.0 == v));
        if gone
            && let Some((v, dir)) = ver.zip(spec.mise_directory.as_deref())
            && crate::util::present(&s.4.join("installs").join(dir).join(v))?
        {
            return Err(t("mise_agents.err.target_unverified").into());
        }
        let cur = vers(&after);
        let chg = ver.map_or_else(|| cur != vstr, |_| gone);
        let disp = [cur.as_str(), t("mise_agents.none")][usize::from(cur.is_empty())].into();
        Ok((chg, disp))
    };
    op.exec(preview, check, read)
}
