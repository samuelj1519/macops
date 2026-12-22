//! mise installation inventory and upgrade/uninstall execution for terminal agents.
use super::{FileId, Res, Session, err, find_mise, reason, unverified, valid_version, verified};
use crate::catalog::{self, BuiltinAgent, UserAgent};
use crate::i18n::{self, t};
use crate::native_app::execution::Launch;
use crate::terminal::operation::stop;
use crate::{
    cli::ObjectArgs,
    dispatch::{Operation, ReadbackOutcome},
    object::ObjectKey,
};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::{env, fs, io, process::ExitCode};
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Program {
    pub(crate) path: PathBuf,
    sig: FileId,
}
impl Program {
    fn at(path: &Path) -> Res<Self> {
        let m = path.symlink_metadata().map_err(unverified)?;
        let ok = m.is_file() && m.mode() & 0o111 != 0 && m.nlink() == 1;
        verified(ok, t("mise_agents.err.not_regular_exec"))?;
        Ok(Self {
            path: path.to_path_buf(),
            sig: (m.dev(), m.ino()),
        })
    }
    fn still_mise(&self) -> bool {
        Self::at(&self.path).is_ok_and(|cur| cur == *self)
            && find_mise().is_ok_and(|p| p == self.path)
    }
}
impl Session {
    fn global_launch(&self) -> Launch {
        let mut launch = Launch::direct(&self.mise);
        launch
            .env
            .insert("MISE_CEILING_PATHS".into(), self.ceiling.clone().into());
        launch
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Installed {
    pub(crate) tool_id: String,
    pub(crate) version: String,
    pub(crate) program: Program,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Upgrade { bump: bool },
    Uninstall,
}

impl Action {
    fn args(self, id: &str) -> Vec<String> {
        match self {
            Self::Upgrade { bump: false } => vec!["upgrade".into(), "--global".into(), id.into()],
            Self::Upgrade { bump: true } => {
                vec![
                    "upgrade".into(),
                    "--global".into(),
                    "--bump".into(),
                    id.into(),
                ]
            }
            Self::Uninstall => vec!["--no-config".into(), "uninstall".into(), id.into()],
        }
    }

    pub(crate) fn command_line(self, id: &str) -> String {
        crate::util::command_line(Path::new("mise"), &self.args(id))
    }
}

pub(crate) type Inventory = BTreeMap<String, Vec<Installed>>;
pub(crate) fn managed(id: &str) -> Option<(&'static BuiltinAgent, &'static str, &'static str)> {
    let agents = &catalog::builtin().ok()?.agents;
    agents.iter().find_map(|s| {
        let (tool_id, dir) = s.find_mise_source(id)?;
        Some((s, tool_id, dir))
    })
}
pub(crate) fn versioned(
    id: &str,
) -> Option<(&'static BuiltinAgent, &'static str, &'static str, &str)> {
    if managed(id).is_some() {
        return None;
    }
    let (tool, version) = id.rsplit_once('@')?;
    let (spec, tool_id, dir) = managed(tool)?;
    Some((spec, tool_id, dir, version))
}
pub(crate) fn hit_builtin(s: &BuiltinAgent, t: &str) -> bool {
    s.id == t
        || s.executable.eq_ignore_ascii_case(t)
        || s.name.eq_ignore_ascii_case(t)
        || s.mise_alternates.iter().any(|a| a.id == t)
}
pub(crate) fn installed_source(
    spec: &BuiltinAgent,
    tool_id: &str,
    dir: &str,
) -> Res<Vec<Installed>> {
    scan_source(&super::data_dir()?, tool_id, dir, &spec.executable)
}
pub(crate) fn installed(spec: &BuiltinAgent) -> Res<Vec<Installed>> {
    if !spec.has_mise() {
        return Ok(Vec::new());
    }
    let data = super::data_dir()?;
    let mut all = Vec::new();
    for (tool_id, dir) in spec.mise_sources() {
        all.extend(scan_source(&data, tool_id, dir, &spec.executable)?);
    }
    Ok(all)
}

pub(crate) fn builtins(
    session: Option<&Session>,
    specs: &'static [BuiltinAgent],
    mut visit: impl FnMut(&'static BuiltinAgent, Vec<Installed>),
) -> Vec<String> {
    let mut errors = Vec::new();
    if specs.iter().all(|sp| !sp.has_mise()) {
        return errors;
    }
    let data = session.map_or_else(super::data_dir, |s| Ok(s.data_dir.clone()));
    match data {
        Ok(data) => {
            for sp in specs {
                if !sp.has_mise() {
                    continue;
                }
                let mut rows = Vec::new();
                let mut had_ok = false;
                for (tool_id, dir) in sp.mise_sources() {
                    match scan_source(&data, tool_id, dir, &sp.executable) {
                        Ok(vs) => {
                            had_ok = true;
                            rows.extend(vs);
                        }
                        Err(e) => errors.push(format!("{tool_id} · {}", reason(&e))),
                    }
                }
                if had_ok || !rows.is_empty() {
                    visit(sp, rows);
                }
            }
        }
        Err(e) => errors.push(reason(&e)),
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
fn scan_one(p: &Path, tool_id: &str, version: String, exe: &str) -> Res<Option<Installed>> {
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
            Err(e) if crate::util::is_dangling_err(&e) => continue,
            Err(e) => return Err(rerr(&cand, &e)),
        };
        if c.starts_with(p) {
            return Ok(Some(Installed {
                tool_id: tool_id.to_owned(),
                version,
                program: Program::at(&c)?,
            }));
        }
        return Err(unverified(t("mise_agents.err.not_regular_exec")));
    }
    verified(!linked, t("mise_agents.err.target_unverified"))?;
    Ok(None)
}
fn scan_source(data: &Path, tool_id: &str, dir: &str, exe: &str) -> Res<Vec<Installed>> {
    let root = data.join("installs").join(dir);
    let rerr = |p: &Path, e: &io::Error| err(super::read_file_msg(p, e));
    let Some(entries) = crate::util::read_dir_checked(&root).map_err(|e| rerr(&root, &e))? else {
        return Ok(Vec::new());
    };
    let mut rows = Vec::new();
    for e in entries {
        let p = e.path();
        if let Ok(v) = e.file_name().into_string()
            && let Some(r) = scan_one(&p, tool_id, v, exe)?
        {
            rows.push(r);
        }
    }
    rows.sort_by(|a, b| a.version.cmp(&b.version));
    Ok(rows)
}
pub(crate) fn agent_inventory(
    session: Option<&Session>,
    specs: &'static [BuiltinAgent],
    users: &[UserAgent],
) -> (Inventory, Vec<String>) {
    let mut inv = Inventory::new();
    let mut errs = builtins(session, specs, |sp, vs| {
        inv.insert(sp.id.clone(), vs);
    });
    let Some(s) = session else { return (inv, errs) };
    let installs = s.data_dir.join("installs");
    let installs_canon = installs.canonicalize().unwrap_or_else(|_| installs.clone());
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
            errs.push(reason(&e));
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
            let parent_dir = p.parent();
            let grand = parent_dir.and_then(Path::parent);
            let under = grand.is_some_and(|g| {
                g == installs.as_path()
                    || g.canonicalize().ok().as_deref() == Some(installs_canon.as_path())
            });
            let Some(tool_dir) = parent_dir.and_then(Path::file_name) else {
                continue;
            };
            if !under || p.file_name() != Some(OsStr::new(ver)) {
                continue;
            }
            let normalized = installs_canon.join(tool_dir).join(ver);
            match scan_one(&normalized, id, ver.into(), exe) {
                Ok(Some(item)) => rows.push(item),
                Ok(None) => {}
                Err(e) => errs.push(format!("{id} · {}", reason(&e))),
            }
        }
        inv.insert(id.to_owned(), rows);
    }
    (inv, errs)
}
pub(crate) fn deliver(sel: &ObjectArgs, action: Action, preview: bool) -> io::Result<ExitCode> {
    let Some(id) = sel.id.as_deref() else {
        return stop(t("mise_agents.err.need_tool_id"));
    };
    if sel.manager.as_deref() != Some("mise") || sel.scope.as_deref() != Some("global") {
        return stop(t("mise_agents.err.need_manager_scope"));
    }
    let (spec, tool_id, dir, ver) = match action {
        Action::Upgrade { .. } => {
            let Some((spec, tool_id, dir)) = managed(id) else {
                return stop(t("mise_agents.err.not_managed"));
            };
            (spec, tool_id, dir, None)
        }
        Action::Uninstall => {
            let Some((spec, tool_id, dir, version)) = versioned(id) else {
                return stop(t("mise_agents.err.uninstall_need_ver"));
            };
            (spec, tool_id, dir, Some(version))
        }
    };
    let vers = |rs: &[Installed]| {
        rs.iter()
            .map(|r| r.version.as_str())
            .collect::<Vec<_>>()
            .join(t("mise_agents.list_sep"))
    };
    let prep = || -> Res<_> {
        let s = super::open(None)?;
        let bin = Program::at(&s.mise)?;
        let before = scan_source(&s.data_dir, tool_id, dir, &spec.executable)?;
        let ok = !before.is_empty()
            && ver.is_none_or(|v| before.iter().filter(|r| r.version == v).count() == 1);
        verified(ok, t("mise_agents.err.target_unverified"))?;
        Ok((s, bin, before))
    };
    let (s, bin, before) = match prep() {
        Ok(v) => v,
        Err(e) => return crate::mise::report_error(e),
    };
    let (vstr, mut args) = (
        vers(&before),
        vec!["--cd".into(), crate::util::disp(&s.neutral)],
    );
    let (action_key, impact) = match action {
        Action::Uninstall => (
            "mise_agents.action.uninstall",
            t("mise_agents.impact.uninstall"),
        ),
        Action::Upgrade { bump: false } => (
            "mise_agents.action.upgrade",
            t("mise_agents.impact.upgrade"),
        ),
        Action::Upgrade { bump: true } => (
            "mise_agents.action.upgrade_bump",
            t("mise_agents.impact.upgrade_bump"),
        ),
    };
    let title = t(action_key);
    args.extend(action.args(id));
    let key = ObjectKey::new("mise", id, "global");
    let launch = s.global_launch();
    let op = Operation::new(
        (title, &key, impact),
        (&launch, &s.neutral, &args),
        (false, &["MISE_CEILING_PATHS"]),
    )
    .with_action_id(i18n::t_en(action_key));
    let check = || {
        let ok = bin.still_mise()
            && scan_source(&s.data_dir, tool_id, dir, &spec.executable).is_ok_and(|a| a == before);
        crate::util::ok_or(ok, t("mise_agents.err.changed_after_preview"))
    };
    let read = || {
        let after = match scan_source(&s.data_dir, tool_id, dir, &spec.executable) {
            Ok(v) => v,
            Err(e) => return ReadbackOutcome::Unverified(reason(&e)),
        };
        let gone = ver.is_some_and(|v| !after.iter().any(|r| r.version == v));
        if gone && let Some(v) = ver {
            match crate::util::present(&s.data_dir.join("installs").join(dir).join(v)) {
                Ok(true) => {
                    return ReadbackOutcome::Unverified(
                        t("mise_agents.err.target_unverified").into(),
                    );
                }
                Ok(false) => {}
                Err(e) => return ReadbackOutcome::Unverified(e),
            }
        }
        let cur = vers(&after);
        let chg = ver.map_or_else(|| cur != vstr, |_| gone);
        let disp = [cur.as_str(), t("mise_agents.none")][usize::from(cur.is_empty())].into();
        ReadbackOutcome::Verified {
            changed: chg,
            facts: disp,
        }
    };
    op.exec_outcome(preview, check, read)
}
