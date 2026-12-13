//! mise adapter: read-only queries invoke native mise or read its data directory directly; writes verify before execution.
use crate::dispatch::ReadbackOutcome;
use crate::i18n::{pick, t, tf1, tf2};
use crate::object::ObjectKey;
use crate::util::{self, canon_or, disp as d, env_path as ep};
use source::Listed;
mod source;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{env, ffi::OsStr, fs, io};
use toml::Value as Tv;
pub(crate) mod agents;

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
pub(crate) struct Request {
    pub(crate) key: ObjectKey,
    pub(crate) literal: String,
    pub(crate) class: Class,
    pub(crate) active: bool,
    pub(crate) canonical: PathBuf,
    file_id: FileId,
    pub(crate) blocked: Option<&'static str>,
    count: usize,
}
impl Request {
    pub(crate) fn note(&self) -> &str {
        self.blocked.unwrap_or_else(|| self.class.note())
    }

    fn same_source(&self, other: &Self) -> bool {
        self.key == other.key
            && self.class == other.class
            && self.canonical == other.canonical
            && self.file_id == other.file_id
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
pub(crate) struct World {
    pub(crate) project: Option<PathBuf>,
    pub(crate) neutral: PathBuf,
    pub(crate) requests: Vec<Request>,
    pub(crate) installs: Vec<Install>,
    pub(crate) notice: Option<String>,
}
impl World {
    pub(crate) fn empty() -> Self {
        Self {
            project: None,
            neutral: "/".into(),
            requests: Vec::new(),
            installs: Vec::new(),
            notice: None,
        }
    }
    pub(crate) fn directory(&self) -> &Path {
        self.project.as_deref().unwrap_or(&self.neutral)
    }
    pub(crate) fn cd_for(&self, c: Class) -> Option<&Path> {
        match c {
            Class::Project => self.project.as_deref(),
            _ => Some(&self.neutral),
        }
    }
}
pub(crate) struct NodePlan<'a> {
    pub(crate) directory: PathBuf,
    action: Vec<String>,
    target: NodeTarget<'a>,
}
impl NodePlan<'_> {
    pub(crate) fn command_line(&self) -> String {
        util::command_line(Path::new("mise"), &self.action)
    }
    pub(crate) fn argv(&self) -> Vec<String> {
        let mut args = vec!["--cd".to_owned(), d(&self.directory)];
        args.extend_from_slice(&self.action);
        args
    }
}
enum NodeTarget<'a> {
    Unuse {
        request: &'a Request,
        neighbors: RefCell<Vec<(String, usize)>>,
    },
    Uninstall(&'a Install),
}

pub(crate) struct Session {
    ceiling: PathBuf,
    neutral: PathBuf,
    mise: PathBuf,
    project: Option<PathBuf>,
    data_dir: PathBuf,
}
impl Drop for Session {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.ceiling);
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
fn data_dir() -> Res<PathBuf> {
    xdg_dir("MISE_DATA_DIR", "XDG_DATA_HOME", ".local/share")
        .ok_or_else(|| err(t("mise.err.no_data_dir")))
}
pub(crate) fn open(proj: Option<&Path>) -> Res<Session> {
    let mise = find_mise()?;
    let data_dir = data_dir()?;
    let ceiling = unique_dir("macops-mise-query")?;
    let neutral = ceiling.join("dir");
    let mk_e = |e: io::Error| err(tf1("mise.err.create_neutral_dir", "err", &e.to_string()));
    fs::create_dir_all(&neutral).map_err(mk_e)?;
    Ok(Session {
        ceiling,
        neutral,
        mise,
        project: proj.map(Path::to_path_buf),
        data_dir,
    })
}
impl Session {
    pub(crate) fn discover(&self) -> Res<World> {
        let cs = ceilings()?;
        let base = if self.project.is_some() {
            self.config_ls_at(&self.neutral, true)?
        } else {
            vec![]
        };
        let listed = self.config_ls()?;
        // Reject dynamic inputs before evaluating current versions. Only parse Node
        // requests for configs that actually declare Node so unrelated Python configs
        // cannot invalidate verified Node declarations.
        for l in &listed {
            let canon = l.entry.canonicalize().map_err(unverified)?;
            if l.declares_node() {
                l.requests(&canon)?;
            } else {
                l.check_dynamic(&canon)?;
            }
        }
        let val = self.json(&["ls", "--current", "--json", "node"])?;
        let bad_f = || err(t("mise.err.active_source_format"));
        let mut cur = HashMap::<PathBuf, HashSet<&str>>::new();
        for r in val.as_array().ok_or_else(bad_f)? {
            let src = &r["source"];
            if let Some(p) = src["path"].as_str() {
                let rv = r["requested_version"].as_str().unwrap_or("");
                cur.entry(canon_or(p.into())).or_default().insert(rv);
            } else if !matches!(src["type"].as_str(), Some("env" | "cli")) {
                return Err(bad_f());
            }
        }
        let mut requests = Vec::new();
        let cdir = xdg_dir("MISE_CONFIG_DIR", "XDG_CONFIG_HOME", ".config");
        let explicit = ep("MISE_GLOBAL_CONFIG_FILE");
        let norm_entry = |p: &Path| {
            p.parent().zip(p.file_name()).map_or_else(
                || canon_or(p.to_path_buf()),
                |(dir, f)| canon_or(dir.into()).join(f),
            )
        };
        let explicit_norm = explicit.as_deref().map(norm_entry);
        let global_path = explicit
            .clone()
            .or_else(|| Some(cdir.as_ref()?.join("config.toml")));
        let in_cfg = |p: &Path| {
            let parent = p.parent().map(|dir| canon_or(dir.into()));
            parent
                .zip(cdir.as_ref())
                .is_some_and(|(dir, c)| dir.starts_with(c))
                || explicit.as_deref() == Some(p)
                || explicit_norm.as_deref() == Some(norm_entry(p).as_path())
        };
        for row in &listed {
            if !row.declares_node() {
                continue;
            }
            let id = file_id(&row.entry).ok_or_else(|| unverified(d(&row.entry)))?;
            // mise may deduplicate a global link using the project spelling.
            let origin = base.iter().find(|g| {
                (row.entry != g.entry || in_cfg(&g.entry) || g.override_flag || is_system(&g.entry))
                    && file_id(&g.entry) == Some(id)
            });
            let l = origin.unwrap_or(row);
            let canon = l.entry.canonicalize().map_err(unverified)?;
            let (reqs, multi_alias) = l.requests(&canon)?;
            let global = origin.is_some() || self.project.is_none() && in_cfg(&l.entry);
            let late_global = global_path.as_deref().and_then(file_id) == Some(id);
            let (class, blk) = self.classify(l, &canon, &cs, global, in_cfg(&canon), late_global);
            let edit = matches!(class, Class::Project | Class::Global);
            let (scope, active) = (d(&l.entry), cur.get(&canon));
            let mut counts = request_counts(&reqs);
            for lit in &reqs {
                let Some(count) = counts.remove(lit.as_str()) else {
                    continue;
                };
                let dup = edit && count > 1;
                let key = ObjectKey::new("mise", &format!("node@{lit}"), &scope);
                let eff = active.is_some_and(|a| a.contains(lit.as_str()));
                let wb = blk
                    .or_else(|| (edit && multi_alias).then(|| t("mise.note.no_remove")))
                    .or_else(|| dup.then(|| t("mise.note.dup_request")));
                requests.push(Request {
                    key,
                    literal: lit.clone(),
                    class,
                    active: eff,
                    canonical: canon.clone(),
                    file_id: id,
                    blocked: wb,
                    count,
                });
            }
        }
        let (installs, notice) = match self.installed_node_checked() {
            Ok(v) => (v, None),
            Err(e) => (Vec::new(), Some(reason(&e))),
        };
        Ok(World {
            project: self.project.clone(),
            neutral: self.neutral.clone(),
            requests,
            installs,
            notice,
        })
    }
    pub(crate) fn recheck(&self, plan: &NodePlan<'_>) -> Res<()> {
        match &plan.target {
            NodeTarget::Unuse { request, neighbors } => {
                let rows = self.discover()?.requests;
                let mut hits = rows.iter().filter(|row| row.same_source(request));
                let ok = hits.next().is_some_and(|r| r.note().is_empty()) && hits.next().is_none();
                ok_or(ok, t("mise.err.source_changed"))?;
                let others = rows
                    .into_iter()
                    .filter(|r| r.canonical == request.canonical && r.literal != request.literal);
                neighbors.replace(others.map(|r| (r.literal, r.count)).collect());
                Ok(())
            }
            NodeTarget::Uninstall(target) => {
                let rows = self.installed_node_checked()?;
                let ok = unique_install(&rows, &target.version)
                    .is_some_and(|i| i.canonical == target.canonical);
                ok_or(ok, t("mise.err.install_changed"))
            }
        }
    }

    pub(crate) fn read_outcome(&self, plan: &NodePlan<'_>) -> ReadbackOutcome {
        match &plan.target {
            NodeTarget::Unuse { request, neighbors } => {
                let path = &request.canonical;
                let after = match fs::read_to_string(path) {
                    Ok(txt) => match node_requests(path, path, &txt) {
                        Ok(v) => v,
                        Err(e) => return ReadbackOutcome::Unverified(reason(&e)),
                    },
                    Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
                    Err(e) => {
                        return ReadbackOutcome::Unverified(reason(&rb_err(&read_file_msg(
                            path, &e,
                        ))));
                    }
                };
                let remaining = request_counts(&after);
                let reduced: Vec<String> = neighbors
                    .borrow()
                    .iter()
                    .filter_map(|(s, n)| {
                        let got = remaining.get(s.as_str()).copied().unwrap_or(0);
                        (got < *n).then(|| format!("{s} ({got}/{n})"))
                    })
                    .collect();
                if !reduced.is_empty() {
                    let msg = format!(
                        "{} · {}",
                        t("mise.err.neighbor_changed"),
                        reduced.join(", ")
                    );
                    return ReadbackOutcome::ConfirmedFailure {
                        exit_code: 5,
                        changed: true,
                        facts: msg,
                    };
                }
                let removed = !remaining.contains_key(request.literal.as_str());
                let facts = pick(
                    removed,
                    "app.verify.request_remains",
                    "app.verify.request_removed",
                );
                ReadbackOutcome::Verified {
                    changed: removed,
                    facts: facts.into(),
                }
            }
            NodeTarget::Uninstall(target) => {
                let path = &target.canonical;
                match fs::symlink_metadata(path) {
                    Ok(_) => {
                        return ReadbackOutcome::Verified {
                            changed: false,
                            facts: t("app.verify.install_remains").into(),
                        };
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => {
                        return ReadbackOutcome::Unverified(reason(&rb_err(&read_file_msg(
                            path, &e,
                        ))));
                    }
                }
                let rows = match self.installed_node_checked() {
                    Ok(v) => v,
                    Err(e) => return ReadbackOutcome::Unverified(reason(&rb_err(&reason(&e)))),
                };
                let expected = canon_or(path.clone());
                let removed = !rows
                    .iter()
                    .any(|i| i.installed && i.version == target.version && i.canonical == expected);
                let facts = pick(
                    removed,
                    "app.verify.install_remains",
                    "app.verify.install_removed",
                );
                ReadbackOutcome::Verified {
                    changed: removed,
                    facts: facts.into(),
                }
            }
        }
    }
    pub(crate) fn installed_node_checked(&self) -> Res<Vec<Install>> {
        let dir = self.data_dir.join("installs/node");
        let rd_e = |p: &Path, e: &io::Error| err(read_file_msg(p, e));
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
                    Err(x) if util::is_dangling_err(&x) => continue,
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
        self.config_ls_at(
            self.project.as_deref().unwrap_or(&self.neutral),
            self.project.is_none(),
        )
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
        self.json_in(
            self.project.as_deref().unwrap_or(&self.neutral),
            self.project.is_none(),
            args,
        )
    }
    fn json_in(&self, cd: &Path, ceiling: bool, args: &[&str]) -> Res<serde_json::Value> {
        let mut cmd = Command::new(&self.mise);
        cmd.args(["--no-env", "--no-hooks", "--cd"]).arg(cd);
        cmd.args(args).stdin(Stdio::null());
        cmd.envs([("MISE_SAFE", "1"), ("MISE_OFFLINE", "1"), ("NO_COLOR", "1")]);
        if env::var_os("MISE_DISABLE_BACKENDS").is_none() {
            cmd.env("MISE_DISABLE_BACKENDS", "asdf,vfox");
        }
        if ceiling {
            cmd.env("MISE_CEILING_PATHS", &self.ceiling);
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
pub(crate) fn unuse_plan<'a>(cd: &Path, req: &'a Request) -> Res<NodePlan<'a>> {
    if !req.note().is_empty() {
        let p = d(&req.canonical);
        let m = crate::i18n::tf2("mise.err.cannot_unuse", "note", req.note(), "path", &p);
        return Err(MiseError::Refused(m));
    }
    Ok(NodePlan {
        directory: cd.into(),
        action: vec![
            "unuse".into(),
            "--no-prune".into(),
            "--path".into(),
            d(&req.canonical),
            req.key.id.clone(),
        ],
        target: NodeTarget::Unuse {
            request: req,
            neighbors: RefCell::default(),
        },
    })
}
fn unique_install<'a>(all: &'a [Install], version: &str) -> Option<&'a Install> {
    let mut hits = all.iter().filter(|i| i.installed && i.version == version);
    let first = hits.next()?;
    hits.next().is_none().then_some(first)
}
pub(crate) fn uninstall_plan<'a>(cd: &Path, i: &'a Install, all: &[Install]) -> Res<NodePlan<'a>> {
    if !i.installed {
        return Err(MiseError::Refused(t("mise.err.not_installed").into()));
    }
    if unique_install(all, &i.version).is_none() {
        return Err(MiseError::Refused(t("mise.err.multi_install_paths").into()));
    }
    Ok(NodePlan {
        directory: cd.into(),
        action: vec!["uninstall".into(), i.key.id.clone()],
        target: NodeTarget::Uninstall(i),
    })
}
pub(crate) fn dynamic_reason_in(text: &str, parsed: Option<&Tv>) -> Option<&'static str> {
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
    let Some(Tv::Table(root)) = parsed else {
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
fn request_counts(requests: &[String]) -> HashMap<&str, usize> {
    let mut counts = HashMap::with_capacity(requests.len());
    for lit in requests {
        *counts.entry(lit.as_str()).or_default() += 1;
    }
    counts
}
pub(crate) fn node_requests(canon: &Path, disp: &Path, text: &str) -> Res<Vec<String>> {
    let doc = toml::from_str::<Tv>(text).ok();
    node_requests_meta(canon, disp, text, doc.as_ref()).map(|(v, _)| v)
}
fn node_requests_meta(
    canon: &Path,
    disp: &Path,
    text: &str,
    doc: Option<&Tv>,
) -> Res<(Vec<String>, bool)> {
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
    let bad = || err(tf1("mise.err.parse_file", "path", &d(disp)));
    let val = doc.ok_or_else(bad)?;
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
pub(crate) fn reason(e: &MiseError) -> String {
    match e {
        MiseError::Text(m) | MiseError::Refused(m) => m.clone(),
        MiseError::Native(o) => {
            let (st, se) = (o.status.to_string(), String::from_utf8_lossy(&o.stderr));
            tf2("mise.err.mise_exit", "status", &st, "stderr", se.trim())
        }
        MiseError::NotFound => t("mise.err.mise_not_found").to_owned(),
        MiseError::Start(x) => x.to_string(),
    }
}

pub(crate) fn report_error(error: MiseError) -> io::Result<ExitCode> {
    use crate::terminal::operation::{self as op, stop, stop_code};
    match error {
        MiseError::Text(m) => stop(&m),
        MiseError::Refused(m) => stop_code(4, &m),
        MiseError::NotFound => stop_code(6, t("app.err.mise_not_found")),
        MiseError::Start(e) => stop_code(6, &tf1("app.err.start_failed", "err", &e.to_string())),
        MiseError::Native(out) => {
            op::query_output("mise", &out)?;
            let _ = stop(t("app.err.query_incomplete"));
            Ok(if out.status.success() {
                ExitCode::FAILURE
            } else {
                util::exit_code(out.status)
            })
        }
    }
}
