//! `config` entry point: listing, detail view, preview, and handing the terminal to chezmoi.

use crate::chezmoi::{self, AdapterError, DiffState, Entry, Kind, Session};
use crate::cli::{self, ConfigCommand};
use crate::dispatch::Operation;
use crate::i18n::{t, tf};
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
        [
            ("show", t("config.verb.show"), 'v'),
            ("diff", t("config.verb.diff"), 'd'),
            ("edit", t("config.verb.edit"), 'e'),
            ("apply", t("config.verb.apply"), 'a'),
            ("re-add", t("config.verb.re_add"), 'r'),
            ("add", t("config.verb.add"), '+'),
            ("forget", t("config.verb.forget"), 'f'),
        ][self as usize]
    }
    fn writes(self) -> bool {
        !matches!(self, Self::Show | Self::Diff)
    }
}
fn row_of(e: &Entry) -> Vec<String> {
    vec![e.1.clone(), e.3.label()]
}
pub(crate) fn run(command: Option<&ConfigCommand>) -> io::Result<ExitCode> {
    let ui = tty();
    let (verb, prev, path) = match command {
        None if ui => return browse(),
        None | Some(ConfigCommand::List) => {
            let list = match Session::open().and_then(|s| s.list(true)) {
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
    let ok = |e: &Entry| e.5 && e.4 == Kind::File && !e.7 && !e.6;
    match Session::open().and_then(|s| Ok((s.open_path(&raw)?, s))) {
        Ok((mut es, s)) if es.len() == 1 && ok(&es[0]) => {
            let e = es.remove(0);
            if ui {
                focus(&e).map(|_| ExitCode::SUCCESS)
            } else {
                perform(&s, Verb::Show, &e, false)
            }
        }
        Err(e) if !ui => adapt(&e),
        Err(e) => picker::message(&raw, &[chezmoi::error_reason(&e)]).map(|()| ExitCode::FAILURE),
        Ok(_) if ui => {
            picker::message(&raw, &[t("config.err.not_managed").into()]).map(|()| ExitCode::FAILURE)
        }
        Ok(_) => app::stop(t("config.err.not_managed")),
    }
}
fn browse() -> io::Result<ExitCode> {
    let (mut err, hdr) = (false, [t("config.col.home_path"), t("config.col.diff")]);
    let load = || match Session::open().and_then(|s| s.list(true)) {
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
    let res = Session::open().and_then(|s| match s.open_path(&util::disp(&e.0))?.as_slice() {
        [f] if f.2 == e.2 && (!e.5 || f.5) => s.decorate(f).map(Some),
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
        let kind = [t("config.kind.file"), t("config.kind.dir")][usize::from(cur.4 == Kind::Dir)];
        let fs = [
            (t("config.field.path"), cur.1.clone()),
            (t("config.field.diff"), cur.3.label()),
            (t("config.field.kind"), kind.into()),
            (t("config.field.scope"), cur.2.scope.clone()),
        ];
        let (notes, verbs) = (picker::field_notes(&fs), actions_for(&cur));
        let mk = |&v: &Verb| {
            let (arg, title, key) = v.info();
            let lbl = match v {
                Verb::Show if cur.4 == Kind::Dir => t("config.action.view_dir"),
                Verb::Show => t("config.action.view_file"),
                Verb::Diff => t("config.action.diff_side_by_side"),
                Verb::Edit => t("config.action.edit_source"),
                _ => title,
            };
            let mut it = ActionItem::new(lbl).key(key);
            if v.writes() {
                it = it.preview(chezmoi::preview_line(&chezmoi::write_args(
                    arg,
                    cur.scope(),
                    &cur.0,
                )));
            }
            if v == Verb::Forget { it.danger() } else { it }
        };
        let items: Vec<_> = verbs.iter().map(mk).collect();
        let Some(idx) = picker::dock(&notes, &items, &cur.1)? else {
            return Ok(changed);
        };
        match verbs[idx] {
            Verb::Show => view_entry(&cur, false)?,
            Verb::Diff => view_entry(&cur, true)?,
            verb => {
                let Ok(ses) = Session::open() else {
                    picker::message(
                        t("config.title.query"),
                        &[t("config.err.open_session").into()],
                    )?;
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
        if let Err(err) = terminal::handoff(cmd, true) {
            let m = tf(
                "config.err.view_failed",
                &[("title", title), ("err", &format!("{err:?}"))],
            );
            return picker::message(title, &[m]);
        }
        operation::end_native_view()
    };
    if !diff && e.4 == Kind::Dir {
        let ok = fs::symlink_metadata(&e.0).is_ok_and(|m| m.is_dir())
            && !chezmoi::link_inside(e.scope(), &e.0);
        if !ok {
            return picker::message(
                t("config.title.view_dir"),
                &[t("config.err.dir_changed").into()],
            );
        }
        let mut cmd = Command::new("/bin/ls");
        cmd.args(["-la", "--"]).arg(&e.0);
        return run_v("ls", &mut cmd, t("config.title.view_dir"));
    }
    let title = [t("config.title.view_file"), t("config.title.diff")][usize::from(diff)];
    let mut local = match chezmoi::local_file(e) {
        Ok(file) => file,
        Err(err) => {
            let m = tf("config.err.open_local", &[("err", &err.to_string())]);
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
            tf("config.err.no_target", &[("verb", verb.info().0)])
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
        let list: Vec<_> = hits.iter().map(|x| x.1.as_str()).collect();
        let joined = list.join("\n");
        return app::stop_code(3, &tf("config.err.ambiguous_list", &[("items", &joined)]));
    } else {
        let rows: Vec<_> = hits.iter().map(|x| vec![x.1.clone()]).collect();
        let Some(i) = picker::choose_one(
            &[t("config.col.home_path")],
            &rows,
            t("config.title.multi_paths"),
            0,
        )?
        else {
            return Ok(ExitCode::SUCCESS);
        };
        match ses.open_path(&util::disp(&hits[i].0)) {
            Ok(mut v) if v.len() == 1 => v.remove(0),
            Ok(_) => return app::stop_code(3, t("config.err.ambiguous")),
            Err(e) => return adapt(&e),
        }
    };
    if let Some(msg) = blocked(verb, &entry) {
        return app::stop_code(4, &msg);
    }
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
fn dir_snaps(s: &Session, dir: &Path) -> Result<Vec<(std::path::PathBuf, FileSnap)>, String> {
    let mut out = Vec::new();
    for m in s.list(false).map_err(|x| chezmoi::error_reason(&x))? {
        if m.4 == Kind::File && m.0.starts_with(dir) {
            let full = s
                .open_path(&util::disp(&m.0))
                .map_err(|x| chezmoi::error_reason(&x))?;
            let src = full.first().and_then(|x| x.9.as_deref());
            out.push((m.0, src.map(file_snap).transpose()?.flatten()));
        }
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
    let (arg, action, _) = verb.info();
    let args = chezmoi::write_args(arg, e.scope(), &e.0);
    let no_ed = ["VISUAL", "EDITOR"]
        .iter()
        .all(|k| env::var_os(k).is_none_or(|v| v.is_empty()));
    let vim = verb == Verb::Edit && io::stdin().is_terminal() && no_ed;
    let mut env_m = BTreeMap::new();
    if vim {
        env_m.insert(OsString::from("EDITOR"), OsString::from("/usr/bin/vim"));
    }
    let launch = Launch::with_env("chezmoi", env_m);
    let imp = if e.4 == Kind::Dir {
        t("config.impact.directory")
    } else {
        t("config.impact.single_file")
    };
    let ek: &[&str] = if vim { &["EDITOR"] } else { &[] };
    let op = Operation::new(
        (action, &e.2, imp),
        (&launch, e.scope(), &args),
        (false, ek),
    );
    let check = || match chezmoi::verify_before_write(e) {
        Ok(true) => Ok(()),
        Ok(false) => Err(t("config.err.plan_stale").into()),
        Err(err) => Err(chezmoi::error_reason(&err)),
    };
    let pv_only = cli::preview_only(preview);
    let snap_f = !pv_only && e.4 == Kind::File;
    let before_local = if snap_f { file_snap(&e.0) } else { Ok(None) };
    let before_src = if snap_f {
        e.9.as_deref()
            .map(file_snap)
            .transpose()
            .map(Option::flatten)
    } else {
        Ok(None)
    };
    let before_dir = (!pv_only && e.4 == Kind::Dir && verb == Verb::ReAdd)
        .then(|| dir_snaps(ses, &e.0).ok())
        .flatten();
    let (need_apply, before_diff) = (Cell::new(false), e.3);
    let read = || -> Result<(bool, String), String> {
        let er = |x| chezmoi::error_reason(&x);
        let open = Session::open().and_then(|s| Ok((s.open_path(&util::disp(&e.0))?, s)));
        let (hits, s) = open.map_err(er)?;
        let disp = e.1.as_str();
        let [fresh] = hits.as_slice() else {
            return Err(tf("config.err.member_missing", &[("path", disp)]));
        };
        if verb == Verb::Forget {
            let tag = [
                t("config.status.forgotten"),
                t("config.status.still_managed"),
            ][usize::from(fresh.5)];
            return Ok((!fresh.5, format!("{tag} · {disp}")));
        }
        let msg = tf("config.err.member_changed", &[("path", disp)]);
        util::ok_or(fresh.5 && fresh.4 == e.4, &msg)?;
        let cur = s.decorate(fresh).map_err(er)?;
        need_apply.set(cur.3.suggests_apply());
        let lbl = format!("{disp} · {}", cur.3.label());
        let changed = if e.4 == Kind::Dir && verb == Verb::ReAdd {
            let before = before_dir
                .as_ref()
                .ok_or_else(|| t("config.err.plan_stale").to_owned())?;
            dir_snaps(&s, &e.0)? != *before
        } else if verb == Verb::Apply {
            file_snap(&e.0)? != before_local.as_ref().map_err(Clone::clone)?.clone()
        } else {
            let after_src = fresh.9.as_deref().map(file_snap).transpose()?.flatten();
            after_src != before_src.as_ref().map_err(Clone::clone)?.clone()
                || (cur.3 != DiffState::Pending
                    && before_diff != DiffState::Pending
                    && cur.3 != before_diff)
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
    let cmd = chezmoi::preview_line(&chezmoi::write_args("apply", e.scope(), &e.0));
    let tgt =
        e.1.strip_prefix("~/")
            .map_or_else(|| util::quote(&e.1), |r| format!("~/{}", util::quote(r)));
    let mo = format!("mo config apply {tgt}");
    let plain = || {
        writeln!(
            io::stdout(),
            "{}",
            tf("config.next.plain", &[("mo", &mo), ("cmd", &cmd)])
        )
    };
    operation::suggestion(t("config.next.title"), None, &mo, &cmd, plain)
}
fn render_detail(ses: &Session, e: &Entry) -> Result<(), AdapterError> {
    let ok = e.5 && e.4 == Kind::File && !e.7 && !e.6;
    let diff = if (ok && !chezmoi::path_ok(&e.0)) || e.3 != DiffState::Pending {
        ses.diff_text(e)?
    } else {
        String::new()
    };
    let k = &e.2;
    if cli::output_format() == operation::OutputFormat::Json {
        let acts: Vec<_> = actions_for(e).into_iter().map(|v| v.info().0).collect();
        let doc = serde_json::json!({
            "manager": k.manager,
            "id": k.id,
            "scope": k.scope,
            "path": e.1,
            "kind": if e.4 == Kind::Dir { "dir" } else { "file" },
            "managed": e.5,
            "diff_state": e.3.code(),
            "diff": diff,
            "actions": acts,
        });
        return operation::emit_json(&doc).map_err(|x| AdapterError::Text(x.to_string()));
    }
    let obj = format!("{} · {} · {} · {}", k.manager, k.id, k.scope, e.1);
    let mut ls = vec![
        Pl::Section(t("config.section.object")),
        Pl::Item(obj),
        Pl::Section(t("config.section.diff")),
        Pl::Item(e.3.label()),
    ];
    if diff.is_empty() && e.3 == DiffState::Pending {
        ls.push(Pl::Note(t("config.note.diff_pending").into()));
    } else if diff.trim().is_empty() {
        ls.push(Pl::Note(t("config.note.diff_empty").into()));
    } else {
        ls.extend(diff.lines().map(|l| Pl::Text(l.to_owned())));
    }
    ls.push(Pl::Section(t("config.section.actions")));
    let acts = actions_for(e)
        .into_iter()
        .map(|v| Pl::Item(v.info().1.into()));
    ls.extend(acts);
    operation::panel(&tf("config.title.detail", &[("path", &e.1)]), &ls)
        .map_err(|x| AdapterError::Text(x.to_string()))
}
fn actions_for(e: &Entry) -> Vec<Verb> {
    let mut v = vec![Verb::Show];
    if e.5 && e.type_known() && !e.6 && !e.7 {
        if e.4 == Kind::File {
            v.extend([Verb::Diff, Verb::Edit, Verb::Apply]);
        }
        v.extend([Verb::ReAdd, Verb::Forget]);
    }
    v
}
fn blocked(verb: Verb, e: &Entry) -> Option<String> {
    if !verb.writes() {
        return None;
    }
    let msg = match (e.7, e.6, e.4) {
        (true, _, _) => t("config.err.block_link"),
        (_, true, _) => t("config.err.block_dir_on_disk"),
        (_, _, Kind::Dir) if verb == Verb::Edit => t("config.err.block_edit_dir"),
        (_, _, Kind::Dir) if verb == Verb::Add => t("config.err.block_add_dir"),
        (_, _, Kind::Dir) if verb == Verb::Apply => t("config.err.block_apply_dir"),
        (_, _, Kind::Dir) => return None,
        _ if !e.type_known() => t("config.err.block_unknown_type"),
        _ if verb != Verb::Add && !e.5 => {
            return Some(tf("config.err.block_unmanaged", &[("verb", verb.info().0)]));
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
