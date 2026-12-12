use crate::terminal::presentation::{self as ui, Tone};
use crate::{cli::Cli, i18n, i18n::t, output};
use clap::error::ErrorKind;
use clap::{Arg, ArgAction, ColorChoice, Command, CommandFactory as _, Parser as _};
use std::io::{self, IsTerminal as _, Write as _};
use std::{fmt::Write as _, process::ExitCode};
pub(crate) fn vercel_update_scope() -> &'static str {
    t("help.note.vercel_update")
}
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
            let (raw_map, raw) = (t("help.clap_errors"), err.to_string());
            let miss_p =
                err.kind() == ErrorKind::MissingRequiredArgument && raw.contains("<HOME_PATH>");
            let code = [2, 4][usize::from(miss_p)];
            let pairs = raw_map.lines().filter_map(|l| l.split_once('='));
            let m = pairs.fold(raw, |s, (a, b)| s.replace(a, b));
            let _ = writeln!(io::stderr(), "{}", output::sanitize(m.trim_end(), true));
            Err(ExitCode::from(code))
        }
    }
}
pub(crate) fn localized_root() -> Command {
    localize_cmd(Cli::command(), &[], true)
}
pub(crate) fn stamped() -> Command {
    let term = std::env::var_os("TERM").is_some_and(|t| !t.is_empty() && t != "dumb");
    let no_col = std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty());
    let col = io::stdout().is_terminal() && no_col && term;
    let mut cmd = stamp(localized_root(), &[], false, col);
    cmd.build();
    fix_help(cmd, col, false)
}
fn localize_cmd(mut cmd: Command, parents: &[String], root: bool) -> Command {
    if !i18n::is_zh() {
        return cmd;
    }
    let mut path = parents.to_vec();
    let key = if root {
        "cli.cmd.mo".to_owned()
    } else {
        path.push(cmd.get_name().to_owned());
        format!("cli.cmd.{}", path.join("."))
    };
    if let Some(ab) = i18n::t_dyn(&key) {
        cmd = cmd.about(ab);
    }
    cmd = cmd.mut_args(|mut a| {
        if let Some(h) = i18n::t_dyn(&format!("cli.arg.{}", a.get_id().as_str())) {
            a = a.help(h);
        }
        if let Some(vn) = a.get_value_names().and_then(|v| v.first())
            && let Some(lv) = i18n::t_dyn(&format!("cli.val.{vn}"))
        {
            a = a.value_name(lv);
        }
        a
    });
    let subs: Vec<_> = cmd
        .get_subcommands()
        .map(|s| s.get_name().to_owned())
        .collect();
    for s in subs {
        cmd = cmd.mut_subcommand(s, |sub| localize_cmd(sub, &path, false));
    }
    cmd
}
fn flag(id: &'static str, s: char, act: ArgAction, h: &'static str) -> Arg {
    Arg::new(id)
        .short(s)
        .long(id)
        .action(act)
        .help_heading(t("help.options"))
        .help(h)
}
fn base(cmd: Command, col: bool, tpl: String) -> Command {
    let cc = [ColorChoice::Never, ColorChoice::Always][usize::from(col)];
    cmd.color(cc)
        .help_template(tpl)
        .subcommand_help_heading(t("help.subcommands"))
        .subcommand_value_name(t("help.subcommand_val"))
}
fn stamp(command: Command, parents: &[String], inherited: bool, col: bool) -> Command {
    let (root, mut path) = (parents.is_empty(), parents.to_vec());
    path.push(if root { "mo" } else { command.get_name() }.into());
    let prev = inherited
        || command
            .get_arguments()
            .any(|a| a.get_long() == Some("preview") && a.is_global_set());
    let block = if root {
        index_block(&command, col)
    } else {
        let mut b = String::from(t("help.usage_hdr"));
        for (u, _, _) in entries(&command, &path, prev) {
            let _ = writeln!(b, "  {u}");
        }
        b
    };
    let subs: Vec<String> = command
        .get_subcommands()
        .map(|s| s.get_name().into())
        .collect();
    let (no_pos, opt) = (
        command.get_positionals().next().is_none(),
        t("help.options"),
    );
    let tpl = if root {
        format!("{{before-help}}{{about-with-newline}}\n{opt}:\n{{options}}{{after-help}}")
    } else {
        "{before-help}{about-with-newline}\n{all-args}{after-help}".to_owned()
    };
    let mut cmd = base(command, col, tpl).before_help(block).mut_args(|a| {
        if a.get_help_heading().is_some() {
            return a;
        }
        let h = [opt, t("help.arguments")][usize::from(a.is_positional())];
        a.help_heading(h)
    });
    let h = flag("help", 'h', ArgAction::Help, t("help.help_flag"));
    cmd = cmd.disable_help_flag(true).arg(h);
    if root {
        let v = flag("version", 'V', ArgAction::Version, t("help.version_flag"));
        cmd = cmd.disable_version_flag(true).arg(v);
    }
    if let Some(n) = note(&path) {
        cmd = cmd.after_help(ui::paint(n, Tone::Warning, col));
    }
    if no_pos {
        cmd = cmd.disable_help_subcommand(false);
    }
    for n in subs {
        cmd = cmd.mut_subcommand(n, |s| stamp(s, &path, prev, col));
    }
    cmd
}
fn fix_help(mut cmd: Command, col: bool, inside: bool) -> Command {
    let is_h = cmd.get_name() == "help";
    if inside || is_h {
        let b = base(cmd, col, "{about-with-newline}\n{all-args}".to_owned());
        cmd = b.mut_args(|a| match a.get_id().as_str() {
            "subcommand" => a
                .help(t("help.help_subcmd_arg"))
                .help_heading(t("help.arguments"))
                .value_name(t("help.subcommand_val")),
            "help" => a.help(t("help.help_flag")).help_heading(t("help.options")),
            _ => a.help_heading(t("help.options")),
        });
        if is_h {
            cmd = cmd.about(t("help.help_cmd_about"));
        }
    }
    cmd.mut_subcommands(|s| fix_help(s, col, inside || is_h))
}
fn kids(c: &Command) -> Vec<&Command> {
    c.get_subcommands()
        .filter(|s| !s.is_hide_set() && s.get_name() != "help")
        .collect()
}
pub(crate) fn index_block(cmd: &Command, col: bool) -> String {
    let about = |c: &Command| c.get_about().map_or_else(String::new, ToString::to_string);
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
    let (mut b, mut prev) = (format!("{}\n", t("help.usage_title")), None);
    for (g, l, d) in &rows {
        if prev.is_some_and(|p| p != *g) {
            b.push('\n');
        }
        prev = Some(*g);
        let pad = " ".repeat(mw.saturating_sub(ui::width(l)));
        let (pre, body) = l.split_at(l.len() - l.trim_start().len());
        let _ = writeln!(b, "{pre}{}{pad}  {d}", ui::paint(body, Tone::Active, col));
    }
    b
}
fn entries(cmd: &Command, path: &[String], inherited: bool) -> Vec<(String, String, &'static str)> {
    let subs = kids(cmd);
    if subs.is_empty() {
        let ab = cmd
            .get_about()
            .map_or_else(String::new, ToString::to_string);
        return vec![(
            usage_line(path, cmd, inherited),
            ab,
            note(path).unwrap_or(""),
        )];
    }
    let prev = inherited
        || cmd
            .get_arguments()
            .any(|a| a.get_long() == Some("preview") && a.is_global_set());
    let mut out = Vec::new();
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
        ["mo", "app", "unuse"] => Some(t("help.note.app_unuse")),
        ["mo", "app" | "agent", "uninstall"] => Some(t("help.note.uninstall_mise")),
        ["mo", "pack", "native", "update"] => Some(vercel_update_scope()),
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
            let sp = format!(" {ph}");
            let suf = ["", sp.as_str()][usize::from(a.get_action().takes_values())];
            flags.push((req, wrap(format!("--{l}{suf}"))));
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
