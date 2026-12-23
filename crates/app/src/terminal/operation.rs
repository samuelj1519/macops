//! Inline operation transcript: single vertical rail and dividers, native subprocess owns the TTY, all output sanitized.
use super::picker::return_from_result as ret_result;
use super::presentation::{self as ui, PanelLine as Pl, Tone, paint};
use crate::i18n::{self, t, tf1};
use crate::output::sanitize;
use std::io::{self, IsTerminal as _, Write};
use std::{
    os::unix::process::ExitStatusExt as _,
    process::{ExitCode, ExitStatus},
};
type Res = io::Result<()>;
type Fields<'a> = &'a [(&'a str, String)];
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
                let items: Vec<_> = rows
                    .iter()
                    .map(|r| {
                        hdr.iter()
                            .zip(r)
                            .collect::<std::collections::BTreeMap<_, _>>()
                    })
                    .collect();
                serde_json::to_writer(&mut out, &items).map_err(io::Error::other)?;
                writeln!(out)
            }
        }
    }
    pub(crate) fn rows_keys(
        self,
        out: impl Write,
        ks: &[&'static str],
        rows: &[Vec<String>],
    ) -> Res {
        let f = if self == Self::Text { t } else { i18n::t_en };
        let hdr: Vec<&str> = ks.iter().map(|&k| f(k)).collect();
        self.rows(out, &hdr, rows)
    }
    pub(crate) fn emit_keys(self, keys: &[&'static str], rows: &[Vec<String>]) -> io::Result<bool> {
        if self != Self::Text {
            self.rows_keys(io::stdout().lock(), keys, rows)?;
        }
        Ok(self != Self::Text)
    }
}
pub(crate) fn emit_json(value: &serde_json::Value) -> Res {
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, value).map_err(io::Error::other)?;
    writeln!(out)
}
pub(crate) fn emit_structured(value: &serde_json::Value) -> Res {
    if crate::cli::output_format() == OutputFormat::Tsv {
        let mut out = io::stdout().lock();
        let cln = |s: &str| sanitize(&s.replace(['\t', '\n', '\r'], " "), false);
        writeln!(out, "Field\tValue")?;
        match value {
            serde_json::Value::Object(map) => {
                for (k, v) in map {
                    let raw = serde_json::to_string(v).map_err(io::Error::other)?;
                    writeln!(out, "{}\t{}", cln(k), cln(&raw))?;
                }
            }
            other => {
                let raw = serde_json::to_string(other).map_err(io::Error::other)?;
                writeln!(out, "result\t{}", cln(&raw))?;
            }
        }
        return Ok(());
    }
    emit_json(value)
}
fn emit_with(
    out: &mut dyn Write,
    val: &str,
    tone: Option<Tone>,
    rail_tone: Tone,
    color: bool,
    lim: usize,
) -> Res {
    let rail = paint("▍ ", rail_tone, color);
    for line in sanitize(val, true).split('\n') {
        for part in ui::wrap_soft(line, lim) {
            let txt = tone.map_or_else(|| part.into(), |t| paint(part, t, color));
            writeln!(out, "{rail}{txt}")?;
        }
    }
    Ok(())
}
fn emit(out: &mut dyn Write, val: &str, tone: Option<Tone>, rail_tone: Tone) -> Res {
    emit_with(
        out,
        val,
        tone,
        rail_tone,
        ui::color(),
        ui::columns().saturating_sub(3).max(1),
    )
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
    ttl: &str,
    fs: Fields<'_>,
    cmd: &str,
    ns: &[Pl],
    p: impl FnOnce() -> Res,
) -> Res {
    let rich = |out: &mut dyn Write| {
        let lim = ui::columns().saturating_sub(1).min(96).saturating_sub(2);
        let ft = ui::field_table(fs, lim);
        emit(out, ft.trim_end_matches('\n'), None, Tone::Muted)?;
        body(out, ns)?;
        rule(out, t("op.native_command"), Tone::Native)?;
        cmd_line(out, cmd)
    };
    block(&tf1("op.preview_title", "title", ttl), rich, p)
}
pub(crate) fn suggestion(
    ttl: &str,
    b: Option<&str>,
    mo: &str,
    nat: &str,
    p: impl FnOnce() -> Res,
) -> Res {
    let rich = |out: &mut dyn Write| {
        b.map_or(Ok(()), |txt| emit(out, txt, None, Tone::Muted))?;
        emit(out, t("op.mo_command"), Some(Tone::Emphasis), Tone::Muted)?;
        writeln!(out, "{}", sanitize(mo, false))?;
        rule(out, t("op.suggested_native_command"), Tone::Native)?;
        cmd_line(out, nat)
    };
    block(ttl, rich, p)
}
pub(crate) fn panel(title: &str, lines: &[Pl]) -> Res {
    let plain = || write!(io::stdout(), "{}", ui::plain_section(title, lines));
    block(title, |out| body(out, lines), plain)
}
pub(crate) fn end_menu_record() -> Res {
    srule(t("op.operation_end"), Tone::Muted, true)
}
pub(crate) fn return_if_needed(ok: bool) -> Res {
    if ok { end_menu_record() } else { ret_result() }
}
pub(crate) fn native(tool: &str) -> Res {
    srule(&tf1("op.native_output", "tool", tool), Tone::Native, false)
}
pub(crate) fn end_native_view() -> Res {
    if interactive() {
        writeln!(io::stdout())
    } else {
        Ok(())
    }
}
pub(crate) fn query_output(tool: &str, out: &std::process::Output) -> Res {
    if crate::cli::output_format() != OutputFormat::Text {
        for raw in [&out.stdout, &out.stderr]
            .into_iter()
            .filter(|s| !s.is_empty())
        {
            warning(String::from_utf8_lossy(raw).trim_end())?;
        }
        return Ok(());
    }
    let last = out.stderr.last().or_else(|| out.stdout.last());
    if last.is_some() {
        let lbl = tf1("op.native_query_output", "tool", tool);
        srule(&lbl, Tone::Native, false)?;
    }
    io::stdout().write_all(&out.stdout)?;
    io::stdout().flush()?;
    io::stderr().write_all(&out.stderr)?;
    if last.is_some_and(|&b| b != b'\n') {
        return end_native_view();
    }
    Ok(())
}
fn msg(mut out: impl Write, line: &str, tone: Option<Tone>) -> Res {
    if interactive() {
        return emit(&mut out, line, tone, Tone::Muted);
    }
    writeln!(out, "{}", sanitize(line, true))
}
fn headed(mut out: impl Write, title: &str, ht: Tone, line: &str, bt: Option<Tone>) -> Res {
    if interactive() {
        writeln!(out)?;
        emit(&mut out, title, Some(Tone::Emphasis), ht)?;
    }
    msg(out, line, bt)
}
fn status_line(st: ExitStatus) -> (Option<i32>, String) {
    let code = st.code().or_else(|| st.signal().map(|s| 128 + s));
    let unk = || t("op.exit_status_unknown").to_owned();
    let line = code.map_or_else(unk, |n| tf1("op.exit_status", "code", &n.to_string()));
    (code, line)
}
pub(crate) fn status(st: ExitStatus) -> Res {
    let (code, line) = status_line(st);
    let warn = crate::util::interrupted(st) || code.is_none();
    let fail = [Tone::Error, Tone::Warning][usize::from(warn)];
    let tone = [fail, Tone::Success][usize::from(st.success())];
    let h = t("op.result_heading");
    headed(io::stdout(), h, tone, &line, Some(tone))
}
fn verdict_result_to(
    mut out: impl Write,
    (rich, color, cols): (bool, bool, usize),
    verdict_tone: Tone,
    headline: &str,
    st: ExitStatus,
    notes: &[(Tone, String)],
    readback: Option<&str>,
) -> Res {
    let (_, exit_line) = status_line(st);
    if rich {
        let lim = cols.saturating_sub(3).max(1);
        writeln!(out)?;
        emit_with(
            &mut out,
            t("op.result_heading"),
            Some(Tone::Emphasis),
            verdict_tone,
            color,
            lim,
        )?;
        emit_with(
            &mut out,
            headline,
            Some(verdict_tone),
            Tone::Muted,
            color,
            lim,
        )?;
        for (tone, line) in notes {
            emit_with(&mut out, line, Some(*tone), Tone::Muted, color, lim)?;
        }
        emit_with(
            &mut out,
            &exit_line,
            Some(Tone::Muted),
            Tone::Muted,
            color,
            lim,
        )?;
        if let Some(rb) = readback {
            let clean = sanitize(rb, false);
            emit_with(&mut out, &clean, Some(Tone::Muted), Tone::Muted, color, lim)?;
        }
        return Ok(());
    }
    writeln!(out, "{}", sanitize(headline, true))?;
    for (_, line) in notes {
        writeln!(out, "{}", sanitize(line, true))?;
    }
    writeln!(out, "{}", sanitize(&exit_line, true))?;
    if let Some(rb) = readback {
        writeln!(out, "{}", sanitize(rb, false))?;
    }
    Ok(())
}
pub(crate) fn verdict_result(
    verdict_tone: Tone,
    headline: &str,
    st: ExitStatus,
    notes: &[(Tone, String)],
    readback: Option<&str>,
) -> Res {
    verdict_result_to(
        io::stdout(),
        (interactive(), ui::color(), ui::columns()),
        verdict_tone,
        headline,
        st,
        notes,
        readback,
    )
}
pub(crate) fn unknown(out: impl Write, line: &str) -> Res {
    headed(
        out,
        t("op.result_heading"),
        Tone::Warning,
        line,
        Some(Tone::Warning),
    )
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
pub(crate) fn stop_code(code: u8, reason: &str) -> io::Result<ExitCode> {
    error(&format!("mo · {}", sanitize(reason, true)))?;
    Ok(ExitCode::from(code))
}

pub(crate) fn stop(reason: &str) -> io::Result<ExitCode> {
    stop_code(1, reason)
}

pub(crate) fn error(line: &str) -> Res {
    headed(io::stderr(), t("op.error_heading"), Tone::Error, line, None)
}
pub(crate) fn native_required(reason: &str, cmd: &str) -> Res {
    let (r, c) = (sanitize(reason, true), sanitize(cmd, false));
    writeln!(io::stderr(), "{r}\n{}\n{c}", t("op.native_command"))
}
#[cfg(test)]
#[path = "../../tests/unit/operation.rs"]
mod tests;
