//! chezmoi 适配器。查询带 `--color=false` 和 `--no-pager`，写命令固定 `--destination`。

use crate::{object::ObjectKey, util, util::disp as d};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output};
use std::{collections::HashMap, env, fs, io};

type Res<T> = Result<T, AdapterError>;
const CLEAN: DiffState = DiffState::Known(' ', ' ');
const ATTRS: &str = "encrypted,modify,script,run,dot,private,readonly,executable,empty,exact,create,remove,symlink,literal";
const TAGS: &str = " M:目标将修改|M :本机已改|MM:本机已改，目标将修改| A:目标将新增|A :本机新增| D:目标将删除|D :本机已删除| R:将运行脚本";

#[derive(Debug)]
pub(crate) enum AdapterError {
    Failed(Output),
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
            return "差异待核验".into();
        };
        if self == CLEAN {
            return "一致".into();
        }
        let code = format!("{a}{b}");
        let hit = TAGS
            .split('|')
            .filter_map(|s| s.split_once(':'))
            .find(|(k, _)| *k == code);
        format!("{code} · {}", hit.map_or("有差异", |(_, v)| v))
    }
    pub(crate) fn suggests_apply(self) -> bool {
        matches!(self, Self::Known(' ', 'A' | 'D' | 'M'))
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
    Option<PathBuf>,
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
        ok_or(src.is_absolute() && src.is_dir(), "chezmoi 源路径无效。")?;
        let risky = scan_source(&src)?;
        let target = PathBuf::from(run_str(None, &["target-path"])?.trim_end_matches('\n'));
        ok_or(target.is_absolute(), "chezmoi 目标路径无效。")?;
        Ok(Self(home, lexical(&target), risky))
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
        ok_or(!raw.contains('\0'), "拒绝包含空字节的路径。")?;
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
        let msg = ["拒绝根外路径。", "拒绝未收窄的目标。"][usize::from(path == self.1)];
        ok_or(path != self.1 && path.starts_with(&self.1), msg)?;
        if raw == "~" || raw.starts_with("~/") || raw.contains('/') {
            let ok = !link_inside(&self.1, &exp) && exp.starts_with(&self.1);
            ok_or(ok, "链接解析不确定，未执行操作。")?;
            return Ok(vec![self.inspect(&path)?]);
        }
        let mut hits = self.list(false)?;
        hits.retain(|e| Path::new(&e.2.id).file_name().is_some_and(|n| n == raw));
        match hits.as_slice() {
            [] => err(format!(
                "没有匹配的家目录路径：{raw}\n可查询：mo config list"
            )),
            [h] if link_inside(&self.1, &h.0) => err("链接解析不确定，未执行操作。"),
            [h] => Ok(vec![self.inspect(&h.0)?]),
            _ => Ok(hits),
        }
    }
    pub(crate) fn decorate(&self, e: &Entry) -> Res<Entry> {
        let safe = !e.7 && !link_inside(e.scope(), &e.0);
        ok_or(safe, "链接解析不确定。")?;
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
        ok_or(safe, "链接解析不确定。")?;
        if self.2 {
            return Ok(String::new());
        }
        let abs = d(&e.0);
        let args = [
            "diff",
            "--exclude=none",
            "--use-builtin-diff",
            "--recursive=false",
            "--",
            &abs,
        ];
        run_str(Some(e.scope()), &args)
    }
    pub(crate) fn desired_file(&self, e: &Entry) -> Res<Vec<u8>> {
        let ok = !self.2
            && e.scope() == self.1
            && e.5
            && e.4 == Kind::File
            && !e.6
            && !link_inside(&self.1, &e.0);
        ok_or(ok, "此托管源无法打开只读并排对比。")?;
        run_raw(Some(&self.1), &["cat", "--", &d(&e.0)]).map(|o| o.stdout)
    }
    fn inspect(&self, path: &Path) -> Res<Entry> {
        let fs = managed_paths(&self.1, "files", Some(path))?;
        let ds = managed_paths(&self.1, "dirs", Some(path))?;
        let ef = fs.iter().any(|p| lexical(p) == path);
        let ed = ds.iter().any(|p| lexical(p) == path);
        let ch = fs.iter().chain(&ds).any(|p| {
            let l = lexical(p);
            l.starts_with(path) && l != path
        });
        let dd = fs::symlink_metadata(path).is_ok_and(|m| m.is_dir());
        let (kind, managed, conflict) = match (ef, ed || ch, dd) {
            (true, _, true) => (Kind::File, true, true),
            (_, true, _) | (_, _, true) => (Kind::Dir, ed || ch, false),
            _ => (Kind::File, ef, false),
        };
        let source = if ef && !conflict && !link_inside(&self.1, path) {
            let raw = run_str(Some(&self.1), &["source-path", "--", &d(path)])?;
            let sp = PathBuf::from(raw.trim_end_matches('\n'));
            let is_f = fs::symlink_metadata(&sp).is_ok_and(|m| m.is_file());
            is_f.then_some(sp)
        } else {
            None
        };
        Ok(self.entry(path, kind, (managed, conflict), source))
    }
    fn entry(&self, p: &Path, k: Kind, (mg, cf): (bool, bool), src: Option<PathBuf>) -> Entry {
        let rel = d(p.strip_prefix(&self.1).unwrap_or(p));
        let shown = if self.1 == self.0 {
            format!("~/{rel}")
        } else {
            d(p)
        };
        let disk = match fs::symlink_metadata(p) {
            Ok(md) if md.is_file() => Disk::File,
            Ok(md) if md.is_dir() => Disk::Dir,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Disk::Missing,
            _ => Disk::Unknown,
        };
        let key = ObjectKey::new("chezmoi", &rel, &d(&self.1));
        let (cfl, lnk) = (
            cf || (k == Kind::File && disk == Disk::Dir),
            link_inside(&self.1, p),
        );
        Entry(
            p.into(),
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
        return Err(io::Error::other("无法安全打开这个本机文件"));
    }
    let mut opt = fs::OpenOptions::new();
    let flg = nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK;
    let f = opt.read(true).custom_flags(flg).open(&e.0)?;
    if f.metadata()?.is_file() {
        Ok(f)
    } else {
        Err(io::Error::other("目标不是普通文件"))
    }
}
pub(crate) fn strict_file_diff(path: &Path) -> Res<(ObjectKey, String)> {
    let (s, c) = (Session::open()?, lexical(path));
    let safe = c == path && c != s.1 && c.starts_with(&s.1) && !link_inside(&s.1, &c) && !s.2;
    ok_or(safe, "无法安全执行定点差异查询")?;
    let e = s.inspect(&c)?;
    let ok = e.4 == Kind::File && !e.6 && !e.7 && e.5 && e.9.is_some();
    ok_or(ok, "无法核实精确受管源文件")?;
    let diff = s.diff_text(&e)?;
    let st = if path_ok(&c) {
        query_status(&s.1, Some(&c))?.get(&c).copied()
    } else {
        None
    };
    let aligned = !diff.is_empty() || (path_ok(&c) && st.unwrap_or(CLEAN) == CLEAN);
    ok_or(aligned, "定点差异与状态不一致")?;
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
            format!("chezmoi 查询退出 {} · {}", o.status, err.trim())
        }
        AdapterError::Text(m) => m.clone(),
    }
}
pub(crate) fn user_home() -> Res<PathBuf> {
    let p = PathBuf::from(env::var("HOME").map_err(|_| AdapterError::Text("没有 HOME。".into()))?);
    ok_or(p.is_absolute(), "HOME 不是绝对路径。")?;
    Ok(lexical(&p))
}
pub(crate) fn scope_members() -> Res<[Res<Vec<PathBuf>>; 2]> {
    let s = Session::open()?;
    let keep = |ps: Vec<PathBuf>| {
        ps.into_iter()
            .map(|p| lexical(&p))
            .filter(|p| p != &s.1 && p.starts_with(&s.1))
            .collect()
    };
    Ok(["files", "dirs"].map(|inc| managed_paths(&s.1, inc, None).map(keep)))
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
    let fail = |_| AdapterError::Text("无法核实 chezmoi 源目录。".into());
    let (mut queue, mut count, mut risky) = (vec![(root.to_path_buf(), false)], 0_usize, false);
    while let Some((dir, tpl)) = queue.pop() {
        for item in fs::read_dir(&dir).map_err(fail)? {
            count += 1;
            let item = item.map_err(fail)?;
            let (path, raw) = (item.path(), item.file_name());
            let meta = fs::symlink_metadata(&path).map_err(fail)?;
            let name = raw
                .to_str()
                .ok_or_else(|| AdapterError::Text("源项名非 UTF-8。".into()))?;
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
            let ctrl = name.starts_with(".chezmoiexternal")
                || matches!(
                    name,
                    ".chezmoiignore.tmpl" | ".chezmoiremove.tmpl" | ".chezmoiroot"
                );
            let ok = count <= 2_000 && !ctrl && !dot && !ign;
            ok_or(ok, "源里有全局控制模板，已停止。")?;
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
fn check_config(home: &Path) -> Res<()> {
    let cfg = util::env_path("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
    let dirs = env::var_os("XDG_CONFIG_DIRS")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/etc/xdg".into());
    let extra = env::split_paths(&dirs).filter(|p| !p.as_os_str().is_empty());
    for base in std::iter::once(cfg).chain(extra) {
        ok_or(base.is_absolute(), "XDG_CONFIG_DIRS 含相对路径。")?;
        let dir = match fs::canonicalize(base.join("chezmoi")) {
            Ok(p) if p.is_dir() => p,
            Ok(_) => return err("chezmoi 配置不是目录。"),
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return err(format!("读配置失败：{e}")),
        };
        let files =
            ["toml", "json", "jsonc", "yaml", "yml"].map(|x| dir.join(format!("chezmoi.{x}")));
        let mut found = files.into_iter().filter(|p| p.symlink_metadata().is_ok());
        let Some(path) = found.next() else {
            continue;
        };
        ok_or(found.next().is_none(), "存在多份 chezmoi 配置。")?;
        let text = fs::read_to_string(&path)
            .map_err(|e| AdapterError::Text(format!("读配置失败：{e}")))?;
        let low = text.to_ascii_lowercase();
        let has_key = |v: &toml::Value| {
            fn walk(v: &toml::Value) -> bool {
                match v {
                    toml::Value::Table(m) => m.iter().any(|(k, x)| {
                        let k = k.to_ascii_lowercase();
                        matches!(k.as_str(), "hooks" | "externals" | "textconv")
                            || (k == "diff"
                                && x.get("command")
                                    .and_then(toml::Value::as_str)
                                    .is_some_and(|s| !s.is_empty()))
                            || walk(x)
                    }),
                    toml::Value::Array(a) => a.iter().any(walk),
                    _ => false,
                }
            }
            walk(v)
        };
        let doc = toml::from_str::<toml::Value>(&text).ok();
        let raw_bad = ["hooks", "externals", "textconv"]
            .iter()
            .any(|k| low.contains(k))
            || (low.contains("diff") && low.contains("command"));
        let stop = doc.as_ref().map_or(raw_bad, has_key) || raw_bad || low.contains("\\x");
        let msg = "chezmoi 配置声明 hooks/externals/textconv 或自定义 diff.command，已停止。";
        ok_or(!stop, msg)?;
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
        if let (Some(a), Some(b)) = (cs.next(), cs.next()) {
            let p = cs
                .as_str()
                .strip_prefix(' ')
                .map(|s| s.trim_end_matches('\r'));
            if let Some(p) = p.filter(|s| !s.is_empty()) {
                out.insert(lexical(Path::new(p)), DiffState::Known(a, b));
            }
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
        .map(PathBuf::from)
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
            "找不到 chezmoi".into()
        } else {
            e.to_string()
        };
        AdapterError::Text(m)
    };
    let out = cmd.args(extra).output().map_err(map_e)?;
    if out.status.success() {
        Ok(out)
    } else {
        Err(AdapterError::Failed(out))
    }
}
fn run_str(dest: Option<&Path>, extra: &[&str]) -> Res<String> {
    let raw = run_raw(dest, extra)?.stdout;
    String::from_utf8(raw).map_err(|_| AdapterError::Text("chezmoi 输出非 UTF-8。".into()))
}
