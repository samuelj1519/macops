use crate::terminal::presentation::{self as ui, Tone};
use crate::{cli::Cli, output};
use clap::{
    Arg, ArgAction, ColorChoice, Command, CommandFactory as _, Parser as _, error::ErrorKind,
};
use std::io::{self, IsTerminal as _, Write as _};
use std::{fmt::Write as _, process::ExitCode};

pub(crate) const VERCEL_UPDATE_SCOPE: &str =
    "Vercel Skills CLI 更新时可能在其他已检测到的工具目录新建技能链接或副本。";
const HDR: &str = "用法\n占位符换成 list 里的实际值。加 --preview 只打印命令不执行。\n";
const ERRS: &str = "error:=错误：\nUsage:=用法：\n\
    For more information, try '--help'.=查看用法请运行 --help 或 mo tldr。\n\
    unrecognized subcommand=未知子命令\nunexpected argument=多余参数\n\
    the following required arguments were not provided:=缺少必填参数：\n\
    cannot be used with=不能同时使用：\ninvalid value=参数值无效\n\
    tip: a similar subcommand exists:=提示：相近子命令：\n\
    tip: a similar argument exists:=提示：相近选项：";

pub(crate) fn parse() -> Result<Cli, ExitCode> {
    let err = match Cli::try_parse() {
        Ok(cli) => return Ok(cli),
        Err(e) => e,
    };
    match err.kind() {
        ErrorKind::DisplayVersion => {
            let _ = err.print();
            Err(ExitCode::SUCCESS)
        }
        ErrorKind::DisplayHelp | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand => {
            if let Err(h) = stamped().try_get_matches() {
                let _ = h.print();
            }
            Err(ExitCode::SUCCESS)
        }
        _ => {
            let pairs = ERRS.lines().filter_map(|l| l.split_once('='));
            let m = pairs.fold(err.to_string(), |s, (a, b)| s.replace(a, b));
            let _ = writeln!(io::stderr(), "{}", output::sanitize(m.trim_end(), true));
            Err(ExitCode::from(2))
        }
    }
}
pub(crate) fn show(path: &[String]) -> io::Result<ExitCode> {
    match page(path) {
        Ok(t) => writeln!(io::stdout(), "{t}").map(|()| ExitCode::SUCCESS),
        Err(m) => {
            let clean = output::sanitize(&m, false);
            writeln!(io::stderr(), "{clean}").map(|()| ExitCode::from(2))
        }
    }
}
pub(crate) fn stamped() -> Command {
    let col = color();
    let mut cmd = stamp(Cli::command(), &[], false, col);
    cmd.build();
    fix_help(cmd, col, false)
}
pub(crate) fn page(path: &[String]) -> Result<String, String> {
    let root = Cli::command();
    let (mut names, mut prev, mut cmd) = (vec!["mo".to_owned()], false, &root);
    for raw in path {
        let hit = |s: &&Command| s.get_name() == raw || s.get_all_aliases().any(|a| a == raw);
        let Some(c) = cmd.get_subcommands().find(hit) else {
            names.push(output::sanitize(raw, false));
            return Err(format!("mo · 没有这个命令：{}", names.join(" ")));
        };
        prev |= g_prev(cmd);
        names.push(c.get_name().to_owned());
        cmd = c;
    }
    let (col, mut out) = (color(), String::from(HDR));
    for (u, ab, af) in entries(cmd, &names, prev) {
        let _ = writeln!(out, "\n  {u}");
        if !ab.is_empty() {
            let _ = writeln!(out, "    {ab}");
        }
        for l in af.lines().filter(|l| !l.is_empty()) {
            let _ = writeln!(out, "    {}", ui::paint(l, Tone::Warning, col));
        }
    }
    Ok(out.trim_end().to_owned())
}
fn flag(id: &'static str, s: char, act: ArgAction, h: &'static str) -> Arg {
    Arg::new(id)
        .short(s)
        .long(id)
        .action(act)
        .help_heading("选项")
        .help(h)
}
fn base(cmd: Command, col: bool, tpl: &'static str) -> Command {
    let cc = [ColorChoice::Never, ColorChoice::Always][usize::from(col)];
    let c = cmd.color(cc).help_template(tpl);
    c.subcommand_help_heading("子命令")
        .subcommand_value_name("子命令")
}
fn stamp(command: Command, parents: &[String], inherited: bool, col: bool) -> Command {
    let root = parents.is_empty();
    let mut path = parents.to_vec();
    path.push(if root { "mo" } else { command.get_name() }.into());
    let prev = inherited || g_prev(&command);
    let block = if root {
        index_block(&command, col)
    } else {
        let mut b = String::from(HDR);
        for (u, _, _) in entries(&command, &path, prev) {
            let _ = writeln!(b, "  {u}");
        }
        b
    };
    let subs: Vec<String> = command
        .get_subcommands()
        .map(|s| s.get_name().into())
        .collect();
    let no_pos = command.get_positionals().next().is_none();
    let tpl = [
        "{before-help}{about-with-newline}\n{all-args}{after-help}",
        "{before-help}{about-with-newline}\n选项:\n{options}{after-help}",
    ][usize::from(root)];
    let mut cmd = base(command, col, tpl).before_help(block).mut_args(|a| {
        let h = ["选项", "参数"][usize::from(a.is_positional())];
        if a.get_help_heading().is_some() {
            a
        } else {
            a.help_heading(h)
        }
    });
    let h_arg = flag("help", 'h', ArgAction::Help, "查看用法和参数");
    cmd = cmd.disable_help_flag(true).arg(h_arg);
    if root {
        let v = flag("version", 'V', ArgAction::Version, "显示版本");
        cmd = cmd.disable_version_flag(true).arg(v);
    }
    if let Some(n) = note(&path) {
        cmd = cmd.after_help(ui::paint(n, Tone::Warning, col));
    }
    if no_pos {
        cmd = cmd.disable_help_subcommand(false);
    }
    for n in subs {
        let p = path.clone();
        cmd = cmd.mut_subcommand(n, |s| stamp(s, &p, prev, col));
    }
    cmd
}
fn fix_help(mut cmd: Command, col: bool, inside: bool) -> Command {
    let is_h = cmd.get_name() == "help";
    if inside || is_h {
        let b = base(cmd, col, "{about-with-newline}\n{all-args}");
        cmd = b.mut_args(|a| match a.get_id().as_str() {
            "subcommand" => a
                .help("要查看的子命令")
                .help_heading("参数")
                .value_name("子命令"),
            "help" => a.help("查看用法和参数").help_heading("选项"),
            _ => a.help_heading("选项"),
        });
        if is_h {
            cmd = cmd.about("查看本命令或其中某个子命令的用法");
        }
    }
    cmd.mut_subcommands(|s| fix_help(s, col, inside || is_h))
}
fn color() -> bool {
    let term = std::env::var_os("TERM").is_some_and(|t| !t.is_empty() && t != "dumb");
    io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty()) && term
}
fn g_prev(c: &Command) -> bool {
    let is_p = |a: &Arg| a.get_long() == Some("preview") && a.is_global_set();
    c.get_arguments().any(is_p)
}
fn kids(c: &Command) -> Vec<&Command> {
    let keep = |s: &&Command| !s.is_hide_set() && s.get_name() != "help";
    c.get_subcommands().filter(keep).collect()
}
fn about(c: &Command) -> String {
    c.get_about().map_or_else(String::new, ToString::to_string)
}
pub(crate) fn index_block(cmd: &Command, col: bool) -> String {
    let mut rows = Vec::new();
    for c in kids(cmd) {
        let (n, subs) = (c.get_name(), kids(c));
        let lbl = if subs.is_empty() {
            format!("mo {n}")
        } else {
            n.into()
        };
        rows.push((n, lbl, about(c)));
        for s in subs {
            rows.push((n, format!("  mo {n} {}", s.get_name()), about(s)));
        }
    }
    let mw = rows.iter().map(|(_, l, _)| ui::width(l)).max().unwrap_or(0);
    let (mut b, mut prev) = (String::from("用法\n"), None);
    for (g, l, d) in &rows {
        if prev.is_some_and(|p| p != *g) {
            b.push('\n');
        }
        prev = Some(*g);
        let pad = " ".repeat(mw.saturating_sub(ui::width(l)));
        let (pre, body) = l.split_at(l.len() - l.trim_start().len());
        let txt = ui::paint(body, Tone::Active, col);
        let _ = writeln!(b, "{pre}{txt}{pad}  {d}");
    }
    b
}
fn entries(cmd: &Command, path: &[String], inherited: bool) -> Vec<(String, String, &'static str)> {
    let subs = kids(cmd);
    if subs.is_empty() {
        let u = usage_line(path, cmd, inherited);
        return vec![(u, about(cmd), note(path).unwrap_or(""))];
    }
    let (prev, mut out) = (inherited || g_prev(cmd), Vec::new());
    for c in subs {
        let mut p = path.to_vec();
        p.push(c.get_name().into());
        out.extend(entries(c, &p, prev));
    }
    out
}
fn note(path: &[String]) -> Option<&'static str> {
    let ps: Vec<_> = path.iter().map(String::as_str).collect();
    match ps.as_slice() {
        ["mo", "app", "unuse"] => Some("--id 是配置中的请求，例如 node@22，不是已安装版本。"),
        ["mo", "app" | "agent", "uninstall"] => {
            Some("卸载 mise 已安装版本时，目标或 --id 写成工具标识@完整版本。")
        }
        ["mo", "cap", "pack", "native", "update"] | ["mo", "pack", "native", "update"] => {
            Some(VERCEL_UPDATE_SCOPE)
        }
        _ => None,
    }
}
fn usage_line(path: &[String], cmd: &Command, inherited: bool) -> String {
    let (mut parts, mut pos, mut flags, mut prev) =
        (path.to_vec(), Vec::new(), Vec::new(), inherited);
    for a in cmd.get_arguments() {
        let l = a.get_long();
        if a.is_hide_set() || l == Some("help") || a.get_short() == Some('h') {
            continue;
        }
        if l == Some("preview") {
            prev = true;
            continue;
        }
        if a.is_global_set() {
            continue;
        }
        let vals = a.get_possible_values();
        let ch: Vec<_> = vals
            .iter()
            .filter(|v| !v.is_hide_set())
            .map(clap::builder::PossibleValue::get_name)
            .collect();
        let body = if !ch.is_empty() && ch.len() <= 8 {
            ch.join("|")
        } else {
            let vn = a.get_value_names().and_then(|n| n.first());
            vn.map_or_else(|| a.get_id().as_str().to_uppercase(), ToString::to_string)
        };
        let many = matches!(a.get_action(), ArgAction::Append)
            || a.get_num_args().is_some_and(|r| r.max_values() > 1);
        let ph = format!("<{body}{}>", ["", "..."][usize::from(many)]);
        let req = a.is_required_set();
        let wrap = |s: String| if req { s } else { format!("[{s}]") };
        if l.is_none() && a.get_short().is_none() {
            pos.push((a.get_index().unwrap_or(0), wrap(ph)));
        } else if let Some(l) = l {
            let b = if a.get_action().takes_values() {
                format!("--{l} {ph}")
            } else {
                format!("--{l}")
            };
            flags.push((req, wrap(b)));
        }
    }
    pos.sort_by_key(|(i, _)| *i);
    parts.extend(pos.into_iter().map(|(_, t)| t));
    if prev {
        parts.push("[--preview]".into());
    }
    flags.sort_by_key(|(r, _)| !r);
    parts.extend(flags.into_iter().map(|(_, f)| f));
    parts.join(" ")
}
