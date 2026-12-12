//! Unified Claude Code and Codex plugin and marketplace commands.
pub(crate) mod claude;
pub(crate) mod codex;
pub(crate) mod market;
mod report;
use crate::cli::{self, MarketCommand, PluginCommand, PluginHost};
use crate::i18n::{t, tf1, tf2};
use crate::terminal::picker::{self, ActionItem};
use crate::terminal::{operation as op, presentation::tty};
use crate::{app, dispatch, util};
use claude::Action;
use std::{io, path::Path, process::ExitCode};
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
    match prefix {
        Some(p) => app::stop_code(code, &format!("{p} · {msg}")),
        None => app::stop_code(code, &msg),
    }
}
pub(crate) fn run(cmd: Option<&PluginCommand>, caller: Opt<'_>, project: Opt<'_>) -> IoCode {
    use PluginCommand::{Disable, Enable, Install, List, Show, Uninstall, Upgrade};
    let ctx = (caller, project);
    let claude = |id: &str, layer: &str, scope: Option<&str>, act, pv| match validate_claude_req(
        id, layer, scope, ctx,
    ) {
        Err((c, m)) => app::stop_code(c, &m),
        Ok(dir) => match act {
            Some(a) => claude::write(&dir, layer, id, a, ctx, None, pv),
            None => claude::print_detail(&dir, layer, id, ctx).map(|()| ExitCode::SUCCESS),
        },
    };
    let target = |tgt: &cli::PluginTarget, act, pv| {
        let (id, scope) = (&tgt.id, tgt.scope.as_deref());
        match tgt.host {
            PluginHost::Claude => claude(id, &tgt.layer, scope, act, pv),
            PluginHost::Codex if tgt.layer != "user" => {
                app::stop(t("agent.err.codex_plugin_scope"))
            }
            PluginHost::Codex => match act {
                None => codex::view(Some(id), scope, true),
                Some(a) => codex::mutate(id, scope, a == Action::Uninstall, pv, None),
            },
        }
    };
    match cmd {
        None => list_plugins(None, None, None, ctx),
        Some(List { host, layer, scope }) => {
            list_plugins(*host, layer.as_deref(), scope.as_deref(), ctx)
        }
        Some(Show(tgt)) => target(tgt, None, false),
        Some(Install(w)) => target(&w.target, Some(Action::Install), w.preview),
        Some(Uninstall(w)) => target(&w.target, Some(Action::Uninstall), w.preview),
        Some(Enable(w)) => claude(&w.id, &w.layer, None, Some(Action::Enable), w.preview),
        Some(Disable(w)) => claude(&w.id, &w.layer, None, Some(Action::Disable), w.preview),
        Some(Upgrade(w)) => claude(&w.id, &w.layer, None, Some(Action::Update), w.preview),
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
    let pick = |sc| match choose_host()? {
        None => Ok(ExitCode::SUCCESS),
        Some(h) => market::run(h, sc, market::Action::List, false, ctx),
    };
    match cmd {
        None if tty() => pick(None),
        None => list_markets(None, None, ctx),
        Some(MarketCommand::List { host: None, scope }) if tty() => pick(scope.as_deref()),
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
fn pstate(r: &claude::Plugin) -> &'static str {
    let s = [
        t("agent.plugin_state.disabled"),
        t("agent.plugin_state.enabled"),
    ][usize::from(r.enabled)];
    [s, t("agent.plugin_state.available")][usize::from(r.candidate)]
}
type Listing = Result<(Vec<Vec<String>>, Vec<String>), String>;
fn emit_multi(
    hdr: &[&'static str],
    claude: impl FnOnce() -> Listing,
    codex: Option<impl FnOnce() -> Listing + Send>,
) -> IoCode {
    let (cl, cx) = std::thread::scope(|s| {
        let cx = codex.map(|f| s.spawn(f));
        (claude(), cx.and_then(|j| j.join().ok()))
    });
    if let Err(e) = &cl
        && !matches!(cx, Some(Ok(_)))
    {
        return app::stop(e);
    }
    let (mut rows, mut lines) = (Vec::new(), Vec::new());
    for (host, result) in [("claude", Some(cl)), ("codex", cx)] {
        match result {
            Some(Ok((data, text))) => {
                rows.extend(data);
                lines.extend(text);
            }
            Some(Err(e)) => op::warning(&format!("{host} · {e}"))?,
            None => {}
        }
    }
    if !cli::output_format().emit_keys(hdr, &rows)? {
        lines.iter().try_for_each(|l| dispatch::print(l))?;
    }
    Ok(ExitCode::SUCCESS)
}
fn list_plugins(
    host: Option<PluginHost>,
    layer: Opt<'_>,
    scope: Opt<'_>,
    ctx: Context<'_>,
) -> IoCode {
    if host == Some(PluginHost::Codex) {
        return if layer.is_some() {
            app::stop(t("agent.err.codex_plugin_scope"))
        } else {
            codex::view(None, scope, false)
        };
    }
    let both = host.is_none() && layer.is_none();
    if tty() {
        if both {
            match choose_host()? {
                None => return Ok(ExitCode::SUCCESS),
                Some(PluginHost::Codex) => return codex::view(None, scope, false),
                Some(PluginHost::Claude) => {}
            }
        }
        return match claude::config_dir(host.and(scope)) {
            Ok(d) => browse_claude(&d, layer, ctx),
            Err(r) => app::stop(&r),
        };
    }
    let text = cli::output_format() == op::OutputFormat::Text;
    let cl = || {
        let dir = claude::config_dir(host.and(scope))?;
        let label = claude::label(&dir);
        let res = claude::list(&dir, ctx, layer);
        let (ps, ro) =
            res.map_err(|e| tf2("agent.err.plugin_query", "range", &label, "err", &e))?;
        let (mut rows, mut lines) = (Vec::new(), Vec::new());
        if layer.is_none() {
            lines.push(tf1("agent.heading.plugins", "range", &label));
        }
        if let Some(p) = ro {
            lines.push(tf1("agent.heading.read_only", "path", &util::disp(&p)));
        }
        for p in ps {
            if text {
                lines.push(p.label(&label));
            } else {
                let state = pstate(&p).into();
                rows.push(vec![claude::DEFAULT_NAME.into(), p.id, p.scope, state]);
            }
        }
        Ok((rows, lines))
    };
    let cx = || {
        let (home, list) = codex::list_rows(scope)?;
        let (mut rows, mut lines) = (Vec::new(), Vec::new());
        if !list.is_empty() {
            let root = util::disp(&home);
            lines.push(tf1("codex_plugin.plugins_header", "path", &root));
        }
        for ((mn, _), p) in list {
            let state = p.state();
            if text {
                lines.push(format!("codex · {} · {mn} · {state}", p.0));
            } else {
                rows.push(vec!["codex".into(), p.0, mn, state.into()]);
            }
        }
        Ok((rows, lines))
    };
    let hdr = [
        "agent.col.host",
        "agent.col.plugin",
        "agent.col.scope",
        "agent.col.status",
    ];
    emit_multi(&hdr, cl, both.then_some(cx))
}
fn list_markets(host: Option<PluginHost>, scope: Opt<'_>, ctx: Context<'_>) -> IoCode {
    if let Some(h) = host {
        return market::run(h, scope, market::Action::List, false, ctx);
    }
    let cl = || {
        let dir = claude::config_dir(None)?;
        Ok(market::render(
            "claude",
            &dir,
            claude::list_markets(&dir)?,
            true,
        ))
    };
    let cx = || {
        let (home, list) = codex::list_markets(scope)?;
        Ok(market::render("codex", &home, list, true))
    };
    let hdr = [
        "agent.col.host",
        market::COLUMNS[0],
        market::COLUMNS[1],
        market::COLUMNS[2],
    ];
    emit_multi(&hdr, cl, Some(cx))
}
fn choose_host() -> io::Result<Option<PluginHost>> {
    let opts = [vec!["Claude Code".into()], vec!["Codex".into()]];
    let i = picker::choose_row(&[t("agent.col.host")], &opts, t("agent.title.choose_host"))?;
    Ok(i.map(|k| [PluginHost::Claude, PluginHost::Codex][k]))
}
pub(crate) fn browse_claude(dir: &Path, layer: Opt<'_>, ctx: Context<'_>) -> IoCode {
    let target = layer.unwrap_or("user");
    let msg = |title, m: &str| picker::message(title, &[m.into()]).map(|()| ExitCode::SUCCESS);
    loop {
        let pinned = (target != "user")
            .then(|| claude::layer_cwd(target, ctx).ok())
            .flatten();
        let mut res = claude::list(dir, ctx, Some(target));
        if res.is_err() && target == "user" {
            res = claude::list(dir, ctx, None);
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
            let (qd, qid) = (util::shell_arg(&util::disp(dir)), util::shell_arg(&p.id));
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
                let c = claude::write(dir, target, &p.id, act, ctx, pinned.as_ref(), false)?;
                op::return_if_needed(c == ExitCode::SUCCESS)?;
                break;
            }
            let rep = claude::detail_report(dir, target, &p.id, ctx);
            let h = [
                t("agent.col.host"),
                t("agent.col.installed"),
                t("agent.col.enabled_decl"),
            ];
            let mut comp = picker::table_notes(&h, &rep.status_rows(), &[14, 8, 8], true);
            comp.extend(rep.evidence());
            picker::message(t("agent.title.plugin_compare"), &comp)?;
        }
    }
}
