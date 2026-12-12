//! mise adapter: read-only queries invoke native mise or read its data directory directly; writes verify before execution.

use crate::i18n::{t, tf};
use crate::object::ObjectKey;
use crate::util::{self, canon_or, disp as d, env_path as ep};
use serde::Deserialize;
use std::collections::HashSet;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{env, ffi::OsStr, fs, io};
use toml::Value as Tv;

pub(crate) mod agents;
pub(crate) mod claude;
pub(crate) type FileId = (u64, u64);
type Res<T> = Result<T, MiseError>;

#[derive(Debug)]
pub(crate) enum MiseError {
    Text(String),
    Native(Output),
    NotFound,
    Start(io::Error),
}
fn err(m: impl Into<String>) -> MiseError {
    MiseError::Text(m.into())
}
fn unverified(r: impl std::fmt::Display) -> MiseError {
    err(tf("mise.err.unverified", &[("reason", &r.to_string())]))
}
pub(super) fn ok_or(ok: bool, m: &str) -> Res<()> {
    if ok { Ok(()) } else { Err(err(m)) }
}
pub(super) fn verified(ok: bool, r: &str) -> Res<()> {
    if ok { Ok(()) } else { Err(unverified(r)) }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Class {
    Project,
    Global,
    System,
    Override,
    VersionFile,
    Unknown,
}
impl Class {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Project => t("mise.class.project"),
            Self::Global => t("mise.class.global"),
            Self::System => t("mise.class.system"),
            Self::Override => t("mise.class.override"),
            Self::VersionFile => t("mise.class.version_file"),
            Self::Unknown => t("mise.class.unknown"),
        }
    }
    pub(crate) fn note(self) -> &'static str {
        match self {
            Self::Project | Self::Global => "",
            Self::Unknown => t("mise.note.unknown_node"),
            _ => t("mise.note.no_remove"),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Request(
    pub(crate) ObjectKey,
    pub(crate) String,
    pub(crate) Class,
    pub(crate) bool,
    pub(crate) PathBuf,
    FileId,
    pub(crate) Option<&'static str>,
);
impl Request {
    pub(crate) fn note(&self) -> &str {
        self.6.unwrap_or_else(|| self.2.note())
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Install {
    pub(crate) key: ObjectKey,
    pub(crate) version: String,
    pub(crate) canonical: PathBuf,
    pub(crate) installed: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct World(
    pub(crate) Option<PathBuf>,
    pub(crate) PathBuf,
    pub(crate) Vec<Request>,
    pub(crate) Vec<Install>,
);
impl World {
    pub(crate) fn empty() -> Self {
        Self(None, "/".into(), vec![], vec![])
    }
    pub(crate) fn cd_for(&self, c: Class) -> Option<PathBuf> {
        if c == Class::Project {
            self.0.clone()
        } else {
            Some(self.1.clone())
        }
    }
}
pub(crate) struct NodePlan(
    pub(crate) PathBuf,
    pub(crate) Vec<String>,
    PathBuf,
    String,
    Option<FileId>,
);
#[derive(Deserialize)]
struct Listed {
    #[serde(rename = "path")]
    entry: PathBuf,
    tools: Vec<String>,
    #[serde(rename = "override")]
    override_flag: bool,
}
// 0: ceiling, 1: neutral, 2: mise, 3: project, 4: data_dir
pub(crate) struct Session(PathBuf, PathBuf, PathBuf, Option<PathBuf>, PathBuf);
impl Drop for Session {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
pub(crate) fn resolve(
    cwd: &Path,
    cal: Option<&str>,
    prj: Option<&str>,
    need: bool,
) -> Res<Option<PathBuf>> {
    let ok = !prj.is_some_and(|p| p.trim().is_empty());
    ok_or(ok, t("mise.err.empty_project_dir"))?;
    let dir = |p: &Path| {
        let bad = || {
            err(tf(
                "mise.err.invalid_dir",
                &[("path", &p.display().to_string())],
            ))
        };
        fs::canonicalize(p)
            .ok()
            .filter(|x| x.is_dir())
            .ok_or_else(bad)
    };
    let base = match cal {
        None => Some(dir(cwd)?),
        Some("-") => None,
        Some(v) if !Path::new(v).is_absolute() => return Err(err(t("mise.err.caller_not_abs"))),
        Some(v) => Some(dir(Path::new(v))?),
    };
    match (need, prj.map(Path::new)) {
        (false, None) => Ok(None),
        (_, Some(p)) if p.is_absolute() => dir(p).map(Some),
        (_, Some(r)) => dir(&base
            .ok_or_else(|| err(t("mise.err.need_abs_project_dir")))?
            .join(r))
        .map(Some),
        (true, None) => base
            .ok_or_else(|| err(t("mise.err.project_op_needs_abs_dir")))
            .map(Some),
    }
}
pub(crate) fn open(proj: Option<&Path>) -> Res<Session> {
    let mise = find_mise()?;
    let data = xdg_dir("MISE_DATA_DIR", "XDG_DATA_HOME", ".local/share");
    let data_dir = data.ok_or_else(|| err(t("mise.err.no_data_dir")))?;
    let ceiling = unique_dir("macops-mise-query")?;
    let neutral = ceiling.join("dir");
    fs::create_dir_all(&neutral).map_err(|e| {
        err(tf(
            "mise.err.create_neutral_dir",
            &[("err", &e.to_string())],
        ))
    })?;
    let p = proj.map(Path::to_path_buf);
    Ok(Session(ceiling, neutral, mise, p, data_dir))
}
impl Session {
    pub(crate) fn discover(&self) -> Res<World> {
        let (cs, mut parsed) = (ceilings()?, Vec::new());
        for l in self.config_ls()? {
            let es = d(&l.entry);
            let canon = fs::canonicalize(&l.entry).map_err(|x| unverified(format!("{es}: {x}")))?;
            let id = file_id(&canon).ok_or_else(|| unverified(d(&canon)))?;
            let text = read_config(&canon)?;
            if let Some(r) = dynamic_reason(&text) {
                return Err(err(tf(
                    "mise.err.dynamic_config",
                    &[("reason", r), ("path", &es)],
                )));
            }
            let reqs = node_requests(&canon, &l.entry, &text)?;
            let net = |t: &String| {
                t.contains("://") || matches!(t.as_str(), "latest" | "lts") || t.starts_with("lts-")
            };
            let msg = tf("mise.err.network_node_version", &[("path", &es)]);
            ok_or(!reqs.iter().any(net), &msg)?;
            parsed.push((l, canon, id, reqs));
        }
        let val = self.json(&["ls", "--current", "--json", "node"])?;
        let mut cur = Vec::new();
        for r in val
            .as_array()
            .ok_or_else(|| err(t("mise.err.active_source_format")))?
        {
            let sp = r["source"]["path"].as_str();
            let p = sp.ok_or_else(|| err(t("mise.err.active_source_format")))?;
            let rv = r["requested_version"].as_str().unwrap_or("").to_owned();
            cur.push((canon_or(p.into()), rv));
        }
        let mut requests = Vec::new();
        for (l, canon, id, reqs) in &parsed {
            let is_n = |t: &String| matches!(t.as_str(), "node" | "core:node" | "nodejs");
            if !l.tools.iter().any(is_n) {
                continue;
            }
            let (class, blk) = self.classify(l, canon, &cs);
            let edit = matches!(class, Class::Project | Class::Global);
            let (scope, mut seen) = (d(&l.entry), HashSet::new());
            for lit in reqs.iter().filter(|x| seen.insert(*x)) {
                let dup = edit && reqs.iter().filter(|o| *o == lit).count() != 1;
                let key = ObjectKey::new("mise", &format!("node@{lit}"), &scope);
                let eff = cur.iter().any(|(p, a)| p == canon && a == lit);
                let wb = blk.or_else(|| dup.then(|| t("mise.note.dup_request")));
                let (li, ca) = (lit.clone(), canon.clone());
                requests.push(Request(key, li, class, eff, ca, *id, wb));
            }
        }
        let (p, n, ins) = (
            self.3.clone(),
            self.1.clone(),
            self.installed_without_config(),
        );
        Ok(World(p, n, requests, ins))
    }
    fn classify(&self, l: &Listed, canon: &Path, cs: &[PathBuf]) -> (Class, Option<&'static str>) {
        if l.override_flag {
            return (Class::Override, None);
        }
        if is_system(&l.entry) || is_system(canon) {
            return (Class::System, Some(t("mise.note.no_remove")));
        }
        let cdir = xdg_dir("MISE_CONFIG_DIR", "XDG_CONFIG_HOME", ".config");
        let gfile = ep("MISE_GLOBAL_CONFIG_FILE").map(canon_or);
        let in_cfg = |p: &Path| {
            cdir.as_deref().is_some_and(|c| p.starts_with(c)) || gfile.as_deref() == Some(p)
        };
        if in_cfg(&l.entry) || in_cfg(canon) {
            let bad = !is_toml(&l.entry) || !is_toml(canon) || (l.entry != canon && !in_cfg(canon));
            return (Class::Global, bad.then(|| t("mise.note.no_remove")));
        }
        let fname = l.entry.file_name().and_then(OsStr::to_str);
        if matches!(fname, Some(".tool-versions" | ".node-version" | ".nvmrc")) {
            return (Class::VersionFile, None);
        }
        if let Some(p) = &self.3 {
            let mut parents = p.ancestors().take_while(|a| !cs.iter().any(|c| c == a));
            if parents.any(|a| l.entry.starts_with(a) && canon.starts_with(a)) {
                let blk = (l.entry != canon).then(|| t("mise.note.symlink_mismatch"));
                return (Class::Project, blk);
            }
        }
        (Class::Unknown, None)
    }
    pub(crate) fn recheck(&self, p: &NodePlan) -> Res<()> {
        if let Some(id) = p.4 {
            let hit = |r: &Request| r.4 == p.2 && r.1 == p.3 && r.5 == id && r.note().is_empty();
            let ok = self.discover()?.2.iter().any(hit) && file_id(&p.2) == Some(id);
            return ok_or(ok, t("mise.err.source_changed"));
        }
        let rows = self.installed_node_checked()?;
        let mut it = rows.iter().filter(|i| i.installed && i.version == p.3);
        let ok = matches!((it.next(), it.next()), (Some(i), None) if i.canonical == p.2);
        ok_or(ok, t("mise.err.install_changed"))
    }
    pub(crate) fn read_removed(&self, p: &NodePlan) -> Res<bool> {
        if p.4.is_some() {
            return match fs::read_to_string(&p.2) {
                Ok(t) => Ok(!node_requests(&p.2, &p.2, &t)?.iter().any(|r| r == &p.3)),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(true),
                Err(e) => Err(unverified(tf(
                    "mise.err.read_file",
                    &[("path", &d(&p.2)), ("err", &e.to_string())],
                ))),
            };
        }
        match fs::symlink_metadata(&p.2) {
            Ok(_) => return Ok(false),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(unverified(tf(
                    "mise.err.read_file",
                    &[("path", &d(&p.2)), ("err", &e.to_string())],
                )));
            }
        }
        let (exp, rows) = (canon_or(p.2.clone()), self.installed_node_checked()?);
        Ok(!rows
            .iter()
            .any(|i| i.installed && i.version == p.3 && i.canonical == exp))
    }
    pub(crate) fn installed_node_checked(&self) -> Res<Vec<Install>> {
        let dir = self.4.join("installs/node");
        let rerr = |p: &Path, e: &io::Error| {
            unverified(tf(
                "mise.err.read_file",
                &[("path", &d(p)), ("err", &e.to_string())],
            ))
        };
        let entries = match fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(rerr(&dir, &e)),
        };
        let mut rows = Vec::new();
        for entry in entries {
            let e = entry.map_err(|e| rerr(&dir, &e))?;
            let p = e.path();
            let meta = p.symlink_metadata().map_err(|err| rerr(&p, &err))?;
            if meta.is_dir()
                && let Ok(version) = e.file_name().into_string()
                && valid_version(&version)
            {
                let canonical = canon_or(p);
                let key = ObjectKey::new("mise", &format!("node@{version}"), &d(&canonical));
                rows.push(Install {
                    key,
                    version,
                    canonical,
                    installed: true,
                });
            }
        }
        rows.sort_by(|a, b| a.version.cmp(&b.version));
        Ok(rows)
    }
    pub(crate) fn installed_without_config(&self) -> Vec<Install> {
        self.installed_node_checked().unwrap_or_default()
    }
    fn config_ls(&self) -> Res<Vec<Listed>> {
        let val = self.json(&["config", "ls", "--json"])?;
        let rows: Vec<Listed> =
            serde_json::from_value(val).map_err(|_| err(t("mise.err.source_unverified")))?;
        let all_abs = rows.iter().all(|r| r.entry.is_absolute());
        verified(all_abs, t("mise.err.source_not_abs"))?;
        Ok(rows)
    }
    pub(super) fn json(&self, args: &[&str]) -> Res<serde_json::Value> {
        let mut cmd = Command::new(&self.2);
        let cd = self.3.as_deref().unwrap_or(&self.1);
        cmd.args(["--no-env", "--no-hooks", "--cd"]).arg(cd);
        cmd.args(args).stdin(Stdio::null());
        cmd.envs([("MISE_SAFE", "1"), ("MISE_OFFLINE", "1"), ("NO_COLOR", "1")]);
        if env::var_os("MISE_DISABLE_BACKENDS").is_none() {
            cmd.env("MISE_DISABLE_BACKENDS", "asdf,vfox");
        }
        if self.3.is_none() {
            cmd.env("MISE_CEILING_PATHS", &self.0);
        }
        let nf = io::ErrorKind::NotFound;
        let out = cmd.output().map_err(|e| {
            if e.kind() == nf {
                MiseError::NotFound
            } else {
                MiseError::Start(e)
            }
        })?;
        let se = String::from_utf8_lossy(&out.stderr);
        if !out.status.success() || se.contains("ERROR") || se.contains("not trusted") {
            return Err(MiseError::Native(out));
        }
        let raw = String::from_utf8_lossy(&out.stdout);
        util::parse_json_strict(raw.trim()).map_err(|_| unverified(t("mise.err.incomplete_json")))
    }
}
pub(super) fn is_system(path: &Path) -> bool {
    let sdir = canon_or(ep("MISE_SYSTEM_CONFIG_DIR").unwrap_or_else(|| "/etc/mise".into()));
    let sfile = ep("MISE_SYSTEM_CONFIG_FILE").map(canon_or);
    let hit = |p: &Path| p.starts_with(&sdir) || sfile.as_deref() == Some(p);
    hit(path) || hit(&canon_or(path.to_path_buf()))
}
pub(crate) fn unuse_plan(cd: &Path, req: &Request) -> Res<NodePlan> {
    let msg = tf(
        "mise.err.cannot_unuse",
        &[("note", req.note()), ("path", &req.4.display().to_string())],
    );
    ok_or(req.note().is_empty(), &msg)?;
    let (cds, cs, n) = (d(cd), d(&req.4), format!("node@{}", req.1));
    let args = ["--cd", &cds, "unuse", "--no-prune", "--path", &cs, &n].map(String::from);
    let (c, l) = (req.4.clone(), req.1.clone());
    Ok(NodePlan(cd.into(), args.into(), c, l, Some(req.5)))
}
pub(crate) fn uninstall_plan(cd: &Path, i: &Install, all: &[Install]) -> Res<NodePlan> {
    ok_or(i.installed, t("mise.err.not_installed"))?;
    let hit = |x: &&Install| x.installed && x.version == i.version;
    let cnt = all.iter().filter(hit).count();
    ok_or(cnt == 1, t("mise.err.multi_install_paths"))?;
    let (cds, n) = (d(cd), format!("node@{}", i.version));
    let args = ["--cd", &cds, "uninstall", &n].map(String::from);
    let (c, v) = (i.canonical.clone(), i.version.clone());
    Ok(NodePlan(cd.into(), args.into(), c, v, None))
}
pub(crate) fn dynamic_reason(text: &str) -> Option<&'static str> {
    fn scan(v: &Tv) -> Option<&'static str> {
        match v {
            Tv::Table(m) => m.iter().find_map(|(k, x)| match k.as_str() {
                "venv" => Some(t("mise.dynamic.venv")),
                "file" | "source" | "path" => Some(t("mise.dynamic.include")),
                _ => scan(x),
            }),
            Tv::Array(a) => a.iter().find_map(scan),
            _ => None,
        }
    }
    if text.contains("{{") || text.contains("{%") {
        return Some(t("mise.dynamic.template"));
    }
    let Ok(Tv::Table(root)) = toml::from_str::<Tv>(text) else {
        if ["_.file", "_.source", "_.path"]
            .iter()
            .any(|k| text.contains(k))
        {
            return Some(t("mise.dynamic.include"));
        }
        return text.contains("venv").then(|| t("mise.dynamic.venv"));
    };
    if root.contains_key("hooks") {
        return Some(t("mise.dynamic.hooks"));
    }
    let env_u = || root.get("env")?.get("_").and_then(scan);
    root.get("_").and_then(scan).or_else(env_u)
}
pub(crate) fn unique_dir(prefix: &str) -> Res<PathBuf> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let root = env::temp_dir().join(format!("{prefix}.{}-{id}", std::process::id()));
    fs::create_dir_all(&root)
        .map_err(|e| err(tf("mise.err.create_temp_dir", &[("err", &e.to_string())])))?;
    Ok(root)
}
pub(crate) fn node_requests(canon: &Path, disp: &Path, text: &str) -> Res<Vec<String>> {
    let mut out = Vec::new();
    if !is_toml(canon) {
        if disp.file_name().and_then(OsStr::to_str) == Some(".tool-versions") {
            for l in text.lines() {
                let mut ps = l.split('#').next().unwrap_or("").split_whitespace();
                if matches!(ps.next(), Some("node" | "nodejs")) {
                    out.extend(ps.map(str::to_owned));
                }
            }
        } else {
            let mut it = text.lines().map(str::trim);
            let f = it.find(|l| !l.is_empty() && !l.starts_with('#'));
            out.extend(f.map(str::to_owned));
        }
        return Ok(out);
    }
    let bad = || unverified(tf("mise.err.parse_file", &[("path", &d(disp))]));
    let val: Tv = toml::from_str(text).map_err(|_| bad())?;
    let Some(tools) = val.get("tools").and_then(Tv::as_table) else {
        return Ok(out);
    };
    let bad_c = |c: char| c.is_whitespace() || c.is_control() || "{}=\"'".contains(c);
    for k in ["node", "core:node", "nodejs"] {
        let vs: &[Tv] = match tools.get(k) {
            None => continue,
            Some(Tv::Array(a)) => a,
            Some(v) => std::slice::from_ref(v),
        };
        for v in vs {
            let ok = |s: &&str| !s.is_empty() && !s.chars().any(bad_c);
            let s = v.as_str().map(str::trim).filter(ok).ok_or_else(bad)?;
            out.push(s.to_owned());
        }
    }
    Ok(out)
}
fn ceilings() -> Res<Vec<PathBuf>> {
    let raw = env::var_os("MISE_CEILING_PATHS").unwrap_or_default();
    let cs: Vec<_> = env::split_paths(&raw)
        .filter(|p| !p.as_os_str().is_empty())
        .collect();
    let ok = cs.iter().all(|p| p.is_absolute());
    verified(ok, t("mise.err.relative_ceiling_paths"))?;
    Ok(cs)
}
fn find_mise() -> Res<PathBuf> {
    let miss = || err(t("mise.err.mise_not_found"));
    let path = env::var_os("PATH").ok_or_else(miss)?;
    let one = |dir: PathBuf| {
        let p = dir.join("mise");
        p.is_file().then(|| canon_or(p)).filter(|c| c.is_file())
    };
    env::split_paths(&path).find_map(one).ok_or_else(miss)
}
fn xdg_dir(env_k: &str, xdg_k: &str, sub: &str) -> Option<PathBuf> {
    let base = || ep(xdg_k).or_else(|| ep("HOME").map(|h| h.join(sub)));
    ep(env_k)
        .or_else(|| Some(base()?.join("mise")))
        .map(canon_or)
}
fn read_config(p: &Path) -> Res<String> {
    let read = p.is_file().then(|| fs::read_to_string(p).ok()).flatten();
    read.ok_or_else(|| unverified(tf("mise.err.read_config", &[("path", &d(p))])))
}
fn valid_version(v: &str) -> bool {
    let ok = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+');
    v.as_bytes().first().is_some_and(u8::is_ascii_digit) && v.bytes().all(ok)
}
fn is_toml(p: &Path) -> bool {
    p.extension().is_some_and(|e| e == "toml")
}
fn file_id(p: &Path) -> Option<FileId> {
    fs::metadata(p).ok().map(|m| (m.dev(), m.ino()))
}
