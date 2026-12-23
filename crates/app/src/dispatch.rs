//! Single preview, native command handoff, and same-key readback.
use crate::i18n::{self, t, tf, tf1};
use crate::native_app::execution::Launch;
use crate::terminal::operation::stop_code;
use crate::terminal::{
    self, operation as op,
    presentation::{PanelLine, Tone},
};
use crate::{mise, object::ObjectKey, output::sanitize, util};
use std::io::{self, Write as _};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::{env, ffi::OsStr, fmt::Write as _};
const GIT_ENV: &str = "GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_PREFIX";
type Res<T = ()> = Result<T, String>;
type ReadFn<'a> = &'a dyn Fn() -> ReadbackOutcome;
type Stat = (u64, u64, Option<(u64, i64, i64, i64, i64)>);
type Out = io::Result<(ExitCode, Option<bool>)>;
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ProjectContext {
    OutsideRepo,
    Verified(Box<Worktree>, Identity),
    Unverified(String),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ActionKind {
    Other,
    Upgrade {
        unchanged_hint: Option<&'static str>,
    },
}
#[derive(Clone, Debug)]
pub(crate) struct ExecutionReport {
    pub(crate) exit_code: ExitCode,
    pub(crate) verified_changed: Option<bool>,
    pub(crate) banner: Option<String>,
}
impl ExecutionReport {
    fn failed(exit_code: ExitCode) -> Self {
        Self {
            exit_code,
            verified_changed: None,
            banner: None,
        }
    }
}
pub(crate) fn banner_line(banner: &str) -> String {
    tf1("op.last_action", "summary", banner)
}
pub(crate) fn stop_report(reason: &str) -> io::Result<ExecutionReport> {
    op::stop(reason).map(ExecutionReport::failed)
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ReadbackOutcome {
    Verified {
        changed: bool,
        facts: String,
    },
    ConfirmedFailure {
        exit_code: u8,
        changed: bool,
        facts: String,
    },
    Unverified(String),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Identity {
    pub(crate) path: PathBuf,
    stat: Stat,
}
impl Identity {
    pub(crate) fn at(path: &Path) -> Res<Self> {
        let dp = util::disp(path);
        let m = path.symlink_metadata().map_err(|e| format!("{dp} · {e}"))?;
        let ok = (m.is_dir() || m.is_file()) && path.canonicalize().ok().as_deref() == Some(path);
        if !ok {
            return Err(tf1("dispatch.path_unverified", "path", &dp));
        }
        let rev = (
            m.len(),
            m.mtime(),
            m.mtime_nsec(),
            m.ctime(),
            m.ctime_nsec(),
        );
        let stat = (m.dev(), m.ino(), m.is_file().then_some(rev));
        Ok(Self {
            path: path.into(),
            stat,
        })
    }
    pub(crate) fn directory(path: &Path) -> Res<Self> {
        let id = Self::at(path)?;
        if id.stat.2.is_some() {
            return Err(tf1("dispatch.not_a_directory", "path", &util::disp(path)));
        }
        Ok(id)
    }
    pub(crate) fn check(&self) -> Res {
        if Self::at(&self.path).as_ref() == Ok(self) {
            Ok(())
        } else {
            let p = util::disp(&self.path);
            Err(tf1("dispatch.preview_path_stale", "path", &p))
        }
    }
}
pub(crate) fn home() -> Res<Identity> {
    Identity::directory(&util::home_dir()?)
}
pub(crate) fn cwd(ctx: crate::cli::Context<'_>) -> Res<Identity> {
    let cur = env::current_dir().map_err(|e| e.to_string())?;
    let found = mise::resolve(&cur, ctx.caller, ctx.project, true);
    let dir = found
        .map_err(|e| mise::reason(&e))?
        .ok_or_else(|| t("dispatch.cwd_unverified").to_owned())?;
    Identity::directory(&dir)
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Worktree {
    pub(crate) root: Identity,
    meta: (Identity, Identity),
}
fn git_dir(path: &Path) -> Option<PathBuf> {
    if !path.join("HEAD").symlink_metadata().ok()?.is_file() {
        return None;
    }
    let cd = path.join("commondir");
    let raw = match util::read_regular_limited(&cd, 4096) {
        Ok(t) => path.join(t.trim_end_matches(['\n', '\r'])),
        Err(_) if !cd.exists() => path.to_path_buf(),
        Err(_) => return None,
    };
    let com = raw.canonicalize().ok()?;
    (com.join("objects").is_dir() && com.join("refs").is_dir()).then_some(com)
}
fn core_overrides(text: &str) -> bool {
    let mut core = false;
    let keep = |l: &&str| !l.is_empty() && !l.starts_with(['#', ';']);
    for l in text.lines().map(str::trim).filter(keep) {
        if let Some(hdr) = l.strip_prefix('[') {
            let sec = hdr.split(']').next().unwrap_or("").trim();
            if sec
                .as_bytes()
                .get(..7)
                .is_some_and(|p| p.eq_ignore_ascii_case(b"include"))
            {
                return true;
            }
            core = sec.eq_ignore_ascii_case("core");
        } else if core {
            let (k, r) = l.split_once('=').unwrap_or((l, "true"));
            let val = r.split(['#', ';']).next().unwrap_or("").trim();
            let v = val.trim_matches('"').to_ascii_lowercase();
            let bare = matches!(v.as_str(), "true" | "yes" | "on" | "1");
            if k.trim().eq_ignore_ascii_case("worktree")
                || (k.trim().eq_ignore_ascii_case("bare") && bare)
            {
                return true;
            }
        }
    }
    false
}
pub(crate) fn has_git_marker(dir: &Path, home: &Path) -> bool {
    let Ok(dir) = dir.canonicalize() else {
        return false;
    };
    dir != home
        && dir
            .ancestors()
            .take_while(|c| *c != home)
            .any(|c| c.join(".git").symlink_metadata().is_ok() || git_dir(c).is_some())
}
pub(crate) fn project_context(ctx: crate::cli::Context<'_>, home: &Identity) -> ProjectContext {
    let start = match cwd(ctx) {
        Ok(dir) => dir,
        Err(err) => return ProjectContext::Unverified(err),
    };
    match worktree(&start.path, &home.path) {
        Ok(wt) => ProjectContext::Verified(Box::new(wt), start),
        Err(err) if ctx.project.is_some() || has_git_marker(&start.path, &home.path) => {
            ProjectContext::Unverified(err)
        }
        Err(_) => ProjectContext::OutsideRepo,
    }
}
pub(crate) fn worktree(dir: &Path, home: &Path) -> Res<Worktree> {
    let bad = || t("dispatch.worktree_required").to_owned();
    util::ok_or(dir != home, &bad())?;
    let dir = dir.canonicalize().map_err(|_| bad())?;
    let uid = home.metadata().map_err(|_| bad())?.uid();
    let same_uid = |p: &Path| p.metadata().is_ok_and(|m| m.uid() == uid);
    for cand in dir.ancestors() {
        let entry = cand.join(".git");
        let gitdir = match entry.symlink_metadata() {
            Ok(m) if m.is_dir() && git_dir(&entry).is_some() => entry.clone(),
            Ok(m) if m.is_dir() => continue,
            Ok(m) if m.is_file() => {
                let raw = util::read_regular_limited(&entry, 4096).map_err(|_| bad())?;
                let ln = raw.lines().next().and_then(|l| l.strip_prefix("gitdir:"));
                let rel = ln
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(bad)?;
                cand.join(rel).canonicalize().map_err(|_| bad())?
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound && git_dir(cand).is_none() => continue,
            Ok(_) | Err(_) => return Err(bad()),
        };
        let com = git_dir(&gitdir).ok_or_else(bad)?;
        let cfgs = [com.join("config"), gitdir.join("config.worktree")];
        let chk = |p: &PathBuf| {
            util::read_regular_limited(p, 1 << 20).map_or(true, |t| core_overrides(&t))
        };
        let ovr = cfgs.iter().filter(|p| p.exists()).any(chk);
        let ok = cand != home
            && !dir.starts_with(&gitdir)
            && !ovr
            && same_uid(cand)
            && same_uid(&gitdir);
        util::ok_or(ok, &bad())?;
        let root = Identity::directory(cand)?;
        let meta = (Identity::at(&entry)?, Identity::directory(&gitdir)?);
        return Ok(Worktree { root, meta });
    }
    Err(bad())
}
pub(crate) fn executable(name: &str, rejected: &[&str]) -> Res<Identity> {
    let bad = |p: &Path| {
        p.components()
            .any(|c| rejected.iter().any(|r| c.as_os_str() == *r))
    };
    let exec = |p: &Path| {
        p.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    let paths = env::var_os("PATH").unwrap_or_default();
    let dirs = env::split_paths(&paths).filter(|d| d.is_absolute() && !bad(d));
    let hit = dirs
        .filter_map(|d| d.join(name).canonicalize().ok())
        .find(|p| !bad(p) && exec(p));
    let id = hit.and_then(|p| Identity::at(&p).ok());
    id.ok_or_else(|| tf1("dispatch.executable_not_found", "name", name))
}
pub(crate) fn check_leaf(base: &Path, path: &Path, directory: bool) -> Res {
    path_chain(base, path)?;
    if util::present(path)? && path.is_dir() != directory {
        let loc = util::disp(path);
        return Err(tf1("dispatch.preview_path_stale", "path", &loc));
    }
    Ok(())
}
pub(crate) fn path_chain(base: &Path, path: &Path) -> Res<Vec<Identity>> {
    let dp = util::disp(path);
    let suf = path
        .strip_prefix(base)
        .map_err(|_| tf1("dispatch.path_out_of_scope", "path", &dp))?;
    if !suf.components().all(|c| matches!(c, Component::Normal(_))) {
        return Err(tf1("dispatch.path_non_canonical", "path", &dp));
    }
    let (mut chain, mut next) = (vec![Identity::directory(base)?], base.to_path_buf());
    for comp in suf.components() {
        next.push(comp.as_os_str());
        match next.symlink_metadata() {
            Ok(m) if m.is_dir() || (m.is_file() && next == path && m.nlink() == 1) => {
                chain.push(Identity::at(&next)?);
            }
            Ok(_) => {
                let to = next
                    .canonicalize()
                    .or_else(|_| next.read_link())
                    .unwrap_or_else(|_| next.clone());
                let (from, dest) = (util::disp(&next), util::disp(&to));
                return Err(tf(
                    "dispatch.path_redirected",
                    &[("from", &from), ("dest", &dest)],
                ));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => break,
            Err(e) => return Err(format!("{} · {e}", next.display())),
        }
    }
    Ok(chain)
}
pub(crate) fn scalar(val: &str) -> bool {
    let ok_b = |b: u8| b.is_ascii_alphanumeric() || b"-_.".contains(&b);
    !val.is_empty() && !val.starts_with('-') && !matches!(val, "." | "..") && val.bytes().all(ok_b)
}
pub(crate) fn query(launch: &Launch, cwd: &Path, args: &[String]) -> Res<String> {
    let mut cmd = launch.command(cwd, args);
    let err_s = |e: io::Error| tf1("dispatch.query_start_failed", "err", &e.to_string());
    let res = cmd.stdin(Stdio::null()).output().map_err(err_s)?;
    if !res.status.success() || !res.stderr.is_empty() {
        let err = sanitize(String::from_utf8_lossy(&res.stderr).trim(), false);
        let (a, st) = (args.join(" "), res.status.to_string());
        let vs = [("args", a.as_str()), ("status", &st), ("err", &err)];
        return Err(tf("dispatch.query_failed", &vs));
    }
    String::from_utf8(res.stdout).map_err(|_| t("dispatch.query_not_utf8").to_owned())
}
pub(crate) fn print(line: &str) -> io::Result<()> {
    writeln!(io::stdout(), "{}", sanitize(line, false))
}
pub(crate) struct Operation<'a> {
    pub(crate) action: &'a str,
    pub(crate) action_id: &'a str,
    pub(crate) kind: ActionKind,
    pub(crate) key: &'a ObjectKey,
    pub(crate) launch: &'a Launch,
    pub(crate) cwd: &'a Path,
    pub(crate) args: &'a [String],
    pub(crate) project: bool,
    pub(crate) environment: &'a [&'a str],
    pub(crate) impact: &'a str,
}
type OpHead<'a> = (&'a str, &'a ObjectKey, &'a str);
type OpRun<'a> = (&'a Launch, &'a Path, &'a [String]);
type OpEnv<'a> = (bool, &'a [&'a str]);
impl<'a> Operation<'a> {
    pub(crate) fn new(h: OpHead<'a>, r: OpRun<'a>, (project, environment): OpEnv<'a>) -> Self {
        let ((action, key, impact), (launch, cwd, args)) = (h, r);
        Self {
            action,
            action_id: action,
            kind: ActionKind::Other,
            key,
            launch,
            cwd,
            args,
            project,
            environment,
            impact,
        }
    }
    pub(crate) fn with_action_id(mut self, id: &'a str) -> Self {
        self.action_id = id;
        self
    }
    pub(crate) fn with_upgrade(mut self, unchanged_hint: Option<&'static str>) -> Self {
        self.kind = ActionKind::Upgrade { unchanged_hint };
        self
    }
    #[cfg(test)]
    pub(crate) fn exec(
        &self,
        p: bool,
        ok: impl FnOnce() -> Res,
        rd: impl Fn() -> Res<(bool, String)>,
    ) -> io::Result<ExitCode> {
        let map = || match rd() {
            Ok((changed, facts)) => ReadbackOutcome::Verified { changed, facts },
            Err(err) => ReadbackOutcome::Unverified(err),
        };
        self.run_plan_outcome(p, ok, Some(&map)).map(|o| o.0)
    }
    pub(crate) fn exec_outcome(
        &self,
        p: bool,
        ok: impl FnOnce() -> Res,
        rd: impl Fn() -> ReadbackOutcome,
    ) -> io::Result<ExitCode> {
        self.exec_report(p, ok, rd).map(|r| r.exit_code)
    }
    pub(crate) fn exec_report(
        &self,
        p: bool,
        ok: impl FnOnce() -> Res,
        rd: impl Fn() -> ReadbackOutcome,
    ) -> io::Result<ExecutionReport> {
        self.run_plan_report(p, ok, Some(&rd))
    }
    #[cfg(test)]
    pub(crate) fn run(
        &self,
        prev: bool,
        check: impl FnOnce() -> Res,
        read: impl Fn() -> Res<(bool, String)>,
        after: impl FnOnce(bool) -> io::Result<()>,
    ) -> io::Result<ExitCode> {
        let map = || match read() {
            Ok((changed, facts)) => ReadbackOutcome::Verified { changed, facts },
            Err(err) => ReadbackOutcome::Unverified(err),
        };
        self.run_outcome(prev, check, map, after)
    }
    pub(crate) fn run_outcome(
        &self,
        prev: bool,
        check: impl FnOnce() -> Res,
        read: impl Fn() -> ReadbackOutcome,
        after: impl FnOnce(bool) -> io::Result<()>,
    ) -> io::Result<ExitCode> {
        let (code, ver) = self.run_plan_outcome(prev, check, Some(&read))?;
        if let Some(v) = ver {
            after(v)?;
        }
        Ok(code)
    }
    pub(crate) fn run_native(&self, p: bool, chk: impl FnOnce() -> Res) -> io::Result<ExitCode> {
        self.run_plan_outcome(p, chk, None).map(|o| o.0)
    }
    pub(crate) fn run_plan(
        &self,
        p: bool,
        ok: impl FnOnce() -> Res,
        rd: Option<&dyn Fn() -> Res<(bool, String)>>,
    ) -> Out {
        let map = rd.map(|f| {
            move || match f() {
                Ok((changed, facts)) => ReadbackOutcome::Verified { changed, facts },
                Err(err) => ReadbackOutcome::Unverified(err),
            }
        });
        match &map {
            Some(f) => self.run_plan_outcome(p, ok, Some(f)),
            None => self.run_plan_outcome(p, ok, None),
        }
    }
    pub(crate) fn run_plan_outcome(
        &self,
        p: bool,
        ok: impl FnOnce() -> Res,
        rd: Option<ReadFn<'_>>,
    ) -> Out {
        self.run_plan_report(p, ok, rd)
            .map(|r| (r.exit_code, r.verified_changed))
    }
    pub(crate) fn run_plan_report(
        &self,
        p: bool,
        ok: impl FnOnce() -> Res,
        rd: Option<ReadFn<'_>>,
    ) -> io::Result<ExecutionReport> {
        use ExitCode as Ec;
        let preview = crate::cli::preview_only(p);
        show_preview(self, preview)?;
        if preview {
            return Ok(ExecutionReport {
                exit_code: Ec::SUCCESS,
                verified_changed: None,
                banner: None,
            });
        }
        if let Err(r) = ok() {
            return stop_code(4, &tf1("dispatch.stop_reason", "reason", &r))
                .map(ExecutionReport::failed);
        }
        op::native(self.key.manager.as_str())?;
        let mut child = Command::new(&self.launch.program);
        child
            .current_dir(self.cwd)
            .args(&self.launch.leading)
            .args(self.args);
        for &n in self.environment {
            if let Some(v) = self.launch.env.get(OsStr::new(n)) {
                child.env(n, v);
            } else {
                child.env_remove(n);
            }
        }
        if self.project {
            for n in GIT_ENV.split(' ') {
                child.env_remove(n);
            }
        }
        let st = match terminal::handoff(&mut child) {
            Ok(st) => st,
            Err(terminal::HandoffError::Wait(e)) => {
                let m = tf1("dispatch.handoff_wait_unknown", "err", &e.to_string());
                op::unknown(io::stderr(), &m)?;
                return match rd {
                    None => Ok(ExecutionReport::failed(Ec::from(6))),
                    Some(r) => {
                        let rep = readback_with_banner("", self.key, Ec::from(6), false, r)?;
                        Ok(ExecutionReport {
                            exit_code: rep.exit_code,
                            verified_changed: rep.verified_changed,
                            banner: None,
                        })
                    }
                };
            }
            Err(terminal::HandoffError::Start(e)) => {
                let m = tf1("dispatch.handoff_start_failed", "err", &e.to_string());
                return stop_code(6, &m).map(ExecutionReport::failed);
            }
        };
        let (code, ok) = (util::exit_code(st), st.success());
        match self.kind {
            ActionKind::Other => {
                op::status(st)?;
                match rd {
                    None => Ok(ExecutionReport::failed(code)),
                    Some(r) => readback_with_banner(self.action, self.key, code, ok, r),
                }
            }
            ActionKind::Upgrade { unchanged_hint } => match rd {
                None => render_native_upgrade_verdict(self.key, st, code, ok),
                Some(r) => render_upgrade_verdict(self.key, st, code, ok, unchanged_hint, r),
            },
        }
    }
}
fn show_preview(plan: &Operation<'_>, preview_only: bool) -> io::Result<()> {
    let mut argv = plan.launch.leading.clone();
    argv.extend_from_slice(plan.args);
    let fmt = crate::cli::output_format();
    if fmt == op::OutputFormat::Json || (preview_only && fmt == op::OutputFormat::Tsv) {
        let mut full_argv = vec![plan.launch.program.to_string_lossy().into_owned()];
        full_argv.extend(argv);
        let mut env_diff = serde_json::Map::new();
        for &n in plan.environment {
            let v = plan.launch.env.get(OsStr::new(n));
            if v.map(AsRef::as_ref) != env::var_os(n).as_deref() {
                let jv = v.map_or(serde_json::Value::Null, |x| {
                    x.to_string_lossy().into_owned().into()
                });
                env_diff.insert(n.into(), jv);
            }
        }
        if plan.project {
            for n in GIT_ENV.split(' ') {
                if env::var_os(n).is_some() {
                    env_diff.insert(n.into(), serde_json::Value::Null);
                }
            }
        }
        let doc = serde_json::json!({"action":plan.action_id,"action_label":plan.action,"preview":true,"manager":plan.key.manager,"id":plan.key.id,"scope":plan.key.scope,"cwd":util::disp(plan.cwd),"argv":full_argv,"env_diff":env_diff,"impact":plan.impact});
        return op::emit_structured(&doc);
    }
    let mut scope = String::new();
    for &n in plan.environment.iter().filter(|n| **n != "PATH") {
        if let Some(v) = plan.launch.env.get(OsStr::new(n)) {
            let _ = write!(scope, "{n}={} ", util::shell_arg(&v.to_string_lossy()));
        }
    }
    let cmd = format!("{scope}{}", util::command_line(&plan.launch.program, &argv));
    let prog = plan.launch.program.to_string_lossy();
    let mut parts = Vec::new();
    if !util::command_line(&plan.launch.program, &[]).ends_with(prog.as_ref()) {
        parts.push(tf1("dispatch.detail_program", "program", prog.as_ref()));
    }
    let cur_path = plan.launch.env.get(OsStr::new("PATH")).map(AsRef::as_ref);
    if plan.environment.contains(&"PATH") && cur_path != env::var_os("PATH").as_deref() {
        parts.push(t("dispatch.detail_path_adjusted").to_owned());
    }
    let det = (!parts.is_empty()).then(|| parts.join(" · "));
    let (key, cwd) = (plan.key, util::disp(plan.cwd));
    let title = format!("{} · {}", key.manager, key.id);
    let mut fields = vec![
        (t("dispatch.field_scope"), key.scope.clone()),
        (t("dispatch.field_cwd"), cwd.clone()),
    ];
    if let Some(v) = &det {
        fields.push((t("dispatch.field_details"), v.clone()));
    }
    let text = || {
        let vs = [("title", title.as_str()), ("scope", &key.scope)];
        print(&tf("dispatch.preview_header", &vs))?;
        print(&tf1("dispatch.preview_cwd", "cwd", &cwd))?;
        if let Some(v) = det.as_deref() {
            print(&tf1("dispatch.preview_details", "details", v))?;
        }
        print(&cmd)?;
        print(plan.impact)
    };
    let head = format!("{} · {title}", plan.action);
    let note = [PanelLine::Note(plan.impact.into())];
    op::preview(&head, &fields, &cmd, &note, text)
}
fn format_readback_ok(key: &ObjectKey, changed: bool, facts: &str) -> String {
    let st = i18n::pick(
        changed,
        "dispatch.readback_unchanged",
        "dispatch.readback_changed",
    );
    let vs = [
        ("id", key.id.as_str()),
        ("scope", &key.scope),
        ("state", st),
        ("facts", facts),
    ];
    tf("dispatch.readback_ok", &vs)
}
fn evaluate_readback(key: &ObjectKey, read: ReadFn<'_>) -> io::Result<ReadbackOutcome> {
    for attempt in 0..2 {
        let outcome = read();
        match &outcome {
            ReadbackOutcome::Verified { .. } | ReadbackOutcome::ConfirmedFailure { .. } => {
                return Ok(outcome);
            }
            ReadbackOutcome::Unverified(r) => {
                let vs = [("id", key.id.as_str()), ("scope", &key.scope), ("err", r)];
                op::warning(&sanitize(&tf("dispatch.readback_unverified", &vs), false))?;
                if attempt == 0 {
                    op::pending(t("dispatch.readback_retry"))?;
                } else {
                    return Ok(outcome);
                }
            }
        }
    }
    unreachable!("readback loop always returns on attempt 1")
}
fn readback_with_banner(
    action: &str,
    key: &ObjectKey,
    code: ExitCode,
    ok: bool,
    read: ReadFn<'_>,
) -> io::Result<ExecutionReport> {
    match evaluate_readback(key, read)? {
        ReadbackOutcome::Verified { changed, facts } => {
            let raw = format_readback_ok(key, changed, &facts);
            (if ok && changed { op::changed } else { op::fact })(&sanitize(&raw, false))?;
            let banner = (ok && changed).then(|| {
                let vs = [
                    ("action", action),
                    ("id", key.id.as_str()),
                    ("facts", &facts),
                ];
                tf("dispatch.verdict_action_done", &vs)
            });
            Ok(ExecutionReport {
                exit_code: code,
                verified_changed: Some(ok && changed),
                banner,
            })
        }
        ReadbackOutcome::ConfirmedFailure {
            exit_code,
            changed,
            facts,
        } => {
            if exit_code == 5 {
                let vs = [
                    ("id", key.id.as_str()),
                    ("scope", &key.scope),
                    ("err", &facts),
                ];
                op::warning(&sanitize(&tf("dispatch.readback_unverified", &vs), false))?;
            } else {
                let raw = format_readback_ok(key, changed, &facts);
                op::fact(&sanitize(&raw, false))?;
            }
            let final_code = if ok { ExitCode::from(exit_code) } else { code };
            Ok(ExecutionReport {
                exit_code: final_code,
                verified_changed: Some(false),
                banner: None,
            })
        }
        ReadbackOutcome::Unverified(_) => Ok(ExecutionReport {
            exit_code: if ok { ExitCode::from(5) } else { code },
            verified_changed: None,
            banner: None,
        }),
    }
}
#[cfg(test)]
fn readback(key: &ObjectKey, code: ExitCode, ok: bool, read: ReadFn<'_>) -> Out {
    readback_with_banner("", key, code, ok, read).map(|r| (r.exit_code, r.verified_changed))
}
struct UpgradeVerdict {
    exit_code: u8,
    verified_changed: Option<bool>,
    tone: Tone,
    headline: String,
    notes: Vec<(Tone, String)>,
    readback_line: Option<String>,
    warn_unverified: Option<String>,
}
fn exit_code_num(st: std::process::ExitStatus) -> u8 {
    use std::os::unix::process::ExitStatusExt as _;
    st.code()
        .or_else(|| st.signal().map(|s| 128 + s))
        .and_then(|n| u8::try_from(n).ok())
        .unwrap_or(1)
}
fn confirmed_failure_lines(
    key: &ObjectKey,
    exit_code: u8,
    changed: bool,
    facts: &str,
) -> (Option<String>, Option<String>) {
    if exit_code == 5 {
        let vs = [
            ("id", key.id.as_str()),
            ("scope", &key.scope),
            ("err", facts),
        ];
        (None, Some(tf("dispatch.readback_unverified", &vs)))
    } else {
        (Some(format_readback_ok(key, changed, facts)), None)
    }
}
fn classify_failed_upgrade(
    key: &ObjectKey,
    native_code: u8,
    interrupted: bool,
    outcome: &ReadbackOutcome,
) -> UpgradeVerdict {
    let code_s = native_code.to_string();
    let (tone, headline_key) = if interrupted {
        (Tone::Warning, "dispatch.verdict_upgrade_interrupted")
    } else {
        (Tone::Error, "dispatch.verdict_upgrade_failed")
    };
    let headline = tf(headline_key, &[("code", code_s.as_str()), ("id", &key.id)]);
    let note_for = |changed: bool, facts: &str| {
        if changed {
            (
                Tone::Warning,
                tf1("dispatch.post_fail_changed", "facts", facts),
            )
        } else {
            (
                Tone::Muted,
                tf1("dispatch.post_fail_unchanged", "facts", facts),
            )
        }
    };
    let (verified_changed, notes, readback_line, warn_unverified) = match outcome {
        ReadbackOutcome::Verified { changed, facts } => (
            Some(false),
            vec![note_for(*changed, facts)],
            Some(format_readback_ok(key, *changed, facts)),
            None,
        ),
        ReadbackOutcome::ConfirmedFailure {
            exit_code,
            changed,
            facts,
        } => {
            let (rb, warn) = confirmed_failure_lines(key, *exit_code, *changed, facts);
            (Some(false), vec![note_for(*changed, facts)], rb, warn)
        }
        ReadbackOutcome::Unverified(_) => (
            None,
            vec![(Tone::Warning, t("dispatch.post_fail_unverified").to_owned())],
            None,
            None,
        ),
    };
    UpgradeVerdict {
        exit_code: native_code,
        verified_changed,
        tone,
        headline,
        notes,
        readback_line,
        warn_unverified,
    }
}
fn classify_upgrade_outcome(
    key: &ObjectKey,
    native_code: u8,
    interrupted: bool,
    unchanged_hint: Option<&'static str>,
    outcome: &ReadbackOutcome,
) -> UpgradeVerdict {
    if native_code != 0 {
        return classify_failed_upgrade(key, native_code, interrupted, outcome);
    }
    match outcome {
        ReadbackOutcome::Verified {
            changed: true,
            facts,
        } => UpgradeVerdict {
            exit_code: 0,
            verified_changed: Some(true),
            tone: Tone::Success,
            headline: tf(
                "dispatch.verdict_upgraded",
                &[("id", key.id.as_str()), ("facts", facts)],
            ),
            notes: Vec::new(),
            readback_line: Some(format_readback_ok(key, true, facts)),
            warn_unverified: None,
        },
        ReadbackOutcome::Verified {
            changed: false,
            facts,
        } => {
            let mut notes = vec![(Tone::Muted, t("dispatch.hint_upgrade_unchanged").to_owned())];
            notes.extend(unchanged_hint.map(|k| (Tone::Warning, t(k).to_owned())));
            UpgradeVerdict {
                exit_code: 0,
                verified_changed: Some(false),
                tone: Tone::Active,
                headline: tf(
                    "dispatch.verdict_upgrade_unchanged",
                    &[("id", key.id.as_str()), ("facts", facts)],
                ),
                notes,
                readback_line: Some(format_readback_ok(key, false, facts)),
                warn_unverified: None,
            }
        }
        ReadbackOutcome::ConfirmedFailure {
            exit_code,
            changed,
            facts,
        } => {
            let ec_s = exit_code.to_string();
            let (readback_line, warn_unverified) =
                confirmed_failure_lines(key, *exit_code, *changed, facts);
            UpgradeVerdict {
                exit_code: *exit_code,
                verified_changed: Some(false),
                tone: Tone::Error,
                headline: tf(
                    "dispatch.verdict_upgrade_anomaly",
                    &[
                        ("code", ec_s.as_str()),
                        ("id", key.id.as_str()),
                        ("facts", facts),
                    ],
                ),
                notes: Vec::new(),
                readback_line,
                warn_unverified,
            }
        }
        ReadbackOutcome::Unverified(_) => UpgradeVerdict {
            exit_code: 5,
            verified_changed: None,
            tone: Tone::Warning,
            headline: tf1("dispatch.verdict_upgrade_unverified", "id", &key.id),
            notes: Vec::new(),
            readback_line: None,
            warn_unverified: None,
        },
    }
}
fn render_native_upgrade_verdict(
    key: &ObjectKey,
    st: std::process::ExitStatus,
    code: ExitCode,
    ok: bool,
) -> io::Result<ExecutionReport> {
    let code_s = exit_code_num(st).to_string();
    let (tone, headline) = if ok {
        (
            Tone::Success,
            tf1("dispatch.verdict_native_done", "id", &key.id),
        )
    } else if util::interrupted(st) {
        (
            Tone::Warning,
            tf(
                "dispatch.verdict_upgrade_interrupted",
                &[("code", code_s.as_str()), ("id", key.id.as_str())],
            ),
        )
    } else {
        (
            Tone::Error,
            tf(
                "dispatch.verdict_upgrade_failed",
                &[("code", code_s.as_str()), ("id", key.id.as_str())],
            ),
        )
    };
    op::verdict_result(tone, &headline, st, &[], None)?;
    Ok(ExecutionReport {
        exit_code: code,
        verified_changed: None,
        banner: Some(headline),
    })
}
fn render_upgrade_verdict(
    key: &ObjectKey,
    st: std::process::ExitStatus,
    code: ExitCode,
    ok: bool,
    unchanged_hint: Option<&'static str>,
    read: ReadFn<'_>,
) -> io::Result<ExecutionReport> {
    let outcome = evaluate_readback(key, read)?;
    let native_num = if ok { 0 } else { exit_code_num(st) };
    let v = classify_upgrade_outcome(
        key,
        native_num,
        util::interrupted(st),
        unchanged_hint,
        &outcome,
    );
    if let Some(warn) = &v.warn_unverified {
        op::warning(&sanitize(warn, false))?;
    }
    op::verdict_result(
        v.tone,
        &v.headline,
        st,
        &v.notes,
        v.readback_line.as_deref(),
    )?;
    let final_code = if ok {
        ExitCode::from(v.exit_code)
    } else {
        code
    };
    Ok(ExecutionReport {
        exit_code: final_code,
        verified_changed: v.verified_changed,
        banner: Some(v.headline),
    })
}
#[cfg(test)]
mod tests;
