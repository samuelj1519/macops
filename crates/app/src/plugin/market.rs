//! Native marketplace registration, refresh, and removal for Claude Code and Codex.

use super::{Context, claude, codex};
use crate::cli::{self, PluginHost};
use crate::dispatch::{self, Operation};
use crate::i18n::{t, tf};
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
fn pick(rows: Vec<Market>, act: Action<'_>, id: &str) -> Res<Option<Market>> {
    let mut it = rows.into_iter().filter(|r| match act {
        Action::Add(s) => r
            .source
            .as_deref()
            .is_some_and(|v| source_key(v) == source_key(s)),
        _ => r.name == id,
    });
    let first = it.next();
    ok_or(it.next().is_none(), t("marketplace.err.record_not_unique"))?;
    Ok(first)
}
pub(crate) fn list_markets(mgr: &str, scope: &Path, rows: &[Market]) -> Io {
    let sc_disp = scope.display().to_string();
    let title = tf(
        "marketplace.list_title",
        &[("mgr", mgr), ("scope", &sc_disp)],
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
pub(crate) fn exec(
    (is_claude, scope, cwd, launch): Target<'_>,
    act: Action<'_>,
    pv: bool,
    ctx: Context<'_>,
    notes: &str,
    inv: impl Fn() -> Res<Vec<Market>>,
    valid: impl Fn(&Market) -> Res,
) -> Res<Io> {
    let (mgr, rv, env) = [
        (codex::MANAGER, "upgrade", ["CODEX_HOME"]),
        (claude::MANAGER, "update", ["CLAUDE_CONFIG_DIR"]),
    ][usize::from(is_claude)];
    if matches!(act, Action::List) {
        let rows = inv()?;
        return Ok(list_markets(mgr, scope, &rows));
    }
    let (title, verb, arg) = match act {
        Action::Add(s) => {
            let rel = s.starts_with("./") || s.starts_with("../") || matches!(s, "." | "..");
            let a = if Path::new(s).is_absolute() || rel {
                let p = dispatch::cwd(ctx.0, ctx.1)?.path.join(s);
                let canon = p.canonicalize().map_err(|e| {
                    tf(
                        "marketplace.err.unreadable_path",
                        &[("err", &e.to_string())],
                    )
                })?;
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
    let act = if matches!(act, Action::Add(_)) {
        Action::Add(&args[3])
    } else {
        act
    };
    let (id, orig) = (&args[3], pick(inv()?, act, &args[3])?);
    if !matches!(act, Action::Add(_)) {
        valid(
            orig.as_ref()
                .ok_or_else(|| t("marketplace.err.not_found"))?,
        )?;
    }
    let mut imp = orig
        .as_ref()
        .map_or_else(|| notes.into(), |m| format!("{notes} · {}", line(m)));
    if matches!(act, Action::Remove(_)) {
        let mname = orig.as_ref().map_or(id.as_str(), |m| m.name.as_str());
        let affected = if is_claude {
            claude::list(scope, ctx).map(|(ps, _)| {
                ps.into_iter()
                    .filter(|p| !p.candidate && p.id.ends_with(&format!("@{mname}")))
                    .map(|p| p.id)
                    .collect::<Vec<_>>()
            })
        } else {
            codex::list_rows(Some(&disp(scope))).map(|(_, rows)| {
                rows.into_iter()
                    .filter(|((mn, _), p)| p.1 && mn == mname)
                    .map(|(_, p)| p.0)
                    .collect()
            })
        };
        let extra = match affected {
            Ok(ps) if !ps.is_empty() => Some(tf(
                "marketplace.remove_affected",
                &[("plugins", &ps.join(", "))],
            )),
            Err(e) => Some(tf("marketplace.remove_affected_unverified", &[("err", &e)])),
            Ok(_) => None,
        };
        if let Some(ex) = extra {
            imp = format!("{imp} · {ex}");
        }
    }
    let key = ObjectKey::new(mgr, id, &disp(scope));
    let op = Operation::new((title, &key, &imp), (launch, cwd, &args), (true, &env));
    let read = || {
        let obs = pick(inv()?, act, id)?;
        obs.as_ref().map_or(Ok(()), &valid)?;
        ok_or(
            obs.is_some() || matches!(act, Action::Remove(_)),
            t("marketplace.err.cannot_verify"),
        )?;
        let msg = obs
            .as_ref()
            .map_or_else(|| t("marketplace.removed").into(), line);
        Ok((obs != orig, msg))
    };
    let chk = || ok_or(pick(inv()?, act, id)? == orig, t("marketplace.err.changed"));
    Ok(op.exec(pv, chk, read))
}
