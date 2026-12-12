//! Individual skill commands (`mo skill`), shared inventory, and `gh-skill` installation.
pub(crate) mod doctor;
mod gh;
pub(crate) mod hosted;
pub(crate) mod invocation;
pub(crate) mod pack;
mod pack_browse;
pub(crate) mod vercel;
use crate::cli::{self, ObjectArgs, SkillCommand, SkillMode};
use crate::dispatch::{self, Identity, Worktree};
use crate::i18n::{t, tf, tf1};
use crate::native_app::execution::{Launch, Workspace, environment};
use crate::terminal::operation;
use crate::terminal::picker::{self, ActionItem};
use crate::terminal::presentation::tty;
use crate::util::{self, disp, jstr, ok_or};
use crate::{app, catalog, output};
use gh::install_gh;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::{env, fs, process::ExitCode};
use vercel::{Member, names, read_head, skill_name, vercel_name};
pub(crate) const GH: &str = "gh-skill";
pub(crate) const VERCEL: &str = "skills";
type Ctx<'a> = (Option<&'a str>, Option<&'a str>);
type Res<T = ()> = Result<T, String>;
type Io = io::Result<ExitCode>;
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Scope(
    // Execution root, skill directory, original caller for rediscovery, selected worktree.
    pub(super) Identity,
    pub(super) PathBuf,
    pub(super) Identity,
    pub(super) Option<Worktree>,
);
impl Scope {
    pub(super) fn resolve(val: &str, ctx: Ctx<'_>) -> Res<Self> {
        let valid = matches!(val, "user" | "global" | "project") || Path::new(val).is_absolute();
        ok_or(valid, t("skill.err_invalid_scope"))?;
        let home = dispatch::home()?;
        let user = home.path.join(".agents/skills");
        if matches!(val, "user" | "global") || Path::new(val) == user {
            return Ok(Self(home.clone(), user, home, None));
        }
        let start = dispatch::cwd(ctx.0, ctx.1)?;
        let wt = dispatch::worktree(&start.path, &home.path)?;
        let root = wt.root.path.join(".agents/skills");
        ok_or(
            val == "project" || Path::new(val) == root,
            t("skill.err_scope_choices"),
        )?;
        Ok(Self(wt.root.clone(), root, start, Some(wt)))
    }
}
// 0: name, 1: manager, 2: source, 3: version, 4: path, 5: root
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Skill(
    pub(super) String,
    pub(super) &'static str,
    pub(super) String,
    pub(super) String,
    pub(super) PathBuf,
    pub(super) PathBuf,
);
impl Skill {
    pub(crate) fn new(
        name: String,
        mgr: &'static str,
        src: String,
        (p, r): (PathBuf, PathBuf),
    ) -> Self {
        Self(name, mgr, src, String::new(), p, r)
    }
    fn matches(&self, sel: &ObjectArgs, scopes: &[Scope]) -> bool {
        let sc = |v: &str| {
            v == self.5.to_string_lossy()
                || scopes.iter().any(|s| {
                    let ok = [matches!(v, "user" | "global"), v == "project"]
                        [usize::from(s.3.is_some())];
                    self.5 == s.1 && ok
                })
        };
        sel.id.as_deref().is_none_or(|id| self.0 == id)
            && sel.manager.as_deref().is_none_or(|m| self.1 == m)
            && sel.scope.as_deref().is_none_or(sc)
    }
    pub(crate) fn mode(&self) -> &'static str {
        invocation::frontmatter_mode(&self.4)
    }
    fn matches_mode(&self, mode: Option<SkillMode>) -> bool {
        match mode {
            None => true,
            Some(SkillMode::Auto) => self.mode() == "auto",
            Some(SkillMode::Manual) => self.mode() == "manual",
        }
    }
    fn cells(&self, home: &Path, raw_scope: bool) -> Vec<String> {
        let ch = if !raw_scope && self.1 == "disk" {
            ".agents"
        } else {
            self.1
        };
        let ver = [&self.3, "—"][usize::from(self.3.is_empty())];
        let src = [&self.2, "—"][usize::from(self.2 == t("skill.unverified"))];
        let root = if raw_scope {
            disp(&self.5)
        } else {
            let fmt = |x: &Path| format!("~/{}", x.display());
            self.5
                .strip_prefix(home)
                .ok()
                .map_or_else(|| disp(&self.5), fmt)
        };
        vec![
            self.0.clone(),
            ch.into(),
            self.mode().into(),
            ver.into(),
            src.into(),
            root,
        ]
    }
    pub(super) fn line(&self) -> String {
        let ver = [&self.3, t("skill.unverified")][usize::from(self.3.is_empty())];
        let (qn, qr, path) = (
            util::shell_arg(&self.0),
            util::shell_arg(&disp(&self.5)),
            disp(&self.4),
        );
        let vs = [
            ("name", self.0.as_str()),
            ("manager", self.1),
            ("source", &self.2),
            ("version", ver),
            ("path", &path),
            ("qname", &qn),
            ("qroot", &qr),
        ];
        tf("skill.detail_line", &vs)
    }
}
pub(crate) fn run(c: Option<&SkillCommand>, caller: Option<&str>, proj: Option<&str>) -> Io {
    let ctx = (caller, proj);
    let Some(inner) = c else {
        return match read_skills(None, false, None, ctx) {
            Ok(code) => code,
            Err(e) => dispatch::print(&tf1("cap_skills.source_unverified", "err", &e))
                .map(|()| ExitCode::SUCCESS),
        };
    };
    let res = match inner {
        SkillCommand::List { args, mode } => read_skills(Some(&args.resolve()), false, *mode, ctx),
        SkillCommand::Show(args) => read_skills(Some(&args.resolve()), true, None, ctx),
        SkillCommand::Install { write: w, source } => pack::install_cap(
            &w.args.resolve(),
            source.as_deref(),
            &[],
            (false, w.preview, false),
            ctx,
        ),
        SkillCommand::Upgrade(w) => {
            pack::change(&w.args.resolve(), (false, false, w.preview, false), ctx)
        }
        SkillCommand::Uninstall {
            write: w,
            all_agents,
        } => pack::change(
            &w.args.resolve(),
            (false, true, w.preview, *all_agents),
            ctx,
        ),
        SkillCommand::Doctor { fix, preview } => doctor::run(*fix, *preview, ctx),
    };
    res.unwrap_or_else(|e| app::stop(&e))
}
fn read_skills(
    target: Option<&ObjectArgs>,
    show: bool,
    mode: Option<SkillMode>,
    ctx: Ctx<'_>,
) -> Res<Io> {
    let empty = ObjectArgs::default();
    let tgt = target.unwrap_or(&empty);
    let sc = tgt.scope.as_deref();
    let bad = tgt
        .id
        .as_deref()
        .is_some_and(|n| n.is_empty() || n.contains('/'));
    ok_or(!bad, t("cap_skills.err_find_by_skill_name"))?;
    let home = dispatch::home()?;
    let cdir = invocation::codex_skills_dir(&home.path);
    let ccan = cdir.canonicalize().ok();
    let is_cx = |s: &str| {
        let d = Path::new(s);
        d == cdir
            || d == home.path.join(".codex/skills")
            || (ccan.is_some() && d.canonicalize().ok() == ccan)
    };
    let (scopes, scope_notices) = if sc.is_some_and(is_cx) {
        (Vec::new(), Vec::new())
    } else {
        let abs = sc.is_some_and(|s| Path::new(s).is_absolute());
        if let Some(s) = sc.filter(|_| !abs && show) {
            Scope::resolve(s, ctx)?;
        }
        let (mut s, ns) = pack::res_scopes_checked(if abs || show { None } else { sc }, ctx)?;
        if let Some(p) = sc.filter(|_| abs && !show) {
            s.retain(|x| x.1 == Path::new(p));
        }
        (s, ns)
    };
    Ok(view_inventory(
        (tgt, &scopes, &scope_notices),
        (&home.path, show, mode),
        ctx,
    ))
}
pub(super) fn launch(mgr: &str, sc: &Scope, prog: Option<&Identity>) -> Res<Launch> {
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
    let mut env = environment(&sc.0.path)?;
    for k in KEYS.split(' ').take([2, 6][usize::from(mgr == GH)]) {
        if let Some(v) = env::var_os(k) {
            env.insert(k.into(), v);
        }
    }
    Ok(Launch::with_env(program, env))
}
pub(super) fn query(ln: &Launch, sc: &Scope, args: &[String], gh: bool) -> Res<String> {
    let (mut cmd, ws) = (ln.clone(), Workspace::open()?);
    if gh {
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
    dispatch::query(&cmd, &sc.0.path, args)
}
pub(super) fn skill_md_ok(p: &Path) -> Res<bool> {
    let mf = p.join("SKILL.md");
    match mf.metadata() {
        Ok(m) => Ok(m.is_file()),
        Err(e) if doctor::is_dangling_err(&e) => Ok(false),
        Err(e) => Err(format!("{} · {e}", disp(&mf))),
    }
}
pub(super) fn gh_inventory(ln: &Launch, sc: &Scope) -> Res<Vec<Skill>> {
    let mut rows = gh_rows(ln, sc)?;
    rows.retain(|r| !r.2.is_empty());
    Ok(rows)
}
fn gh_rows(ln: &Launch, sc: &Scope) -> Res<Vec<Skill>> {
    if !util::present(&sc.1)? {
        return Ok(Vec::new());
    }
    let dir = sc.1.to_string_lossy();
    let flds = "skillName,sourceURL,scope,version,pinned,path";
    let args = ["skill", "list", "--dir", &dir, "--json", flds].map(str::to_owned);
    let val = util::parse_json_strict(&query(ln, sc, &args, true)?)
        .map_err(|_| t("skill.err_catalog_unverified"))?;
    let mut out = Vec::new();
    for r in val
        .as_array()
        .ok_or_else(|| t("skill.err_catalog_not_array"))?
    {
        let n = util::need(jstr(r, "skillName"), "skill.err_catalog_unverified")?;
        let s = util::need(
            r.get("sourceURL").and_then(serde_json::Value::as_str),
            "skill.err_catalog_unverified",
        )?;
        let mut p = PathBuf::from(util::need(jstr(r, "path"), "skill.err_catalog_unverified")?);
        if p.file_name().is_some_and(|f| f == "SKILL.md") {
            p.pop();
        }
        if p.parent() == Some(&sc.1) && skill_md_ok(&p)? {
            let ver = jstr(r, "version").unwrap_or_default().into();
            out.push(Skill(n.into(), GH, s.into(), ver, p, sc.1.clone()));
        }
    }
    Ok(out)
}
pub(super) fn disk(root: &Path, mgr: &'static str) -> Vec<Skill> {
    let mut rows = Vec::new();
    for e in fs::read_dir(root).into_iter().flatten().flatten() {
        let (p, mf) = (e.path(), e.path().join("SKILL.md"));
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
    rows.sort_by(|a, b| a.4.cmp(&b.4));
    rows
}
fn inventory(scs: &[Scope], home: &Path, sel: Option<&str>) -> (Vec<Skill>, Vec<(String, String)>) {
    let (mut rows, native, missing, mut notices) = std::thread::scope(|s| {
        let gh = s.spawn(|| match dispatch::executable("gh", &["shims"]) {
            Err(e) => (Vec::new(), Some((GH, e)), Vec::new()),
            Ok(p) => {
                let (mut ok, mut err) = (Vec::new(), Vec::new());
                for sc in scs {
                    match launch(GH, sc, Some(&p)).and_then(|l| gh_inventory(&l, sc)) {
                        Ok(v) => ok.extend(v),
                        Err(e) => err.push((GH, e)),
                    }
                }
                (ok, None, err)
            }
        });
        let (mut native, mut missing, mut notices) = (Vec::new(), Vec::new(), Vec::new());
        for sc in scs {
            match pack::vercel_rows(sc, pack::Selection::Read(None)) {
                Ok(v) => native.extend(v),
                Err(e) => notices.push((VERCEL, e)),
            }
        }
        let fs_rows: Vec<_> = scs.iter().flat_map(|sc| disk(&sc.1, "disk")).collect();
        let mut rows = disk(&invocation::codex_skills_dir(home), "codex");
        if let Ok((ok, m, e)) = gh.join() {
            native.extend(ok);
            missing.extend(m);
            notices.extend(e);
        }
        rows.extend(
            fs_rows
                .into_iter()
                .filter(|f| !native.iter().any(|k| k.4 == f.4)),
        );
        (rows, native, missing, notices)
    });
    rows.extend(native);
    for (m, r) in missing {
        if sel == Some(m) || (sel.is_none() && rows.is_empty()) {
            notices.push((m, r));
        }
    }
    notices.sort();
    notices.dedup();
    rows.sort_by(|a, b| (&a.2, &a.0, &a.4).cmp(&(&b.2, &b.0, &b.4)));
    (
        rows,
        notices.into_iter().map(|(m, r)| (m.into(), r)).collect(),
    )
}
pub(super) fn open_skill(row: &Skill, home: &Path, ctx: Ctx<'_>) -> io::Result<picker::Flow> {
    let notes = [
        tf(
            "skill.note_channel_source",
            &[("channel", row.1), ("source", &row.2)],
        ),
        tf1("skill.note_location", "path", &disp(&row.4)),
    ];
    let wr = matches!(row.1, GH | VERCEL) && row.2 != t("skill.unverified");
    let mut acts = Vec::new();
    if wr {
        let (qn, qr) = (util::shell_arg(&row.0), util::shell_arg(&disp(&row.5)));
        let act = if row.1 == GH {
            let cmd = format!("gh skill update {qn} --dir {qr}");
            ActionItem::new(t("skill.act_update")).key('u').preview(cmd)
        } else {
            let g = ["", " --global"][usize::from(row.5 == home.join(".agents/skills"))];
            let cmd = format!("npx skills remove {qn} --agent codex{g}");
            ActionItem::new(t("skill.act_remove"))
                .key('d')
                .danger()
                .preview(cmd)
        };
        acts.push(act);
    }
    let cmp = acts.len();
    acts.extend([
        ActionItem::new(t("skill.act_host_config")).key('c'),
        ActionItem::new(t("skill.act_back")),
    ]);
    while let Some(i) = picker::dock(&notes, &acts, &row.0)? {
        if i == cmp {
            let mut ls = invocation::guidance(&[row], home).unwrap_or_else(|e| vec![e]);
            ls.extend(invocation::claude_skill_lines(&row.0, ctx.0, ctx.1));
            picker::message(t("skill.title_source_host_config"), &ls)?;
        } else if i == 0 && wr {
            let s = ObjectArgs::of(row.1, &row.0, &disp(&row.5));
            let r = pack::change(&s, (false, row.1 == VERCEL, false, false), ctx);
            let code = r.unwrap_or_else(|e| app::stop(&e))?;
            operation::return_if_needed(code == ExitCode::SUCCESS)?;
            return Ok(picker::Flow::Reload);
        } else {
            break;
        }
    }
    Ok(picker::Flow::Stay)
}
fn view_inventory(
    (sel, scs, scope_notices): (&ObjectArgs, &[Scope], &[String]),
    (home, show, mode): (&Path, bool, Option<SkillMode>),
    ctx: Ctx<'_>,
) -> Io {
    let col_keys = [
        "skill.col_skill",
        "skill.col_channel",
        "skill.col_mode",
        "skill.col_version",
        "skill.col_source",
        "skill.col_scope",
    ];
    let cols = col_keys.map(t);
    let keep = |r: &Skill| r.matches(sel, scs) && r.matches_mode(mode);
    if tty() && !show {
        let load = || {
            Ok(inventory(scs, home, sel.manager.as_deref())
                .0
                .into_iter()
                .filter(keep)
                .collect())
        };
        let cell = |r: &Skill| r.cells(home, false);
        let open = |r: &Skill| open_skill(r, home, ctx);
        picker::browse_table(t("skill.title_inventory"), &cols, false, load, cell, open)?;
        return Ok(ExitCode::SUCCESS);
    }
    let (all, mut notices) = inventory(scs, home, sel.manager.as_deref());
    notices.extend(scope_notices.iter().map(|n| ("project".into(), n.clone())));
    let rows: Vec<_> = all.iter().filter(|r| keep(r)).collect();
    for (m, r) in &notices {
        writeln!(
            io::stderr(),
            "{}",
            output::sanitize(&format!("{m} · {r}"), false)
        )?;
    }
    if show && let [row] = rows.as_slice() {
        let cat = catalog::builtin().map_err(io::Error::other)?;
        let same: Vec<_> = all.iter().filter(|e| e.0 == row.0 && *e != *row).collect();
        let inv = invocation::lines(row, home);
        let cl = invocation::claude_skill_lines(&row.0, ctx.0, ctx.1);
        if cli::output_format() == operation::OutputFormat::Json {
            let sm: Vec<_> = same.iter().map(|o| o.line()).collect();
            let doc = serde_json::json!({"name":row.0,"manager":row.1,"mode":row.mode(),"source":row.2,"version":row.3,"path":disp(&row.4),"scope":disp(&row.5),"same_name":sm,"hosts":inv,"claude":cl});
            return operation::emit_json(&doc).map(|()| ExitCode::SUCCESS);
        }
        let mut out = vec![row.line(), cat.skill_discovery.clone()];
        out.extend(
            same.iter()
                .map(|o| tf1("skill.same_name_line", "line", &o.line())),
        );
        out.extend(inv.into_iter().chain(cl));
        out.iter().try_for_each(|l| dispatch::print(l))?;
        return Ok(ExitCode::SUCCESS);
    }
    if !show {
        let cells: Vec<_> = rows.iter().map(|r| r.cells(home, true)).collect();
        if cli::output_format().emit_keys(&col_keys, &cells)? {
            return Ok(ExitCode::SUCCESS);
        }
    }
    if !(show && cli::output_format() == operation::OutputFormat::Json) {
        rows.iter().try_for_each(|r| dispatch::print(&r.line()))?;
        if rows.is_empty() {
            dispatch::print(t("skill.empty_local"))?;
        }
    }
    if show {
        app::stop_code(
            if rows.len() > 1 { 3 } else { 4 },
            t("skill.err_missing_or_ambiguous"),
        )
    } else {
        Ok(ExitCode::SUCCESS)
    }
}
pub(super) fn catalog(ln: &Launch, sc: &Scope, mgr: &str, src: &str) -> Res<Vec<Member>> {
    let dir = sc.1.to_string_lossy().into_owned();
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
pub(super) fn package(mgr: &str, src: &str, sc: &Scope) -> Res<Io> {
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
        let d = disp(&sc.1);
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
pub(super) fn mutation_paths(sc: &Scope, names: &[String], mgr: &str) -> Res {
    if let Some(wt) = &sc.3 {
        let cur = dispatch::worktree(&sc.2.path, &dispatch::home()?.path)?;
        ok_or(&cur == wt, t("cap_skills.err_changed_after_preview"))?;
    }
    dispatch::path_chain(&sc.0.path, &sc.1)?;
    if sc.1.exists() {
        Identity::directory(&sc.1)?;
    }
    for n in names {
        dispatch::path_chain(&sc.0.path, &sc.1.join(n).join("SKILL.md"))?;
    }
    if mgr == VERCEL {
        let (a, lock) = pack::vercel_lock_path(sc)?;
        dispatch::path_chain(&a, &lock)?;
    }
    Ok(())
}
