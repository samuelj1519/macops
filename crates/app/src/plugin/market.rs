//! Native marketplace registration, refresh, and removal for Claude Code and Codex.
use super::{CRes, Context, claude, codex, e4};
use crate::cli::{self, PluginHost};
use crate::dispatch::{self, Operation};
use crate::i18n::{t, tf1, tf2};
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
    pub(super) fn new(name: &str, kind: &str, source: Option<&str>, root: Option<PathBuf>) -> Self {
        Self {
            name: name.into(),
            kind: kind.into(),
            source: source.map(str::to_owned),
            root,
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
pub(crate) use crate::skill::vercel::native_value as valid_source;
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
        Action::Add(s) if !valid_source(s) => {
            return app::stop(t("marketplace.err.expect_source"));
        }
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
pub(super) const COLUMNS: [&str; 3] = [
    "marketplace.col.market",
    "marketplace.col.source",
    "marketplace.col.location",
];
pub(super) fn render(
    mgr: &str,
    scope: &Path,
    list: Vec<Market>,
    both: bool,
) -> (Vec<Vec<String>>, Vec<String>) {
    if cli::output_format() == crate::terminal::operation::OutputFormat::Text || (!both && tty()) {
        let title = tf2("marketplace.list_title", "mgr", mgr, "scope", &disp(scope));
        let mut lines = vec![title];
        lines.extend(list.iter().map(line));
        return (Vec::new(), lines);
    }
    let mut rows = Vec::with_capacity(list.len());
    for m in list {
        let root = root_of(&m);
        let mut row = vec![m.name, m.source.unwrap_or(m.kind), root];
        if both {
            row.insert(0, mgr.into());
        }
        rows.push(row);
    }
    (rows, Vec::new())
}
pub(super) fn list_markets(mgr: &str, scope: &Path, list: Vec<Market>) -> Io {
    let (rows, lines) = render(mgr, scope, list, false);
    if let Some((title, body)) = lines.split_first()
        && tty()
    {
        let empty = [t("marketplace.empty").into()];
        picker::message(title, if body.is_empty() { &empty } else { body })?;
    } else if !cli::output_format().emit_keys(&COLUMNS, &rows)? {
        lines.iter().try_for_each(|l| dispatch::print(l))?;
    }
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
        let filt = |p: claude::Plugin| (!p.candidate && p.id.ends_with(&suf)).then_some(p.id);
        claude::list(scope, ctx, None)
            .map(|(ps, _)| (ps.into_iter().filter_map(filt).collect(), None))
    } else {
        codex::market_installed_plugins(&disp(scope), mname)
    };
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
pub(crate) fn exec(
    (is_claude, scope, cwd, launch): Target<'_>,
    act: Action<'_>,
    pv: bool,
    ctx: Context<'_>,
    notes: &str,
    inv: impl Fn() -> Res<Vec<Market>>,
    valid: impl Fn(&Market) -> Res,
) -> CRes<Io> {
    let (mgr, rv, env) = [
        (codex::MANAGER, "upgrade", ["CODEX_HOME"]),
        (claude::MANAGER, "update", ["CLAUDE_CONFIG_DIR"]),
    ][usize::from(is_claude)];
    let mut local_pin: Option<(PathBuf, dispatch::Identity)> = None;
    let (title, verb, arg) = match act {
        Action::Add(s) => {
            let rel = s.starts_with("./") || s.starts_with("../") || matches!(s, "." | "..");
            let a = if Path::new(s).is_absolute() || rel {
                let p = dispatch::cwd(ctx.0, ctx.1).map_err(e4)?.path.join(s);
                let ue = |e: io::Error| {
                    (
                        4,
                        tf1("marketplace.err.unreadable_path", "err", &e.to_string()),
                    )
                };
                let canon = p.canonicalize().map_err(ue)?;
                local_pin = Some((p, dispatch::Identity::directory(&canon).map_err(e4)?));
                disp(&canon)
            } else {
                s.into()
            };
            (t("marketplace.action.add"), "add", a)
        }
        Action::Refresh(x) => (t("marketplace.action.refresh"), rv, x.into()),
        Action::Remove(x) => (t("marketplace.action.remove"), "remove", x.into()),
        Action::List => return Ok(list_markets(mgr, scope, inv().map_err(e4)?)),
    };
    let mut args = ["plugin", "marketplace", verb, &arg]
        .map(str::to_owned)
        .to_vec();
    if is_claude && matches!(act, Action::Add(_) | Action::Remove(_)) {
        args.extend(["--scope".into(), "user".into()]);
    }
    let id = &args[3];
    let orig = pick_c(inv().map_err(e4)?, act, id)?;
    if !matches!(act, Action::Add(_)) {
        valid(util::need(orig.as_ref(), "marketplace.err.not_found").map_err(e4)?).map_err(e4)?;
    }
    let mut imp = orig
        .as_ref()
        .map_or_else(|| notes.into(), |m| format!("{notes} · {}", line(m)));
    if matches!(act, Action::Remove(_)) {
        imp = remove_impact(is_claude, scope, ctx, id, imp);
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
        let cur = pick_c(inv()?, act, id).map_err(|(_, e)| e)?;
        ok_or(cur == orig, t("marketplace.err.changed"))?;
        if let Some((orig_p, dir_id)) = &local_pin {
            let same_p = orig_p.canonicalize().ok().as_deref() == Some(dir_id.path.as_path());
            ok_or(same_p, t("marketplace.err.changed"))?;
            dir_id.check()?;
        }
        Ok(())
    };
    Ok(op.exec(pv, chk, read))
}
