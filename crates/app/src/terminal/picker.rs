//! Keyboard selection engine for inline lists, tables, pagers, and action docks.

use super::presentation::{self as ui, Tone, fit, fit_middle, paint};
use crate::{i18n, output::sanitize, util::fuzzy_score};
use crossterm::event::{self, Event, KeyCode as Key, KeyEventKind, KeyModifiers};
use crossterm::terminal::{self, Clear, ClearType};
use crossterm::{cursor::MoveUp, execute};
use std::fmt::Write as _;
use std::io::{self, ErrorKind::NotConnected, IsTerminal as _, Write};

type Res<T> = io::Result<T>;
type Opt = Res<Option<usize>>;
type Row = Vec<String>;
type Ids = Vec<usize>;
type Hdr<'a> = &'a [&'a str];
type ScoreFn<'a> = &'a dyn Fn(usize, &str) -> Option<i32>;
type ShortFn<'a> = &'a dyn Fn(&str) -> Option<Ids>;
type TickRes<T> = (Option<Row>, Option<T>);
type ErrLock = io::StderrLock<'static>;

struct Term(
    #[allow(
        dead_code,
        reason = "RAII guard restoring terminal signal handlers on drop"
    )]
    super::SignalHold,
    bool,
    ErrLock,
    Ids,
    u16,
);
impl Term {
    fn clear(&mut self, cols: u16) -> Res<()> {
        if self.3.is_empty() {
            return Ok(());
        }
        let wid = usize::from(cols).max(1);
        let rows: usize = self.3.drain(..).map(|w| w.div_ceil(wid).max(1)).sum();
        let up = MoveUp(u16::try_from(rows).unwrap_or(u16::MAX));
        execute!(self.2, up, Clear(ClearType::FromCursorDown))
    }
}
impl Drop for Term {
    fn drop(&mut self) {
        let _ = self.clear(self.4);
        let _ = self.1.then(terminal::disable_raw_mode);
    }
}
fn session<T>(mut tick: impl FnMut((u16, u16), Option<Key>) -> TickRes<T>) -> Res<Option<T>> {
    if !io::stdin().is_terminal() {
        return Err(io::Error::new(
            NotConnected,
            i18n::t("picker.interactive_required"),
        ));
    }
    let sig = super::SignalHold::enter()?;
    let rest = !terminal::is_raw_mode_enabled()?;
    if rest {
        terminal::enable_raw_mode()?;
    }
    let (mut sz, mut ev) = (ui::size(), None);
    let mut term = Term(sig, rest, io::stderr().lock(), vec![], sz.0);
    loop {
        let (frame, done) = tick(sz, ev.take());
        if done.is_some() {
            return Ok(done);
        }
        if let Some(lines) = frame {
            term.clear(term.4)?;
            term.4 = sz.0;
            for t in &lines {
                term.3.push(ui::plain_width(t));
                write!(term.2, "{t}\r\n")?;
            }
            term.2.flush()?;
        }
        loop {
            match event::read()? {
                Event::Resize(c, r) => {
                    term.clear(c)?;
                    sz = (c.max(1), r.max(1));
                    break;
                }
                Event::Key(k) if matches!(k.kind, KeyEventKind::Press | KeyEventKind::Repeat) => {
                    let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
                    ev = Some(match (ctrl, k.code) {
                        (true, Key::Char('c' | 'd')) => return Ok(None),
                        (true, Key::Char('j')) => Key::Enter,
                        (_, code) => code,
                    });
                    break;
                }
                _ => {}
            }
        }
    }
}
fn frame_box(head: (&str, &str), mut body: Row, hint: (&str, Tone), w: usize, col: bool) -> Row {
    let dye = |s: &str, t| paint(s, t, col);
    if !head.0.is_empty() {
        let lim = w.saturating_sub(3 + ui::width(head.1));
        let ttl = dye(&fit_middle(&sanitize(head.0, false), lim), Tone::Emphasis);
        let (l, r) = (dye("╭─", Tone::Muted), dye(head.1, Tone::Muted));
        body.insert(0, format!("{l} {ttl}{r}"));
    }
    let msg = dye(&fit(hint.0, w.saturating_sub(2)), hint.1);
    body.push(format!("{} {msg}", dye("╰", Tone::Muted)));
    body
}
pub(crate) fn return_from_result() -> Res<()> {
    if !(io::stdout().is_terminal() && ui::tty()) {
        return Ok(());
    }
    super::operation::end_menu_record()?;
    let col = ui::color();
    session(|(c, _), key| match key {
        Some(Key::Enter | Key::Esc | Key::Char('q')) => (None, Some(())),
        Some(_) => (None, None),
        None => {
            let line = fit(
                i18n::t("picker.return_hint"),
                usize::from(c.saturating_sub(1)),
            );
            (Some(vec![paint(&line, Tone::Active, col)]), None)
        }
    })?;
    Ok(())
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ActionItem {
    pub(crate) key: Option<char>,
    pub(crate) label: String,
    pub(crate) preview: Option<String>,
    pub(crate) danger: bool,
}
impl ActionItem {
    pub(crate) fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            ..Self::default()
        }
    }
    pub(crate) fn key(mut self, key: char) -> Self {
        self.key = Some(key);
        self
    }
    pub(crate) fn preview(mut self, pre: impl Into<String>) -> Self {
        self.preview = Some(pre.into());
        self
    }
    pub(crate) fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Flow {
    Stay,
    Reload,
    #[allow(dead_code, reason = "domain browse loops exit after actions")]
    Exit,
}
#[derive(Clone, Copy)]
struct Spec<'a>(&'a str, &'a [String], &'a [ActionItem], bool, bool);
pub(crate) fn browse_table<T>(
    p: &str,
    h: Hdr<'_>,
    root: bool,
    mut load: impl FnMut() -> Res<Vec<T>>,
    row: impl Fn(&T) -> Row,
    mut open: impl FnMut(&T) -> Res<Flow>,
) -> Res<()> {
    let (mut items, mut focus, cfg) = (load()?, 0, Spec(p, &[], &[], false, root));
    while !items.is_empty() {
        let rows: Vec<_> = items.iter().map(&row).collect();
        let Some(idx) = pick_table(h, &rows, cfg, focus, &[])? else {
            break;
        };
        focus = idx;
        match open(&items[idx])? {
            Flow::Stay => {}
            Flow::Reload => (items, focus) = (load()?, focus.min(items.len().saturating_sub(1))),
            Flow::Exit => break,
        }
    }
    Ok(())
}
pub(crate) fn choose_one(hdr: Hdr<'_>, rows: &[Row], prompt: &str, init: usize) -> Opt {
    pick_table(hdr, rows, Spec(prompt, &[], &[], false, false), init, &[])
}
pub(crate) fn choose_row(hdr: Hdr<'_>, rows: &[Row], prompt: &str) -> Opt {
    choose_one(hdr, rows, prompt, 0)
}
pub(crate) fn choose_named_row(hdr: Hdr<'_>, rows: &[Row], prompt: &str) -> Opt {
    let f = |r: &Row| r.first().map(|s| ui::width(&sanitize(s, false)));
    let min = [rows.iter().filter_map(f).max().unwrap_or(0)];
    pick_table(hdr, rows, Spec(prompt, &[], &[], false, false), 0, &min)
}
pub(crate) fn dock(notes: &[String], actions: &[ActionItem], prompt: &str) -> Opt {
    let pick = |acts: &[ActionItem]| -> Opt {
        let fmt = |a: &ActionItem| {
            a.key
                .map_or_else(|| a.label.clone(), |k| format!("{k}  {}", a.label))
        };
        let labels: Row = acts.iter().map(fmt).collect();
        let cfg = Spec(prompt, notes, acts, false, false);
        let sc = |i: usize, q: &str| fuzzy_score(q, &acts[i].label);
        let got = run_picker(&labels, (&cfg, None, 0), None, &sc)?;
        Ok(got.into_iter().next())
    };
    let (w, h) = ui::size();
    let cap = usize::from(h).saturating_sub(4 + actions.len()).max(1);
    if ui::wrap_notes(notes, usize::from(w.saturating_sub(3)), cap + 1).len() <= cap {
        return pick(actions);
    }
    let (count, mut acts) = (actions.len(), actions.to_vec());
    acts.push(ActionItem::new(i18n::t("picker.view_full_info")));
    loop {
        match pick(&acts)? {
            Some(sel) if sel == count => message(prompt, notes)?,
            sel => return Ok(sel),
        }
    }
}
pub(crate) fn page(notes: &[String], labels: &[String], prompt: &str) -> Opt {
    let acts: Vec<_> = labels.iter().map(ActionItem::new).collect();
    dock(notes, &acts, prompt)
}
/// Select rows by keyboard. Empty means cancelled.
///
/// # Errors
/// Returns an error if terminal input or rendering fails.
pub fn select(
    ls: &[String],
    init: usize,
    mult: bool,
    p: &str,
    sh: impl Fn(&str) -> Option<Ids>,
) -> Res<Ids> {
    let cfg = Spec(p, &[], &[], mult, false);
    let sc = |i: usize, q: &str| fuzzy_score(q, &ls[i]);
    run_picker(ls, (&cfg, None, init), Some(&sh), &sc)
}
type NotePair = (String, String);
pub(crate) fn rows_with_notices(
    h: Hdr<'_>,
    rs: &[Row],
    ns: &[NotePair],
    p: &str,
    at: usize,
) -> Opt {
    if ns.is_empty() {
        return choose_one(h, rs, p, at);
    }
    let cells: Vec<_> = ns.iter().map(|(a, b)| vec![a.clone(), b.clone()]).collect();
    let hdr = [i18n::t("picker.col_source"), i18n::t("picker.col_reason")];
    let status_lbl = i18n::t("picker.query_status");
    let show = || -> Res<()> {
        while let Some(i) = choose_row(&hdr, &cells, status_lbl)? {
            message(&ns[i].0, std::slice::from_ref(&ns[i].1))?;
        }
        Ok(())
    };
    if rs.is_empty() {
        return show().map(|()| None);
    }
    let mut all = rs.to_vec();
    all.push(vec![status_lbl.into()]);
    let count = ns.len().to_string();
    let note = [i18n::tf("picker.incomplete_queries", &[("count", &count)])];
    while let Some(i) = pick_table(h, &all, Spec(p, &note, &[], false, false), at, &[])? {
        if i < rs.len() {
            return Ok(Some(i));
        }
        show()?;
    }
    Ok(None)
}
pub(crate) fn table_notes(hdr: Hdr<'_>, rows: &[Row], min: &[usize], show: bool) -> Row {
    let lim = usize::from(ui::size().0.saturating_sub(3));
    ui::wrapped_table(hdr, rows, lim, min, show)
        .lines()
        .map(str::to_owned)
        .collect()
}
pub(crate) fn field_notes(fields: &[(&str, String)]) -> Row {
    let lim = usize::from(ui::size().0.saturating_sub(3));
    ui::field_table(fields, lim)
        .lines()
        .map(str::to_owned)
        .collect()
}
pub(crate) fn message(title: &str, notes: &[String]) -> Res<()> {
    let (col, mut start, mut prev_w, mut lines) = (ui::color(), 0usize, 0u16, Vec::new());
    let rail = paint("│", Tone::Muted, col);
    session(|(c, r), key| {
        let rows = usize::from(r).saturating_sub(3).max(1);
        if c != prev_w {
            let lim = usize::from(c.saturating_sub(3));
            (lines, prev_w) = (ui::wrap_notes(notes, lim, usize::MAX), c);
        }
        if let Some(code) = key {
            start = match code {
                Key::Enter | Key::Esc | Key::Char('q') | Key::Left => return (None, Some(())),
                Key::Up | Key::Char('k') => start.saturating_sub(1),
                Key::Down | Key::Char('j') => start + 1,
                Key::PageUp => start.saturating_sub(rows),
                Key::PageDown | Key::Char(' ') => start + rows,
                Key::Home | Key::Char('g') => 0,
                Key::End | Key::Char('G') => lines.len(),
                _ => return (None, None),
            };
        }
        start = start.min(lines.len().saturating_sub(rows));
        let (end, over) = (lines.len().min(start + rows), lines.len() > rows);
        let tag = format!("  {}–{end}/{}", start + 1, lines.len());
        let body = lines[start.min(end)..end]
            .iter()
            .map(|l| format!("{rail} {l}"))
            .collect();
        let h = if over {
            i18n::t("picker.pager_hint_scroll")
        } else {
            i18n::t("picker.pager_hint_short")
        };
        let hd = (title, ["", tag.as_str()][usize::from(over)]);
        let w = usize::from(c.saturating_sub(1));
        (Some(frame_box(hd, body, (h, Tone::Muted), w, col)), None)
    })?;
    Ok(())
}
#[derive(Default)]
struct State(usize, Ids, usize, usize, Ids, String, Option<String>, bool);
fn page_rows(st: &State) -> usize {
    st.3.saturating_sub(usize::from(st.6.is_some())).max(1)
}
fn pick_table(hdr: Hdr<'_>, rows: &[Row], cfg: Spec<'_>, init: usize, min: &[usize]) -> Opt {
    let (head, labels) = ui::picker_labels(hdr, rows, ui::columns().saturating_sub(7), min);
    let score = |i: usize, q: &str| {
        let cells = rows[i].iter().filter_map(|c| fuzzy_score(q, c));
        cells.chain(fuzzy_score(q, &rows[i].join(" "))).max()
    };
    let got = run_picker(&labels, (&cfg, Some(&head), init), None, &score)?;
    Ok(got.into_iter().next())
}
type PickCfg<'a> = (&'a Spec<'a>, Option<&'a str>, usize);
fn run_picker(
    ls: &[String],
    (cfg, hd, init): PickCfg<'_>,
    sh: Option<ShortFn<'_>>,
    sc: ScoreFn<'_>,
) -> Res<Ids> {
    if ls.is_empty() {
        return Ok(vec![]);
    }
    let n = ls.len();
    let mut st = State::default();
    (st.0, st.1, st.2, st.3) = (n, (0..n).collect(), init.min(n - 1), 1);
    let num = |v: &str| {
        let i = v.parse::<usize>().ok()?.checked_sub(1)?;
        (i < n).then(|| vec![i])
    };
    let sh = sh.unwrap_or(&num);
    let got = session(|sz, key| {
        if let Some(code) = key {
            match handle_key(&mut st, code, cfg, sh, sc) {
                None => return (None, None),
                Some(Some(done)) => return (None, Some(done)),
                Some(None) => {}
            }
        }
        (Some(render_picker(ls, &mut st, (cfg, hd), sz)), None)
    })?;
    Ok(got.unwrap_or_default())
}
type OptStep = Option<Option<Ids>>;
fn handle_key(st: &mut State, k: Key, c: &Spec<'_>, sh: ShortFn<'_>, sc: ScoreFn<'_>) -> OptStep {
    let (len, sel, page) = (st.1.len(), st.1.get(st.2).copied(), page_rows(st));
    let (any, end) = (len > 0, len.saturating_sub(1));
    let idle = st.6.is_none() && st.5.is_empty();
    let mv = |s: &mut State, n: usize| {
        s.5.clear();
        s.2 = n;
    };
    let reset = |s: &mut State, n: usize| {
        s.1 = (0..s.0).collect();
        s.2 = n;
    };
    st.7 = false;
    match k {
        Key::Up | Key::Char('k') if any && (idle || k == Key::Up) => {
            mv(st, st.2.saturating_sub(1));
        }
        Key::Down | Key::Tab | Key::Char('j') if any && (idle || k != Key::Char('j')) => {
            mv(st, (st.2 + 1).min(end));
        }
        Key::Home | Key::Char('g') if any && (idle || k == Key::Home) => mv(st, 0),
        Key::End | Key::Char('G') if any && (idle || k == Key::End) => mv(st, end),
        Key::PageUp if any => mv(st, st.2.saturating_sub(page)),
        Key::PageDown if any => mv(st, (st.2 + page).min(end)),
        Key::Esc if st.6.take().is_some() => reset(st, sel.unwrap_or(0)),
        Key::Esc if !st.5.is_empty() => st.5.clear(),
        Key::Esc | Key::Left if st.6.is_none() => return Some(Some(vec![])),
        Key::Char(ch) if idle && let Some(i) = c.2.iter().position(|a| a.key == Some(ch)) => {
            if sel == Some(i) {
                return Some(Some(vec![i]));
            }
            reset(st, i);
        }
        Key::Char('q') if idle => return Some(Some(vec![])),
        Key::Char('/') if st.6.is_none() => {
            st.5.clear();
            st.6 = Some(String::new());
        }
        Key::Enter | Key::Right if !any => return None,
        Key::Enter if !st.5.is_empty() => {
            if let Some(ids) = sh(&st.5) {
                st.5.clear();
                return Some(Some(ids));
            }
            st.7 = true;
        }
        Key::Enter | Key::Right if c.3 && !st.4.is_empty() => {
            return Some(Some(std::mem::take(&mut st.4)));
        }
        Key::Enter | Key::Right => return Some(Some(sel.into_iter().collect())),
        Key::Char(' ') if c.3 && st.5.is_empty() && any => {
            let idx = st.1[st.2];
            match st.4.iter().position(|&v| v == idx) {
                Some(p) => _ = st.4.remove(p),
                None => st.4.push(idx),
            }
        }
        Key::Char(_) | Key::Backspace => return edit_input(st, k, sel, sc).then_some(None),
        _ => return None,
    }
    Some(None)
}
fn edit_input(st: &mut State, code: Key, sel: Option<usize>, score: ScoreFn<'_>) -> bool {
    let push = |dst: &mut String| match code {
        Key::Backspace => _ = dst.pop(),
        Key::Char(ch) if !ch.is_control() && dst.len() < 128 => dst.push(ch),
        _ => {}
    };
    let fresh = st.6.is_none();
    if fresh {
        if matches!(code, Key::Char(ch) if ch.is_whitespace()) {
            return false;
        }
        if matches!(code, Key::Backspace | Key::Char('0'..='9')) {
            push(&mut st.5);
            return true;
        }
        st.5.clear();
        st.6 = Some(String::new());
    }
    if let Some(qry) = &mut st.6 {
        push(qry);
        let low = qry.to_lowercase();
        let sc = |i| score(i, &low).map(|v| (v, i));
        let mut hits: Vec<_> = (0..st.0).filter_map(sc).collect();
        hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        st.1 = hits.into_iter().map(|(_, i)| i).collect();
        let prev = sel
            .and_then(|o| st.1.iter().position(|&i| i == o))
            .unwrap_or(0);
        st.2 = [prev, 0][usize::from(fresh)];
    }
    true
}
fn render_picker(
    ls: &[String],
    st: &mut State,
    (c, hd): (&Spec<'_>, Option<&str>),
    sz: (u16, u16),
) -> Row {
    let (wid, hgt) = (usize::from(sz.0), usize::from(sz.1));
    let (col, max_w, lead) = (ui::color(), wid.saturating_sub(1), [2, 4][usize::from(c.3)]);
    let cap = ls.len().min(hgt.saturating_sub(4) / 2).max(1);
    let list = [cap, c.2.len()][usize::from(!c.2.is_empty())];
    let ncap = hgt.saturating_sub(4 + list).max(1);
    let notes = ui::wrap_notes(c.1, wid.saturating_sub(3), ncap);
    let dock = usize::from(c.2.iter().any(|a| a.preview.is_some()));
    let overhead = 4 + usize::from(hd.is_some()) + dock + notes.len();
    st.3 = hgt.saturating_sub(overhead).max(1);
    let size = page_rows(st).min(st.1.len());
    let start =
        st.2.saturating_sub(size / 2)
            .min(st.1.len().saturating_sub(size));
    let (rail, mut body) = (paint("│", Tone::Muted, col), Vec::new());
    let (row_w, inner) = (max_w.saturating_sub(lead + 2), max_w.saturating_sub(2));
    let dye = |t: &str, tn| paint(t, tn, col);
    body.extend(notes.iter().map(|n| format!("{rail} {n}")));
    if let Some(h) = hd {
        let pad = " ".repeat(lead);
        body.push(format!("{rail} {pad}{}", dye(&fit(h, row_w), Tone::Muted)));
    }
    if let Some(q) = &st.6 {
        let clean = sanitize(q, false);
        let count = st.1.len().to_string();
        let raw = i18n::tf("picker.search_bar", &[("query", &clean), ("count", &count)]);
        body.push(format!("{rail} {}", dye(&fit(&raw, inner), Tone::Active)));
    }
    if st.1.is_empty() {
        let empty = fit(i18n::t("picker.no_matches"), inner);
        body.push(format!("{rail} {}", dye(&empty, Tone::Muted)));
    }
    let arrow = dye("›", Tone::Active);
    let ok = format!("{} ", dye("●", Tone::Success));
    let no = format!("{} ", dye("○", Tone::Muted));
    for (pos, &row) in st.1.iter().enumerate().skip(start).take(size) {
        let foc = pos == st.2;
        let cur = [" ", arrow.as_str()][usize::from(foc)];
        let mark = [no.as_str(), ok.as_str()][usize::from(st.4.contains(&row))];
        let chk = ["", mark][usize::from(c.3)];
        let lab = fit(&sanitize(&ls[row], false), row_w);
        let dng = c.2.get(row).is_some_and(|a| a.danger);
        let tn = foc.then_some(Tone::Active).or(dng.then_some(Tone::Error));
        let txt = tn.map_or(lab.clone(), |t| dye(&lab, t));
        body.push(format!("{rail} {cur} {chk}{txt}"));
    }
    if dock > 0 {
        let pre = st.1.get(st.2).and_then(|&r| c.2.get(r)?.preview.as_deref());
        let lim_p = max_w.saturating_sub(4);
        let fmt = |s: &str| fit_middle(&format!("$ {}", sanitize(s, false)), lim_p);
        let txt = pre.map_or_else(String::new, fmt);
        body.push(format!("{rail}   {}", dye(&txt, Tone::Native)));
    }
    let hint = hint_text(c, st, max_w, start, size);
    let ht = [Tone::Muted, Tone::Warning][usize::from(st.7)];
    frame_box((c.0, ""), body, (&hint, ht), max_w, col)
}
fn hint_text(cfg: &Spec<'_>, st: &State, cols: usize, start: usize, size: usize) -> String {
    let typed = sanitize(&st.5, false);
    let back = if cfg.4 {
        i18n::t("picker.back_quit")
    } else {
        i18n::t("picker.back_esc")
    };
    let (mul, num, has_k) = (cfg.3, st.4.len(), cfg.2.iter().any(|a| a.key.is_some()));
    let mut hint = match (st.7, typed.is_empty(), cols < 26, st.6.is_some()) {
        (true, _, _, _) => return i18n::tf("picker.hint_invalid_num", &[("typed", &typed)]),
        (_, false, _, _) => return i18n::tf("picker.hint_typed_num", &[("typed", &typed)]),
        (_, _, true, _) => return i18n::tf("picker.hint_tiny", &[("back", back)]),
        (_, _, _, true) if cols < 48 => return i18n::t("picker.hint_search_narrow").into(),
        (_, _, _, true) => return i18n::t("picker.hint_search").into(),
        _ if mul && cols < 48 => i18n::tf("picker.hint_multi_narrow", &[("back", back)]),
        _ if mul && num == 0 => i18n::tf("picker.hint_multi_empty", &[("back", back)]),
        _ if mul => {
            let count = num.to_string();
            i18n::tf(
                "picker.hint_multi_count",
                &[("count", &count), ("back", back)],
            )
        }
        _ if cols < 48 => i18n::tf("picker.hint_narrow", &[("back", back)]),
        _ if has_k => i18n::tf("picker.hint_actions", &[("back", back)]),
        _ => i18n::tf("picker.hint_default", &[("back", back)]),
    };
    if size < st.1.len() && cols >= 66 {
        let _ = write!(hint, "   {}–{}/{}", start + 1, start + size, st.1.len());
    }
    hint
}

#[cfg(test)]
#[path = "../../tests/unit/picker.rs"]
mod tests;
