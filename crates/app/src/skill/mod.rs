//! Individual skill commands (`mo skill`), shared inventory, and `gh-skill` installation.

pub(crate) mod doctor;
mod gh;
pub(crate) mod hosted;
pub(crate) mod invocation;
pub(crate) mod pack;
mod pack_browse;
pub(crate) mod vercel;

use gh::install_gh;

use crate::cli::{self, ObjectArgs, SkillCommand, SkillMode};
use crate::dispatch::{self, Identity, Worktree};
use crate::native_app::execution::{Launch, Workspace, environment};
use crate::terminal::operation;
use crate::terminal::picker::{self, ActionItem};
use crate::terminal::presentation::tty;
use crate::util::{self, disp, jstr, ok_or};
use crate::{app, catalog, i18n, output};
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
    pub(super) Identity,
    pub(super) PathBuf,
    pub(super) Identity,
    pub(super) Option<Worktree>,
);
impl Scope {
    pub(super) fn resolve(val: &str, ctx: Ctx<'_>) -> Res<Self> {
        let valid = matches!(val, "user" | "global" | "project") || Path::new(val).is_absolute();
        ok_or(valid, i18n::t("skill.err_invalid_scope"))?;
        let home = dispatch::home()?;
        let user = home.path.join(".agents/skills");
        if matches!(val, "user" | "global") || Path::new(val) == user {
            return Ok(Self(home.clone(), user, home, None));
        }
        let wt = dispatch::worktree(&dispatch::cwd(ctx.0, ctx.1)?.path, &home.path)?;
        let root = wt.root.path.join(".agents/skills");
        ok_or(
            val == "project" || Path::new(val) == root,
            i18n::t("skill.err_scope_choices"),
        )?;
        let base = wt.root.clone();
        Ok(Self(base.clone(), root, base, Some(wt)))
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
    fn cells(&self, home: &Path) -> Vec<String> {
        let ch = [self.1, ".agents"][usize::from(self.1 == "disk")];
        let ver = [&self.3, "—"][usize::from(self.3.is_empty())];
        let src = [&self.2, "—"][usize::from(self.2 == i18n::t("skill.unverified"))];
        let rel = self.5.strip_prefix(home).ok();
        let root = rel.map_or_else(|| disp(&self.5), |t| format!("~/{}", t.display()));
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
        let ver = if self.3.is_empty() {
            i18n::t("skill.unverified")
        } else {
            &self.3
        };
        let (qn, qr, path) = (
            util::quote(&self.0),
            util::quote(&disp(&self.5)),
            disp(&self.4),
        );
        let vars = [
            ("name", self.0.as_str()),
            ("manager", self.1),
            ("source", &self.2),
            ("version", ver),
            ("path", &path),
            ("qname", &qn),
            ("qroot", &qr),
        ];
        i18n::tf("skill.detail_line", &vars)
    }
}
pub(crate) fn run(c: Option<&SkillCommand>, caller: Option<&str>, proj: Option<&str>) -> Io {
    let ctx = (caller, proj);
    let Some(inner) = c else {
        return match read_skills(None, false, None, ctx) {
            Ok(code) => code,
            Err(e) => {
                let msg = i18n::tf("cap_skills.source_unverified", &[("err", &e)]);
                dispatch::print(&msg).map(|()| ExitCode::SUCCESS)
            }
        };
    };
    let res = match inner {
        SkillCommand::List { args, mode } => read_skills(Some(&args.resolve()), false, *mode, ctx),
        SkillCommand::Show(args) => read_skills(Some(&args.resolve()), true, None, ctx),
        SkillCommand::Install { write, source } => pack::install_cap(
            &write.args.resolve(),
            source.as_deref(),
            &[],
            (false, write.preview, false),
            ctx,
        ),
        SkillCommand::Upgrade(w) => {
            pack::change(&w.args.resolve(), (false, false, w.preview, false), ctx)
        }
        SkillCommand::Uninstall { write, all_agents } => pack::change(
            &write.args.resolve(),
            (false, true, write.preview, *all_agents),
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
    ok_or(!bad, i18n::t("cap_skills.err_find_by_skill_name"))?;
    let home = dispatch::home()?;
    let cdir = invocation::codex_skills_dir(&home.path);
    let ccan = cdir.canonicalize().ok();
    let is_cx = |s: &str| {
        let d = Path::new(s);
        d == cdir
            || d == home.path.join(".codex/skills")
            || (ccan.is_some() && d.canonicalize().ok() == ccan)
    };
    let scopes = if sc.is_some_and(is_cx) {
        Vec::new()
    } else {
        let abs = sc.is_some_and(|s| Path::new(s).is_absolute());
        if let Some(s) = sc.filter(|_| !abs && show) {
            Scope::resolve(s, ctx)?;
        }
        let mut s = pack::res_scopes(if abs || show { None } else { sc }, ctx)?;
        if let Some(p) = sc.filter(|_| abs && !show) {
            s.retain(|x| x.1 == Path::new(p));
        }
        s
    };
    Ok(view_inventory(tgt, &scopes, &home.path, show, mode, ctx))
}
pub(super) fn launch(mgr: &str, sc: &Scope, prog: Option<&Identity>) -> Res<Launch> {
    const KEYS: &str = "PATH TMPDIR GH_TOKEN GITHUB_TOKEN GH_CONFIG_DIR GH_HOST";
    let bin = match mgr {
        GH => "gh",
        VERCEL => "skills",
        _ => return Err(i18n::t("skill.err_choose_manager").into()),
    };
    let program = match prog {
        Some(p) => p.path.clone(),
        None => dispatch::executable(bin, &["shims"])?.path,
    };
    let mut env = environment(&sc.2.path)?;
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
    dispatch::query(&cmd, &sc.2.path, args)
}
pub(super) fn gh_inventory(ln: &Launch, sc: &Scope) -> Res<Vec<Skill>> {
    match sc.1.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("{} · {e}", sc.1.display())),
        Ok(_) => {}
    }
    let dir = sc.1.to_string_lossy();
    let flds = "skillName,sourceURL,scope,version,pinned,path";
    let args = ["skill", "list", "--dir", &dir, "--json", flds].map(str::to_owned);
    let val = util::parse_json_strict(&query(ln, sc, &args, true)?)
        .map_err(|_| i18n::t("skill.err_catalog_unverified"))?;
    let mut out = Vec::new();
    for r in val
        .as_array()
        .ok_or_else(|| i18n::t("skill.err_catalog_not_array"))?
    {
        let (Some(n), Some(s)) = (jstr(r, "skillName"), jstr(r, "sourceURL")) else {
            continue;
        };
        let mut p = PathBuf::from(jstr(r, "path").unwrap_or_default());
        if p.file_name().is_some_and(|f| f == "SKILL.md") {
            p.pop();
        }
        if p.parent() == Some(&sc.1) && p.join("SKILL.md").is_file() {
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
                i18n::t("skill.unverified").into(),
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
            match pack::observed(sc, VERCEL) {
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
        i18n::tf(
            "skill.note_channel_source",
            &[("channel", row.1), ("source", &row.2)],
        ),
        i18n::tf(
            "skill.note_location",
            &[("path", &row.4.display().to_string())],
        ),
    ];
    let wr = matches!(row.1, GH | VERCEL) && row.2 != i18n::t("skill.unverified");
    let mut acts = Vec::new();
    if wr {
        let act = if row.1 == GH {
            ActionItem::new(i18n::t("skill.act_update")).key('u')
        } else {
            ActionItem::new(i18n::t("skill.act_remove"))
                .key('d')
                .danger()
        };
        acts.push(act);
    }
    let cmp = acts.len();
    acts.extend([
        ActionItem::new(i18n::t("skill.act_host_config")).key('c'),
        ActionItem::new(i18n::t("skill.act_back")),
    ]);
    while let Some(i) = picker::dock(&notes, &acts, &row.0)? {
        if i == cmp {
            let mut ls = invocation::guidance(&[row], home).unwrap_or_else(|e| vec![e]);
            ls.extend(invocation::claude_skill_lines(&row.0, ctx.0, ctx.1));
            picker::message(i18n::t("skill.title_source_host_config"), &ls)?;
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
    sel: &ObjectArgs,
    scs: &[Scope],
    home: &Path,
    show: bool,
    mode: Option<SkillMode>,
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
    let cols = col_keys.map(i18n::t);
    if tty() && !show {
        let load = || {
            let all = inventory(scs, home, sel.manager.as_deref()).0;
            Ok(all
                .into_iter()
                .filter(|r| r.matches(sel, scs) && r.matches_mode(mode))
                .collect())
        };
        let cell = |r: &Skill| r.cells(home);
        let open = |r: &Skill| open_skill(r, home, ctx);
        picker::browse_table(
            i18n::t("skill.title_inventory"),
            &cols,
            false,
            load,
            cell,
            open,
        )?;
        return Ok(ExitCode::SUCCESS);
    }
    let (all, notices) = inventory(scs, home, sel.manager.as_deref());
    let rows: Vec<_> = all
        .iter()
        .filter(|r| r.matches(sel, scs) && r.matches_mode(mode))
        .collect();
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
            return operation::emit_json(&serde_json::json!({
                "name": row.0, "manager": row.1, "mode": row.mode(),
                "source": row.2, "version": row.3, "path": disp(&row.4),
                "scope": disp(&row.5),
                "same_name": same.iter().map(|o| o.line()).collect::<Vec<_>>(),
                "hosts": inv, "claude": cl,
            }))
            .map(|()| ExitCode::SUCCESS);
        }
        let mut out = vec![row.line(), cat.skill_discovery.clone()];
        out.extend(
            same.iter()
                .map(|o| i18n::tf("skill.same_name_line", &[("line", &o.line())])),
        );
        out.extend(inv);
        out.extend(cl);
        out.iter().try_for_each(|l| dispatch::print(l))?;
        return Ok(ExitCode::SUCCESS);
    }
    if !show {
        let cells: Vec<_> = rows.iter().map(|r| r.cells(home)).collect();
        if cli::output_format().emit_keys(&col_keys, &cells)? {
            return Ok(ExitCode::SUCCESS);
        }
    }
    let json_show = show && cli::output_format() == operation::OutputFormat::Json;
    if !json_show {
        rows.iter().try_for_each(|r| dispatch::print(&r.line()))?;
        if rows.is_empty() {
            dispatch::print(i18n::t("skill.empty_local"))?;
        }
    }
    if show {
        let code = if rows.len() > 1 { 3 } else { 4 };
        app::stop_code(code, i18n::t("skill.err_missing_or_ambiguous"))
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
        let n = i18n::t("skill.notice_network_query");
        let w = if cli::output_format() == operation::OutputFormat::Text {
            dispatch::print(n)
        } else {
            writeln!(io::stderr(), "{n}")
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
        let header = i18n::tf(
            "skill.pack_header",
            &[("source", src), ("manager", mgr), ("dir", &disp(&sc.1))],
        );
        dispatch::print(&header)?;
        for (s, _) in &rows {
            dispatch::print(&i18n::tf("skill.member_line", &[("member", s)]))?;
        }
        Ok(ExitCode::SUCCESS)
    })())
}
pub(crate) fn dest(name: &str, mgr: &str) -> String {
    if mgr == VERCEL {
        vercel_name(name)
    } else {
        name.to_ascii_lowercase()
    }
}
pub(super) fn mutation_paths(sc: &Scope, names: &[String], mgr: &str) -> Res {
    dispatch::path_chain(&sc.0.path, &sc.1)?;
    if sc.1.exists() {
        Identity::directory(&sc.1)?;
    }
    for n in names {
        let leaf = if mgr == VERCEL {
            dest(n, mgr)
        } else {
            n.clone()
        };
        dispatch::path_chain(&sc.0.path, &sc.1.join(leaf).join("SKILL.md"))?;
    }
    if mgr == VERCEL {
        let (a, lock) = pack::vercel_lock_path(sc)?;
        dispatch::path_chain(&a, &lock)?;
    }
    Ok(())
}
