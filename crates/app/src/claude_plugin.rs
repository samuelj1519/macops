//! Claude Code plugin and marketplace adapter. Read-only queries read native JSON directly; writes delegate to `claude plugin`.

use crate::cap::read_json;
use crate::claude_ranges::{Range, Ranges};
use crate::dispatch::{self, Identity, Operation};
use crate::i18n::{t, tf};
use crate::marketplace::{self, Action as MarketAction, Market as Mkt};
use crate::native_app::execution::{Launch, Workspace, environment};
use crate::util::{self, canon_or, jarr, jbool, jstr, ok_or};
use crate::{app, claude_install, mise, object::ObjectKey};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::{collections::BTreeMap, io, process::ExitCode};

pub(crate) const MANAGER: &str = "claude-plugin";
pub(crate) type Context<'a> = (Option<&'a str>, Option<&'a str>);
pub(crate) type PluginList = (Vec<Plugin>, Option<PathBuf>);
type Res<T = ()> = Result<T, String>;
type Io = io::Result<ExitCode>;
type Facts = (Res<Option<Value>>, Res<Option<Market>>);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Plugin {
    pub(crate) id: String,
    pub(crate) scope: String,
    pub(crate) enabled: bool,
    pub(crate) candidate: bool,
}
impl Plugin {
    pub(crate) fn label(&self, range: &Range) -> String {
        let st = if self.candidate {
            t("claude_plugin.state.candidate")
        } else if self.enabled {
            t("claude_plugin.state.enabled")
        } else {
            t("claude_plugin.state.disabled")
        };
        format!("{} · {} · {} · {st}", range.label(), self.id, self.scope)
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
        match self {
            Self::Install => t("claude_plugin.action.install"),
            Self::Uninstall => t("claude_plugin.action.uninstall"),
            Self::Enable => t("claude_plugin.action.enable"),
            Self::Disable => t("claude_plugin.action.disable"),
            Self::Update => t("claude_plugin.action.update"),
        }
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
struct Target(Identity, Identity, Launch, Option<PathBuf>);
impl Target {
    fn open(range: &Range, cwd: Identity, fb: bool) -> Res<Self> {
        let err = |e| claude_install::reason(&e);
        let s = mise::open(None).map_err(err)?;
        let (prog, read_from) = match s.claude().map_err(err)?.and_then(|i| i.4) {
            Some(p) => (p, None),
            None if fb => {
                let p = s.installed_claude_program().map_err(err)?;
                let path = p.path.clone();
                (p, Some(path))
            }
            None => return Err(t("claude_plugin.err.no_global_claude").into()),
        };
        let range = Identity::directory(&range.dir)?;
        let mut env = environment(&cwd.path)?;
        let val = range.path.as_os_str().to_owned();
        env.insert("CLAUDE_CONFIG_DIR".into(), val);
        let ln = Launch::with_env(prog.path, env);
        Ok(Self(range, cwd, ln, read_from))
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
        doc.as_array()
            .cloned()
            .ok_or_else(|| t("claude_plugin.err.list_not_array").into())
    }
    fn markets(&self) -> Res<Vec<Value>> {
        check_paths(&self.0.path, &self.1.path, "user")?;
        if let Some(r) = read_markets(&self.0.path)? {
            return Ok(r);
        }
        let doc = self.cli_json(&["plugin", "marketplace", "list", "--json"])?;
        doc.as_array()
            .cloned()
            .ok_or_else(|| t("claude_plugin.err.list_not_array").into())
    }
    fn selected(&self, layer: &str, id: &str) -> Res<Option<Value>> {
        let mut hit = None;
        for r in self.installed(layer)? {
            if jstr(&r, "id") != Some(id) || jstr(&r, "scope") != Some(layer) {
                continue;
            }
            if layer != "user"
                && Path::new(
                    jstr(&r, "projectPath")
                        .ok_or_else(|| t("claude_plugin.err.missing_worktree"))?,
                ) != self.1.path
            {
                continue;
            }
            let ok = hit.is_none() && jbool(&r, "enabled").is_some();
            ok_or(ok, t("claude_plugin.err.ambiguous_state"))?;
            hit = Some(r);
        }
        Ok(hit)
    }
    fn market(&self, name: &str) -> Res<Option<Market>> {
        let mut hit = None;
        for r in self.markets()? {
            if jstr(&r, "name") == Some(name) {
                ok_or(hit.is_none(), t("claude_plugin.err.duplicate_market"))?;
                hit = Some(r);
            }
        }
        Ok(hit.map(|record| {
            let registered = jstr(&record, "installLocation")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute());
            let actual = registered.as_ref().and_then(|p| p.canonicalize().ok());
            Market {
                record,
                registered,
                actual,
            }
        }))
    }
}
fn check_paths(range: &Path, cwd: &Path, layer: &str) -> Res {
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
fn read_enabled(base: &Path, path: &Path) -> Res<BTreeMap<String, bool>> {
    let Some(doc) = read_json(base, path, 0)? else {
        return Ok(BTreeMap::new());
    };
    let map = doc.get("enabledPlugins").and_then(Value::as_object);
    let kv = |(k, v): (&String, &Value)| v.as_bool().map(|b| (k.clone(), b));
    Ok(map.into_iter().flatten().filter_map(kv).collect())
}
fn read_installed(range: &Path) -> Res<Option<Vec<Value>>> {
    let Some(doc) = read_json(range, &range.join("plugins/installed_plugins.json"), 0)? else {
        return Ok(None);
    };
    let ps = doc
        .get("plugins")
        .and_then(Value::as_object)
        .ok_or_else(|| t("claude_plugin.err.missing_plugins"))?;
    let user_on = read_enabled(range, &range.join("settings.json"))?;
    let mut rows = Vec::new();
    for (id, entries) in ps {
        for entry in entries
            .as_array()
            .ok_or_else(|| t("claude_plugin.err.plugin_record_not_array"))?
        {
            let Some(sc) = jstr(entry, "scope") else {
                continue;
            };
            let on = match sc {
                "user" => user_on.get(id).copied().unwrap_or(false),
                "project" | "local" => {
                    let sf = [".claude/settings.local.json", ".claude/settings.json"]
                        [usize::from(sc == "project")];
                    let dir = jstr(entry, "projectPath").map(Path::new);
                    let rd = |d: &Path| read_enabled(d, &d.join(sf)).ok();
                    dir.and_then(rd)
                        .and_then(|e| e.get(id).copied())
                        .unwrap_or(false)
                }
                _ => false,
            };
            let mut obj = entry.as_object().cloned().unwrap_or_else(Map::new);
            obj.insert("id".into(), Value::String(id.clone()));
            obj.insert("enabled".into(), Value::Bool(on));
            rows.push(Value::Object(obj));
        }
    }
    Ok(Some(rows))
}
fn read_markets(range: &Path) -> Res<Option<Vec<Value>>> {
    let Some(doc) = read_json(range, &range.join("plugins/known_marketplaces.json"), 0)? else {
        return Ok(None);
    };
    let mut rows = Vec::new();
    for (name, entry) in doc
        .as_object()
        .ok_or_else(|| t("claude_plugin.err.known_markets_not_object"))?
    {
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
fn other_profile_market(actual: &Path, range: &Range) -> bool {
    let own = canon_or(range.dir.clone());
    let mut dirs: Vec<_> = Ranges::discover()
        .rows
        .into_iter()
        .map(|r| canon_or(r.dir))
        .collect();
    if let Ok(home) = util::home_dir() {
        dirs.push(home.join(".claude"));
    }
    dirs.into_iter()
        .any(|o| o != own && actual.starts_with(o.join("plugins/marketplaces")))
}
fn layer_cwd(layer: &str, ctx: Context<'_>) -> Res<Identity> {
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
pub(crate) fn list(range: &Range, ctx: Context<'_>) -> Res<PluginList> {
    let t = Target::open(range, dispatch::cwd(ctx.0, ctx.1)?, true)?;
    Ok((parse_values(&t.installed("user")?, None)?, t.3))
}
pub(crate) fn scoped_list(range: &Range, ctx: Context<'_>, layer: &str) -> Res<PluginList> {
    let cwd = layer_cwd(layer, ctx)?;
    let target = Target::open(range, cwd.clone(), true)?;
    let (inst, avail) = if let Some(inst) = read_installed(&target.0.path)? {
        let mut ids = Vec::new();
        for m in read_markets(&target.0.path)?.unwrap_or_default() {
            let (Some(mn), Some(loc)) = (jstr(&m, "name"), jstr(&m, "installLocation")) else {
                continue;
            };
            let p = Path::new(loc).join(".claude-plugin/marketplace.json");
            let Ok(doc) = util::read_json(&p, 4 << 20) else {
                continue;
            };
            let ps = jarr(&doc, "plugins").unwrap_or_default();
            let mk = |x: &Value| jstr(x, "name").map(|n| format!("{n}@{mn}"));
            ids.extend(ps.iter().filter_map(mk));
        }
        (inst, ids)
    } else {
        let d = target.cli_json(&["plugin", "list", "--json", "--available"])?;
        let inst = jarr(&d, "installed")
            .ok_or_else(|| t("claude_plugin.err.installed_list_unverified"))?
            .to_vec();
        let av = jarr(&d, "available")
            .ok_or_else(|| t("claude_plugin.err.available_list_unverified"))?;
        let id = |i: &Value| jstr(i, "pluginId").map(str::to_owned);
        (inst, av.iter().filter_map(id).collect())
    };
    let mut rows = parse_values(&inst, Some((layer, &cwd.path)))?;
    for id in avail {
        if valid_id(&id) && !id.ends_with("@builtin") && !rows.iter().any(|r| r.id == id) {
            rows.push(Plugin {
                id,
                scope: layer.into(),
                enabled: false,
                candidate: true,
            });
        }
    }
    Ok((rows, target.3))
}
pub(crate) fn plugin_facts(r: &Range, ctx: Context<'_>, lay: &str, id: &str) -> Facts {
    match layer_cwd(lay, ctx).and_then(|cwd| Target::open(r, cwd, false)) {
        Ok(t) => (
            t.selected(lay, id),
            t.market(id.split_once('@').map_or("", |(_, m)| m)),
        ),
        Err(e) => (Err(e.clone()), Err(e)),
    }
}
pub(crate) fn marketplace(range: &Range, act: MarketAction<'_>, pv: bool, ctx: Context<'_>) -> Io {
    let run = || -> Res<Io> {
        let scratch = Workspace::open()?;
        let dir = Identity::directory(&scratch.scratch_dir("claude-marketplace")?)?;
        let target = Target::open(range, dir, matches!(act, MarketAction::List))?;
        let inv = || -> Res<Vec<Mkt>> {
            let one = |r: &Value| {
                let name = jstr(r, "name")
                    .ok_or_else(|| t("claude_plugin.err.market_missing_name"))?
                    .into();
                let kind = jstr(r, "source")
                    .unwrap_or_else(|| t("claude_plugin.market.native_source"))
                    .into();
                let ks = ["repo", "url", "path", "package"];
                let source = ks.into_iter().find_map(|k| jstr(r, k)).map(str::to_owned);
                let loc = jstr(r, "installLocation").map(PathBuf::from);
                let root = loc.filter(|p| p.is_absolute()).map(canon_or);
                Ok(Mkt {
                    name,
                    kind,
                    source,
                    root,
                })
            };
            target.markets()?.iter().map(one).collect()
        };
        let notes = match act {
            MarketAction::Remove(_) => t("claude_plugin.market.note_remove"),
            MarketAction::Refresh(_) => t("claude_plugin.market.note_refresh"),
            _ => t("claude_plugin.market.note_add"),
        };
        let valid = |m: &Mkt| {
            ok_or(
                m.kind != "claudeai",
                t("claude_plugin.err.account_market_manage"),
            )?;
            let other = m
                .root
                .as_deref()
                .is_some_and(|r| other_profile_market(r, range));
            ok_or(!other, t("claude_plugin.err.market_other_profile_period"))
        };
        let tgt = (
            true,
            target.0.path.as_path(),
            target.1.path.as_path(),
            &target.2,
        );
        marketplace::exec(tgt, act, pv, ctx, notes, inv, valid)
    };
    run().unwrap_or_else(|r| app::stop(&format!("{} · {r}", range.label())))
}
fn check_market(target: &Target, range: &Range, mname: &str) -> Res<PathBuf> {
    let m = target
        .market(mname)?
        .ok_or_else(|| t("claude_plugin.err.market_not_registered"))?;
    let not_ai = jstr(&m.record, "source") != Some("claudeai");
    ok_or(not_ai, t("claude_plugin.err.account_market_unverified"))?;
    let actual = m
        .actual
        .as_ref()
        .ok_or_else(|| t("claude_plugin.err.market_location_unverified"))?;
    let same = !other_profile_market(actual, range);
    ok_or(same, t("claude_plugin.err.market_other_profile"))?;
    Ok(actual.clone())
}
pub(crate) fn write(r: &Range, lay: &str, id: &str, act: Action, ctx: Context<'_>, pv: bool) -> Io {
    let run = || -> Res<Io> {
        let ok_id = valid_id(id) && !id.ends_with("@builtin");
        let (_, mname) = id
            .split_once('@')
            .filter(|_| ok_id)
            .ok_or_else(|| t("claude_plugin.err.expect_name_at_market"))?;
        let tgt = Target::open(r, layer_cwd(lay, ctx)?, false)?;
        let (base, settings) = match lay {
            "user" => (&r.dir, r.settings_path()),
            "project" => (&tgt.1.path, tgt.1.path.join(".claude/settings.json")),
            _ => (&tgt.1.path, tgt.1.path.join(".claude/settings.local.json")),
        };
        let on_of = |row: Option<&Value>| -> Res<Option<bool>> {
            if lay == "user" {
                Ok(row.and_then(|v| jbool(v, "enabled")))
            } else {
                Ok(read_enabled(base, &settings)?.get(id).copied())
            }
        };
        let before = tgt.selected(lay, id)?;
        let was_on = on_of(before.as_ref())?;
        let ok = match act {
            Action::Install => before.is_none(),
            Action::Enable => before.is_some() && was_on != Some(true),
            Action::Disable => before.is_some() && was_on == Some(true),
            Action::Uninstall | Action::Update => before.is_some(),
        };
        ok_or(ok, t("claude_plugin.err.state_action_mismatch"))?;
        let mkt = check_market(&tgt, r, mname)?;
        let sc = format!("{} · {lay} · {}", r.dir.display(), tgt.1.path.display());
        let key = ObjectKey::new(MANAGER, id, &sc);
        let args = ["plugin", act.verb(), "--scope", lay, id].map(str::to_owned);
        let (rl, md, sd) = (
            r.label(),
            mkt.display().to_string(),
            settings.display().to_string(),
        );
        let imp = tf(
            "claude_plugin.impact",
            &[("profile", &rl), ("market", &md), ("settings", &sd)],
        );
        let env: &[&str] = &["CLAUDE_CONFIG_DIR"];
        let head = (act.title(), &key, imp.as_str());
        let op = Operation::new(head, (&tgt.2, &tgt.1.path, &args), (lay != "user", env));
        let verify = || {
            check_paths(&r.dir, &tgt.1.path, lay)?;
            let same = check_market(&tgt, r, mname)? == mkt && tgt.selected(lay, id)? == before;
            ok_or(same, t("claude_plugin.err.market_or_state_changed"))
        };
        let read = || {
            let cur = tgt.selected(lay, id)?;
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
                    let s = match on {
                        None => t("claude_plugin.unverified"),
                        Some(false) => t("claude_plugin.state.disabled"),
                        Some(true) => t("claude_plugin.state.enabled"),
                    };
                    let ver = jstr(row, "version").unwrap_or_else(|| t("claude_plugin.unverified"));
                    tf(
                        "claude_plugin.facts.installed",
                        &[("state", s), ("version", ver)],
                    )
                },
            );
            Ok((chg, facts))
        };
        let drift = |_| crate::claude_drift::plugin(r, lay, id, ctx);
        Ok(op.run(pv, verify, read, drift))
    };
    run().unwrap_or_else(|e| app::stop(&format!("{} · {e}", r.label())))
}
pub(crate) fn valid_id(id: &str) -> bool {
    let ok = |(n, m)| dispatch::scalar(n) && dispatch::scalar(m);
    id.split_once('@').is_some_and(ok)
}
#[cfg(test)]
pub(crate) fn parse_plugins(raw: &str) -> Res<Vec<Plugin>> {
    let val =
        util::parse_json_strict(raw).map_err(|_| t("claude_plugin.err.plugins_not_json_array"))?;
    parse_values(
        val.as_array()
            .ok_or_else(|| t("claude_plugin.err.plugins_not_json_array"))?,
        None,
    )
}
fn parse_values(items: &[Value], filter: Option<(&str, &Path)>) -> Res<Vec<Plugin>> {
    let mut out = Vec::new();
    for i in items {
        let sc = jstr(i, "scope");
        if let Some((l, cwd)) = filter
            && (sc != Some(l)
                || (l != "user" && jstr(i, "projectPath").map(Path::new) != Some(cwd)))
        {
            continue;
        }
        let id = jstr(i, "id")
            .filter(|x| valid_id(x))
            .ok_or_else(|| t("claude_plugin.err.missing_full_id"))?;
        let valid_s = |s: &&str| matches!(*s, "user" | "project" | "local" | "managed");
        let scope = sc
            .filter(valid_s)
            .ok_or_else(|| t("claude_plugin.err.missing_scope"))?;
        let enabled = jbool(i, "enabled").ok_or_else(|| t("claude_plugin.err.missing_enabled"))?;
        if !id.ends_with("@builtin") {
            let (id, scope) = (id.into(), scope.into());
            out.push(Plugin {
                id,
                scope,
                enabled,
                candidate: false,
            });
        }
    }
    Ok(out)
}
