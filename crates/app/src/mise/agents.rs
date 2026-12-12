//! mise installation inventory and upgrade/uninstall execution for terminal agents.

use super::{Res, Session, claude, err, find_mise, unverified, valid_version, verified};
use crate::catalog::{self, BuiltinAgent, UserAgent};
use crate::i18n::{t, tf};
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
pub(crate) fn recognize(sel: &ObjectArgs, versioned: bool) -> Result<ObjectArgs, String> {
    let ok_m = sel.manager.as_deref().is_none_or(|m| m == "mise");
    let Some(tok) = sel.id.as_deref().filter(|_| ok_m) else {
        return Ok(sel.clone());
    };
    let agents = &catalog::builtin().map_err(str::to_owned)?.agents;
    let hit = |s: &BuiltinAgent, t: &str| {
        s.id == t || s.executable.eq_ignore_ascii_case(t) || s.name.eq_ignore_ascii_case(t)
    };
    let (name, ver) = match tok.rsplit_once('@') {
        Some((n, v)) if versioned && !v.is_empty() && agents.iter().any(|s| hit(s, n)) => {
            (n, Some(v))
        }
        _ => (tok, None),
    };
    let hits: Vec<_> = agents.iter().filter(|s| hit(s, name)).collect();
    let [spec] = hits.as_slice() else {
        if hits.is_empty() {
            return Ok(sel.clone());
        }
        let xs: Vec<_> = hits
            .iter()
            .map(|s| format!("{} · {}", s.name, s.id))
            .collect();
        return Err(tf(
            "mise_agents.err.ambiguous_target",
            &[("matches", &xs.join("\n"))],
        ));
    };
    let mut out = sel.clone();
    out.id = Some(ver.map_or_else(|| spec.id.clone(), |v| format!("{}@{v}", spec.id)));
    if spec.mise_directory.is_some() {
        out.manager.get_or_insert_with(|| "mise".into());
        out.scope.get_or_insert_with(|| "global".into());
    }
    Ok(out)
}
pub(crate) fn resolve_app_target(
    raw: &ObjectArgs,
    versioned: bool,
    force_mise: bool,
    is_write: bool,
) -> Result<ObjectArgs, (u8, String)> {
    let rec = recognize(raw, versioned).map_err(|e| (3, e))?;
    if force_mise || raw.manager.as_deref() == Some("mise") || rec == *raw {
        return Ok(rec);
    }
    let (Some(tok), Some(rid)) = (raw.id.as_deref(), rec.id.as_deref()) else {
        return Ok(rec);
    };
    let base = rid.rsplit_once('@').map_or(rid, |(b, _)| b);
    if tok == base || tok == rid {
        return Ok(rec);
    }
    let inv = crate::native_app::Inventory::scan(None);
    let nat_any = inv.rows(Some(tok), raw.scope.as_deref());
    if nat_any.iter().any(|(s, i)| s.records[*i].key.id == tok) {
        return Ok(raw.clone());
    }
    let has_mise = super::open(None).is_ok_and(|s| {
        s.agent_inventory(&[])
            .is_ok_and(|m| m.get(base).is_some_and(|v| !v.is_empty()))
            || (base == claude::ID && s.claude().ok().flatten().is_some())
    });
    if !nat_any.is_empty() {
        if !has_mise {
            return Ok(raw.clone());
        }
        let mut lines = vec![format!(
            "mise  {rid}  global  --manager mise --id {rid} --scope global"
        )];
        for (s, i) in &nat_any {
            let r = &s.records[*i];
            lines.push(format!(
                "{}  {}  {}  {}",
                r.key.manager,
                r.key.id,
                r.key.scope,
                r.key.flags()
            ));
        }
        return Err((3, tf("app.err.ambiguous", &[("items", &lines.join("\n"))])));
    }
    if is_write && inv.notices.iter().any(|n| n.2) {
        return Err((4, t("app.err.query_incomplete").into()));
    }
    Ok(rec)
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
fn scan_one(p: &Path, version: String, exe: &str) -> Option<Installed> {
    if !valid_version(&version)
        || p.symlink_metadata().ok()?.is_symlink()
        || p.canonicalize().ok().as_deref() != Some(p)
    {
        return None;
    }
    let dirs = [p.join("bin"), p.to_path_buf(), p.join("node_modules/.bin")];
    let can = dirs
        .into_iter()
        .filter_map(|d| d.join(exe).canonicalize().ok());
    let prog = can
        .filter(|c| c.starts_with(p))
        .find_map(|c| claude::Program::at(&c).ok())?;
    Some((version, prog))
}
impl Session {
    pub(crate) fn agent_inventory(&self, users: &[UserAgent]) -> Res<Inventory> {
        let (installs, mut inv) = (self.4.join("installs"), Inventory::new());
        for spec in &catalog::builtin().map_err(err)?.agents {
            let Some(dir) = spec.mise_directory.as_deref() else {
                continue;
            };
            let mut rows = Vec::new();
            for e in fs::read_dir(installs.join(dir))
                .into_iter()
                .flatten()
                .flatten()
            {
                if let Ok(v) = e.file_name().into_string()
                    && let Some(r) = scan_one(&e.path(), v, &spec.executable)
                {
                    rows.push(r);
                }
            }
            rows.sort_by(|a, b| a.0.cmp(&b.0));
            inv.insert(spec.id.clone(), rows);
        }
        let um: Vec<_> = users
            .iter()
            .filter_map(|u| Some((u.mise_id.as_deref()?, u.executable.as_str())))
            .collect();
        if !um.is_empty() {
            let val = self.json(&["--no-config", "ls", "--installed", "--json"])?;
            let map = val
                .as_object()
                .ok_or_else(|| unverified(t("mise_agents.err.inventory_format")))?;
            for (id, exe) in um {
                let mut rows = Vec::new();
                let list = map.get(id).and_then(serde_json::Value::as_array);
                for r in list.into_iter().flatten() {
                    if let (Some(true), Some(ver), Some(ip)) = (
                        r["installed"].as_bool(),
                        r["version"].as_str(),
                        r["install_path"].as_str(),
                    ) {
                        let p = Path::new(ip);
                        if p.parent().and_then(Path::parent) == Some(installs.as_path())
                            && p.file_name() == Some(OsStr::new(ver))
                            && let Some(item) = scan_one(p, ver.into(), exe)
                        {
                            rows.push(item);
                        }
                    }
                }
                inv.insert(id.to_owned(), rows);
            }
        }
        Ok(inv)
    }
}
pub(crate) fn deliver(sel: &ObjectArgs, uninstall: bool, preview: bool) -> io::Result<ExitCode> {
    let Some(id) = sel.id.as_deref() else {
        return app::stop(t("mise_agents.err.need_tool_id"));
    };
    if sel.manager.as_deref() != Some("mise") || sel.scope.as_deref() != Some("global") {
        return app::stop(t("mise_agents.err.need_manager_scope"));
    }
    let (tool, ver) = if uninstall {
        let Some((t_id, v)) = id.rsplit_once('@') else {
            return app::stop(t("mise_agents.err.uninstall_need_ver"));
        };
        (t_id, Some(v))
    } else {
        (id, None)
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
    let (s, bin, before, vstr) = match (|| -> Res<_> {
        let (s, bin) = (super::open(None)?, claude::Program::at(&find_mise()?)?);
        let before = s.agent_inventory(&[])?;
        let known = before.get(&spec.id).map_or(&[][..], Vec::as_slice);
        let ok =
            !known.is_empty() && ver.is_none_or(|v| known.iter().filter(|r| r.0 == v).count() == 1);
        verified(ok, t("mise_agents.err.target_unverified"))?;
        let vstr = vers(known);
        Ok((s, bin, before, vstr))
    })() {
        Ok(v) => v,
        Err(e) => return app::adapt(e),
    };
    let mut args = vec!["--cd".into(), crate::util::disp(&s.1)];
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
    let key = ObjectKey::new("mise", &spec.id, "global");
    let pair = (OsString::from("MISE_CEILING_PATHS"), s.0.clone().into());
    let launch = Launch::with_env(s.2.clone(), BTreeMap::from([pair]));
    let op = Operation::new(
        (action, &key, impact),
        (&launch, &s.1, &args),
        (false, &["MISE_CEILING_PATHS"]),
    );
    let check = || {
        let ok = find_mise().is_ok_and(|p| p == s.2)
            && claude::Program::at(&s.2).is_ok_and(|p| p == bin)
            && s.agent_inventory(&[])
                .is_ok_and(|a| a.get(&spec.id) == before.get(&spec.id));
        crate::util::ok_or(ok, t("mise_agents.err.changed_after_preview"))
    };
    let read = || {
        let after = s.agent_inventory(&[]).map_err(|e| claude::reason(&e))?;
        let cur = vers(after.get(&spec.id).map_or(&[][..], Vec::as_slice));
        Ok((
            cur != vstr,
            if cur.is_empty() {
                t("mise_agents.none").to_owned()
            } else {
                cur
            },
        ))
    };
    op.exec(preview, check, read)
}
