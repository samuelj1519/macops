//! mise adapter: read-only queries invoke native mise or read its data directory directly; writes verify before execution.
use crate::i18n::{t, tf1};
use crate::object::ObjectKey;
use crate::util::{self, canon_or, disp as d, env_path as ep};
use serde::Deserialize;
use std::cell::RefCell;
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
    Refused(String),
    Native(Output),
    NotFound,
    Start(io::Error),
}
fn err(m: impl Into<String>) -> MiseError {
    MiseError::Text(m.into())
}
fn unverified(r: impl std::fmt::Display) -> MiseError {
    err(tf1("mise.err.unverified", "reason", &r.to_string()))
}
pub(super) fn read_file_msg(p: &Path, e: &io::Error) -> String {
    crate::i18n::tf2("mise.err.read_file", "path", &d(p), "err", &e.to_string())
}
fn rb_err(r: &str) -> MiseError {
    err(tf1("mise.err.readback_unverified", "reason", r))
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
        t([
            "mise.class.project",
            "mise.class.global",
            "mise.class.system",
            "mise.class.override",
            "mise.class.version_file",
            "mise.class.unknown",
        ][self as usize])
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
    pub(crate) Option<String>,
);
impl World {
    pub(crate) fn empty() -> Self {
        Self(None, "/".into(), vec![], vec![], None)
    }
    pub(crate) fn cd_for(&self, c: Class) -> Option<PathBuf> {
        match c {
            Class::Project => self.0.clone(),
            _ => Some(self.1.clone()),
        }
    }
}
pub(crate) struct NodePlan(
    pub(crate) PathBuf,
    pub(crate) Vec<String>,
    PathBuf,
    String,
    Option<Request>,
    RefCell<Vec<String>>,
);
#[derive(Deserialize)]
struct Listed {
    #[serde(rename = "path")]
    entry: PathBuf,
    tools: Vec<String>,
    #[serde(rename = "override")]
    override_flag: bool,
}
impl Listed {
    fn requests(&self, canon: &Path) -> Res<(Vec<String>, bool)> {
        let text = read_config(canon)?;
        let path = d(&self.entry);
        if let Some(r) = dynamic_reason(&text) {
            return Err(err(crate::i18n::tf2(
                "mise.err.dynamic_config",
                "reason",
                r,
                "path",
                &path,
            )));
        }
        let result = node_requests_meta(canon, &self.entry, &text)?;
        for v in &result.0 {
            if v.contains("://") || matches!(v.as_str(), "latest" | "lts") || v.starts_with("lts-")
            {
                return Err(err(tf1("mise.err.network_node_version", "path", &path)));
            }
        }
        Ok(result)
    }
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
        fs::canonicalize(p)
            .ok()
            .filter(|x| x.is_dir())
            .ok_or_else(|| err(tf1("mise.err.invalid_dir", "path", &d(p))))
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
    let mk_e = |e: io::Error| err(tf1("mise.err.create_neutral_dir", "err", &e.to_string()));
    fs::create_dir_all(&neutral).map_err(mk_e)?;
    Ok(Session(
        ceiling,
        neutral,
        mise,
        proj.map(Path::to_path_buf),
        data_dir,
    ))
}
impl Session {
    pub(crate) fn discover(&self) -> Res<World> {
        let cs = ceilings()?;
        let base = if self.3.is_some() {
            self.config_ls_at(&self.1, true)?
        } else {
            vec![]
        };
        let listed = self.config_ls()?;
        // Reject dynamic inputs before evaluating current versions. Read the
        // selected declarations again after the last external query.
        for l in &listed {
            l.requests(&l.entry.canonicalize().map_err(unverified)?)?;
        }
        let val = self.json(&["ls", "--current", "--json", "node"])?;
        let bad_f = || err(t("mise.err.active_source_format"));
        let mut cur = Vec::new();
        for r in val.as_array().ok_or_else(bad_f)? {
            let p = r["source"]["path"].as_str().ok_or_else(bad_f)?;
            let rv = r["requested_version"].as_str().unwrap_or("").to_owned();
            cur.push((canon_or(p.into()), rv));
        }
        let mut requests = Vec::new();
        let cdir = xdg_dir("MISE_CONFIG_DIR", "XDG_CONFIG_HOME", ".config");
        let global = ep("MISE_GLOBAL_CONFIG_FILE");
        let in_cfg = |p: &Path| {
            cdir.as_ref().is_some_and(|c| p.starts_with(c)) || global.as_deref() == Some(p)
        };
        for row in &listed {
            if !row
                .tools
                .iter()
                .any(|s| matches!(s.as_str(), "node" | "core:node" | "nodejs"))
            {
                continue;
            }
            let id = file_id(&row.entry).ok_or_else(|| unverified(d(&row.entry)))?;
            // mise may deduplicate a global link using the project spelling.
            let origin = base.iter().find(|g| {
                (in_cfg(&g.entry) || g.override_flag || is_system(&g.entry))
                    && file_id(&g.entry) == Some(id)
            });
            let l = origin.unwrap_or(row);
            let canon = l.entry.canonicalize().map_err(unverified)?;
            let (reqs, multi_alias) = l.requests(&canon)?;
            let global = origin.is_some() || self.3.is_none() && in_cfg(&l.entry);
            let (class, blk) = self.classify(l, &canon, &cs, global, in_cfg(&canon));
            let edit = matches!(class, Class::Project | Class::Global);
            let (scope, mut seen) = (d(&l.entry), HashSet::new());
            for lit in reqs.iter().filter(|x| seen.insert(*x)) {
                let dup = edit && reqs.iter().filter(|o| *o == lit).count() != 1;
                let key = ObjectKey::new("mise", &format!("node@{lit}"), &scope);
                let eff = cur.iter().any(|(p, a)| p == &canon && a == lit);
                let wb = blk
                    .or_else(|| (edit && multi_alias).then(|| t("mise.note.no_remove")))
                    .or_else(|| dup.then(|| t("mise.note.dup_request")));
                requests.push(Request(key, lit.clone(), class, eff, canon.clone(), id, wb));
            }
        }
        let (ins, ins_err) = match self.installed_node_checked() {
            Ok(v) => (v, None),
            Err(e) => (Vec::new(), Some(claude::reason(&e))),
        };
        Ok(World(
            self.3.clone(),
            self.1.clone(),
            requests,
            ins,
            ins_err,
        ))
    }
    fn classify(
        &self,
        l: &Listed,
        canon: &Path,
        cs: &[PathBuf],
        global: bool,
        target_global: bool,
    ) -> (Class, Option<&'static str>) {
        if l.override_flag {
            return (Class::Override, None);
        }
        if is_system(&l.entry) || is_system(canon) {
            return (Class::System, Some(t("mise.note.no_remove")));
        }
        if global {
            let bad = !is_toml(&l.entry) || !is_toml(canon) || !target_global;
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
        if let Some(req) = &p.4 {
            let rows = self.discover()?.2;
            let same = |r: &&Request| r.0 == req.0 && r.2 == req.2 && r.4 == req.4 && r.5 == req.5;
            let mut hits = rows.iter().filter(same);
            let ok = hits.next().is_some_and(|r| r.note().is_empty()) && hits.next().is_none();
            ok_or(ok, t("mise.err.source_changed"))?;
            let siblings = rows.into_iter().filter(|r| r.4 == p.2 && r.1 != p.3);
            p.5.replace(siblings.map(|r| r.1).collect());
            return Ok(());
        }
        let rows = self.installed_node_checked()?;
        let mut it = rows.iter().filter(|i| i.installed && i.version == p.3);
        let ok = matches!((it.next(), it.next()), (Some(i), None) if i.canonical == p.2);
        ok_or(ok, t("mise.err.install_changed"))
    }
    pub(crate) fn read_removed(&self, p: &NodePlan) -> Res<bool> {
        if p.4.is_some() {
            let after = match fs::read_to_string(&p.2) {
                Ok(txt) => node_requests(&p.2, &p.2, &txt)?,
                Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
                Err(e) => return Err(rb_err(&read_file_msg(&p.2, &e))),
            };
            if !p.5.borrow().iter().all(|s| after.contains(s)) {
                return Err(rb_err(t("mise.err.source_changed")));
            }
            return Ok(!after.iter().any(|r| r == &p.3));
        }
        match fs::symlink_metadata(&p.2) {
            Ok(_) => return Ok(false),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(rb_err(&read_file_msg(&p.2, &e))),
        }
        let rows = self
            .installed_node_checked()
            .map_err(|e| rb_err(&claude::reason(&e)))?;
        let exp = canon_or(p.2.clone());
        Ok(!rows
            .iter()
            .any(|i| i.installed && i.version == p.3 && i.canonical == exp))
    }
    pub(crate) fn installed_node_checked(&self) -> Res<Vec<Install>> {
        let dir = self.4.join("installs/node");
        let rd_e = |p: &Path, e: &io::Error| unverified(read_file_msg(p, e));
        let Some(entries) = util::read_dir_checked(&dir).map_err(|e| rd_e(&dir, &e))? else {
            return Ok(Vec::new());
        };
        let root_c = canon_or(dir);
        let mut rows = Vec::new();
        for e in entries {
            let p = e.path();
            let meta = p.symlink_metadata().map_err(|x| rd_e(&p, &x))?;
            let Ok(version) = e.file_name().into_string() else {
                continue;
            };
            if !valid_version(&version) {
                continue;
            }
            let (canonical, installed) = if meta.is_dir() {
                (canon_or(p), true)
            } else if meta.is_symlink() {
                let link = p.read_link().map_err(|x| rd_e(&p, &x))?;
                if root_c.join(link).parent() == Some(&root_c) {
                    continue;
                }
                match p.canonicalize() {
                    Ok(t) if t.is_dir() && !t.starts_with(&root_c) => (t, false),
                    Ok(_) => continue,
                    Err(x) if crate::skill::doctor::is_dangling_err(&x) => continue,
                    Err(x) => return Err(rd_e(&p, &x)),
                }
            } else {
                continue;
            };
            let key = ObjectKey::new("mise", &format!("node@{version}"), &d(&canonical));
            rows.push(Install {
                key,
                version,
                canonical,
                installed,
            });
        }
        rows.sort_by(|a, b| a.version.cmp(&b.version));
        Ok(rows)
    }
    fn config_ls(&self) -> Res<Vec<Listed>> {
        self.config_ls_at(self.3.as_deref().unwrap_or(&self.1), self.3.is_none())
    }
    fn config_ls_at(&self, cd: &Path, ceiling: bool) -> Res<Vec<Listed>> {
        let val = self.json_in(cd, ceiling, &["config", "ls", "--json"])?;
        let rows: Vec<Listed> =
            serde_json::from_value(val).map_err(|_| err(t("mise.err.source_unverified")))?;
        let all_abs = rows.iter().all(|r| r.entry.is_absolute());
        verified(all_abs, t("mise.err.source_not_abs"))?;
        Ok(rows)
    }
    pub(super) fn json(&self, args: &[&str]) -> Res<serde_json::Value> {
        self.json_in(self.3.as_deref().unwrap_or(&self.1), self.3.is_none(), args)
    }
    fn json_in(&self, cd: &Path, ceiling: bool, args: &[&str]) -> Res<serde_json::Value> {
        let mut cmd = Command::new(&self.2);
        cmd.args(["--no-env", "--no-hooks", "--cd"]).arg(cd);
        cmd.args(args).stdin(Stdio::null());
        cmd.envs([("MISE_SAFE", "1"), ("MISE_OFFLINE", "1"), ("NO_COLOR", "1")]);
        if env::var_os("MISE_DISABLE_BACKENDS").is_none() {
            cmd.env("MISE_DISABLE_BACKENDS", "asdf,vfox");
        }
        if ceiling {
            cmd.env("MISE_CEILING_PATHS", &self.0);
        }
        let map_e = |e: io::Error| match e.kind() {
            io::ErrorKind::NotFound => MiseError::NotFound,
            _ => MiseError::Start(e),
        };
        let out = cmd.output().map_err(map_e)?;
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
    if !req.note().is_empty() {
        let p = d(&req.4);
        let m = crate::i18n::tf2("mise.err.cannot_unuse", "note", req.note(), "path", &p);
        return Err(MiseError::Refused(m));
    }
    let (cds, cs, n) = (d(cd), d(&req.4), format!("node@{}", req.1));
    let args = ["--cd", &cds, "unuse", "--no-prune", "--path", &cs, &n].map(String::from);
    Ok(NodePlan(
        cd.into(),
        args.into(),
        req.4.clone(),
        req.1.clone(),
        Some(req.clone()),
        RefCell::default(),
    ))
}
pub(crate) fn uninstall_plan(cd: &Path, i: &Install, all: &[Install]) -> Res<NodePlan> {
    if !i.installed {
        return Err(MiseError::Refused(t("mise.err.not_installed").into()));
    }
    let hit = |x: &&Install| x.installed && x.version == i.version;
    if all.iter().filter(hit).count() != 1 {
        return Err(MiseError::Refused(t("mise.err.multi_install_paths").into()));
    }
    let (cds, n) = (d(cd), format!("node@{}", i.version));
    let args = ["--cd", &cds, "uninstall", &n].map(String::from);
    Ok(NodePlan(
        cd.into(),
        args.into(),
        i.canonical.clone(),
        i.version.clone(),
        None,
        RefCell::default(),
    ))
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
        let inc = ["_.file", "_.source", "_.path"]
            .iter()
            .any(|k| text.contains(k));
        return inc
            .then(|| t("mise.dynamic.include"))
            .or_else(|| text.contains("venv").then(|| t("mise.dynamic.venv")));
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
    let mk_e = |e: io::Error| err(tf1("mise.err.create_temp_dir", "err", &e.to_string()));
    fs::create_dir_all(&root).map_err(mk_e)?;
    Ok(root)
}
pub(crate) fn node_requests(canon: &Path, disp: &Path, text: &str) -> Res<Vec<String>> {
    node_requests_meta(canon, disp, text).map(|(v, _)| v)
}
fn node_requests_meta(canon: &Path, disp: &Path, text: &str) -> Res<(Vec<String>, bool)> {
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
        return Ok((out, false));
    }
    let bad = || unverified(tf1("mise.err.parse_file", "path", &d(disp)));
    let val: Tv = toml::from_str(text).map_err(|_| bad())?;
    let Some(tools) = val.get("tools").and_then(Tv::as_table) else {
        return Ok((out, false));
    };
    let bad_c = |c: char| c.is_whitespace() || c.is_control() || "{}=\"'".contains(c);
    let mut keys_seen = 0u8;
    for k in ["node", "core:node", "nodejs"] {
        let vs: &[Tv] = match tools.get(k) {
            None => continue,
            Some(Tv::Array(a)) => a,
            Some(v) => std::slice::from_ref(v),
        };
        keys_seen += 1;
        for v in vs {
            let ok = |s: &&str| !s.is_empty() && !s.chars().any(bad_c);
            let s = v.as_str().map(str::trim).filter(ok).ok_or_else(bad)?;
            out.push(s.to_owned());
        }
    }
    Ok((out, keys_seen > 1))
}
fn ceilings() -> Res<Vec<PathBuf>> {
    let raw = env::var_os("MISE_CEILING_PATHS").unwrap_or_default();
    let cs: Vec<_> = env::split_paths(&raw)
        .filter(|p| !p.as_os_str().is_empty())
        .collect();
    verified(
        cs.iter().all(|p| p.is_absolute()),
        t("mise.err.relative_ceiling_paths"),
    )?;
    Ok(cs)
}
fn find_mise() -> Res<PathBuf> {
    let path = env::var_os("PATH").ok_or(MiseError::NotFound)?;
    let one = |dir: PathBuf| {
        let p = dir.join("mise");
        p.is_file().then(|| canon_or(p)).filter(|c| c.is_file())
    };
    env::split_paths(&path)
        .find_map(one)
        .ok_or(MiseError::NotFound)
}
fn xdg_dir(env_k: &str, xdg_k: &str, sub: &str) -> Option<PathBuf> {
    let base = || ep(xdg_k).or_else(|| ep("HOME").map(|h| h.join(sub)));
    ep(env_k)
        .or_else(|| Some(base()?.join("mise")))
        .map(canon_or)
}
fn read_config(p: &Path) -> Res<String> {
    let read = p.is_file().then(|| fs::read_to_string(p).ok()).flatten();
    read.ok_or_else(|| unverified(tf1("mise.err.read_config", "path", &d(p))))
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
