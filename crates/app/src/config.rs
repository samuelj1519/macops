//! `config` 入口。列表、详情、预览和把终端交给 chezmoi 都走这里。

use crate::chezmoi::{self, AdapterError, DiffState, Entry, Kind, Session};
use crate::cli::{self, ConfigCommand};
use crate::dispatch::Operation;
use crate::native_app::execution::Launch;
use crate::terminal::picker::{self, ActionItem, Flow};
use crate::terminal::presentation::{PanelLine as Pl, tty};
use crate::terminal::{self, operation};
use crate::{app, util};
use std::io::{self, IsTerminal as _, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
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
            ("show", "查看 show", 'v'),
            ("diff", "差异 diff", 'd'),
            ("edit", "编辑 edit", 'e'),
            ("apply", "应用 apply", 'a'),
            ("re-add", "收回 re-add", 'r'),
            ("add", "纳入 add", '+'),
            ("forget", "放弃 forget", 'f'),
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
            cli::output_format().rows(io::stdout(), &["家目录路径", "差异"], &rows)?;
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
        Ok(_) if ui => picker::message(&raw, &["此设置文件不在受管范围内。".into()])
            .map(|()| ExitCode::FAILURE),
        Ok(_) => app::stop("此设置文件不在受管范围内。"),
    }
}
fn browse() -> io::Result<ExitCode> {
    let (mut err, hdr) = (false, &["家目录路径", "差异"][..]);
    let load = || match Session::open().and_then(|s| s.list(true)) {
        Ok(fs) if fs.is_empty() => {
            cli::output_format().rows(io::stdout(), hdr, &[])?;
            Ok(Vec::new())
        }
        Ok(fs) => Ok(fs),
        Err(e) => {
            picker::message("配置查询", &[chezmoi::error_reason(&e)])?;
            err = true;
            Ok(Vec::new())
        }
    };
    let open = |e: &Entry| Ok([Flow::Stay, Flow::Reload][usize::from(focus(e)?)]);
    picker::browse_table("配置", hdr, false, load, row_of, open)?;
    Ok([ExitCode::SUCCESS, ExitCode::FAILURE][usize::from(err)])
}
fn reload_one(e: &Entry) -> io::Result<Option<Entry>> {
    let res = Session::open().and_then(|s| match s.open_path(&util::disp(&e.0))?.as_slice() {
        [f] if f.2 == e.2 && (!e.5 || f.5) => s.decorate(f).map(Some),
        _ => Ok(None),
    });
    res.or_else(|x| picker::message("配置查询", &[chezmoi::error_reason(&x)]).map(|()| None))
}
fn focus(entry: &Entry) -> io::Result<bool> {
    let Some(mut cur) = reload_one(entry)? else {
        return Ok(true);
    };
    let mut changed = false;
    loop {
        let kind = ["配置文件", "本机目录"][usize::from(cur.4 == Kind::Dir)];
        let fs = [
            ("路径", cur.1.clone()),
            ("差异", cur.3.label()),
            ("类型", kind.into()),
            ("范围", cur.2.scope.clone()),
        ];
        let (notes, verbs) = (picker::field_notes(&fs), actions_for(&cur));
        let mk = |&v: &Verb| {
            let (arg, title, key) = v.info();
            let lbl = match v {
                Verb::Show if cur.4 == Kind::Dir => "查看目录",
                Verb::Show => "查看本机文件",
                Verb::Diff => "并排对比本机和托管内容",
                Verb::Edit => "编辑托管源文件",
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
                    picker::message("配置查询", &["无法打开 chezmoi 会话。".into()])?;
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
            return picker::message(title, &[format!("{title}失败 · {err:?}")]);
        }
        operation::end_native_view()
    };
    if !diff && e.4 == Kind::Dir {
        let dir = fs::symlink_metadata(&e.0).is_ok_and(|m| m.is_dir());
        if !dir || chezmoi::link_inside(e.scope(), &e.0) {
            return picker::message("查看目录", &["本机目录已变化。".into()]);
        }
        let mut cmd = Command::new("/bin/ls");
        cmd.args(["-la", "--"]).arg(&e.0);
        return run_v("ls", &mut cmd, "查看目录");
    }
    let title = ["查看文件", "并排对比"][usize::from(diff)];
    let mut local = match chezmoi::local_file(e) {
        Ok(file) => file,
        Err(err) => return picker::message(title, &[format!("无法打开本机文件 · {err}")]),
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
        .map_err(|x| io::Error::other(crate::claude_install::reason(&x)))?;
    let res = (|| -> io::Result<()> {
        let mut opt = fs::OpenOptions::new();
        opt.write(true).create_new(true).mode(0o600);
        io::copy(&mut local, &mut opt.open(dir.join("本机文件"))?)?;
        opt.open(dir.join("托管内容"))?.write_all(&desired)?;
        let mut vim = Command::new("/usr/bin/vim");
        let tail = [
            "--cmd",
            "set encoding=utf-8 nomodeline shortmess+=F",
            "--",
            "本机文件",
            "托管内容",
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
            "拒绝未指定目标的 apply。全量 apply 已停用。".into()
        } else {
            format!("拒绝未指定目标的 {}。可查询：mo config list", verb.info().0)
        };
        return app::stop(&msg);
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
        return app::stop(&format!(
            "家目录路径不明确：\n{joined}\n可查询：mo config list"
        ));
    } else {
        let rows: Vec<_> = hits.iter().map(|x| vec![x.1.clone()]).collect();
        let Some(i) = picker::choose_one(&["家目录路径"], &rows, "多个家目录路径", 0)?
        else {
            return Ok(ExitCode::SUCCESS);
        };
        match ses.open_path(&util::disp(&hits[i].0)) {
            Ok(mut v) if v.len() == 1 => v.remove(0),
            Ok(_) => return app::stop("家目录路径不明确。"),
            Err(e) => return adapt(&e),
        }
    };
    if let Some(msg) = blocked(verb, &entry) {
        return app::stop(&msg);
    }
    perform(&ses, verb, &entry, preview)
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
    let head = (action, &e.2, "由 chezmoi 直接在所选单文件范围执行。");
    let ek: &[&str] = if vim { &["EDITOR"] } else { &[] };
    let op = Operation::new(head, (&launch, e.scope(), &args), (false, ek));
    let check = || match chezmoi::verify_before_write(e) {
        Ok(true) => Ok(()),
        Ok(false) => Err("已展示的计划已失效，未执行写入。请重新选择".into()),
        Err(err) => Err(chezmoi::error_reason(&err)),
    };
    let need_apply = Cell::new(false);
    let read = || -> Result<(bool, String), String> {
        let er = |x| chezmoi::error_reason(&x);
        let open = Session::open().and_then(|s| Ok((s.open_path(&util::disp(&e.0))?, s)));
        let (hits, s) = open.map_err(er)?;
        let disp = &e.1;
        let [fresh] = hits.as_slice() else {
            return Err(format!("精确成员不在 · {disp}"));
        };
        if verb == Verb::Forget {
            let tag = ["已放弃 forget", "仍受管理"][usize::from(fresh.5)];
            return Ok((!fresh.5, format!("{tag} · {disp}")));
        }
        let msg = format!("精确成员状态已变 · {disp}");
        util::ok_or(fresh.5 && fresh.4 == e.4, &msg)?;
        let cur = s.decorate(fresh).map_err(er)?;
        need_apply.set(cur.3.suggests_apply());
        let lbl = format!("{disp} · {}", cur.3.label());
        Ok((cur.3 != DiffState::Pending, lbl))
    };
    let (code, _) = op.run_plan(preview, check, Some(&read))?;
    if code == ExitCode::SUCCESS && need_apply.get() {
        let cmd = chezmoi::preview_line(&chezmoi::write_args("apply", e.scope(), &e.0));
        let tgt =
            e.1.strip_prefix("~/")
                .map_or_else(|| util::quote(&e.1), |r| format!("~/{}", util::quote(r)));
        let mo = format!("mo config apply {tgt}");
        let plain = || writeln!(io::stdout(), "下一步：{mo}\n对应命令：{cmd}");
        operation::suggestion("下一步 · 应用配置", None, &mo, &cmd, plain)?;
    }
    Ok(code)
}
fn render_detail(ses: &Session, e: &Entry) -> Result<(), AdapterError> {
    let ok = e.5 && e.4 == Kind::File && !e.7 && !e.6;
    let diff = if (ok && !chezmoi::path_ok(&e.0)) || e.3 != DiffState::Pending {
        ses.diff_text(e)?
    } else {
        String::new()
    };
    let k = &e.2;
    let obj = format!("{} · {} · {} · {}", k.manager, k.id, k.scope, e.1);
    let mut ls = vec![
        Pl::Section("对象"),
        Pl::Item(obj),
        Pl::Section("差异"),
        Pl::Item(e.3.label()),
    ];
    if diff.is_empty() && e.3 == DiffState::Pending {
        ls.push(Pl::Note(
            "差异待核验。未运行可能执行模板的 status 或 diff。".into(),
        ));
    } else if diff.trim().is_empty() {
        ls.push(Pl::Note("目标与本机没有差异正文。".into()));
    } else {
        ls.extend(diff.lines().map(|l| Pl::Text(l.to_owned())));
    }
    ls.push(Pl::Section("动作"));
    let acts = actions_for(e)
        .into_iter()
        .map(|v| Pl::Item(v.info().1.into()));
    ls.extend(acts);
    operation::panel(&format!("详情 · {}", e.1), &ls).map_err(|x| AdapterError::Text(x.to_string()))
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
        (true, _, _) => "链接解析不确定。已停止，未执行写入。",
        (_, true, _) => "目标路径在磁盘上是目录。已停止，未执行写入。",
        (_, _, Kind::Dir) if verb == Verb::Edit => "请选择目录下的具体文件来编辑。",
        (_, _, Kind::Dir) if verb == Verb::Add => "拒绝把目录当作 add 目标。未执行写入。",
        (_, _, Kind::Dir) if verb == Verb::Apply => {
            "拒绝把目录当作 apply 目标。apply 必须指向具体文件。"
        }
        (_, _, Kind::Dir) => return None,
        _ if !e.type_known() => "无法确认启动前的目标类型或祖先。未执行写入。",
        _ if verb != Verb::Add && !e.5 => {
            let v = verb.info().0;
            return Some(format!(
                "该路径未受管理。纳入用 mo config add。未执行 {v}。"
            ));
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
        e @ AdapterError::Text(_) => app::stop(&chezmoi::error_reason(e)),
    }
}
