//! mise installation inventory and upgrade/uninstall execution for terminal agents.
use super::{Res, Session, claude, err, unverified, valid_version, verified};
use crate::catalog::{self, BuiltinAgent, UserAgent};
use crate::i18n::{t, tf1};
use crate::{app, cli::ObjectArgs, dispatch::Operation, object::ObjectKey};
use std::collections::BTreeMap;
use std::ffi::OsStr;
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
pub(crate) fn hit_builtin(s: &BuiltinAgent, t: &str) -> bool {
    s.id == t || s.executable.eq_ignore_ascii_case(t) || s.name.eq_ignore_ascii_case(t)
}
type Failure = (u8, String);
fn add_versions(
    keys: &mut Vec<ObjectKey>,
    sp: &BuiltinAgent,
    suffix: &str,
    uninstall: bool,
) -> Result<(), Failure> {
    let bad = |e| (4, claude::reason(&e));
    let rows = scan_agent(&super::data_dir().map_err(bad)?, sp).map_err(bad)?;
    let key = |id: &str| ObjectKey::new("mise", id, "global");
    if uninstall {
        for (v, _) in rows {
            if suffix.is_empty() || suffix[1..] == v {
                keys.push(key(&format!("{}@{v}", sp.id)));
            }
        }
    } else if !rows.is_empty()
        || sp.id == claude::ID
            && super::open(None)
                .and_then(|s| s.claude())
                .map_err(bad)?
                .is_some()
    {
        keys.push(key(&sp.id));
    }
    Ok(())
}
pub(crate) enum Choice {
    Target(ObjectArgs),
    Registered(UserAgent),
    Cancel,
}
fn choose(keys: &[ObjectKey]) -> Result<Option<usize>, Failure> {
    use crate::terminal::{picker, presentation};
    if !presentation::tty() {
        let items = keys
            .iter()
            .map(ObjectKey::flags)
            .collect::<Vec<_>>()
            .join("\n");
        return Err((3, tf1("app.err.ambiguous", "items", &items)));
    }
    let rows: Vec<_> = keys
        .iter()
        .map(|k| vec![k.manager.clone(), k.id.clone(), k.scope.clone()])
        .collect();
    let hdr = ["app.col.manager", "app.col.id", "app.col.scope"].map(t);
    picker::choose_row(&hdr, &rows, t("app.title.multi_objects")).map_err(|e| (1, e.to_string()))
}
fn matches_user(u: &UserAgent, base: &str, precise: bool) -> bool {
    u.mise_id.as_deref() == Some(base)
        || !precise
            && (u.name.eq_ignore_ascii_case(base) || u.executable.eq_ignore_ascii_case(base))
}
fn pick_agent(hits: &[UserAgent], spec: Option<&BuiltinAgent>) -> Result<Option<usize>, Failure> {
    use crate::terminal::{picker, presentation};
    let mut rows: Vec<_> = hits
        .iter()
        .map(|u| {
            vec![
                u.name.clone(),
                u.mise_id.as_ref().unwrap_or(&u.executable).clone(),
            ]
        })
        .collect();
    if let Some(b) = spec {
        rows.push(vec![b.name.clone(), b.id.clone()]);
    }
    if !presentation::tty() {
        let items = rows
            .iter()
            .map(|r| format!("{} · mo agent show --id {}", r[0], r[1]))
            .collect::<Vec<_>>()
            .join("\n");
        return Err((
            3,
            tf1("mise_agents.err.ambiguous_target", "matches", &items),
        ));
    }
    let hdr = ["agent.col.agent", "app.col.id"].map(t);
    picker::choose_row(&hdr, &rows, t("app.title.multi_objects")).map_err(|e| (1, e.to_string()))
}
fn registered(
    u: UserAgent,
    app: bool,
    write: bool,
    scope: Option<&str>,
) -> Result<Choice, Failure> {
    if write {
        return Err((
            if app { 4 } else { 1 },
            t("mise_agents.err.not_managed").into(),
        ));
    }
    if scope.is_some_and(|s| s != "global") {
        return Err((1, t("agent.err.agent_scope").into()));
    }
    Ok(Choice::Registered(u))
}
pub(crate) fn recognize(
    mut raw: ObjectArgs,
    versioned: bool,
    app: bool,
    write: bool,
) -> Result<Choice, Failure> {
    let Some(tok) = raw.id.as_deref() else {
        return Ok(Choice::Target(raw));
    };
    if raw.manager.as_deref().is_some_and(|m| m != "mise")
        || app && raw.scope.as_deref().is_some_and(|s| s != "global")
    {
        return Ok(Choice::Target(raw));
    }
    let builtin = catalog::builtin().map_err(|e| (4, e.to_owned()))?;
    let users = catalog::user(builtin).0;
    // A full native ID may itself contain '@'. Never split a known ID.
    let exact = |k: &str| {
        builtin.agents.iter().any(|b| b.id == k)
            || users.iter().any(|u| u.mise_id.as_deref() == Some(k))
    };
    let (base, suffix) = tok
        .rsplit_once('@')
        .filter(|(_, v)| versioned && !v.is_empty() && !exact(tok))
        .map_or((tok, ""), |(b, _)| (b, &tok[b.len()..]));
    let precise = exact(base);
    let matches = |u: &UserAgent| {
        matches_user(u, base, precise) && (raw.manager.is_none() || u.mise_id.is_some())
    };
    let mut hits: Vec<_> = users.into_iter().filter(matches).collect();
    let spec = builtin
        .agents
        .iter()
        .find(|b| b.id == base || !precise && hit_builtin(b, base));
    if spec.is_none() && hits.is_empty() {
        return Ok(Choice::Target(raw));
    }
    let managed_id = spec.filter(|s| s.mise_directory.is_some());
    if app && raw.manager.is_none() && managed_id.is_none_or(|s| s.id != base) {
        let inv = crate::native_app::Inventory::scan(None);
        let mut keys: Vec<_> = inv
            .rows(Some(tok), raw.scope.as_deref())
            .into_iter()
            .map(|(s, i)| s.records[i].key.clone())
            .collect();
        // Resolve exact native IDs before presenting aliases. Select only once.
        let start = keys.len();
        if precise || !keys.iter().any(|k| k.id == tok) {
            for u in &hits {
                let id = u.mise_id.as_deref().unwrap_or(&u.executable);
                keys.push(ObjectKey::new("mise", id, "global"));
            }
            if let Some(sp) = managed_id {
                add_versions(&mut keys, sp, suffix, versioned && write)?;
            }
        }
        let index = if keys.len() > 1 {
            let Some(i) = choose(&keys)? else {
                return Ok(Choice::Cancel);
            };
            i
        } else if write && inv.notices.iter().any(|n| n.2) {
            return Err((4, t("app.err.query_incomplete").into()));
        } else {
            0
        };
        if let Some(k) = keys
            .get(index)
            .filter(|_| start > 0 || !hits.is_empty() || keys.len() > 1)
        {
            if !(start..start + hits.len()).contains(&index) {
                return Ok(Choice::Target(ObjectArgs::of(&k.manager, &k.id, &k.scope)));
            }
            return registered(
                hits.swap_remove(index - start),
                app,
                write,
                raw.scope.as_deref(),
            );
        }
    } else if !hits.is_empty() {
        let index = if hits.len() == 1 && spec.is_none() {
            0
        } else {
            let Some(i) = pick_agent(&hits, spec)? else {
                return Ok(Choice::Cancel);
            };
            i
        };
        if index < hits.len() {
            return registered(hits.swap_remove(index), app, write, raw.scope.as_deref());
        }
    }
    if let Some(sp) = spec {
        raw.id = Some(format!("{}{suffix}", sp.id));
        if managed_id.is_some() {
            raw.manager = Some("mise".into());
            raw.scope.get_or_insert_with(|| "global".into());
        }
    }
    Ok(Choice::Target(raw))
}
pub(crate) fn builtins(
    session: Option<&Session>,
    include_claude: bool,
    mut visit: impl FnMut(&'static BuiltinAgent, Vec<Installed>),
) -> Vec<String> {
    let mut errors = Vec::new();
    let data = session.map_or_else(super::data_dir, |s| Ok(s.4.clone()));
    if let (Ok(data), Ok(cat)) = (data, catalog::builtin()) {
        for sp in &cat.agents {
            if sp.mise_directory.is_none() || !include_claude && sp.id == claude::ID {
                continue;
            }
            match scan_agent(&data, sp) {
                Ok(vs) => visit(sp, vs),
                Err(e) => errors.push(format!("{} · {}", sp.id, claude::reason(&e))),
            }
        }
    }
    errors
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
    let linked = p.symlink_metadata().map_err(|e| rerr(p, &e))?.is_symlink();
    let target;
    let p = if linked {
        let link = p.read_link().map_err(|e| rerr(p, &e))?;
        // mise creates sibling aliases (22 -> ./22.1.0), including after unlink.
        if link
            .parent()
            .is_some_and(|d| d == Path::new("") || d == Path::new("."))
            && link
                .to_str()
                .is_some_and(|v| valid_version(v.trim_start_matches("./")))
        {
            return Ok(None);
        }
        target = p.canonicalize().map_err(|e| rerr(p, &e))?;
        if target.parent() == p.parent() {
            return Ok(None);
        }
        target.as_path()
    } else {
        verified(
            p.canonicalize().map_err(|e| rerr(p, &e))? == p,
            t("mise_agents.err.target_unverified"),
        )?;
        p
    };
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
    verified(!linked, t("mise_agents.err.target_unverified"))?;
    Ok(None)
}
fn scan_agent(data: &Path, spec: &BuiltinAgent) -> Res<Vec<Installed>> {
    let Some(dir) = spec.mise_directory.as_deref() else {
        return Ok(Vec::new());
    };
    let root = data.join("installs").join(dir);
    let rerr = |p: &Path, e: &io::Error| err(super::read_file_msg(p, e));
    let Some(entries) = crate::util::read_dir_checked(&root).map_err(|e| rerr(&root, &e))? else {
        return Ok(Vec::new());
    };
    let mut rows = Vec::new();
    for e in entries {
        let p = e.path();
        if let Ok(v) = e.file_name().into_string()
            && let Some(r) = scan_one(&p, v, &spec.executable)?
        {
            rows.push(r);
        }
    }
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(rows)
}
pub(crate) fn agent_inventory(
    session: Option<&Session>,
    users: &[UserAgent],
) -> (Inventory, Vec<String>) {
    let mut inv = Inventory::new();
    let mut errs = builtins(session, true, |sp, vs| {
        inv.insert(sp.id.clone(), vs);
    });
    let Some(s) = session else { return (inv, errs) };
    let installs = s.4.join("installs");
    let um: Vec<_> = users
        .iter()
        .filter_map(|u| Some((u.mise_id.as_deref()?, u.executable.as_str())))
        .collect();
    if um.is_empty() {
        return (inv, errs);
    }
    let val = match s.json(&["--no-config", "ls", "--installed", "--json"]) {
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
pub(crate) fn deliver(sel: &ObjectArgs, uninstall: bool, preview: bool) -> io::Result<ExitCode> {
    let Some(id) = sel.id.as_deref() else {
        return app::stop(t("mise_agents.err.need_tool_id"));
    };
    if sel.manager.as_deref() != Some("mise") || sel.scope.as_deref() != Some("global") {
        return app::stop(t("mise_agents.err.need_manager_scope"));
    }
    let (tool, ver) = match (uninstall, id.rsplit_once('@')) {
        (true, Some((t_id, v))) if managed(id).is_none() => (t_id, Some(v)),
        (true, _) => return app::stop(t("mise_agents.err.uninstall_need_ver")),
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
        let s = super::open(None)?;
        let bin = claude::Program::at(&s.2)?;
        let before = scan_agent(&s.4, spec)?;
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
    let native = if uninstall {
        ["--no-config", "uninstall", id]
    } else {
        ["upgrade", "--global", id]
    };
    args.extend(native.map(str::to_owned));
    let action = crate::i18n::pick(
        uninstall,
        "mise_agents.action.upgrade",
        "mise_agents.action.uninstall",
    );
    let impact = crate::i18n::pick(
        uninstall,
        "mise_agents.impact.upgrade",
        "mise_agents.impact.uninstall",
    );
    let key = ObjectKey::new("mise", id, "global");
    let launch = s.global_launch();
    let op = Operation::new(
        (action, &key, impact),
        (&launch, &s.1, &args),
        (false, &["MISE_CEILING_PATHS"]),
    );
    let check = || {
        let ok = bin.still_mise() && scan_agent(&s.4, spec).is_ok_and(|a| a == before);
        crate::util::ok_or(ok, t("mise_agents.err.changed_after_preview"))
    };
    let read = || {
        let after = scan_agent(&s.4, spec).map_err(|e| claude::reason(&e))?;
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
