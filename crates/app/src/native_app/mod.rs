//! Homebrew and global Node package adapters. Native records are read directly from disk.
pub(crate) mod brew;
pub(crate) mod execution;
pub(crate) mod node;
use crate::i18n::{t, tf, tf1};
use crate::terminal::operation::{stop, stop_code};
use crate::util::{self, ok_or as ensure};
use crate::{
    dispatch::{ExecutionReport, Operation, ReadbackOutcome},
    object::ObjectKey,
    terminal::operation as op,
};
use execution::{Launch, Workspace, physical};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::process::Command;
use std::process::ExitCode;
use std::{env, fs, io, sync::Arc};
type Result<T> = std::result::Result<T, String>;
type Issue = (PathBuf, Option<String>, String);
type Opt<'a> = Option<&'a str>;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Install,
    Upgrade { latest: bool },
    Uninstall,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Manager {
    Brew,
    Npm,
    Pnpm,
}
impl Manager {
    pub(crate) fn name(self) -> &'static str {
        ["homebrew", "npm", "pnpm"][self as usize]
    }
    fn bin(self) -> &'static str {
        ["brew", "npm", "pnpm"][self as usize]
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Formula,
    Cask,
    Npm,
    Pnpm,
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct Scope(PathBuf, Kind);
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Record {
    pub(crate) key: ObjectKey,
    pub(crate) name: String,
    pub(crate) version: String,
    pub(crate) path: PathBuf,
    kind: Kind,
    pub(crate) group: Option<PathBuf>,
    pub(crate) request: Option<String>,
    members: usize,
    blocked: Option<String>,
}
impl Record {
    fn new(kind: Kind, key: ObjectKey, name: &str, ver: &str, path: PathBuf) -> Self {
        let (name, version, group, request, blocked) = (name.into(), ver.into(), None, None, None);
        Self {
            key,
            name,
            version,
            path,
            kind,
            group,
            request,
            members: 1,
            blocked,
        }
    }
    pub(crate) fn details(&self) -> String {
        let lbl = [
            "formula",
            "cask",
            t("native_app.kind.npm"),
            t("native_app.kind.pnpm"),
        ][self.kind as usize];
        format!("{lbl} · {} · {}", self.version, self.path.display())
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Snapshot {
    manager: Manager,
    entry: PathBuf,
    launch: Launch,
    scopes: Vec<Scope>,
    pub(crate) records: Vec<Record>,
    by_name: HashMap<(Kind, String), Vec<usize>>,
    issues: Vec<Issue>,
    write_block: Option<String>,
}
type SnapHead = (Manager, PathBuf, Launch);
type SnapBody = (Vec<Scope>, Vec<Record>, Vec<Issue>);
impl Snapshot {
    fn new(h: SnapHead, b: SnapBody, write_block: Option<String>) -> Self {
        let ((manager, entry, launch), (scopes, records, issues)) = (h, b);
        let mut by_name = HashMap::new();
        for (i, r) in records.iter().enumerate() {
            let key = (r.kind, native_name(manager, &r.name));
            by_name.entry(key).or_insert_with(Vec::new).push(i);
        }
        Self {
            manager,
            entry,
            launch,
            scopes,
            records,
            by_name,
            issues,
            write_block,
        }
    }
    pub(crate) fn owns_launcher(&self, idx: usize, launcher: &Path) -> bool {
        let rec = &self.records[idx];
        match rec.kind {
            Kind::Formula => launcher.canonicalize().is_ok_and(|c| {
                c.starts_with(rec.path.join("bin")) || c.starts_with(rec.path.join("sbin"))
            }),
            Kind::Cask => {
                let payload =
                    util::canon_or(Path::new(&rec.key.scope).join(&rec.name).join(&rec.version));
                launcher
                    .canonicalize()
                    .is_ok_and(|c| c.starts_with(&payload))
            }
            Kind::Npm | Kind::Pnpm => node::owns_launcher(rec, launcher),
        }
    }
    /// Checks issues, write blocks, multi-member groups and multi-keg instances (CE-E7).
    pub(crate) fn listing_limit(&self, idx: usize) -> Opt<'_> {
        let r = &self.records[idx];
        let multi = self
            .scope(&r.key)
            .is_ok_and(|s| self.matches(s, &r.name).nth(1).is_some());
        let grp = (r.members != 1).then(|| t("native_app.limit.pnpm_group"));
        let dup = multi.then(|| t("native_app.limit.multi_install"));
        let p = Path::new(&r.key.scope);
        self.issue(p, Some(&r.name))
            .or(self.write_block.as_deref())
            .or(r.blocked.as_deref())
            .or(grp)
            .or(dup)
    }
    fn issue(&self, sc: &Path, name: Opt<'_>) -> Opt<'_> {
        self.issues.iter().find_map(|(s, n, r)| {
            let eq = n
                .as_deref()
                .zip(name)
                .is_none_or(|(a, b)| a.eq_ignore_ascii_case(b));
            (s == sc && eq).then_some(r.as_str())
        })
    }
    fn scope(&self, key: &ObjectKey) -> Result<&Scope> {
        let sc = Path::new(&key.scope);
        self.scopes
            .iter()
            .find(|s| s.0 == sc)
            .ok_or_else(|| t("native_app.err.scope_changed").into())
    }
    fn matches(&self, sc: &Scope, name: &str) -> impl Iterator<Item = &Record> {
        self.by_name
            .get(&(sc.1, native_name(self.manager, name)))
            .into_iter()
            .flatten()
            .map(|&i| &self.records[i])
    }
}
fn native_name(manager: Manager, name: &str) -> String {
    if manager == Manager::Brew {
        name.to_ascii_lowercase()
    } else {
        name.into()
    }
}
#[derive(Debug)]
pub(crate) struct Notice {
    pub(crate) manager: Manager,
    pub(crate) message: String,
    pub(crate) incomplete: bool,
    pub(crate) listed: bool,
    pub(crate) target: Option<String>,
}
#[derive(Debug, Default)]
pub(crate) struct Inventory {
    workspaces: BTreeMap<Manager, Workspace>,
    entries: Vec<Arc<Snapshot>>,
    pub(crate) notices: Vec<Notice>,
}
impl Inventory {
    pub(crate) fn scan(manager: Opt<'_>) -> Self {
        std::thread::scope(|s| {
            let all = [Manager::Brew, Manager::Npm, Manager::Pnpm];
            if let Some(name) = manager {
                return all
                    .into_iter()
                    .find(|m| m.name() == name)
                    .map_or_else(Self::default, scan_manager);
            }
            let jobs = all.map(|m| s.spawn(move || scan_manager(m)));
            let mut inv = Self::default();
            for j in jobs {
                if let Ok(mut p) = j.join() {
                    inv.workspaces.append(&mut p.workspaces);
                    inv.entries.append(&mut p.entries);
                    inv.notices.append(&mut p.notices);
                }
            }
            inv
        })
    }
    pub(crate) fn available(&self) -> bool {
        let ok = |e: &Arc<Snapshot>| {
            !e.records.is_empty() || e.scopes.iter().any(|s| e.issue(&s.0, None).is_none())
        };
        self.entries.iter().any(ok)
    }
    pub(crate) fn rows(&self, id: Opt<'_>, scope: Opt<'_>) -> Vec<(Arc<Snapshot>, usize)> {
        let want = scope.map(|s| physical(Path::new(s)).unwrap_or_else(|_| PathBuf::from(s)));
        let (mut exact, mut named) = (Vec::new(), Vec::new());
        for snap in &self.entries {
            let glob =
                want.as_deref() == Some(Path::new("global")) && self.unique_global(snap.manager);
            for (idx, r) in snap.records.iter().enumerate() {
                let ok_sc = want.as_ref().is_none_or(|s| {
                    glob || s == Path::new(&r.key.scope)
                        || s == &r.path
                        || r.group.as_ref() == Some(s)
                });
                if !ok_sc {
                    continue;
                }
                if id.is_none_or(|x| x == r.key.id) {
                    exact.push((Arc::clone(snap), idx));
                } else if id == Some(r.name.as_str()) {
                    named.push((Arc::clone(snap), idx));
                }
            }
        }
        if exact.is_empty() { named } else { exact }
    }
    pub(crate) fn incomplete_for(&self, manager: Opt<'_>, target: Opt<'_>) -> bool {
        self.notices.iter().any(|n| {
            n.incomplete
                && manager.is_none_or(|m| m == n.manager.name())
                && match (n.target.as_deref(), target) {
                    (None, _) | (_, None) => true,
                    (Some(issue_name), Some(want)) => {
                        notice_matches_target(n.manager, issue_name, want)
                    }
                }
        })
    }
    fn unique_global(&self, m: Manager) -> bool {
        let n: usize = self
            .entries
            .iter()
            .filter(|e| e.manager == m)
            .map(|e| e.scopes.len())
            .sum();
        n == 1
            && !self
                .notices
                .iter()
                .any(|n| n.manager == m && n.incomplete && n.target.is_none())
    }
    fn ws(&self, m: Manager) -> Result<&Workspace> {
        self.workspaces
            .get(&m)
            .ok_or_else(|| t("native_app.err.no_verified_scope").into())
    }
    pub(crate) fn install_plan(&self, mgr: &str, spec: &str, scope: &str) -> Result<Plan> {
        let want = physical(Path::new(scope)).unwrap_or_else(|_| PathBuf::from(scope));
        let all = self.entries.iter().filter(|e| e.manager.name() == mgr);
        let pairs = all.flat_map(|e| e.scopes.iter().map(move |s| (e, s)));
        let mut hits = pairs.filter(|(e, s)| {
            s.0 == want || (want == Path::new("global") && self.unique_global(e.manager))
        });
        let (src, sc) = hits
            .next()
            .ok_or_else(|| t("native_app.err.no_install_scope"))?;
        ensure(
            hits.next().is_none(),
            t("native_app.err.multi_install_scope"),
        )?;
        let name = if matches!(sc.1, Kind::Formula | Kind::Cask) {
            brew::qualified_name(spec)?
        } else {
            node::package_spec(spec)?.0
        };
        prepare_plan(
            src,
            Action::Install,
            ObjectKey::new(mgr, spec, path_text(&sc.0)?),
            name,
            None,
        )
    }
    pub(crate) fn recheck(&self, plan: &Plan) -> Result<()> {
        let (m, ws) = (plan.before.manager, self.ws(plan.before.manager)?);
        let cur = inspect(m, &plan.before.entry, ws)?;
        let sc = cur.scope(&plan.key)?;
        let mut hits = cur.matches(sc, &plan.name);
        let old = plan.selected.map(|i| &plan.before.records[i]);
        let nm = (plan.action != Action::Install).then_some(plan.name.as_str());
        let bad = cur.launch != plan.before.launch
            || cur.issue(&sc.0, nm).is_some()
            || hits.next() != old
            || hits.next().is_some()
            || (plan.action == Action::Install
                && brew_install_occupied(plan.before.manager, &sc.0, &plan.name)?);
        ensure(!bad, t("native_app.err.changed_after_preview"))
    }
    fn cwd(&self, plan: &Plan) -> Result<PathBuf> {
        match plan.before.manager {
            Manager::Brew => env::current_dir().map_err(|e| e.to_string()),
            m => Ok(self.ws(m)?.cwd.clone()),
        }
    }
    #[cfg(test)]
    pub(crate) fn command(&self, plan: &Plan) -> Result<std::process::Command> {
        Ok(plan.before.launch.command(&self.cwd(plan)?, &plan.args))
    }
    pub(crate) fn deliver(
        &self,
        act: &str,
        pl: &Plan,
        prev: bool,
        pause: bool,
    ) -> io::Result<ExitCode> {
        self.deliver_report(act, pl, prev, pause)
            .map(|r| r.exit_code)
    }
    pub(crate) fn deliver_report(
        &self,
        act: &str,
        pl: &Plan,
        prev: bool,
        pause: bool,
    ) -> io::Result<ExecutionReport> {
        const AMBIENT: &str = "HOME PWD PATH TERM USER LOGNAME LANG LC_ALL LC_CTYPE \
            XDG_CONFIG_HOME XDG_DATA_HOME XDG_CACHE_HOME XDG_STATE_HOME";
        let cwd = match self.cwd(pl) {
            Ok(c) => c,
            Err(r) => return crate::dispatch::stop_report(&r),
        };
        let keys = pl.before.launch.env.keys();
        let mut env: Vec<_> = keys
            .filter_map(|k| k.to_str())
            .filter(|k| !AMBIENT.split_whitespace().any(|a| a == *k))
            .collect();
        if pl.before.manager == Manager::Brew && !env.contains(&"HOMEBREW_PREFIX") {
            env.push("HOMEBREW_PREFIX");
        }
        let head = (act, &pl.key, pl.effects());
        let mut oper = Operation::new(head, (&pl.before.launch, &cwd, &pl.args), (false, &env))
            .with_action_id(act);
        if matches!(pl.action, Action::Upgrade { .. }) {
            let hint = (pl.before.manager == Manager::Pnpm
                && pl.action == Action::Upgrade { latest: false })
            .then_some("native_app.hint.pnpm_latest");
            oper = oper.with_upgrade(hint);
        }
        let chk = || pl.warning.clone().map_or_else(|| self.recheck(pl), Err);
        let obs = || {
            let ws = match self.ws(pl.before.manager) {
                Ok(w) => w,
                Err(e) => return ReadbackOutcome::Unverified(e),
            };
            let snap = match inspect(pl.before.manager, &pl.before.entry, ws) {
                Ok(s) => s,
                Err(e) => return ReadbackOutcome::Unverified(e),
            };
            observe_plan_outcome(pl, &snap)
        };
        let report = oper.run_plan_report(prev, chk, Some(&obs))?;
        if pause {
            op::return_if_needed(report.verified_changed.unwrap_or(prev))?;
        }
        Ok(report)
    }
    pub(crate) fn install_direct(mgr: &str, id: &str, sc: &str, pv: bool) -> io::Result<ExitCode> {
        let (inv, nb) = (Self::scan(Some(mgr)), t("native_app.err.no_native_bin"));
        for n in &inv.notices {
            let msg = tf(
                "native_app.notice.pending",
                &[("manager", n.manager.name()), ("msg", &n.message)],
            );
            let _ = stop(&msg);
        }
        if inv.entries.is_empty() && inv.notices.iter().any(|n| n.message == nb) {
            return stop_code(6, nb);
        }
        match inv.install_plan(mgr, id, sc) {
            Ok(p) => inv.deliver("install", &p, pv, false),
            Err(r) => stop_code(4, &r),
        }
    }
}
fn notice_matches_target(manager: Manager, issue_name: &str, want: &str) -> bool {
    match manager {
        Manager::Brew => {
            issue_name.eq_ignore_ascii_case(want)
                || want
                    .rsplit_once('/')
                    .is_some_and(|(_, leaf)| issue_name.eq_ignore_ascii_case(leaf))
        }
        Manager::Npm | Manager::Pnpm => {
            issue_name == want || node::package_spec(want).is_ok_and(|(pkg, _)| pkg == issue_name)
        }
    }
}
fn scan_manager(m: Manager) -> Inventory {
    let (mut inv, srcs) = (Inventory::default(), candidates(m));
    let mut add = |message, listed, target| {
        inv.notices.push(Notice {
            manager: m,
            message,
            incomplete: true,
            listed,
            target,
        });
    };
    if srcs.is_empty() {
        // An absent manager cannot contribute another target. A failed scan can.
        let missing = t("native_app.err.no_native_bin").into();
        inv.notices.push(Notice {
            manager: m,
            message: missing,
            incomplete: false,
            listed: false,
            target: None,
        });
        return inv;
    }
    let ws = match Workspace::open() {
        Ok(w) => inv.workspaces.entry(m).or_insert(w),
        Err(r) => {
            add(r, false, None);
            return inv;
        }
    };
    for entry in srcs {
        let snap = match inspect(m, &entry, ws) {
            Ok(s) => s,
            Err(r) => {
                add(format!("{} · {r}", entry.display()), false, None);
                continue;
            }
        };
        let dup = |o: &Arc<Snapshot>| {
            o.manager == m && o.scopes == snap.scopes && o.records == snap.records
        };
        if inv.entries.iter().any(dup) {
            continue;
        }
        for (sc, n, r) in &snap.issues {
            let mid = n.as_deref().map_or(String::new(), |n| format!(" · {n}"));
            let msg = format!("{} · {}{mid} · {r}", entry.display(), sc.display());
            let listed = snap
                .records
                .iter()
                .any(|rec| Path::new(&rec.key.scope) == sc);
            add(msg, listed, n.clone());
        }
        inv.entries.push(Arc::new(snap));
    }
    inv
}
fn candidates(m: Manager) -> Vec<PathBuf> {
    let split = |p: std::ffi::OsString| env::split_paths(&p).collect();
    let mut dirs: Vec<_> = env::var_os("PATH").map_or_else(Vec::new, split);
    let fb = || util::env_path("HOME").map(|h| h.join(".local/share"));
    let data = util::env_path("XDG_DATA_HOME").or_else(fb);
    if let Some(d) = util::env_path("MISE_DATA_DIR").or_else(|| data.map(|b| b.join("mise"))) {
        if m == Manager::Npm {
            dirs.push(d.join("installs/node/global/bin"));
        } else if m == Manager::Pnpm {
            dirs.push(d.join("installs/pnpm/latest"));
        }
    }
    let mut seen = BTreeSet::new();
    let keep = |e: &PathBuf| {
        let nf = io::ErrorKind::NotFound;
        !e.symlink_metadata().is_err_and(|x| x.kind() == nf) && seen.insert(e.clone())
    };
    let abs = |d: &PathBuf| d.is_absolute() && !d.ends_with("mise/shims");
    let it = dirs.into_iter().filter(abs).map(|d| d.join(m.bin()));
    it.filter(keep).collect()
}
fn inspect(m: Manager, entry: &Path, ws: &Workspace) -> Result<Snapshot> {
    match m {
        Manager::Brew => brew::inspect(entry, ws),
        Manager::Npm => node::npm(entry, ws),
        Manager::Pnpm => node::pnpm(entry, ws),
    }
}
#[derive(Debug)]
pub(crate) struct Plan {
    before: Arc<Snapshot>,
    pub(crate) key: ObjectKey,
    name: String,
    action: Action,
    pub(crate) args: Vec<String>,
    selected: Option<usize>,
    pub(crate) warning: Option<String>,
}
impl Plan {
    pub(crate) fn for_record(before: &Arc<Snapshot>, idx: usize, act: Action) -> Result<Self> {
        let r = &before.records[idx];
        prepare_plan(before, act, r.key.clone(), &r.name, Some(idx))
    }
    pub(crate) fn command_line(&self) -> String {
        self.before.launch.preview(&self.args)
    }
    pub(crate) fn effects(&self) -> &'static str {
        match (self.before.manager, self.action) {
            (Manager::Brew, Action::Uninstall) => t("native_app.effects.brew_uninstall"),
            (Manager::Brew, _) => t("native_app.effects.brew"),
            (Manager::Npm, _) => t("native_app.effects.npm"),
            (Manager::Pnpm, Action::Upgrade { latest: true }) => {
                t("native_app.effects.pnpm_latest")
            }
            (Manager::Pnpm, _) => t("native_app.effects.pnpm"),
        }
    }
}
fn brew_install_occupied(manager: Manager, scope_root: &Path, name: &str) -> Result<bool> {
    if manager == Manager::Brew {
        util::present(&scope_root.join(name))
    } else {
        Ok(false)
    }
}
fn prepare_plan(
    b: &Arc<Snapshot>,
    act: Action,
    key: ObjectKey,
    nm: &str,
    sel: Option<usize>,
) -> Result<Plan> {
    let sc = b.scope(&key)?;
    if let Some(r) = b.issue(&sc.0, (act != Action::Install).then_some(nm)) {
        return Err(crate::i18n::tf2(
            "native_app.err.source_pending",
            "scope",
            &util::disp(&sc.0),
            "reason",
            r,
        ));
    }
    let mut hits = b.matches(sc, nm);
    let first = hits.next();
    ensure(hits.next().is_none(), t("native_app.limit.multi_install"))?;
    let disk = act == Action::Install && brew_install_occupied(b.manager, &sc.0, nm)?;
    match (act, first) {
        (Action::Install, Some(_)) => return Err(t("native_app.err.target_exists").into()),
        (Action::Install, None) if disk => return Err(t("native_app.err.target_exists").into()),
        (Action::Upgrade { .. } | Action::Uninstall, None) => {
            return Err(t("native_app.err.target_pending").into());
        }
        (_, Some(r)) if r.key != key || r.members != 1 || r.blocked.is_some() => {
            let fb = || t("native_app.err.id_or_group_pending").into();
            return Err(r.blocked.clone().unwrap_or_else(fb));
        }
        _ => {}
    }
    let ok_l = act != (Action::Upgrade { latest: true }) || sc.1 == Kind::Pnpm;
    ensure(ok_l, t("native_app.err.latest_pnpm_only"))?;
    let is_b = matches!(sc.1, Kind::Formula | Kind::Cask);
    let (args, warning) = if is_b {
        (brew::command(sc, act, &key.id)?, None)
    } else {
        (node::command(sc, act, &key.id), b.write_block.clone())
    };
    let (before, name, action, selected) = (Arc::clone(b), nm.into(), act, sel);
    Ok(Plan {
        before,
        key,
        name,
        action,
        args,
        selected,
        warning,
    })
}
#[cfg(test)]
fn observe_plan(plan: &Plan, after: &Snapshot) -> Result<(bool, String)> {
    match observe_plan_outcome(plan, after) {
        ReadbackOutcome::Verified { changed, facts } => Ok((changed, facts)),
        ReadbackOutcome::ConfirmedFailure { facts, .. } | ReadbackOutcome::Unverified(facts) => {
            Err(facts)
        }
    }
}
fn observe_plan_outcome(plan: &Plan, after: &Snapshot) -> ReadbackOutcome {
    let sc = match after.scope(&plan.key) {
        Ok(s) => s,
        Err(e) => return ReadbackOutcome::Unverified(e),
    };
    if let Some(r) = after.issue(&sc.0, Some(&plan.name)) {
        return ReadbackOutcome::Unverified(r.into());
    }
    let mut hits = after.matches(sc, &plan.name);
    let row = hits.next();
    let id_ok =
        !matches!(sc.1, Kind::Formula | Kind::Cask) || row.is_none_or(|r| r.key.id == plan.key.id);
    let ok =
        hits.next().is_none() && id_ok && row.is_none_or(|r| r.members == 1 && r.blocked.is_none());
    if !ok {
        return ReadbackOutcome::Unverified(t("native_app.err.instance_unverified").into());
    }
    let old = plan.selected.map(|i| &plan.before.records[i]);
    match (plan.action, old, row) {
        (Action::Uninstall, Some(o), None) => {
            let p = matches!(o.kind, Kind::Formula | Kind::Cask)
                .then(|| sc.0.join(&o.name))
                .unwrap_or_else(|| o.path.clone());
            match util::present(&p) {
                Err(e) => ReadbackOutcome::Unverified(e),
                Ok(true) => ReadbackOutcome::Verified {
                    changed: false,
                    facts: t("native_app.obs.record_removed_path_exists").into(),
                },
                Ok(false) => {
                    let k = ["native_app.obs.removed", "native_app.obs.cask_removed"];
                    ReadbackOutcome::Verified {
                        changed: true,
                        facts: t(k[usize::from(sc.1 == Kind::Cask)]).into(),
                    }
                }
            }
        }
        (Action::Install, _, Some(r)) => {
            if !matches!(sc.1, Kind::Formula | Kind::Cask)
                && let Some(want) = node::exact_version(&plan.key.id)
                && r.version != want
            {
                let vs = [("want", want), ("got", r.version.as_str())];
                return ReadbackOutcome::ConfirmedFailure {
                    exit_code: 5,
                    changed: true,
                    facts: tf("native_app.err.version_mismatch", &vs),
                };
            }
            let d = r.details();
            ReadbackOutcome::Verified {
                changed: true,
                facts: tf1("native_app.obs.installed", "details", &d),
            }
        }
        (Action::Install, _, None) => ReadbackOutcome::Verified {
            changed: false,
            facts: t("native_app.obs.install_missing").into(),
        },
        (Action::Upgrade { .. }, Some(o), Some(r)) if o.version != r.version => {
            let det = r.details();
            let vs = [
                ("old", o.version.as_str()),
                ("new", &r.version),
                ("details", &det),
            ];
            ReadbackOutcome::Verified {
                changed: true,
                facts: tf("native_app.obs.upgraded", &vs),
            }
        }
        (Action::Upgrade { .. }, _, Some(r)) => {
            let d = r.details();
            ReadbackOutcome::Verified {
                changed: false,
                facts: tf1("native_app.obs.unchanged", "details", &d),
            }
        }
        (Action::Upgrade { .. }, _, None) => ReadbackOutcome::ConfirmedFailure {
            exit_code: 5,
            changed: true,
            facts: t("native_app.obs.upgrade_missing").into(),
        },
        (Action::Uninstall, _, _) => ReadbackOutcome::Verified {
            changed: false,
            facts: t("native_app.obs.still_present").into(),
        },
    }
}
fn is_exec(p: &Path) -> Result<()> {
    let m = p.metadata().map_err(|e| e.to_string())?;
    let ok = m.is_file() && m.permissions().mode() & 0o111 != 0;
    ensure(ok, t("native_app.err.not_executable"))
}
fn read_json(p: &Path) -> Result<Value> {
    let raw = util::read_regular_limited(p, 2 << 20)?;
    serde_json::from_str(&raw)
        .map_err(|_| tf1("native_app.err.invalid_json", "path", &util::disp(p)))
}
fn path_text(p: &Path) -> Result<&str> {
    let ok = |t: &&str| !t.chars().any(char::is_control);
    p.to_str()
        .filter(ok)
        .ok_or_else(|| t("native_app.err.invalid_path_chars").into())
}
fn leaf(p: &Path) -> Result<&str> {
    p.file_name()
        .and_then(std::ffi::OsStr::to_str)
        .ok_or_else(|| t("native_app.err.read_dir_name").into())
}
fn strict_child(p: &Path, root: &Path) -> Result<PathBuf> {
    let c = fs::canonicalize(p).map_err(|e| e.to_string())?;
    ensure(
        c != root && c.starts_with(root),
        t("native_app.err.record_outside_scope"),
    )?;
    Ok(c)
}
fn plain_component(t: &str) -> bool {
    let ok = |b: u8| b.is_ascii_alphanumeric() || b"._+-@,".contains(&b);
    t.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric) && t.bytes().all(ok)
}
#[cfg(test)]
mod cask_tests;
#[cfg(test)]
#[path = "../../tests/unit/native_index.rs"]
mod index_tests;
#[cfg(test)]
pub(crate) mod tests;
