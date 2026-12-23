//! Individual skill commands (`mo skill`), shared inventory, and `gh-skill` installation.
mod change;
mod doctor;
mod gh;
pub(crate) mod hosted;
pub(crate) mod invocation;
pub(crate) mod pack;
mod pack_browse;
mod shared;
pub(crate) mod vercel;
use crate::cli::{self, Context, ObjectArgs, SkillCommand, SkillMode};
use crate::dispatch::{self, Identity, Worktree};
use crate::i18n::{t, tf, tf1};
use crate::native_app::execution::{Launch, Workspace, environment};
use crate::terminal::operation;
use crate::terminal::operation::{stop, stop_code};
use crate::terminal::picker::{self, ActionItem};
use crate::terminal::presentation::tty;
use crate::util::{self, disp, jstr, need, ok_or};
use crate::{catalog, output};
use change::{Change, Target, change, change_report};
use gh::install_gh;
use std::collections::{HashMap, HashSet};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::{env, fs, process::ExitCode};
use vercel::{Member, names, read_head, skill_name, vercel_name};
pub(crate) const GH: &str = "gh-skill";
pub(crate) const VERCEL: &str = "skills";
type Res<T = ()> = Result<T, String>;
type Io = io::Result<ExitCode>;
#[derive(Clone, Debug, PartialEq, Eq)]
struct Scope {
    cwd: Identity,
    skills: PathBuf,
    start: Identity,
    worktree: Option<Worktree>,
}
impl Scope {
    fn user(home: Identity) -> Self {
        let skills = home.path.join(".agents/skills");
        Self {
            cwd: home.clone(),
            skills,
            start: home,
            worktree: None,
        }
    }
    fn from_worktree(wt: Worktree, start: Identity) -> Self {
        let skills = wt.root.path.join(".agents/skills");
        Self {
            cwd: wt.root.clone(),
            skills,
            start,
            worktree: Some(wt),
        }
    }
    fn resolve(val: &str, ctx: Context<'_>) -> Res<Self> {
        let valid = matches!(val, "user" | "global" | "project") || Path::new(val).is_absolute();
        ok_or(valid, t("skill.err_invalid_scope"))?;
        let home = dispatch::home()?;
        let user = home.path.join(".agents/skills");
        if matches!(val, "user" | "global") || Path::new(val) == user {
            return Ok(Self::user(home));
        }
        let start = dispatch::cwd(ctx)?;
        let wt = dispatch::worktree(&start.path, &home.path)?;
        let root = wt.root.path.join(".agents/skills");
        ok_or(
            val == "project" || Path::new(val) == root,
            t("skill.err_scope_choices"),
        )?;
        Ok(Self::from_worktree(wt, start))
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Skill {
    name: String,
    manager: &'static str,
    source: String,
    version: String,
    path: PathBuf,
    root: PathBuf,
}
// Keep duplicate keys distinct from absent ones, even if both records are identical.
fn unique_by<'a, T, K: Eq + std::hash::Hash>(
    items: impl IntoIterator<Item = &'a T>,
    key: impl Fn(&'a T) -> K,
) -> HashMap<K, Option<&'a T>> {
    let mut index = HashMap::new();
    for item in items {
        index
            .entry(key(item))
            .and_modify(|v| *v = None)
            .or_insert(Some(item));
    }
    index
}
impl Skill {
    pub(crate) fn new(
        name: String,
        manager: &'static str,
        source: String,
        (path, root): (PathBuf, PathBuf),
    ) -> Self {
        Self {
            name,
            manager,
            source,
            version: String::new(),
            path,
            root,
        }
    }
    fn matches(&self, sel: &ObjectArgs, scopes: &[Scope], mode: Option<SkillMode>) -> bool {
        let (manager, id, scope) = sel.parts();
        let in_scope = |v: &str| match v {
            "user" | "global" | "project" => scopes
                .iter()
                .any(|sc| sc.skills == self.root && sc.worktree.is_some() == (v == "project")),
            _ => v == self.root.to_string_lossy(),
        };
        id.is_none_or(|n| self.name == n)
            && manager.is_none_or(|m| self.manager == m)
            && scope.is_none_or(in_scope)
            && mode.is_none_or(|m| match m {
                SkillMode::Auto => self.mode() == "auto",
                SkillMode::Manual => self.mode() == "manual",
            })
    }
    fn mode(&self) -> &'static str {
        invocation::frontmatter_mode(&self.path)
    }
    fn cells(&self, home: &Path, raw_scope: bool) -> Vec<String> {
        let ch = match (raw_scope, self.manager) {
            (false, "disk") => ".agents",
            _ => self.manager,
        };
        let ver = [&self.version, "—"][usize::from(self.version.is_empty())];
        let src = [&self.source, "—"][usize::from(self.source == t("skill.unverified"))];
        let root = match self.root.strip_prefix(home) {
            Ok(x) if !raw_scope => format!("~/{}", x.display()),
            _ => disp(&self.root),
        };
        vec![
            self.name.clone(),
            ch.into(),
            self.mode().into(),
            ver.into(),
            src.into(),
            root,
        ]
    }
    fn line(&self) -> String {
        let ver = [&self.version, t("skill.unverified")][usize::from(self.version.is_empty())];
        let (qn, qr, path) = (
            util::shell_arg(&self.name),
            util::shell_arg(&disp(&self.root)),
            disp(&self.path),
        );
        let vs = [
            ("name", self.name.as_str()),
            ("manager", self.manager),
            ("source", &self.source),
            ("version", ver),
            ("path", &path),
            ("qname", &qn),
            ("qroot", &qr),
        ];
        tf("skill.detail_line", &vs)
    }
}
pub(crate) fn run(c: Option<&SkillCommand>, ctx: Context<'_>) -> Io {
    let Some(inner) = c else {
        return match read_skills(&ObjectArgs::default(), false, None, ctx) {
            Ok(code) => code,
            Err(e) if cli::output_format() != operation::OutputFormat::Text => stop(&e),
            Err(e) => dispatch::print(&tf1("cap_skills.source_unverified", "err", &e))
                .map(|()| ExitCode::SUCCESS),
        };
    };
    let res = match inner {
        SkillCommand::List { args, mode } => read_skills(&args.resolve(), false, *mode, ctx),
        SkillCommand::Show(args) => read_skills(&args.resolve(), true, None, ctx),
        SkillCommand::Install { write: w, source } => pack::install_cap(
            &w.args.resolve(),
            pack::Install::Skill(source.as_deref()),
            w.preview,
            ctx,
        ),
        SkillCommand::Upgrade(w) => change(
            &w.args.resolve(),
            Target::Skill,
            Change::Upgrade,
            w.preview,
            ctx,
        ),
        SkillCommand::Uninstall {
            write: w,
            all_agents,
        } => change(
            &w.args.resolve(),
            Target::Skill,
            Change::Uninstall {
                all_agents: *all_agents,
            },
            w.preview,
            ctx,
        ),
        SkillCommand::Doctor { fix, preview } => doctor::run(*fix, *preview, ctx),
    };
    res.unwrap_or_else(|e| stop(&e))
}
fn read_skills(tgt: &ObjectArgs, show: bool, mode: Option<SkillMode>, ctx: Context<'_>) -> Res<Io> {
    let (_, id, sc) = tgt.parts();
    let bad = id.is_some_and(|n| n.is_empty() || n.contains('/'));
    ok_or(!bad, t("cap_skills.err_find_by_skill_name"))?;
    let home = dispatch::home()?;
    let cdir = invocation::codex_skills_dir(&home.path);
    let is_cx = |s: &str| {
        let d = Path::new(s);
        d == cdir
            || d == home.path.join(".codex/skills")
            || cdir
                .canonicalize()
                .is_ok_and(|p| d.canonicalize().is_ok_and(|r| r == p))
    };
    let (scopes, scope_notices) = if sc.is_some_and(is_cx) {
        (Vec::new(), Vec::new())
    } else {
        let abs = sc.is_some_and(|s| Path::new(s).is_absolute());
        if let Some(s) = sc.filter(|_| !abs && show) {
            Scope::resolve(s, ctx)?;
        }
        let (mut s, ns) = shared::resolve_scopes(if abs || show { None } else { sc }, ctx)?;
        if let Some(p) = sc.filter(|_| abs && !show) {
            s.retain(|x| x.skills == Path::new(p));
        }
        (s, ns)
    };
    Ok(view_inventory(
        (tgt, &scopes, &scope_notices),
        (&home.path, show, mode),
        ctx,
    ))
}
fn launch(mgr: &str, sc: &Scope, prog: Option<&Identity>) -> Res<Launch> {
    const KEYS: &str = "PATH TMPDIR GH_TOKEN GITHUB_TOKEN GH_CONFIG_DIR GH_HOST";
    let bin = match mgr {
        GH => "gh",
        VERCEL => "skills",
        _ => return Err(t("skill.err_choose_manager").into()),
    };
    let program = match prog {
        Some(p) => p.path.clone(),
        None => dispatch::executable(bin, &["shims"])?.path,
    };
    let mut env = environment(&sc.cwd.path)?;
    for k in KEYS.split(' ').take([2, 6][usize::from(mgr == GH)]) {
        if let Some(v) = env::var_os(k) {
            env.insert(k.into(), v);
        }
    }
    Ok(Launch::with_env(program, env))
}
fn query(ln: &Launch, sc: &Scope, args: &[String], gh: bool) -> Res<String> {
    let mut cmd = ln.clone();
    let ws;
    if gh {
        ws = Workspace::open()?;
        cmd.env.insert(
            "XDG_STATE_HOME".into(),
            ws.scratch_dir("gh-state")?.into_os_string(),
        );
    }
    let vars = [
        "DISABLE_TELEMETRY NO_COLOR",
        "GH_PROMPT_DISABLED GH_NO_UPDATE_NOTIFIER GH_NO_EXTENSION_UPDATE_NOTIFIER",
    ][usize::from(gh)];
    for k in vars.split(' ') {
        cmd.env.insert(k.into(), "1".into());
    }
    dispatch::query(&cmd, &sc.cwd.path, args)
}
fn skill_md_ok(p: &Path) -> Res<bool> {
    let mf = p.join("SKILL.md");
    match mf.metadata() {
        Ok(m) => Ok(m.is_file()),
        Err(e) if util::is_dangling_err(&e) => Ok(false),
        Err(e) => Err(format!("{} · {e}", disp(&mf))),
    }
}
fn gh_rows(ln: &Launch, sc: &Scope, manual: bool) -> Res<Vec<Skill>> {
    if !util::present(&sc.skills)? {
        return Ok(Vec::new());
    }
    let dir = sc.skills.to_string_lossy();
    let flds = "skillName,sourceURL,scope,version,pinned,path";
    let args = ["skill", "list", "--dir", &dir, "--json", flds].map(str::to_owned);
    let err = "skill.err_catalog_unverified";
    let val = util::parse_json_strict(&query(ln, sc, &args, true)?).map_err(|_| t(err))?;
    let mut out = Vec::new();
    for r in need(val.as_array(), "skill.err_catalog_not_array")? {
        let n = need(jstr(r, "skillName"), err)?;
        let s = need(r["sourceURL"].as_str(), err)?;
        let mut p = PathBuf::from(need(jstr(r, "path"), err)?);
        if p.file_name().is_some_and(|f| f == "SKILL.md") {
            p.pop();
        }
        if p.parent() == Some(&sc.skills) && skill_md_ok(&p)? && (manual || !s.is_empty()) {
            let ver = jstr(r, "version").unwrap_or_default().into();
            out.push(Skill {
                name: n.into(),
                manager: GH,
                source: s.into(),
                version: ver,
                path: p,
                root: sc.skills.clone(),
            });
        }
    }
    Ok(out)
}
fn disk(root: &Path, mgr: &'static str, known: &HashSet<&Path>) -> Vec<Skill> {
    let mut rows = Vec::new();
    for e in fs::read_dir(root).into_iter().flatten().flatten() {
        let p = e.path();
        if known.contains(p.as_path()) {
            continue;
        }
        let mf = p.join("SKILL.md");
        if mf.is_file() {
            let hd = read_head(&mf).ok().and_then(|s| skill_name(&s));
            let n = hd.unwrap_or_else(|| e.file_name().to_string_lossy().into_owned());
            rows.push(Skill::new(
                n,
                mgr,
                t("skill.unverified").into(),
                (p, root.into()),
            ));
        }
    }
    rows
}
fn inventory(
    scs: &[Scope],
    home: &Path,
    sel: Option<&str>,
) -> (Vec<Skill>, Vec<(&'static str, String)>) {
    let prog = dispatch::executable("gh", &["shims"]);
    let (mut native, mut notices, mut rows) = std::thread::scope(|s| {
        let gh = s.spawn(|| {
            let (mut rows, mut errors) = (Vec::new(), Vec::new());
            if let Ok(p) = &prog {
                for sc in scs {
                    match launch(GH, sc, Some(p)).and_then(|l| gh_rows(&l, sc, false)) {
                        Ok(v) => rows.extend(v),
                        Err(e) => errors.push((GH, e)),
                    }
                }
            }
            (rows, errors)
        });
        let codex = invocation::codex_skills_dir(home);
        let rows = disk(&codex, "codex", &HashSet::new());
        let (mut native, mut notices) = (Vec::new(), Vec::new());
        for sc in scs {
            match shared::vercel_rows(sc, shared::Selection::Read(None)) {
                Ok(v) => native.extend(v),
                Err(e) => notices.push((VERCEL, e)),
            }
        }
        if let Ok((ok, errors)) = gh.join() {
            native.extend(ok);
            notices.extend(errors);
        }
        (native, notices, rows)
    });
    let known = native.iter().map(|r| r.path.as_path()).collect();
    rows.extend(scs.iter().flat_map(|sc| disk(&sc.skills, "disk", &known)));
    rows.append(&mut native);
    if let Err(e) = prog
        && (sel == Some(GH) || (sel.is_none() && rows.is_empty()))
    {
        notices.push((GH, e));
    }
    notices.sort();
    notices.dedup();
    rows.sort_by(|a, b| (&a.source, &a.name, &a.path).cmp(&(&b.source, &b.name, &b.path)));
    (rows, notices)
}
fn command(prefix: &str, args: &[String]) -> String {
    let quoted: Vec<_> = args.iter().map(|arg| util::shell_arg(arg)).collect();
    format!("{prefix} {}", quoted.join(" "))
}
fn open_skill(
    row: &Skill,
    scs: &[Scope],
    home: &Path,
    ctx: Context<'_>,
) -> io::Result<picker::Flow> {
    let mut current = row.clone();
    let mut banner = None::<String>;
    let mut reloaded = false;
    loop {
        let mut notes = Vec::new();
        notes.extend(banner.as_deref().map(dispatch::banner_line));
        let ver = if current.version.is_empty() {
            "—"
        } else {
            &current.version
        };
        let src = if current.source == t("skill.unverified") {
            "—"
        } else {
            &current.source
        };
        let fs = [
            (t("skill.col_version"), ver.to_owned()),
            (t("skill.col_channel"), current.manager.to_owned()),
            (t("skill.col_source"), src.to_owned()),
            (t("skill.col_location"), disp(&current.path)),
        ];
        notes.extend(picker::field_notes(&fs));
        let mut acts = Vec::new();
        let names = std::slice::from_ref(&current.name);
        let change_action = match current.manager {
            _ if current.source == t("skill.unverified") => None,
            GH => {
                let args = change::upgrade_args(names, &current.root);
                acts.push(
                    ActionItem::new(t("skill.act_update"))
                        .key('u')
                        .preview(command("gh", &args)),
                );
                Some(Change::Upgrade)
            }
            VERCEL => {
                let args =
                    change::remove_args(names, false, current.root == home.join(".agents/skills"));
                acts.push(
                    ActionItem::new(t("skill.act_remove"))
                        .key('d')
                        .danger()
                        .preview(command("npx skills", &args)),
                );
                Some(Change::Uninstall { all_agents: false })
            }
            _ => None,
        };
        let cmp = acts.len();
        acts.extend([
            ActionItem::new(t("skill.act_host_config")).key('c'),
            ActionItem::new(t("skill.act_back")),
        ]);
        let mut did_write = false;
        while let Some(i) = picker::dock(&notes, &acts, &current.name)? {
            if i == cmp {
                let ls = invocation::guidance(&[&current], home).unwrap_or_else(|e| vec![e]);
                picker::message(t("skill.title_source_host_config"), &ls)?;
            } else if i == 0
                && let Some(action) = change_action
            {
                let s = ObjectArgs::of(current.manager, &current.name, &disp(&current.root));
                let report = change_report(&s, Target::Skill, action, false, ctx)
                    .unwrap_or_else(|e| dispatch::stop_report(&e))?;
                operation::return_if_needed(report.verified_changed.unwrap_or(false))?;
                banner = report.banner;
                reloaded = true;
                did_write = true;
                break;
            } else {
                break;
            }
        }
        if !did_write {
            return Ok(if reloaded {
                picker::Flow::Reload
            } else {
                picker::Flow::Stay
            });
        }
        let (rows, _) = inventory(scs, home, Some(current.manager));
        let next = rows.into_iter().find(|r| {
            r.manager == current.manager && r.name == current.name && r.root == current.root
        });
        let Some(fresh) = next else {
            return Ok(picker::Flow::Reload);
        };
        current = fresh;
    }
}
fn view_inventory(
    (sel, scs, scope_notices): (&ObjectArgs, &[Scope], &[String]),
    (home, show, mode): (&Path, bool, Option<SkillMode>),
    ctx: Context<'_>,
) -> Io {
    let col_keys = [
        "skill.col_skill",
        "skill.col_channel",
        "skill.col_mode",
        "skill.col_version",
        "skill.col_source",
        "skill.col_scope",
    ];
    let keep = |r: &Skill| r.matches(sel, scs, mode);
    if tty() && !show {
        let cols = col_keys.map(t);
        let load = || {
            let (mut rows, _) = inventory(scs, home, sel.manager.as_deref());
            rows.retain(keep);
            Ok(rows)
        };
        let cell = |r: &Skill| r.cells(home, false);
        let open = |r: &Skill| open_skill(r, scs, home, ctx);
        picker::browse_table(t("skill.title_inventory"), &cols, false, load, cell, open)?;
        return Ok(ExitCode::SUCCESS);
    }
    let (all, mut notices) = inventory(scs, home, sel.manager.as_deref());
    notices.extend(scope_notices.iter().map(|n| ("project", n.clone())));
    let rows: Vec<_> = all.iter().filter(|r| keep(r)).collect();
    for (m, r) in &notices {
        let msg = output::sanitize(&format!("{m} · {r}"), false);
        writeln!(io::stderr(), "{msg}")?;
    }
    if show && let [row] = rows.as_slice() {
        let same: Vec<_> = all
            .iter()
            .filter(|e| e.name == row.name && *e != *row)
            .collect();
        let inv = invocation::lines(row, home);
        if cli::output_format() != operation::OutputFormat::Text {
            let sm: Vec<_> = same.iter().map(|o| o.line()).collect();
            let doc = serde_json::json!({
                "name": row.name, "manager": row.manager, "mode": row.mode(),
                "source": row.source, "version": row.version, "path": disp(&row.path),
                "scope": disp(&row.root), "same_name": sm, "hosts": inv
            });
            return operation::emit_structured(&doc).map(|()| ExitCode::SUCCESS);
        }
        let cat = catalog::builtin().map_err(io::Error::other)?;
        dispatch::print(&row.line())?;
        dispatch::print(&cat.skill_discovery)?;
        for o in same {
            dispatch::print(&tf1("skill.same_name_line", "line", &o.line()))?;
        }
        inv.iter().try_for_each(|l| dispatch::print(l))?;
        return Ok(ExitCode::SUCCESS);
    }
    if !show && cli::output_format() != operation::OutputFormat::Text {
        let cells: Vec<_> = rows.iter().map(|r| r.cells(home, true)).collect();
        cli::output_format().emit_keys(&col_keys, &cells)?;
        return Ok(ExitCode::SUCCESS);
    }
    if !(show && cli::output_format() != operation::OutputFormat::Text) {
        rows.iter().try_for_each(|r| dispatch::print(&r.line()))?;
        if rows.is_empty() {
            dispatch::print(t("skill.empty_local"))?;
        }
    }
    if show {
        stop_code(
            if rows.len() > 1 { 3 } else { 4 },
            t("skill.err_missing_or_ambiguous"),
        )
    } else {
        Ok(ExitCode::SUCCESS)
    }
}
fn catalog(ln: &Launch, sc: &Scope, mgr: &str, src: &str) -> Res<Vec<Member>> {
    let dir = sc.skills.to_string_lossy().into_owned();
    let mut args: Vec<String> = if mgr == GH {
        ["skill", "install", src, "--dir", &dir]
            .map(str::to_owned)
            .into()
    } else {
        ["add", src, "--list"].map(str::to_owned).into()
    };
    if mgr == GH && Path::new(src).is_absolute() {
        args.push("--from-local".into());
    }
    names(&query(ln, sc, &args, mgr == GH)?, mgr)
}
fn package(mgr: &str, src: &str, sc: &Scope) -> Res<Io> {
    if !Path::new(src).is_absolute() {
        let n = t("skill.notice_network_query");
        let w = match cli::output_format() {
            operation::OutputFormat::Text => dispatch::print(n),
            _ => writeln!(io::stderr(), "{n}"),
        };
        w.map_err(|e| e.to_string())?;
    }
    let rows = catalog(&launch(mgr, sc, None)?, sc, mgr, src)?;
    Ok((|| {
        let cells: Vec<_> = rows
            .iter()
            .map(|(s, n)| vec![s.clone(), n.clone()])
            .collect();
        if cli::output_format().emit_keys(&["skill.col_member", "skill.col_skill_name"], &cells)? {
            return Ok(ExitCode::SUCCESS);
        }
        let d = disp(&sc.skills);
        let vs = [("source", src), ("manager", mgr), ("dir", &d)];
        dispatch::print(&tf("skill.pack_header", &vs))?;
        rows.iter()
            .try_for_each(|(s, _)| dispatch::print(&tf1("skill.member_line", "member", s)))?;
        Ok(ExitCode::SUCCESS)
    })())
}
pub(crate) fn dest(name: &str, mgr: &str) -> String {
    match mgr {
        VERCEL => vercel_name(name),
        _ => name.to_ascii_lowercase(),
    }
}
fn manifest(dir: &Path) -> Res<Vec<u8>> {
    let p = dir.join("SKILL.md");
    fs::read(&p).map_err(|e| format!("{} · {e}", disp(&p)))
}
fn mutation_paths<'a>(sc: &Scope, names: impl IntoIterator<Item = &'a String>, mgr: &str) -> Res {
    let paths: Vec<PathBuf> = names.into_iter().map(|n| sc.skills.join(n)).collect();
    mutation_skill_paths(sc, paths.iter().map(PathBuf::as_path), mgr)
}
fn mutation_skill_paths<'a>(
    sc: &Scope,
    paths: impl IntoIterator<Item = &'a Path>,
    mgr: &str,
) -> Res {
    if let Some(wt) = &sc.worktree {
        let cur = dispatch::worktree(&sc.start.path, &dispatch::home()?.path)?;
        ok_or(&cur == wt, t("cap_skills.err_changed_after_preview"))?;
    }
    dispatch::check_leaf(&sc.cwd.path, &sc.skills, true)?;
    for p in paths {
        dispatch::check_leaf(&sc.cwd.path, &p.join("SKILL.md"), false)?;
    }
    if mgr == VERCEL {
        let (a, lock) = shared::vercel_lock_path(sc)?;
        dispatch::check_leaf(&a, &lock, false)?;
    }
    Ok(())
}
