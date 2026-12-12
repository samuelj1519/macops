//! App listing, selection, detail view, preview, and native handoff.
use crate::cli::{self, AppCommand as AC, ObjectArgs};
use crate::i18n::{pick, t, tf1, tf2};
pub(crate) use crate::mise::claude::{adapt, claude_err};
use crate::mise::{
    self, Class, Install, MiseError, Request, World, agents::Choice, claude as cl_i, claude::ID,
};
use crate::native_app::{self, Action, Inventory, Snapshot, execution::Launch};
use crate::object::{ObjectKey, Selector};
use crate::plugin::{Context, claude as cl_p};
use crate::terminal::operation::{self as op, OutputFormat};
use crate::terminal::picker::{self, ActionItem};
use crate::terminal::presentation::{self as ui, PanelLine};
use crate::util::{disp, shell_arg};
use crate::{agent, dispatch, output};
use std::{env, io, io::Write as _, path::Path, process::ExitCode, sync::Arc};
const COLS: [&str; 6] = [
    "app.col.name",
    "app.col.manager",
    "app.col.version",
    "app.col.status",
    "app.col.scope",
    "app.col.id",
];
const OUT_KEYS: [&str; 4] = [COLS[1], COLS[5], COLS[4], COLS[3]];
type Opt<'a> = Option<&'a str>;
type IoCode = io::Result<ExitCode>;
type ClaudeRes = Result<Option<Arc<mise::claude::ClaudeInstall>>, MiseError>;
type MiseView = (Option<mise::Session>, World, Option<MiseError>);
#[derive(Clone, Copy, PartialEq, Eq)]
enum Verb {
    Show,
    Install,
    Upgrade(bool),
    Unuse,
    Uninstall,
}
impl Verb {
    fn title(self) -> &'static str {
        match self {
            Self::Upgrade(_) => "upgrade",
            Self::Unuse => "unuse",
            Self::Uninstall => "uninstall",
            _ => t("app.verb.show"),
        }
    }
}
#[derive(Clone)]
enum Item {
    Req(Request),
    Inst(Install, bool),
    Nat(Arc<Snapshot>, usize),
    Claude(Arc<mise::claude::ClaudeInstall>),
    Agent(&'static crate::catalog::BuiltinAgent, ObjectKey, String),
}
impl Item {
    fn key(&self) -> &ObjectKey {
        match self {
            Self::Req(r) => &r.0,
            Self::Inst(r, _) => &r.key,
            Self::Nat(s, i) => &s.records[*i].key,
            Self::Claude(c) => &c.0,
            Self::Agent(_, k, _) => k,
        }
    }
    fn fields(&self) -> ([String; 6], Option<String>) {
        let (key, mut ex) = (self.key(), None);
        let (name, ver, st, sc): (&str, &str, &str, String) = match self {
            Self::Req(r) => {
                let note = r.note();
                ex = (!note.is_empty()).then(|| note.into());
                let st = if r.3 {
                    t("app.status.active")
                } else {
                    pick(
                        note.is_empty(),
                        "app.status.readonly",
                        "app.status.candidate",
                    )
                };
                ("Node", &r.1, st, format!("{} {}", r.2.label(), key.scope))
            }
            Self::Inst(i, ok) => {
                ex = (!*ok).then(|| t("app.note.mise_unverified").into());
                let st = pick(*ok, "app.status.installed_only", "app.status.installed");
                let sc = tf1("app.scope.install", "path", &disp(&i.canonical));
                ("Node", &i.version, st, sc)
            }
            Self::Nat(s, idx) => {
                let (rec, lim) = (&s.records[*idx], s.listing_limit(*idx));
                ex = lim.map(str::to_owned);
                let g = rec.group.as_deref().and_then(Path::file_name);
                let f = |x: &std::ffi::OsStr| tf1("app.scope.group", "name", &x.to_string_lossy());
                let st = pick(
                    lim.is_some(),
                    "app.status.installed",
                    "app.status.view_only",
                );
                let sc = g.map_or_else(|| key.scope.clone(), f);
                (&rec.name, &rec.version, st, sc)
            }
            Self::Claude(c) => {
                let st = pick(
                    c.4.is_some(),
                    "app.status.declared_only",
                    "app.status.installed",
                );
                ("Claude Code", &c.3, st, key.scope.clone())
            }
            Self::Agent(sp, _, v) => (&sp.name, v, t("app.status.installed"), key.scope.clone()),
        };
        let (m, i) = (key.manager.clone(), key.id.clone());
        ([name.into(), m, ver.into(), st.into(), sc, i], ex)
    }
    fn out_row(&self) -> Vec<String> {
        let ([n, m, v, s, _, id], _) = self.fields();
        vec![m, id, self.key().scope.clone(), format!("{n} · {v} · {s}")]
    }
    fn notes(&self, ok: bool) -> Vec<String> {
        let ([n, m, v, mut st, sc, id], ex) = self.fields();
        if !ok {
            st = format!("{st} · {}", t("app.status.view_only"));
        }
        let fs = [
            (t("app.field.status"), st),
            (t("app.field.source"), m),
            (t("app.field.id"), id),
            (t("app.field.scope"), sc),
        ];
        let mut out = vec![format!("{n} {v}")];
        out.extend(picker::field_notes(&fs));
        out.extend(ex);
        if let Self::Agent(s, key, _) = self {
            let up = ObjectKey::new("mise", &s.id, "global");
            out.push(format!("mo app upgrade {}", up.flags()));
            out.push(format!("mo app uninstall {}", key.flags()));
        }
        out
    }
}
pub(crate) fn run(cmd: Option<&AC>, caller: Opt<'_>, project: Opt<'_>) -> IoCode {
    let (tty, ctx) = (ui::tty(), (caller, project));
    if cmd.is_none() && tty {
        return browse(ctx);
    }
    let (arg, verb, prev, mode) = match cmd {
        None => (None, Verb::Show, false, 0u8),
        Some(AC::List(a)) => (Some(a), Verb::Show, false, 0),
        Some(AC::Show(a)) => (Some(a), Verb::Show, false, 1),
        Some(AC::Install(w)) => (Some(&w.args), Verb::Install, w.preview, 0),
        Some(AC::Upgrade { latest, write: w }) => {
            (Some(&w.args), Verb::Upgrade(*latest), w.preview, 1)
        }
        Some(AC::Unuse(w)) => (Some(&w.args), Verb::Unuse, w.preview, 0),
        Some(AC::Uninstall(w)) => (Some(&w.args), Verb::Uninstall, w.preview, 2),
        Some(AC::Pin(w)) => (Some(&w.args), Verb::Show, w.preview, 2),
    };
    let raw = arg.map_or_else(ObjectArgs::default, cli::TargetArgs::resolve);
    let is_write = verb != Verb::Show || matches!(cmd, Some(AC::Pin(_)));
    if is_write && !tty && !cli::preview_only(prev) && arg.is_some_and(|a| a.selector.id.is_none())
    {
        return stop_code(2, t("app.err.need_id"));
    }
    let owned = if mode > 0 && raw.manager.as_deref().is_none_or(|m| m == "mise") {
        let pin = matches!(cmd, Some(AC::Pin(_)));
        match mise::agents::recognize(raw, mode == 2 || !is_write, !pin, is_write) {
            Ok(Choice::Target(s)) => s,
            Ok(Choice::Registered(u)) => return agent::show_user(&u, tty, ctx),
            Ok(Choice::Cancel) => return Ok(ExitCode::SUCCESS),
            Err((c, r)) => return stop_code(c, &r),
        }
    } else {
        raw
    };
    if matches!(cmd, Some(AC::Pin(_))) {
        return cl_i::pin(&owned, prev);
    }
    if let Some(res) = route_agent(cmd, &owned, verb, (prev, tty), ctx) {
        return res;
    }
    let (mgr, id, sc) = owned.parts();
    if let Some(m) = mgr.filter(|m| !matches!(*m, "mise" | "homebrew" | "npm" | "pnpm")) {
        return stop(&tf1("app.err.unsupported_manager", "manager", m));
    }
    if verb == Verb::Install {
        return match (mgr, id, sc) {
            (Some("mise"), _, _) => stop(t("app.err.install_managers")),
            (Some(m), Some(id), Some(s)) => Inventory::install_direct(m, id, s, prev),
            _ => stop(t("app.err.install_args")),
        };
    }
    match (verb, mgr, id) {
        (v, _, None) if v != Verb::Show && !tty => return stop_code(2, t("app.err.need_id")),
        (Verb::Unuse, Some(x), _) if x != "mise" => return stop(t("app.err.unuse_mise_only")),
        (Verb::Upgrade(_), Some("mise"), _) => return stop(t("app.err.mise_upgrade_direct")),
        _ => {}
    }
    let list = matches!(cmd, None | Some(AC::List(_)));
    let cl = verb == Verb::Show
        && mgr.is_none_or(|x| x == "mise")
        && id.is_none_or(|x| x == ID)
        && sc.is_none_or(|x| x == "global");
    if cl && !list && id == Some(ID) {
        return cl_i::open_app(ctx, tty);
    }
    let (view, sel) = (
        load_view(ctx, mgr, sc, cl, verb == Verb::Show),
        Selector::new(mgr, id, sc),
    );
    dispatch(&view, verb, sel, (prev, tty, list), ctx)
}
type Flags = (bool, bool);
fn route_agent(
    c: Option<&AC>,
    s: &ObjectArgs,
    v: Verb,
    (pv, tty): Flags,
    ctx: Context<'_>,
) -> Option<IoCode> {
    let (mgr, id, sc) = s.parts();
    let (is_m, may_m) = (mgr == Some("mise"), mgr.is_none_or(|m| m == "mise"));
    let man = id.and_then(mise::agents::managed);
    match v {
        Verb::Show
            if matches!(c, Some(AC::Show(_))) && may_m && sc.is_none_or(|x| x == "global") =>
        {
            let sp = man.filter(|x| x.id != ID)?;
            Some(agent::show_application(sp, tty, ctx))
        }
        Verb::Upgrade(lat)
            if (is_m && (man.is_some() || id.is_none())) || (may_m && id == Some(ID)) =>
        {
            Some(if lat {
                stop(t("app.err.mise_upgrade_no_latest"))
            } else if man.is_some_and(|x| x.id != ID) {
                mise::agents::deliver(s, false, pv)
            } else {
                cl_i::run(mise::claude::Action::Upgrade, s, pv)
            })
        }
        Verb::Uninstall if is_m => {
            if man.is_none() {
                mise::agents::managed(id?.rsplit_once('@')?.0)?;
            }
            Some(mise::agents::deliver(s, true, pv))
        }
        _ => None,
    }
}
struct View(MiseView, Inventory, Option<ClaudeRes>, Vec<Item>);
fn load_view(ctx: Context<'_>, mgr: Opt<'_>, sc: Opt<'_>, cl: bool, list: bool) -> View {
    std::thread::scope(|s| {
        let do_n = mgr.is_none_or(|m| m != "mise");
        let nj = do_n.then(|| s.spawn(move || Inventory::scan(mgr)));
        let cj = cl.then(|| s.spawn(|| mise::open(None)?.claude().map(|v| v.map(Arc::new))));
        let (mut ses, mut err, mut world, mut ags) = (None, None, World::empty(), Vec::new());
        if mgr.is_none_or(|m| m == "mise") {
            let cwde = |e: io::Error| MiseError::Text(tf1("app.err.cwd", "err", &e.to_string()));
            let r = env::current_dir()
                .map_err(cwde)
                .and_then(|c| mise::resolve(&c, ctx.0, ctx.1, sc != Some("global")))
                .and_then(|p| mise::open(p.as_deref()))
                .and_then(|x| {
                    let res = x.discover();
                    if res.is_err() && list {
                        match x.installed_node_checked() {
                            Ok(v) => world.3 = v,
                            Err(ie) => world.4 = Some(cl_i::reason(&ie)),
                        }
                    }
                    res.map(|w| (x, w))
                });
            match r {
                Ok((x, w)) => (ses, world) = (Some(x), w),
                Err(e) => err = Some(e),
            }
            if list {
                let errors = mise::agents::builtins(ses.as_ref(), false, |sp, vs| {
                    for (v, _) in vs {
                        let key = ObjectKey::new("mise", &format!("{}@{v}", sp.id), "global");
                        ags.push(Item::Agent(sp, key, v));
                    }
                });
                world.4 = world.4.or_else(|| errors.into_iter().next());
            }
        }
        let inv = nj.and_then(|j| j.join().ok()).unwrap_or_default();
        View((ses, world, err), inv, cj.and_then(|j| j.join().ok()), ags)
    })
}
fn view_items(v: &View, sel: Selector<'_>) -> Vec<Item> {
    let (mut out, id) = (Vec::new(), sel.id.filter(|i| *i != "node"));
    let scope = std::cell::OnceCell::new();
    let sc_ok = |cls: Option<Class>, p: &Path| match (sel.scope, cls) {
        (None, _)
        | (Some("project"), Some(Class::Project))
        | (Some("global"), Some(Class::Global))
        | (Some("system"), Some(Class::System)) => true,
        (Some("project" | "global" | "system"), _) => false,
        (Some(s), _) => scope.get_or_init(|| crate::util::canon_or(s.into())) == p,
    };
    let ok =
        |k: &ObjectKey| sel.manager.is_none_or(|m| m == k.manager) && id.is_none_or(|x| x == k.id);
    for r in &v.0.1.2 {
        let eq = |x: &str| Path::new(&r.0.scope) == Path::new(x);
        let hit = sel.scope.is_some_and(eq) || sc_ok(Some(r.2), &r.4);
        out.extend((ok(&r.0) && hit).then(|| Item::Req(r.clone())));
    }
    for i in &v.0.1.3 {
        let keep = ok(&i.key) && sc_ok(None, &i.canonical);
        out.extend(keep.then(|| Item::Inst(i.clone(), v.0.0.is_some() && i.installed)));
    }
    if let Some(Ok(Some(c))) = &v.2
        && sel.scope.is_none_or(|s| s == "global")
        && sel.id.is_none_or(|x| x == ID)
    {
        out.push(Item::Claude(Arc::clone(c)));
    }
    for ag in &v.3 {
        if let Item::Agent(sp, k, _) = ag
            && sel.manager.is_none_or(|m| m == "mise")
            && sel.scope.is_none_or(|s| s == "global")
            && sel
                .id
                .is_none_or(|x| k.id == x || mise::agents::hit_builtin(sp, x))
        {
            out.push(ag.clone());
        }
    }
    let nat = v.1.rows(sel.id, sel.scope);
    out.extend(nat.into_iter().map(|(s, i)| Item::Nat(s, i)));
    out
}
fn print_notices(v: &View) -> io::Result<()> {
    if let Some(Err(e)) = &v.2 {
        claude_err(e)?;
    }
    let ms = v.0.2.iter().map(cl_i::reason);
    for m in ms.chain(v.0.1.4.iter().cloned()) {
        let _ = stop(&tf1("app.notice.mise", "msg", &m));
    }
    for n in &v.1.notices {
        let m = tf2("app.notice.manager", "manager", n.0.name(), "msg", &n.1);
        let _ = stop(&m);
    }
    Ok(())
}
fn query_notices(v: &View) -> Vec<(String, String)> {
    let m = v.0.2.iter().map(|e| ("mise".into(), cl_i::reason(e)));
    let i = v.0.1.4.iter().map(|s| ("mise".into(), s.clone()));
    let ns = v.1.notices.iter().filter(|n| n.2 && !n.3);
    m.chain(i)
        .chain(ns.map(|n| (n.0.name().into(), n.1.clone())))
        .collect()
}
fn exec_item(v: &View, verb: Verb, item: &Item, prev: bool, pause: bool) -> IoCode {
    if let Item::Nat(snap, idx) = item {
        let act = match verb {
            Verb::Upgrade(latest) => Action::Upgrade { latest },
            Verb::Uninstall => Action::Uninstall,
            _ => return stop(t("app.err.no_native_write")),
        };
        return match native_app::Plan::for_record(snap, *idx, act) {
            Ok(p) => v.1.deliver(verb.title(), &p, prev, pause),
            Err(m) => stop(&m),
        };
    }
    let Some(ses) = &v.0.0 else {
        return stop(t("app.err.mise_source_unverified"));
    };
    let world = &v.0.1;
    let plan = match match (verb, item) {
        (Verb::Unuse, Item::Req(r)) => match world.cd_for(r.2) {
            Some(cd) => mise::unuse_plan(cd, r),
            None => return stop(t("app.err.no_project_dir")),
        },
        (Verb::Uninstall, Item::Inst(i, true)) => {
            mise::uninstall_plan(world.0.as_ref().unwrap_or(&world.1), i, &world.3)
        }
        _ => return stop(t("app.err.no_write_action")),
    } {
        Ok(p) => p,
        Err(e) => return adapt(e),
    };
    let mut launch = Launch::direct("mise");
    let ek: &[&str] = if plan.0 == world.1 {
        let val = plan.0.as_os_str().into();
        launch.env.insert("MISE_CEILING_PATHS".into(), val);
        &["MISE_CEILING_PATHS"]
    } else {
        &[]
    };
    let head = (verb.title(), item.key(), t("app.impact.mise"));
    let oper = dispatch::Operation::new(head, (&launch, &plan.0, &plan.1), (false, ek));
    let chk = || ses.recheck(&plan).map_err(|e| cl_i::reason(&e));
    let rd = || {
        let rm = ses.read_removed(&plan).map_err(|e| cl_i::reason(&e))?;
        let (kept, gone) = if verb == Verb::Unuse {
            ("app.verify.request_remains", "app.verify.request_removed")
        } else {
            ("app.verify.install_remains", "app.verify.install_removed")
        };
        Ok((rm, pick(rm, kept, gone).into()))
    };
    let (code, ver) = oper.run_plan(prev, chk, Some(&rd))?;
    if pause {
        op::return_if_needed(ver.unwrap_or(prev))?;
    }
    Ok(code)
}
type Fl3 = (bool, bool, bool);
fn dispatch(v: &View, verb: Verb, sel: Selector<'_>, fl: Fl3, ctx: Context<'_>) -> IoCode {
    let ((prev, tty, list), mut items) = (fl, view_items(v, sel));
    let has_m = v.0.0.is_some() || !v.0.1.3.is_empty() || !v.3.is_empty();
    let avail = has_m || v.1.available() || matches!(v.2, Some(Ok(Some(_))));
    if list || (verb == Verb::Show && sel.id.is_none() && sel.scope.is_none()) {
        print_notices(v)?;
        return if avail {
            print_world(&v.0.1, &items)
        } else {
            Ok(ExitCode::FAILURE)
        };
    }
    items.retain(|it| match verb {
        Verb::Upgrade(_) => matches!(it, Item::Nat(..) | Item::Agent(..)),
        Verb::Unuse => matches!(it, Item::Req(_)),
        Verb::Uninstall => !matches!(it, Item::Req(_)),
        _ => true,
    });
    let nb = t("native_app.err.no_native_bin");
    if items.is_empty() {
        print_notices(v)?;
        if verb != Verb::Show {
            let m_miss = sel.manager.is_none_or(|m| m == "mise")
                && matches!(v.0.2, Some(MiseError::NotFound | MiseError::Start(_)));
            if m_miss {
                return stop_code(6, t("app.err.mise_not_found"));
            }
            if sel.manager.is_some() && !v.1.available() && v.1.notices.iter().any(|n| n.1 == nb) {
                return stop_code(6, nb);
            }
        }
        return stop_code(
            [4, 1][usize::from(verb == Verb::Show)],
            t("app.err.no_match"),
        );
    }
    let abs = sel.manager.is_some() && sel.scope.is_some_and(|s| Path::new(s).is_absolute());
    let pend = ((v.0.2.is_some() || v.0.1.4.is_some()) && verb == Verb::Uninstall)
        || v.1.notices.iter().any(|n| n.2);
    let one = items.len() == 1 && (verb == Verb::Show || (!pend || abs) && sel.id.is_some());
    let chosen = if one {
        if !tty || !matches!(items.first(), Some(Item::Claude(_))) {
            print_notices(v)?;
        }
        items.pop()
    } else if !tty {
        print_notices(v)?;
        if items.len() == 1 && pend && !abs {
            return stop_code(4, t("app.err.query_incomplete"));
        }
        let fmt = |i: &Item| format!("{}  {}", i.out_row().join("  "), i.key().flags());
        let joined = items.iter().map(fmt).collect::<Vec<_>>().join("\n");
        return stop_code(3, &tf1("app.err.ambiguous", "items", &joined));
    } else {
        let rows: Vec<Vec<String>> = items.iter().map(|i| i.fields().0.into()).collect();
        let (ns, ttl) = (query_notices(v), t("app.title.multi_objects"));
        picker::rows_with_notices(&COLS.map(t), &rows, &ns, ttl, 0)?.map(|i| items[i].clone())
    };
    let Some(item) = chosen else {
        return Ok(ExitCode::SUCCESS);
    };
    if verb == Verb::Show {
        if matches!(item, Item::Claude(_)) {
            return cl_i::open_app(ctx, tty);
        }
        let acts = actions_for(&v.0.1, &item);
        if cli::output_format() == OutputFormat::Json {
            let ([n, m, ver, st, sc, id], _) = item.fields();
            let a: Vec<_> = acts.iter().map(|(vb, _)| vb.title()).collect();
            let mut doc = serde_json::json!({"name":n,"manager":m,"id":id,"version":ver,"status":st,"scope":item.key().scope,"scope_label":sc,"actions":a});
            if let Item::Agent(s, key, _) = &item {
                let up = ObjectKey::new("mise", &s.id, "global");
                doc["action_targets"] = serde_json::json!({"upgrade":up,"uninstall":key});
            }
            return op::emit_json(&doc).map(|()| ExitCode::SUCCESS);
        }
        let ls: Vec<_> = item
            .notes(!acts.is_empty())
            .into_iter()
            .map(PanelLine::Item)
            .collect();
        return op::panel(t("app.title.detail"), &ls).map(|()| ExitCode::SUCCESS);
    }
    if matches!(item, Item::Inst(..) | Item::Req(_)) && sel.id.is_some_and(|x| x != item.key().id) {
        return stop_code(4, t("app.err.no_match"));
    }
    exec_item(v, verb, &item, prev, false)
}
fn browse(ctx: Context<'_>) -> IoCode {
    let (mut v, mut sel) = (load_view(ctx, None, None, true, true), None);
    loop {
        let (items, ns) = (view_items(&v, Selector::default()), query_notices(&v));
        if items.is_empty() && ns.is_empty() {
            return print_world(&v.0.1, &items);
        }
        let eq = |it: &Item| Some(it.key()) == sel.as_ref();
        let pos = items.iter().position(eq).unwrap_or(0);
        let rows: Vec<Vec<String>> = items.iter().map(|i| i.fields().0.into()).collect();
        let ttl = t("app.title.browse");
        let Some(idx) = picker::rows_with_notices(&COLS.map(t), &rows, &ns, ttl, pos)? else {
            let ok = v.0.0.is_some() || v.1.available() || !items.is_empty();
            return Ok([ExitCode::FAILURE, ExitCode::SUCCESS][usize::from(ok)]);
        };
        sel = Some(items[idx].key().clone());
        let reload = match &items[idx] {
            Item::Claude(_) => cl_i::open_app(ctx, true).map(|_| true)?,
            Item::Agent(sp, ..) => agent::show_application(sp, true, ctx).map(|_| true)?,
            other => {
                let acts = actions_for(&v.0.1, other);
                let dock: Vec<_> = acts.iter().map(|(_, a)| a.clone()).collect();
                let notes = other.notes(!acts.is_empty());
                match picker::dock(&notes, &dock, t("app.title.detail"))? {
                    Some(ai) => exec_item(&v, acts[ai].0, other, false, true).map(|_| true)?,
                    None => false,
                }
            }
        };
        if reload {
            v = load_view(ctx, None, None, true, true);
        }
    }
}
fn actions_for(world: &World, item: &Item) -> Vec<(Verb, ActionItem)> {
    let mk = |vb: Verb, ch: char, dng: bool, cmd: String| {
        let act = ActionItem::new(vb.title()).key(ch).preview(cmd);
        (vb, if dng { act.danger() } else { act })
    };
    let up = Verb::Upgrade(false);
    match item {
        Item::Req(r) if r.note().is_empty() => {
            let (p, v) = (shell_arg(&disp(&r.4)), shell_arg(&r.1));
            let c = format!("mise unuse --no-prune --path {p} node@{v}");
            vec![mk(Verb::Unuse, 'U', true, c)]
        }
        Item::Inst(i, true)
            if i.installed && mise::unique_install(&world.3, &i.version).is_some() =>
        {
            let c = format!("mise uninstall node@{}", shell_arg(&i.version));
            vec![mk(Verb::Uninstall, 'x', true, c)]
        }
        Item::Nat(s, i) if s.listing_limit(*i).is_none() => {
            let pv =
                |a| native_app::Plan::for_record(s, *i, a).map_or_default(|p| p.command_line());
            let (u, d) = (pv(Action::Upgrade { latest: false }), pv(Action::Uninstall));
            vec![mk(up, 'u', false, u), mk(Verb::Uninstall, 'x', true, d)]
        }
        Item::Agent(sp, key, _) => {
            let u = format!("mise upgrade --global {}", shell_arg(&sp.id));
            let d = format!("mise --no-config uninstall {}", shell_arg(&key.id));
            vec![mk(up, 'u', false, u), mk(Verb::Uninstall, 'x', true, d)]
        }
        _ => vec![],
    }
}
fn print_world(w: &World, items: &[Item]) -> IoCode {
    let rows: Vec<_> = items.iter().map(Item::out_row).collect();
    if cli::output_format().emit_keys(&OUT_KEYS, &rows)? {
        return Ok(ExitCode::SUCCESS);
    }
    let dir = w.0.as_ref().unwrap_or(&w.1);
    dispatch::print(&tf1("app.label.dir", "dir", &disp(dir)))?;
    let lim = ui::interactive().then(ui::table_width).unwrap_or(4096);
    write!(io::stdout(), "{}", ui::table(&OUT_KEYS.map(t), &rows, lim))?;
    for item in items {
        if let Item::Req(r) = item
            && (r.2 == Class::Unknown || r.6.is_some())
        {
            dispatch::print(&format!("{} · {}", r.0.scope, r.note()))?;
        } else if matches!(item, Item::Claude(_))
            && let Ok(d) = cl_p::config_dir(None)
        {
            let _ = dispatch::print(&cl_p::label(&d));
        }
    }
    Ok(ExitCode::SUCCESS)
}
pub(crate) fn stop_code(code: u8, reason: &str) -> IoCode {
    op::error(&format!("mo · {}", output::sanitize(reason, true)))?;
    Ok(ExitCode::from(code))
}
pub(crate) fn stop(reason: &str) -> IoCode {
    stop_code(1, reason)
}
