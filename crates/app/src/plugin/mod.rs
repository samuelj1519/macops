//! Unified Claude Code and Codex plugin and marketplace commands.

pub(crate) mod claude;
pub(crate) mod codex;
pub(crate) mod market;
mod report;

use crate::cli::{self, MarketCommand, PluginCommand, PluginHost, PluginWrite};
use crate::i18n::{t, tf};
use crate::terminal::{
    operation as op,
    picker::{self, ActionItem},
    presentation::tty,
};
use crate::{app, dispatch, util};
use std::path::Path;
use std::{env, io, process::ExitCode};

pub(crate) type Context<'a> = (Option<&'a str>, Option<&'a str>);
type Opt<'a> = Option<&'a str>;
type IoCode = io::Result<ExitCode>;

pub(crate) fn run(cmd: Option<&PluginCommand>, caller: Opt<'_>, project: Opt<'_>) -> IoCode {
    let (ctx, is_tty) = ((caller, project), tty());
    match cmd {
        None => {
            if is_tty {
                return pick_and_browse_plugins(None, ctx);
            }
            list_plugins(None, None, None, ctx)
        }
        Some(PluginCommand::List { host, layer, scope }) => {
            if is_tty {
                match host {
                    Some(PluginHost::Codex) => {
                        if layer.is_some() {
                            return app::stop(t("agent.err.codex_plugin_scope"));
                        }
                        return codex::view(None, scope.as_deref(), false);
                    }
                    Some(PluginHost::Claude) => {
                        let dir = match claude::config_dir(scope.as_deref()) {
                            Ok(d) => d,
                            Err(r) => return app::stop(&r),
                        };
                        return browse_claude(&dir, layer.as_deref(), ctx);
                    }
                    None if layer.is_some() => {
                        let dir = match claude::config_dir(None) {
                            Ok(d) => d,
                            Err(r) => return app::stop(&r),
                        };
                        return browse_claude(&dir, layer.as_deref(), ctx);
                    }
                    None => return pick_and_browse_plugins(scope.as_deref(), ctx),
                }
            }
            list_plugins(*host, layer.as_deref(), scope.as_deref(), ctx)
        }
        Some(PluginCommand::Show(tgt)) => match tgt.host {
            PluginHost::Codex => {
                if tgt.layer != "user" {
                    return app::stop(t("agent.err.codex_plugin_scope"));
                }
                codex::view(Some(&tgt.id), tgt.scope.as_deref(), true)
            }
            PluginHost::Claude => {
                match validate_claude_req(&tgt.id, &tgt.layer, tgt.scope.as_deref(), ctx)? {
                    Ok((dir, id)) => {
                        claude::print_detail(&dir, &tgt.layer, id, ctx).map(|()| ExitCode::SUCCESS)
                    }
                    Err(c) => Ok(c),
                }
            }
        },
        Some(PluginCommand::Install(w)) => write_plugin(w, claude::Action::Install, ctx),
        Some(PluginCommand::Uninstall(w)) => write_plugin(w, claude::Action::Uninstall, ctx),
        Some(PluginCommand::Upgrade(w)) => write_claude_only(
            &w.id,
            &w.layer,
            None,
            claude::Action::Update,
            w.preview,
            ctx,
        ),
        Some(PluginCommand::Enable(w)) => write_claude_only(
            &w.id,
            &w.layer,
            None,
            claude::Action::Enable,
            w.preview,
            ctx,
        ),
        Some(PluginCommand::Disable(w)) => write_claude_only(
            &w.id,
            &w.layer,
            None,
            claude::Action::Disable,
            w.preview,
            ctx,
        ),
    }
}
pub(crate) fn run_markets(
    cmd: Option<&MarketCommand>,
    caller: Opt<'_>,
    project: Opt<'_>,
) -> IoCode {
    let ctx = (caller, project);
    match cmd {
        None => {
            if tty() {
                return pick_and_list_markets(None, ctx);
            }
            list_markets(None, None, ctx)
        }
        Some(MarketCommand::List { host, scope }) => {
            if tty() && host.is_none() {
                return pick_and_list_markets(scope.as_deref(), ctx);
            }
            list_markets(*host, scope.as_deref(), ctx)
        }
        Some(MarketCommand::Add { source, target }) => market::run(
            target.host,
            target.scope.as_deref(),
            market::Action::Add(source),
            target.preview,
            ctx,
        ),
        Some(MarketCommand::Refresh { name, target }) => market::run(
            target.host,
            target.scope.as_deref(),
            market::Action::Refresh(name),
            target.preview,
            ctx,
        ),
        Some(MarketCommand::Remove { name, target }) => market::run(
            target.host,
            target.scope.as_deref(),
            market::Action::Remove(name),
            target.preview,
            ctx,
        ),
    }
}
fn validate_claude_req<'a>(
    id: &'a str,
    layer: &str,
    scope: Opt<'_>,
    ctx: Context<'_>,
) -> io::Result<Result<(std::path::PathBuf, &'a str), ExitCode>> {
    if !matches!(layer, "user" | "project" | "local") {
        return app::stop(t("agent.err.plugin_scope")).map(Err);
    }
    if layer != "user"
        && let Err(r) = claude::project_root(ctx)
    {
        return app::stop(&r).map(Err);
    }
    let dir = match claude::config_dir(scope) {
        Ok(d) => d,
        Err(r) => return app::stop(&r).map(Err),
    };
    if !claude::valid_id(id) {
        return app::stop(t("agent.err.plugin_id")).map(Err);
    }
    Ok(Ok((dir, id)))
}
fn write_claude_only(
    id: &str,
    layer: &str,
    scope: Opt<'_>,
    act: claude::Action,
    preview: bool,
    ctx: Context<'_>,
) -> IoCode {
    match validate_claude_req(id, layer, scope, ctx)? {
        Ok((dir, valid)) => claude::write(&dir, layer, valid, act, ctx, preview),
        Err(c) => Ok(c),
    }
}
fn write_plugin(w: &PluginWrite, act: claude::Action, ctx: Context<'_>) -> IoCode {
    let tgt = &w.target;
    match tgt.host {
        PluginHost::Codex => {
            if tgt.layer != "user" {
                return app::stop(t("agent.err.codex_plugin_scope"));
            }
            let scope = match tgt.scope.clone() {
                Some(s) => s,
                None => match env::var("CODEX_HOME") {
                    Ok(h) => h,
                    Err(env::VarError::NotPresent) => match dispatch::home() {
                        Ok(h) => util::disp(&h.path.join(".codex")),
                        Err(r) => return app::stop(&r),
                    },
                    Err(_) => return app::stop(t("agent.err.codex_home_invalid")),
                },
            };
            codex::mutate(&tgt.id, &scope, act == claude::Action::Uninstall, w.preview)
        }
        PluginHost::Claude => write_claude_only(
            &tgt.id,
            &tgt.layer,
            tgt.scope.as_deref(),
            act,
            w.preview,
            ctx,
        ),
    }
}
fn pstate(r: &claude::Plugin) -> &'static str {
    if r.candidate {
        t("agent.plugin_state.available")
    } else if r.enabled {
        t("agent.plugin_state.enabled")
    } else {
        t("agent.plugin_state.disabled")
    }
}
fn push_claude_rows(
    dir: &Path,
    (list, ro): &(Vec<claude::Plugin>, Option<std::path::PathBuf>),
    layer: Opt<'_>,
    rows: &mut Vec<Vec<String>>,
    lines: &mut Vec<String>,
) {
    if layer.is_none() {
        lines.push(tf(
            "agent.heading.plugins",
            &[("range", &claude::label(dir))],
        ));
    }
    if let Some(p) = ro {
        lines.push(tf(
            "agent.heading.read_only",
            &[("path", &p.display().to_string())],
        ));
    }
    for p in list {
        rows.push(vec![
            claude::DEFAULT_NAME.into(),
            p.id.clone(),
            p.scope.clone(),
            pstate(p).into(),
        ]);
        lines.push(p.label(dir));
    }
}
fn list_plugins(
    host: Option<PluginHost>,
    layer: Opt<'_>,
    scope: Opt<'_>,
    ctx: Context<'_>,
) -> IoCode {
    if host == Some(PluginHost::Codex) {
        if layer.is_some() {
            return app::stop(t("agent.err.codex_plugin_scope"));
        }
        return codex::view(None, scope, false);
    }
    let claude_dir = if host == Some(PluginHost::Claude) {
        match claude::config_dir(scope) {
            Ok(d) => Some(d),
            Err(r) => return app::stop(&r),
        }
    } else {
        None
    };
    let want_codex = host.is_none() && layer.is_none();
    let (claude_res, codex_res) = std::thread::scope(|s| {
        let cl = s.spawn(
            || -> Result<(std::path::PathBuf, claude::PluginList), String> {
                let dir = match claude_dir {
                    Some(d) => d,
                    None => claude::config_dir(None)?,
                };
                let res = match layer {
                    Some(l) => claude::scoped_list(&dir, ctx, l)?,
                    None => claude::list(&dir, ctx)?,
                };
                Ok((dir, res))
            },
        );
        let cx = want_codex.then(|| s.spawn(|| codex::list_rows(scope)));
        (cl.join().ok(), cx.and_then(|j| j.join().ok()))
    });
    if host == Some(PluginHost::Claude)
        && let Some(Err(e)) = claude_res
    {
        let dir = claude::config_dir(None).unwrap_or_default();
        return app::stop(&tf(
            "agent.err.plugin_query",
            &[("range", &claude::label(&dir)), ("err", &e)],
        ));
    }
    let (mut rows, mut lines, mut any_ok, mut errs) = (Vec::new(), Vec::new(), false, Vec::new());
    if let Some(res) = claude_res {
        match res {
            Ok((dir, list)) => {
                any_ok = true;
                push_claude_rows(&dir, &list, layer, &mut rows, &mut lines);
            }
            Err(e) => errs.push(("claude", e)),
        }
    }
    if let Some(res) = codex_res {
        match res {
            Ok((home, list)) => {
                any_ok = true;
                if !list.is_empty() {
                    lines.push(tf(
                        "codex_plugin.plugins_header",
                        &[("path", &home.display().to_string())],
                    ));
                }
                for ((mn, _), p) in &list {
                    rows.push(vec![
                        "codex".into(),
                        p.0.clone(),
                        mn.clone(),
                        p.state().into(),
                    ]);
                    lines.push(format!("codex · {} · {} · {}", p.0, mn, p.state()));
                }
            }
            Err(e) => errs.push(("codex", e)),
        }
    }
    if !any_ok && let Some((_, e)) = errs.first() {
        return app::stop(e);
    }
    for (h, e) in &errs {
        op::warning(&format!("{h} · {e}"))?;
    }
    let hdr = [
        "agent.col.host",
        "agent.col.plugin",
        "agent.col.scope",
        "agent.col.status",
    ];
    if cli::output_format().emit_keys(&hdr, &rows)? {
        return Ok(ExitCode::SUCCESS);
    }
    lines.iter().try_for_each(|l| dispatch::print(l))?;
    Ok(ExitCode::SUCCESS)
}
fn list_markets(host: Option<PluginHost>, scope: Opt<'_>, ctx: Context<'_>) -> IoCode {
    if let Some(h) = host {
        return market::run(h, scope, market::Action::List, false, ctx);
    }
    let (claude_res, codex_res) = std::thread::scope(|s| {
        let cl = s.spawn(
            || -> Result<(std::path::PathBuf, Vec<market::Market>), String> {
                let dir = claude::config_dir(None)?;
                Ok((dir.clone(), claude::list_markets(&dir)?))
            },
        );
        let cx = s.spawn(|| codex::list_markets(scope));
        (cl.join().ok(), cx.join().ok())
    });
    let (mut rows, mut lines, mut any_ok, mut errs) = (Vec::new(), Vec::new(), false, Vec::new());
    for (hname, res) in [("claude", claude_res), ("codex", codex_res)] {
        match res {
            Some(Ok((dir, list))) => {
                any_ok = true;
                let sc_disp = dir.display().to_string();
                lines.push(tf(
                    "marketplace.list_title",
                    &[("mgr", hname), ("scope", &sc_disp)],
                ));
                for m in &list {
                    let src = m.source.clone().unwrap_or_else(|| m.kind.clone());
                    let loc = market::root_of(m);
                    rows.push(vec![hname.into(), m.name.clone(), src, loc]);
                    lines.push(market::line(m));
                }
            }
            Some(Err(e)) => errs.push((hname, e)),
            None => {}
        }
    }
    if !any_ok && let Some((_, e)) = errs.first() {
        return app::stop(e);
    }
    for (h, e) in &errs {
        op::warning(&format!("{h} · {e}"))?;
    }
    let hdr = [
        "agent.col.host",
        "marketplace.col.market",
        "marketplace.col.source",
        "marketplace.col.location",
    ];
    if cli::output_format().emit_keys(&hdr, &rows)? {
        return Ok(ExitCode::SUCCESS);
    }
    lines.iter().try_for_each(|l| dispatch::print(l))?;
    Ok(ExitCode::SUCCESS)
}
fn pick_and_browse_plugins(scope: Opt<'_>, ctx: Context<'_>) -> IoCode {
    let opts = [vec!["Claude Code".into()], vec!["Codex".into()]];
    let Some(i) = picker::choose_row(&[t("agent.col.host")], &opts, t("agent.title.choose_host"))?
    else {
        return Ok(ExitCode::SUCCESS);
    };
    if i == 0 {
        let dir = match claude::config_dir(None) {
            Ok(d) => d,
            Err(r) => return app::stop(&r),
        };
        browse_claude(&dir, None, ctx)
    } else {
        codex::view(None, scope, false)
    }
}
fn pick_and_list_markets(scope: Opt<'_>, ctx: Context<'_>) -> IoCode {
    let opts = [vec!["Claude Code".into()], vec!["Codex".into()]];
    let Some(i) = picker::choose_row(&[t("agent.col.host")], &opts, t("agent.title.choose_host"))?
    else {
        return Ok(ExitCode::SUCCESS);
    };
    let h = [PluginHost::Claude, PluginHost::Codex][i];
    market::run(h, scope, market::Action::List, false, ctx)
}
pub(crate) fn browse_claude(dir: &Path, layer: Opt<'_>, ctx: Context<'_>) -> IoCode {
    let target = layer.unwrap_or("user");
    let msg = |title, m: &str| picker::message(title, &[m.into()]).map(|()| ExitCode::SUCCESS);
    loop {
        let mut res = claude::scoped_list(dir, ctx, target);
        if res.is_err() && target == "user" {
            res = claude::list(dir, ctx);
        }
        let (list, ro_p) = match res {
            Ok((rs, r)) if !rs.is_empty() => (rs, r),
            Ok(_) => return msg(claude::DEFAULT_NAME, t("agent.empty.plugins")),
            Err(r) => return msg(t("agent.title.claude_plugins"), &r),
        };
        let one = |r: &claude::Plugin| vec![r.id.clone(), r.scope.clone(), pstate(r).into()];
        let rows: Vec<_> = list.iter().map(one).collect();
        let Some(i) = picker::choose_row(
            &[
                t("agent.col.plugin"),
                t("agent.col.scope"),
                t("agent.col.status"),
            ],
            &rows,
            t("agent.title.claude_plugins"),
        )?
        else {
            return Ok(ExitCode::SUCCESS);
        };
        let (p, ro) = (&list[i], ro_p.is_some());
        let (mut acts, mut dock) = (Vec::new(), Vec::new());
        if !ro {
            if p.candidate {
                acts.push(claude::Action::Install);
            } else {
                let tog = [claude::Action::Enable, claude::Action::Disable][usize::from(p.enabled)];
                acts.extend([tog, claude::Action::Update, claude::Action::Uninstall]);
            }
            for &a in &acts {
                let it = ActionItem::new(a.title());
                let dng = matches!(a, claude::Action::Uninstall | claude::Action::Disable);
                dock.push(if dng { it.danger() } else { it });
            }
            dock.push(ActionItem::new(t("agent.action.compare_config")).key('c'));
        }
        let fs = [
            (t("agent.col.host"), claude::DEFAULT_NAME.into()),
            (t("agent.col.status"), pstate(p).into()),
            (t("agent.col.scope"), p.scope.clone()),
        ];
        let mut notes = picker::field_notes(&fs);
        notes.extend(ro.then(|| t("agent.note.plugins_read_only").to_owned()));
        while let Some(ai) = picker::dock(&notes, &dock, &p.id)? {
            if let Some(&act) = acts.get(ai) {
                let c = claude::write(dir, target, &p.id, act, ctx, false)?;
                op::return_if_needed(c == ExitCode::SUCCESS)?;
                break;
            }
            let rep = claude::detail_report(dir, target, &p.id, ctx);
            let hdr = [
                t("agent.col.host"),
                t("agent.col.installed"),
                t("agent.col.enabled_decl"),
            ];
            let mut comp = picker::table_notes(&hdr, &rep.status_rows(), &[14, 8, 8], true);
            comp.extend(rep.evidence());
            picker::message(t("agent.title.plugin_compare"), &comp)?;
        }
    }
}
