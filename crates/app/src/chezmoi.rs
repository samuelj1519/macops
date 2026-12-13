//! chezmoi adapter. Queries pass `--color=false` and `--no-pager`; write commands pin `--destination`.
use crate::i18n::{t, tf, tf1};
use crate::{object::ObjectKey, util, util::disp as d};
use std::collections::{BTreeMap, HashMap};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output};
use std::{env, fs, io};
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
        let k = match (a, b) {
            (' ', 'M') => "chezmoi.diff.target_modify",
            ('M', ' ') => "chezmoi.diff.local_modified",
            ('M', 'M') => "chezmoi.diff.both_modified",
            (' ', 'A') => "chezmoi.diff.target_add",
            ('A', ' ') => "chezmoi.diff.local_added",
            (' ', 'D') => "chezmoi.diff.target_delete",
            ('D', ' ') => "chezmoi.diff.local_deleted",
            (' ', 'R') => "chezmoi.diff.run_script",
            _ => "chezmoi.diff.other",
        };
        format!("{a}{b} · {}", t(k))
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) path: PathBuf,
    pub(crate) display: String,
    pub(crate) key: ObjectKey,
    pub(crate) diff: DiffState,
    pub(crate) kind: Kind,
    pub(crate) managed: bool,
    pub(crate) linked: bool,
    disk: Disk,
    pub(crate) source: Option<PathBuf>,
}

impl Disk {
    fn at(path: &Path) -> Self {
        match fs::symlink_metadata(path) {
            Ok(md) if md.is_file() => Self::File,
            Ok(md) if md.is_dir() => Self::Dir,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Self::Missing,
            _ => Self::Unknown,
        }
    }
}

impl Entry {
    pub(crate) fn conflict(&self) -> bool {
        self.kind == Kind::File && self.disk == Disk::Dir
    }

    pub(crate) fn managed_file(&self) -> bool {
        self.managed && self.kind == Kind::File && !self.linked && !self.conflict()
    }

    pub(crate) fn type_known(&self) -> bool {
        self.disk != Disk::Unknown
            && (self.kind == Kind::Dir || !self.managed || self.source.is_some())
    }
    pub(crate) fn scope(&self) -> &Path {
        Path::new(&self.key.scope)
    }
}
pub(crate) struct Session {
    home: PathBuf,
    home_canon: Option<PathBuf>,
    dest: PathBuf,
    dest_canon: Option<PathBuf>,
    risky_source: bool,
}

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
        let dest = lexical(&target);
        let home_canon = fs::canonicalize(&home).ok();
        let dest_canon = fs::canonicalize(&dest).ok();
        Ok(Self {
            home,
            home_canon,
            dest,
            dest_canon,
            risky_source: risky,
        })
    }
    fn home_matches_dest(&self) -> bool {
        self.dest == self.home || (self.home_canon.is_some() && self.home_canon == self.dest_canon)
    }
    pub(crate) fn dest_dir(&self) -> &Path {
        &self.dest
    }
    pub(crate) fn dir_file_sources(&self, dir: &Path) -> Res<Vec<(PathBuf, Option<PathBuf>)>> {
        let mut fs = managed_paths(&self.dest, "files", Some(dir))?;
        fs.retain(|p| p != &self.dest && p.starts_with(dir));
        fs.sort();
        fs.dedup();
        if !fs.is_empty() && fs.iter().all(|p| path_ok(p) && !link_inside(&self.dest, p)) {
            let strs: Vec<_> = fs.iter().map(|p| d(p)).collect();
            let mut args = vec!["source-path", "--"];
            args.extend(strs.iter().map(String::as_str));
            let raw = run_str(Some(&self.dest), &args)?;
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
        if link_inside(&self.dest, p) {
            return Ok(None);
        }
        let out = run_str(Some(&self.dest), &["source-path", "--", &d(p)])?;
        Ok(src_if_file(&out))
    }
    pub(crate) fn list(&self, basename: Option<&str>) -> Res<Vec<Entry>> {
        // Sort by native string, not path components: "a.b" precedes "a/b".
        let mut paths = BTreeMap::new();
        for (inc, kind) in [("files", Kind::File), ("dirs", Kind::Dir)] {
            for p in managed_paths(&self.dest, inc, None)? {
                if p != self.dest
                    && p.starts_with(&self.dest)
                    && basename.is_none_or(|name| p.file_name().is_some_and(|n| n == name))
                {
                    paths.entry(p.into_os_string()).or_insert(kind);
                }
            }
        }
        let mut out: Vec<_> = paths
            .into_iter()
            .map(|(p, kind)| self.entry(Path::new(&p), kind, true, Disk::at(Path::new(&p)), None))
            .collect();
        if basename.is_none()
            && !self.risky_source
            && !out.is_empty()
            && out.iter().all(|e| path_ok(&e.path))
        {
            let map = query_status(&self.dest, None)?;
            for e in &mut out {
                e.diff = map.get(&e.path).copied().unwrap_or(CLEAN);
            }
        }
        Ok(out)
    }
    pub(crate) fn open_path(&self, raw: &str) -> Res<Vec<Entry>> {
        ok_or(!raw.contains('\0'), t("chezmoi.err.nul_byte"))?;
        let home_base = if self.home_matches_dest() {
            &self.dest
        } else {
            &self.home
        };
        let exp = if let Some(r) = raw.strip_prefix("~/") {
            home_base.join(r.trim_start_matches('/'))
        } else if raw == "~" {
            home_base.clone()
        } else if Path::new(raw).is_absolute() {
            let p = Path::new(raw);
            if p.starts_with(&self.dest) {
                p.to_path_buf()
            } else if self.home_matches_dest()
                && let Ok(rel) = p.strip_prefix(&self.home)
            {
                self.dest.join(rel)
            } else if let Some(dc) = &self.dest_canon
                && let Ok(rel) = p.strip_prefix(dc)
            {
                self.dest.join(rel)
            } else if let Some(dc) = &self.dest_canon
                && let Some(rel) = p.ancestors().skip(1).find_map(|anc| {
                    (fs::canonicalize(anc).ok().as_deref() == Some(dc.as_path()))
                        .then(|| p.strip_prefix(anc).ok())
                        .flatten()
                })
            {
                self.dest.join(rel)
            } else {
                p.to_path_buf()
            }
        } else {
            self.dest.join(raw)
        };
        let path = lexical(&exp);
        let msg = crate::i18n::pick(
            path == self.dest,
            "chezmoi.err.outside_root",
            "chezmoi.err.unscoped_target",
        );
        ok_or(path != self.dest && path.starts_with(&self.dest), msg)?;
        if raw == "~" || raw.starts_with("~/") || raw.contains('/') {
            let ok = !link_inside(&self.dest, &exp) && exp.starts_with(&self.dest);
            ok_or(ok, t("chezmoi.err.link_aborted"))?;
            return Ok(vec![self.inspect(&path)?]);
        }
        let hits = self.list(Some(raw))?;
        match hits.as_slice() {
            [] => err(tf("chezmoi.err.no_match", &[("path", raw)])),
            [h] if link_inside(&self.dest, &h.path) => err(t("chezmoi.err.link_aborted")),
            [h] => Ok(vec![self.inspect(&h.path)?]),
            _ => Ok(hits),
        }
    }
    pub(crate) fn decorate(&self, e: &Entry) -> Res<Entry> {
        let safe = !e.linked && !link_inside(e.scope(), &e.path);
        ok_or(safe, t("chezmoi.err.link_uncertain"))?;
        let mut out = e.clone();
        out.diff =
            if out.managed && out.kind == Kind::File && !self.risky_source && path_ok(&out.path) {
                query_status(out.scope(), Some(&out.path))?
                    .get(&out.path)
                    .copied()
                    .unwrap_or(CLEAN)
            } else {
                DiffState::Pending
            };
        Ok(out)
    }
    pub(crate) fn diff_text(&self, e: &Entry) -> Res<String> {
        ok_or(
            !e.linked && !link_inside(e.scope(), &e.path),
            t("chezmoi.err.link_uncertain"),
        )?;
        if self.risky_source {
            return Ok(String::new());
        }
        let abs = d(&e.path);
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
        let ok = !self.risky_source && e.scope() == self.dest && e.managed_file();
        ok_or(
            ok && !link_inside(&self.dest, &e.path),
            t("chezmoi.err.diff_unavailable"),
        )?;
        run_raw(Some(&self.dest), &["cat", "--", &d(&e.path)]).map(|o| o.stdout)
    }
    fn inspect(&self, path: &Path) -> Res<Entry> {
        let fs = managed_paths(&self.dest, "files", Some(path))?;
        let ds = managed_paths(&self.dest, "dirs", Some(path))?;
        let file = fs.iter().any(|p| p == path);
        let directory = ds.iter().any(|p| p.starts_with(path))
            || fs.iter().any(|p| p != path && p.starts_with(path));
        let disk = Disk::at(path);
        let (kind, managed) = match (file, directory, disk) {
            (true, _, Disk::Dir) => (Kind::File, true),
            (_, true, _) | (_, _, Disk::Dir) => (Kind::Dir, directory),
            _ => (Kind::File, file),
        };
        let source = if file && disk != Disk::Dir {
            self.src_of(path)?
        } else {
            None
        };
        Ok(self.entry(path, kind, managed, disk, source))
    }
    fn entry(
        &self,
        path: &Path,
        kind: Kind,
        managed: bool,
        disk: Disk,
        source: Option<PathBuf>,
    ) -> Entry {
        let rel = d(path.strip_prefix(&self.dest).unwrap_or(path));
        Entry {
            path: path.into(),
            display: if self.home_matches_dest() {
                format!("~/{rel}")
            } else {
                d(path)
            },
            key: ObjectKey::new("chezmoi", &rel, &d(&self.dest)),
            diff: DiffState::Pending,
            kind,
            managed,
            linked: link_inside(&self.dest, path),
            disk,
            source,
        }
    }
}
pub(crate) fn verify_before_write(e: &Entry) -> Res<bool> {
    let s = Session::open()?;
    if s.dest != e.scope() {
        return Ok(false);
    }
    let f = s.inspect(&e.path)?;
    let same = f.kind == e.kind
        && f.managed == e.managed
        && !f.conflict()
        && !f.linked
        && f.disk != Disk::Unknown;
    Ok(same && f.disk == e.disk && f.source == e.source)
}
pub(crate) fn local_file(e: &Entry) -> io::Result<fs::File> {
    if e.kind != Kind::File || e.conflict() || link_inside(e.scope(), &e.path) {
        return Err(io::Error::other(t("chezmoi.err.open_local_unsafe")));
    }
    let mut opt = fs::OpenOptions::new();
    let flg = nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK;
    let f = opt.read(true).custom_flags(flg).open(&e.path)?;
    let ok = f.metadata()?.is_file();
    ok.then_some(f)
        .ok_or_else(|| io::Error::other(t("chezmoi.err.not_regular_file")))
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
            let (st, err) = (o.status.to_string(), String::from_utf8_lossy(&o.stderr));
            tf(
                "chezmoi.err.query_exit",
                &[("status", &st), ("err", err.trim())],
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
    let ps = cdirs.into_iter().map(|b| b.join("chezmoi")).chain(ex);
    ps.into_iter().any(|p| util::present(&p).unwrap_or(true))
}
pub(crate) fn managed_symlinks() -> Result<Option<Vec<PathBuf>>, String> {
    if crate::dispatch::executable("chezmoi", &[]).is_err() {
        let e = t("chezmoi.err.cli_missing_with_footprint").into();
        return (!has_chezmoi_footprint()).then_some(None).ok_or(e);
    }
    let s = Session::open().map_err(|e| error_reason(&e))?;
    let root = util::canon_or(s.dest.clone());
    let mut out = Vec::new();
    for inc in ["symlinks", "files"] {
        for p in managed_paths(&s.dest, inc, None).map_err(|e| error_reason(&e))? {
            if p != s.dest && p.starts_with(&s.dest) {
                if let Ok(rel) = p.strip_prefix(&s.dest) {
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
            if meta.is_symlink() || bad || ((tpl || ext) && (meta.len() > 65_536 || has_tpl())) {
                risky = true;
            } else if meta.is_dir() {
                queue.push((path, tpl || name == ".chezmoitemplates"));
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
        ok_or(
            !(bad_t || raw_bad || low.contains("\\x")),
            t("chezmoi.err.unsafe_config"),
        )?;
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
    Ok(raw
        .split('\0')
        .filter(|l| !l.is_empty())
        .map(|p| lexical(Path::new(p)))
        .collect())
}
fn run_raw(dest: Option<&Path>, extra: &[&str]) -> Res<Output> {
    let mut cmd = Command::new("chezmoi");
    cmd.args(["--color=false", "--no-pager"]);
    if let Some(dir) = dest {
        cmd.arg("--destination").arg(dir);
    }
    let map_e = |e: io::Error| {
        let m = if e.kind() == io::ErrorKind::NotFound {
            t("chezmoi.err.not_found").into()
        } else {
            e.to_string()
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
