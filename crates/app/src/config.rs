//! `config` entry point: listing, detail view, preview, and handing the terminal to chezmoi.
use crate::chezmoi::{self, AdapterError, DiffState, Entry, Kind, Session};
use crate::cli::{self, ConfigCommand};
use crate::dispatch::Operation;
use crate::i18n::{t, tf1};
use crate::native_app::execution::Launch;
use crate::terminal::picker::{self, ActionItem, Flow};
use crate::terminal::presentation::{PanelLine as Pl, tty};
use crate::terminal::{self, operation};
use crate::{app, util};
use std::io::{self, IsTerminal as _, Write as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::process::{Command, ExitCode, Stdio};
use std::{cell::Cell, collections::BTreeMap, env, ffi::OsString, fs, path::Path};
#[derive(Clone, Copy, PartialEq, Eq)]
enum Verb {
    Show,
    Diff,
    Edit,
    Apply,
    ReAdd,
    Add,
    Forget,
}
impl Verb {
    fn info(self) -> (&'static str, &'static str, char) {
        match self {
            Self::Show => ("show", t("config.verb.show"), 'v'),
            Self::Diff => ("diff", t("config.verb.diff"), 'd'),
            Self::Edit => ("edit", t("config.verb.edit"), 'e'),
            Self::Apply => ("apply", t("config.verb.apply"), 'a'),
            Self::ReAdd => ("re-add", t("config.verb.re_add"), 'r'),
            Self::Add => ("add", t("config.verb.add"), '+'),
            Self::Forget => ("forget", t("config.verb.forget"), 'f'),
        }
    }
    fn writes(self) -> bool {
        !matches!(self, Self::Show | Self::Diff)
    }
}
fn row_of(e: &Entry) -> Vec<String> {
    vec![e.display.clone(), e.diff.label()]
}
pub(crate) fn run(command: Option<&ConfigCommand>) -> io::Result<ExitCode> {
    let ui = tty();
    let (verb, prev, path) = match command {
        None if ui => return browse(),
        None | Some(ConfigCommand::List) => {
            let list = match Session::open().and_then(|s| s.list(None)) {
                Ok(v) => v,
                Err(e) => return adapt(&e),
            };
            let rows: Vec<_> = list.iter().map(row_of).collect();
            let keys = ["config.col.home_path", "config.col.diff"];
            cli::output_format().rows_keys(io::stdout(), &keys, &rows)?;
            return Ok(ExitCode::SUCCESS);
        }
        Some(ConfigCommand::Show(a)) => (Verb::Show, false, a.path.as_deref()),
        Some(ConfigCommand::Diff(a)) => (Verb::Diff, false, a.path.as_deref()),
        Some(ConfigCommand::Edit(w)) => (Verb::Edit, w.preview, w.path.as_deref()),
        Some(ConfigCommand::Apply { preview, path }) => (Verb::Apply, *preview, path.as_deref()),
        Some(ConfigCommand::ReAdd(w)) => (Verb::ReAdd, w.preview, w.path.as_deref()),
        Some(ConfigCommand::Add(w)) => (Verb::Add, w.preview, w.path.as_deref()),
        Some(ConfigCommand::Forget(w)) => (Verb::Forget, w.preview, w.path.as_deref()),
    };
    direct(verb, prev, path, ui)
}
pub(crate) fn open_range_settings(path: &Path) -> io::Result<ExitCode> {
    let (raw, ui) = (util::disp(path), tty());
    let ok = |e: &Entry| e.managed_file();
    let msg = |m: String| {
        if ui {
            picker::message(&raw, &[m]).map(|()| ExitCode::FAILURE)
        } else {
            app::stop(&m)
        }
    };
    match Session::open().and_then(|s| Ok((s.open_path(&raw)?, s))) {
        Ok((mut es, _)) if es.len() == 1 && ok(&es[0]) && ui => {
            focus(&es.remove(0)).map(|_| ExitCode::SUCCESS)
        }
        Ok((mut es, s)) if es.len() == 1 && ok(&es[0]) => {
            perform(&s, Verb::Show, &es.remove(0), false)
        }
        Err(e) if !ui => adapt(&e),
        Err(e) => msg(chezmoi::error_reason(&e)),
        Ok(_) => msg(t("config.err.not_managed").into()),
    }
}
fn browse() -> io::Result<ExitCode> {
    let (mut err, hdr) = (false, [t("config.col.home_path"), t("config.col.diff")]);
    let load = || match Session::open().and_then(|s| s.list(None)) {
        Ok(fs) if fs.is_empty() => {
            cli::output_format().rows(io::stdout(), &hdr, &[])?;
            Ok(Vec::new())
        }
        Ok(fs) => Ok(fs),
        Err(e) => {
            picker::message(t("config.title.query"), &[chezmoi::error_reason(&e)])?;
            err = true;
            Ok(Vec::new())
        }
    };
    let open = |e: &Entry| Ok([Flow::Stay, Flow::Reload][usize::from(focus(e)?)]);
    picker::browse_table(t("config.title.browse"), &hdr, false, load, row_of, open)?;
    Ok([ExitCode::SUCCESS, ExitCode::FAILURE][usize::from(err)])
}
fn reload_one(e: &Entry) -> io::Result<Option<Entry>> {
    let res = Session::open().and_then(|s| match s.open_path(&util::disp(&e.path))?.as_slice() {
        [f] if f.key == e.key && (!e.managed || f.managed) => s.decorate(f).map(Some),
        _ => Ok(None),
    });
    res.or_else(|x| {
        picker::message(t("config.title.query"), &[chezmoi::error_reason(&x)]).map(|()| None)
    })
}
fn focus(entry: &Entry) -> io::Result<bool> {
    let Some(mut cur) = reload_one(entry)? else {
        return Ok(true);
    };
    let mut changed = false;
    loop {
        let kind =
            [t("config.kind.file"), t("config.kind.dir")][usize::from(cur.kind == Kind::Dir)];
        let fs = [
            (t("config.field.path"), cur.display.clone()),
            (t("config.field.diff"), cur.diff.label()),
            (t("config.field.kind"), kind.into()),
            (t("config.field.scope"), cur.key.scope.clone()),
        ];
        let (notes, verbs) = (picker::field_notes(&fs), actions_for(&cur));
        let mk = |&v: &Verb| {
            let (arg, title, key) = v.info();
            let lbl = match v {
                Verb::Show if cur.kind == Kind::Dir => t("config.action.view_dir"),
                Verb::Show => t("config.action.view_file"),
                Verb::Diff => t("config.action.diff_side_by_side"),
                Verb::Edit => t("config.action.edit_source"),
                _ => title,
            };
            let mut it = ActionItem::new(lbl).key(key);
            if v.writes() {
                let wa = chezmoi::write_args(arg, cur.scope(), &cur.path);
                it = it.preview(chezmoi::preview_line(&wa));
            }
            if v == Verb::Forget { it.danger() } else { it }
        };
        let items: Vec<_> = verbs.iter().map(mk).collect();
        let Some(idx) = picker::dock(&notes, &items, &cur.display)? else {
            return Ok(changed);
        };
        match verbs[idx] {
            Verb::Show => view_entry(&cur, false)?,
            Verb::Diff => view_entry(&cur, true)?,
            verb => {
                let Ok(ses) = Session::open() else {
                    let msg = [t("config.err.open_session").into()];
                    picker::message(t("config.title.query"), &msg)?;
                    return Ok(true);
                };
                let ok = perform(&ses, verb, &cur, false)? == ExitCode::SUCCESS;
                operation::return_if_needed(ok)?;
                changed = true;
                let Some(fresh) = reload_one(&cur)? else {
                    return Ok(true);
                };
                cur = fresh;
            }
        }
    }
}
fn view_entry(e: &Entry, diff: bool) -> io::Result<()> {
    let run_v = |tool, cmd: &mut Command, title| -> io::Result<()> {
        operation::native(tool)?;
        if let Err(err) = terminal::handoff(cmd) {
            let es = format!("{err:?}");
            let m = crate::i18n::tf2("config.err.view_failed", "title", title, "err", &es);
            return picker::message(title, &[m]);
        }
        operation::end_native_view()
    };
    if !diff && e.kind == Kind::Dir {
        let ok = fs::symlink_metadata(&e.path).is_ok_and(|m| m.is_dir())
            && !chezmoi::link_inside(e.scope(), &e.path);
        if !ok {
            let m = [t("config.err.dir_changed").into()];
            return picker::message(t("config.title.view_dir"), &m);
        }
        let mut cmd = Command::new("/bin/ls");
        cmd.args(["-la", "--"]).arg(&e.path);
        return run_v("ls", &mut cmd, t("config.title.view_dir"));
    }
    let title = [t("config.title.view_file"), t("config.title.diff")][usize::from(diff)];
    let mut local = match chezmoi::local_file(e) {
        Ok(file) => file,
        Err(err) => {
            let m = tf1("config.err.open_local", "err", &err.to_string());
            return picker::message(title, &[m]);
        }
    };
    if !diff {
        let mut cmd = Command::new("/bin/cat");
        cmd.stdin(Stdio::from(local));
        return run_v("cat", &mut cmd, title);
    }
    let desired = match Session::open().and_then(|s| s.desired_file(e)) {
        Ok(b) => b,
        Err(err) => return picker::message(title, &[chezmoi::error_reason(&err)]),
    };
    let dir = crate::mise::unique_dir("macops-config-diff")
        .map_err(|x| io::Error::other(crate::mise::claude::reason(&x)))?;
    let res = (|| -> io::Result<()> {
        let mut opt = fs::OpenOptions::new();
        opt.write(true).create_new(true).mode(0o600);
        let (ln, mn) = (t("config.diff.local_name"), t("config.diff.managed_name"));
        io::copy(&mut local, &mut opt.open(dir.join(ln))?)?;
        opt.open(dir.join(mn))?.write_all(&desired)?;
        let mut vim = Command::new("/usr/bin/vim");
        let tail = [
            "--cmd",
            "set encoding=utf-8 nomodeline shortmess+=F",
            "--",
            ln,
            mn,
        ];
        vim.current_dir(&dir)
            .args("-d -O -R -M -n -i NONE -u NONE".split(' '))
            .args(tail);
        run_v("Vim", &mut vim, title)
    })();
    let _ = fs::remove_dir_all(&dir);
    res
}
fn direct(verb: Verb, preview: bool, raw: Option<&str>, ui: bool) -> io::Result<ExitCode> {
    let Some(raw) = raw.filter(|v| !v.trim().is_empty()) else {
        let msg = if verb == Verb::Apply {
            t("config.err.apply_no_target").into()
        } else {
            tf1("config.err.no_target", "verb", verb.info().0)
        };
        return app::stop_code(if verb == Verb::Apply { 4 } else { 2 }, &msg);
    };
    let (ses, mut hits) = match Session::open().and_then(|s| Ok((s.open_path(raw)?, s))) {
        Ok((h, s)) => (s, h),
        Err(e) => return adapt(&e),
    };
    let entry = if hits.len() == 1 {
        hits.remove(0)
    } else if !ui {
        let list: Vec<_> = hits.iter().map(|x| x.display.as_str()).collect();
        let items = list.join("\n");
        return app::stop_code(3, &tf1("config.err.ambiguous_list", "items", &items));
    } else {
        let rows: Vec<_> = hits.iter().map(|x| vec![x.display.clone()]).collect();
        let hdr = [t("config.col.home_path")];
        let Some(i) = picker::choose_one(&hdr, &rows, t("config.title.multi_paths"), 0)? else {
            return Ok(ExitCode::SUCCESS);
        };
        match ses.open_path(&util::disp(&hits[i].path)) {
            Ok(mut v) if v.len() == 1 => v.remove(0),
            Ok(_) => return app::stop_code(3, t("config.err.ambiguous")),
            Err(e) => return adapt(&e),
        }
    };
    perform(&ses, verb, &entry, preview)
}
type FileSnap = Option<(Vec<u8>, u32)>;
fn file_snap(p: &Path) -> Result<FileSnap, String> {
    match fs::symlink_metadata(p) {
        Err(x) if x.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(x) => Err(format!("{} · {x}", util::disp(p))),
        Ok(m) if m.is_file() => Ok(Some((
            fs::read(p).map_err(|x| format!("{} · {x}", util::disp(p)))?,
            m.mode() & 0o7777,
        ))),
        Ok(m) => Ok(Some((Vec::new(), m.mode() & 0o7777))),
    }
}
type DirSnaps = Vec<(std::path::PathBuf, Option<std::path::PathBuf>, FileSnap)>;
fn dir_snaps(s: &Session, dir: &Path) -> Result<DirSnaps, String> {
    let mut out = Vec::new();
    for (path, src) in s
        .dir_file_sources(dir)
        .map_err(|x| chezmoi::error_reason(&x))?
    {
        let snap = src.as_deref().map(file_snap).transpose()?.flatten();
        out.push((path, src, snap));
    }
    Ok(out)
}
fn perform(ses: &Session, verb: Verb, e: &Entry, preview: bool) -> io::Result<ExitCode> {
    if !verb.writes() {
        return match ses.decorate(e).and_then(|x| render_detail(ses, &x)) {
            Ok(()) => Ok(ExitCode::SUCCESS),
            Err(err) => adapt(&err),
        };
    }
    if let Some(msg) = blocked_write(verb, e) {
        return app::stop_code(4, &msg);
    }
    let (arg, action, _) = verb.info();
    let args = chezmoi::write_args(arg, e.scope(), &e.path);
    let no_ed = ["VISUAL", "EDITOR"]
        .iter()
        .all(|k| env::var_os(k).is_none_or(|v| v.is_empty()));
    let vim = verb == Verb::Edit && io::stdin().is_terminal() && no_ed;
    let mut env_m = BTreeMap::new();
    if vim {
        env_m.insert(OsString::from("EDITOR"), OsString::from("/usr/bin/vim"));
    }
    let launch = Launch::with_env("chezmoi", env_m);
    let imp = [t("config.impact.single_file"), t("config.impact.directory")]
        [usize::from(e.kind == Kind::Dir)];
    let ek: &[&str] = if vim { &["EDITOR"] } else { &[] };
    let op = Operation::new(
        (action, &e.key, imp),
        (&launch, e.scope(), &args),
        (false, ek),
    );
    let check = || match chezmoi::verify_before_write(e) {
        Ok(true) => Ok(()),
        Ok(false) => Err(t("config.err.plan_stale").into()),
        Err(err) => Err(chezmoi::error_reason(&err)),
    };
    let (pv_only, is_f) = (cli::preview_only(preview), e.kind == Kind::File);
    let src_snap = |p: Option<&Path>| p.map(file_snap).transpose().map(Option::flatten);
    let before = match verb {
        _ if pv_only || !is_f || verb == Verb::Forget => Ok(None),
        Verb::Apply => file_snap(&e.path),
        _ => src_snap(e.source.as_deref()),
    };
    let before_dir = (!pv_only && !is_f && verb == Verb::ReAdd).then(|| dir_snaps(ses, &e.path));
    let (need_apply, before_diff) = (Cell::new(false), e.diff);
    let read = || -> Result<(bool, String), String> {
        let er = |x| chezmoi::error_reason(&x);
        let s = Session::open().map_err(er)?;
        util::ok_or(
            s.dest_dir() == e.scope(),
            t("config.err.dest_changed_readback"),
        )?;
        let hits = s.open_path(&util::disp(&e.path)).map_err(er)?;
        let disp = e.display.as_str();
        let [fresh] = hits.as_slice() else {
            return Err(tf1("config.err.member_missing", "path", disp));
        };
        if verb == Verb::Forget {
            let tag = crate::i18n::pick(
                fresh.managed,
                "config.status.forgotten",
                "config.status.still_managed",
            );
            return Ok((!fresh.managed, format!("{tag} · {disp}")));
        }
        let ch_err = tf1("config.err.member_changed", "path", disp);
        util::ok_or(fresh.managed && fresh.kind == e.kind, &ch_err)?;
        let cur = s.decorate(fresh).map_err(er)?;
        need_apply.set(cur.diff.suggests_apply());
        let lbl = format!("{disp} · {}", cur.diff.label());
        let changed = if e.kind == Kind::Dir && verb == Verb::ReAdd {
            let b = before_dir
                .as_ref()
                .ok_or_else(|| t("config.err.plan_stale").to_owned())?;
            dir_snaps(&s, &e.path)? != *b.as_ref().map_err(Clone::clone)?
        } else if verb == Verb::Apply {
            &file_snap(&e.path)? != before.as_ref().map_err(Clone::clone)?
        } else {
            let after_src = src_snap(fresh.source.as_deref())?;
            fresh.source != e.source
                || &after_src != before.as_ref().map_err(Clone::clone)?
                || (cur.diff != DiffState::Pending
                    && before_diff != DiffState::Pending
                    && cur.diff != before_diff)
        };
        Ok((changed, lbl))
    };
    let (code, _) = op.run_plan(preview, check, Some(&read))?;
    if code == ExitCode::SUCCESS && need_apply.get() {
        suggest_apply(e)?;
    }
    Ok(code)
}
fn suggest_apply(e: &Entry) -> io::Result<()> {
    let cmd = chezmoi::preview_line(&chezmoi::write_args("apply", e.scope(), &e.path));
    let tgt = e.display.strip_prefix("~/").map_or_else(
        || util::shell_arg(&e.display),
        |r| format!("~/{}", util::shell_arg(r)),
    );
    let mo = format!("mo config apply {tgt}");
    let plain = || {
        let m = crate::i18n::tf2("config.next.plain", "mo", &mo, "cmd", &cmd);
        writeln!(io::stdout(), "{m}")
    };
    operation::suggestion(t("config.next.title"), None, &mo, &cmd, plain)
}
fn render_detail(ses: &Session, e: &Entry) -> Result<(), AdapterError> {
    let ok = e.managed_file();
    let need_d = (ok && !chezmoi::path_ok(&e.path)) || e.diff != DiffState::Pending;
    let diff = if need_d {
        ses.diff_text(e)?
    } else {
        String::new()
    };
    let k = &e.key;
    if cli::output_format() == operation::OutputFormat::Json {
        let acts: Vec<_> = actions_for(e).into_iter().map(|v| v.info().0).collect();
        let kind = ["file", "dir"][usize::from(e.kind == Kind::Dir)];
        let doc = serde_json::json!({
            "manager": k.manager, "id": k.id, "scope": k.scope,
            "path": e.display, "kind": kind, "managed": e.managed,
            "diff_state": e.diff.code(), "diff": diff, "actions": acts,
        });
        return operation::emit_json(&doc).map_err(|x| AdapterError::Text(x.to_string()));
    }
    let obj = format!("{k} · {}", e.display);
    let mut ls = vec![
        Pl::Section(t("config.section.object")),
        Pl::Item(obj),
        Pl::Section(t("config.section.diff")),
        Pl::Item(e.diff.label()),
    ];
    if diff.is_empty() && e.diff == DiffState::Pending {
        ls.push(Pl::Note(t("config.note.diff_pending").into()));
    } else if diff.trim().is_empty() {
        ls.push(Pl::Note(t("config.note.diff_empty").into()));
    } else {
        ls.extend(diff.lines().map(|l| Pl::Text(l.to_owned())));
    }
    ls.push(Pl::Section(t("config.section.actions")));
    ls.extend(
        actions_for(e)
            .into_iter()
            .map(|v| Pl::Item(v.info().1.into())),
    );
    let ttl = tf1("config.title.detail", "path", &e.display);
    operation::panel(&ttl, &ls).map_err(|x| AdapterError::Text(x.to_string()))
}
fn actions_for(e: &Entry) -> Vec<Verb> {
    // Add is an explicit direct command. The browser lists managed paths.
    [
        Verb::Show,
        Verb::Diff,
        Verb::Edit,
        Verb::Apply,
        Verb::ReAdd,
        Verb::Forget,
    ]
    .into_iter()
    .filter(|&v| match v {
        Verb::Show => true,
        Verb::Diff => e.managed_file() && e.type_known(),
        _ => blocked_write(v, e).is_none(),
    })
    .collect()
}

fn blocked_write(verb: Verb, e: &Entry) -> Option<String> {
    let msg = match (e.linked, e.conflict(), e.kind) {
        (true, _, _) => t("config.err.block_link"),
        (_, true, _) => t("config.err.block_dir_on_disk"),
        (_, _, Kind::Dir) if verb == Verb::Edit => t("config.err.block_edit_dir"),
        (_, _, Kind::Dir) if verb == Verb::Add => t("config.err.block_add_dir"),
        (_, _, Kind::Dir) if verb == Verb::Apply => t("config.err.block_apply_dir"),
        _ if !e.type_known() => t("config.err.block_unknown_type"),
        _ if verb != Verb::Add && !e.managed => {
            return Some(tf1("config.err.block_unmanaged", "verb", verb.info().0));
        }
        _ => return None,
    };
    Some(msg.into())
}
fn adapt(err: &AdapterError) -> io::Result<ExitCode> {
    match err {
        AdapterError::Failed(o) => {
            operation::query_output("chezmoi", o).map(|()| util::exit_code(o.status))
        }
        AdapterError::Start(m) => app::stop_code(6, m),
        e @ AdapterError::Text(_) => app::stop_code(4, &chezmoi::error_reason(e)),
    }
}
