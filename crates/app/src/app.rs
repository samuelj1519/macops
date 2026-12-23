//! App listing, selection, detail view, preview, and native handoff.
use crate::agent::resolve::{self, Choice, Domain, Intent};
use crate::cli::{self, AppCommand as AC, Context, ObjectArgs};
use crate::i18n::{pick, t, tf1, tf2};
use crate::mise::{
    self, Class, Install, MiseError, Request, World,
    agents::{self, Action as AgentAction},
};
use crate::native_app::{self, Action, Inventory, Snapshot, execution::Launch};
use crate::object::{ObjectKey, Selector};
use crate::terminal::operation::{self as op, OutputFormat};
use crate::terminal::operation::{stop, stop_code};
use crate::terminal::picker::{self, ActionItem};
use crate::terminal::presentation::{self as ui, PanelLine};
use crate::util::disp;
use crate::{agent, dispatch};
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
#[derive(Clone, Copy, PartialEq, Eq)]
enum Verb {
    List,
    Show,
    Install,
    Upgrade { latest: bool, bump: bool },
    Unuse,
    Uninstall,
}
impl Verb {
    fn reads(self) -> bool {
        matches!(self, Self::Show | Self::List)
    }
    fn agent_intent(self) -> Option<Intent> {
        match self {
            Self::Show => Some(Intent::Show),
            Self::Upgrade { bump, .. } => Some(Intent::Write(AgentAction::Upgrade { bump })),
            Self::Uninstall => Some(Intent::Write(AgentAction::Uninstall)),
            _ => None,
        }
    }
    fn title(self) -> &'static str {
        match self {
            Self::Upgrade { bump: true, .. } => "upgrade --bump",
            Self::Upgrade { .. } => "upgrade",
            Self::Unuse => "unuse",
            Self::Uninstall => "uninstall",
            _ => t("app.verb.show"),
        }
    }
}
struct AgentInstall {
    spec: &'static crate::catalog::BuiltinAgent,
    tool_id: String,
    key: ObjectKey,
    version: String,
}
impl AgentInstall {
    fn upgrade_key(&self) -> ObjectKey {
        ObjectKey::new("mise", &self.tool_id, "global")
    }
}
enum Item<'a> {
    Request(&'a Request),
    Node {
        install: &'a Install,
        verified: bool,
    },
    Native(Arc<Snapshot>, usize),
    Agent(&'a AgentInstall),
}
impl<'a> Item<'a> {
    fn node_plan(&self, world: &World, verb: Verb) -> Result<mise::NodePlan<'a>, MiseError> {
        match (verb, self) {
            (Verb::Unuse, Self::Request(request)) => {
                let directory = world
                    .cd_for(request.class)
                    .ok_or_else(|| MiseError::Text(t("app.err.no_project_dir").into()))?;
                mise::unuse_plan(directory, request)
            }
            (
                Verb::Uninstall,
                Self::Node {
                    install,
                    verified: true,
                },
            ) => mise::uninstall_plan(world.directory(), install, &world.installs),
            _ => Err(MiseError::Text(t("app.err.no_write_action").into())),
        }
    }

    fn key(&self) -> &ObjectKey {
        match self {
            Self::Request(r) => &r.key,
            Self::Node { install, .. } => &install.key,
            Self::Native(s, i) => &s.records[*i].key,
            Self::Agent(agent) => &agent.key,
        }
    }
    fn fields(&self) -> ([String; 6], Option<String>) {
        let (key, mut ex) = (self.key(), None);
        let (name, ver, st, sc): (&str, &str, &str, String) = match self {
            Self::Request(r) => {
                let note = r.note();
                ex = (!note.is_empty()).then(|| note.into());
                let st = if r.active {
                    t("app.status.active")
                } else {
                    pick(
                        note.is_empty(),
                        "app.status.readonly",
                        "app.status.candidate",
                    )
                };
                (
                    "Node",
                    &r.literal,
                    st,
                    format!("{} {}", r.class.label(), key.scope),
                )
            }
            Self::Node {
                install: i,
                verified: ok,
            } => {
                ex = (!*ok).then(|| t("app.note.mise_unverified").into());
                let st = pick(*ok, "app.status.installed_only", "app.status.installed");
                let sc = tf1("app.scope.install", "path", &disp(&i.canonical));
                ("Node", &i.version, st, sc)
            }
            Self::Native(s, idx) => {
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
            Self::Agent(agent) => (
                &agent.spec.name,
                &agent.version,
                t("app.status.installed"),
                key.scope.clone(),
            ),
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
        let mut fs = vec![(t("app.field.version"), v)];
        if let Self::Native(s, idx) = self
            && let Some(req) = &s.records[*idx].request
        {
            fs.push((t("app.field.request"), req.clone()));
        }
        fs.extend([
            (t("app.field.status"), st),
            (t("app.field.source"), m),
            (t("app.field.id"), id),
            (t("app.field.scope"), sc),
        ]);
        let mut out = vec![n];
        out.extend(picker::field_notes(&fs));
        out.extend(ex);
        if let Self::Agent(agent) = self {
            let up = agent.upgrade_key();
            out.push(format!("mo app upgrade {}", up.flags()));
            out.push(format!("mo app uninstall {}", agent.key.flags()));
        }
        out
    }
}
pub(crate) fn run(cmd: Option<&AC>, ctx: Context<'_>) -> IoCode {
    let tty = ui::tty();
    let (target, verb, preview) = match cmd {
        None if tty => return browse(ctx),
        None => (None, Verb::List, false),
        Some(AC::List(a)) => (Some(a), Verb::List, false),
        Some(AC::Show(a)) => (Some(a), Verb::Show, false),
        Some(AC::Install(w)) => (Some(&w.args), Verb::Install, w.preview),
        Some(AC::Upgrade {
            latest,
            bump,
            write: w,
        }) => (
            Some(&w.args),
            Verb::Upgrade {
                latest: *latest,
                bump: *bump,
            },
            w.preview,
        ),
        Some(AC::Unuse(w)) => (Some(&w.args), Verb::Unuse, w.preview),
        Some(AC::Uninstall(w)) => (Some(&w.args), Verb::Uninstall, w.preview),
    };
    if !verb.reads()
        && !tty
        && !cli::preview_only(preview)
        && target.is_some_and(|a| a.selector.id.is_none())
    {
        return stop_code(2, t("app.err.need_id"));
    }
    let raw = target.map_or_else(ObjectArgs::default, cli::TargetArgs::resolve);
    let args = if let Some(intent) = verb.agent_intent() {
        match resolve::recognize(raw, Domain::App, intent) {
            Ok(Choice::Target(s)) => s,
            Ok(Choice::Builtin(spec)) => return agent::show_application(spec, tty),
            Ok(Choice::Native(s, inventory)) => {
                if matches!(verb, Verb::Upgrade { bump: true, .. }) {
                    return stop_code(4, t("app.err.bump_mise_only"));
                }
                let (manager, id, scope) = s.parts();
                let view = View::native(inventory);
                return dispatch(&view, verb, Selector::new(manager, id, scope), preview, tty);
            }
            Ok(Choice::Registered { user, version }) => {
                return agent::show_user(&user, version.as_deref(), tty);
            }
            Ok(Choice::Cancel) => return Ok(ExitCode::SUCCESS),
            Err((code, reason)) => return stop_code(code, &reason),
        }
    } else {
        raw
    };
    let (mgr, id, sc) = args.parts();
    if let Some(m) = mgr.filter(|m| !matches!(*m, "mise" | "homebrew" | "npm" | "pnpm")) {
        return stop(&tf1("app.err.unsupported_manager", "manager", m));
    }
    if verb == Verb::Install {
        return match (mgr, id, sc) {
            (Some("mise"), _, _) => stop(t("app.err.install_managers")),
            (Some(m), Some(id), Some(s)) => Inventory::install_direct(m, id, s, preview),
            _ => stop(t("app.err.install_args")),
        };
    }
    if !verb.reads() && !tty && id.is_none() {
        return stop_code(2, t("app.err.need_id"));
    }
    if verb == Verb::Unuse && mgr.is_some_and(|m| m != "mise") {
        return stop(t("app.err.unuse_mise_only"));
    }
    if matches!(verb, Verb::Upgrade { bump: true, .. }) && mgr.is_some_and(|m| m != "mise") {
        return stop_code(4, t("app.err.bump_mise_only"));
    }
    if mgr == Some("mise") {
        let spec = id.and_then(agents::managed);
        match verb {
            Verb::Upgrade { .. } if spec.is_none() => {
                return stop(t("app.err.mise_upgrade_direct"));
            }
            Verb::Upgrade { latest: true, .. } => return stop(t("app.err.mise_upgrade_no_latest")),
            Verb::Upgrade { bump, .. } => {
                return agents::deliver(&args, AgentAction::Upgrade { bump }, preview);
            }
            Verb::Uninstall if spec.is_some() || id.and_then(agents::versioned).is_some() => {
                return agents::deliver(&args, AgentAction::Uninstall, preview);
            }
            _ => {}
        }
    }
    let view = View::load(ctx, mgr, sc, verb);
    dispatch(&view, verb, Selector::new(mgr, id, sc), preview, tty)
}

struct View {
    session: Option<mise::Session>,
    world: World,
    query_error: Option<MiseError>,
    native: Inventory,
    agents: Vec<AgentInstall>,
}
impl View {
    fn native(native: Inventory) -> Self {
        Self {
            session: None,
            world: World::empty(),
            query_error: None,
            native,
            agents: Vec::new(),
        }
    }
    fn load(ctx: Context<'_>, manager: Opt<'_>, scope: Opt<'_>, verb: Verb) -> Self {
        std::thread::scope(|s| {
            let job = (verb != Verb::Unuse && manager != Some("mise"))
                .then(|| s.spawn(move || Inventory::scan(manager)));
            let mut view = Self::native(Inventory::default());
            if manager.is_none_or(|m| m == "mise") {
                if let Err(e) = view.discover_node(ctx, scope, verb) {
                    view.query_error = Some(e);
                }
                if verb.reads() {
                    let specs = crate::catalog::builtin().map_or(&[][..], |c| c.agents.as_slice());
                    let errors =
                        agents::builtins(view.session.as_ref(), specs, |spec, installs| {
                            for item in installs {
                                let id = format!("{}@{}", item.tool_id, item.version);
                                let key = ObjectKey::new("mise", &id, "global");
                                view.agents.push(AgentInstall {
                                    spec,
                                    tool_id: item.tool_id,
                                    key,
                                    version: item.version,
                                });
                            }
                        });
                    view.world.notice = view.world.notice.or_else(|| errors.into_iter().next());
                }
            }
            view.native = job.and_then(|j| j.join().ok()).unwrap_or_default();
            view
        })
    }

    fn discover_node(
        &mut self,
        ctx: Context<'_>,
        scope: Opt<'_>,
        verb: Verb,
    ) -> Result<(), MiseError> {
        let cwd = env::current_dir()
            .map_err(|e| MiseError::Text(tf1("app.err.cwd", "err", &e.to_string())))?;
        let project = mise::resolve(&cwd, ctx.caller, ctx.project, scope != Some("global"))?;
        let session = mise::open(project.as_deref())?;
        match session.discover() {
            Ok(world) => {
                self.session = Some(session);
                self.world = world;
                Ok(())
            }
            Err(e) => {
                if verb.reads() {
                    match session.installed_node_checked() {
                        Ok(installs) => self.world.installs = installs,
                        Err(err) => self.world.notice = Some(mise::reason(&err)),
                    }
                }
                Err(e)
            }
        }
    }
}
fn view_items<'a>(v: &'a View, sel: Selector<'_>) -> Vec<Item<'a>> {
    let mut out = Vec::new();
    let scope = std::cell::OnceCell::new();
    let sc_ok = |cls: Option<Class>, p: &Path| match (sel.scope, cls) {
        (None, _)
        | (Some("project"), Some(Class::Project))
        | (Some("global"), Some(Class::Global))
        | (Some("system"), Some(Class::System)) => true,
        (Some("project" | "global" | "system"), _) => false,
        (Some(s), _) => scope.get_or_init(|| crate::util::canon_or(s.into())) == p,
    };
    let node = Selector { scope: None, ..sel };
    for r in &v.world.requests {
        let eq = |x: &str| Path::new(&r.key.scope) == Path::new(x);
        let hit = sel.scope.is_some_and(eq) || sc_ok(Some(r.class), &r.canonical);
        out.extend((node.matches_named(&r.key, "node") && hit).then_some(Item::Request(r)));
    }
    for i in &v.world.installs {
        let keep = node.matches_named(&i.key, "node") && sc_ok(None, &i.canonical);
        out.extend(keep.then_some(Item::Node {
            install: i,
            verified: v.session.is_some() && i.installed,
        }));
    }
    for agent in &v.agents {
        let by_alias = sel.id.is_some_and(|id| agents::hit_builtin(agent.spec, id));
        let selector = if by_alias {
            Selector { id: None, ..sel }
        } else {
            sel
        };
        if selector.matches(&agent.key) {
            out.push(Item::Agent(agent));
        }
    }
    let nat = v.native.rows(sel.id, sel.scope);
    out.extend(
        nat.into_iter()
            .filter(|(s, i)| sel.manager.is_none_or(|m| m == s.records[*i].key.manager))
            .map(|(s, i)| Item::Native(s, i)),
    );
    out
}
fn print_notices(v: &View) {
    let ms = v.query_error.iter().map(mise::reason);
    for m in ms.chain(v.world.notice.iter().cloned()) {
        let _ = stop(&tf1("app.notice.mise", "msg", &m));
    }
    for n in &v.native.notices {
        let m = tf2(
            "app.notice.manager",
            "manager",
            n.manager.name(),
            "msg",
            &n.message,
        );
        let _ = stop(&m);
    }
}
fn query_notices(v: &View) -> Vec<(String, String)> {
    let m = v
        .query_error
        .iter()
        .map(|e| ("mise".into(), mise::reason(e)));
    let i = v.world.notice.iter().map(|s| ("mise".into(), s.clone()));
    let ns = v
        .native
        .notices
        .iter()
        .filter(|n| n.incomplete && !n.listed);
    m.chain(i)
        .chain(ns.map(|n| (n.manager.name().into(), n.message.clone())))
        .collect()
}
fn exec_item(v: &View, verb: Verb, item: &Item<'_>, prev: bool, pause: bool) -> IoCode {
    exec_item_report(v, verb, item, prev, pause).map(|r| r.exit_code)
}
fn exec_item_report(
    v: &View,
    verb: Verb,
    item: &Item<'_>,
    prev: bool,
    pause: bool,
) -> io::Result<dispatch::ExecutionReport> {
    if let Item::Native(snap, idx) = item {
        let act = match verb {
            Verb::Upgrade { bump: true, .. } => {
                return stop_code(4, t("app.err.bump_mise_only")).map(|exit_code| {
                    dispatch::ExecutionReport {
                        exit_code,
                        verified_changed: None,
                        banner: None,
                    }
                });
            }
            Verb::Upgrade { latest, .. } => Action::Upgrade { latest },
            Verb::Uninstall => Action::Uninstall,
            _ => return dispatch::stop_report(t("app.err.no_native_write")),
        };
        return match native_app::Plan::for_record(snap, *idx, act) {
            Ok(p) => v.native.deliver_report(verb.title(), &p, prev, pause),
            Err(m) => dispatch::stop_report(&m),
        };
    }
    let Some(ses) = &v.session else {
        return dispatch::stop_report(t("app.err.mise_source_unverified"));
    };
    let world = &v.world;
    let plan = match item.node_plan(world, verb) {
        Ok(p) => p,
        Err(e) => {
            let exit_code = mise::report_error(e)?;
            return Ok(dispatch::ExecutionReport {
                exit_code,
                verified_changed: None,
                banner: None,
            });
        }
    };
    let mut launch = Launch::direct("mise");
    let ek: &[&str] = if plan.directory == world.neutral {
        let val = plan.directory.as_os_str().into();
        launch.env.insert("MISE_CEILING_PATHS".into(), val);
        &["MISE_CEILING_PATHS"]
    } else {
        &[]
    };
    let head = (verb.title(), item.key(), t("app.impact.mise"));
    let args = plan.argv();
    let oper = dispatch::Operation::new(head, (&launch, &plan.directory, &args), (false, ek))
        .with_action_id(verb.title());
    let chk = || ses.recheck(&plan).map_err(|e| mise::reason(&e));
    let rd = || ses.read_outcome(&plan);
    let report = oper.run_plan_report(prev, chk, Some(&rd))?;
    if pause {
        op::return_if_needed(report.verified_changed.unwrap_or(prev))?;
    }
    Ok(report)
}
fn dispatch(v: &View, verb: Verb, sel: Selector<'_>, prev: bool, tty: bool) -> IoCode {
    let mut items = view_items(v, sel);
    let has_m = v.session.is_some() || !v.world.installs.is_empty() || !v.agents.is_empty();
    let avail = has_m || v.native.available();
    if verb == Verb::List || (verb == Verb::Show && sel.id.is_none() && sel.scope.is_none()) {
        print_notices(v);
        return if avail {
            print_world(&v.world, &items)
        } else {
            Ok(ExitCode::FAILURE)
        };
    }
    items.retain(|it| match verb {
        Verb::Upgrade { .. } => matches!(it, Item::Native(..) | Item::Agent(..)),
        Verb::Unuse => matches!(it, Item::Request(_)),
        Verb::Uninstall => !matches!(it, Item::Request(_)),
        _ => true,
    });
    let nb = t("native_app.err.no_native_bin");
    if items.is_empty() {
        print_notices(v);
        if verb != Verb::Show {
            let m_miss = sel.manager.is_none_or(|m| m == "mise")
                && matches!(
                    v.query_error,
                    Some(MiseError::NotFound | MiseError::Start(_))
                );
            if m_miss {
                return stop_code(6, t("app.err.mise_not_found"));
            }
            if sel.manager.is_some()
                && !v.native.available()
                && v.native.notices.iter().any(|n| n.message == nb)
            {
                return stop_code(6, nb);
            }
        }
        return stop_code(
            [4, 1][usize::from(verb == Verb::Show)],
            t("app.err.no_match"),
        );
    }
    let abs = sel.manager.is_some() && sel.scope.is_some_and(|s| Path::new(s).is_absolute());
    let pend = ((v.query_error.is_some() || v.world.notice.is_some()) && verb == Verb::Uninstall)
        || v.native.incomplete_for(sel.manager, sel.id);
    let one = items.len() == 1 && (verb == Verb::Show || (!pend || abs) && sel.id.is_some());
    let chosen = if one {
        print_notices(v);
        items.pop()
    } else if !tty {
        print_notices(v);
        if items.len() == 1 && pend && !abs {
            return stop_code(4, t("app.err.query_incomplete"));
        }
        let fmt = |i: &Item| format!("{}  {}", i.out_row().join("  "), i.key().flags());
        let joined = items.iter().map(fmt).collect::<Vec<_>>().join("\n");
        return stop_code(3, &tf1("app.err.ambiguous", "items", &joined));
    } else {
        let rows: Vec<Vec<String>> = items.iter().map(|i| i.fields().0.into()).collect();
        let (ns, ttl) = (query_notices(v), t("app.title.multi_objects"));
        picker::rows_with_notices(&COLS.map(t), &rows, &ns, ttl, 0)?.map(|i| items.swap_remove(i))
    };
    let Some(item) = chosen else {
        return Ok(ExitCode::SUCCESS);
    };
    if verb == Verb::Show {
        let acts = actions_for(&v.world, &item);
        if cli::output_format() != OutputFormat::Text {
            let ([n, m, ver, st, sc, id], _) = item.fields();
            let a: Vec<_> = acts.iter().map(|(vb, _)| vb.title()).collect();
            let mut doc = serde_json::json!({"name":n,"manager":m,"id":id,"version":ver,"status":st,"scope":item.key().scope,"scope_label":sc,"actions":a});
            if let Item::Agent(agent) = &item {
                doc["action_targets"] =
                    serde_json::json!({"upgrade":agent.upgrade_key(),"uninstall":agent.key});
            }
            return op::emit_structured(&doc).map(|()| ExitCode::SUCCESS);
        }
        let ls: Vec<_> = item
            .notes(!acts.is_empty())
            .into_iter()
            .map(PanelLine::Item)
            .collect();
        return op::panel(t("app.title.detail"), &ls).map(|()| ExitCode::SUCCESS);
    }
    if matches!(item, Item::Node { .. } | Item::Request(_))
        && sel.id.is_some_and(|x| x != item.key().id)
    {
        return stop_code(4, t("app.err.no_match"));
    }
    exec_item(v, verb, &item, prev, false)
}
fn browse(ctx: Context<'_>) -> IoCode {
    let (mut v, mut sel) = (View::load(ctx, None, None, Verb::List), None);
    loop {
        let (items, ns) = (view_items(&v, Selector::default()), query_notices(&v));
        if items.is_empty() && ns.is_empty() {
            return print_world(&v.world, &items);
        }
        let eq = |it: &Item<'_>| Some(it.key()) == sel.as_ref();
        let pos = items.iter().position(eq).unwrap_or(0);
        let rows: Vec<Vec<String>> = items.iter().map(|i| i.fields().0.into()).collect();
        let ttl = t("app.title.browse");
        let Some(idx) = picker::rows_with_notices(&COLS.map(t), &rows, &ns, ttl, pos)? else {
            let ok = v.session.is_some() || v.native.available() || !items.is_empty();
            return Ok([ExitCode::FAILURE, ExitCode::SUCCESS][usize::from(ok)]);
        };
        let target_key = items[idx].key().clone();
        sel = Some(target_key.clone());
        let reload = if let Item::Agent(row) = &items[idx] {
            agent::show_application(row.spec, true).map(|_| true)?
        } else {
            let mut banner = None::<String>;
            let mut changed = false;
            loop {
                let cur_items = view_items(&v, Selector::default());
                let Some(other) = cur_items.iter().find(|it| it.key() == &target_key) else {
                    break;
                };
                let acts = actions_for(&v.world, other);
                let dock: Vec<_> = acts.iter().map(|(_, a)| a.clone()).collect();
                let mut notes = Vec::new();
                notes.extend(banner.as_deref().map(dispatch::banner_line));
                notes.extend(other.notes(!acts.is_empty()));
                match picker::dock(&notes, &dock, t("app.title.detail"))? {
                    Some(ai) => {
                        let report = exec_item_report(&v, acts[ai].0, other, false, true)?;
                        v = View::load(ctx, None, None, Verb::List);
                        banner = report.banner;
                        changed = true;
                    }
                    None => break,
                }
            }
            changed
        };
        if reload {
            v = View::load(ctx, None, None, Verb::List);
        }
    }
}
fn actions_for(world: &World, item: &Item<'_>) -> Vec<(Verb, ActionItem)> {
    let mk = |vb: Verb, ch: char, dng: bool, cmd: String| {
        let act = ActionItem::new(vb.title()).key(ch).preview(cmd);
        (vb, if dng { act.danger() } else { act })
    };
    let up = Verb::Upgrade {
        latest: false,
        bump: false,
    };
    let up_bump = Verb::Upgrade {
        latest: false,
        bump: true,
    };
    match item {
        Item::Request(_) | Item::Node { .. } => {
            let (verb, shortcut) = if matches!(item, Item::Request(_)) {
                (Verb::Unuse, 'U')
            } else {
                (Verb::Uninstall, 'x')
            };
            match item.node_plan(world, verb) {
                Ok(plan) => vec![mk(verb, shortcut, true, plan.command_line())],
                Err(_) => Vec::new(),
            }
        }
        Item::Native(s, i) if s.listing_limit(*i).is_none() => {
            let pv =
                |a| native_app::Plan::for_record(s, *i, a).map_or_default(|p| p.command_line());
            let (u, d) = (pv(Action::Upgrade { latest: false }), pv(Action::Uninstall));
            vec![mk(up, 'u', false, u), mk(Verb::Uninstall, 'x', true, d)]
        }
        Item::Agent(row) => {
            let u = AgentAction::Upgrade { bump: false }.command_line(&row.tool_id);
            let b = AgentAction::Upgrade { bump: true }.command_line(&row.tool_id);
            let d = AgentAction::Uninstall.command_line(&row.key.id);
            vec![
                mk(up, 'u', false, u),
                mk(up_bump, 'b', false, b),
                mk(Verb::Uninstall, 'x', true, d),
            ]
        }
        Item::Native(..) => vec![],
    }
}
fn print_world(w: &World, items: &[Item<'_>]) -> IoCode {
    let rows: Vec<_> = items.iter().map(Item::out_row).collect();
    if cli::output_format().emit_keys(&OUT_KEYS, &rows)? {
        return Ok(ExitCode::SUCCESS);
    }
    let dir = w.directory();
    dispatch::print(&tf1("app.label.dir", "dir", &disp(dir)))?;
    let lim = ui::interactive().then(ui::table_width).unwrap_or(4096);
    write!(io::stdout(), "{}", ui::table(&OUT_KEYS.map(t), &rows, lim))?;
    for item in items {
        if let Item::Request(r) = item
            && (r.class == Class::Unknown || r.blocked.is_some())
        {
            dispatch::print(&format!("{} · {}", r.key.scope, r.note()))?;
        }
    }
    Ok(ExitCode::SUCCESS)
}
