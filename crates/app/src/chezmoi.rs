//! chezmoi adapter. Queries pass `--color=false` and `--no-pager`; write commands pin `--destination`.

use crate::i18n::{t, tf, tf1};
use crate::{object::ObjectKey, util, util::disp as d};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output};
use std::{collections::HashMap, env, fs, io};

type Res<T> = Result<T, AdapterError>;
const CLEAN: DiffState = DiffState::Known(' ', ' ');
const ATTRS: &str = "encrypted,modify,script,run,dot,private,readonly,executable,empty,exact,create,remove,symlink,literal";

#[derive(Debug)]
pub(crate) enum AdapterError {
    Failed(Output),
    Start(String),
    Text(String),
}
fn err<T>(msg: impl Into<String>) -> Res<T> {
    Err(AdapterError::Text(msg.into()))
}
fn ok_or(ok: bool, msg: &str) -> Res<()> {
    if ok { Ok(()) } else { err(msg) }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DiffState {
    Known(char, char),
    Pending,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    File,
    Dir,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Disk {
    Missing,
    File,
    Dir,
    Unknown,
}
impl DiffState {
    pub(crate) fn label(self) -> String {
        let Self::Known(a, b) = self else {
            return t("chezmoi.diff.pending").into();
        };
        if self == CLEAN {
            return t("chezmoi.diff.clean").into();
        }
        let desc = match (a, b) {
            (' ', 'M') => t("chezmoi.diff.target_modify"),
            ('M', ' ') => t("chezmoi.diff.local_modified"),
            ('M', 'M') => t("chezmoi.diff.both_modified"),
            (' ', 'A') => t("chezmoi.diff.target_add"),
            ('A', ' ') => t("chezmoi.diff.local_added"),
            (' ', 'D') => t("chezmoi.diff.target_delete"),
            ('D', ' ') => t("chezmoi.diff.local_deleted"),
            (' ', 'R') => t("chezmoi.diff.run_script"),
            _ => t("chezmoi.diff.other"),
        };
        format!("{a}{b} · {desc}")
    }
    pub(crate) fn suggests_apply(self) -> bool {
        matches!(self, Self::Known(' ', 'A' | 'D' | 'M'))
    }
    pub(crate) fn code(self) -> String {
        match self {
            Self::Pending => "pending".into(),
            Self::Known(' ', ' ') => "clean".into(),
            Self::Known(a, b) => format!("{a}{b}"),
        }
    }
}
// 0: abs, 1: display, 2: key, 3: state, 4: kind, 5: managed, 6: conflict, 7: linked, 8: disk, 9: source
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry(
    pub(crate) PathBuf,
    pub(crate) String,
    pub(crate) ObjectKey,
    pub(crate) DiffState,
    pub(crate) Kind,
    pub(crate) bool,
    pub(crate) bool,
    pub(crate) bool,
    Disk,
    pub(crate) Option<PathBuf>,
);
impl Entry {
    pub(crate) fn type_known(&self) -> bool {
        self.8 != Disk::Unknown && (self.4 == Kind::Dir || !self.5 || self.9.is_some())
    }
    pub(crate) fn scope(&self) -> &Path {
        Path::new(&self.2.scope)
    }
}
pub(crate) struct Session(PathBuf, PathBuf, bool);
impl Session {
    pub(crate) fn open() -> Res<Self> {
        let home = user_home()?;
        check_config(&home)?;
        let src = PathBuf::from(run_str(None, &["source-path"])?.trim_end_matches('\n'));
        ok_or(
            src.is_absolute() && src.is_dir(),
            t("chezmoi.err.invalid_source"),
        )?;
        let risky = scan_source(&src)?;
        let target = PathBuf::from(run_str(None, &["target-path"])?.trim_end_matches('\n'));
        ok_or(target.is_absolute(), t("chezmoi.err.invalid_target"))?;
        Ok(Self(home, lexical(&target), risky))
    }
    pub(crate) fn dest_dir(&self) -> &Path {
        &self.1
    }
    pub(crate) fn dir_file_sources(&self, dir: &Path) -> Res<Vec<(PathBuf, Option<PathBuf>)>> {
        let raw_fs = managed_paths(&self.1, "files", Some(dir))?;
        let mut fs: Vec<_> = raw_fs.into_iter().map(|p| lexical(&p)).collect();
        fs.retain(|p| p != &self.1 && p.starts_with(dir));
        fs.sort();
        fs.dedup();
        if !fs.is_empty() && fs.iter().all(|p| path_ok(p) && !link_inside(&self.1, p)) {
            let strs: Vec<_> = fs.iter().map(|p| d(p)).collect();
            let mut args = vec!["source-path", "--"];
            args.extend(strs.iter().map(String::as_str));
            let raw = run_str(Some(&self.1), &args)?;
            let ls: Vec<_> = raw.lines().collect();
            if ls.len() == fs.len() {
                return Ok(fs
                    .into_iter()
                    .zip(ls)
                    .map(|(p, l)| (p, src_if_file(l)))
                    .collect());
            }
        }
        fs.into_iter()
            .map(|p| Ok((p.clone(), self.src_of(&p)?)))
            .collect()
    }
    fn src_of(&self, p: &Path) -> Res<Option<PathBuf>> {
        if link_inside(&self.1, p) {
            return Ok(None);
        }
        let out = run_str(Some(&self.1), &["source-path", "--", &d(p)])?;
        Ok(src_if_file(&out))
    }
    pub(crate) fn list(&self, with_status: bool) -> Res<Vec<Entry>> {
        let mut out: Vec<Entry> = Vec::new();
        for (inc, kind) in [("files", Kind::File), ("dirs", Kind::Dir)] {
            for raw in managed_paths(&self.1, inc, None)? {
                let p = lexical(&raw);
                if p != self.1 && p.starts_with(&self.1) && !out.iter().any(|e| e.0 == p) {
                    out.push(self.entry(&p, kind, (true, false), None));
                }
            }
        }
        out.sort_by(|a, b| a.2.id.cmp(&b.2.id));
        if with_status && !self.2 && !out.is_empty() && out.iter().all(|e| path_ok(&e.0)) {
            let map = query_status(&self.1, None)?;
            for e in &mut out {
                e.3 = map.get(&e.0).copied().unwrap_or(CLEAN);
            }
        }
        Ok(out)
    }
    pub(crate) fn open_path(&self, raw: &str) -> Res<Vec<Entry>> {
        ok_or(!raw.contains('\0'), t("chezmoi.err.nul_byte"))?;
        let exp = if let Some(r) = raw.strip_prefix("~/") {
            self.0.join(r.trim_start_matches('/'))
        } else if raw == "~" {
            self.0.clone()
        } else if Path::new(raw).is_absolute() {
            PathBuf::from(raw)
        } else {
            self.1.join(raw)
        };
        let path = lexical(&exp);
        let msg = [
            t("chezmoi.err.outside_root"),
            t("chezmoi.err.unscoped_target"),
        ][usize::from(path == self.1)];
        ok_or(path != self.1 && path.starts_with(&self.1), msg)?;
        if raw == "~" || raw.starts_with("~/") || raw.contains('/') {
            let ok = !link_inside(&self.1, &exp) && exp.starts_with(&self.1);
            ok_or(ok, t("chezmoi.err.link_aborted"))?;
            return Ok(vec![self.inspect(&path)?]);
        }
        let mut hits = self.list(false)?;
        hits.retain(|e| Path::new(&e.2.id).file_name().is_some_and(|n| n == raw));
        match hits.as_slice() {
            [] => err(tf("chezmoi.err.no_match", &[("path", raw)])),
            [h] if link_inside(&self.1, &h.0) => err(t("chezmoi.err.link_aborted")),
            [h] => Ok(vec![self.inspect(&h.0)?]),
            _ => Ok(hits),
        }
    }
    pub(crate) fn decorate(&self, e: &Entry) -> Res<Entry> {
        let safe = !e.7 && !link_inside(e.scope(), &e.0);
        ok_or(safe, t("chezmoi.err.link_uncertain"))?;
        let mut out = e.clone();
        out.3 = if out.5 && out.4 == Kind::File && !self.2 && path_ok(&out.0) {
            query_status(out.scope(), Some(&out.0))?
                .get(&out.0)
                .copied()
                .unwrap_or(CLEAN)
        } else {
            DiffState::Pending
        };
        Ok(out)
    }
    pub(crate) fn diff_text(&self, e: &Entry) -> Res<String> {
        let safe = !e.7 && !link_inside(e.scope(), &e.0);
        ok_or(safe, t("chezmoi.err.link_uncertain"))?;
        if self.2 {
            return Ok(String::new());
        }
        let abs = d(&e.0);
        let a = [
            "diff",
            "--exclude=none",
            "--use-builtin-diff",
            "--recursive=false",
            "--",
            &abs,
        ];
        run_str(Some(e.scope()), &a)
    }
    pub(crate) fn desired_file(&self, e: &Entry) -> Res<Vec<u8>> {
        let ok = !self.2 && e.scope() == self.1 && e.5 && e.4 == Kind::File && !e.6;
        ok_or(
            ok && !link_inside(&self.1, &e.0),
            t("chezmoi.err.diff_unavailable"),
        )?;
        run_raw(Some(&self.1), &["cat", "--", &d(&e.0)]).map(|o| o.stdout)
    }
    fn inspect(&self, path: &Path) -> Res<Entry> {
        let fs = managed_paths(&self.1, "files", Some(path))?;
        let ds = managed_paths(&self.1, "dirs", Some(path))?;
        let (ef, ed) = (
            fs.iter().any(|p| lexical(p) == path),
            ds.iter().any(|p| lexical(p) == path),
        );
        let sub = |p: &PathBuf| {
            let l = lexical(p);
            l.starts_with(path) && l != path
        };
        let ch = fs.iter().chain(&ds).any(sub);
        let dd = fs::symlink_metadata(path).is_ok_and(|m| m.is_dir());
        let (kind, managed, conflict) = match (ef, ed || ch, dd) {
            (true, _, true) => (Kind::File, true, true),
            (_, true, _) | (_, _, true) => (Kind::Dir, ed || ch, false),
            _ => (Kind::File, ef, false),
        };
        let source = (ef && !conflict)
            .then(|| self.src_of(path))
            .transpose()?
            .flatten();
        Ok(self.entry(path, kind, (managed, conflict), source))
    }
    fn entry(&self, path: &Path, k: Kind, (mg, cf): (bool, bool), src: Option<PathBuf>) -> Entry {
        let (a, b) = (self.0.clone(), self.1.clone());
        let rel = d(path.strip_prefix(&b).unwrap_or(path));
        let shown = if b == a { format!("~/{rel}") } else { d(path) };
        let disk = match fs::symlink_metadata(path) {
            Ok(md) if md.is_file() => Disk::File,
            Ok(md) if md.is_dir() => Disk::Dir,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Disk::Missing,
            _ => Disk::Unknown,
        };
        let (key, lnk) = (
            ObjectKey::new("chezmoi", &rel, &d(&b)),
            link_inside(&b, path),
        );
        let cfl = cf || (k == Kind::File && disk == Disk::Dir);
        Entry(
            path.into(),
            shown,
            key,
            DiffState::Pending,
            k,
            mg,
            cfl,
            lnk,
            disk,
            src,
        )
    }
}
pub(crate) fn verify_before_write(e: &Entry) -> Res<bool> {
    let s = Session::open()?;
    if s.1 != e.scope() {
        return Ok(false);
    }
    let f = s.inspect(&e.0)?;
    let same = f.4 == e.4 && f.5 == e.5 && !f.6 && !f.7 && f.8 != Disk::Unknown;
    Ok(same && f.8 == e.8 && f.9 == e.9)
}
pub(crate) fn local_file(e: &Entry) -> io::Result<fs::File> {
    if e.4 != Kind::File || e.6 || link_inside(e.scope(), &e.0) {
        return Err(io::Error::other(t("chezmoi.err.open_local_unsafe")));
    }
    let mut opt = fs::OpenOptions::new();
    let flg = nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK;
    let f = opt.read(true).custom_flags(flg).open(&e.0)?;
    f.metadata()?
        .is_file()
        .then_some(f)
        .ok_or_else(|| io::Error::other(t("chezmoi.err.not_regular_file")))
}
pub(crate) fn strict_file_diff(path: &Path) -> Res<(ObjectKey, String)> {
    let (s, c) = (Session::open()?, lexical(path));
    let safe = c == path && c != s.1 && c.starts_with(&s.1) && !link_inside(&s.1, &c) && !s.2;
    ok_or(safe, t("chezmoi.err.strict_diff_unsafe"))?;
    let e = s.inspect(&c)?;
    let ok = e.4 == Kind::File && !e.6 && !e.7 && e.5 && e.9.is_some();
    ok_or(ok, t("chezmoi.err.source_unverified"))?;
    let diff = s.diff_text(&e)?;
    let st = path_ok(&c)
        .then(|| query_status(&s.1, Some(&c)))
        .transpose()?
        .and_then(|m| m.get(&c).copied());
    let aligned = !diff.is_empty() || (path_ok(&c) && st.unwrap_or(CLEAN) == CLEAN);
    ok_or(aligned, t("chezmoi.err.diff_status_mismatch"))?;
    Ok((e.2, diff))
}
pub(crate) fn write_args(verb: &str, dest: &Path, path: &Path) -> Vec<String> {
    let mut a = vec!["--destination".into(), d(dest), verb.into()];
    if verb == "apply" {
        a.extend(["--include=files".into(), "--recursive=false".into()]);
    }
    a.extend(["--".into(), d(path)]);
    a
}
pub(crate) fn preview_line(args: &[String]) -> String {
    util::command_line(Path::new("chezmoi"), args)
}
pub(crate) fn error_reason(e: &AdapterError) -> String {
    match e {
        AdapterError::Failed(o) => {
            let err = String::from_utf8_lossy(&o.stderr);
            tf(
                "chezmoi.err.query_exit",
                &[("status", &o.status.to_string()), ("err", err.trim())],
            )
        }
        AdapterError::Start(m) | AdapterError::Text(m) => m.clone(),
    }
}
pub(crate) fn user_home() -> Res<PathBuf> {
    let raw = env::var("HOME").map_err(|_| AdapterError::Text(t("chezmoi.err.no_home").into()))?;
    let p = PathBuf::from(raw);
    ok_or(p.is_absolute(), t("chezmoi.err.home_not_abs"))?;
    Ok(lexical(&p))
}
fn src_if_file(raw: &str) -> Option<PathBuf> {
    let sp = PathBuf::from(raw.trim_end_matches('\n'));
    fs::symlink_metadata(&sp)
        .is_ok_and(|m| m.is_file())
        .then_some(sp)
}
fn config_dirs(home: &Path) -> Vec<PathBuf> {
    let cfg = util::env_path("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
    let dirs = env::var_os("XDG_CONFIG_DIRS").filter(|v| !v.is_empty());
    let dirs = dirs.unwrap_or_else(|| "/etc/xdg".into());
    let rest = env::split_paths(&dirs).filter(|p| !p.as_os_str().is_empty());
    std::iter::once(cfg).chain(rest).collect()
}
fn has_chezmoi_footprint() -> bool {
    let vars = [
        "CHEZMOI_SOURCE_DIR",
        "CHEZMOI_CONFIG",
        "CHEZMOI_WORKING_TREE",
    ];
    if vars
        .iter()
        .any(|k| env::var_os(k).is_some_and(|v| !v.is_empty()))
    {
        return true;
    }
    let Ok(h) = user_home() else { return true };
    let data = util::env_path("XDG_DATA_HOME").unwrap_or_else(|| h.join(".local/share"));
    let cdirs = config_dirs(&h);
    if cdirs.iter().any(|b| !b.is_absolute()) {
        return true;
    }
    let ex = [
        data.join("chezmoi"),
        h.join(".config/chezmoi"),
        h.join(".local/share/chezmoi"),
    ];
    let mut ps: Vec<_> = cdirs.into_iter().map(|b| b.join("chezmoi")).collect();
    ps.extend(ex);
    ps.iter().any(|p| util::present(p).unwrap_or(true))
}
pub(crate) fn managed_symlinks() -> Result<Option<Vec<PathBuf>>, String> {
    if crate::dispatch::executable("chezmoi", &[]).is_err() {
        let e = t("chezmoi.err.cli_missing_with_footprint").into();
        return (!has_chezmoi_footprint()).then_some(None).ok_or(e);
    }
    let s = Session::open().map_err(|e| error_reason(&e))?;
    let root = util::canon_or(s.1.clone());
    let mut out = Vec::new();
    for inc in ["symlinks", "files"] {
        for raw in managed_paths(&s.1, inc, None).map_err(|e| error_reason(&e))? {
            let p = lexical(&raw);
            if p != s.1 && p.starts_with(&s.1) {
                if let Ok(rel) = p.strip_prefix(&s.1) {
                    out.push(root.join(rel));
                }
                out.push(p);
            }
        }
    }
    Ok(Some(out))
}
pub(crate) fn path_ok(p: &Path) -> bool {
    p.to_str().is_some_and(|n| !n.contains(['\r', '\n']))
}
pub(crate) fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        let back = out.components().next_back();
        match c {
            Component::CurDir => {}
            Component::ParentDir if matches!(back, Some(Component::Normal(_))) => _ = out.pop(),
            Component::ParentDir if matches!(back, Some(Component::RootDir)) => {}
            _ => out.push(c),
        }
    }
    out
}
pub(crate) fn scan_source(root: &Path) -> Res<bool> {
    let fail = |_| AdapterError::Text(t("chezmoi.err.verify_source_dir").into());
    let (mut queue, mut count, mut risky) = (vec![(root.to_path_buf(), false)], 0_usize, false);
    while let Some((dir, tpl)) = queue.pop() {
        for item in fs::read_dir(&dir).map_err(fail)? {
            count += 1;
            let item = item.map_err(fail)?;
            let (path, raw) = (item.path(), item.file_name());
            let meta = fs::symlink_metadata(&path).map_err(fail)?;
            let err_u = || AdapterError::Text(t("chezmoi.err.source_non_utf8").into());
            let name = raw.to_str().ok_or_else(err_u)?;
            if meta.is_dir() && name == ".git" {
                continue;
            }
            let ext = path
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("tmpl"));
            let has_tpl = || !fs::read_to_string(&path).is_ok_and(|t| !t.contains("{{"));
            let dot = (name.starts_with(".chezmoi.") || name.starts_with(".chezmoidata.")) && ext;
            let ign = matches!(name, ".chezmoiignore" | ".chezmoiremove")
                && (!meta.is_file() || has_tpl());
            let c_name = matches!(
                name,
                ".chezmoiignore.tmpl" | ".chezmoiremove.tmpl" | ".chezmoiroot"
            );
            let ok =
                count <= 2_000 && !name.starts_with(".chezmoiexternal") && !c_name && !dot && !ign;
            ok_or(ok, t("chezmoi.err.global_template"))?;
            let mut parts = name.split('_');
            parts.next_back();
            let mut attrs = parts.take_while(|a| ATTRS.split(',').any(|x| x == *a));
            let bad = attrs.any(|a| matches!(a, "encrypted" | "modify" | "script" | "run"));
            if meta.is_symlink() || bad {
                risky = true;
            } else if meta.is_dir() {
                queue.push((path, tpl || name == ".chezmoitemplates"));
            } else if (tpl || ext) && (meta.len() > 65_536 || has_tpl()) {
                risky = true;
            }
        }
    }
    Ok(risky)
}
fn unsafe_toml(v: &toml::Value) -> bool {
    match v {
        toml::Value::Table(m) => m.iter().any(|(k, x)| {
            let k = k.to_ascii_lowercase();
            let dcmd = x
                .get("command")
                .and_then(toml::Value::as_str)
                .is_some_and(|s| !s.is_empty());
            matches!(k.as_str(), "hooks" | "externals" | "textconv")
                || (k == "diff" && dcmd)
                || unsafe_toml(x)
        }),
        toml::Value::Array(a) => a.iter().any(unsafe_toml),
        _ => false,
    }
}
fn check_config(home: &Path) -> Res<()> {
    for base in config_dirs(home) {
        ok_or(base.is_absolute(), t("chezmoi.err.xdg_relative"))?;
        let dir = match fs::canonicalize(base.join("chezmoi")) {
            Ok(p) if p.is_dir() => p,
            Ok(_) => return err(t("chezmoi.err.config_not_dir")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return err(tf1("chezmoi.err.read_config", "err", &e.to_string())),
        };
        let files =
            ["toml", "json", "jsonc", "yaml", "yml"].map(|x| dir.join(format!("chezmoi.{x}")));
        let mut found = files.into_iter().filter(|p| p.symlink_metadata().is_ok());
        let Some(path) = found.next() else { continue };
        ok_or(found.next().is_none(), t("chezmoi.err.multiple_configs"))?;
        let r_err = |e: io::Error| {
            AdapterError::Text(tf1("chezmoi.err.read_config", "err", &e.to_string()))
        };
        let text = fs::read_to_string(&path).map_err(r_err)?;
        let low = text.to_ascii_lowercase();
        let kw = ["hooks", "externals", "textconv"];
        let raw_bad =
            kw.iter().any(|k| low.contains(k)) || (low.contains("diff") && low.contains("command"));
        let bad_t = toml::from_str::<toml::Value>(&text).is_ok_and(|d| unsafe_toml(&d));
        let safe = !(bad_t || raw_bad || low.contains("\\x"));
        ok_or(safe, t("chezmoi.err.unsafe_config"))?;
        return Ok(());
    }
    Ok(())
}
pub(crate) fn link_inside(dest: &Path, path: &Path) -> bool {
    let lnk = |p: &Path| fs::symlink_metadata(p).is_ok_and(|m| m.is_symlink());
    if lnk(dest) {
        return true;
    }
    let Ok(rest) = path.strip_prefix(dest) else {
        return false;
    };
    let mut cur = dest.to_path_buf();
    rest.components().any(|c| {
        cur.push(c);
        lnk(&cur)
    })
}
fn query_status(dest: &Path, path: Option<&Path>) -> Res<HashMap<PathBuf, DiffState>> {
    let tgt = path.map(d);
    let mut args = vec!["status", "--exclude=none", "--path-style=absolute"];
    if let Some(t) = &tgt {
        args.extend(["--recursive=false", "--", t.as_str()]);
    }
    let mut out = HashMap::new();
    for line in run_str(Some(dest), &args)?.lines() {
        let mut cs = line.chars();
        if let (Some(a), Some(b)) = (cs.next(), cs.next())
            && let Some(p) = cs
                .as_str()
                .strip_prefix(' ')
                .map(|s| s.trim_end_matches('\r'))
            && !p.is_empty()
        {
            out.insert(lexical(Path::new(p)), DiffState::Known(a, b));
        }
    }
    Ok(out)
}
fn managed_paths(dest: &Path, inc: &str, path: Option<&Path>) -> Res<Vec<PathBuf>> {
    let (flag, tgt) = (format!("--include={inc}"), path.map(d));
    let mut args = vec![
        "managed",
        &flag,
        "--path-style=absolute",
        "--nul-path-separator",
    ];
    if let Some(t) = &tgt {
        args.extend(["--", t.as_str()]);
    }
    let raw = run_str(Some(dest), &args)?;
    let ls = raw.split('\0').filter(|l| !l.is_empty());
    Ok(ls.map(PathBuf::from).collect())
}
fn run_raw(dest: Option<&Path>, extra: &[&str]) -> Res<Output> {
    let mut cmd = Command::new("chezmoi");
    cmd.args(["--color=false", "--no-pager"]);
    if let Some(dir) = dest {
        cmd.arg("--destination").arg(dir);
    }
    let map_e = |e: io::Error| {
        let m = match e.kind() {
            io::ErrorKind::NotFound => t("chezmoi.err.not_found").into(),
            _ => e.to_string(),
        };
        AdapterError::Start(m)
    };
    let out = cmd.args(extra).output().map_err(map_e)?;
    if !out.status.success() {
        return Err(AdapterError::Failed(out));
    }
    Ok(out)
}
fn run_str(dest: Option<&Path>, extra: &[&str]) -> Res<String> {
    let raw = run_raw(dest, extra)?.stdout;
    String::from_utf8(raw).map_err(|_| AdapterError::Text(t("chezmoi.err.output_non_utf8").into()))
}
