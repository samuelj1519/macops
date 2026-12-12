//! Verify Claude Code global requests and resolved executables via mise.
use super::{FileId, MiseError, Res, Session, ceilings, dynamic_reason, file_id, find_mise};
use super::{is_system, is_toml, read_config, unverified, verified};
use crate::i18n::{t, tf, tf1, tf2};
use crate::{app, chezmoi, cli::ObjectArgs, dispatch, dispatch::Operation, output, util};
use crate::{native_app::execution::Launch, object::ObjectKey, terminal::operation};
use std::io::{self, Write as _};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::{fs, process::ExitCode};
pub(crate) const ID: &str = "aqua:anthropics/claude-code";
// 0: key, 1: config, 2: request, 3: version, 4: program, 5: source, 6: config_text
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ClaudeInstall(
    pub(crate) ObjectKey,
    pub(crate) PathBuf,
    pub(crate) String,
    pub(crate) String,
    pub(crate) Option<Program>,
    FileId,
    String,
);
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Program {
    pub(crate) path: PathBuf,
    sig: FileId,
}
impl Program {
    pub(crate) fn at(path: &Path) -> Res<Self> {
        let m = path.symlink_metadata().map_err(unverified)?;
        let ok = m.is_file() && m.mode() & 0o111 != 0 && m.nlink() == 1;
        verified(ok, t("mise_claude.err.not_regular_exec"))?;
        Ok(Self {
            path: path.to_path_buf(),
            sig: (m.dev(), m.ino()),
        })
    }
}
#[derive(Debug, Clone, Copy)]
pub(crate) enum Action<'a> {
    Pin(&'a str),
    Upgrade,
}
impl Session {
    pub(crate) fn claude(&self) -> Res<Option<ClaudeInstall>> {
        ceilings()?;
        let configs = self.config_ls()?;
        let mut sources = configs
            .iter()
            .flat_map(|row| row.tools.iter().map(move |tool| (row, tool.as_str())))
            .filter(|(_, tool)| matches!(*tool, ID | "claude" | "claude-code"));
        let Some((src, tool)) = sources.next() else {
            return Ok(None);
        };
        let bad = tool != ID
            || sources.next().is_some()
            || src.override_flag
            || is_system(&src.entry)
            || !is_toml(&src.entry);
        verified(!bad, t("mise_claude.err.global_source_invalid"))?;
        let cfg = fs::canonicalize(&src.entry).map_err(unverified)?;
        verified(
            cfg == src.entry && cfg.is_file() && !is_system(&cfg),
            t("mise_claude.err.global_file_invalid"),
        )?;
        let source =
            file_id(&cfg).ok_or_else(|| unverified(t("mise_claude.err.global_file_id")))?;
        let text = read_config(&cfg)?;
        if let Some(r) = dynamic_reason(&text) {
            return Err(unverified(r));
        }
        let raw = self.json(&["ls", "--global", "--json", ID])?;
        let Some([row]) = raw.as_array().map(Vec::as_slice) else {
            return Err(unverified(t("mise_claude.err.active_request_ambiguous")));
        };
        let sp = row["source"]["path"]
            .as_str()
            .map(|p| crate::util::canon_or(p.into()));
        let (req, ver) = (
            row["requested_version"].as_str().unwrap_or(""),
            row["version"].as_str().unwrap_or(""),
        );
        let ok_r = sp.as_deref() == Some(cfg.as_path()) && !req.is_empty() && !ver.is_empty();
        verified(ok_r, t("mise_claude.err.active_request_mismatch"))?;
        let prog = match (row["installed"].as_bool(), row["active"].as_bool()) {
            (Some(false), Some(false)) => None,
            (Some(true), Some(true)) => {
                let p = PathBuf::from(row["install_path"].as_str().unwrap_or(""));
                let ok = exact_ver(ver)
                    && p.starts_with(self.4.join("installs"))
                    && p.canonicalize().map_err(unverified)? == p;
                verified(ok, t("mise_claude.err.install_path_invalid"))?;
                Some(Program::at(&p.join("claude"))?)
            }
            _ => return Err(unverified(t("mise_claude.err.install_state_invalid"))),
        };
        let key = ObjectKey::new("mise", ID, "global");
        let rec = ClaudeInstall(key, cfg, req.into(), ver.into(), prog, source, text);
        Ok(Some(rec))
    }
    pub(crate) fn installed_claude_program(&self) -> Res<Program> {
        let mut progs = std::collections::BTreeMap::new();
        let dir = self.4.join("installs/aqua-anthropics-claude-code");
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            let ok = e.file_name().to_str().is_some_and(exact_ver)
                && p.symlink_metadata().is_ok_and(|m| m.is_dir())
                && p.canonicalize().ok().as_deref() == Some(p.as_path());
            if ok && let Ok(prog) = Program::at(&p.join("claude")) {
                progs.insert(prog.path.clone(), prog);
            }
        }
        if progs.len() == 1
            && let Some((_, only)) = progs.pop_first()
        {
            return Ok(only);
        }
        let actual =
            dispatch::executable("claude", &["shims", "cmux-cli-shims"]).map_err(unverified)?;
        let miss = || unverified(t("mise_claude.err.unique_program"));
        progs.remove(&actual.path).ok_or_else(miss)
    }
    fn claude_args(&self, action: Action<'_>, facts: &ClaudeInstall) -> Res<Vec<String>> {
        verified(facts.4.is_some(), t("mise_claude.err.no_verified_install"))?;
        let mut args = vec!["--cd".into(), crate::util::disp(&self.1)];
        match action {
            Action::Pin(ver) => {
                verified(exact_ver(ver), t("mise_claude.err.pin_exact_ver"))?;
                let doc = toml::from_str::<toml::Value>(&facts.6).ok();
                let lit = doc.and_then(|v| v.get("tools")?.get(ID)?.as_str().map(str::to_owned));
                let ok = lit.as_deref() == Some(facts.2.as_str());
                verified(ok, t("mise_claude.err.literal_decl"))?;
                args.extend(["use", "--global", "--pin"].map(str::to_owned));
                args.push(format!("{ID}@{ver}"));
            }
            Action::Upgrade => args.extend(["upgrade", "--global", ID].map(str::to_owned)),
        }
        Ok(args)
    }
    pub(super) fn global_launch(&self) -> Launch {
        let mut launch = Launch::direct(&self.2);
        launch
            .env
            .insert("MISE_CEILING_PATHS".into(), self.0.clone().into());
        launch
    }
}
impl Program {
    fn unchanged(&self) -> bool {
        Self::at(&self.path).is_ok_and(|cur| cur == *self)
    }
    pub(super) fn still_mise(&self) -> bool {
        self.unchanged() && find_mise().is_ok_and(|p| p == self.path)
    }
}
fn exact_ver(v: &str) -> bool {
    let ok = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
    v.split('.').count() == 3 && v.split('.').all(ok)
}
pub(crate) fn pin(sel: &ObjectArgs, preview: bool) -> io::Result<ExitCode> {
    let ver = sel
        .id
        .as_deref()
        .and_then(|s| s.strip_prefix(ID)?.strip_prefix('@'))
        .unwrap_or("");
    run(Action::Pin(ver), sel, preview)
}
pub(crate) fn run(action: Action<'_>, sel: &ObjectArgs, preview: bool) -> io::Result<ExitCode> {
    let (want, hint) = match action {
        Action::Pin(v) => (
            format!("{ID}@{v}"),
            format!("{ID}@{}", t("claude_install.exact_version_placeholder")),
        ),
        Action::Upgrade => (ID.into(), ID.into()),
    };
    if sel.manager.as_deref() != Some("mise")
        || sel.scope.as_deref() != Some("global")
        || sel.id.as_deref() != Some(want.as_str())
    {
        return app::stop(&tf1("claude_install.err.global_selector", "hint", &hint));
    }
    let (ses, before, bin, args) = match super::open(None).and_then(|s| {
        let miss = || MiseError::Text(t("claude_install.err.no_global_decl").to_owned());
        let facts = s.claude()?.ok_or_else(miss)?;
        let args = s.claude_args(action, &facts)?;
        let bin = Program::at(&s.2)?;
        Ok((s, facts, bin, args))
    }) {
        Ok(v) => v,
        Err(e) => return app::adapt(e),
    };
    let gate = match action {
        Action::Pin(_) => match clean_diff(&before.1) {
            Ok(k) => Some(k),
            Err(m) => return app::stop(&m),
        },
        Action::Upgrade => None,
    };
    let launch = ses.global_launch();
    let name = ["upgrade", "pin"][usize::from(matches!(action, Action::Pin(_)))];
    let head = (name, &before.0, t("claude_install.impact.global"));
    let op = Operation::new(
        head,
        (&launch, &ses.1, &args),
        (false, &["MISE_CEILING_PATHS"]),
    );
    let check = || {
        let intact = bin.still_mise()
            && before.4.as_ref().is_some_and(Program::unchanged)
            && file_id(&before.1) == Some(before.5)
            && read_config(&before.1).is_ok_and(|t| t == before.6)
            && ses.claude().map_err(|e| reason(&e))?.as_ref() == Some(&before);
        verified(intact, t("mise_claude.err.changed_after_preview")).map_err(|e| reason(&e))?;
        if let Some(exp) = &gate
            && clean_diff(&before.1)? != *exp
        {
            return Err(t("claude_install.err.chezmoi_changed").to_owned());
        }
        Ok(())
    };
    let read = || {
        let found = ses.claude().map_err(|e| reason(&e))?;
        let same = |c: &ClaudeInstall| c.0 == before.0 && c.1 == before.1;
        let miss = || t("claude_install.err.origin_lost").to_owned();
        let cur = found.filter(same).ok_or_else(miss)?;
        Ok((cur.2 != before.2 || cur.3 != before.3, description(&cur)))
    };
    let (code, ver_ok) = op.run_plan(preview, check, Some(&read))?;
    if let (Some(exp), Action::Pin(ver)) = (gate, action)
        && ver_ok == Some(true)
        && before.2 != ver
        && let Ok((key, diff)) = chezmoi::strict_file_diff(&before.1)
        && key == exp
        && !diff.is_empty()
    {
        let cfg = &before.1;
        let mo = format!("mo config re-add {}", util::shell_arg(&util::disp(cfg)));
        let nat = chezmoi::preview_line(&chezmoi::write_args("re-add", Path::new(&key.scope), cfg));
        let text = || {
            let line = tf2("claude_install.hint.readd_line", "mo", &mo, "nat", &nat);
            writeln!(io::stdout(), "{line}")
        };
        operation::suggestion(t("claude_install.hint.readd_title"), None, &mo, &nat, text)?;
    }
    Ok(code)
}
fn clean_diff(p: &Path) -> Result<ObjectKey, String> {
    let dp = util::disp(p);
    match chezmoi::strict_file_diff(p) {
        Ok((k, diff)) if diff.is_empty() => Ok(k),
        Ok(_) => Err(tf1("claude_install.err.chezmoi_dirty", "path", &dp)),
        Err(e) => {
            let r = chezmoi::error_reason(&e);
            let msg = "claude_install.err.chezmoi_diff_failed";
            Err(tf2(msg, "path", &dp, "reason", &r))
        }
    }
}
pub(crate) fn description(f: &ClaudeInstall) -> String {
    let st = match &f.4 {
        Some(p) => {
            let ps = util::disp(&p.path);
            tf2(
                "claude_install.desc.installed",
                "version",
                &f.3,
                "path",
                &ps,
            )
        }
        None => t("claude_install.desc.declared_only").to_owned(),
    };
    let (k, cfg) = (&f.0, util::disp(&f.1));
    let vs = [
        ("manager", k.manager.as_str()),
        ("id", &k.id),
        ("scope", &k.scope),
        ("request", &f.2),
        ("status", &st),
        ("config", &cfg),
    ];
    tf("claude_install.desc.summary", &vs)
}
pub(crate) fn print(facts: Option<&ClaudeInstall>) -> io::Result<()> {
    let line = facts.map_or_else(|| t("claude_install.desc.no_global").into(), description);
    writeln!(io::stdout(), "{}", output::sanitize(&line, false))
}
pub(crate) fn claude_err(e: &MiseError) -> io::Result<()> {
    let msg = output::sanitize(&reason(e), false);
    let notice = tf2("app.notice.claude", "id", ID, "msg", &msg);
    writeln!(io::stderr(), "{notice}")
}
pub(crate) fn adapt(error: MiseError) -> io::Result<ExitCode> {
    match error {
        MiseError::Text(m) => app::stop(&m),
        MiseError::Refused(m) => app::stop_code(4, &m),
        MiseError::NotFound => app::stop_code(6, t("app.err.mise_not_found")),
        MiseError::Start(e) => {
            app::stop_code(6, &tf1("app.err.start_failed", "err", &e.to_string()))
        }
        MiseError::Native(out) => {
            operation::query_output("mise", &out)?;
            let _ = app::stop(t("app.err.query_incomplete"));
            let c = util::exit_code(out.status);
            Ok([c, ExitCode::FAILURE][usize::from(out.status.success())])
        }
    }
}
pub(crate) fn open_app(ctx: crate::plugin::Context<'_>, tty: bool) -> io::Result<ExitCode> {
    if tty && let Some(spec) = super::agents::managed(ID) {
        return crate::agent::show_application(spec, true, ctx);
    }
    let facts = super::open(None).and_then(|x| x.claude());
    if let Err(e) = &facts {
        app::claude_err(e)?;
    }
    if crate::cli::output_format() == operation::OutputFormat::Json {
        let f = facts.as_ref().ok().and_then(Option::as_ref);
        let p = f.and_then(|x| x.4.as_ref().map(|p| util::disp(&p.path)));
        let doc = serde_json::json!({"name":"Claude Code","manager":"mise","id":ID,"scope":"global","declared":f.is_some(),"request":f.map(|x| &x.2),"version":f.map(|x| &x.3),"config":f.map(|x| util::disp(&x.1)),"path":p});
        operation::emit_json(&doc)?;
    } else if let Ok(f) = &facts {
        print(f.as_ref())?;
    }
    let has = crate::plugin::claude::config_dir(None).is_ok_and(|d| d.is_dir());
    Ok([ExitCode::SUCCESS, ExitCode::FAILURE][usize::from(facts.is_err() && !has)])
}
pub(crate) fn reason(e: &MiseError) -> String {
    match e {
        MiseError::Text(m) | MiseError::Refused(m) => m.clone(),
        MiseError::Native(o) => {
            let (st, se) = (o.status.to_string(), String::from_utf8_lossy(&o.stderr));
            tf2(
                "claude_install.err.mise_exit",
                "status",
                &st,
                "stderr",
                se.trim(),
            )
        }
        MiseError::NotFound => t("claude_install.err.mise_not_found").to_owned(),
        MiseError::Start(x) => x.to_string(),
    }
}
