//! Marketplace inventory, targeting rules and native commands for one Codex home.
use super::{Codex, Columns, CommandResult, Io, MANAGER, Res, invalid, read_cfg, report};
use crate::cli::{self, Context};
use crate::dispatch::{self, Operation};
use crate::i18n::{t, tf1, tf2};
use crate::object::ObjectKey;
use crate::terminal::operation::{stop, stop_code};
use crate::terminal::{operation, picker, presentation::tty};
use crate::util::{self, canon_or, disp, jarr, jstr, need, ok_t};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::{io, process::ExitCode};

#[derive(Clone, Copy)]
pub(super) enum Action<'a> {
    Add(&'a str),
    Refresh(&'a str),
    Remove(&'a str),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Market {
    pub(super) name: String,
    kind: String,
    source: Option<String>,
    pub(super) root: Option<PathBuf>,
}
impl Market {
    pub(super) fn new(name: &str, kind: &str, source: Option<&str>, root: Option<PathBuf>) -> Self {
        Self {
            name: name.into(),
            kind: kind.into(),
            source: source.map(str::to_owned),
            root,
        }
    }
}
pub(super) fn root_of(m: &Market) -> String {
    m.root
        .as_deref()
        .map_or_else(|| t("marketplace.unverified").into(), disp)
}
fn line(m: &Market) -> String {
    format!(
        "{} · {} · {}",
        m.name,
        m.source.as_deref().unwrap_or(&m.kind),
        root_of(m)
    )
}
pub(crate) use crate::skill::vercel::native_value as valid_source;
pub(crate) fn source_key(s: &str) -> String {
    util::source_key(s).unwrap_or_default()
}
impl Market {
    pub(super) fn is_local(&self) -> bool {
        dispatch::scalar(&self.name)
            && self.name != "remote-global"
            && matches!(self.kind.as_str(), "local" | "path")
            && self.root.as_ref().is_some_and(|p| p.is_dir())
    }

    fn check_action(&self, action: Action<'_>) -> Res {
        match self.kind.as_str() {
            "git" => Ok(()),
            "local" | "path" if !matches!(action, Action::Refresh(_)) => Ok(()),
            "local" | "path" => Err(t("codex_plugin.err.refresh_git_only").into()),
            _ => Err(t("codex_plugin.err.not_targetable_market").into()),
        }
    }
}

pub(super) fn local_markets_at(home: &Path) -> Vec<Market> {
    let cfg = read_cfg(home);
    let tbl = cfg.as_ref().and_then(|c| c.get("marketplaces")?.as_table());
    let checkout = |(name, val): (&String, &toml::Value)| {
        let src = val.get("source")?.as_str()?;
        let path = Path::new(src);
        if !path.is_absolute() {
            return None;
        }
        let d = path.canonicalize().ok()?;
        let ok = d.join(".agents/plugins/marketplace.json").is_file()
            || d.join(".codex-plugin/marketplace.json").is_file();
        ok.then(|| Market::new(name, "local", Some(src), Some(d)))
    };
    tbl.into_iter().flatten().filter_map(checkout).collect()
}
#[derive(Default)]
pub(super) struct Markets {
    pub(super) rows: Vec<Market>,
    pub(super) verified: bool,
}

impl Codex {
    pub(super) fn raw_markets(&self, strict: bool) -> Res<Markets> {
        let doc = self.query(&["plugin", "marketplace", "list", "--json"])?;
        let raw = jarr(&doc, "marketplaces");
        let mut out = Vec::new();
        let missing = "codex_plugin.err.market_missing_name";
        let rows = need(raw, "codex_plugin.err.markets_unverified")?;
        for r in rows {
            let Some(name) = jstr(r, "name") else {
                continue;
            };
            let src = &r["marketplaceSource"];
            let def = || t("codex_plugin.market.native_default");
            let kind = jstr(src, "sourceType").unwrap_or_else(def);
            let root = jstr(r, "root").map(|v| canon_or(v.into()));
            out.push(Market::new(name, kind, jstr(src, "source"), root));
        }
        let verified = rows.len() == out.len();
        if !verified {
            ok_t(!strict && !out.is_empty(), missing)?;
            let _ = operation::warning(&format!("codex · {}", t(missing)));
            let seen: BTreeSet<_> = out.iter().map(|m| m.name.clone()).collect();
            let local = local_markets_at(&self.home.path);
            out.extend(local.into_iter().filter(|m| !seen.contains(&m.name)));
        }
        Ok(Markets {
            rows: out,
            verified,
        })
    }
    pub(super) fn raw_markets_best_effort(&self) -> Res<Markets> {
        self.raw_markets(false).or_else(|e| {
            let local = local_markets_at(&self.home.path);
            if local.is_empty() {
                return Err(e);
            }
            let _ = operation::warning(&format!("codex · {e}"));
            Ok(Markets {
                rows: local,
                verified: false,
            })
        })
    }
}

pub(super) fn list(scope: Option<&str>, columns: Columns) -> Io {
    let cx = match Codex::open(scope) {
        Ok(cx) => cx,
        Err(err) => return stop_code(4, &err),
    };
    let markets = match cx.raw_markets_best_effort() {
        Ok(markets) => markets.rows,
        Err(err) => return stop_code(1, &err),
    };
    if cli::output_format() == operation::OutputFormat::Text {
        let mgr = if columns == Columns::WithHost && !tty() {
            "codex"
        } else {
            MANAGER
        };
        let title = tf2(
            "marketplace.list_title",
            "mgr",
            mgr,
            "scope",
            &disp(&cx.home.path),
        );
        if tty() {
            let mut lines: Vec<_> = markets.iter().map(line).collect();
            if lines.is_empty() {
                lines.push(t("marketplace.empty").into());
            }
            picker::message(&title, &lines)?;
        } else {
            dispatch::print(&title)?;
            for m in &markets {
                dispatch::print(&line(m))?;
            }
        }
    } else {
        let mut keys = vec![
            "marketplace.col.market",
            "marketplace.col.source",
            "marketplace.col.location",
        ];
        if columns == Columns::WithHost {
            keys.insert(0, "agent.col.host");
        }
        let rows: Vec<_> = markets
            .into_iter()
            .map(|m| {
                let root = root_of(&m);
                let mut row = vec![m.name, m.source.unwrap_or(m.kind), root];
                if columns == Columns::WithHost {
                    row.insert(0, "codex".into());
                }
                row
            })
            .collect();
        cli::output_format().emit_keys(&keys, &rows)?;
    }
    Ok(ExitCode::SUCCESS)
}

pub(crate) fn view(scope: Option<&str>) -> Io {
    list(scope, Columns::Codex)
}

pub(super) fn run(scope: Option<&str>, action: Action<'_>, preview: bool, ctx: Context<'_>) -> Io {
    match action {
        Action::Add(s) if !valid_source(s) => return stop(t("marketplace.err.expect_source")),
        Action::Refresh(n) | Action::Remove(n) if !dispatch::scalar(n) => {
            return stop(t("marketplace.err.expect_name"));
        }
        _ => {}
    }
    Codex::open(scope)
        .map_err(invalid)
        .and_then(|cx| cx.write_market(action, preview, ctx))
        .unwrap_or_else(report)
}

fn select(rows: Vec<Market>, act: Action<'_>, id: &str) -> CommandResult<Option<Market>> {
    let key = matches!(act, Action::Add(_)).then(|| source_key(id));
    let mut it = rows.into_iter().filter(|r| match &key {
        Some(k) => r.source.as_deref().is_some_and(|v| source_key(v) == *k),
        None => r.name == id,
    });
    let first = it.next();
    if it.next().is_some() {
        return Err((3, t("marketplace.err.record_not_unique").into()));
    }
    Ok(first)
}
fn remove_impact(cx: &Codex, mname: &str, mut imp: String) -> String {
    let affected = cx.market_installed_plugins(mname);
    let (plugins, warn) = affected.unwrap_or_else(|e| (Vec::new(), Some(e)));
    if !plugins.is_empty() {
        let m = tf1(
            "marketplace.remove_affected",
            "plugins",
            &plugins.join(", "),
        );
        imp = format!("{imp} · {m}");
    }
    if let Some(e) = warn {
        let m = tf1("marketplace.remove_affected_unverified", "err", &e);
        imp = format!("{imp} · {m}");
    }
    imp
}
impl Codex {
    fn write_market(&self, act: Action<'_>, preview: bool, ctx: Context<'_>) -> CommandResult<Io> {
        let launch = self.program()?;
        let mut local_pin: Option<(PathBuf, dispatch::Identity)> = None;
        let (title, verb, arg) = match act {
            Action::Add(s) => {
                let rel = s.starts_with("./") || s.starts_with("../") || matches!(s, "." | "..");
                let a = if Path::new(s).is_absolute() || rel {
                    let p = dispatch::cwd(ctx).map_err(invalid)?.path.join(s);
                    let ue = |e: io::Error| {
                        (
                            4,
                            tf1("marketplace.err.unreadable_path", "err", &e.to_string()),
                        )
                    };
                    let canon = p.canonicalize().map_err(ue)?;
                    local_pin = Some((p, dispatch::Identity::directory(&canon).map_err(invalid)?));
                    disp(&canon)
                } else {
                    s.into()
                };
                (t("marketplace.action.add"), "add", a)
            }
            Action::Refresh(x) => (t("marketplace.action.refresh"), "upgrade", x.into()),
            Action::Remove(x) => (t("marketplace.action.remove"), "remove", x.into()),
        };
        let args = ["plugin", "marketplace", verb, &arg].map(str::to_owned);
        let selected = || select(self.raw_markets(true).map_err(invalid)?.rows, act, &arg);
        let orig = selected()?;
        if !matches!(act, Action::Add(_)) {
            need(orig.as_ref(), "marketplace.err.not_found")
                .and_then(|m| m.check_action(act))
                .map_err(invalid)?;
        }
        let notes = t("codex_plugin.market.note");
        let mut impact = orig
            .as_ref()
            .map_or_else(|| notes.into(), |m| format!("{notes} · {}", line(m)));
        if matches!(act, Action::Remove(_)) {
            impact = remove_impact(self, &arg, impact);
        }
        let key = ObjectKey::new(MANAGER, &arg, &disp(&self.home.path));
        let op = Operation::new(
            (title, &key, &impact),
            (launch, &self.cwd, &args),
            (true, &["CODEX_HOME"]),
        );
        let observe = || -> Res<Option<Market>> {
            let record = selected().map_err(|(_, e)| e)?;
            self.check_home()?;
            Ok(record)
        };
        let read = || {
            let obs = observe()?;
            if let Some(m) = &obs {
                m.check_action(act)?;
            }
            ok_t(
                obs.is_some() || matches!(act, Action::Remove(_)),
                "marketplace.err.cannot_verify",
            )?;
            let msg = obs
                .as_ref()
                .map_or_else(|| t("marketplace.removed").into(), line);
            Ok((obs != orig, msg))
        };
        let check = || {
            ok_t(observe()? == orig, "marketplace.err.changed")?;
            if let Some((path, dir)) = &local_pin {
                ok_t(
                    path.canonicalize().ok().as_deref() == Some(dir.path.as_path()),
                    "marketplace.err.changed",
                )?;
                dir.check()?;
            }
            Ok(())
        };
        Ok(op.exec(preview, check, read))
    }
}
