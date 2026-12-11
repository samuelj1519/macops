//! 内联操作记录：单一竖轨与分隔线，原生子进程直管终端，所有输出均经 sanitize。

use super::picker::return_from_result as ret_result;
use super::presentation::{self as ui, PanelLine as Pl, Tone, paint};
use crate::output::sanitize;
use std::io::{self, IsTerminal as _, Write};
use std::{os::unix::process::ExitStatusExt as _, process::ExitStatus};

type Res = io::Result<()>;
type Fields<'a> = &'a [(&'a str, String)];
type JsonMap = serde_json::Map<String, serde_json::Value>;

fn interactive() -> bool {
    io::stdout().is_terminal() && ui::tty() && ui::columns() >= 16
}
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum OutputFormat {
    #[default]
    Text = 0,
    Json = 1,
    Tsv = 2,
}
impl OutputFormat {
    pub(crate) fn rows(self, mut out: impl Write, hdr: &[&str], rows: &[Vec<String>]) -> Res {
        match self {
            Self::Text => write!(out, "{}", ui::table(hdr, rows, ui::table_width())),
            Self::Tsv => {
                let cln = |s: &str| sanitize(&s.replace(['\t', '\n', '\r'], " "), false);
                let heads: Vec<String> = hdr.iter().map(|&s| s.into()).collect();
                for r in std::iter::once(&heads).chain(rows) {
                    let cs: Vec<_> = r.iter().map(|s| cln(s)).collect();
                    writeln!(out, "{}", cs.join("\t"))?;
                }
                Ok(())
            }
            Self::Json => {
                let kv = |(&k, v): (&&str, &String)| (k.into(), v.clone().into());
                let one = |r: &Vec<String>| hdr.iter().zip(r).map(kv).collect::<JsonMap>();
                let items: Vec<_> = rows.iter().map(one).collect();
                serde_json::to_writer(&mut out, &items).map_err(io::Error::other)?;
                writeln!(out)
            }
        }
    }
    pub(crate) fn emit(self, hdr: &[&str], rows: &[Vec<String>]) -> io::Result<bool> {
        if self != Self::Text {
            self.rows(io::stdout().lock(), hdr, rows)?;
        }
        Ok(self != Self::Text)
    }
}
fn emit(out: &mut dyn Write, val: &str, tone: Option<Tone>, rail_tone: Tone) -> Res {
    let (color, lim) = (ui::color(), ui::columns().saturating_sub(3).max(1));
    let rail = paint("▍ ", rail_tone, color);
    for line in sanitize(val, true).split('\n') {
        for part in ui::wrap_soft(line, lim) {
            let txt = tone.map_or_else(|| part.into(), |t| paint(part, t, color));
            writeln!(out, "{rail}{txt}")?;
        }
    }
    Ok(())
}
fn cmd_line(out: &mut dyn Write, cmd: &str) -> Res {
    let s = paint(&sanitize(cmd, false), Tone::Native, ui::color());
    writeln!(out, "{s}")
}
fn rule(out: &mut dyn Write, label: &str, tone: Tone) -> Res {
    let cols = ui::columns().saturating_sub(1).min(96);
    let lead = format!("── {} ", sanitize(label, false));
    let cnt = cols.saturating_sub(2 + ui::width(&lead));
    let line = if cnt == 0 {
        ui::fit(lead.trim_end(), cols - 2)
    } else {
        format!("{lead}{}", "─".repeat(cnt))
    };
    writeln!(out, "{}", paint(&format!("▍{line}"), tone, ui::color()))
}
fn srule(label: &str, tone: Tone, trail: bool) -> Res {
    if !interactive() {
        return Ok(());
    }
    let mut out = io::stdout().lock();
    rule(&mut out, label, tone)?;
    write!(out, "{}", ["", "\n"][usize::from(trail)])?;
    out.flush()
}
fn block(t: &str, rich: impl FnOnce(&mut dyn Write) -> Res, plain: impl FnOnce() -> Res) -> Res {
    if !interactive() {
        plain()?;
        return io::stdout().flush();
    }
    let mut out = io::stdout().lock();
    writeln!(out)?;
    emit(&mut out, t, Some(Tone::Emphasis), Tone::Active)?;
    rich(&mut out)?;
    out.flush()
}
fn body(out: &mut dyn Write, lines: &[Pl]) -> Res {
    for line in lines {
        match line {
            Pl::Section(t) => emit(out, t, Some(Tone::Emphasis), Tone::Muted)?,
            Pl::Item(t) | Pl::Text(t) | Pl::Note(t) => emit(out, t, None, Tone::Muted)?,
            Pl::Command(c) => cmd_line(out, c)?,
        }
    }
    Ok(())
}
pub(crate) fn preview(
    t: &str,
    fs: Fields<'_>,
    cmd: &str,
    ns: &[Pl],
    p: impl FnOnce() -> Res,
) -> Res {
    let rich = |out: &mut dyn Write| {
        let lim = ui::columns().saturating_sub(1).min(96).saturating_sub(2);
        emit(
            out,
            ui::field_table(fs, lim).trim_end_matches('\n'),
            None,
            Tone::Muted,
        )?;
        body(out, ns)?;
        rule(out, "原生命令", Tone::Native)?;
        cmd_line(out, cmd)
    };
    block(&format!("预览 · {t}"), rich, p)
}
pub(crate) fn suggestion(
    t: &str,
    b: Option<&str>,
    mo: &str,
    nat: &str,
    p: impl FnOnce() -> Res,
) -> Res {
    let rich = |out: &mut dyn Write| {
        b.map_or(Ok(()), |txt| emit(out, txt, None, Tone::Muted))?;
        emit(out, "mo 命令", Some(Tone::Emphasis), Tone::Muted)?;
        writeln!(out, "{}", sanitize(mo, false))?;
        rule(out, "建议的原生命令", Tone::Native)?;
        cmd_line(out, nat)
    };
    block(t, rich, p)
}
pub(crate) fn panel(title: &str, lines: &[Pl]) -> Res {
    let plain = || write!(io::stdout(), "{}", ui::plain_section(title, lines));
    block(title, |out| body(out, lines), plain)
}
pub(crate) fn end_menu_record() -> Res {
    srule("本次操作结束", Tone::Muted, true)
}
pub(crate) fn return_if_needed(ok: bool) -> Res {
    if ok { end_menu_record() } else { ret_result() }
}
pub(crate) fn native(tool: &str) -> Res {
    srule(&format!("原生输出 · {tool}"), Tone::Native, false)
}
pub(crate) fn end_native_view() -> Res {
    if interactive() {
        writeln!(io::stdout())
    } else {
        Ok(())
    }
}
pub(crate) fn query_output(tool: &str, out: &std::process::Output) -> Res {
    let last = out.stderr.last().or_else(|| out.stdout.last());
    if last.is_some() {
        srule(&format!("原生查询输出 · {tool}"), Tone::Native, false)?;
    }
    io::stdout().write_all(&out.stdout)?;
    io::stdout().flush()?;
    io::stderr().write_all(&out.stderr)?;
    if last.is_some_and(|&b| b != b'\n') {
        end_native_view()
    } else {
        Ok(())
    }
}
fn msg(mut out: impl Write, line: &str, tone: Option<Tone>) -> Res {
    if interactive() {
        emit(&mut out, line, tone, Tone::Muted)
    } else {
        writeln!(out, "{}", sanitize(line, true))
    }
}
fn headed(mut out: impl Write, title: &str, ht: Tone, line: &str, bt: Option<Tone>) -> Res {
    if interactive() {
        writeln!(out)?;
        emit(&mut out, title, Some(Tone::Emphasis), ht)?;
    }
    msg(out, line, bt)
}
pub(crate) fn status(st: ExitStatus) -> Res {
    let code = st.code().or_else(|| st.signal().map(|s| 128 + s));
    let warn = crate::util::interrupted(st) || code.is_none();
    let tone = [
        [Tone::Error, Tone::Warning][usize::from(warn)],
        Tone::Success,
    ][usize::from(st.success())];
    let f = |n| format!("本次操作退出状态 {n}");
    let line = code.map_or_else(|| "原生退出状态未知".into(), f);
    headed(io::stdout(), "结果", tone, &line, Some(tone))
}
pub(crate) fn unknown(out: impl Write, line: &str) -> Res {
    headed(out, "结果", Tone::Warning, line, Some(Tone::Warning))
}
pub(crate) fn fact(line: &str) -> Res {
    msg(io::stdout(), line, None)
}
pub(crate) fn changed(line: &str) -> Res {
    msg(io::stdout(), line, Some(Tone::Success))
}
pub(crate) fn pending(line: &str) -> Res {
    msg(io::stdout(), line, Some(Tone::Warning))
}
pub(crate) fn warning(line: &str) -> Res {
    msg(io::stderr(), line, Some(Tone::Warning))
}
pub(crate) fn error(line: &str) -> Res {
    headed(io::stderr(), "错误", Tone::Error, line, None)
}
pub(crate) fn native_required(reason: &str, cmd: &str) -> Res {
    let (r, c) = (sanitize(reason, true), sanitize(cmd, false));
    writeln!(io::stderr(), "{r}\n原生命令\n{c}")
}

#[cfg(test)]
#[path = "../../tests/unit/operation.rs"]
mod tests;
