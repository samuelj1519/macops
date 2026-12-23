//! mise installation inventory and upgrade/uninstall execution for terminal agents.
use super::{FileId, Res, Session, err, find_mise, reason, unverified, valid_version, verified};
use crate::catalog::{self, BuiltinAgent, UserAgent};
use crate::i18n::{t, tf1, tf2};
use crate::native_app::execution::Launch;
use crate::{
    cli::ObjectArgs,
    dispatch::{ExecutionReport, Operation, ReadbackOutcome, stop_report},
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

#[derive(serde::Deserialize)]
struct BackendMeta {
    short: String,
    full: String,
}

pub(crate) fn parse_backend_meta(raw: &str) -> Option<(String, String)> {
    let meta: BackendMeta = toml::from_str(raw).ok()?;
    (catalog::is_mise_id(&meta.short) && catalog::is_mise_id(&meta.full))
        .then_some((meta.short, meta.full))
}

pub(crate) fn scan_install_backends(data: &Path) -> Vec<(String, String, String)> {
    let installs = data.join("installs");
    let Ok(Some(entries)) = crate::util::read_dir_checked(&installs) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries {
        let Ok(dir) = entry.file_name().into_string() else {
            continue;
        };
        if !crate::dispatch::scalar(&dir) {
            continue;
        }
        let path = entry.path();
        if !path.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            continue;
        }
        let meta_path = path.join(".mise.backend.toml");
        let Ok(raw) = crate::util::read_regular_limited(&meta_path, 64 * 1024) else {
            continue;
        };
        if let Some((short, full)) = parse_backend_meta(&raw) {
            out.push((dir, short, full));
        }
    }
    out.sort_by(|a, b| (&a.1, &a.0).cmp(&(&b.1, &b.0)));
    out
}

fn dynamic_sources_from(
    backends: &[(String, String, String)],
    spec: &BuiltinAgent,
) -> Vec<(String, String)> {
    if !spec.has_mise() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (dir, short, full) in backends {
        if spec.mise_sources().any(|(_, d)| d == dir) {
            continue;
        }
        if spec.find_mise_source(full).is_some() || short.eq_ignore_ascii_case(&spec.executable) {
            out.push((short.clone(), dir.clone()));
        }
    }
    out
}

fn sources_for(
    spec: &BuiltinAgent,
    backends: &[(String, String, String)],
) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = spec
        .mise_sources()
        .map(|(id, dir)| (id.to_owned(), dir.to_owned()))
        .collect();
    out.extend(dynamic_sources_from(backends, spec));
    out
}

fn find_dynamic_source(
    data: &Path,
    backends: &[(String, String, String)],
    spec: &BuiltinAgent,
    id: &str,
) -> Option<(String, String)> {
    for (tid, dir) in dynamic_sources_from(backends, spec) {
        if tid == id
            && scan_source(data, &tid, &dir, &spec.executable).is_ok_and(|rows| !rows.is_empty())
        {
            return Some((tid, dir));
        }
    }
    None
}

pub(crate) fn find_source(spec: &BuiltinAgent, id: &str) -> Option<(String, String)> {
    if let Some((tid, dir)) = spec.find_mise_source(id) {
        return Some((tid.to_owned(), dir.to_owned()));
    }
    let data = super::data_dir().ok()?;
    let backends = scan_install_backends(&data);
    find_dynamic_source(&data, &backends, spec, id)
}

pub(crate) type Inventory = BTreeMap<String, Vec<Installed>>;
pub(crate) fn managed(id: &str) -> Option<(&'static BuiltinAgent, String, String)> {
    let agents = &catalog::builtin().ok()?.agents;
    if let Some(hit) = agents.iter().find_map(|s| {
        let (tool_id, dir) = s.find_mise_source(id)?;
        Some((s, tool_id.to_owned(), dir.to_owned()))
    }) {
        return Some(hit);
    }
    let data = super::data_dir().ok()?;
    let backends = scan_install_backends(&data);
    agents.iter().find_map(|s| {
        let (tool_id, dir) = find_dynamic_source(&data, &backends, s, id)?;
        Some((s, tool_id, dir))
    })
}
pub(crate) fn versioned(id: &str) -> Option<(&'static BuiltinAgent, String, String, &str)> {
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
        || find_source(s, t).is_some()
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
    let backends = scan_install_backends(&data);
    let mut all = Vec::new();
    for (tool_id, dir) in sources_for(spec, &backends) {
        all.extend(scan_source(&data, &tool_id, &dir, &spec.executable)?);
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
            let backends = scan_install_backends(&data);
            for sp in specs {
                if !sp.has_mise() {
                    continue;
                }
                let mut rows = Vec::new();
                let mut had_ok = false;
                for (tool_id, dir) in sources_for(sp, &backends) {
                    match scan_source(&data, &tool_id, &dir, &sp.executable) {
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
fn observe_agent_upgrade(before: &[Installed], after: &[Installed]) -> ReadbackOutcome {
    if after.is_empty() {
        return ReadbackOutcome::ConfirmedFailure {
            exit_code: 5,
            changed: true,
            facts: t("mise_agents.obs.upgrade_missing").into(),
        };
    }
    let sep = t("mise_agents.list_sep");
    let before_vs: Vec<&str> = before.iter().map(|r| r.version.as_str()).collect();
    let after_vs: Vec<&str> = after.iter().map(|r| r.version.as_str()).collect();
    let cur = after_vs.join(sep);
    if before_vs == after_vs {
        return ReadbackOutcome::Verified {
            changed: false,
            facts: tf1("mise_agents.obs.unchanged", "versions", &cur),
        };
    }
    let old = before_vs.join(sep);
    let added: Vec<&str> = after_vs
        .iter()
        .copied()
        .filter(|v| !before_vs.contains(v))
        .collect();
    let facts = if before_vs.len() == 1 && after_vs.len() == 1 {
        tf2(
            "mise_agents.obs.upgraded_replace",
            "old",
            before_vs[0],
            "new",
            after_vs[0],
        )
    } else if !added.is_empty() {
        let added_s = added.join(sep);
        tf2(
            "mise_agents.obs.upgraded_added",
            "added",
            &added_s,
            "current",
            &cur,
        )
    } else {
        tf2("mise_agents.obs.upgraded_changed", "old", &old, "new", &cur)
    };
    ReadbackOutcome::Verified {
        changed: true,
        facts,
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GlobalConfigState {
    Declared(Vec<(String, Vec<String>)>),
    Undeclared,
    Unverified,
}
fn extract_tool_versions(val: &toml::Value) -> Option<Vec<String>> {
    let clean = |s: &str| {
        let trimmed = s.trim();
        let bad = trimmed.is_empty()
            || trimmed.chars().any(char::is_control)
            || trimmed.contains("{{")
            || trimmed.contains("{%");
        (!bad).then(|| trimmed.to_owned())
    };
    let scalar = |v: &toml::Value| match v {
        toml::Value::String(s) => clean(s),
        toml::Value::Integer(n) => Some(n.to_string()),
        _ => None,
    };
    let one = |v: &toml::Value| match v {
        toml::Value::Table(tbl) => tbl.get("version").and_then(scalar),
        other => scalar(other),
    };
    match val {
        toml::Value::Array(arr) => {
            if arr.is_empty() {
                return None;
            }
            arr.iter().map(one).collect()
        }
        other => one(other).map(|v| vec![v]),
    }
}
fn parse_global_tool_requests(text: &str, tool_ids: &[&str]) -> GlobalConfigState {
    let Ok(doc) = toml::from_str::<toml::Value>(text) else {
        return GlobalConfigState::Unverified;
    };
    let Some(tools) = doc.get("tools").and_then(toml::Value::as_table) else {
        return GlobalConfigState::Undeclared;
    };
    let mut entries = Vec::new();
    for &tid in tool_ids {
        if let Some(val) = tools.get(tid) {
            let Some(vers) = extract_tool_versions(val) else {
                return GlobalConfigState::Unverified;
            };
            entries.push((tid.to_owned(), vers));
        }
    }
    if entries.is_empty() {
        GlobalConfigState::Undeclared
    } else {
        GlobalConfigState::Declared(entries)
    }
}
fn global_config_paths() -> Option<Vec<PathBuf>> {
    if let Some(explicit) = super::ep("MISE_GLOBAL_CONFIG_FILE") {
        return Some(vec![explicit]);
    }
    let dir = super::xdg_dir("MISE_CONFIG_DIR", "XDG_CONFIG_HOME", ".config")?;
    let mut paths = vec![dir.join("config.toml")];
    let conf_d = dir.join("conf.d");
    match crate::util::read_dir_checked(&conf_d) {
        Ok(Some(entries)) => {
            let mut dropins: Vec<PathBuf> = entries
                .into_iter()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e == "toml"))
                .collect();
            dropins.sort();
            paths.extend(dropins);
        }
        Ok(None) => {}
        Err(_) => return None,
    }
    paths.push(dir.join("config.local.toml"));
    Some(paths)
}
pub(crate) fn global_config_requests(tool_ids: &[&str]) -> GlobalConfigState {
    let Some(paths) = global_config_paths() else {
        return GlobalConfigState::Unverified;
    };
    let mut merged = BTreeMap::<String, Vec<String>>::new();
    for path in paths {
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => return GlobalConfigState::Unverified,
            Ok(_) => {}
        }
        let Ok(canon) = path.canonicalize() else {
            return GlobalConfigState::Unverified;
        };
        let Ok(text) = crate::util::read_regular_limited(&canon, 1 << 20) else {
            return GlobalConfigState::Unverified;
        };
        match parse_global_tool_requests(&text, tool_ids) {
            GlobalConfigState::Declared(entries) => {
                for (id, vers) in entries {
                    merged.insert(id, vers);
                }
            }
            GlobalConfigState::Undeclared => {}
            GlobalConfigState::Unverified => return GlobalConfigState::Unverified,
        }
    }
    let entries: Vec<_> = tool_ids
        .iter()
        .filter_map(|&id| merged.remove(id).map(|vs| (id.to_owned(), vs)))
        .collect();
    if entries.is_empty() {
        GlobalConfigState::Undeclared
    } else {
        GlobalConfigState::Declared(entries)
    }
}
pub(crate) fn deliver(sel: &ObjectArgs, action: Action, preview: bool) -> io::Result<ExitCode> {
    deliver_report(sel, action, preview).map(|r| r.exit_code)
}
pub(crate) fn deliver_report(
    sel: &ObjectArgs,
    action: Action,
    preview: bool,
) -> io::Result<ExecutionReport> {
    let Some(id) = sel.id.as_deref() else {
        return stop_report(t("mise_agents.err.need_tool_id"));
    };
    if sel.manager.as_deref() != Some("mise") || sel.scope.as_deref() != Some("global") {
        return stop_report(t("mise_agents.err.need_manager_scope"));
    }
    let (spec, tool_id, dir, ver) = match action {
        Action::Upgrade { .. } => {
            let Some((spec, tool_id, dir)) = managed(id) else {
                return stop_report(t("mise_agents.err.not_managed"));
            };
            (spec, tool_id, dir, None)
        }
        Action::Uninstall => {
            let Some((spec, tool_id, dir, version)) = versioned(id) else {
                return stop_report(t("mise_agents.err.uninstall_need_ver"));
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
        let before = scan_source(&s.data_dir, &tool_id, &dir, &spec.executable)?;
        let ok = !before.is_empty()
            && ver.is_none_or(|v| before.iter().filter(|r| r.version == v).count() == 1);
        verified(ok, t("mise_agents.err.target_unverified"))?;
        Ok((s, bin, before))
    };
    let (s, bin, before) = match prep() {
        Ok(v) => v,
        Err(e) => {
            let code = crate::mise::report_error(e)?;
            return Ok(ExecutionReport {
                exit_code: code,
                verified_changed: None,
                banner: None,
            });
        }
    };
    let (vstr, mut args) = (
        vers(&before),
        vec!["--cd".into(), crate::util::disp(&s.neutral)],
    );
    let (action_key, action_id, impact) = match action {
        Action::Uninstall => (
            "mise_agents.action.uninstall",
            "Uninstall",
            t("mise_agents.impact.uninstall"),
        ),
        Action::Upgrade { bump: false } => (
            "mise_agents.action.upgrade",
            "Upgrade",
            t("mise_agents.impact.upgrade"),
        ),
        Action::Upgrade { bump: true } => (
            "mise_agents.action.upgrade_bump",
            "Upgrade (--bump)",
            t("mise_agents.impact.upgrade_bump"),
        ),
    };
    args.extend(action.args(id));
    let key = ObjectKey::new("mise", id, "global");
    let launch = s.global_launch();
    let mut op = Operation::new(
        (t(action_key), &key, impact),
        (&launch, &s.neutral, &args),
        (false, &["MISE_CEILING_PATHS"]),
    )
    .with_action_id(action_id);
    if matches!(action, Action::Upgrade { .. }) {
        let hint =
            matches!(action, Action::Upgrade { bump: false }).then_some("mise_agents.hint.bump");
        op = op.with_upgrade(hint);
    }
    let check = || {
        let ok = bin.still_mise()
            && scan_source(&s.data_dir, &tool_id, &dir, &spec.executable)
                .is_ok_and(|a| a == before);
        crate::util::ok_or(ok, t("mise_agents.err.changed_after_preview"))
    };
    let read = || {
        let after = match scan_source(&s.data_dir, &tool_id, &dir, &spec.executable) {
            Ok(v) => v,
            Err(e) => return ReadbackOutcome::Unverified(reason(&e)),
        };
        if matches!(action, Action::Upgrade { .. }) {
            return observe_agent_upgrade(&before, &after);
        }
        observe_agent_uninstall(&s.data_dir, &dir, ver, &vstr, &after)
    };
    op.exec_report(preview, check, read)
}
fn observe_agent_uninstall(
    data_dir: &Path,
    dir: &str,
    ver: Option<&str>,
    vstr: &str,
    after: &[Installed],
) -> ReadbackOutcome {
    let gone = ver.is_some_and(|v| !after.iter().any(|r| r.version == v));
    if gone && let Some(v) = ver {
        match crate::util::present(&data_dir.join("installs").join(dir).join(v)) {
            Ok(true) => {
                return ReadbackOutcome::Unverified(t("mise_agents.err.target_unverified").into());
            }
            Ok(false) => {}
            Err(e) => return ReadbackOutcome::Unverified(e),
        }
    }
    let cur = after
        .iter()
        .map(|r| r.version.as_str())
        .collect::<Vec<_>>()
        .join(t("mise_agents.list_sep"));
    let chg = ver.map_or_else(|| cur != vstr, |_| gone);
    let disp = [cur.as_str(), t("mise_agents.none")][usize::from(cur.is_empty())].into();
    ReadbackOutcome::Verified {
        changed: chg,
        facts: disp,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_installed(ver: &str) -> Installed {
        Installed {
            tool_id: "aqua:openai/codex".into(),
            version: ver.into(),
            program: Program {
                path: PathBuf::from(format!("/fixture/{ver}/codex")),
                sig: (1, 1),
            },
        }
    }

    #[test]
    fn observe_agent_upgrade_reports_all_transitions() {
        let v1 = [make_installed("0.20.0")];
        let v2 = [make_installed("0.21.0")];
        let both = [make_installed("0.20.0"), make_installed("0.21.0")];

        let same = observe_agent_upgrade(&v1, &v1);
        assert_eq!(
            same,
            ReadbackOutcome::Verified {
                changed: false,
                facts: "Still at 0.20.0".into()
            }
        );

        let replaced = observe_agent_upgrade(&v1, &v2);
        assert_eq!(
            replaced,
            ReadbackOutcome::Verified {
                changed: true,
                facts: "Version changed 0.20.0 → 0.21.0".into()
            }
        );

        let added = observe_agent_upgrade(&v1, &both);
        assert_eq!(
            added,
            ReadbackOutcome::Verified {
                changed: true,
                facts: "Added 0.21.0 (installed: 0.20.0, 0.21.0)".into()
            }
        );

        let gone = observe_agent_upgrade(&v1, &[]);
        assert!(matches!(
            gone,
            ReadbackOutcome::ConfirmedFailure {
                exit_code: 5,
                changed: true,
                ..
            }
        ));
    }

    #[test]
    fn parse_global_tool_requests_handles_all_toml_forms_and_edge_cases() {
        let toml = r#"
[tools]
"aqua:openai/codex" = "0.20.0"
"npm:foo" = ["1.0.0", { version = "2.0.0" }]
"http:kimi" = { version = "latest" }
"#;
        assert_eq!(
            parse_global_tool_requests(toml, &["aqua:openai/codex"]),
            GlobalConfigState::Declared(vec![("aqua:openai/codex".into(), vec!["0.20.0".into()])])
        );
        assert_eq!(
            parse_global_tool_requests(toml, &["npm:foo", "http:kimi"]),
            GlobalConfigState::Declared(vec![
                ("npm:foo".into(), vec!["1.0.0".into(), "2.0.0".into()]),
                ("http:kimi".into(), vec!["latest".into()]),
            ])
        );
        assert_eq!(
            parse_global_tool_requests(toml, &["aqua:missing/tool"]),
            GlobalConfigState::Undeclared
        );
        assert_eq!(
            parse_global_tool_requests("[settings]\nfoo = 1\n", &["aqua:openai/codex"]),
            GlobalConfigState::Undeclared
        );
        assert_eq!(
            parse_global_tool_requests(
                "[tools]\n\"aqua:openai/codex\" = \"{{ env.V }}\"\n",
                &["aqua:openai/codex"]
            ),
            GlobalConfigState::Unverified
        );
        assert_eq!(
            parse_global_tool_requests("not = [valid toml", &["aqua:openai/codex"]),
            GlobalConfigState::Unverified
        );
        assert_eq!(
            parse_global_tool_requests(
                "[tools]\n\"aqua:openai/codex\" = []\n",
                &["aqua:openai/codex"]
            ),
            GlobalConfigState::Unverified
        );
        // Real-world global config with hooks, env _.path/_.file templates, and tasks must still resolve static tools.
        let rich = r#"
[hooks]
enter = "echo hi"

[env]
_.file = ".env"
_.path = ["{{ env.HOME }}/bin"]

[tasks.demo]
run = "echo {{ arg(name='x') }}"

[tools]
"aqua:openai/codex" = "0.20.0"
"http:other" = "{{ env.V }}"
node = 22
python = { version = 3 }
"#;
        assert_eq!(
            parse_global_tool_requests(rich, &["aqua:openai/codex", "node", "python"]),
            GlobalConfigState::Declared(vec![
                ("aqua:openai/codex".into(), vec!["0.20.0".into()]),
                ("node".into(), vec!["22".into()]),
                ("python".into(), vec!["3".into()]),
            ])
        );
        assert_eq!(
            parse_global_tool_requests(rich, &["http:other"]),
            GlobalConfigState::Unverified
        );
    }

    #[test]
    fn parse_backend_meta_accepts_mise_format_and_rejects_unsafe_ids() {
        let real = r#"
short = "agy"
full = "aqua:google-antigravity/antigravity-cli"
explicit_backend = false

[opts]
rename_exe = "agy"
"#;
        assert_eq!(
            parse_backend_meta(real),
            Some((
                "agy".to_owned(),
                "aqua:google-antigravity/antigravity-cli".to_owned()
            ))
        );
        for bad in [
            "short = \"-flag\"\nfull = \"aqua:o/r\"\n",
            "short = \"../escape\"\nfull = \"aqua:o/r\"\n",
            "short = \"agy\"\nfull = \" bad\"\n",
            "short = \"\"\nfull = \"aqua:o/r\"\n",
            "not = [valid toml",
            "short = \"agy\"\n",
        ] {
            assert_eq!(parse_backend_meta(bad), None, "{bad:?}");
        }
    }
}
