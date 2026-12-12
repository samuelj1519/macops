//! Codex plugin and marketplace adapter (local marketplaces + direct `~/.codex/config.toml` `[plugins.*]` reads).
use super::claude::valid_id;
use super::market::{self, Action as MarketAction, Market as Mkt};
use super::{CRes, Context, e4, stop_write, t4};
use crate::cli;
use crate::dispatch::{self, Identity, Operation};
use crate::i18n::{t, tf, tf1};
use crate::native_app::execution::{Launch, Workspace, environment};
use crate::terminal::picker::{self, ActionItem};
use crate::terminal::{operation, presentation::tty};
use crate::util::{self, canon_or, disp, jarr, jbool, jstr, need, ok_or, ok_t};
use crate::{app, object::ObjectKey, output};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{ExitCode, Stdio};
use std::{collections::BTreeSet, fs, io};
const PATH_ALIAS_NOTICE: &str = "WARNING: proceeding, even though we could not create PATH aliases: Operation not permitted (os error 1)";
pub(crate) const MANAGER: &str = "codex-plugin";
type Res<T = ()> = Result<T, String>;
type Io = io::Result<ExitCode>;
pub(crate) type Row = ((String, PathBuf), Plugin);
struct Codex(
    Identity,
    #[allow(dead_code, reason = "keeps workspace lifetime")] Workspace,
    PathBuf,
    Result<Launch, String>,
);
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Plugin(
    pub(crate) String,
    pub(crate) bool,
    pub(crate) bool,
    pub(crate) Option<String>,
    pub(crate) PathBuf,
    pub(crate) bool,
);
impl Plugin {
    pub(crate) fn state(&self) -> &'static str {
        let on = crate::i18n::pick(
            self.2,
            "codex_plugin.state.disabled",
            "codex_plugin.state.enabled",
        );
        [t("codex_plugin.state.installable"), on][usize::from(self.1)]
    }
}
pub(crate) fn market_installed_plugins(sc: &str, mn: &str) -> Res<(Vec<String>, Option<String>)> {
    let cx = Codex::open(Some(sc))?;
    cx.plugins(mn)
        .map(|ps| (ps.into_iter().filter(|p| p.1).map(|p| p.0).collect(), None))
        .or_else(|e| {
            let cs = cx.configured_plugins(&BTreeSet::new());
            let hit = |((m, _), p): Row| (p.1 && m == mn).then_some(p.0);
            let cfg: Vec<_> = cs.into_iter().filter_map(hit).collect();
            if cfg.is_empty() {
                Err(e)
            } else {
                Ok((cfg, Some(e)))
            }
        })
}
pub(crate) fn list_rows(scope: Option<&str>) -> Res<(PathBuf, Vec<Row>)> {
    let cx = Codex::open(scope)?;
    Ok((cx.0.path.clone(), cx.rows(None)?))
}
pub(crate) fn list_markets(scope: Option<&str>) -> Res<(PathBuf, Vec<Mkt>)> {
    let cx = Codex::open(scope)?;
    Ok((cx.0.path.clone(), cx.raw_markets_best_effort()?))
}
pub(crate) fn marketplace(
    sc: Option<&str>,
    act: MarketAction<'_>,
    pv: bool,
    ctx: Context<'_>,
) -> Io {
    let run = || -> CRes<Io> {
        let cx = Codex::open(sc).map_err(e4)?;
        if matches!(act, MarketAction::List) {
            let ms = cx.raw_markets_best_effort().map_err(|e| (1, e))?;
            return Ok(market::list_markets(MANAGER, &cx.0.path, &ms));
        }
        let valid = |m: &Mkt| match m.kind.as_str() {
            "git" => Ok(()),
            "local" | "path" if !matches!(act, MarketAction::Refresh(_)) => Ok(()),
            "local" | "path" => Err(t("codex_plugin.err.refresh_git_only").into()),
            _ => Err(t("codex_plugin.err.not_targetable_market").into()),
        };
        let launch = cx.3.as_ref().map_err(|e| (6, e.clone()))?;
        let tgt = (false, cx.0.path.as_path(), cx.2.as_path(), launch);
        let notes = t("codex_plugin.market.note");
        market::exec(tgt, act, pv, ctx, notes, || cx.raw_markets_strict(), valid)
    };
    run().unwrap_or_else(|e| stop_write(None, e))
}
impl Codex {
    fn open(selected: Option<&str>) -> Res<Self> {
        let dir = match selected {
            Some(s) => PathBuf::from(s),
            None => match std::env::var("CODEX_HOME") {
                Ok(s) => PathBuf::from(s),
                Err(std::env::VarError::NotPresent) => dispatch::home()?.path.join(".codex"),
                Err(_) => return Err(t("agent.err.codex_home_invalid").into()),
            },
        };
        let (home, scratch) = (Identity::directory(&dir)?, Workspace::open()?);
        let cwd = scratch.scratch_dir("codex-cwd")?;
        let mut env = environment(&cwd)?;
        env.insert("CODEX_HOME".into(), home.path.as_os_str().to_owned());
        let launch =
            dispatch::executable("codex", &["shims"]).map(|p| Launch::with_env(p.path, env));
        Ok(Self(home, scratch, cwd, launch))
    }
    fn query(&self, args: &[&str]) -> Res<Value> {
        let launch = self.3.as_ref().map_err(Clone::clone)?;
        dispatch::check_leaf(&self.0.path, &self.0.path.join("config.toml"), false)?;
        let cmd: Vec<_> = args.iter().map(|s| (*s).to_owned()).collect();
        let sp_e = |e: io::Error| tf1("codex_plugin.err.query_spawn", "err", &e.to_string());
        let res = launch
            .command(&self.2, &cmd)
            .stdin(Stdio::null())
            .output()
            .map_err(sp_e)?;
        let err = String::from_utf8_lossy(&res.stderr);
        let keep = |l: &&str| !l.trim().is_empty() && *l != PATH_ALIAS_NOTICE;
        let sig: Vec<_> = err.lines().filter(keep).collect();
        let clean = output::sanitize(&sig.join(" | "), false);
        let msg = format!("{} · {} · {clean}", args.join(" "), res.status);
        ok_or(res.status.success() && sig.is_empty(), &msg)?;
        let raw = String::from_utf8(res.stdout).map_err(|_| t("codex_plugin.err.non_utf8"))?;
        util::parse_json_strict(&raw).map_err(|_| t("codex_plugin.err.invalid_json").into())
    }
    fn raw_markets_strict(&self) -> Res<Vec<Mkt>> {
        let doc = self.query(&["plugin", "marketplace", "list", "--json"])?;
        let ms = need(
            jarr(&doc, "marketplaces"),
            "codex_plugin.err.markets_unverified",
        )?;
        let mut out = Vec::new();
        for r in ms {
            let s = r.get("marketplaceSource");
            let name = need(jstr(r, "name"), "codex_plugin.err.market_missing_name")?.into();
            let def = || t("codex_plugin.market.native_default");
            let kind = s
                .and_then(|x| jstr(x, "sourceType"))
                .unwrap_or_else(def)
                .into();
            let source = s.and_then(|x| jstr(x, "source")).map(str::to_owned);
            let root = jstr(r, "root").map(|v| canon_or(PathBuf::from(v)));
            out.push(Mkt::new(name, kind, source, root));
        }
        Ok(out)
    }
    fn raw_markets_best_effort(&self) -> Res<Vec<Mkt>> {
        self.raw_markets_strict().or_else(|e| {
            let local = local_markets_at(&self.0.path);
            if local.is_empty() {
                return Err(e);
            }
            let _ = operation::warning(&format!("codex · {e}"));
            Ok(local)
        })
    }
    fn plugins(&self, mname: &str) -> Res<Vec<Plugin>> {
        let doc = self.query(&[
            "plugin",
            "list",
            "--marketplace",
            mname,
            "--available",
            "--json",
        ])?;
        let ok_d = doc.is_object() && doc.get("installed").is_some();
        ok_t(ok_d, "codex_plugin.err.installed_state_unverified")?;
        let mut out = Vec::new();
        for key in ["installed", "available"] {
            let Some(raw) = doc.get(key) else { continue };
            for r in need(raw.as_array(), "codex_plugin.err.invalid_json")? {
                let id = need(jstr(r, "pluginId"), "codex_plugin.err.missing_id")?;
                let ok = valid_id(id)
                    && id.split_once('@').map(|(_, n)| n) == Some(mname)
                    && jstr(r, "marketplaceName") == Some(mname);
                ok_t(ok, "codex_plugin.err.id_market_mismatch")?;
                let src = r
                    .get("source")
                    .filter(|s| jstr(s, "source") == Some("local"));
                let src = need(src, "codex_plugin.err.non_local_source")?;
                let p = need(jstr(src, "path"), "codex_plugin.err.source_path_unverified")?;
                let source = Path::new(p).canonicalize().map_err(|e| e.to_string())?;
                ok_t(source.is_dir(), "codex_plugin.err.source_dir_missing")?;
                let inst = need(
                    jbool(r, "installed"),
                    "codex_plugin.err.installed_state_unverified",
                )?;
                let en = need(
                    jbool(r, "enabled"),
                    "codex_plugin.err.enabled_state_unverified",
                )?;
                let ver = jstr(r, "version").map(str::to_owned);
                let def = jstr(r, "installPolicy") == Some("INSTALLED_BY_DEFAULT");
                out.push(Plugin(id.into(), inst, en, ver, source, def));
            }
        }
        Ok(out)
    }
    fn by_id_strict(&self, id: &str) -> CRes<Row> {
        let split = id.split_once('@').filter(|_| valid_id(id));
        let (_, m) = need(split, "codex_plugin.err.expect_name_at_market").map_err(e4)?;
        let all = self.raw_markets_strict().map_err(e4)?;
        let raw_m = one_of_c(
            all.into_iter().filter(|x| x.name == m),
            "codex_plugin.err.market_missing_or_ambiguous",
        )?;
        let root = local_root(raw_m.root, &raw_m.name, &raw_m.kind)
            .ok_or_else(|| t4("codex_plugin.err.not_targetable_market"))?;
        let mkt = (raw_m.name, root);
        let ps = self.plugins(&mkt.0).map_err(e4)?;
        let p = one_of_c(
            ps.into_iter().filter(|r| r.0 == id),
            "codex_plugin.err.plugin_missing_or_ambiguous",
        )?;
        Ok((mkt, p))
    }
    fn configured_plugins(&self, seen: &BTreeSet<String>) -> Vec<Row> {
        let doc = read_cfg(&self.0.path);
        let Some(tbl) = doc.as_ref().and_then(|d| d.get("plugins")?.as_table()) else {
            return Vec::new();
        };
        let mkts = doc.as_ref().and_then(|d| d.get("marketplaces")?.as_table());
        let mut out = Vec::new();
        for (id, val) in tbl {
            let ok_id = !seen.contains(id) && valid_id(id);
            let Some((leaf, mn)) = id.split_once('@').filter(|_| ok_id) else {
                continue;
            };
            let en = val
                .get("enabled")
                .and_then(toml::Value::as_bool)
                .unwrap_or(false);
            let base = self.0.path.join("plugins/cache").join(mn).join(leaf);
            let rd = fs::read_dir(&base).into_iter().flatten().flatten();
            let dirs = rd.filter(|e| e.path().is_dir());
            let ver = dirs.filter_map(|e| e.file_name().into_string().ok()).max();
            let src = ver.as_ref().map(|v| base.join(v)).unwrap_or(base);
            let msrc = mkts.and_then(|m| m.get(mn)?.get("source")?.as_str());
            let root =
                msrc.map_or_else(|| self.0.path.join("plugins/cache").join(mn), PathBuf::from);
            out.push((
                (mn.to_owned(), root),
                Plugin(id.clone(), true, en, ver, src, false),
            ));
        }
        out
    }
    fn rows(&self, id: Option<&str>) -> Res<Vec<Row>> {
        if id.is_some_and(|v| !valid_id(v)) {
            return Err(t("codex_plugin.err.expect_name_at_market").into());
        }
        let want = id.and_then(|s| s.split_once('@')).map(|(_, m)| m);
        let (mut out, mut seen, mut errs) = (Vec::new(), BTreeSet::new(), Vec::new());
        let mut ms = self.raw_markets_best_effort().unwrap_or_else(|e| {
            errs.push(e);
            Vec::new()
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
                ambiguous.insert(name);
                continue;
            }
            let Some(root) = local_root(m.root.clone(), name, &m.kind) else {
                continue;
            };
            match self.plugins(name) {
                Err(e) => errs.push(format!("{name} · {e}")),
                Ok(ps) => {
                    for p in ps {
                        seen.insert(p.0.clone());
                        out.push(((name.clone(), root.clone()), p));
                    }
                }
            }
        }
        out.extend(self.configured_plugins(&seen));
        out.retain(|((m, _), p)| !ambiguous.contains(m) && id.is_none_or(|w| p.0 == w));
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
fn local_root(root: Option<PathBuf>, name: &str, kind: &str) -> Option<PathBuf> {
    let ok = dispatch::scalar(name) && name != "remote-global" && matches!(kind, "local" | "path");
    root.filter(|r| ok && r.is_dir())
}
fn one_of_c<T>(mut it: impl Iterator<Item = T>, key: &'static str) -> CRes<T> {
    match (it.next(), it.next()) {
        (Some(v), None) => Ok(v),
        (Some(_), Some(_)) => Err((3, t(key).into())),
        (None, _) => Err((4, t(key).into())),
    }
}
fn read_cfg(home: &Path) -> Option<toml::Value> {
    let cfg = home.join("config.toml");
    dispatch::path_chain(home, &cfg).ok()?;
    let raw = util::read_regular_limited(&cfg, 1 << 20).ok()?;
    toml::from_str::<toml::Value>(&raw).ok()
}
fn local_markets_at(home: &Path) -> Vec<Mkt> {
    let cfg = read_cfg(home);
    let tbl = cfg.as_ref().and_then(|c| c.get("marketplaces")?.as_table());
    let mut out = Vec::new();
    for (name, val) in tbl.into_iter().flatten() {
        let Some(s) = val.get("source").and_then(toml::Value::as_str) else {
            continue;
        };
        let Ok(d) = Path::new(s).canonicalize() else {
            continue;
        };
        let ok = Path::new(s).is_absolute()
            && (d.join(".agents/plugins/marketplace.json").is_file()
                || d.join(".codex-plugin/marketplace.json").is_file());
        if ok {
            out.push(Mkt::new(
                name.clone(),
                "local".into(),
                Some(s.into()),
                Some(d),
            ));
        }
    }
    out
}
#[cfg(test)]
pub(crate) fn local_checkouts(home: &Path) -> Vec<PathBuf> {
    local_markets_at(home)
        .into_iter()
        .filter_map(|m| m.root)
        .collect()
}
fn cache_path(cx: &Codex, mn: &str, id: &str) -> PathBuf {
    let leaf = id.split_once('@').map_or("", |(n, _)| n);
    cx.0.path.join("plugins/cache").join(mn).join(leaf)
}
fn facts((mn, mr): &(String, PathBuf), p: &Plugin, cx: &Codex) -> String {
    let ver =
        p.3.as_deref()
            .unwrap_or_else(|| t("codex_plugin.unverified"));
    let (md, pd, cd) = (disp(mr), disp(&p.4), disp(&cache_path(cx, mn, &p.0)));
    let vs = [
        ("id", p.0.as_str()),
        ("state", p.state()),
        ("market", &md),
        ("source", &pd),
        ("version", ver),
        ("cache", &cd),
    ];
    tf("codex_plugin.facts", &vs)
}
fn row_cells(((mn, _), p): &Row) -> Vec<String> {
    let ver = p.3.clone().unwrap_or_else(|| "—".into());
    vec![p.0.clone(), ver, p.state().into(), mn.clone()]
}
fn view_inter(cx: &Codex, id: Option<&str>, cols: [&str; 4], mkt_title: &str) -> Io {
    let mut had = false;
    let load = || match cx.rows(id) {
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
    let open = |row @ ((mn, _), p): &Row| {
        let ver = p.3.clone().unwrap_or_else(|| "—".into());
        let fs = [
            (cols[1], ver),
            (cols[2], p.state().into()),
            (cols[3], mn.clone()),
            (t("codex_plugin.field.source"), disp(&p.4)),
        ];
        let (home, qid) = (disp(&cx.0.path), util::shell_arg(&p.0));
        let (qh, verb) = (util::shell_arg(&home), ["add", "remove"][usize::from(p.1)]);
        let cmd = format!("CODEX_HOME={qh} codex plugin {verb} {qid}");
        let lbl = [t("codex_plugin.ui.install"), t("codex_plugin.ui.remove")][usize::from(p.1)];
        let act = ActionItem::new(lbl)
            .key(['i', 'd'][usize::from(p.1)])
            .preview(cmd);
        let acts = [
            if p.1 { act.danger() } else { act },
            ActionItem::new(t("codex_plugin.ui.back")),
        ];
        if picker::dock(&picker::field_notes(&fs), &acts, &p.0)? == Some(0) {
            let ok =
                mutate(&p.0, Some(&home), p.1, false, Some((&cx.0, row)))? == ExitCode::SUCCESS;
            operation::return_if_needed(ok)?;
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
pub(crate) fn view(id: Option<&str>, scope: Option<&str>, details: bool) -> Io {
    let (inter, mkt_title) = (tty() && !details, t("codex_plugin.local_market_title"));
    let cx = match Codex::open(scope) {
        Ok(c) => c,
        Err(r) if inter => return picker::message(mkt_title, &[r]).map(|()| ExitCode::FAILURE),
        Err(r) => return app::stop(&format!("{mkt_title} · {r}")),
    };
    let col_keys = [
        "codex_plugin.col.plugin",
        "codex_plugin.col.version",
        "codex_plugin.col.state",
        "codex_plugin.col.market",
    ];
    if inter {
        return view_inter(&cx, id, col_keys.map(t), mkt_title);
    }
    let rows = match cx.rows(id) {
        Ok(r) => r,
        Err(r) => return app::stop(&format!("{mkt_title} · {r}")),
    };
    if !details {
        let cells: Vec<_> = rows.iter().map(row_cells).collect();
        if cli::output_format().emit_keys(&col_keys, &cells)? {
            return Ok(ExitCode::SUCCESS);
        }
    } else if cli::output_format() == operation::OutputFormat::Json {
        let [((mn, mr), p)] = rows.as_slice() else {
            return app::stop(t("codex_plugin.err.expect_unique_id"));
        };
        let doc = serde_json::json!({"host":"codex","id":p.0,"version":p.3,"installed":p.1,"state":p.state(),"market":mn,"market_root":disp(mr),"source":disp(&p.4),"cache":disp(&cache_path(&cx, mn, &p.0))});
        return operation::emit_json(&doc).map(|()| ExitCode::SUCCESS);
    }
    let hp = disp(&cx.0.path);
    dispatch::print(&tf1("codex_plugin.plugins_header", "path", &hp))?;
    rows.iter()
        .try_for_each(|(m, p)| dispatch::print(&facts(m, p, &cx)))?;
    if details && rows.len() != 1 {
        return app::stop(t("codex_plugin.err.expect_unique_id"));
    }
    Ok(ExitCode::SUCCESS)
}
pub(crate) fn mutate(
    id: &str,
    scope: Option<&str>,
    remove: bool,
    pv: bool,
    pinned: Option<(&Identity, &Row)>,
) -> Io {
    let run = || -> CRes<Io> {
        let cx = Codex::open(scope).map_err(e4)?;
        let launch = cx.3.as_ref().map_err(|e| (6, e.clone()))?;

        let (leaf, market) =
            need(id.split_once('@'), "codex_plugin.err.missing_market").map_err(e4)?;
        let source = || {
            let doc = read_cfg(&cx.0.path)?;
            let m = doc.get("marketplaces")?.get(market)?;
            Some(canon_or(m.get("source")?.as_str()?.into()))
        };
        let selected_source = source();
        let (mkt, before) = cx.by_id_strict(id)?;
        let changed = "codex_plugin.err.market_or_record_changed";
        if let Some((home, (selected, p))) = pinned {
            let same = *home == cx.0 && *selected == mkt && p.4 == before.4;
            ok_t(same, changed).map_err(e4)?;
        }
        ok_t(before.1 == remove, "codex_plugin.err.state_action_mismatch").map_err(e4)?;
        let cache = cx.0.path.join("plugins/cache").join(market).join(leaf);
        let check_paths = || {
            cx.0.check()?;
            dispatch::check_leaf(&cx.0.path, &cx.0.path.join("config.toml"), false)?;
            dispatch::check_leaf(&cx.0.path, &cache, true)?;
            ok_t(source() == selected_source, changed)
        };
        check_paths().map_err(e4)?;
        let key = ObjectKey::new(MANAGER, id, &disp(&cx.0.path));
        let args = ["plugin", ["add", "remove"][usize::from(remove)], id].map(str::to_owned);
        let imp = tf1("codex_plugin.impact", "facts", &facts(&mkt, &before, &cx));
        let act = crate::i18n::pick(
            remove,
            "codex_plugin.action.install",
            "codex_plugin.action.remove",
        );
        let op = Operation::new(
            (act, &key, &imp),
            (launch, &cx.2, &args),
            (false, &["CODEX_HOME"]),
        );
        let read = || {
            let (now, obs) = cx.by_id_strict(id).map_err(|(_, e)| e)?;
            check_paths()?;
            ok_t(
                mkt == now && obs.4 == before.4,
                "codex_plugin.err.market_or_source_invalid",
            )?;
            Ok((obs.1 != before.1, facts(&now, &obs, &cx)))
        };
        let check = || {
            let (now, p) = cx.by_id_strict(id).map_err(|(_, e)| e)?;
            check_paths()?;
            ok_t(now == mkt && p == before, changed)
        };
        Ok(op.exec(pv, check, read))
    };
    run().unwrap_or_else(|e| stop_write(None, e))
}
pub(crate) fn corresponds(plugin: &Plugin, source: &Path, member: &str) -> bool {
    let Ok(cfg) = util::read_json(&plugin.4.join(".codex-plugin/plugin.json"), 1 << 20) else {
        return false;
    };
    let can = jstr(&cfg, "skills").and_then(|d| plugin.4.join(d).canonicalize().ok());
    let Some(root) = can.filter(|r| r.starts_with(&plugin.4) && r.starts_with(source)) else {
        return false;
    };
    let strip = |mut p: PathBuf| {
        if p.file_name().is_some_and(|n| n == "SKILL.md") {
            p.pop();
        }
        p
    };
    let mut sel = strip(source.join(member));
    if !sel.is_dir() {
        sel = strip(source.join("skills").join(member));
    }
    let dest = sel
        .file_name()
        .and_then(|n| root.join(n).canonicalize().ok());
    dest.is_some_and(|d| {
        d.starts_with(&root)
            && d.join("SKILL.md").is_file()
            && sel.canonicalize().is_ok_and(|s| s == d)
    })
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
    let (Ok(launch), Ok(rows)) = (&cx.3, cx.rows(None)) else {
        return Ok(());
    };
    for m in members {
        let hits: Vec<_> = rows
            .iter()
            .map(|(_, p)| p)
            .filter(|p| corresponds(p, source, m))
            .collect();
        if let [p] = hits.as_slice()
            && p.5
            && !p.1
            && shown.insert(p.0.clone())
        {
            let home = util::shell_arg(&disp(&cx.0.path));
            let (id, prog) = (
                util::shell_arg(&p.0),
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
