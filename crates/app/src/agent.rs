//! 终端 Agent、Claude 配置范围、插件与市场入口。

use crate::catalog::{self, BuiltinAgent};
use crate::claude_plugin::{self, Action as PAct, Context, MANAGER, Plugin};
use crate::claude_ranges::{Range, Ranges, profile_name_matches};
use crate::cli::{self, AgentCommand as AC, AgentMarkets as AM, AgentPlugins as AP};
use crate::cli::{ObjectArgs, PluginArgs};
use crate::marketplace::{self, Action as MAct, Host};
use crate::mise::claude::{Action as CAct, ID};
use crate::mise::{self, agents as inst};
use crate::terminal::picker::{self, ActionItem};
use crate::terminal::{operation as op, presentation::tty};
use crate::{app, claude_drift, claude_install, codex_plugin, config, dispatch, output, util};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::{env, process::ExitCode};

type Opt<'a> = Option<&'a str>;
type IoCode = io::Result<ExitCode>;
type RangeRes = io::Result<Result<Range, ExitCode>>;
type ReqRes<'a> = io::Result<Result<(Range, &'a str, &'a str), ExitCode>>;
type Sp = Option<&'static BuiltinAgent>;
type Tool<'a> = (&'a str, &'a str, Sp, &'a [inst::Installed], Option<PathBuf>);

pub(crate) fn run(cmd: Option<&AC>, caller: Opt<'_>, project: Opt<'_>) -> IoCode {
    let (ctx, is_tty) = ((caller, project), tty());
    match cmd {
        None | Some(AC::List) => show_agents(cmd.is_none() && is_tty, ctx),
        Some(AC::Show(s)) => show_named(s.name.as_deref(), &s.selector, is_tty, ctx),
        Some(AC::Plugin(s)) => run_plugins(s.c.as_ref(), caller, project),
        Some(AC::Marketplace(s)) => run_markets(s.c.as_ref(), caller, project),
        Some(AC::Upgrade(w) | AC::Uninstall(w) | AC::Pin(w)) => {
            let ver = !matches!(cmd, Some(AC::Upgrade(_)));
            let sel = match inst::recognize(&w.args.resolve(), ver) {
                Ok(s) => s,
                Err(r) => return app::stop(&r),
            };
            let id = sel.id.as_deref();
            let man = id.and_then(inst::managed);
            match cmd {
                Some(AC::Upgrade(_)) => match man {
                    Some(s) if s.id == ID => claude_install::run(CAct::Upgrade, &sel, w.preview),
                    Some(_) => inst::deliver(&sel, false, w.preview),
                    None => app::stop("请指定要升级的终端 Agent。"),
                },
                Some(AC::Uninstall(_))
                    if sel.manager.as_deref() == Some("mise") || man.is_some() =>
                {
                    inst::deliver(&sel, true, w.preview)
                }
                Some(AC::Uninstall(_)) => app::stop("卸载请写 名称@完整版本 或 --id 工具@版本。"),
                _ => {
                    let base = id.map(|i| i.rsplit_once('@').map_or(i, |(x, _)| x));
                    if base.and_then(inst::managed).is_some_and(|s| s.id != ID) {
                        return app::stop("所选终端 Agent 不支持版本固定。");
                    }
                    claude_install::pin(&sel, w.preview)
                }
            }
        }
    }
}
pub(crate) fn cap_claude_range(sc: Opt<'_>, is_tty: bool) -> RangeRes {
    resolve_range(&Ranges::discover(), None, sc, is_tty)
}
fn show_named(name: Opt<'_>, sel: &ObjectArgs, is_tty: bool, ctx: Context<'_>) -> IoCode {
    let (ranges, (mgr, id, sc)) = (Ranges::discover(), sel.parts());
    // CE-E8: preserve user-supplied --manager / --scope.
    let mut spec = id.and_then(inst::managed).filter(|s| s.id != ID);
    let hit_p = |r: &Range, n: &str| profile_name_matches(&r.name, n) || r.dir == Path::new(n);
    if let (None, None, Some(n)) = (spec, id, name)
        && !ranges.rows.iter().any(|r| hit_p(r, n))
    {
        spec = match inst::recognize(&sel.with_target(Some(n)), false) {
            Ok(s) => s.id.as_deref().and_then(inst::managed),
            Err(r) => return app::stop(&r),
        };
    }
    if let Some(s) = spec {
        return if mgr.is_none_or(|x| x == "mise") && sc.is_none_or(|s| s == "global") {
            show_application(s, is_tty, ctx)
        } else {
            app::stop("Agent 范围用 --manager mise --scope global。")
        };
    }
    if mgr.is_some_and(|x| x != "mise") || id.is_some_and(|i| i != ID) {
        return app::stop("Claude 配置范围用 --manager mise 和 --id aqua:anthropics/claude-code。");
    }
    match resolve_range(&ranges, name, sc, is_tty)? {
        Ok(r) => detail(&r, ctx, is_tty, true).map(|()| ExitCode::SUCCESS),
        Err(c) => Ok(c),
    }
}
fn claude_req<'a>(sel: &'a ObjectArgs, lay: Opt<'a>, def: Opt<'a>, ctx: Context<'_>) -> ReqRes<'a> {
    let Some(layer @ ("user" | "project" | "local")) = lay.or(def) else {
        return app::stop("请指定 --plugin-scope user、project 或 local。").map(Err);
    };
    if layer != "user"
        && let Err(r) = claude_plugin::project_root(ctx)
    {
        return app::stop(&r).map(Err);
    }
    let (ranges, is_tty) = (Ranges::discover(), tty());
    if def.is_none() && !is_tty && sel.scope.is_none() {
        let ls: Vec<_> = ranges.rows.iter().map(Range::label).collect();
        return app::stop(&format!("请指定绝对 --scope。\n{}", ls.join("\n"))).map(Err);
    }
    let range = match resolve_range(&ranges, None, sel.scope.as_deref(), is_tty)? {
        Ok(r) => r,
        Err(c) => return Ok(Err(c)),
    };
    let Some(id) = sel.id.as_deref().filter(|i| claude_plugin::valid_id(i)) else {
        return app::stop("请指定完整的 --id NAME@MARKET。").map(Err);
    };
    Ok(Ok((range, layer, id)))
}
pub(crate) fn run_plugins(cmd: Option<&AP>, caller: Opt<'_>, project: Opt<'_>) -> IoCode {
    let (ctx, is_tty) = ((caller, project), tty());
    let (sel, layer, name, show) = match cmd {
        None => (ObjectArgs::default(), None, None, false),
        Some(AP::List { plugin_scope, sel }) => {
            let (s, l, n) = (
                sel.selector.clone(),
                plugin_scope.as_deref(),
                sel.name.as_deref(),
            );
            (s, l, n, false)
        }
        Some(AP::Show(t)) => (t.args.resolve(), t.plugin_scope.as_deref(), None, true),
        Some(AP::Install(a)) => return write_plugin(a, PAct::Install, ctx),
        Some(AP::Upgrade(a)) => return write_plugin(a, PAct::Update, ctx),
        Some(AP::Uninstall(a)) => return write_plugin(a, PAct::Uninstall, ctx),
        Some(AP::Enable(a)) => return write_plugin(a, PAct::Enable, ctx),
        Some(AP::Disable(a)) => return write_plugin(a, PAct::Disable, ctx),
    };
    let mgr = sel.manager.as_deref();
    if mgr == Some(codex_plugin::MANAGER) {
        return if !show && layer.is_some() {
            app::stop("Codex 插件用 --scope 指定目录。")
        } else {
            codex_plugin::view(&sel, show)
        };
    }
    if show || (mgr == Some(MANAGER) && sel.id.is_some()) {
        if mgr.is_some_and(|m| m != MANAGER) {
            return app::stop("请指定可查询的插件宿主。");
        }
        return match claude_req(&sel, layer, Some("user"), ctx)? {
            Ok((r, l, id)) => claude_drift::plugin(&r, l, id, ctx).map(|()| ExitCode::SUCCESS),
            Err(c) => Ok(c),
        };
    }
    if mgr.is_some_and(|m| m != MANAGER && m != "mise") {
        return app::stop("请指定可查询的插件宿主。");
    }
    let range = match resolve_range(&Ranges::discover(), name, sel.scope.as_deref(), is_tty)? {
        Ok(r) => r,
        Err(c) => return Ok(c),
    };
    if is_tty {
        return browse_plugins(&range, layer, ctx);
    }
    let res = match layer {
        Some(l) => claude_plugin::scoped_list(&range, ctx, l),
        None => claude_plugin::list(&range, ctx),
    };
    let (list, ro) = match res {
        Ok(l) => l,
        Err(e) => return app::stop(&format!("{} · 插件查询失败 · {e}", range.label())),
    };
    let one = |p: &Plugin| {
        vec![
            range.name.clone(),
            p.id.clone(),
            p.scope.clone(),
            pstate(p).into(),
        ]
    };
    let rows: Vec<_> = list.iter().map(one).collect();
    if cli::output_format().emit(&["配置", "插件", "范围", "状态"], &rows)? {
        return Ok(ExitCode::SUCCESS);
    }
    if layer.is_none() {
        dispatch::print(&format!("插件 · {}", range.label()))?;
    }
    if let Some(p) = &ro {
        dispatch::print(&format!("仅查看 · {}", p.display()))?;
    }
    list.iter()
        .try_for_each(|p| dispatch::print(&p.label(&range)))?;
    Ok(ExitCode::SUCCESS)
}
fn write_plugin(args: &PluginArgs, act: PAct, ctx: Context<'_>) -> IoCode {
    let mut sel = args.target.args.resolve();
    let mgr = sel.manager.as_deref();
    if mgr == Some(codex_plugin::MANAGER) {
        if args.target.plugin_scope.is_some() || !matches!(act, PAct::Install | PAct::Uninstall) {
            return app::stop("Codex CLI 仅支持插件安装和卸载，刷新市场用 mo market refresh。");
        }
        if sel.scope.is_none() {
            sel.scope = Some(match env::var("CODEX_HOME") {
                Ok(h) => h,
                Err(env::VarError::NotPresent) => match dispatch::home() {
                    Ok(h) => util::disp(&h.path.join(".codex")),
                    Err(r) => return app::stop(&r),
                },
                Err(_) => return app::stop("CODEX_HOME 无效，请用 --scope 指定目录。"),
            });
        }
        return codex_plugin::mutate(&sel, act == PAct::Uninstall, args.preview);
    }
    if mgr != Some(MANAGER) {
        return app::stop("请指定 --manager claude-plugin 或该动作支持的宿主。");
    }
    match claude_req(&sel, args.target.plugin_scope.as_deref(), None, ctx)? {
        Ok((r, l, id)) => claude_plugin::write(&r, l, id, act, ctx, args.preview),
        Err(c) => Ok(c),
    }
}
pub(crate) fn run_markets(cmd: Option<&AM>, caller: Opt<'_>, project: Opt<'_>) -> IoCode {
    let (ctx, empty) = ((caller, project), ObjectArgs::default());
    let (sel, act, prev) = match cmd {
        None => (&empty, MAct::List, false),
        Some(AM::List(s)) => (s, MAct::List, false),
        Some(AM::Add { source, write }) => (&write.selector, MAct::Add(source), write.preview),
        Some(AM::Refresh(m)) => (&m.write.selector, MAct::Refresh(&m.name), m.write.preview),
        Some(AM::Remove(m)) => (&m.write.selector, MAct::Remove(&m.name), m.write.preview),
    };
    let host = match sel.manager.as_deref() {
        Some(m) if m == codex_plugin::MANAGER => Host::Codex,
        Some(m) if m == MANAGER => Host::Claude,
        None if tty() => {
            let opts = [vec!["Claude Code".into()], vec!["Codex".into()]];
            let Some(i) = picker::choose_row(&["宿主"], &opts, "选择宿主")? else {
                return Ok(ExitCode::SUCCESS);
            };
            [Host::Claude, Host::Codex][i]
        }
        _ => return app::stop("请用 --manager claude-plugin 或 codex-plugin 指定宿主。"),
    };
    marketplace::run(host, sel.scope.as_deref(), act, prev, ctx)
}
fn resolve_range(rs: &Ranges, name: Opt<'_>, sc: Opt<'_>, is_tty: bool) -> RangeRes {
    rs.print_diagnostics()?;
    let hit = |r: &&Range| {
        name.is_none_or(|v| profile_name_matches(&r.name, v) || r.dir == Path::new(v))
            && sc.is_none_or(|v| r.dir == Path::new(v))
    };
    let hits: Vec<_> = rs.rows.iter().filter(hit).collect();
    match hits.as_slice() {
        [r] => Ok(Ok((*r).clone())),
        [] => app::stop("没有可核实的 Claude 配置范围。").map(Err),
        _ if is_tty => {
            let rows: Vec<_> = hits.iter().map(|r| r.cells()).collect();
            let i = picker::choose_named_row(Range::HEADERS, &rows, "Claude Code 配置目录")?;
            Ok(i.map(|k| hits[k].clone()).ok_or(ExitCode::SUCCESS))
        }
        _ => {
            let ls: Vec<_> = hits.iter().map(|r| r.label()).collect();
            let msg = format!(
                "Claude 配置范围不唯一，请指定绝对 --scope。\n{}",
                ls.join("\n")
            );
            app::stop(&msg).map(Err)
        }
    }
}
fn tool_cells(t: &Tool<'_>) -> [String; 4] {
    let (vs, ln) = (t.3, t.4.as_ref());
    let res = ln.and_then(|p| p.canonicalize().ok());
    let (ver, st) = if let Some(a) = vs.iter().find(|v| Some(&v.1.path) == res.as_ref()) {
        (a.0.clone(), "当前入口")
    } else if vs.is_empty() {
        let tag = ["配置可见", "入口可见"][usize::from(ln.is_some())];
        ("—".into(), tag)
    } else {
        let all: Vec<_> = vs.iter().map(|r| r.0.as_str()).collect();
        (all.join("、"), "已安装")
    };
    let src = if vs.is_empty() {
        ln.map_or_else(|| "—".into(), |p| util::disp(p))
    } else {
        "mise".into()
    };
    [t.0.into(), ver, st.into(), src]
}
fn show_agents(is_tty: bool, ctx: Context<'_>) -> IoCode {
    let builtin = catalog::builtin().map_err(io::Error::other)?;
    let ((u_agents, u_notices), mut focus) = (catalog::user(builtin), None::<String>);
    loop {
        let (cl_res, inv_res, ranges) = std::thread::scope(|s| {
            let c = (!is_tty).then(|| s.spawn(|| mise::open(None).and_then(|x| x.claude())));
            let r = s.spawn(Ranges::discover);
            let inv = mise::open(None).and_then(|x| x.agent_inventory(&u_agents));
            let rng = r.join().unwrap_or_else(|_| Ranges::discover());
            (c.and_then(|j| j.join().ok()), inv, rng)
        });
        let mut tools: Vec<Tool<'_>> = Vec::new();
        let (empty, prof) = (inst::Inventory::new(), is_tty && !ranges.rows.is_empty());
        let inv = inv_res.as_ref().unwrap_or(&empty);
        let mut push = |name, exe, id: Opt<'_>, sp| {
            let vs = id.and_then(|k| inv.get(k)).map_or_default(Vec::as_slice);
            let ln = inst::launcher(exe);
            if !vs.is_empty() || ln.is_some() || (id == Some(ID) && prof) {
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
        let hdr = &["终端 Agent", "版本", "状态", "来源"];
        if is_tty {
            if rows.is_empty() && u_notices.is_empty() {
                return dispatch::print("没有发现已知终端 Agent。").map(|()| ExitCode::SUCCESS);
            }
            let title = ["终端 Agent（待核验）", "终端 Agent"][usize::from(inv_res.is_ok())];
            let eq = |t: &Tool<'_>| Some(t.1) == focus.as_deref();
            let pos = tools.iter().position(eq).unwrap_or(0);
            let Some(i) = picker::rows_with_notices(hdr, &rows, &u_notices, title, pos)? else {
                return Ok(ExitCode::SUCCESS);
            };
            focus = Some(tools[i].1.to_owned());
            application_detail(&tools[i], &ranges, ctx)?;
            continue;
        }
        if cli::output_format().emit(hdr, &rows)? {
            return Ok(ExitCode::SUCCESS);
        }
        let mut err = io::stderr();
        for (src, r) in &u_notices {
            let clean = output::sanitize(&format!("{src} · {r}"), false);
            writeln!(err, "Agent 配置 · {clean}")?;
        }
        let ok = match &cl_res {
            Some(Ok(f)) => claude_install::print(f.as_ref()).map(|()| true)?,
            Some(Err(e)) => app::claude_err(e).map(|()| false)?,
            None => false,
        };
        if let Err(e) = &inv_res {
            writeln!(err, "mise 清单待核验 · {}", claude_install::reason(e))?;
        }
        rows.iter()
            .try_for_each(|r| dispatch::print(&r.join(" · ")))?;
        ranges.print()?;
        let any = ok || !ranges.rows.is_empty() || !tools.is_empty();
        return Ok([ExitCode::FAILURE, ExitCode::SUCCESS][usize::from(any)]);
    }
}
pub(crate) fn show_application(sp: &'static BuiltinAgent, tty: bool, ctx: Context<'_>) -> IoCode {
    let ln = inst::launcher(&sp.executable);
    let inv = match mise::open(None).and_then(|s| s.agent_inventory(&[])) {
        Ok(i) => i,
        Err(e) if ln.is_none() => return app::adapt(e),
        Err(_) => inst::Inventory::new(),
    };
    let vs = inv.get(&sp.id).map_or_default(Vec::as_slice);
    let tool = (sp.name.as_str(), sp.executable.as_str(), Some(sp), vs, ln);
    if tool.3.is_empty() && tool.4.is_none() {
        return app::stop(&format!("没有发现 {}。", sp.name));
    }
    if !tty {
        dispatch::print(&tool_cells(&tool).join(" · "))?;
        for (v, p) in tool.3 {
            dispatch::print(&format!("{v} · {}", p.path.display()))?;
        }
        return Ok(ExitCode::SUCCESS);
    }
    application_detail(&tool, &Ranges::discover(), ctx).map(|()| ExitCode::SUCCESS)
}
fn application_detail(tool: &Tool<'_>, ranges: &Ranges, ctx: Context<'_>) -> io::Result<()> {
    let (mut keys, mut items) = (Vec::new(), Vec::new());
    let mut add = |k: u8, it| (keys.push(k), items.push(it));
    if tool.2.is_some_and(|s| s.id == ID) {
        add(0, ActionItem::new("Claude Code 配置目录").key('p'));
    } else if tool.2.is_some_and(|s| s.id == "aqua:openai/codex") {
        add(1, ActionItem::new("查看本地插件").key('l'));
        add(2, ActionItem::new("查看本地市场").key('m'));
    }
    let spec = tool
        .2
        .filter(|s| s.mise_directory.is_some() && !tool.3.is_empty());
    if let Some(s) = spec {
        let cmd = format!("mise upgrade {}", s.id);
        add(3, ActionItem::new("升级（全局配置）").key('u').preview(cmd));
        add(4, ActionItem::new("卸载版本").key('x').danger());
    }
    let [_, ver, st, src] = tool_cells(tool);
    let notes = picker::field_notes(&[("版本", ver), ("状态", st), ("来源", src)]);
    while let Some(i) = picker::dock(&notes, &items, tool.0)? {
        match keys[i] {
            0 => {
                let rows: Vec<_> = ranges.rows.iter().map(Range::cells).collect();
                let ttl = "Claude Code 配置目录";
                while let Some(ri) = picker::choose_named_row(Range::HEADERS, &rows, ttl)? {
                    detail(&ranges.rows[ri], ctx, true, false)?;
                }
            }
            1 => drop(codex_plugin::view(&ObjectArgs::default(), false)?),
            2 => drop(marketplace::run(Host::Codex, None, MAct::List, false, ctx)?),
            k @ (3 | 4) if let Some(s) = spec => {
                let rm = k == 4;
                let id = if rm {
                    let row = |(v, p): &inst::Installed| vec![v.clone(), util::disp(&p.path)];
                    let vs: Vec<_> = tool.3.iter().map(row).collect();
                    let Some(vi) = picker::choose_row(&["版本", "路径"], &vs, "选择卸载版本")?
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
fn detail(range: &Range, ctx: Context<'_>, is_tty: bool, show_inst: bool) -> io::Result<()> {
    if !is_tty {
        dispatch::print(&range.line())?;
        if show_inst && let Ok(f) = mise::open(None).and_then(|s| s.claude()) {
            claude_install::print(f.as_ref())?;
        }
        if range.settings == Some(true) {
            let q = util::quote(&util::disp(&range.settings_path()));
            dispatch::print(&format!("配置 · mo config show {q}"))?;
        }
        return Ok(());
    }
    let notes = picker::field_notes(&[("配置目录", util::disp(&range.dir))]);
    let mut acts = vec![
        ActionItem::new("已安装插件").key('p'),
        ActionItem::new("查看本地市场").key('m'),
    ];
    acts.extend(
        (range.settings == Some(true)).then(|| ActionItem::new("查看 settings.json").key('s')),
    );
    let dir = range.dir.to_string_lossy();
    while let Some(i) = picker::dock(&notes, &acts, &range.name)? {
        let _ = match i {
            0 => browse_plugins(range, None, ctx)?, // ui-opus #6
            1 => marketplace::run(Host::Claude, Some(&dir), MAct::List, false, ctx)?,
            _ => config::open_range_settings(&range.settings_path())?,
        };
    }
    Ok(())
}
fn pstate(r: &Plugin) -> &'static str {
    let on = ["已停用", "已启用"][usize::from(r.enabled)];
    [on, "可安装"][usize::from(r.candidate)]
}
fn browse_plugins(range: &Range, layer: Opt<'_>, ctx: Context<'_>) -> IoCode {
    let target = layer.unwrap_or("user");
    let msg = |t, m: &str| picker::message(t, &[m.into()]).map(|()| ExitCode::SUCCESS);
    loop {
        let mut res = claude_plugin::scoped_list(range, ctx, target);
        if res.is_err() && target == "user" {
            res = claude_plugin::list(range, ctx);
        }
        let (list, ro_p) = match res {
            Ok((rs, r)) if !rs.is_empty() => (rs, r),
            Ok(_) => return msg(&range.name, "没有插件。"),
            Err(r) => return msg("Claude 插件", &r),
        };
        let one = |r: &Plugin| vec![r.id.clone(), r.scope.clone(), pstate(r).into()];
        let rows: Vec<_> = list.iter().map(one).collect();
        let Some(i) = picker::choose_row(&["插件", "范围", "状态"], &rows, "Claude 插件")?
        else {
            return Ok(ExitCode::SUCCESS);
        };
        let (p, ro) = (&list[i], ro_p.is_some());
        let (mut acts, mut dock) = (Vec::new(), Vec::new());
        if !ro {
            if p.candidate {
                acts.push(PAct::Install);
            } else {
                let tog = [PAct::Enable, PAct::Disable][usize::from(p.enabled)];
                acts.extend([tog, PAct::Update, PAct::Uninstall]);
            }
            for &a in &acts {
                let it = ActionItem::new(a.title());
                let dng = matches!(a, PAct::Uninstall | PAct::Disable);
                dock.push(if dng { it.danger() } else { it });
            }
            dock.push(ActionItem::new("查看配置对照").key('c'));
        }
        let fs = [
            ("配置", range.name.clone()),
            ("状态", pstate(p).into()),
            ("范围", p.scope.clone()),
        ];
        let mut notes = picker::field_notes(&fs);
        notes.extend(ro.then(|| "当前只能查看插件".into()));
        while let Some(ai) = picker::dock(&notes, &dock, &p.id)? {
            if let Some(&act) = acts.get(ai) {
                let c = claude_plugin::write(range, target, &p.id, act, ctx, false)?;
                op::return_if_needed(c == ExitCode::SUCCESS)?;
                break;
            }
            let rep = claude_drift::plugin_report(range, target, &p.id, ctx);
            let hdr = &["配置", "已安装", "启用声明"];
            let mut comp = picker::table_notes(hdr, &rep.status_rows(), &[14, 8, 8], true);
            comp.extend(rep.evidence());
            picker::message("插件配置对照", &comp)?;
        }
    }
}
