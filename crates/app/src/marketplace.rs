//! 原生市场登记、刷新与移除。

use crate::claude_plugin::{self, Context};
use crate::dispatch::{self, Operation};
use crate::native_app::execution::Launch;
use crate::terminal::{picker, presentation::tty};
use crate::util::{self, disp, ok_or};
use crate::{agent, app, cli, codex_plugin, object::ObjectKey};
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
#[derive(Clone, Copy)]
pub(crate) enum Host {
    Claude,
    Codex,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Market {
    pub(crate) name: String,
    pub(crate) kind: String,
    pub(crate) source: Option<String>,
    pub(crate) root: Option<PathBuf>,
}
fn root_of(m: &Market) -> String {
    m.root.as_deref().map_or_else(|| "待核验".into(), disp)
}
fn line(m: &Market) -> String {
    format!(
        "{} · {} · {}",
        m.name,
        m.source.as_deref().unwrap_or(&m.kind),
        root_of(m)
    )
}
pub(crate) fn valid_source(v: &str) -> bool {
    crate::cap::native_value(v)
}
pub(crate) fn source_key(s: &str) -> String {
    util::source_key(s).unwrap_or_default()
}
pub(crate) fn run(h: Host, sc: Option<&str>, act: Action<'_>, pv: bool, ctx: Context<'_>) -> Io {
    match act {
        Action::Add(s) if !valid_source(s) => return app::stop("请指定市场来源。"),
        Action::Refresh(n) | Action::Remove(n) if !dispatch::scalar(n) => {
            return app::stop("请指定市场名称。");
        }
        _ => {}
    }
    match h {
        Host::Codex => codex_plugin::marketplace(sc, act, pv, ctx),
        Host::Claude => match agent::cap_claude_range(sc, tty())? {
            Ok(r) => claude_plugin::marketplace(&r, act, pv, ctx),
            Err(c) => Ok(c),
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
    ok_or(it.next().is_none(), "市场记录不唯一。")?;
    Ok(first)
}
pub(crate) fn exec(
    (claude, scope, cwd, launch): Target<'_>,
    act: Action<'_>,
    pv: bool,
    ctx: Context<'_>,
    notes: &str,
    inv: impl Fn() -> Res<Vec<Market>>,
    valid: impl Fn(&Market) -> Res,
) -> Res<Io> {
    let (mgr, rv, env) = [
        (codex_plugin::MANAGER, "upgrade", ["CODEX_HOME"]),
        (claude_plugin::MANAGER, "update", ["CLAUDE_CONFIG_DIR"]),
    ][usize::from(claude)];
    if matches!(act, Action::List) {
        let rows = inv()?;
        let title = format!("插件市场 · {mgr} · {}", scope.display());
        let ls: Vec<_> = rows.iter().map(line).collect();
        return Ok((|| {
            if tty() {
                let empty = ["没有登记的市场。".into()];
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
            if cli::output_format().emit(&["市场", "来源", "落点"], &cells)? {
                return Ok(ExitCode::SUCCESS);
            }
            dispatch::print(&title)?;
            ls.iter().try_for_each(|l| dispatch::print(l))?;
            Ok(ExitCode::SUCCESS)
        })());
    }
    let (title, verb, arg) = match act {
        Action::Add(s) => {
            let rel = s.starts_with("./") || s.starts_with("../") || matches!(s, "." | "..");
            let a = if Path::new(s).is_absolute() || rel {
                let p = dispatch::cwd(ctx.0, ctx.1)?.path.join(s);
                disp(
                    &p.canonicalize()
                        .map_err(|e| format!("市场路径无法读取 · {e}"))?,
                )
            } else {
                s.into()
            };
            ("登记市场", "add", a)
        }
        Action::Refresh(x) => ("刷新市场", rv, x.into()),
        Action::Remove(x) => ("移除市场", "remove", x.into()),
        Action::List => ("", "", String::new()),
    };
    let mut args = ["plugin", "marketplace", verb, &arg]
        .map(str::to_owned)
        .to_vec();
    if claude && matches!(act, Action::Add(_) | Action::Remove(_)) {
        args.extend(["--scope".into(), "user".into()]);
    }
    let act = if matches!(act, Action::Add(_)) {
        Action::Add(&args[3])
    } else {
        act
    };
    let (id, orig) = (&args[3], pick(inv()?, act, &args[3])?);
    if !matches!(act, Action::Add(_)) {
        valid(orig.as_ref().ok_or("找不到已登记的市场。")?)?;
    }
    let imp = orig
        .as_ref()
        .map_or_else(|| notes.into(), |m| format!("{notes} · {}", line(m)));
    let key = ObjectKey::new(mgr, id, &disp(scope));
    let op = Operation::new((title, &key, &imp), (launch, cwd, &args), (true, &env));
    let read = || {
        let obs = pick(inv()?, act, id)?;
        obs.as_ref().map_or(Ok(()), &valid)?;
        ok_or(
            obs.is_some() || matches!(act, Action::Remove(_)),
            "无法核实市场登记。",
        )?;
        let msg = obs.as_ref().map_or_else(|| "所选市场已移除。".into(), line);
        Ok((obs != orig, msg))
    };
    let chk = || ok_or(pick(inv()?, act, id)? == orig, "所选市场已变化。");
    Ok(op.exec(pv, chk, read))
}
