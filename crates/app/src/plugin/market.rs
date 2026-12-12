//! Native marketplace registration, refresh, and removal for Claude Code and Codex.

use super::{CRes, Context, claude, codex};
use crate::cli::{self, PluginHost};
use crate::dispatch::{self, Operation};
use crate::i18n::{t, tf, tf1};
use crate::native_app::execution::Launch;
use crate::terminal::{picker, presentation::tty};
use crate::util::{self, disp, ok_or};
use crate::{app, object::ObjectKey};
use std::path::{Path, PathBuf};
use std::{io, process::ExitCode};

type Res<T = ()> = Result<T, String>;
type Io = io::Result<ExitCode>;
pub(crate) type Target<'a> = (bool, &'a Path, &'a Path, &'a Launch);
#[derive(Clone, Copy)]
pub(crate) enum Action<'a> {
    List,
    Add(&'a str),
    Refresh(&'a str),
    Remove(&'a str),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Market {
    pub(crate) name: String,
    pub(crate) kind: String,
    pub(crate) source: Option<String>,
    pub(crate) root: Option<PathBuf>,
}
impl Market {
    pub(crate) fn new(n: String, k: String, s: Option<String>, r: Option<PathBuf>) -> Self {
        Self {
            name: n,
            kind: k,
            source: s,
            root: r,
        }
    }
}
pub(crate) fn root_of(m: &Market) -> String {
    m.root
        .as_deref()
        .map_or_else(|| t("marketplace.unverified").into(), disp)
}
pub(crate) fn line(m: &Market) -> String {
    format!(
        "{} · {} · {}",
        m.name,
        m.source.as_deref().unwrap_or(&m.kind),
        root_of(m)
    )
}
pub(crate) fn valid_source(v: &str) -> bool {
    crate::skill::vercel::native_value(v)
}
pub(crate) fn source_key(s: &str) -> String {
    util::source_key(s).unwrap_or_default()
}
pub(crate) fn run(
    h: PluginHost,
    sc: Option<&str>,
    act: Action<'_>,
    pv: bool,
    ctx: Context<'_>,
) -> Io {
    match act {
        Action::Add(s) if !valid_source(s) => return app::stop(t("marketplace.err.expect_source")),
        Action::Refresh(n) | Action::Remove(n) if !dispatch::scalar(n) => {
            return app::stop(t("marketplace.err.expect_name"));
        }
        _ => {}
    }
    match h {
        PluginHost::Codex => codex::marketplace(sc, act, pv, ctx),
        PluginHost::Claude => match claude::config_dir(sc) {
            Ok(dir) => claude::marketplace(&dir, act, pv, ctx),
            Err(r) => app::stop(&r),
        },
    }
}
fn pick_c(rows: Vec<Market>, act: Action<'_>, id: &str) -> CRes<Option<Market>> {
    let mut it = rows.into_iter().filter(|r| match act {
        Action::Add(s) => r
            .source
            .as_deref()
            .is_some_and(|v| source_key(v) == source_key(s)),
        _ => r.name == id,
    });
    let first = it.next();
    if it.next().is_some() {
        return Err((3, t("marketplace.err.record_not_unique").into()));
    }
    Ok(first)
}
pub(crate) fn list_markets(mgr: &str, scope: &Path, rows: &[Market]) -> Io {
    let title = tf(
        "marketplace.list_title",
        &[("mgr", mgr), ("scope", &disp(scope))],
    );
    let ls: Vec<_> = rows.iter().map(line).collect();
    if tty() {
        let empty = [t("marketplace.empty").into()];
        picker::message(&title, if ls.is_empty() { &empty } else { &ls })?;
        return Ok(ExitCode::SUCCESS);
    }
    let one = |r: &Market| {
        vec![
            r.name.clone(),
            r.source.clone().unwrap_or_else(|| r.kind.clone()),
            root_of(r),
        ]
    };
    let cells: Vec<_> = rows.iter().map(one).collect();
    let cols = [
        "marketplace.col.market",
        "marketplace.col.source",
        "marketplace.col.location",
    ];
    if cli::output_format().emit_keys(&cols, &cells)? {
        return Ok(ExitCode::SUCCESS);
    }
    dispatch::print(&title)?;
    ls.iter().try_for_each(|l| dispatch::print(l))?;
    Ok(ExitCode::SUCCESS)
}
fn remove_impact(
    is_claude: bool,
    scope: &Path,
    ctx: Context<'_>,
    mname: &str,
    mut imp: String,
) -> String {
    let affected = if is_claude {
        let suf = format!("@{mname}");
        claude::list(scope, ctx).map(|(ps, _)| {
            (
                ps.into_iter()
                    .filter(|p| !p.candidate && p.id.ends_with(&suf))
                    .map(|p| p.id)
                    .collect(),
                None,
            )
        })
    } else {
        codex::market_installed_plugins(&disp(scope), mname)
    };
    let unv = |imp: &mut String, e: &str| {
        let m = tf1("marketplace.remove_affected_unverified", "err", e);
        *imp = format!("{imp} · {m}");
    };
    match affected {
        Ok((ps, warn)) => {
            if !ps.is_empty() {
                let m = tf1("marketplace.remove_affected", "plugins", &ps.join(", "));
                imp = format!("{imp} · {m}");
            }
            if let Some(e) = warn {
                unv(&mut imp, &e);
            }
        }
        Err(e) => unv(&mut imp, &e),
    }
    imp
}
pub(crate) fn exec(
    (is_claude, scope, cwd, launch): Target<'_>,
    act: Action<'_>,
    pv: bool,
    ctx: Context<'_>,
    notes: &str,
    inv: impl Fn() -> Res<Vec<Market>>,
    valid: impl Fn(&Market) -> Res,
) -> CRes<Io> {
    let e4 = |e: String| (4u8, e);
    let (mgr, rv, env) = [
        (codex::MANAGER, "upgrade", ["CODEX_HOME"]),
        (claude::MANAGER, "update", ["CLAUDE_CONFIG_DIR"]),
    ][usize::from(is_claude)];
    if matches!(act, Action::List) {
        return Ok(list_markets(mgr, scope, &inv().map_err(e4)?));
    }
    let mut local_pin: Option<(PathBuf, dispatch::Identity)> = None;
    let (title, verb, arg) = match act {
        Action::Add(s) => {
            let rel = s.starts_with("./") || s.starts_with("../") || matches!(s, "." | "..");
            let a = if Path::new(s).is_absolute() || rel {
                let p = dispatch::cwd(ctx.0, ctx.1).map_err(e4)?.path.join(s);
                let uerr = |e: io::Error| {
                    (
                        4,
                        tf1("marketplace.err.unreadable_path", "err", &e.to_string()),
                    )
                };
                let canon = p.canonicalize().map_err(uerr)?;
                local_pin = Some((p, dispatch::Identity::directory(&canon).map_err(e4)?));
                disp(&canon)
            } else {
                s.into()
            };
            (t("marketplace.action.add"), "add", a)
        }
        Action::Refresh(x) => (t("marketplace.action.refresh"), rv, x.into()),
        Action::Remove(x) => (t("marketplace.action.remove"), "remove", x.into()),
        Action::List => ("", "", String::new()),
    };
    let mut args = ["plugin", "marketplace", verb, &arg]
        .map(str::to_owned)
        .to_vec();
    if is_claude && matches!(act, Action::Add(_) | Action::Remove(_)) {
        args.extend(["--scope".into(), "user".into()]);
    }
    let act = matches!(act, Action::Add(_))
        .then(|| Action::Add(&args[3]))
        .unwrap_or(act);
    let (id, orig) = (&args[3], pick_c(inv().map_err(e4)?, act, &args[3])?);
    if !matches!(act, Action::Add(_)) {
        valid(util::need(orig.as_ref(), "marketplace.err.not_found").map_err(e4)?).map_err(e4)?;
    }
    let mut imp = orig
        .as_ref()
        .map_or_else(|| notes.into(), |m| format!("{notes} · {}", line(m)));
    if matches!(act, Action::Remove(_)) {
        let mn = orig.as_ref().map_or(id.as_str(), |m| m.name.as_str());
        imp = remove_impact(is_claude, scope, ctx, mn, imp);
    }
    let key = ObjectKey::new(mgr, id, &disp(scope));
    let op = Operation::new((title, &key, &imp), (launch, cwd, &args), (true, &env));
    let read = || {
        let obs = pick_c(inv()?, act, id).map_err(|(_, e)| e)?;
        obs.as_ref().map_or(Ok(()), &valid)?;
        let ok = obs.is_some() || matches!(act, Action::Remove(_));
        util::ok_t(ok, "marketplace.err.cannot_verify")?;
        let msg = obs
            .as_ref()
            .map_or_else(|| t("marketplace.removed").into(), line);
        Ok((obs != orig, msg))
    };
    let chk = || {
        if let Some((orig_p, dir_id)) = &local_pin {
            let same_p = orig_p.canonicalize().ok().as_deref() == Some(dir_id.path.as_path());
            ok_or(same_p, t("marketplace.err.changed"))?;
            dir_id.check()?;
        }
        let cur = pick_c(inv()?, act, id).map_err(|(_, e)| e)?;
        ok_or(cur == orig, t("marketplace.err.changed"))
    };
    Ok(op.exec(pv, chk, read))
}
