//! Entry points for terminal agents and official Claude Code lifecycle.

use crate::catalog::{self, BuiltinAgent};
use crate::cli::{self, AgentCommand as AC, ObjectArgs, PluginHost};
use crate::i18n::{t, tf1};
use crate::mise::claude::{self as claude_install, Action as CAct, ID};
use crate::mise::{self, agents as inst};
use crate::plugin::{self, Context, claude as claude_plugin, market::Action as MAct};
use crate::terminal::picker::{self, ActionItem};
use crate::terminal::{operation as op, presentation::tty};
use crate::{app, config, dispatch, output, util};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

type Opt<'a> = Option<&'a str>;
type IoCode = io::Result<ExitCode>;
type Sp = Option<&'static BuiltinAgent>;
type Tool<'a> = (&'a str, &'a str, Sp, &'a [inst::Installed], Option<PathBuf>);

pub(crate) fn run(cmd: Option<&AC>, caller: Opt<'_>, project: Opt<'_>) -> IoCode {
    let (ctx, is_tty) = ((caller, project), tty());
    match cmd {
        None | Some(AC::List) => show_agents(cmd.is_none() && is_tty, ctx),
        Some(AC::Show(s)) => show_named(s.name.as_deref(), &s.selector, is_tty, ctx),
        Some(AC::Upgrade(w) | AC::Uninstall(w) | AC::Pin(w)) => {
            let ver = !matches!(cmd, Some(AC::Upgrade(_)));
            let sel = match inst::recognize(&w.args.resolve(), ver) {
                Ok(s) => s,
                Err(r) => return app::stop_code(3, &r),
            };
            let id = sel.id.as_deref();
            let man = id.and_then(inst::managed);
            match cmd {
                Some(AC::Upgrade(_)) => match man {
                    Some(s) if s.id == ID => claude_install::run(CAct::Upgrade, &sel, w.preview),
                    Some(_) => inst::deliver(&sel, false, w.preview),
                    None => app::stop(t("agent.err.upgrade_target")),
                },
                Some(AC::Uninstall(_))
                    if sel.manager.as_deref() == Some("mise") || man.is_some() =>
                {
                    inst::deliver(&sel, true, w.preview)
                }
                Some(AC::Uninstall(_)) => app::stop(t("agent.err.uninstall_target")),
                _ => {
                    let base = id.map(|i| i.rsplit_once('@').map_or(i, |(x, _)| x));
                    if base.and_then(inst::managed).is_some_and(|s| s.id != ID) {
                        return app::stop(t("agent.err.pin_unsupported"));
                    }
                    claude_install::pin(&sel, w.preview)
                }
            }
        }
    }
}
fn find_builtin(id: &str) -> Option<&'static BuiltinAgent> {
    catalog::builtin().ok()?.agents.iter().find(|s| {
        s.id == id || s.executable.eq_ignore_ascii_case(id) || s.name.eq_ignore_ascii_case(id)
    })
}
fn show_named(name: Opt<'_>, sel: &ObjectArgs, is_tty: bool, ctx: Context<'_>) -> IoCode {
    let (mgr, id, sc) = sel.parts();
    let tok = id.or(name);
    if let Some(t_id) = tok
        && let Ok(builtin) = catalog::builtin()
        && let Some(u) = catalog::user(builtin)
            .0
            .into_iter()
            .find(|a| a.mise_id.as_deref() == Some(t_id))
    {
        if mgr.is_some_and(|m| m != "mise") || sc.is_some_and(|s| s != "global") {
            return app::stop(t("agent.err.agent_scope"));
        }
        let info = (
            u.name.as_str(),
            u.executable.as_str(),
            u.mise_id.as_deref(),
            None,
        );
        return show_tool(info, std::slice::from_ref(&u), is_tty, ctx);
    }
    let spec = match tok {
        Some(t_id) => match inst::recognize(&sel.with_target(Some(t_id)), false) {
            Ok(s) => {
                s.id.as_deref()
                    .and_then(find_builtin)
                    .or_else(|| find_builtin(t_id))
            }
            Err(r) => return app::stop_code(3, &r),
        },
        None => inst::managed(ID),
    };
    if let Some(s) = spec {
        if s.id == ID {
            let dir = match claude_plugin::config_dir(sc) {
                Ok(d) => d,
                Err(_) if sc == Some("global") => match claude_plugin::config_dir(None) {
                    Ok(d) => d,
                    Err(e) => return app::stop(&e),
                },
                Err(r) => return app::stop(&r),
            };
            if mgr.is_some_and(|x| x != "mise") {
                return app::stop(t("agent.err.claude_scope"));
            }
            if is_tty {
                return show_application(s, true, ctx);
            }
            return detail(&dir).map(|()| ExitCode::SUCCESS);
        }
        return if mgr.is_none_or(|x| x == "mise") && sc.is_none_or(|s| s == "global") {
            show_application(s, is_tty, ctx)
        } else {
            app::stop(t("agent.err.agent_scope"))
        };
    }
    if let Some(t_id) = tok
        && let Ok(builtin) = catalog::builtin()
    {
        let hits: Vec<_> = catalog::user(builtin)
            .0
            .into_iter()
            .filter(|a| {
                (a.executable.eq_ignore_ascii_case(t_id)
                    || a.name.eq_ignore_ascii_case(t_id)
                    || a.mise_id.as_deref() == Some(t_id))
                    && mgr.is_none_or(|m| m == "mise" && a.mise_id.is_some())
                    && sc.is_none_or(|s| s == "global")
            })
            .collect();
        match hits.as_slice() {
            [u] => {
                let info = (
                    u.name.as_str(),
                    u.executable.as_str(),
                    u.mise_id.as_deref(),
                    None,
                );
                return show_tool(info, std::slice::from_ref(u), is_tty, ctx);
            }
            [] => {}
            _ => {
                let ms: Vec<_> = hits
                    .iter()
                    .map(|u| format!("{} · {}", u.name, u.executable))
                    .collect();
                return app::stop_code(
                    3,
                    &tf1(
                        "mise_agents.err.ambiguous_target",
                        "matches",
                        &ms.join("\n"),
                    ),
                );
            }
        }
    }
    app::stop(t("agent.err.claude_scope"))
}
fn tool_cells(tool: &Tool<'_>) -> [String; 4] {
    let (vs, ln) = (tool.3, tool.4.as_ref());
    let res = ln.and_then(|p| p.canonicalize().ok());
    let (ver, st) = if let Some(a) = vs.iter().find(|v| Some(&v.1.path) == res.as_ref()) {
        (a.0.clone(), t("agent.status.active"))
    } else if vs.is_empty() {
        ("—".into(), t("agent.status.entry_visible"))
    } else {
        let all: Vec<_> = vs.iter().map(|r| r.0.as_str()).collect();
        (all.join(t("agent.list_sep")), t("agent.status.installed"))
    };
    let src = if vs.is_empty() {
        ln.map_or_else(|| "—".into(), |p| util::disp(p))
    } else {
        "mise".into()
    };
    [tool.0.into(), ver, st.into(), src]
}
fn show_agents(is_tty: bool, ctx: Context<'_>) -> IoCode {
    let builtin = catalog::builtin().map_err(io::Error::other)?;
    let ((u_agents, u_notices), mut focus) = (catalog::user(builtin), None::<String>);
    loop {
        let (cl_res, inv_res) = std::thread::scope(|s| {
            let c = (!is_tty).then(|| s.spawn(|| mise::open(None).and_then(|x| x.claude())));
            let inv = mise::open(None).and_then(|x| x.agent_inventory(&u_agents));
            (c.and_then(|j| j.join().ok()), inv)
        });
        let mut tools: Vec<Tool<'_>> = Vec::new();
        let empty = inst::Inventory::new();
        let inv = inv_res.as_ref().unwrap_or(&empty);
        let mut push = |name, exe, id: Opt<'_>, sp| {
            let vs = id.and_then(|k| inv.get(k)).map_or_default(Vec::as_slice);
            let ln = inst::launcher(exe);
            if !vs.is_empty() || ln.is_some() {
                tools.push((name, exe, sp, vs, ln));
            }
        };
        for s in &builtin.agents {
            push(&s.name, &s.executable, Some(&s.id), Some(s));
        }
        for a in &u_agents {
            push(&a.name, &a.executable, a.mise_id.as_deref(), None);
        }
        let rows: Vec<Vec<String>> = tools.iter().map(|t| tool_cells(t).into()).collect();
        let hdr_keys = [
            "agent.col.agent",
            "agent.col.version",
            "agent.col.status",
            "agent.col.source",
        ];
        let hdr = hdr_keys.map(t);
        if is_tty {
            if rows.is_empty() && u_notices.is_empty() {
                return dispatch::print(t("agent.empty.agents")).map(|()| ExitCode::SUCCESS);
            }
            let title = [t("agent.title.agents_unverified"), t("agent.title.agents")]
                [usize::from(inv_res.is_ok())];
            let eq = |t: &Tool<'_>| Some(t.1) == focus.as_deref();
            let pos = tools.iter().position(eq).unwrap_or(0);
            let Some(i) = picker::rows_with_notices(&hdr, &rows, &u_notices, title, pos)? else {
                return Ok(ExitCode::SUCCESS);
            };
            focus = Some(tools[i].1.to_owned());
            application_detail(&tools[i], ctx)?;
            continue;
        }
        if cli::output_format().emit_keys(&hdr_keys, &rows)? {
            return Ok(ExitCode::SUCCESS);
        }
        let mut err = io::stderr();
        for (src, r) in &u_notices {
            let clean = output::sanitize(&format!("{src} · {r}"), false);
            writeln!(err, "{}", tf1("agent.notice.config", "msg", &clean))?;
        }
        let has_claude_tool = tools.iter().any(|t| t.2.is_some_and(|s| s.id == ID));
        let ok = match &cl_res {
            Some(Ok(Some(f))) => claude_install::print(Some(f)).map(|()| true)?,
            Some(Ok(None)) if has_claude_tool => claude_install::print(None).map(|()| true)?,
            Some(Ok(None)) => true,
            Some(Err(e)) => app::claude_err(e).map(|()| false)?,
            None => false,
        };
        if let Err(e) = &inv_res {
            let why = claude_install::reason(e);
            writeln!(
                err,
                "{}",
                tf1("agent.notice.mise_unverified", "reason", &why)
            )?;
        }
        rows.iter()
            .try_for_each(|r| dispatch::print(&r.join(" · ")))?;
        let any = ok || !tools.is_empty();
        return Ok([ExitCode::FAILURE, ExitCode::SUCCESS][usize::from(any)]);
    }
}
pub(crate) fn show_application(sp: &'static BuiltinAgent, tty: bool, ctx: Context<'_>) -> IoCode {
    show_tool(
        (&sp.name, &sp.executable, Some(&sp.id), Some(sp)),
        &[],
        tty,
        ctx,
    )
}
fn show_tool(
    (name, exe, id, sp): (&str, &str, Opt<'_>, Sp),
    users: &[catalog::UserAgent],
    tty: bool,
    ctx: Context<'_>,
) -> IoCode {
    let ln = inst::launcher(exe);
    let inv = match mise::open(None).and_then(|s| s.agent_inventory(users)) {
        Ok(i) => i,
        Err(e) if ln.is_none() && sp.is_some() => return app::adapt(e),
        Err(_) => inst::Inventory::new(),
    };
    let vs = id.and_then(|k| inv.get(k)).map_or_default(Vec::as_slice);
    let tool = (name, exe, sp, vs, ln);
    if tool.3.is_empty() && tool.4.is_none() {
        return app::stop(&tf1("agent.err.not_found", "name", name));
    }
    if !tty {
        if cli::output_format() == op::OutputFormat::Json {
            let [agent, version, status, source] = tool_cells(&tool);
            let installs: Vec<_> = tool
                .3
                .iter()
                .map(|(v, p)| serde_json::json!({"version": v, "path": util::disp(&p.path)}))
                .collect();
            let doc = serde_json::json!({"agent":agent,"id":id,"executable":exe,"version":version,"status":status,"source":source,"launcher":tool.4.as_deref().map(util::disp),"installs":installs});
            return op::emit_json(&doc).map(|()| ExitCode::SUCCESS);
        }
        dispatch::print(&tool_cells(&tool).join(" · "))?;
        for (v, p) in tool.3 {
            dispatch::print(&format!("{v} · {}", p.path.display()))?;
        }
        return Ok(ExitCode::SUCCESS);
    }
    application_detail(&tool, ctx).map(|()| ExitCode::SUCCESS)
}
fn application_detail(tool: &Tool<'_>, ctx: Context<'_>) -> io::Result<()> {
    let (mut keys, mut items) = (Vec::new(), Vec::new());
    let mut add = |k: u8, it| (keys.push(k), items.push(it));
    let claude_dir = claude_plugin::config_dir(None).ok();
    if tool.2.is_some_and(|s| s.id == ID) {
        add(
            0,
            ActionItem::new(t("agent.action.installed_plugins")).key('p'),
        );
        add(5, ActionItem::new(t("agent.action.view_markets")).key('m'));
        if claude_dir
            .as_deref()
            .is_some_and(|d| claude_plugin::settings_path(d).is_file())
        {
            add(6, ActionItem::new(t("agent.action.view_settings")).key('s'));
        }
    } else if tool.2.is_some_and(|s| s.id == "aqua:openai/codex") {
        add(1, ActionItem::new(t("agent.action.view_plugins")).key('l'));
        add(2, ActionItem::new(t("agent.action.view_markets")).key('m'));
    }
    let spec = tool
        .2
        .filter(|s| s.mise_directory.is_some() && !tool.3.is_empty());
    if let Some(s) = spec {
        let cmd = format!("mise upgrade {}", s.id);
        add(
            3,
            ActionItem::new(t("agent.action.upgrade_global"))
                .key('u')
                .preview(cmd),
        );
        add(
            4,
            ActionItem::new(t("agent.action.uninstall_version"))
                .key('x')
                .danger(),
        );
    }
    let [_, ver, st, src] = tool_cells(tool);
    let notes = picker::field_notes(&[
        (t("agent.col.version"), ver),
        (t("agent.col.status"), st),
        (t("agent.col.source"), src),
    ]);
    while let Some(i) = picker::dock(&notes, &items, tool.0)? {
        match keys[i] {
            0 if let Some(d) = claude_dir.as_deref() => _ = plugin::browse_claude(d, None, ctx)?,
            5 => _ = plugin::market::run(PluginHost::Claude, None, MAct::List, false, ctx)?,
            6 if let Some(d) = claude_dir.as_deref() => {
                _ = config::open_range_settings(&claude_plugin::settings_path(d))?;
            }
            1 => _ = plugin::codex::view(None, None, false)?,
            2 => _ = plugin::market::run(PluginHost::Codex, None, MAct::List, false, ctx)?,
            k @ (3 | 4) if let Some(s) = spec => {
                let rm = k == 4;
                let id = if rm {
                    let row = |(v, p): &inst::Installed| vec![v.clone(), util::disp(&p.path)];
                    let vs: Vec<_> = tool.3.iter().map(row).collect();
                    let hdr = [t("agent.col.version"), t("agent.col.path")];
                    let Some(vi) =
                        picker::choose_row(&hdr, &vs, t("agent.title.choose_uninstall"))?
                    else {
                        continue;
                    };
                    format!("{}@{}", s.id, tool.3[vi].0)
                } else {
                    s.id.clone()
                };
                let sel = ObjectArgs::of("mise", &id, "global");
                let c = if !rm && s.id == ID {
                    claude_install::run(CAct::Upgrade, &sel, false)?
                } else {
                    inst::deliver(&sel, rm, false)?
                };
                op::return_if_needed(c == ExitCode::SUCCESS)?;
                return Ok(());
            }
            _ => {}
        }
    }
    Ok(())
}
fn detail(dir: &Path) -> io::Result<()> {
    let sp = claude_plugin::settings_path(dir);
    let inst = mise::open(None).and_then(|s| s.claude()).ok().flatten();
    if cli::output_format() == op::OutputFormat::Json {
        let bin = inst
            .as_ref()
            .and_then(|f| f.4.as_ref().map(|p| util::disp(&p.path)));
        let doc = serde_json::json!({"agent":claude_plugin::DEFAULT_NAME,"config_dir":util::disp(dir),"settings_path":sp.is_file().then(|| util::disp(&sp)),"mise_request":inst.as_ref().map(|f| f.2.as_str()),"version":inst.as_ref().map(|f| f.3.as_str()),"binary":bin});
        return op::emit_json(&doc);
    }
    dispatch::print(&claude_plugin::label(dir))?;
    if let Some(f) = &inst {
        claude_install::print(Some(f))?;
    } else if mise::open(None).and_then(|s| s.claude()).is_ok() {
        claude_install::print(None)?;
    }
    if sp.is_file() {
        let q = util::quote(&util::disp(&sp));
        dispatch::print(&tf1("agent.hint.config_show", "target", &q))?;
    }
    Ok(())
}
