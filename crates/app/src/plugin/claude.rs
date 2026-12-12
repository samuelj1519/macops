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
    let Some(s) = scope else {
        return Ok(def);
    };
    let p = Path::new(s);
    let ok = matches!(s, "claude" | "default" | "user")
        || p == def
        || (def.exists() && p.canonicalize().ok() == def.canonicalize().ok());
    ok_or(ok, t("claude_plugin.err.official_dir_only"))?;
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
    pub(crate) fn label(&self, dir: &Path) -> String {
        let on = [
            t("claude_plugin.state.disabled"),
            t("claude_plugin.state.enabled"),
        ];
        let st = [
            on[usize::from(self.enabled)],
            t("claude_plugin.state.candidate"),
        ];
        format!(
            "{} · {} · {} · {}",
            label(dir),
            self.id,
            self.scope,
            st[usize::from(self.candidate)]
        )
    }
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
        const KS: [&str; 5] = [
            "claude_plugin.action.install",
            "claude_plugin.action.uninstall",
            "claude_plugin.action.enable",
            "claude_plugin.action.disable",
            "claude_plugin.action.update",
        ];
        t(KS[self as usize])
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
        let (prog, read_from) = match s.claude() {
            Ok(Some(i)) if i.4.is_some() => (i.4.ok_or_else(|| (6, String::new()))?, None),
            Ok(_) if fb => {
                let p = s
                    .installed_claude_program()
                    .map_err(|e| (6, claude_install::reason(&e)))?;
                let path = p.path.clone();
                (p, Some(path))
            }
            Ok(_) => return Err((6, t("claude_plugin.err.no_global_claude").into())),
            Err(e) => match s.installed_claude_program() {
                Ok(p) => {
                    let path = fb.then(|| p.path.clone());
                    (p, path)
                }
                Err(_) => return Err(me(e)),
            },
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
    fn installed(&self, layer: &str) -> Res<Vec<Value>> {
        check_paths(&self.0.path, &self.1.path, layer)?;
        if let Some(r) = read_installed(&self.0.path)? {
            return Ok(r);
        }
        let doc = self.cli_json(&["plugin", "list", "--json"])?;
        need(doc.as_array().cloned(), "claude_plugin.err.list_not_array")
    }
    fn markets(&self) -> Res<Vec<Value>> {
        check_paths(&self.0.path, &self.1.path, "user")?;
        if let Some(r) = read_markets(&self.0.path)? {
            return Ok(r);
        }
        let doc = self.cli_json(&["plugin", "marketplace", "list", "--json"])?;
        need(doc.as_array().cloned(), "claude_plugin.err.list_not_array")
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
pub(super) fn select_plugin(
    rows: &[Value],
    cwd: &Path,
    layer: &str,
    id: &str,
) -> CRes<Option<Value>> {
    let mut hit = None;
    for r in rows {
        if jstr(r, "id") != Some(id) {
            continue;
        }
        let sc = jstr(r, "scope").filter(|s| valid_layer(s));
        let sc = sc.ok_or_else(|| t4("claude_plugin.err.ambiguous_state"))?;
        if sc != layer {
            continue;
        }
        if layer != "user" {
            let pp =
                jstr(r, "projectPath").ok_or_else(|| t4("claude_plugin.err.missing_worktree"))?;
            if Path::new(pp) != cwd {
                continue;
            }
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
    let mut hit = None;
    for r in rows {
        if jstr(r, "name") == Some(name) {
            if hit.is_some() {
                return Err((3, t("claude_plugin.err.duplicate_market").into()));
            }
            hit = Some(r.clone());
        }
    }
    Ok(hit.map(|record| {
        let reg = jstr(&record, "installLocation")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute());
        let actual = reg.as_ref().and_then(|p| p.canonicalize().ok());
        Market {
            record,
            registered: reg,
            actual,
        }
    }))
}
pub(super) fn check_paths(range: &Path, cwd: &Path, layer: &str) -> Res {
    for n in ["settings.json", "plugins"] {
        dispatch::path_chain(range, &range.join(n))?;
    }
    if layer != "user" {
        for n in [".claude/settings.json", ".claude/settings.local.json"] {
            dispatch::path_chain(cwd, &cwd.join(n))?;
        }
    }
    Ok(())
}
fn read_enabled(base: &Path, path: &Path) -> Res<BTreeMap<String, Option<bool>>> {
    let Some(doc) = read_json(base, path, 0)? else {
        return Ok(BTreeMap::new());
    };
    ok_t(doc.is_object(), "claude_plugin.err.ambiguous_state")?;
    let Some(raw) = doc.get("enabledPlugins") else {
        return Ok(BTreeMap::new());
    };
    let map = need(raw.as_object(), "claude_plugin.err.ambiguous_state")?;
    Ok(map.iter().map(|(k, v)| (k.clone(), v.as_bool())).collect())
}
pub(super) fn read_installed(range: &Path) -> Res<Option<Vec<Value>>> {
    let Some(doc) = read_json(range, &range.join("plugins/installed_plugins.json"), 0)? else {
        return Ok(None);
    };
    let ps = doc.get("plugins").and_then(Value::as_object);
    let ps = need(ps, "claude_plugin.err.missing_plugins")?;
    let user_on = read_enabled(range, &range.join("settings.json"))?;
    let mut rows = Vec::new();
    for (id, entries) in ps {
        let arr = need(
            entries.as_array(),
            "claude_plugin.err.plugin_record_not_array",
        )?;
        for entry in arr {
            let mut obj = entry.as_object().cloned().unwrap_or_else(Map::new);
            obj.insert("id".into(), Value::String(id.clone()));
            let on = match jstr(entry, "scope") {
                Some("user") => user_on.get(id).copied().unwrap_or(Some(false)),
                Some(sc @ ("project" | "local")) => {
                    let sf = [".claude/settings.local.json", ".claude/settings.json"]
                        [usize::from(sc == "project")];
                    let rd = |d: &str| read_enabled(Path::new(d), &Path::new(d).join(sf));
                    match jstr(entry, "projectPath").map(rd) {
                        Some(Ok(m)) => m.get(id).copied().unwrap_or(Some(false)),
                        Some(Err(_)) => None,
                        None => Some(false),
                    }
                }
                _ => None,
            };
            match on {
                Some(b) => _ = obj.insert("enabled".into(), Value::Bool(b)),
                None => _ = obj.remove("enabled"),
            }
            rows.push(Value::Object(obj));
        }
    }
    Ok(Some(rows))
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
    let name = need(jstr(r, "name"), "claude_plugin.err.market_missing_name")?.into();
    let def = || t("claude_plugin.market.native_source");
    let kind = jstr(r, "source").unwrap_or_else(def).into();
    let ks = ["repo", "url", "path", "package"];
    let source = ks.into_iter().find_map(|k| jstr(r, k)).map(str::to_owned);
    let loc = jstr(r, "installLocation").map(PathBuf::from);
    let root = loc.filter(|p| p.is_absolute()).map(canon_or);
    Ok(Mkt::new(name, kind, source, root))
}
pub(super) fn layer_cwd(layer: &str, ctx: Context<'_>) -> Res<Identity> {
    let cwd = dispatch::cwd(ctx.0, ctx.1)?;
    match layer {
        "user" => Ok(cwd),
        "project" | "local" => Ok(dispatch::worktree(&cwd.path, &dispatch::home()?.path)?.root),
        _ => Err(t("claude_plugin.err.invalid_layer").into()),
    }
}
pub(crate) fn project_root(ctx: Context<'_>) -> Res<PathBuf> {
    Ok(layer_cwd("project", ctx)?.path)
}
fn finish_list(
    raw: &[Value],
    filter: Option<(&str, &Path)>,
    avail: Vec<String>,
    ro: Option<PathBuf>,
) -> Res<PluginList> {
    let (mut rows, bad_ids, warns) = parse_lenient(raw, filter);
    if let Some((layer, _)) = filter {
        for id in avail {
            let dup = rows.iter().any(|r| r.id == id) || bad_ids.contains(&id);
            if valid_id(&id) && !id.ends_with("@builtin") && !dup {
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
pub(crate) fn list(dir: &Path, ctx: Context<'_>) -> Res<PluginList> {
    let (cwd, dir_id) = (dispatch::cwd(ctx.0, ctx.1)?, Identity::directory(dir)?);
    check_paths(&dir_id.path, &cwd.path, "user")?;
    let (raw, ro) = if let Some(r) = read_installed(&dir_id.path)? {
        (r, None)
    } else {
        let t = Target::open(&dir_id.path, cwd, true).map_err(|(_, e)| e)?;
        (t.installed("user")?, t.3)
    };
    finish_list(&raw, None, Vec::new(), ro)
}
pub(crate) fn scoped_list(dir: &Path, ctx: Context<'_>, layer: &str) -> Res<PluginList> {
    let (cwd, dir_id) = (layer_cwd(layer, ctx)?, Identity::directory(dir)?);
    check_paths(&dir_id.path, &cwd.path, layer)?;
    let (inst, avail, ro) = if let Some(inst) = read_installed(&dir_id.path)? {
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
        (inst.to_vec(), ids, target.3)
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
            return Ok(market::list_markets(DEFAULT_NAME, dir, &rows));
        }
        let dir_id = Identity::directory(dir).map_err(e4)?;
        let sc = Workspace::open().and_then(|w| w.scratch_dir("claude-marketplace"));
        let cwd = Identity::directory(&sc.map_err(e4)?).map_err(e4)?;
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
        let tgt = (
            true,
            target.0.path.as_path(),
            target.1.path.as_path(),
            &target.2,
        );
        market::exec(tgt, act, pv, ctx, notes, inv, valid)
    };
    run().unwrap_or_else(|e| stop_write(Some(&label(dir)), e))
}
fn check_market(target: &Target, mname: &str) -> CRes<PathBuf> {
    let m = target
        .market(mname)?
        .ok_or_else(|| t4("claude_plugin.err.market_not_registered"))?;
    let ok = jstr(&m.record, "source") != Some("claudeai");
    ok_t(ok, "claude_plugin.err.account_market_unverified").map_err(e4)?;
    need(m.actual, "claude_plugin.err.market_location_unverified").map_err(e4)
}
pub(crate) fn write(
    dir: &Path,
    lay: &str,
    id: &str,
    act: Action,
    ctx: Context<'_>,
    pv: bool,
) -> Io {
    let run = || -> CRes<Io> {
        let ok_id = valid_id(id) && !id.ends_with("@builtin");
        let split = id.split_once('@').filter(|_| ok_id);
        let (_, mname) = need(split, "claude_plugin.err.expect_name_at_market").map_err(e4)?;
        let tgt = Target::open(dir, layer_cwd(lay, ctx).map_err(e4)?, false)?;
        let (base, sf) = match lay {
            "user" => (dir, settings_path(dir)),
            "project" => (
                tgt.1.path.as_path(),
                tgt.1.path.join(".claude/settings.json"),
            ),
            _ => (
                tgt.1.path.as_path(),
                tgt.1.path.join(".claude/settings.local.json"),
            ),
        };
        let on_of = |row: Option<&Value>| -> Res<Option<bool>> {
            if lay == "user" {
                return Ok(row.and_then(|v| jbool(v, "enabled")));
            }
            match read_enabled(base, &sf)?.get(id).copied() {
                Some(Some(b)) => Ok(Some(b)),
                Some(None) => Err(t("claude_plugin.err.ambiguous_state").into()),
                None => Ok(row.map(|_| false)),
            }
        };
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
        let ik = ["claude_plugin.impact", "claude_plugin.impact_uninstall"]
            [usize::from(act == Action::Uninstall)];
        let (prof, ms, ss) = (label(dir), util::disp(&mkt), util::disp(&sf));
        let vs = [
            ("profile", prof.as_str()),
            ("market", &ms),
            ("settings", &ss),
        ];
        let imp = tf(ik, &vs);
        let fl = (lay != "user", &["CLAUDE_CONFIG_DIR"][..]);
        let op = Operation::new((act.title(), &key, &imp), (&tgt.2, &tgt.1.path, &args), fl);
        let verify = || {
            check_paths(dir, &tgt.1.path, lay)?;
            let same = check_market(&tgt, mname).map_err(|(_, e)| e)? == mkt
                && tgt.selected(lay, id).map_err(|(_, e)| e)? == before;
            ok_t(same, "claude_plugin.err.market_or_state_changed")
        };
        let read = || {
            let cur = tgt.selected(lay, id).map_err(|(_, e)| e)?;
            let on = on_of(cur.as_ref())?;
            let chg = match act {
                Action::Install | Action::Uninstall => before.is_some() != cur.is_some(),
                Action::Enable | Action::Disable => was_on != on && on.is_some(),
                Action::Update => cur.as_ref().is_some_and(|row| {
                    let diff = |f: &&str| before.as_ref().and_then(|o| o.get(*f)) != row.get(*f);
                    ["version", "installPath", "lastUpdated"].iter().any(diff)
                }),
            };
            let facts = cur.as_ref().map_or_else(
                || t("claude_plugin.facts.not_installed").into(),
                |row| {
                    let unk = t("claude_plugin.unverified");
                    let s = match on {
                        None => unk,
                        Some(false) => t("claude_plugin.state.disabled"),
                        Some(true) => t("claude_plugin.state.enabled"),
                    };
                    let ver = jstr(row, "version").unwrap_or(unk);
                    tf(
                        "claude_plugin.facts.installed",
                        &[("state", s), ("version", ver)],
                    )
                },
            );
            Ok((chg, facts))
        };
        Ok(op.run(pv, verify, read, |_| print_detail(dir, lay, id, ctx)))
    };
    run().unwrap_or_else(|e| stop_write(Some(&label(dir)), e))
}
pub(crate) fn valid_id(id: &str) -> bool {
    let ok = |(n, m)| dispatch::scalar(n) && dispatch::scalar(m);
    id.split_once('@').is_some_and(ok)
}
