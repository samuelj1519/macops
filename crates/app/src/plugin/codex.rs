//! Local Codex plugin inventory, selection, mutation, and related skill hints.
use super::market::{self, Market};
use super::{Codex, Columns, CommandResult, Io, MANAGER, Res, invalid, read_cfg, report};
use crate::cli;
use crate::dispatch::{self, Operation, ReadbackOutcome};
use crate::i18n::{self, t, tf, tf1};
use crate::object::ObjectKey;
use crate::terminal::operation::{stop, stop_code};
use crate::terminal::picker::{self, ActionItem};
use crate::terminal::{operation, presentation::tty};
use crate::util::{self, canon_or, disp, jbool, jstr, need, ok_t};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::{fs, io};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Row {
    market: Market,
    plugin: Plugin,
    verified: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Plugin {
    pub(crate) id: String,
    pub(crate) installed: bool,
    pub(crate) enabled: bool,
    pub(crate) version: Option<String>,
    pub(crate) source: PathBuf,
    pub(crate) installed_by_default: bool,
}

impl Plugin {
    fn state(&self) -> &'static str {
        if self.installed {
            crate::i18n::pick(
                self.enabled,
                "codex_plugin.state.disabled",
                "codex_plugin.state.enabled",
            )
        } else {
            t("codex_plugin.state.installable")
        }
    }
    fn version_label(&self) -> String {
        self.version.clone().unwrap_or_else(|| "—".into())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    Install,
    Remove,
}

impl Action {
    fn for_plugin(p: &Plugin) -> Self {
        if p.installed {
            Self::Remove
        } else {
            Self::Install
        }
    }

    fn verb(self) -> &'static str {
        match self {
            Self::Install => "add",
            Self::Remove => "remove",
        }
    }

    fn locale_key(self) -> &'static str {
        match self {
            Self::Install => "codex_plugin.action.install",
            Self::Remove => "codex_plugin.action.remove",
        }
    }

    fn title(self) -> &'static str {
        t(self.locale_key())
    }

    fn button(self) -> ActionItem {
        match self {
            Self::Install => ActionItem::new(t("codex_plugin.ui.install")).key('i'),
            Self::Remove => ActionItem::new(t("codex_plugin.ui.remove"))
                .key('d')
                .danger(),
        }
    }
}

pub(crate) fn valid_id(id: &str) -> bool {
    id.split_once('@')
        .is_some_and(|(n, m)| dispatch::scalar(n) && dispatch::scalar(m))
}

#[cfg(test)]
pub(crate) fn parse_plugins(doc: &Value, mname: &str) -> Res<Vec<Plugin>> {
    parse_plugins_at(doc, mname, None)
}
fn parse_plugins_at(doc: &Value, mname: &str, market_root: Option<&Path>) -> Res<Vec<Plugin>> {
    let installed = "codex_plugin.err.installed_state_unverified";
    ok_t(doc.get("installed").is_some(), installed)?;
    let mut out = Vec::new();
    for key in ["installed", "available"] {
        let Some(raw) = doc.get(key) else { continue };
        for r in need(raw.as_array(), "codex_plugin.err.invalid_json")? {
            let id = need(jstr(r, "pluginId"), "codex_plugin.err.missing_id")?;
            let ok = valid_id(id)
                && id.split_once('@').map(|(_, n)| n) == Some(mname)
                && jstr(r, "marketplaceName") == Some(mname);
            ok_t(ok, "codex_plugin.err.id_market_mismatch")?;
            let src = &r["source"];
            let local = jstr(src, "source") == Some("local");
            ok_t(local, "codex_plugin.err.non_local_source")?;
            let p = need(jstr(src, "path"), "codex_plugin.err.source_path_unverified")?;
            let raw_path = Path::new(p);
            let joined = if raw_path.is_absolute() {
                raw_path.to_path_buf()
            } else {
                let base = need(
                    market_root.filter(|d| d.is_dir()),
                    "codex_plugin.err.source_path_unverified",
                )?;
                base.join(raw_path)
            };
            let source = joined.canonicalize().map_err(|e| e.to_string())?;
            ok_t(source.is_dir(), "codex_plugin.err.source_dir_missing")?;
            let inst = need(jbool(r, "installed"), installed)?;
            let enabled = "codex_plugin.err.enabled_state_unverified";
            let en = need(jbool(r, "enabled"), enabled)?;
            let ver = match r.get("version") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) if !s.is_empty() && !s.chars().any(char::is_control) => {
                    Some(s.clone())
                }
                Some(_) => {
                    let _ = operation::warning(&format!(
                        "codex · {id} · {}",
                        t("codex_plugin.err.invalid_json")
                    ));
                    None
                }
            };
            let def = match r.get("installPolicy") {
                None | Some(Value::Null) => false,
                Some(Value::String(s)) => s == "INSTALLED_BY_DEFAULT",
                Some(_) => {
                    let _ = operation::warning(&format!(
                        "codex · {id} · {}",
                        t("codex_plugin.err.invalid_json")
                    ));
                    false
                }
            };
            out.push(Plugin {
                id: id.into(),
                installed: inst,
                enabled: en,
                version: ver,
                source,
                installed_by_default: def,
            });
        }
    }
    Ok(out)
}
impl Codex {
    pub(super) fn market_installed_plugins(
        &self,
        name: &str,
        root: Option<&Path>,
    ) -> Res<(Vec<String>, Option<String>)> {
        self.plugins(name, root)
            .map(|ps| {
                (
                    ps.into_iter()
                        .filter(|p| p.installed)
                        .map(|p| p.id)
                        .collect(),
                    None,
                )
            })
            .or_else(|e| {
                let rows = self.configured_plugins(|_, m| m == name);
                if rows.is_empty() {
                    Err(e)
                } else {
                    Ok((rows.into_iter().map(|row| row.plugin.id).collect(), Some(e)))
                }
            })
    }
    fn plugins(&self, mname: &str, root: Option<&Path>) -> Res<Vec<Plugin>> {
        let doc = self.query(&[
            "plugin",
            "list",
            "--marketplace",
            mname,
            "--available",
            "--json",
        ])?;
        parse_plugins_at(&doc, mname, root)
    }
    fn by_id_strict(&self, id: &str, market_name: &str) -> CommandResult<Row> {
        let markets = self.raw_markets(true).map_err(invalid)?;
        let market = unique(
            markets.rows.into_iter().filter(|x| x.name == market_name),
            "codex_plugin.err.market_missing_or_ambiguous",
        )?;
        ok_t(market.is_local(), "codex_plugin.err.not_targetable_market").map_err(invalid)?;
        let plugins = self
            .plugins(market_name, market.root.as_deref())
            .map_err(invalid)?;
        let plugin = unique(
            plugins.into_iter().filter(|p| p.id == id),
            "codex_plugin.err.plugin_missing_or_ambiguous",
        )?;
        Ok(Row {
            market,
            plugin,
            verified: true,
        })
    }
    fn configured_plugins(&self, include: impl Fn(&str, &str) -> bool) -> Vec<Row> {
        let doc = read_cfg(&self.home.path);
        let table = |key: &str| doc.as_ref()?.get(key)?.as_table();
        let mkts = table("marketplaces");
        let mut out = Vec::new();
        for (id, val) in table("plugins").into_iter().flatten() {
            let keep = |(_, m): &(&str, &str)| include(id, m) && valid_id(id);
            let Some((_, mn)) = id.split_once('@').filter(keep) else {
                continue;
            };
            let en = val.get("enabled").and_then(toml::Value::as_bool) == Some(true);
            let base = cache_path(self, mn, id);
            let ver = cached_version(&base);
            let src = ver.as_ref().map(|v| base.join(v)).unwrap_or(base);
            let msrc = mkts.and_then(|m| m.get(mn)?.get("source")?.as_str());
            let root = msrc.map_or_else(
                || self.home.path.join("plugins/cache").join(mn),
                PathBuf::from,
            );
            out.push(Row {
                market: Market::new(mn, "configured", msrc, Some(root)),
                verified: false,
                plugin: Plugin {
                    id: id.clone(),
                    installed: true,
                    enabled: en,
                    version: ver,
                    source: src,
                    installed_by_default: false,
                },
            });
        }
        out
    }
    fn rows(&self, id: Option<&str>) -> Res<Vec<Row>> {
        let want = id.and_then(|s| s.split_once('@')).map(|(_, m)| m);
        let matches = |key: &str| id.is_none_or(|i| i == key);
        let (mut out, mut errs) = (Vec::new(), Vec::new());
        let market::Markets {
            rows: mut ms,
            verified,
        } = self.raw_markets_best_effort().unwrap_or_else(|e| {
            errs.push(e);
            market::Markets::default()
        });
        ms.retain(|m| want.is_none_or(|n| n == m.name));
        ms.sort_by(|a, b| a.name.cmp(&b.name));
        let mut ambiguous = BTreeSet::new();
        for group in ms.chunk_by(|a, b| a.name == b.name) {
            let m = &group[0];
            let name = &m.name;
            if group.len() != 1 {
                let why = t("codex_plugin.err.market_missing_or_ambiguous");
                errs.push(format!("{name} · {why}"));
                ambiguous.insert(name.as_str());
                continue;
            }
            if !m.is_local() {
                continue;
            }
            match self.plugins(name, m.root.as_deref()) {
                Err(e) => errs.push(format!("{name} · {e}")),
                Ok(ps) => {
                    let mut counts = BTreeMap::new();
                    for p in &ps {
                        *counts.entry(p.id.as_str()).or_insert(0) += 1;
                    }
                    for plugin in ps.iter().filter(|p| matches(&p.id)) {
                        out.push(Row {
                            market: m.clone(),
                            verified: verified && counts.get(plugin.id.as_str()) == Some(&1),
                            plugin: plugin.clone(),
                        });
                    }
                }
            }
        }
        let seen: BTreeSet<_> = out.iter().map(|r| r.plugin.id.as_str()).collect();
        let include = |k: &str, m: &str| matches(k) && !seen.contains(k) && !ambiguous.contains(m);
        out.extend(self.configured_plugins(include));
        if out.is_empty()
            && let Some(e) = errs.first()
        {
            return Err(e.clone());
        }
        for e in &errs {
            let _ = operation::warning(&format!("codex · {e}"));
        }
        Ok(out)
    }
}
fn unique<T>(mut it: impl Iterator<Item = T>, key: &'static str) -> CommandResult<T> {
    match (it.next(), it.next()) {
        (Some(v), None) => Ok(v),
        (Some(_), Some(_)) => Err((3, t(key).into())),
        (None, _) => Err((4, t(key).into())),
    }
}
#[cfg(test)]
pub(crate) fn local_checkouts(home: &Path) -> Vec<PathBuf> {
    market::local_markets_at(home)
        .into_iter()
        .filter_map(|m| m.root)
        .collect()
}
fn cached_version(base: &Path) -> Option<String> {
    let mut version = None;
    for entry in fs::read_dir(base).ok()? {
        let entry = entry.ok()?;
        if entry.file_type().ok()?.is_dir() {
            if version.is_some() {
                return None;
            }
            version = Some(entry.file_name().into_string().ok()?);
        }
    }
    version
}
fn cache_path(cx: &Codex, mn: &str, id: &str) -> PathBuf {
    let leaf = id.split_once('@').map_or("", |(n, _)| n);
    cx.home.path.join("plugins/cache").join(mn).join(leaf)
}
fn facts(row: &Row, cx: &Codex) -> String {
    let p = &row.plugin;
    let ver = p
        .version
        .as_deref()
        .unwrap_or_else(|| t("codex_plugin.unverified"));
    let vs = [
        ("id", p.id.as_str()),
        ("state", p.state()),
        ("market", &market::root_of(&row.market)),
        ("source", &disp(&p.source)),
        ("version", ver),
        ("cache", &disp(&cache_path(cx, &row.market.name, &p.id))),
    ];
    tf("codex_plugin.facts", &vs)
}

fn row_cells(row: &Row) -> Vec<String> {
    let p = &row.plugin;
    vec![
        p.id.clone(),
        p.version_label(),
        p.state().into(),
        row.market.name.clone(),
    ]
}

fn view_inter(cx: &Codex, cols: [&str; 4], mkt_title: &str) -> Io {
    let mut had = false;
    let load = || match cx.rows(None) {
        Ok(r) => {
            had |= !r.is_empty();
            Ok(r)
        }
        Err(r) => {
            picker::message(mkt_title, &[r])?;
            had = true;
            Ok(Vec::new())
        }
    };
    let open = |row: &Row| {
        let p = &row.plugin;
        let fs = [
            (cols[1], p.version_label()),
            (cols[2], p.state().into()),
            (cols[3], row.market.name.clone()),
            (t("codex_plugin.field.source"), disp(&p.source)),
        ];
        let mut notes = picker::field_notes(&fs);
        if !row.verified || !row.market.is_local() {
            notes.push(t("codex_plugin.read_only").into());
            picker::message(&p.id, &notes)?;
            return Ok(picker::Flow::Stay);
        }
        let action = Action::for_plugin(p);
        let home = util::shell_arg(&disp(&cx.home.path));
        let id = util::shell_arg(&p.id);
        let cmd = format!("CODEX_HOME={home} codex plugin {} {id}", action.verb());
        let acts = [
            action.button().preview(cmd),
            ActionItem::new(t("codex_plugin.ui.back")),
        ];
        if picker::dock(&notes, &acts, &p.id)? == Some(0) {
            let result = cx
                .write_plugin(&p.id, action, false, Some(row))
                .unwrap_or_else(report)?;
            operation::return_if_needed(result == ExitCode::SUCCESS)?;
            return Ok(picker::Flow::Reload);
        }
        Ok(picker::Flow::Stay)
    };
    let ttl = t("codex_plugin.plugins_title");
    picker::browse_table(ttl, &cols, false, load, row_cells, open)?;
    if !had {
        picker::message(mkt_title, &[t("codex_plugin.no_matching_plugins").into()])?;
    }
    Ok(ExitCode::SUCCESS)
}
pub(crate) fn view(id: Option<&str>, scope: Option<&str>) -> Io {
    render(id, scope, Columns::Codex)
}

pub(super) fn list(scope: Option<&str>, columns: Columns) -> Io {
    render(None, scope, columns)
}

fn render(id: Option<&str>, scope: Option<&str>, columns: Columns) -> Io {
    if id.is_some_and(|v| !valid_id(v)) {
        return stop(t("codex_plugin.err.expect_name_at_market"));
    }
    let (inter, mkt_title) = (tty() && id.is_none(), t("codex_plugin.local_market_title"));
    let cx = match Codex::open(scope) {
        Ok(c) => c,
        Err(r) if inter => return picker::message(mkt_title, &[r]).map(|()| ExitCode::FAILURE),
        Err(r) => return stop(&format!("{mkt_title} · {r}")),
    };
    let col_keys = [
        "codex_plugin.col.plugin",
        "codex_plugin.col.version",
        "codex_plugin.col.state",
        "codex_plugin.col.market",
    ];
    if inter {
        return view_inter(&cx, col_keys.map(t), mkt_title);
    }
    let rows = match cx.rows(id) {
        Ok(r) => r,
        Err(r) => return stop(&format!("{mkt_title} · {r}")),
    };
    let format = cli::output_format();
    if id.is_some() && format != operation::OutputFormat::Text {
        let [row] = rows.as_slice() else {
            return stop(t("codex_plugin.err.expect_unique_id"));
        };
        let p = &row.plugin;
        let doc = serde_json::json!({
            "host":"codex", "id":p.id, "version":p.version, "installed":p.installed,
            "state":p.state(), "market":row.market.name, "market_root":market::root_of(&row.market),
            "source":disp(&p.source), "cache":disp(&cache_path(&cx, &row.market.name, &p.id))
        });
        return operation::emit_structured(&doc).map(|()| ExitCode::SUCCESS);
    }
    if id.is_none() && format != operation::OutputFormat::Text {
        if columns == Columns::WithHost {
            let keys = [
                "agent.col.host",
                "agent.col.plugin",
                "agent.col.scope",
                "agent.col.status",
            ];
            let cells: Vec<_> = rows
                .iter()
                .map(|row| {
                    vec![
                        "codex".into(),
                        row.plugin.id.clone(),
                        row.market.name.clone(),
                        row.plugin.state().into(),
                    ]
                })
                .collect();
            format.emit_keys(&keys, &cells)?;
        } else {
            let cells: Vec<_> = rows.iter().map(row_cells).collect();
            format.emit_keys(&col_keys, &cells)?;
        }
        return Ok(ExitCode::SUCCESS);
    }
    let hp = disp(&cx.home.path);
    if columns == Columns::Codex || !rows.is_empty() {
        dispatch::print(&tf1("codex_plugin.plugins_header", "path", &hp))?;
    }
    for row in &rows {
        let text = match columns {
            Columns::WithHost => format!(
                "codex · {} · {} · {}",
                row.plugin.id,
                row.market.name,
                row.plugin.state()
            ),
            Columns::Codex => facts(row, &cx),
        };
        dispatch::print(&text)?;
    }
    if id.is_some() && rows.len() != 1 {
        return stop(t("codex_plugin.err.expect_unique_id"));
    }
    Ok(ExitCode::SUCCESS)
}

pub(super) fn mutate(write: &cli::PluginWrite, action: Action) -> Io {
    if !valid_id(&write.id) {
        return stop_code(4, t("codex_plugin.err.expect_name_at_market"));
    }
    Codex::open(write.target.scope.as_deref())
        .map_err(invalid)
        .and_then(|cx| cx.write_plugin(&write.id, action, write.target.preview, None))
        .unwrap_or_else(report)
}

impl Codex {
    fn write_plugin(
        &self,
        id: &str,
        action: Action,
        preview: bool,
        pinned: Option<&Row>,
    ) -> CommandResult<Io> {
        let launch = self.program()?;
        let (_, market) =
            need(id.split_once('@'), "codex_plugin.err.expect_name_at_market").map_err(invalid)?;
        let source = || {
            let doc = read_cfg(&self.home.path)?;
            let m = doc.get("marketplaces")?.get(market)?;
            Some(canon_or(m.get("source")?.as_str()?.into()))
        };
        let selected_source = source();
        let before = self.by_id_strict(id, market)?;
        let changed = "codex_plugin.err.market_or_record_changed";
        let same_target =
            |row: &Row| row.market == before.market && row.plugin.source == before.plugin.source;
        ok_t(pinned.is_none_or(same_target), changed).map_err(invalid)?;
        ok_t(
            Action::for_plugin(&before.plugin) == action,
            "codex_plugin.err.state_action_mismatch",
        )
        .map_err(invalid)?;
        let cache = cache_path(self, market, id);
        let check_paths = || {
            self.check_home()?;
            dispatch::check_leaf(&self.home.path, &cache, true)?;
            ok_t(source() == selected_source, changed)
        };
        check_paths().map_err(invalid)?;
        let key = ObjectKey::new(MANAGER, id, &disp(&self.home.path));
        let args = ["plugin", action.verb(), id].map(str::to_owned);
        let impact = tf1("codex_plugin.impact", "facts", &facts(&before, self));
        let op = Operation::new(
            (action.title(), &key, &impact),
            (launch, &self.cwd, &args),
            (false, &["CODEX_HOME"]),
        )
        .with_action_id(i18n::t_en(action.locale_key()));
        let observe = || -> Res<Row> {
            let row = self.by_id_strict(id, market).map_err(|(_, e)| e)?;
            check_paths()?;
            Ok(row)
        };
        let read = || match observe() {
            Err(e) => ReadbackOutcome::Unverified(e),
            Ok(now) if !same_target(&now) => ReadbackOutcome::ConfirmedFailure {
                exit_code: 5,
                changed: true,
                facts: t("codex_plugin.err.market_or_source_invalid").into(),
            },
            Ok(now) => ReadbackOutcome::Verified {
                changed: now.plugin.installed != before.plugin.installed,
                facts: facts(&now, self),
            },
        };
        Ok(op.exec_outcome(preview, || ok_t(observe()? == before, changed), read))
    }
}
fn skill_root(plugin: &Plugin, source: &Path) -> Option<PathBuf> {
    let cfg = util::read_json(&plugin.source.join(".codex-plugin/plugin.json"), 1 << 20).ok()?;
    let root = plugin
        .source
        .join(jstr(&cfg, "skills")?)
        .canonicalize()
        .ok()?;
    (root.starts_with(&plugin.source) && root.starts_with(source)).then_some(root)
}
fn matches_member<'a>(
    roots: &BTreeMap<PathBuf, Vec<&'a Plugin>>,
    source: &Path,
    member: &str,
) -> Option<&'a Plugin> {
    let path = Path::new(member);
    let dir = if path.ends_with("SKILL.md") {
        path.parent()?
    } else {
        path
    };
    let mut selected = source.join(dir);
    if !selected.is_dir() {
        selected = source.join("skills").join(dir);
    }
    let name = selected.file_name()?;
    let actual = selected.canonicalize().ok()?;
    if !actual.starts_with(source) || !actual.join("SKILL.md").is_file() {
        return None;
    }
    let mut hits = actual.ancestors().filter_map(|root| {
        let plugins = roots.get(root)?;
        (root.join(name).canonicalize().ok()? == actual).then_some(plugins)
    });
    let [plugin] = hits.next()?.as_slice() else {
        return None;
    };
    hits.next().is_none().then_some(*plugin)
}
#[cfg(test)]
pub(crate) fn corresponds(plugin: &Plugin, source: &Path, member: &str) -> bool {
    let Some(root) = skill_root(plugin, source) else {
        return false;
    };
    matches_member(&BTreeMap::from([(root, vec![plugin])]), source, member).is_some()
}
pub(crate) fn hint(source: &Path, members: &[&str]) -> io::Result<()> {
    let has = source.join(".codex-plugin").is_dir()
        || source.join(".agents/plugins/marketplace.json").is_file();
    if !has {
        return Ok(());
    }
    let (Ok(cx), mut shown) = (Codex::open(None), BTreeSet::new()) else {
        return Ok(());
    };
    let (Ok(launch), Ok(rows)) = (&cx.launch, cx.rows(None)) else {
        return Ok(());
    };
    let mut roots = BTreeMap::new();
    for row in rows.iter().filter(|row| row.verified) {
        let p = &row.plugin;
        if let Some(root) = skill_root(p, source) {
            roots.entry(root).or_insert_with(Vec::new).push(p);
        }
    }
    if roots.is_empty() {
        return Ok(());
    }
    for m in members {
        if let Some(p) = matches_member(&roots, source, m)
            && p.installed_by_default
            && !p.installed
            && shown.insert(p.id.clone())
        {
            let home = util::shell_arg(&disp(&cx.home.path));
            let (id, prog) = (
                util::shell_arg(&p.id),
                util::shell_arg(&disp(&launch.program)),
            );
            let mo = format!("mo plugin install {id} --host codex --scope {home}");
            let nat = format!("CODEX_HOME={home} {prog} plugin add {id}");
            operation::suggestion(t("codex_plugin.hint.title"), None, &mo, &nat, || {
                dispatch::print(&tf1("codex_plugin.hint.next", "cmd", &mo))?;
                dispatch::print(&tf1("codex_plugin.hint.native", "cmd", &nat))
            })?;
        }
    }
    Ok(())
}
