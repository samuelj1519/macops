//! Keyboard selection engine for inline lists, tables, pagers, and action docks.
use super::presentation::{self as ui, Tone, fit, fit_middle, paint};
use crate::i18n::{t, tf, tf1};
use crate::{output::sanitize, util::fuzzy_score};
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
struct Term {
    _sig: super::SignalHold,
    rest: bool,
    err: ErrLock,
    widths: Ids,
    cols: u16,
}
impl Term {
    fn clear(&mut self, cols: u16) -> Res<()> {
        if self.widths.is_empty() {
            return Ok(());
        }
        let wid = usize::from(cols).max(1);
        let rows: usize = self.widths.drain(..).map(|w| w.div_ceil(wid).max(1)).sum();
        let up = MoveUp(u16::try_from(rows).unwrap_or(u16::MAX));
        execute!(self.err, up, Clear(ClearType::FromCursorDown))
    }
}
impl Drop for Term {
    fn drop(&mut self) {
        let _ = self.clear(self.cols);
        let _ = self.rest.then(terminal::disable_raw_mode);
    }
}
fn session<T>(mut tick: impl FnMut((u16, u16), Option<Key>) -> TickRes<T>) -> Res<Option<T>> {
    if !io::stdin().is_terminal() {
        return Err(io::Error::new(
            NotConnected,
            t("picker.interactive_required"),
        ));
    }
    let (sig, rest) = (
        super::SignalHold::enter()?,
        !terminal::is_raw_mode_enabled()?,
    );
    if rest {
        terminal::enable_raw_mode()?;
    }
    let (mut sz, mut ev) = (ui::size(), None);
    let mut term = Term {
        _sig: sig,
        rest,
        err: io::stderr().lock(),
        widths: vec![],
        cols: sz.0,
    };
    loop {
        let (frame, done) = tick(sz, ev.take());
        if done.is_some() {
            return Ok(done);
        }
        if let Some(lines) = frame {
            term.clear(term.cols)?;
            term.cols = sz.0;
            for t in &lines {
                term.widths.push(ui::plain_width(t));
                write!(term.err, "{t}\r\n")?;
            }
            term.err.flush()?;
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
            let line = fit(t("picker.return_hint"), usize::from(c.saturating_sub(1)));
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
    fn display_label(&self) -> String {
        self.key.map_or_else(
            || self.label.clone(),
            |key| format!("{key}  {}", self.label),
        )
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
}
#[derive(Clone, Copy, Default)]
struct Spec<'a> {
    prompt: &'a str,
    notes: &'a [String],
    actions: &'a [ActionItem],
    multi: bool,
    root: bool,
}
pub(crate) fn browse_table<T>(
    p: &str,
    h: Hdr<'_>,
    root: bool,
    mut load: impl FnMut() -> Res<Vec<T>>,
    row: impl Fn(&T) -> Row,
    mut open: impl FnMut(&T) -> Res<Flow>,
) -> Res<()> {
    let mut items = load()?;
    let mut focus = 0;
    let cfg = Spec {
        prompt: p,
        root,
        ..Spec::default()
    };
    while !items.is_empty() {
        let rows: Vec<_> = items.iter().map(&row).collect();
        let Some(idx) = pick_table(h, &rows, cfg, focus, &[])? else {
            break;
        };
        focus = idx;
        if open(&items[idx])? == Flow::Reload {
            items = load()?;
        }
    }
    Ok(())
}
pub(crate) fn choose_one(hdr: Hdr<'_>, rows: &[Row], prompt: &str, init: usize) -> Opt {
    pick_table(
        hdr,
        rows,
        Spec {
            prompt,
            ..Spec::default()
        },
        init,
        &[],
    )
}
pub(crate) fn choose_row(hdr: Hdr<'_>, rows: &[Row], prompt: &str) -> Opt {
    choose_one(hdr, rows, prompt, 0)
}
pub(crate) fn dock(notes: &[String], actions: &[ActionItem], prompt: &str) -> Opt {
    let pick = |acts: &[ActionItem]| -> Opt {
        let labels: Row = acts.iter().map(ActionItem::display_label).collect();
        let cfg = Spec {
            prompt,
            notes,
            actions: acts,
            ..Spec::default()
        };
        let sc = |i: usize, q: &str| fuzzy_score(q, &acts[i].label);
        let got = run_picker(&labels, &cfg, None, 0, None, &sc)?;
        Ok(got.into_iter().next())
    };
    let (w, h) = ui::size();
    let cap = usize::from(h).saturating_sub(4 + actions.len()).max(1);
    if ui::wrap_notes(notes, usize::from(w.saturating_sub(3)), cap + 1).len() <= cap {
        return pick(actions);
    }
    let (count, mut acts) = (actions.len(), actions.to_vec());
    acts.push(ActionItem::new(t("picker.view_full_info")));
    loop {
        match pick(&acts)? {
            Some(sel) if sel == count => message(prompt, notes)?,
            sel => return Ok(sel),
        }
    }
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
    let cfg = Spec {
        prompt: p,
        multi: mult,
        ..Spec::default()
    };
    let sc = |i: usize, q: &str| fuzzy_score(q, &ls[i]);
    run_picker(ls, &cfg, None, init, Some(&sh), &sc)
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
    let hdr = [t("picker.col_source"), t("picker.col_reason")];
    let status_lbl = t("picker.query_status");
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
    let cnt = ns.len().to_string();
    let note = [tf1("picker.incomplete_queries", "count", &cnt)];
    let cfg = Spec {
        prompt: p,
        notes: &note,
        ..Spec::default()
    };
    while let Some(i) = pick_table(h, &all, cfg, at, &[])? {
        if i < rs.len() {
            return Ok(Some(i));
        }
        show()?;
    }
    Ok(None)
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
        let h = [t("picker.pager_hint_short"), t("picker.pager_hint_scroll")][usize::from(over)];
        let hd = (title, ["", tag.as_str()][usize::from(over)]);
        let w = usize::from(c.saturating_sub(1));
        (Some(frame_box(hd, body, (h, Tone::Muted), w, col)), None)
    })?;
    Ok(())
}
#[derive(Default)]
struct State {
    total: usize,
    visible: Ids,
    // Focus indexes the filtered view. Marks always refer to the original rows.
    focus: usize,
    capacity: usize,
    marked: Ids,
    shortcut: String,
    query: Option<String>,
    invalid_shortcut: bool,
}

impl State {
    fn new(total: usize, initial: usize) -> Self {
        Self {
            total,
            visible: (0..total).collect(),
            focus: initial.min(total.saturating_sub(1)),
            capacity: 1,
            ..Self::default()
        }
    }

    fn selected(&self) -> Option<usize> {
        self.visible.get(self.focus).copied()
    }

    fn page_rows(&self) -> usize {
        self.capacity
            .saturating_sub(usize::from(self.query.is_some()))
            .max(1)
    }

    fn move_to(&mut self, index: usize) {
        self.shortcut.clear();
        self.focus = index.min(self.visible.len().saturating_sub(1));
    }

    fn unfilter(&mut self, index: usize) {
        self.query = None;
        self.visible = (0..self.total).collect();
        self.move_to(index);
    }

    fn toggle(&mut self, row: usize) {
        if let Some(pos) = self.marked.iter().position(|&i| i == row) {
            self.marked.remove(pos);
        } else {
            self.marked.push(row);
        }
    }
}

fn num_shortcut(n: usize) -> impl Fn(&str) -> Option<Ids> {
    move |v: &str| {
        let i = v.parse::<usize>().ok()?.checked_sub(1)?;
        (i < n).then(|| vec![i])
    }
}

fn pick_table(hdr: Hdr<'_>, rows: &[Row], cfg: Spec<'_>, init: usize, min: &[usize]) -> Opt {
    let (head, labels) = ui::picker_labels(hdr, rows, ui::columns().saturating_sub(7), min);
    let score = |i: usize, q: &str| {
        let cells = rows[i].iter().filter_map(|c| fuzzy_score(q, c));
        cells.chain(fuzzy_score(q, &rows[i].join(" "))).max()
    };
    let got = run_picker(&labels, &cfg, Some(&head), init, None, &score)?;
    Ok(got.into_iter().next())
}
fn run_picker(
    ls: &[String],
    cfg: &Spec<'_>,
    hd: Option<&str>,
    init: usize,
    sh: Option<ShortFn<'_>>,
    sc: ScoreFn<'_>,
) -> Res<Ids> {
    if ls.is_empty() {
        return Ok(vec![]);
    }
    let mut st = State::new(ls.len(), init);
    let num = num_shortcut(ls.len());
    let sh = sh.unwrap_or(&num);
    let got = session(|sz, key| {
        if let Some(code) = key {
            match handle_key(&mut st, code, cfg, sh, sc) {
                Step::Ignore => return (None, None),
                Step::Done(done) => return (None, Some(done)),
                Step::Redraw => {}
            }
        }
        (Some(render_picker(ls, &mut st, cfg, hd, sz)), None)
    })?;
    Ok(got.unwrap_or_default())
}
#[derive(Debug, PartialEq, Eq)]
enum Step {
    Ignore,
    Redraw,
    Done(Ids),
}

fn handle_key(
    st: &mut State,
    key: Key,
    cfg: &Spec<'_>,
    shortcut: ShortFn<'_>,
    score: ScoreFn<'_>,
) -> Step {
    let selected = st.selected();
    let any = selected.is_some();
    let idle = st.query.is_none() && st.shortcut.is_empty();
    st.invalid_shortcut = false;
    match key {
        Key::Up | Key::Char('k') if any && (idle || key == Key::Up) => {
            st.move_to(st.focus.saturating_sub(1));
        }
        Key::Down | Key::Tab | Key::Char('j') if any && (idle || key != Key::Char('j')) => {
            st.move_to(st.focus + 1);
        }
        Key::Home | Key::Char('g') if any && (idle || key == Key::Home) => st.move_to(0),
        Key::End | Key::Char('G') if any && (idle || key == Key::End) => {
            st.move_to(st.visible.len() - 1);
        }
        Key::PageUp if any => st.move_to(st.focus.saturating_sub(st.page_rows())),
        Key::PageDown if any => st.move_to(st.focus + st.page_rows()),
        Key::Esc if st.query.is_some() => st.unfilter(selected.unwrap_or(0)),
        Key::Esc if !st.shortcut.is_empty() => st.shortcut.clear(),
        Key::Esc | Key::Left if st.query.is_none() => return Step::Done(vec![]),
        Key::Char(ch)
            if idle && let Some(i) = cfg.actions.iter().position(|a| a.key == Some(ch)) =>
        {
            if selected == Some(i) {
                return Step::Done(vec![i]);
            }
            st.move_to(i);
        }
        Key::Char('q') if idle => return Step::Done(vec![]),
        Key::Char('/') if st.query.is_none() => {
            st.shortcut.clear();
            st.query = Some(String::new());
        }
        Key::Enter | Key::Right if !any => return Step::Ignore,
        Key::Enter if !st.shortcut.is_empty() => {
            if let Some(ids) = shortcut(&st.shortcut) {
                st.shortcut.clear();
                return Step::Done(ids);
            }
            st.invalid_shortcut = true;
        }
        Key::Enter | Key::Right if cfg.multi && !st.marked.is_empty() => {
            return Step::Done(std::mem::take(&mut st.marked));
        }
        Key::Enter | Key::Right => return Step::Done(selected.into_iter().collect()),
        Key::Char(' ')
            if cfg.multi
                && st.shortcut.is_empty()
                && let Some(i) = selected =>
        {
            st.toggle(i);
        }
        Key::Char(_) | Key::Backspace => return edit_input(st, key, selected, score),
        _ => return Step::Ignore,
    }
    Step::Redraw
}
fn edit_input(st: &mut State, code: Key, sel: Option<usize>, score: ScoreFn<'_>) -> Step {
    let push = |dst: &mut String| match code {
        Key::Backspace => _ = dst.pop(),
        Key::Char(ch) if !ch.is_control() && dst.len() < 128 => dst.push(ch),
        _ => {}
    };
    let fresh = st.query.is_none();
    if fresh {
        if matches!(code, Key::Char(ch) if ch.is_whitespace()) {
            return Step::Ignore;
        }
        if matches!(code, Key::Backspace | Key::Char('0'..='9')) {
            push(&mut st.shortcut);
            return Step::Redraw;
        }
        st.shortcut.clear();
        st.query = Some(String::new());
    }
    if let Some(qry) = &mut st.query {
        push(qry);
        let low = qry.to_lowercase();
        let sc = |i| score(i, &low).map(|v| (v, i));
        let mut hits: Vec<_> = (0..st.total).filter_map(sc).collect();
        hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        st.visible = hits.into_iter().map(|(_, i)| i).collect();
        let prev = sel
            .and_then(|o| st.visible.iter().position(|&i| i == o))
            .unwrap_or(0);
        st.move_to(if fresh { 0 } else { prev });
    }
    Step::Redraw
}
fn render_picker(
    ls: &[String],
    st: &mut State,
    cfg: &Spec<'_>,
    hd: Option<&str>,
    sz: (u16, u16),
) -> Row {
    let (wid, hgt) = (usize::from(sz.0), usize::from(sz.1));
    let (col, max_w, lead) = (
        ui::color(),
        wid.saturating_sub(1),
        [2, 4][usize::from(cfg.multi)],
    );
    let cap = ls.len().min(hgt.saturating_sub(4) / 2).max(1);
    let list = if cfg.actions.is_empty() {
        cap
    } else {
        cfg.actions.len()
    };
    let ncap = hgt.saturating_sub(4 + list).max(1);
    let notes = ui::wrap_notes(cfg.notes, wid.saturating_sub(3), ncap);
    let dock = usize::from(cfg.actions.iter().any(|a| a.preview.is_some()));
    let overhead = 4 + usize::from(hd.is_some()) + dock + notes.len();
    st.capacity = hgt.saturating_sub(overhead).max(1);
    let size = st.page_rows().min(st.visible.len());
    let start = st
        .focus
        .saturating_sub(size / 2)
        .min(st.visible.len().saturating_sub(size));
    let (rail, mut body) = (paint("│", Tone::Muted, col), Vec::new());
    let (row_w, inner) = (max_w.saturating_sub(lead + 2), max_w.saturating_sub(2));
    let dye = |t: &str, tn| paint(t, tn, col);
    body.extend(notes.iter().map(|n| format!("{rail} {n}")));
    if let Some(h) = hd {
        let pad = " ".repeat(lead);
        body.push(format!("{rail} {pad}{}", dye(&fit(h, row_w), Tone::Muted)));
    }
    if let Some(q) = &st.query {
        let (clean, count) = (sanitize(q, false), st.visible.len().to_string());
        let raw = tf("picker.search_bar", &[("query", &clean), ("count", &count)]);
        body.push(format!("{rail} {}", dye(&fit(&raw, inner), Tone::Active)));
    }
    if st.visible.is_empty() {
        let m = dye(&fit(t("picker.no_matches"), inner), Tone::Muted);
        body.push(format!("{rail} {m}"));
    }
    let arrow = dye("›", Tone::Active);
    let ok = format!("{} ", dye("●", Tone::Success));
    let no = format!("{} ", dye("○", Tone::Muted));
    for (pos, &row) in st.visible.iter().enumerate().skip(start).take(size) {
        let foc = pos == st.focus;
        let cur = [" ", arrow.as_str()][usize::from(foc)];
        let mark = [no.as_str(), ok.as_str()][usize::from(st.marked.contains(&row))];
        let chk = ["", mark][usize::from(cfg.multi)];
        let lab = fit(&sanitize(&ls[row], false), row_w);
        let dng = cfg.actions.get(row).is_some_and(|a| a.danger);
        let tn = foc.then_some(Tone::Active).or(dng.then_some(Tone::Error));
        let txt = tn.map_or(lab.clone(), |t| dye(&lab, t));
        body.push(format!("{rail} {cur} {chk}{txt}"));
    }
    if dock > 0 {
        let pre = st
            .selected()
            .and_then(|r| cfg.actions.get(r)?.preview.as_deref());
        let lim_p = max_w.saturating_sub(4);
        let fmt = |s: &str| fit_middle(&format!("$ {}", sanitize(s, false)), lim_p);
        let txt = pre.map_or_else(String::new, fmt);
        body.push(format!("{rail}   {}", dye(&txt, Tone::Native)));
    }
    let hint = hint_text(cfg, st, max_w, start, size);
    let ht = [Tone::Muted, Tone::Warning][usize::from(st.invalid_shortcut)];
    frame_box((cfg.prompt, ""), body, (&hint, ht), max_w, col)
}
fn hint_text(cfg: &Spec<'_>, st: &State, cols: usize, start: usize, size: usize) -> String {
    let typed = sanitize(&st.shortcut, false);
    let back = [t("picker.back_esc"), t("picker.back_quit")][usize::from(cfg.root)];
    let (mul, num, has_k) = (
        cfg.multi,
        st.marked.len(),
        cfg.actions.iter().any(|a| a.key.is_some()),
    );
    let mut hint = match (
        st.invalid_shortcut,
        typed.is_empty(),
        cols < 26,
        st.query.is_some(),
    ) {
        (true, _, _, _) => return tf1("picker.hint_invalid_num", "typed", &typed),
        (_, false, _, _) => return tf1("picker.hint_typed_num", "typed", &typed),
        (_, _, true, _) => return tf1("picker.hint_tiny", "back", back),
        (_, _, _, true) if cols < 48 => return t("picker.hint_search_narrow").into(),
        (_, _, _, true) => return t("picker.hint_search").into(),
        _ if mul && cols < 48 => tf1("picker.hint_multi_narrow", "back", back),
        _ if mul && num == 0 => tf1("picker.hint_multi_empty", "back", back),
        _ if mul => {
            let c = num.to_string();
            tf("picker.hint_multi_count", &[("count", &c), ("back", back)])
        }
        _ if cols < 48 => tf1("picker.hint_narrow", "back", back),
        _ if has_k => tf1("picker.hint_actions", "back", back),
        _ => tf1("picker.hint_default", "back", back),
    };
    if size < st.visible.len() && cols >= 66 {
        let _ = write!(
            hint,
            "   {}–{}/{}",
            start + 1,
            start + size,
            st.visible.len()
        );
    }
    hint
}
#[cfg(test)]
#[path = "../../tests/unit/picker.rs"]
mod tests;
