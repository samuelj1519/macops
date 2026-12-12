//! Width-aware text tables, panels, and terminal styling.

use crate::i18n;
use crate::output::sanitize;
use std::{env::var_os, fmt::Write as _, io::IsTerminal as _};
use unicode_segmentation::UnicodeSegmentation as _;
use unicode_width::UnicodeWidthStr;

type Row = Vec<String>;
type Hdr<'a> = &'a [&'a str];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tone {
    Active,
    Native,
    Emphasis,
    Success,
    Warning,
    Error,
    Muted,
}
pub(crate) fn interactive() -> bool {
    std::io::stdout().is_terminal()
        && std::io::stderr().is_terminal()
        && var_os("TERM").is_some_and(|t| !t.is_empty() && t != "dumb")
        && crate::cli::output_format() == crate::terminal::operation::OutputFormat::Text
}
pub(crate) fn tty() -> bool {
    std::io::stdin().is_terminal() && interactive()
}
pub(crate) fn color() -> bool {
    interactive() && var_os("NO_COLOR").is_none_or(|v| v.is_empty())
}
pub(crate) fn paint(text: &str, tone: Tone, color: bool) -> String {
    const CODES: [&str; 7] = ["36", "35", "1", "32", "33", "31", "90"];
    if color {
        format!("\x1b[{}m{text}\x1b[0m", CODES[tone as usize])
    } else {
        text.into()
    }
}
pub(crate) fn width(text: &str) -> usize {
    text.graphemes(true).map(UnicodeWidthStr::width).sum()
}
pub(super) fn plain_width(mut rest: &str) -> usize {
    let mut total = 0;
    while let Some(esc) = rest.find('\x1b') {
        total += width(&rest[..esc]);
        let after = &rest[esc + 1..];
        rest = after.find('m').map_or("", |end| &after[end + 1..]);
    }
    total + width(rest)
}
pub(super) fn wrap_notes(notes: &[String], cols: usize, cap: usize) -> Row {
    let mut out = Vec::new();
    for note in notes {
        for part in wrap_soft(&sanitize(note, false), cols) {
            if out.len() >= cap {
                return out;
            }
            out.push(part.to_owned());
        }
    }
    out
}
fn prefix_len(text: &str, cols: usize) -> usize {
    if width(text) <= cols {
        return text.len();
    }
    let (mut rem, mut len) = (cols, 0);
    for g in text.graphemes(true) {
        let gw = UnicodeWidthStr::width(g);
        if gw > rem {
            break;
        }
        (rem, len) = (rem - gw, len + g.len());
    }
    len
}
pub(crate) fn wrapped_len(text: &str, cols: usize) -> usize {
    if text.is_empty() || cols == 0 {
        return 0;
    }
    let end = prefix_len(text, cols);
    if end != 0 {
        return end;
    }
    let mut last = text.chars().next().map_or(0, char::len_utf8);
    for (idx, _) in text.char_indices().skip(1).chain([(text.len(), ' ')]) {
        if width(&text[..idx]) > cols {
            break;
        }
        last = idx;
    }
    last
}
pub(crate) fn soft_wrap_len(text: &str, cols: usize) -> usize {
    let end = wrapped_len(text, cols);
    if end >= text.len() {
        return end;
    }
    let floor = end - end / 3;
    let brk = |c| matches!(c, ' ' | '/' | '-' | '_' | '.' | '@' | ':');
    let mut rev = text[..end]
        .char_indices()
        .rev()
        .take_while(|&(i, _)| i >= floor);
    rev.find_map(|(i, c)| brk(c).then_some(i + c.len_utf8()))
        .unwrap_or(end)
}
pub(crate) fn fit(text: &str, cols: usize) -> String {
    if width(text) <= cols {
        text.into()
    } else if cols == 0 {
        String::new()
    } else {
        format!("{}…", &text[..prefix_len(text, cols - 1)])
    }
}
pub(crate) fn fit_middle(text: &str, cols: usize) -> String {
    if width(text) <= cols || cols < 3 {
        return fit(text, cols);
    }
    let (budget, cap, mut tw, mut start) = (cols - 1, (cols - 1) / 2, 0, text.len());
    for (idx, g) in text.grapheme_indices(true).rev() {
        tw += UnicodeWidthStr::width(g);
        if tw > cap {
            break;
        }
        start = idx;
    }
    let tail = &text[start..];
    format!("{}…{tail}", &text[..prefix_len(text, budget - width(tail))])
}
pub(crate) fn columns() -> usize {
    usize::from(size().0)
}
pub(crate) fn size() -> (u16, u16) {
    let ok = |&(w, h): &(u16, u16)| w > 0 && h > 0;
    crossterm::terminal::size()
        .ok()
        .filter(ok)
        .unwrap_or((80, 24))
}
#[must_use]
pub fn table_width() -> usize {
    columns().saturating_sub(5).min(92)
}
fn column_widths(hdr: Hdr<'_>, rows: &[Row], lim: usize, min_w: &[usize]) -> Option<Vec<usize>> {
    let avail = lim.checked_sub(hdr.len().saturating_sub(1) * 2)?;
    let fm = |(i, l): (usize, &&str)| width(l).max(*min_w.get(i).unwrap_or(&2));
    let min: Vec<_> = hdr.iter().enumerate().map(fm).collect();
    if min.iter().sum::<usize>() > avail {
        return None;
    }
    let mut w = min.clone();
    for row in rows {
        for (cur, val) in w.iter_mut().zip(row) {
            *cur = (*cur).max(width(val).min(avail));
        }
    }
    let mut total: usize = w.iter().sum();
    while total > avail {
        let cmp = |&a: &usize, &b: &usize| w[a].cmp(&w[b]).then(b.cmp(&a));
        let best = (0..w.len()).filter(|&i| w[i] > min[i]).max_by(cmp)?;
        (w[best], total) = (w[best] - 1, total - 1);
    }
    Some(w)
}
fn pad_row(out: &mut String, cells: impl Iterator<Item = impl AsRef<str>>, widths: &[usize]) {
    for (idx, (val, col)) in cells.zip(widths).enumerate() {
        let val = val.as_ref();
        out.push_str(val);
        if idx + 1 < widths.len() {
            out.push_str(&" ".repeat(col.saturating_sub(width(val)) + 2));
        }
    }
    out.push('\n');
}
fn clean_rows(rows: &[Row]) -> Vec<Row> {
    let one = |r: &Row| r.iter().map(|v| sanitize(v, false)).collect();
    rows.iter().map(one).collect()
}
pub(super) fn picker_labels(h: Hdr<'_>, rows: &[Row], lim: usize, min: &[usize]) -> (String, Row) {
    let (rows, k) = (clean_rows(rows), usize::from(!h.is_empty()));
    let fit_n = |n| column_widths(&h[..n], &rows, lim, min).map(|w| (&h[..n], w));
    let (hdr, widths) = (1..=h.len())
        .rev()
        .find_map(fit_n)
        .unwrap_or((&h[..k], vec![lim; k]));
    let mut head = String::new();
    pad_row(&mut head, hdr.iter().copied(), &widths);
    head.pop();
    let one = |r: &Row| {
        let mut line = String::new();
        let cells = r.iter().zip(&widths).map(|(c, w)| fit(c, *w));
        pad_row(&mut line, cells, &widths);
        line.pop();
        line
    };
    (head, rows.iter().map(one).collect())
}
#[must_use]
pub fn table(headers: Hdr<'_>, rows: &[Row], budget: usize) -> String {
    wrapped_table(headers, rows, budget, &[], true)
}
pub(super) fn field_table(fields: &[(&str, String)], lim: usize) -> String {
    let rows: Vec<_> = fields
        .iter()
        .map(|(k, v)| vec![(*k).into(), v.clone()])
        .collect();
    wrapped_table(&["", ""], &rows, lim, &[8, 12], false)
}
pub(super) fn wrap_soft(mut rest: &str, room: usize) -> Vec<&str> {
    let mut parts = Vec::new();
    loop {
        let (part, tail) = rest.split_at(soft_wrap_len(rest, room));
        parts.push(part);
        if tail.is_empty() || part.is_empty() {
            return parts;
        }
        rest = tail;
    }
}
pub(crate) fn wrapped_table(h: Hdr<'_>, rs: &[Row], lim: usize, min: &[usize], hd: bool) -> String {
    if rs.is_empty() {
        return format!("{}\n", i18n::t("presentation.no_records"));
    }
    let (rows, mut out) = (clean_rows(rs), String::new());
    let Some(widths) = column_widths(h, &rows, lim, min) else {
        let lab = h.iter().map(|s| width(s)).max().unwrap_or(0);
        let (room, hang) = (lim.saturating_sub(lab + 2), " ".repeat(lab + 2));
        for (idx, row) in rows.iter().enumerate() {
            if !hd {
                let _ = writeln!(out, "{}", row.join("  "));
                continue;
            }
            if idx > 0 {
                out.push('\n');
            }
            for (name, val) in h.iter().zip(row) {
                let lead = format!("{name}{}  ", " ".repeat(lab - width(name)));
                let ps = if room < 8 {
                    vec![val.as_str()]
                } else {
                    wrap_soft(val, room)
                };
                for (pos, part) in ps.into_iter().enumerate() {
                    let pre = [hang.as_str(), lead.as_str()][usize::from(pos == 0)];
                    let _ = writeln!(out, "{pre}{part}");
                }
            }
        }
        return out;
    };
    if hd {
        pad_row(&mut out, h.iter().copied(), &widths);
        pad_row(&mut out, widths.iter().map(|w| "─".repeat(*w)), &widths);
    }
    for row in &rows {
        let mut rem: Vec<_> = row.iter().take(widths.len()).map(String::as_str).collect();
        while {
            let cells = rem.iter_mut().zip(&widths).map(|(r, c)| {
                let (cell, tail) = r.split_at(soft_wrap_len(r, (*c).max(1)));
                *r = tail;
                cell
            });
            pad_row(&mut out, cells, &widths);
            rem.iter().any(|p| !p.is_empty())
        } {}
    }
    out
}
pub(crate) fn matrix_lines(corner: &str, cols: Hdr<'_>, rows: &[(String, Row)], lim: usize) -> Row {
    let cln = |v: &str| sanitize(v, false);
    let cols: Row = cols.iter().map(|c| cln(c)).collect();
    let one = |(n, cs): &(String, Row)| (cln(n), cs.iter().map(|v| cln(v)).collect::<Row>());
    let rows: Vec<_> = rows.iter().map(one).collect();
    let mut cw: Vec<_> = cols.iter().map(|c| width(c)).collect();
    for (_, cs) in &rows {
        for (w, c) in cw.iter_mut().zip(cs) {
            *w = (*w).max(width(c));
        }
    }
    let grid: usize = cw.iter().map(|w| w + 2).sum();
    let max_n = rows.iter().map(|(n, _)| width(n)).max().unwrap_or(0);
    let nat = max_n.max(width(corner));
    let nw = nat.min(lim.saturating_sub(grid));
    if grid > lim || nw < nat.min(8) {
        let mut out = Vec::new();
        for (name, cs) in &rows {
            let body: Row = cols
                .iter()
                .zip(cs)
                .map(|(c, v)| format!("{c} {v}"))
                .collect();
            out.push(fit_middle(name, lim.max(1)));
            let w = lim.saturating_sub(2).max(1);
            for p in wrap_soft(&body.join(" · "), w) {
                if !p.is_empty() {
                    out.push(format!("  {}", p.trim_start()));
                }
            }
        }
        return out;
    }
    let fmt = |name: &str, cs: &[String]| {
        let fnm = fit_middle(name, nw);
        let mut line = format!("{fnm}{}", " ".repeat(nw - width(&fnm)));
        for (i, &w) in cw.iter().enumerate() {
            let c = cs.get(i).map_or("", String::as_str);
            let p = w.saturating_sub(width(c));
            let _ = write!(line, "  {}{c}{}", " ".repeat(p / 2), " ".repeat(p - p / 2));
        }
        line.trim_end().to_owned()
    };
    let mut out = vec![fmt(corner, &cols)];
    out.extend(rows.iter().map(|(n, cs)| fmt(n, cs)));
    out
}
/// Hoists common pack metadata + root once, then column-aligns members (2-col with tags, 1..=3 cols when uniform).
pub(crate) fn aligned_members(
    root: &str,
    meta: &str,
    items: &[(String, String)],
    lim: usize,
) -> Row {
    let (lim, cln) = (lim.max(1), |v: &str| sanitize(v, false));
    let root_lbl = i18n::t("presentation.root_dir");
    let pad = width(root_lbl) + 2;
    let rv = fit_middle(&cln(root), lim.saturating_sub(pad).max(1));
    let mut out = vec![fit(&cln(meta), lim), fit(&format!("{root_lbl}  {rv}"), lim)];
    if items.is_empty() {
        return out;
    }
    out.push(String::new());
    let rows: Vec<_> = items.iter().map(|(n, t)| (cln(n), cln(t))).collect();
    let max_n = rows.iter().map(|(n, _)| width(n)).max().unwrap_or(0);
    if rows.iter().any(|(_, t)| !t.is_empty()) {
        let (nw, tw) = (
            max_n.min(lim.saturating_sub(4).max(1)),
            lim.saturating_sub(max_n.min(lim.saturating_sub(4).max(1)) + 2),
        );
        for (n, t) in &rows {
            let l = fit_middle(n, nw);
            let p = " ".repeat(nw.saturating_sub(width(&l)));
            out.push(if t.is_empty() || tw == 0 {
                l
            } else {
                format!("{l}{p}  {}", fit(t, tw))
            });
        }
        return out;
    }
    let cell = max_n.min(lim).max(1);
    let nc = ((lim + 3) / (cell + 3)).clamp(1, 3);
    let cw = if nc == 1 {
        lim
    } else {
        cell.min(lim.saturating_sub(3 * (nc - 1)) / nc).max(1)
    };
    for chunk in rows.chunks(nc) {
        let mut line = String::new();
        for (i, (n, _)) in chunk.iter().enumerate() {
            let f = fit_middle(n, cw);
            line.push_str(&f);
            if i + 1 < chunk.len() {
                let _ = write!(line, "{}   ", " ".repeat(cw.saturating_sub(width(&f))));
            }
        }
        out.push(line);
    }
    out
}
#[derive(Clone, Debug)]
pub enum PanelLine {
    Section(&'static str),
    Item(String),
    Command(String),
    Note(String),
    Text(String),
}
pub(super) fn plain_section(title: &str, lines: &[PanelLine]) -> String {
    let mut out = format!("{}\n", sanitize(title, false));
    for (idx, line) in lines.iter().enumerate() {
        let (pre, txt) = match line {
            PanelLine::Section(t) => (["\n◆ ", "◆ "][usize::from(idx == 0)], *t),
            PanelLine::Item(t) | PanelLine::Text(t) => ("  ", t.as_str()),
            PanelLine::Command(t) => ("  $ ", t.as_str()),
            PanelLine::Note(t) => ("    ", t.as_str()),
        };
        let _ = writeln!(out, "{pre}{}", sanitize(txt, false));
    }
    out
}

#[cfg(test)]
#[path = "../../tests/unit/presentation.rs"]
mod tests;
