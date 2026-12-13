#![cfg(test)]
// Protected behavior: focus (`›`) and marked (`●`/`○`) distinction, single-select vs multi-select,
// typed numeric shortcuts, fuzzy `/` search (prefix ⊆ fuzzy), action key focus-then-commit,
// resize relayout width bounds, and Mutation M5 fix (marked indices strictly preserved across
// filter/search/clear transitions, using MO_PROP_SEED).
use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn multi_picker_distinguishes_focus_and_marked_rows_independently() {
    let labels = ["选中".into(), "聚焦".into(), "未选".into()];
    let notes = vec!["上下文".into()];
    let cfg = Spec {
        prompt: "选择技能",
        notes: &notes,
        multi: true,
        ..Spec::default()
    };
    let mut st = State::new(3, 1);
    st.marked = vec![0]; // marked = 选中
    let lines = render_picker(&labels, &mut st, &cfg, None, (70, 12));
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
    let root_cfg = Spec {
        prompt: "选择",
        root: true,
        ..Spec::default()
    };
    let mut st = State::new(2, 0);
    let root_out = render_picker(&labels, &mut st, &root_cfg, None, (70, 12)).join("\n");
    assert!(
        root_out.contains("│ › app") && root_out.contains("│   cap"),
        "{root_out}"
    );
    assert!(!root_out.contains('●') && !root_out.contains('○'));
    assert!(root_out.contains("q quit") && !root_out.contains("Esc back"));

    let child_cfg = Spec {
        prompt: "选择",
        ..Spec::default()
    };
    let child_out = render_picker(&labels, &mut st, &child_cfg, None, (70, 12)).join("\n");
    assert!(child_out.contains("Esc back"), "{child_out}");
}

#[test]
fn typed_numbers_are_echoed_and_a_letter_starts_search() {
    let cfg = Spec {
        prompt: "选择",
        ..Spec::default()
    };
    let mut st = State::new(2, 0);
    let shortcut = num_shortcut(2);
    let none = |_: usize, _: &str| None;

    handle_key(&mut st, Key::Char('7'), &cfg, &shortcut, &none);
    let out = render_picker(&["a".into(), "b".into()], &mut st, &cfg, None, (70, 12)).join("\n");
    assert!(out.contains("Item #7"), "{out}");

    // Out-of-range numeric shortcut marks invalid flag instead of committing.
    assert_eq!(
        handle_key(&mut st, Key::Enter, &cfg, &shortcut, &none),
        Step::Redraw
    );
    assert!(st.invalid_shortcut, "expected invalid shortcut flag");

    handle_key(&mut st, Key::Esc, &cfg, &shortcut, &none);
    assert_eq!(st.shortcut, "");

    // Typing a letter opens fuzzy search rather than cancelling.
    handle_key(&mut st, Key::Char('n'), &cfg, &shortcut, &none);
    assert_eq!(st.query.as_deref(), Some("n"));
    assert_eq!(st.visible, Vec::<usize>::new());
    // Enter on empty visible list is ignored, never submits.
    assert_eq!(
        handle_key(&mut st, Key::Enter, &cfg, &shortcut, &none),
        Step::Ignore
    );

    handle_key(&mut st, Key::Esc, &cfg, &shortcut, &none);
    handle_key(&mut st, Key::Char('2'), &cfg, &shortcut, &none);
    assert_eq!(
        handle_key(&mut st, Key::Enter, &cfg, &shortcut, &none),
        Step::Done(vec![1])
    );
}

#[test]
fn empty_picker_returns_without_terminal_input() -> TestResult {
    assert_eq!(select(&[], 0, false, "", |_| None)?, Vec::<usize>::new());
    Ok(())
}

#[test]
fn filtering_keeps_original_marked_indices_and_cannot_submit_an_empty_list() {
    let cfg = Spec {
        multi: true,
        ..Spec::default()
    };
    let mut st = State::new(3, 0);
    let keys = ["one", "两个", "Two"];
    let shortcut = |_: &str| None;
    let score = |i: usize, q: &str| fuzzy_score(q, keys[i]);

    handle_key(&mut st, Key::Char(' '), &cfg, &shortcut, &score);
    assert_eq!(st.marked, [0]);
    handle_key(&mut st, Key::Char('/'), &cfg, &shortcut, &score);
    assert_eq!(st.marked, [0]);
    handle_key(&mut st, Key::Char('q'), &cfg, &shortcut, &score);
    assert_eq!(st.visible, Vec::<usize>::new());
    assert_eq!(st.marked, [0]);
    assert_eq!(
        handle_key(&mut st, Key::Enter, &cfg, &shortcut, &score),
        Step::Ignore
    );
    handle_key(&mut st, Key::Backspace, &cfg, &shortcut, &score);
    handle_key(&mut st, Key::Char('两'), &cfg, &shortcut, &score);
    assert_eq!(st.visible, [1]);
    assert_eq!(st.marked, [0]);
    handle_key(&mut st, Key::Char(' '), &cfg, &shortcut, &score);
    assert_eq!(st.marked, [0, 1]);
    assert_eq!(
        handle_key(&mut st, Key::Enter, &cfg, &shortcut, &score),
        Step::Done(vec![0, 1])
    );
}

#[test]
fn search_is_fuzzy_ranked_and_finds_inner_words() {
    let rows = [
        vec!["client".to_owned(), "~/.client".to_owned()],
        vec!["client-kimi".to_owned(), "~/.client-kimi".to_owned()],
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
        let cfg = Spec::default();
        let mut st = State::new(3, 0);
        let sh = |_: &str| None;
        handle_key(&mut st, Key::Char('/'), &cfg, &sh, &score);
        for ch in q.chars() {
            handle_key(&mut st, Key::Char(ch), &cfg, &sh, &score);
        }
        st.visible
    };
    assert_eq!(search("kimi"), [1]);
    assert_eq!(search("skills"), [2]);
    assert_eq!(search(""), [0, 1, 2]);
    assert_eq!(search("cli")[..2], [0, 1]);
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
    let cfg = Spec {
        prompt: "操作",
        actions: &actions,
        ..Spec::default()
    };
    let mut st = State::new(2, 0);
    let sh = |_: &str| None;
    let none = |_: usize, _: &str| None;

    assert_eq!(
        handle_key(&mut st, Key::Char('x'), &cfg, &sh, &none),
        Step::Redraw
    );
    assert_eq!(st.focus, 1);

    let labels: Vec<_> = actions.iter().map(ActionItem::display_label).collect();
    let output = render_picker(&labels, &mut st, &cfg, None, (70, 12)).join("\n");
    assert!(output.contains("$ mise uninstall node@22"), "{output}");
    assert!(!output.contains("$ mise upgrade"));

    assert_eq!(
        handle_key(&mut st, Key::Char('x'), &cfg, &sh, &none),
        Step::Done(vec![1])
    );
}

/// Property: after a resize every rendered picker line fits within the terminal width.
#[test]
fn prop_resize_relayout_keeps_every_line_within_the_new_width() {
    let labels: Vec<String> = (0..40)
        .map(|i| format!("row-{i} 很长的中文标签 /a/very/long/path/{i}"))
        .collect();
    let notes = vec!["说明 ".repeat(30)];
    let cfg = Spec {
        prompt: "mo › 应用 › 一个很长很长的面包屑标题",
        notes: &notes,
        ..Spec::default()
    };
    for (width, height) in [
        (80_u16, 24_u16),
        (30, 10),
        (12, 6),
        (200, 60),
        (4, 4),
        (1, 1),
    ] {
        let mut st = State::new(labels.len(), 7);
        let lines = render_picker(&labels, &mut st, &cfg, Some("名称  路径"), (width, height));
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
/// `MO_PROP_SEED`), `marked` indices (`st.marked`) are STRICTLY preserved across `/` search entry,
/// query edits, `Backspace`, navigation, and `Esc` filter clear — only `Space` toggles a mark
/// and `Enter`/`Right` submits `marked`.
#[test]
fn prop_picker_filter_preserves_marked_indices_across_key_sequences() {
    let items = ["alpha", "beta", "中文项", "AlphaTwo", "gamma"];
    let cfg = Spec {
        prompt: "选择",
        multi: true,
        ..Spec::default()
    };
    let seed = crate::prop_tests::property::seed_or(0x5EED_CAFE_2026);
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
        Key::Right,
        Key::PageDown,
        Key::PageUp,
    ];
    let shortcut = num_shortcut(items.len());
    let score = |i: usize, q: &str| fuzzy_score(q, items[i]);

    for case in 0..120 {
        let mut st = State::new(items.len(), 0);
        st.capacity = 1 + case % items.len();
        // Pre-seed at least one mark in half the cases so `/` immediately tests preservation.
        if case % 2 == 0 {
            handle_key(&mut st, Key::Char(' '), &cfg, &shortcut, &score);
            assert_eq!(st.marked, [0], "seed={seed} case={case}");
        }
        for step in 0..30 {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let idx = usize::try_from((state >> 32) % (keys.len() as u64)).unwrap_or(0);
            let code = keys[idx];
            let was_empty = st.visible.is_empty();
            let marked_before = st.marked.clone();
            let typed = !st.shortcut.is_empty();
            let clearing = code == Key::Esc && st.query.is_some();
            let focused = st.visible.get(st.focus).copied();
            let outcome = handle_key(&mut st, code, &cfg, &shortcut, &score);

            if clearing {
                assert_eq!(st.visible, (0..items.len()).collect::<Ids>());
                assert_eq!(st.focus, focused.unwrap_or(0));
                assert!(st.query.is_none());
            }
            if was_empty && matches!(code, Key::Enter | Key::Right) {
                assert_eq!(outcome, Step::Ignore, "seed={seed} case={case} step={step}");
            }
            // Kills Mutation M5: non-Space, non-submit keys MUST NEVER drop or mutate `marked`.
            let is_submit = matches!(outcome, Step::Done(_));
            if !matches!(code, Key::Char(' ')) && !is_submit {
                assert_eq!(
                    st.marked, marked_before,
                    "M5 violation: key {code:?} altered marked indices (seed={seed} case={case} step={step})"
                );
            }
            assert!(st.visible.iter().all(|&i| i < items.len()));
            assert!(st.marked.iter().all(|&i| i < items.len()));
            assert!(st.visible.is_empty() || st.focus < st.visible.len());
            if let Step::Done(chosen) = outcome {
                assert!(chosen.iter().all(|&i| i < items.len()));
                if !marked_before.is_empty()
                    && (code == Key::Right || (code == Key::Enter && !typed))
                {
                    assert_eq!(chosen, marked_before, "seed={seed} case={case} step={step}");
                }
                break;
            }
        }
    }
}
