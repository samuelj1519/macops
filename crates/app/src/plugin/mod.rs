//! Unified Claude Code and Codex plugin and marketplace commands.

pub(crate) mod claude;
pub(crate) mod codex;
pub(crate) mod market;
mod report;

use crate::cli::{self, MarketCommand, PluginCommand, PluginHost, PluginWrite};
use crate::i18n::{t, tf, tf1};
use crate::terminal::{
    operation as op,
    picker::{self, ActionItem},
    presentation::tty,
};
use crate::{app, dispatch, util};
use std::path::Path;
use std::{env, io, process::ExitCode};

pub(crate) type Context<'a> = (Option<&'a str>, Option<&'a str>);
pub(super) type CRes<T = ()> = Result<T, (u8, String)>;
type Opt<'a> = Option<&'a str>;
type IoCode = io::Result<ExitCode>;

pub(super) fn e4(e: String) -> (u8, String) {
    (4, e)
}
pub(super) fn t4(k: &'static str) -> (u8, String) {
    (4, t(k).into())
}
pub(super) fn stop_write(prefix: Option<&str>, (code, msg): (u8, String)) -> IoCode {
    let full = prefix.map_or(msg.clone(), |p| format!("{p} · {msg}"));
    app::stop_code(code, &full)
}

pub(crate) fn run(cmd: Option<&PluginCommand>, caller: Opt<'_>, project: Opt<'_>) -> IoCode {
    let (ctx, is_tty) = ((caller, project), tty());
    match cmd {
        None if is_tty => pick_and_browse_plugins(None, ctx),
        None => list_plugins(None, None, None, ctx),
        Some(PluginCommand::List { host, layer, scope }) if is_tty => match (host, layer.is_some())
        {
            (Some(PluginHost::Codex), true) => app::stop(t("agent.err.codex_plugin_scope")),
            (Some(PluginHost::Codex), false) => codex::view(None, scope.as_deref(), false),
            (None, false) => pick_and_browse_plugins(scope.as_deref(), ctx),
            (h, _) => match claude::config_dir(h.and(scope.as_deref())) {
                Ok(d) => browse_claude(&d, layer.as_deref(), ctx),
                Err(r) => app::stop(&r),
            },
        },
        Some(PluginCommand::List { host, layer, scope }) => {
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
                match validate_claude_req(&tgt.id, &tgt.layer, tgt.scope.as_deref(), ctx) {
                    Ok(dir) => claude::print_detail(&dir, &tgt.layer, &tgt.id, ctx)
                        .map(|()| ExitCode::SUCCESS),
                    Err((c, m)) => app::stop_code(c, &m),
                }
            }
        },
        Some(PluginCommand::Install(w)) => write_plugin(w, claude::Action::Install, ctx),
        Some(PluginCommand::Uninstall(w)) => write_plugin(w, claude::Action::Uninstall, ctx),
        Some(PluginCommand::Upgrade(w) | PluginCommand::Enable(w) | PluginCommand::Disable(w)) => {
            let act = match cmd {
                Some(PluginCommand::Enable(_)) => claude::Action::Enable,
                Some(PluginCommand::Disable(_)) => claude::Action::Disable,
                _ => claude::Action::Update,
            };
            write_claude_only(&w.id, &w.layer, None, act, w.preview, ctx)
        }
    }
}
pub(crate) fn run_markets(
    cmd: Option<&MarketCommand>,
    caller: Opt<'_>,
    project: Opt<'_>,
) -> IoCode {
    let ctx = (caller, project);
    let go =
        |t: &cli::MarketScope, act| market::run(t.host, t.scope.as_deref(), act, t.preview, ctx);
    match cmd {
        None if tty() => pick_and_list_markets(None, ctx),
        None => list_markets(None, None, ctx),
        Some(MarketCommand::List { host: None, scope }) if tty() => {
            pick_and_list_markets(scope.as_deref(), ctx)
        }
        Some(MarketCommand::List { host, scope }) => list_markets(*host, scope.as_deref(), ctx),
        Some(MarketCommand::Add { source, target }) => go(target, market::Action::Add(source)),
        Some(MarketCommand::Refresh { name, target }) => go(target, market::Action::Refresh(name)),
        Some(MarketCommand::Remove { name, target }) => go(target, market::Action::Remove(name)),
    }
}
fn validate_claude_req(
    id: &str,
    layer: &str,
    scope: Opt<'_>,
    ctx: Context<'_>,
) -> CRes<std::path::PathBuf> {
    util::ok_t(
        matches!(layer, "user" | "project" | "local"),
        "agent.err.plugin_scope",
    )
    .map_err(e4)?;
    if layer != "user" {
        claude::project_root(ctx).map_err(e4)?;
    }
    let dir = claude::config_dir(scope).map_err(e4)?;
    util::ok_t(claude::valid_id(id), "agent.err.plugin_id").map_err(e4)?;
    Ok(dir)
}
fn write_claude_only(
    id: &str,
    layer: &str,
    scope: Opt<'_>,
    act: claude::Action,
    preview: bool,
    ctx: Context<'_>,
) -> IoCode {
    match validate_claude_req(id, layer, scope, ctx) {
        Ok(dir) => claude::write(&dir, layer, id, act, ctx, preview),
        Err((c, m)) => app::stop_code(c, &m),
    }
}
fn write_plugin(w: &PluginWrite, act: claude::Action, ctx: Context<'_>) -> IoCode {
    let tgt = &w.target;
    match tgt.host {
        PluginHost::Codex => {
            if tgt.layer != "user" {
                return app::stop(t("agent.err.codex_plugin_scope"));
            }
            let sc = tgt.scope.clone().map_or_else(
                || match env::var("CODEX_HOME") {
                    Ok(h) => Ok(h),
                    Err(env::VarError::NotPresent) => {
                        dispatch::home().map(|h| util::disp(&h.path.join(".codex")))
                    }
                    Err(_) => Err(t("agent.err.codex_home_invalid").into()),
                },
                Ok,
            );
            match sc {
                Ok(s) => codex::mutate(&tgt.id, &s, act == claude::Action::Uninstall, w.preview),
                Err(r) => app::stop(&r),
            }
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
    let s = [
        t("agent.plugin_state.disabled"),
        t("agent.plugin_state.enabled"),
    ][usize::from(r.enabled)];
    [s, t("agent.plugin_state.available")][usize::from(r.candidate)]
}
fn push_claude_rows(
    dir: &Path,
    (list, ro): &(Vec<claude::Plugin>, Option<std::path::PathBuf>),
    layer: Opt<'_>,
    rows: &mut Vec<Vec<String>>,
    lines: &mut Vec<String>,
) {
    if layer.is_none() {
        lines.push(tf1("agent.heading.plugins", "range", &claude::label(dir)));
    }
    if let Some(p) = ro {
        lines.push(tf1("agent.heading.read_only", "path", &util::disp(p)));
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
fn emit_multi(
    any_ok: bool,
    errs: &[(&str, String)],
    hdr: &[&'static str],
    rows: &[Vec<String>],
    lines: &[String],
) -> IoCode {
    if !any_ok && let Some((_, e)) = errs.first() {
        return app::stop(e);
    }
    for (h, e) in errs {
        op::warning(&format!("{h} · {e}"))?;
    }
    if cli::output_format().emit_keys(hdr, rows)? {
        return Ok(ExitCode::SUCCESS);
    }
    lines.iter().try_for_each(|l| dispatch::print(l))?;
    Ok(ExitCode::SUCCESS)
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
    let claude_dir = match host {
        Some(PluginHost::Claude) => match claude::config_dir(scope) {
            Ok(d) => Some(d),
            Err(r) => return app::stop(&r),
        },
        _ => None,
    };
    let want_codex = host.is_none() && layer.is_none();
    let (claude_res, codex_res) = std::thread::scope(|s| {
        let cl = s.spawn(
            || -> Result<(std::path::PathBuf, claude::PluginList), String> {
                let dir = claude_dir.map_or_else(|| claude::config_dir(None), Ok)?;
                let res = layer.map_or_else(
                    || claude::list(&dir, ctx),
                    |l| claude::scoped_list(&dir, ctx, l),
                )?;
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
    match claude_res {
        Some(Ok((dir, list))) => {
            any_ok = true;
            push_claude_rows(&dir, &list, layer, &mut rows, &mut lines);
        }
        Some(Err(e)) => errs.push(("claude", e)),
        None => {}
    }
    match codex_res {
        Some(Ok((home, list))) => {
            any_ok = true;
            if !list.is_empty() {
                lines.push(tf1(
                    "codex_plugin.plugins_header",
                    "path",
                    &util::disp(&home),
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
        Some(Err(e)) => errs.push(("codex", e)),
        None => {}
    }
    let hdr = [
        "agent.col.host",
        "agent.col.plugin",
        "agent.col.scope",
        "agent.col.status",
    ];
    emit_multi(any_ok, &errs, &hdr, &rows, &lines)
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
                lines.push(tf(
                    "marketplace.list_title",
                    &[("mgr", hname), ("scope", &util::disp(&dir))],
                ));
                for m in &list {
                    let src = m.source.clone().unwrap_or_else(|| m.kind.clone());
                    rows.push(vec![hname.into(), m.name.clone(), src, market::root_of(m)]);
                    lines.push(market::line(m));
                }
            }
            Some(Err(e)) => errs.push((hname, e)),
            None => {}
        }
    }
    let hdr = [
        "agent.col.host",
        "marketplace.col.market",
        "marketplace.col.source",
        "marketplace.col.location",
    ];
    emit_multi(any_ok, &errs, &hdr, &rows, &lines)
}
fn choose_host() -> io::Result<Option<PluginHost>> {
    let opts = [vec!["Claude Code".into()], vec!["Codex".into()]];
    let i = picker::choose_row(&[t("agent.col.host")], &opts, t("agent.title.choose_host"))?;
    Ok(i.map(|k| [PluginHost::Claude, PluginHost::Codex][k]))
}
fn pick_and_browse_plugins(scope: Opt<'_>, ctx: Context<'_>) -> IoCode {
    match choose_host()? {
        None => Ok(ExitCode::SUCCESS),
        Some(PluginHost::Claude) => match claude::config_dir(None) {
            Ok(d) => browse_claude(&d, None, ctx),
            Err(r) => app::stop(&r),
        },
        Some(PluginHost::Codex) => codex::view(None, scope, false),
    }
}
fn pick_and_list_markets(scope: Opt<'_>, ctx: Context<'_>) -> IoCode {
    match choose_host()? {
        None => Ok(ExitCode::SUCCESS),
        Some(h) => market::run(h, scope, market::Action::List, false, ctx),
    }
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
        let hdr = [
            t("agent.col.plugin"),
            t("agent.col.scope"),
            t("agent.col.status"),
        ];
        let Some(i) = picker::choose_row(&hdr, &rows, t("agent.title.claude_plugins"))? else {
            return Ok(ExitCode::SUCCESS);
        };
        let (p, ro) = (&list[i], ro_p.is_some() || list[i].scope != target);
        let (mut acts, mut dock) = (Vec::new(), Vec::new());
        if !ro {
            if p.candidate {
                acts.push(claude::Action::Install);
            } else {
                let tog = [claude::Action::Enable, claude::Action::Disable][usize::from(p.enabled)];
                acts.extend([tog, claude::Action::Update, claude::Action::Uninstall]);
            }
            let (qd, qid) = (util::quote(&util::disp(dir)), util::quote(&p.id));
            for &a in &acts {
                let cmd = format!(
                    "CLAUDE_CONFIG_DIR={qd} claude plugin {} --scope {target} {qid}",
                    a.verb()
                );
                let it = ActionItem::new(a.title()).preview(cmd);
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
