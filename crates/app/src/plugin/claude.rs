//! Official Claude Code (`~/.claude`) plugin and marketplace adapter.
//! Read-only queries read native JSON directly without invoking `mise` or `claude`; writes delegate to `claude plugin`.
use super::market::{self, Action as MarketAction, Market as Mkt};
use super::report::parse_lenient;
#[cfg(test)]
pub(crate) use super::report::parse_plugins;
pub(crate) use super::report::{detail_report, print_detail};
use super::{CRes, Context, e4, stop_write, t4};
use crate::dispatch::{self, Identity, Operation};
use crate::i18n::{t, tf};
use crate::mise::{self, MiseError, claude as claude_install};
use crate::native_app::execution::{Launch, Workspace, environment};
use crate::object::ObjectKey;
use crate::skill::vercel::read_json;
use crate::terminal::operation;
use crate::util::{self, canon_or, jarr, jbool, jstr, need, ok_or, ok_t};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{io, process::ExitCode};
pub(crate) const MANAGER: &str = "claude-plugin";
pub(crate) const DEFAULT_NAME: &str = "claude";
pub(crate) type PluginList = (Vec<Plugin>, Option<PathBuf>);
type Res<T = ()> = Result<T, String>;
type Io = io::Result<ExitCode>;
pub(crate) fn config_dir(scope: Option<&str>) -> Res<PathBuf> {
    let def = dispatch::home()?.path.join(".claude");
    let Some(s) = scope else { return Ok(def) };
    let p = Path::new(s);
    let eq = def.exists() && p.canonicalize().ok() == def.canonicalize().ok();
    ok_or(
        matches!(s, "claude" | "default" | "user") || p == def || eq,
        t("claude_plugin.err.official_dir_only"),
    )?;
    Ok(def)
}
pub(crate) fn label(dir: &Path) -> String {
    format!("{DEFAULT_NAME} · {}", dir.display())
}
pub(crate) fn settings_path(dir: &Path) -> PathBuf {
    dir.join("settings.json")
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Plugin {
    pub(crate) id: String,
    pub(crate) scope: String,
    pub(crate) enabled: bool,
    pub(crate) candidate: bool,
}
impl Plugin {
    pub(super) fn new(id: String, scope: &str, enabled: bool, candidate: bool) -> Self {
        Self {
            id,
            scope: scope.into(),
            enabled,
            candidate,
        }
    }
    pub(super) fn label(&self, profile: &str) -> String {
        let st = if self.candidate {
            t("claude_plugin.state.candidate")
        } else {
            state(self.enabled)
        };
        format!("{profile} · {} · {} · {st}", self.id, self.scope)
    }
}
fn state(on: bool) -> &'static str {
    crate::i18n::pick(
        on,
        "claude_plugin.state.disabled",
        "claude_plugin.state.enabled",
    )
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Install,
    Uninstall,
    Enable,
    Disable,
    Update,
}
impl Action {
    pub(crate) fn title(self) -> &'static str {
        t([
            "claude_plugin.action.install",
            "claude_plugin.action.uninstall",
            "claude_plugin.action.enable",
            "claude_plugin.action.disable",
            "claude_plugin.action.update",
        ][self as usize])
    }
    pub(crate) fn verb(self) -> &'static str {
        ["install", "uninstall", "enable", "disable", "update"][self as usize]
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Market {
    pub(crate) record: Value,
    pub(crate) registered: Option<PathBuf>,
    pub(crate) actual: Option<PathBuf>,
}
pub(super) struct Target(Identity, Identity, Launch, Option<PathBuf>);
impl Target {
    pub(super) fn open(dir: &Path, cwd: Identity, fb: bool) -> CRes<Self> {
        let me = |e: MiseError| {
            let c = [4, 6][usize::from(matches!(e, MiseError::NotFound | MiseError::Start(_)))];
            (c, claude_install::reason(&e))
        };
        let s = mise::open(None).map_err(&me)?;
        let (prog, read_from) = match s.claude().map(|i| i.and_then(|item| item.4)) {
            Ok(Some(p)) => (p, None),
            Ok(None) if !fb => return Err((6, t("claude_plugin.err.no_global_claude").into())),
            r => {
                let p = s
                    .installed_claude_program()
                    .map_err(|e| r.err().map_or_else(|| (6, claude_install::reason(&e)), me))?;
                let path = fb.then(|| p.path.clone());
                (p, path)
            }
        };
        let range = Identity::directory(dir).map_err(e4)?;
        let mut env = environment(&cwd.path).map_err(e4)?;
        env.insert(
            "CLAUDE_CONFIG_DIR".into(),
            range.path.as_os_str().to_owned(),
        );
        Ok(Self(
            range,
            cwd,
            Launch::with_env(prog.path, env),
            read_from,
        ))
    }
    fn cli_json(&self, args: &[&str]) -> Res<Value> {
        let a: Vec<_> = args.iter().map(|s| (*s).to_owned()).collect();
        let raw = dispatch::query(&self.2, &self.1.path, &a)?;
        util::parse_json_strict(&raw).map_err(|_| t("claude_plugin.err.invalid_json").into())
    }
    fn cli_list(&self, args: &[&str]) -> Res<Vec<Value>> {
        match self.cli_json(args)? {
            Value::Array(rows) => Ok(rows),
            _ => Err(t("claude_plugin.err.list_not_array").into()),
        }
    }
    fn installed(&self, layer: &str) -> Res<Vec<Value>> {
        check_paths(&self.0.path, &self.1.path, layer)?;
        if let Some(r) = read_installed(&self.0.path)? {
            return Ok(r);
        }
        let rows = self.cli_list(&["plugin", "list", "--json"])?;
        reconcile(&self.0.path, rows, true)
    }
    fn markets(&self) -> Res<Vec<Value>> {
        check_paths(&self.0.path, &self.1.path, "user")?;
        if let Some(r) = read_markets(&self.0.path)? {
            return Ok(r);
        }
        let rows = self.cli_list(&["plugin", "marketplace", "list", "--json"])?;
        Ok(read_markets(&self.0.path)?.unwrap_or(rows))
    }
    pub(super) fn selected(&self, layer: &str, id: &str) -> CRes<Option<Value>> {
        select_plugin(&self.installed(layer).map_err(e4)?, &self.1.path, layer, id)
    }
    pub(super) fn market(&self, name: &str) -> CRes<Option<Market>> {
        select_market(&self.markets().map_err(e4)?, name)
    }
}
pub(super) fn valid_layer(s: &str) -> bool {
    matches!(s, "user" | "project" | "local" | "managed")
}
pub(super) fn same_project(row: &Value, cwd: &Path) -> Res<bool> {
    use std::os::unix::fs::MetadataExt as _;
    let id = |path: &Path| {
        let m = path.metadata().ok()?;
        (path.is_absolute() && m.is_dir()).then(|| (m.dev(), m.ino()))
    };
    let key = "claude_plugin.err.missing_worktree";
    let path = Path::new(need(jstr(row, "projectPath"), key)?);
    Ok(need(id(path), key)? == need(id(cwd), key)?)
}
pub(super) fn select_plugin(
    rows: &[Value],
    cwd: &Path,
    layer: &str,
    id: &str,
) -> CRes<Option<Value>> {
    let mut hit = None;
    for r in rows.iter().filter(|r| jstr(r, "id") == Some(id)) {
        let sc = jstr(r, "scope").filter(|s| valid_layer(s));
        let sc = sc.ok_or_else(|| t4("claude_plugin.err.ambiguous_state"))?;
        if sc != layer || layer != "user" && !same_project(r, cwd).map_err(e4)? {
            continue;
        }
        if hit.is_some() {
            return Err((3, t("claude_plugin.err.ambiguous_state").into()));
        }
        if jbool(r, "enabled").is_none() {
            return Err(t4("claude_plugin.err.ambiguous_state"));
        }
        hit = Some(r.clone());
    }
    Ok(hit)
}
pub(super) fn select_market(rows: &[Value], name: &str) -> CRes<Option<Market>> {
    let mut hits = rows.iter().filter(|r| jstr(r, "name") == Some(name));
    let first = hits.next();
    if hits.next().is_some() {
        return Err((3, t("claude_plugin.err.duplicate_market").into()));
    }
    Ok(first.cloned().map(|record| {
        let reg = jstr(&record, "installLocation")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute());
        let actual = reg
            .as_ref()
            .filter(|p| p.is_dir())
            .and_then(|p| p.canonicalize().ok());
        Market {
            record,
            registered: reg,
            actual,
        }
    }))
}
pub(super) fn check_paths(range: &Path, cwd: &Path, layer: &str) -> Res {
    for n in ["settings.json", "plugins"] {
        dispatch::check_leaf(range, &range.join(n), n == "plugins")?;
    }
    if layer != "user" {
        for n in [".claude/settings.json", ".claude/settings.local.json"] {
            dispatch::check_leaf(cwd, &cwd.join(n), false)?;
        }
    }
    Ok(())
}
fn read_enabled(base: &Path, path: &Path) -> Res<Map<String, Value>> {
    let Some(mut doc) = read_json(base, path, 0)? else {
        return Ok(Map::new());
    };
    let key = "claude_plugin.err.ambiguous_state";
    match need(doc.as_object_mut(), key)?.remove("enabledPlugins") {
        Some(Value::Object(map)) => Ok(map),
        None => Ok(Map::new()),
        _ => Err(t(key).into()),
    }
}
pub(super) fn read_installed(range: &Path) -> Res<Option<Vec<Value>>> {
    let Some(mut doc) = read_json(range, &range.join("plugins/installed_plugins.json"), 0)? else {
        return Ok(None);
    };
    let ps = doc.get_mut("plugins").and_then(Value::as_object_mut);
    let mut rows = Vec::new();
    for (id, entries) in need(ps, "claude_plugin.err.missing_plugins")? {
        let Value::Array(arr) = entries.take() else {
            rows.push(serde_json::json!({"id": id}));
            continue;
        };
        for mut entry in arr {
            if !entry.is_object() {
                entry = Value::Object(Map::new());
            }
            entry["id"] = Value::String(id.clone());
            rows.push(entry);
        }
    }
    reconcile(range, rows, false).map(Some)
}
fn reconcile(range: &Path, mut rows: Vec<Value>, cli: bool) -> Res<Vec<Value>> {
    let user = read_enabled(range, &settings_path(range))?;
    let merge = |row: &mut Value, settings: Option<&Map<String, Value>>| {
        let Some(id) = jstr(row, "id") else { return };
        let declared = settings.map_or(Some(None), |s| s.get(id).map(Value::as_bool));
        let enabled = if cli {
            jbool(row, "enabled").filter(|b| declared.is_none_or(|d| d == Some(*b)))
        } else {
            declared.unwrap_or(Some(false))
        };
        row["enabled"] = Value::from(enabled);
    };
    // Observe each project/layer once per inventory. No settings survive a recheck.
    let mut groups = BTreeMap::new();
    for row in &mut rows {
        match jstr(row, "scope") {
            Some("user") => merge(row, Some(&user)),
            Some(sc @ ("project" | "local")) => {
                let dir = Path::new(jstr(row, "projectPath").unwrap_or_default());
                if dir.is_absolute() && jstr(row, "id").is_some() {
                    let key = (dir.to_owned(), sc == "local");
                    groups.entry(key).or_insert_with(Vec::new).push(row);
                } else {
                    merge(row, None);
                }
            }
            _ if cli => {}
            _ => merge(row, None),
        }
    }
    for ((dir, local), group) in groups {
        let dir = canon_or(dir);
        let sf = [".claude/settings.json", ".claude/settings.local.json"][usize::from(local)];
        let settings = read_enabled(&dir, &dir.join(sf)).ok();
        for row in group {
            merge(row, settings.as_ref());
        }
    }
    Ok(rows)
}
pub(super) fn read_markets(range: &Path) -> Res<Option<Vec<Value>>> {
    let Some(doc) = read_json(range, &range.join("plugins/known_marketplaces.json"), 0)? else {
        return Ok(None);
    };
    let mut rows = Vec::new();
    for (name, entry) in need(
        doc.as_object(),
        "claude_plugin.err.known_markets_not_object",
    )? {
        let mut obj = Map::from_iter([("name".into(), Value::String(name.clone()))]);
        if let Some(src) = entry.get("source").and_then(Value::as_object) {
            obj.extend(src.clone());
        }
        if let Some(loc) = entry.get("installLocation") {
            obj.insert("installLocation".into(), loc.clone());
        }
        rows.push(Value::Object(obj));
    }
    Ok(Some(rows))
}
fn market_row(r: &Value) -> Res<Mkt> {
    let name = need(jstr(r, "name"), "claude_plugin.err.market_missing_name")?;
    let def = || t("claude_plugin.market.native_source");
    let kind = jstr(r, "source").unwrap_or_else(def);
    let ks = ["repo", "url", "path", "package"];
    let source = ks.into_iter().find_map(|k| jstr(r, k));
    let loc = jstr(r, "installLocation").map(PathBuf::from);
    let root = loc.filter(|p| p.is_absolute()).map(canon_or);
    Ok(Mkt::new(name, kind, source, root))
}
type Layer = (Identity, Option<dispatch::Worktree>);
pub(super) fn layer_cwd(layer: &str, ctx: Context<'_>) -> Res<Layer> {
    let cwd = dispatch::cwd(ctx.0, ctx.1)?;
    match layer {
        "user" => Ok((cwd, None)),
        "project" | "local" => {
            let work = dispatch::worktree(&cwd.path, &dispatch::home()?.path)?;
            Ok((work.root.clone(), Some(work)))
        }
        _ => Err(t("claude_plugin.err.invalid_layer").into()),
    }
}
pub(crate) fn project_root(ctx: Context<'_>) -> Res<PathBuf> {
    Ok(layer_cwd("project", ctx)?.0.path)
}
fn finish_list(
    raw: &[Value],
    filter: Option<(&str, &Path)>,
    avail: Vec<String>,
    ro: Option<PathBuf>,
) -> Res<PluginList> {
    let (mut rows, mut seen, warns) = parse_lenient(raw, filter);
    if let Some((layer, _)) = filter {
        seen.extend(rows.iter().map(|r| r.id.clone()));
        for id in avail {
            if valid_id(&id) && !id.ends_with("@builtin") && seen.insert(id.clone()) {
                rows.push(Plugin::new(id, layer, false, true));
            }
        }
    }
    if rows.is_empty()
        && let Some(e) = warns.first()
    {
        return Err(e.clone());
    }
    for w in &warns {
        let _ = operation::warning(&format!("claude · {w}"));
    }
    Ok((rows, ro))
}
pub(super) fn list(dir: &Path, ctx: Context<'_>, scope: Option<&str>) -> Res<PluginList> {
    let layer = scope.unwrap_or("user");
    let ((cwd, _), dir_id) = (layer_cwd(layer, ctx)?, Identity::directory(dir)?);
    check_paths(&dir_id.path, &cwd.path, layer)?;
    let (inst, avail, ro) = if let Some(inst) = read_installed(&dir_id.path)? {
        if scope.is_none() {
            return finish_list(&inst, None, Vec::new(), None);
        }
        let mut ids = Vec::new();
        for m in read_markets(&dir_id.path)?.unwrap_or_default() {
            let (Some(mn), Some(loc)) = (jstr(&m, "name"), jstr(&m, "installLocation")) else {
                continue;
            };
            let mp = Path::new(loc).join(".claude-plugin/marketplace.json");
            let Ok(doc) = util::read_json(&mp, 4 << 20) else {
                continue;
            };
            let ps = jarr(&doc, "plugins").unwrap_or_default();
            ids.extend(
                ps.iter()
                    .filter_map(|x| jstr(x, "name").map(|n| format!("{n}@{mn}"))),
            );
        }
        (inst, ids, None)
    } else {
        let target = Target::open(&dir_id.path, cwd.clone(), true).map_err(|(_, e)| e)?;
        if scope.is_none() {
            return finish_list(&target.installed(layer)?, None, Vec::new(), target.3);
        }
        let d = target.cli_json(&["plugin", "list", "--json", "--available"])?;
        let inst = need(
            jarr(&d, "installed"),
            "claude_plugin.err.installed_list_unverified",
        )?;
        let av = need(
            jarr(&d, "available"),
            "claude_plugin.err.available_list_unverified",
        )?;
        let ids = av
            .iter()
            .filter_map(|i| jstr(i, "pluginId").map(str::to_owned))
            .collect();
        (reconcile(dir, inst.to_vec(), true)?, ids, target.3)
    };
    finish_list(&inst, Some((layer, &cwd.path)), avail, ro)
}
pub(crate) fn list_markets(dir: &Path) -> Res<Vec<Mkt>> {
    let dir_id = Identity::directory(dir)?;
    check_paths(&dir_id.path, &dir_id.path, "user")?;
    if let Some(raw) = read_markets(&dir_id.path)? {
        return raw.iter().map(market_row).collect();
    }
    let scratch = Workspace::open()?;
    let cwd = Identity::directory(&scratch.scratch_dir("claude-marketplace")?)?;
    let target = Target::open(&dir_id.path, cwd, true).map_err(|(_, e)| e)?;
    target.markets()?.iter().map(market_row).collect()
}
pub(crate) fn marketplace(dir: &Path, act: MarketAction<'_>, pv: bool, ctx: Context<'_>) -> Io {
    let run = || -> CRes<Io> {
        if matches!(act, MarketAction::List) {
            let rows = list_markets(dir).map_err(|e| (1, e))?;
            return Ok(market::list_markets(DEFAULT_NAME, dir, rows));
        }
        let dir_id = Identity::directory(dir).map_err(e4)?;
        let scratch = Workspace::open().map_err(e4)?;
        let cwd = Identity::directory(&scratch.scratch_dir("claude-marketplace").map_err(e4)?)
            .map_err(e4)?;
        let target = Target::open(&dir_id.path, cwd, false)?;
        let inv = || -> Res<Vec<Mkt>> { target.markets()?.iter().map(market_row).collect() };
        let notes = match act {
            MarketAction::Remove(_) => t("claude_plugin.market.note_remove"),
            MarketAction::Refresh(_) => t("claude_plugin.market.note_refresh"),
            _ => t("claude_plugin.market.note_add"),
        };
        let valid = |m: &Mkt| {
            ok_t(
                m.kind != "claudeai",
                "claude_plugin.err.account_market_manage",
            )
        };
        let (sc, cw) = (target.0.path.as_path(), target.1.path.as_path());
        market::exec((true, sc, cw, &target.2), act, pv, ctx, notes, inv, valid)
    };
    run().unwrap_or_else(|e| stop_write(Some(&label(dir)), e))
}
fn check_market(target: &Target, mname: &str) -> CRes<(PathBuf, [Value; 8])> {
    let m = target
        .market(mname)?
        .ok_or_else(|| t4("claude_plugin.err.market_not_registered"))?;
    let ok = jstr(&m.record, "source") != Some("claudeai");
    ok_t(ok, "claude_plugin.err.account_market_unverified").map_err(e4)?;
    let path = need(m.actual, "claude_plugin.err.market_location_unverified").map_err(e4)?;
    let origin = [
        "source",
        "repo",
        "url",
        "path",
        "package",
        "ref",
        "sha",
        "sparsePaths",
    ];
    Ok((path, origin.map(|k| m.record[k].clone())))
}
fn check_enabled(base: &Path, sf: &Path, id: &str, row: Option<&Value>) -> Res<Option<bool>> {
    let current = row.and_then(|r| jbool(r, "enabled"));
    if let Some(declared) = read_enabled(base, sf)?.get(id).map(Value::as_bool) {
        ok_t(
            declared.is_some() && (row.is_none() || current == declared),
            "claude_plugin.err.ambiguous_state",
        )?;
    }
    Ok(current)
}
fn read_facts(row: Option<&Value>, on: Option<bool>) -> String {
    let Some(r) = row else {
        return t("claude_plugin.facts.not_installed").into();
    };
    let unk = t("claude_plugin.unverified");
    let s = on.map_or(unk, state);
    let ver = jstr(r, "version").unwrap_or(unk);
    crate::i18n::tf2("claude_plugin.facts.installed", "state", s, "version", ver)
}
pub(crate) fn write(
    dir: &Path,
    lay: &str,
    id: &str,
    act: Action,
    ctx: Context<'_>,
    pinned: Option<&Layer>,
    pv: bool,
) -> Io {
    let run = || -> CRes<Io> {
        let split = id
            .split_once('@')
            .filter(|_| valid_id(id) && !id.ends_with("@builtin"));
        let (_, mname) = need(split, "claude_plugin.err.expect_name_at_market").map_err(e4)?;
        let layer = layer_cwd(lay, ctx).map_err(e4)?;
        let changed = "claude_plugin.err.market_or_state_changed";
        ok_t(pinned.is_none_or(|p| p == &layer), changed).map_err(e4)?;
        let tgt = Target::open(dir, layer.0.clone(), false)?;
        let p = tgt.1.path.as_path();
        let (base, sf) = match lay {
            "user" => (dir, settings_path(dir)),
            "project" => (p, p.join(".claude/settings.json")),
            _ => (p, p.join(".claude/settings.local.json")),
        };
        let on_of = |row: Option<&Value>| check_enabled(base, &sf, id, row);
        let before = tgt.selected(lay, id)?;
        let was_on = on_of(before.as_ref()).map_err(e4)?;
        let ok = match act {
            Action::Install => before.is_none(),
            Action::Enable => before.is_some() && was_on != Some(true),
            Action::Disable => before.is_some() && was_on == Some(true),
            Action::Uninstall | Action::Update => before.is_some(),
        };
        ok_t(ok, "claude_plugin.err.state_action_mismatch").map_err(e4)?;
        let mkt = check_market(&tgt, mname)?;
        let sc = format!("{} · {lay} · {}", dir.display(), tgt.1.path.display());
        let key = ObjectKey::new(MANAGER, id, &sc);
        let args = ["plugin", act.verb(), "--scope", lay, id].map(str::to_owned);
        let ik = match act {
            Action::Install | Action::Enable => "claude_plugin.impact_deps",
            Action::Uninstall => "claude_plugin.impact_uninstall",
            Action::Update => "claude_plugin.impact_update",
            Action::Disable => "claude_plugin.impact",
        };
        let (prof, ms, ss) = (label(dir), util::disp(&mkt.0), util::disp(&sf));
        let imp = tf(
            ik,
            &[("profile", &prof), ("market", &ms), ("settings", &ss)],
        );
        let fl = (lay != "user", &["CLAUDE_CONFIG_DIR"][..]);
        let op = Operation::new((act.title(), &key, &imp), (&tgt.2, &tgt.1.path, &args), fl);
        let verify = || {
            // Finish both fallback queries before trusting local state.
            let fallback = if util::present(&dir.join("plugins/installed_plugins.json"))? {
                None
            } else {
                Some(tgt.installed(lay)?)
            };
            let market = check_market(&tgt, mname).map_err(|(_, e)| e)?;
            tgt.0.check()?;
            check_paths(dir, p, lay)?;
            let rows = need(read_installed(dir)?.or(fallback), changed)?;
            let current = select_plugin(&rows, p, lay, id).map_err(|(_, e)| e)?;
            let same = layer_cwd(lay, ctx)? == layer
                && market == mkt
                && current.as_ref().map(|r| &r["installPath"])
                    == before.as_ref().map(|r| &r["installPath"])
                && on_of(current.as_ref())? == was_on;
            ok_t(same, changed)
        };
        let read = || {
            let cur = tgt.selected(lay, id).map_err(|(_, e)| e)?;
            ok_t(layer_cwd(lay, ctx)? == layer, changed)?;
            let on = on_of(cur.as_ref())?;
            let chg = match act {
                Action::Install | Action::Uninstall => before.is_some() != cur.is_some(),
                Action::Enable | Action::Disable => was_on != on && on.is_some(),
                Action::Update => cur.as_ref().is_some_and(|row| {
                    ["version", "installPath", "lastUpdated"]
                        .iter()
                        .any(|f| before.as_ref().and_then(|o| o.get(*f)) != row.get(*f))
                }),
            };
            Ok((chg, read_facts(cur.as_ref(), on)))
        };
        Ok(op.run(pv, verify, read, |_| print_detail(dir, lay, id, ctx)))
    };
    run().unwrap_or_else(|e| stop_write(Some(&label(dir)), e))
}
pub(crate) fn valid_id(id: &str) -> bool {
    let ok = |(n, m)| dispatch::scalar(n) && dispatch::scalar(m);
    id.split_once('@').is_some_and(ok)
}
