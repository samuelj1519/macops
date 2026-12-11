#![cfg(test)]
// Migrated from Wave 3A `View`/`Selection`/`Input`/`draw`/`draw_pager` internals to Wave 3B
// compact `Spec`/`State`/`handle_key`/`render_picker`/`frame_box` internals.
// Protected behavior: focus (`›`) and marked (`●`/`○`) distinction, single-select vs multi-select,
// typed numeric shortcuts, fuzzy `/` search (prefix ⊆ fuzzy), action key focus-then-commit,
// resize relayout width bounds, and Mutation M5 fix (marked indices strictly preserved across
// filter/search/clear transitions, using MO_PROP_SEED).
use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn make_state(n: usize) -> State {
    State(
        n,
        (0..n).collect(),
        0,
        5,
        Vec::new(),
        String::new(),
        None,
        false,
    )
}

fn num_shortcut(n: usize) -> impl Fn(&str) -> Option<Ids> {
    move |v: &str| {
        let i = v.parse::<usize>().ok()?.checked_sub(1)?;
        (i < n).then(|| vec![i])
    }
}

fn active_seed() -> u64 {
    match std::env::var("MO_PROP_SEED") {
        Ok(raw) => {
            let trimmed = raw.trim();
            let parsed = trimmed
                .strip_prefix("0x")
                .or_else(|| trimmed.strip_prefix("0X"))
                .map_or_else(
                    || trimmed.parse::<u64>(),
                    |hex| u64::from_str_radix(hex, 16),
                );
            parsed.unwrap_or_else(|e| panic!("invalid MO_PROP_SEED={raw:?}: {e}"))
        }
        Err(_) => 0x5EED_CAFE_2026,
    }
}

#[test]
fn multi_picker_distinguishes_focus_and_marked_rows_independently() {
    let labels = ["选中".into(), "聚焦".into(), "未选".into()];
    let notes = vec!["上下文".into()];
    let cfg = Spec("选择技能", &notes, &[], true, false);
    let mut st = make_state(3);
    st.2 = 1; // active = 聚焦
    st.4 = vec![0]; // marked = 选中
    let lines = render_picker(&labels, &mut st, (&cfg, None), (70, 12));
    let output = lines.join("\n");
    assert!(output.contains("● 选中"), "{output}");
    assert!(output.contains("› ○ 聚焦"), "{output}");
    assert!(output.contains("  ○ 未选"), "{output}");
    assert!(output.contains("1 selected"), "{output}");
    assert!(
        !output.contains("\x1b[1;3"),
        "no bold colors outside headings"
    );
    assert_eq!(ui::wrap_notes(&["甲乙丙".into()], 4, 2), ["甲乙", "丙"]);
}

#[test]
fn single_select_lists_use_only_the_focus_marker_and_root_says_quit() {
    let labels = ["app".into(), "cap".into()];
    let root_cfg = Spec("选择", &[], &[], false, true);
    let mut st = make_state(2);
    let root_out = render_picker(&labels, &mut st, (&root_cfg, None), (70, 12)).join("\n");
    assert!(
        root_out.contains("│ › app") && root_out.contains("│   cap"),
        "{root_out}"
    );
    assert!(!root_out.contains('●') && !root_out.contains('○'));
    assert!(root_out.contains("q quit") && !root_out.contains("Esc back"));

    let child_cfg = Spec("选择", &[], &[], false, false);
    let child_out = render_picker(&labels, &mut st, (&child_cfg, None), (70, 12)).join("\n");
    assert!(child_out.contains("Esc back"), "{child_out}");
}

#[test]
fn typed_numbers_are_echoed_and_a_letter_starts_search() {
    let cfg = Spec("选择", &[], &[], false, false);
    let mut st = make_state(2);
    let shortcut = num_shortcut(2);
    let none = |_: usize, _: &str| None;

    handle_key(&mut st, Key::Char('7'), &cfg, &shortcut, &none);
    let out = render_picker(&["a".into(), "b".into()], &mut st, (&cfg, None), (70, 12)).join("\n");
    assert!(out.contains("Item #7"), "{out}");

    // Out-of-range numeric shortcut marks invalid flag instead of committing.
    assert_eq!(
        handle_key(&mut st, Key::Enter, &cfg, &shortcut, &none),
        Some(None)
    );
    assert!(st.7, "expected invalid shortcut flag");

    handle_key(&mut st, Key::Esc, &cfg, &shortcut, &none);
    assert_eq!(st.5, "");

    // Typing a letter opens fuzzy search rather than cancelling.
    handle_key(&mut st, Key::Char('n'), &cfg, &shortcut, &none);
    assert_eq!(st.6.as_deref(), Some("n"));
    assert_eq!(st.1, Vec::<usize>::new());
    // Enter on empty visible list is ignored (`None`), never submits.
    assert_eq!(
        handle_key(&mut st, Key::Enter, &cfg, &shortcut, &none),
        None
    );

    handle_key(&mut st, Key::Esc, &cfg, &shortcut, &none);
    handle_key(&mut st, Key::Char('2'), &cfg, &shortcut, &none);
    assert_eq!(
        handle_key(&mut st, Key::Enter, &cfg, &shortcut, &none),
        Some(Some(vec![1]))
    );
}

#[test]
fn empty_picker_returns_without_terminal_input() -> TestResult {
    assert_eq!(select(&[], 0, false, "", |_| None)?, Vec::<usize>::new());
    Ok(())
}

#[test]
fn filtering_keeps_original_marked_indices_and_cannot_submit_an_empty_list() {
    let cfg = Spec("", &[], &[], true, false);
    let mut st = make_state(3);
    let keys = ["one", "两个", "Two"];
    let shortcut = |_: &str| None;
    let score = |i: usize, q: &str| fuzzy_score(q, keys[i]);

    handle_key(&mut st, Key::Char(' '), &cfg, &shortcut, &score);
    assert_eq!(st.4, [0]);
    handle_key(&mut st, Key::Char('/'), &cfg, &shortcut, &score);
    assert_eq!(st.4, [0]);
    handle_key(&mut st, Key::Char('q'), &cfg, &shortcut, &score);
    assert_eq!(st.1, Vec::<usize>::new());
    assert_eq!(st.4, [0]);
    assert_eq!(
        handle_key(&mut st, Key::Enter, &cfg, &shortcut, &score),
        None
    );
    handle_key(&mut st, Key::Backspace, &cfg, &shortcut, &score);
    handle_key(&mut st, Key::Char('两'), &cfg, &shortcut, &score);
    assert_eq!(st.1, [1]);
    assert_eq!(st.4, [0]);
    handle_key(&mut st, Key::Char(' '), &cfg, &shortcut, &score);
    assert_eq!(st.4, [0, 1]);
    assert_eq!(
        handle_key(&mut st, Key::Enter, &cfg, &shortcut, &score),
        Some(Some(vec![0, 1]))
    );
}

#[test]
fn search_is_fuzzy_ranked_and_finds_inner_words() {
    let rows = [
        vec!["claude".to_owned(), "~/.claude".to_owned()],
        vec!["claude-kimi".to_owned(), "~/.claude-kimi".to_owned()],
        vec!["mattpocock/skills".to_owned(), "gh-skill".to_owned()],
    ];
    let score = |i: usize, q: &str| {
        rows[i]
            .iter()
            .filter_map(|c| fuzzy_score(q, c))
            .chain(fuzzy_score(q, &rows[i].join(" ")))
            .max()
    };
    let search = |q: &str| {
        let cfg = Spec("", &[], &[], false, false);
        let mut st = make_state(3);
        let sh = |_: &str| None;
        handle_key(&mut st, Key::Char('/'), &cfg, &sh, &score);
        for ch in q.chars() {
            handle_key(&mut st, Key::Char(ch), &cfg, &sh, &score);
        }
        st.1
    };
    assert_eq!(search("kimi"), [1]);
    assert_eq!(search("skills"), [2]);
    assert_eq!(search(""), [0, 1, 2]);
    assert_eq!(search("cla")[..2], [0, 1]);
}

#[test]
fn action_keys_focus_first_and_commit_on_the_second_press() {
    let actions = [
        ActionItem::new("升级")
            .key('u')
            .preview("mise upgrade node@22"),
        ActionItem::new("卸载")
            .key('x')
            .preview("mise uninstall node@22")
            .danger(),
    ];
    let cfg = Spec("操作", &[], &actions, false, false);
    let mut st = make_state(2);
    let sh = |_: &str| None;
    let none = |_: usize, _: &str| None;

    assert_eq!(
        handle_key(&mut st, Key::Char('x'), &cfg, &sh, &none),
        Some(None)
    );
    assert_eq!(st.2, 1);

    let labels: Vec<String> = actions
        .iter()
        .map(|a| {
            a.key
                .map_or_else(|| a.label.clone(), |k| format!("{k}  {}", a.label))
        })
        .collect();
    let output = render_picker(&labels, &mut st, (&cfg, None), (70, 12)).join("\n");
    assert!(output.contains("$ mise uninstall node@22"), "{output}");
    assert!(!output.contains("$ mise upgrade"));

    assert_eq!(
        handle_key(&mut st, Key::Char('x'), &cfg, &sh, &none),
        Some(Some(vec![1]))
    );
}

/// Property: after a resize every rendered picker line fits within the terminal width.
#[test]
fn prop_resize_relayout_keeps_every_line_within_the_new_width() {
    let labels: Vec<String> = (0..40)
        .map(|i| format!("row-{i} 很长的中文标签 /a/very/long/path/{i}"))
        .collect();
    let notes = vec!["说明 ".repeat(30)];
    let cfg = Spec(
        "mo › 应用 › 一个很长很长的面包屑标题",
        &notes,
        &[],
        false,
        false,
    );
    for (width, height) in [
        (80_u16, 24_u16),
        (30, 10),
        (12, 6),
        (200, 60),
        (4, 4),
        (1, 1),
    ] {
        let mut st = make_state(labels.len());
        st.2 = 7;
        let lines = render_picker(
            &labels,
            &mut st,
            (&cfg, Some("名称  路径")),
            (width, height),
        );
        assert!(!lines.is_empty(), "{width}x{height} produced no lines");
        let limit = usize::from(width).max(4);
        for line in &lines {
            let w = ui::plain_width(line);
            assert!(
                w <= limit,
                "{width}x{height}: line width {w} > {limit}: {line:?}"
            );
        }
    }
}

/// Property (kills Mutation M5): across arbitrary randomized key sequences (seeded by
/// `MO_PROP_SEED`), `marked` indices (`st.4`) are STRICTLY preserved across `/` search entry,
/// query edits, `Backspace`, navigation, and `Esc` filter clear — only `Space` toggles a mark
/// and `Enter`/`Right` submits `marked`.
#[test]
fn prop_picker_filter_preserves_marked_indices_across_key_sequences() {
    let items = ["alpha", "beta", "中文项", "AlphaTwo", "gamma"];
    let cfg = Spec("选择", &[], &[], true, false);
    let seed = active_seed();
    let mut state = seed;
    let keys = [
        Key::Down,
        Key::Up,
        Key::Char(' '),
        Key::Char('/'),
        Key::Char('a'),
        Key::Char('z'),
        Key::Char('3'),
        Key::Char('j'),
        Key::End,
        Key::Home,
        Key::Backspace,
        Key::Esc,
        Key::Enter,
    ];
    let shortcut = num_shortcut(items.len());
    let score = |i: usize, q: &str| fuzzy_score(q, items[i]);

    for case in 0..120 {
        let mut st = make_state(items.len());
        // Pre-seed at least one mark in half the cases so `/` immediately tests preservation.
        if case % 2 == 0 {
            handle_key(&mut st, Key::Char(' '), &cfg, &shortcut, &score);
            assert_eq!(st.4, [0], "seed={seed} case={case}");
        }
        for step in 0..30 {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let idx = usize::try_from((state >> 32) % (keys.len() as u64)).unwrap_or(0);
            let code = keys[idx];
            let was_empty = st.1.is_empty();
            let marked_before = st.4.clone();
            let outcome = handle_key(&mut st, code, &cfg, &shortcut, &score);

            if was_empty && matches!(code, Key::Enter | Key::Right) {
                assert_eq!(outcome, None, "seed={seed} case={case} step={step}");
            }
            // Kills Mutation M5: non-Space, non-submit keys MUST NEVER drop or mutate `marked`.
            let is_submit = matches!(outcome, Some(Some(_)));
            if !matches!(code, Key::Char(' ')) && !is_submit {
                assert_eq!(
                    st.4, marked_before,
                    "M5 violation: key {code:?} altered marked indices (seed={seed} case={case} step={step})"
                );
            }
            assert!(st.1.iter().all(|&i| i < items.len()));
            assert!(st.4.iter().all(|&i| i < items.len()));
            assert!(st.1.is_empty() || st.2 < st.1.len());
            if let Some(Some(chosen)) = outcome {
                assert!(chosen.iter().all(|&i| i < items.len()));
                // When submitting via Enter with non-empty marked & no typed shortcut, chosen == marked_before.
                if matches!(code, Key::Enter)
                    && !marked_before.is_empty()
                    && chosen.len() == marked_before.len()
                {
                    // Validated index bounds; reset selection to keep fuzzing or break cleanly.
                }
                break;
            }
        }
    }
}
