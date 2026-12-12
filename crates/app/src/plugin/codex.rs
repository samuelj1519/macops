//! Codex plugin and marketplace adapter (local marketplaces + direct `~/.codex/config.toml` `[plugins.*]` reads).

use super::Context;
use super::claude::valid_id;
use super::market::{self, Action as MarketAction, Market as Mkt};
use crate::cli;
use crate::dispatch::{self, Identity, Operation};
use crate::i18n::{t, tf};
use crate::native_app::execution::{Launch, Workspace, environment};
use crate::terminal::picker::{self, ActionItem};
use crate::terminal::{operation, presentation::tty};
use crate::util::{self, canon_or, disp, jarr, jbool, jstr, ok_or};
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
    #[allow(
        dead_code,
        reason = "keeps workspace ownership alongside command launch"
    )]
    Workspace,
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
        if !self.1 {
            t("codex_plugin.state.installable")
        } else if self.2 {
            t("codex_plugin.state.enabled")
        } else {
            t("codex_plugin.state.disabled")
        }
    }
}
pub(crate) fn list_rows(scope: Option<&str>) -> Res<(PathBuf, Vec<Row>)> {
    let cx = Codex::open(scope)?;
    Ok((cx.0.path.clone(), cx.rows(None)?))
}
pub(crate) fn list_markets(scope: Option<&str>) -> Res<(PathBuf, Vec<Mkt>)> {
    let cx = Codex::open(scope)?;
    Ok((cx.0.path.clone(), cx.raw_markets()?))
}
pub(crate) fn marketplace(
    sc: Option<&str>,
    act: MarketAction<'_>,
    pv: bool,
    ctx: Context<'_>,
) -> Io {
    let run = || -> Res<Io> {
        let cx = Codex::open(sc)?;
        if matches!(act, MarketAction::List) {
            return Ok(market::list_markets(
                MANAGER,
                &cx.0.path,
                &cx.raw_markets()?,
            ));
        }
        let valid = |m: &Mkt| match m.kind.as_str() {
            "git" => Ok(()),
            "local" | "path" if !matches!(act, MarketAction::Refresh(_)) => Ok(()),
            "local" | "path" => Err(t("codex_plugin.err.refresh_git_only").into()),
            _ => Err(t("codex_plugin.err.not_targetable_market").into()),
        };
        let launch = cx.3.as_ref().map_err(Clone::clone)?;
        let tgt = (false, cx.0.path.as_path(), cx.2.as_path(), launch);
        let notes = t("codex_plugin.market.note");
        market::exec(tgt, act, pv, ctx, notes, || cx.raw_markets(), valid)
    };
    run().unwrap_or_else(|r| app::stop(&r))
}
impl Codex {
    fn open(selected: Option<&str>) -> Res<Self> {
        let fb = || dispatch::home().map_or_else(|_| PathBuf::new(), |h| h.path.join(".codex"));
        let env_h = || util::env_path("CODEX_HOME");
        let dir = selected
            .map(PathBuf::from)
            .or_else(env_h)
            .unwrap_or_else(fb);
        let home = Identity::directory(&dir)?;
        let scratch = Workspace::open()?;
        let cwd = scratch.scratch_dir("codex-cwd")?;
        let mut env = environment(&cwd)?;
        env.insert("CODEX_HOME".into(), home.path.as_os_str().to_owned());
        let launch =
            dispatch::executable("codex", &["shims"]).map(|prog| Launch::with_env(prog.path, env));
        Ok(Self(home, scratch, cwd, launch))
    }
    fn query(&self, args: &[&str]) -> Res<Value> {
        let launch = self.3.as_ref().map_err(Clone::clone)?;
        dispatch::path_chain(&self.0.path, &self.0.path.join("config.toml"))?;
        let cmd: Vec<_> = args.iter().map(|s| (*s).to_owned()).collect();
        let mut proc = launch.command(&self.2, &cmd);
        let err_s = |e: io::Error| tf("codex_plugin.err.query_spawn", &[("err", &e.to_string())]);
        let res = proc.stdin(Stdio::null()).output().map_err(err_s)?;
        let err = String::from_utf8_lossy(&res.stderr);
        let keep = |l: &&str| !l.trim().is_empty() && *l != PATH_ALIAS_NOTICE;
        let sig: Vec<_> = err.lines().filter(keep).collect();
        let clean = output::sanitize(&sig.join(" | "), false);
        let msg = format!("{} · {} · {clean}", args.join(" "), res.status);
        ok_or(res.status.success() && sig.is_empty(), &msg)?;
        let raw = String::from_utf8(res.stdout).map_err(|_| t("codex_plugin.err.non_utf8"))?;
        util::parse_json_strict(&raw).map_err(|_| t("codex_plugin.err.invalid_json").into())
    }
    fn raw_markets(&self) -> Res<Vec<Mkt>> {
        let doc = match self.query(&["plugin", "marketplace", "list", "--json"]) {
            Ok(d) => d,
            Err(e) => {
                let local = local_markets_at(&self.0.path);
                return if local.is_empty() { Err(e) } else { Ok(local) };
            }
        };
        let mut out = Vec::new();
        for r in
            jarr(&doc, "marketplaces").ok_or_else(|| t("codex_plugin.err.markets_unverified"))?
        {
            let s = r.get("marketplaceSource");
            let name = jstr(r, "name")
                .ok_or_else(|| t("codex_plugin.err.market_missing_name"))?
                .into();
            let kind = s
                .and_then(|x| jstr(x, "sourceType"))
                .unwrap_or_else(|| t("codex_plugin.market.native_default"))
                .into();
            let source = s.and_then(|x| jstr(x, "source")).map(str::to_owned);
            let root = jstr(r, "root").map(|v| canon_or(PathBuf::from(v)));
            out.push(Mkt {
                name,
                kind,
                source,
                root,
            });
        }
        Ok(out)
    }
    fn markets(&self) -> Res<Vec<(String, PathBuf)>> {
        let mut out = Vec::new();
        for m in self.raw_markets()? {
            let ok = dispatch::scalar(&m.name)
                && m.name != "remote-global"
                && matches!(m.kind.as_str(), "local" | "path");
            if let Some(root) = m.root.filter(|r| ok && r.is_dir()) {
                out.push((m.name, root));
            }
        }
        Ok(out)
    }
    fn plugins(&self, mname: &str) -> Res<Vec<Plugin>> {
        let args = [
            "plugin",
            "list",
            "--marketplace",
            mname,
            "--available",
            "--json",
        ];
        let doc = self.query(&args)?;
        let mut out = Vec::new();
        for key in ["installed", "available"] {
            for r in jarr(&doc, key).unwrap_or_default() {
                let id = jstr(r, "pluginId").ok_or_else(|| t("codex_plugin.err.missing_id"))?;
                let ok = valid_id(id)
                    && id.split_once('@').map(|(_, n)| n) == Some(mname)
                    && jstr(r, "marketplaceName") == Some(mname);
                ok_or(ok, t("codex_plugin.err.id_market_mismatch"))?;
                let is_l = |s: &&Value| jstr(s, "source") == Some("local");
                let src = r
                    .get("source")
                    .filter(is_l)
                    .ok_or_else(|| t("codex_plugin.err.non_local_source"))?;
                let p = Path::new(
                    jstr(src, "path")
                        .ok_or_else(|| t("codex_plugin.err.source_path_unverified"))?,
                );
                let source = p.canonicalize().map_err(|e| e.to_string())?;
                ok_or(source.is_dir(), t("codex_plugin.err.source_dir_missing"))?;
                let inst = jbool(r, "installed")
                    .ok_or_else(|| t("codex_plugin.err.installed_state_unverified"))?;
                let en = jbool(r, "enabled")
                    .ok_or_else(|| t("codex_plugin.err.enabled_state_unverified"))?;
                let ver = jstr(r, "version").map(str::to_owned);
                let def = jstr(r, "installPolicy") == Some("INSTALLED_BY_DEFAULT");
                out.push(Plugin(id.into(), inst, en, ver, source, def));
            }
        }
        Ok(out)
    }
    fn by_id(&self, id: &str) -> Res<Row> {
        let (_, m) = id
            .split_once('@')
            .filter(|_| valid_id(id))
            .ok_or_else(|| t("codex_plugin.err.expect_name_at_market"))?;
        let ms: Vec<_> = self
            .markets()?
            .into_iter()
            .filter(|(n, _)| n == m)
            .collect();
        let [mkt] = ms.as_slice() else {
            return Err(t("codex_plugin.err.market_missing_or_ambiguous").into());
        };
        let ps: Vec<_> = self
            .plugins(&mkt.0)?
            .into_iter()
            .filter(|r| r.0 == id)
            .collect();
        let [p] = ps.as_slice() else {
            return Err(t("codex_plugin.err.plugin_missing_or_ambiguous").into());
        };
        Ok((mkt.clone(), p.clone()))
    }
    fn configured_plugins(&self, seen: &BTreeSet<String>) -> Vec<Row> {
        let cfg_path = self.0.path.join("config.toml");
        if dispatch::path_chain(&self.0.path, &cfg_path).is_err() {
            return Vec::new();
        }
        let Ok(raw) = util::read_regular_limited(&cfg_path, 1 << 20) else {
            return Vec::new();
        };
        let Ok(doc) = toml::from_str::<toml::Value>(&raw) else {
            return Vec::new();
        };
        let Some(tbl) = doc.get("plugins").and_then(toml::Value::as_table) else {
            return Vec::new();
        };
        let mkts = doc.get("marketplaces").and_then(toml::Value::as_table);
        let mut out = Vec::new();
        for (id, val) in tbl {
            if seen.contains(id) || !valid_id(id) {
                continue;
            }
            let Some((leaf, mname)) = id.split_once('@') else {
                continue;
            };
            let enabled = val
                .get("enabled")
                .and_then(toml::Value::as_bool)
                .unwrap_or(false);
            let cache_base = self.0.path.join("plugins/cache").join(mname).join(leaf);
            let mut vers: Vec<String> = fs::read_dir(&cache_base)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| e.path().is_dir())
                .filter_map(|e| e.file_name().into_string().ok())
                .collect();
            vers.sort();
            let ver = vers.pop();
            let src_dir = ver
                .as_deref()
                .map_or_else(|| cache_base.clone(), |v| cache_base.join(v));
            let mkt_root = mkts
                .and_then(|m| m.get(mname))
                .and_then(|v| v.get("source"))
                .and_then(toml::Value::as_str)
                .map_or_else(
                    || self.0.path.join("plugins/cache").join(mname),
                    PathBuf::from,
                );
            out.push((
                (mname.to_owned(), mkt_root),
                Plugin(id.clone(), true, enabled, ver, src_dir, false),
            ));
        }
        out
    }
    fn rows(&self, id: Option<&str>) -> Res<Vec<Row>> {
        if let Some(id) = id {
            if let Ok(r) = self.by_id(id) {
                return Ok(vec![r]);
            }
            let cfg: Vec<Row> = self
                .configured_plugins(&BTreeSet::new())
                .into_iter()
                .filter(|(_, p)| p.0 == id)
                .collect();
            return if cfg.len() == 1 {
                Ok(cfg)
            } else {
                self.by_id(id).map(|r| vec![r])
            };
        }
        let (mut out, mut seen, mut err) = (Vec::new(), BTreeSet::new(), None);
        match self.markets() {
            Ok(ms) => {
                for m in ms {
                    match self.plugins(&m.0) {
                        Ok(ps) => {
                            for p in ps {
                                seen.insert(p.0.clone());
                                out.push((m.clone(), p));
                            }
                        }
                        Err(e) if err.is_none() => err = Some(e),
                        Err(_) => {}
                    }
                }
            }
            Err(e) => err = Some(e),
        }
        out.extend(self.configured_plugins(&seen));
        if out.is_empty()
            && let Some(e) = err
        {
            return Err(e);
        }
        Ok(out)
    }
}
fn local_markets_at(home: &Path) -> Vec<Mkt> {
    let raw = util::read_regular_limited(&home.join("config.toml"), 1 << 20).ok();
    let cfg = raw.and_then(|s| toml::from_str::<toml::Value>(&s).ok());
    let tbl = cfg.as_ref().and_then(|c| c.get("marketplaces")?.as_table());
    tbl.into_iter()
        .flatten()
        .filter_map(|(name, val)| {
            let s = val
                .get("source")?
                .as_str()
                .filter(|p| Path::new(p).is_absolute())?;
            let d = Path::new(s).canonicalize().ok()?;
            let ok = d.join(".agents/plugins/marketplace.json").is_file()
                || d.join(".codex-plugin/marketplace.json").is_file();
            ok.then(|| Mkt {
                name: name.clone(),
                kind: "local".into(),
                source: Some(s.into()),
                root: Some(d),
            })
        })
        .collect()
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
    tf(
        "codex_plugin.facts",
        &[
            ("id", &p.0),
            ("state", p.state()),
            ("market", &md),
            ("source", &pd),
            ("version", ver),
            ("cache", &cd),
        ],
    )
}
fn view_detail_json(cx: &Codex, rows: &[Row]) -> Io {
    let [((mn, mr), p)] = rows else {
        return app::stop(t("codex_plugin.err.expect_unique_id"));
    };
    let doc = serde_json::json!({"host":"codex","id":p.0,"version":p.3,"installed":p.1,"state":p.state(),"market":mn,"market_root":disp(mr),"source":disp(&p.4),"cache":disp(&cache_path(cx, mn, &p.0))});
    operation::emit_json(&doc).map(|()| ExitCode::SUCCESS)
}
pub(crate) fn view(id: Option<&str>, scope: Option<&str>, details: bool) -> Io {
    let inter = tty() && !details;
    let mkt_title = t("codex_plugin.local_market_title");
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
    let cols = col_keys.map(t);
    let cell = |((mn, _), p): &Row| {
        vec![
            p.0.clone(),
            p.3.clone().unwrap_or_else(|| "—".into()),
            p.state().into(),
            mn.clone(),
        ]
    };
    if inter {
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
        let open = |((mn, _), p): &Row| {
            let fs = [
                (cols[1], p.3.clone().unwrap_or_else(|| "—".into())),
                (cols[2], p.state().into()),
                (cols[3], mn.clone()),
                (t("codex_plugin.field.source"), disp(&p.4)),
            ];
            let act = if p.1 {
                ActionItem::new(t("codex_plugin.ui.remove"))
                    .key('d')
                    .danger()
            } else {
                ActionItem::new(t("codex_plugin.ui.install")).key('i')
            };
            let back = ActionItem::new(t("codex_plugin.ui.back"));
            if picker::dock(&picker::field_notes(&fs), &[act, back], &p.0)? == Some(0) {
                let ok = mutate(&p.0, &disp(&cx.0.path), p.1, false)? == ExitCode::SUCCESS;
                operation::return_if_needed(ok)?;
                return Ok(picker::Flow::Reload);
            }
            Ok(picker::Flow::Stay)
        };
        picker::browse_table(
            t("codex_plugin.plugins_title"),
            &cols,
            false,
            load,
            cell,
            open,
        )?;
        if !had {
            picker::message(mkt_title, &[t("codex_plugin.no_matching_plugins").into()])?;
            return Ok(ExitCode::from(u8::from(details)));
        }
        return Ok(ExitCode::SUCCESS);
    }
    let rows = match cx.rows(id) {
        Ok(r) => r,
        Err(r) => return app::stop(&format!("{mkt_title} · {r}")),
    };
    if !details {
        let cells: Vec<_> = rows.iter().map(cell).collect();
        if cli::output_format().emit_keys(&col_keys, &cells)? {
            return Ok(ExitCode::SUCCESS);
        }
    } else if cli::output_format() == operation::OutputFormat::Json {
        return view_detail_json(&cx, &rows);
    }
    dispatch::print(&tf(
        "codex_plugin.plugins_header",
        &[("path", &cx.0.path.display().to_string())],
    ))?;
    rows.iter()
        .try_for_each(|(m, p)| dispatch::print(&facts(m, p, &cx)))?;
    if details && rows.len() != 1 {
        app::stop(t("codex_plugin.err.expect_unique_id"))
    } else {
        Ok(ExitCode::SUCCESS)
    }
}
pub(crate) fn mutate(id: &str, scope: &str, remove: bool, pv: bool) -> Io {
    let run = || -> Res<Io> {
        let cx = Codex::open(Some(scope))?;
        let (mkt, before) = cx.by_id(id)?;
        ok_or(
            before.1 == remove,
            t("codex_plugin.err.state_action_mismatch"),
        )?;
        let leaf = id
            .split_once('@')
            .ok_or_else(|| t("codex_plugin.err.missing_market"))?
            .0;
        let cache = format!("plugins/cache/{}/{leaf}", mkt.0);
        let check_paths = || {
            dispatch::path_chain(&cx.0.path, &cx.0.path.join("config.toml"))?;
            dispatch::path_chain(&cx.0.path, &cx.0.path.join(&cache)).map(|_| ())
        };
        check_paths()?;
        let key = ObjectKey::new(MANAGER, id, scope);
        let verb = ["add", "remove"][usize::from(remove)];
        let args = ["plugin", verb, id].map(str::to_owned);
        let imp = tf(
            "codex_plugin.impact",
            &[("facts", &facts(&mkt, &before, &cx))],
        );
        let act = if remove {
            t("codex_plugin.action.remove")
        } else {
            t("codex_plugin.action.install")
        };
        let launch = cx.3.as_ref().map_err(Clone::clone)?;
        let head = (act, &key, imp.as_str());
        let op = Operation::new(head, (launch, &cx.2, &args), (false, &["CODEX_HOME"]));
        let read = || {
            let (now, obs) = cx.by_id(id)?;
            ok_or(
                mkt == now && obs.4 == before.4,
                t("codex_plugin.err.market_or_source_invalid"),
            )?;
            Ok((obs.1 != before.1, facts(&now, &obs, &cx)))
        };
        let check = || {
            check_paths()?;
            let same = cx.by_id(id)? == (mkt.clone(), before.clone());
            ok_or(same, t("codex_plugin.err.market_or_record_changed"))
        };
        Ok(op.exec(pv, check, read))
    };
    run().unwrap_or_else(|r| app::stop(&r))
}
pub(crate) fn corresponds(plugin: &Plugin, source: &Path, member: &str) -> bool {
    let Ok(cfg) = util::read_json(&plugin.4.join(".codex-plugin/plugin.json"), 1 << 20) else {
        return false;
    };
    let can = jstr(&cfg, "skills").and_then(|d| plugin.4.join(d).canonicalize().ok());
    let Some(root) = can.filter(|r| r.starts_with(&plugin.4) && r.starts_with(source)) else {
        return false;
    };
    let strip = |p: PathBuf| {
        if p.file_name().is_some_and(|n| n == "SKILL.md") {
            p.parent().unwrap_or(&p).into()
        } else {
            p
        }
    };
    let direct = strip(source.join(member));
    let sel = if direct.is_dir() {
        direct
    } else {
        strip(source.join("skills").join(member))
    };
    let Some(dest) = sel
        .file_name()
        .and_then(|n| root.join(n).canonicalize().ok())
    else {
        return false;
    };
    dest.starts_with(&root)
        && dest.join("SKILL.md").is_file()
        && sel.canonicalize().is_ok_and(|s| s == dest)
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
    let Ok(launch) = &cx.3 else {
        return Ok(());
    };
    let Ok(ms) = cx.markets() else {
        return Ok(());
    };
    let plugins: Vec<_> = ms
        .iter()
        .flat_map(|(n, _)| cx.plugins(n).unwrap_or_default())
        .collect();
    for m in members {
        let hits: Vec<_> = plugins
            .iter()
            .filter(|p| corresponds(p, source, m))
            .collect();
        let [p] = hits.as_slice() else { continue };
        if p.5 && !p.1 && shown.insert(p.0.clone()) {
            let (home, id) = (util::quote(&disp(&cx.0.path)), util::quote(&p.0));
            let prog = util::quote(&disp(&launch.program));
            let mo = format!("mo plugin install {id} --host codex --scope {home}");
            let nat = format!("CODEX_HOME={home} {prog} plugin add {id}");
            operation::suggestion(t("codex_plugin.hint.title"), None, &mo, &nat, || {
                dispatch::print(&tf("codex_plugin.hint.next", &[("cmd", &mo)]))?;
                dispatch::print(&tf("codex_plugin.hint.native", &[("cmd", &nat)]))
            })?;
        }
    }
    Ok(())
}
