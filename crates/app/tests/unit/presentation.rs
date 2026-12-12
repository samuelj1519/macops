#![cfg(test)]
use super::*;

#[test]
fn table_aligns_chinese_and_keeps_the_whole_wrapped_path() {
    let path = "/fixture/config/long/profile/settings.json";
    let rows = vec![
        vec!["本机".into(), path.into()],
        vec!["CLI".into(), "—".into()],
    ];
    let text = table(&["名称", "配置目录"], &rows, 24);
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(
        width(&lines[0][..lines[0].find("配置目录").unwrap_or_default()]),
        6
    );
    assert!(lines.iter().all(|line| width(line) <= 24));
    let wrapped: String = lines[2..lines.len() - 1]
        .iter()
        .map(|line| line.trim_start_matches("本机").trim())
        .collect();
    assert_eq!(wrapped, path);
    // Narrow fallback: aligned `label  value`, never U+3000.
    let narrow = table(&["名称", "配置目录"], &rows, 5);
    assert!(narrow.contains(&format!("配置目录  {path}")), "{narrow}");
    assert!(narrow.contains("名称      本机"), "{narrow}");
    assert!(!narrow.contains('\u{3000}'));
}

#[test]
fn wrapping_uses_terminal_width_for_composed_characters_and_control_prefixes() {
    let planes = "✈️".repeat(30);
    let path = format!("/skills/{planes}/SKILL.md");
    let rendered = table(
        &["名称", "配置目录"],
        &[vec!["demo".into(), path.clone()]],
        32,
    );
    let lines: Vec<_> = rendered.lines().collect();
    assert!(lines.iter().all(|line| width(line) <= 32), "{rendered}");
    let wrapped: String = lines[2..]
        .iter()
        .map(|line| line.trim_start_matches("demo").trim())
        .collect();
    assert_eq!(wrapped, path);
    assert_eq!(fit(&planes, 8), "✈️✈️✈️…");

    let oversized = "❤\u{200d}".repeat(20);
    let partially_wrapped = wrapped_len(&oversized, 4);
    assert!(partially_wrapped > 0 && partially_wrapped < oversized.len());
    assert!(width(&oversized[..partially_wrapped]) <= 4);

    // CE-F1: control characters before multi-byte UTF-8 must never panic on char boundaries.
    let fitted = fit("\t中文", 3);
    assert!(width(&fitted) <= 3, "{fitted:?}");
    let cut = wrapped_len("\t中文", 2);
    assert!("\t中文".is_char_boundary(cut) && cut > 0);
    assert!(width(&"\t中文"[..cut]) <= 2);
    let mid = fit_middle("\t中文很长很长", 5);
    assert!(width(&mid) <= 5, "{mid:?}");
}

// Migrated from `panel_text`/`section_text`: Wave 3B removed ratatui box panels in favor of
// `plain_section` and `picker_labels` / `paint`. Protected behavior: commands use `$`, sections
// use `◆`, control/BiDi text is sanitized, and `plain_width` ignores ANSI SGR codes.
#[test]
fn plain_section_and_paint_preserve_structure_and_sanitize_text() {
    let command = "npx skills add samuelj1519/devnorm-kit@v1.12.0";
    let lines = [
        PanelLine::Section("手动安装"),
        PanelLine::Item("Skills CLI".into()),
        PanelLine::Command(command.into()),
        PanelLine::Note("选择安装范围。\x1b[31m\u{202e}".into()),
        PanelLine::Text("\t中文很长".into()),
    ];
    let plain = plain_section("安装方案\x1b[32m", &lines);
    assert!(plain.contains("◆ 手动安装"), "{plain}");
    assert!(plain.contains(&format!("  $ {command}")), "{plain}");
    assert!(
        !plain.contains('\x1b') && !plain.contains('\u{202e}'),
        "{plain:?}"
    );

    let painted = paint("本机状态", Tone::Emphasis, true);
    assert_eq!(painted, "\x1b[1m本机状态\x1b[0m");
    assert_eq!(plain_width(&painted), width("本机状态"));
    assert_eq!(paint("本机状态", Tone::Emphasis, false), "本机状态");
}

// Migrated from `visible_columns`: Wave 3B replaced it with `picker_labels` and `wrapped_table`.
// Protected behavior: narrow/empty budgets stay readable, never panic, and sanitize headers/cells.
#[test]
fn narrow_and_empty_displays_remain_readable() {
    assert_eq!(fit("宽字段", 3), "宽…");
    assert_eq!(fit("宽字段", 0), "");
    assert_eq!(table(&["名称"], &[], 20), "No records found.\n");
    assert_eq!(
        wrapped_table(
            &["", ""],
            &[vec!["管理器".into(), "disk".into()]],
            12,
            &[8, 12],
            false
        ),
        "管理器  disk\n"
    );
    let (head, labels) = picker_labels(
        &["名称", "路径"],
        &[vec!["demo\x1b[31m".into(), "/a/b/c".into()]],
        10,
        &[],
    );
    assert_ne!(head, "");
    assert_eq!(labels.len(), 1);
    assert!(!labels[0].contains('\x1b'));
    let (empty_head, empty_labels) = picker_labels(&[], &[], 0, &[]);
    assert!(empty_head.is_empty() && empty_labels.is_empty());
}

/// Property: the narrow fallback never emits U+3000 and every table line stays plain text.
#[test]
fn prop_wrapped_table_never_emits_ideographic_spaces() {
    let cells = [
        "本机",
        "/a/b/c",
        "",
        "很长的中文值很长的中文值",
        "x y",
        "✈️",
    ];
    let mut state: u64 = 0x3000_2026;
    for _ in 0..300 {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        let pick = |shift: u32| cells[usize::try_from((state >> shift) % 6).unwrap_or(0)];
        let rows = vec![vec![
            pick(10).to_owned(),
            pick(20).to_owned(),
            pick(30).to_owned(),
        ]];
        let budget = usize::try_from((state >> 40) % 40).unwrap_or(0);
        for show in [true, false] {
            let text = wrapped_table(&["名称", "路径", "说明"], &rows, budget, &[], show);
            assert!(!text.contains('\u{3000}'), "{text:?}");
        }
    }
}

/// Property: middle elision fits the budget and keeps the first and last graphemes.
#[test]
fn prop_fit_middle_keeps_both_ends_within_the_budget() {
    let samples = [
        "/Users/example/.local/share/mise/installs/node/22.12.0",
        "中文路径/很长很长很长/文件.md",
        "✈️✈️✈️✈️✈️✈️✈️✈️✈️",
        "short",
        "\t中文\u{0007}路径",
    ];
    let mut rng = crate::prop_tests::property::Rng::from_salt(992);
    let random: Vec<String> = (0..20)
        .map(|_| rng.string_from(&['a', '中', '🐾', ' ', '/'], 50))
        .collect();
    for sample in samples.into_iter().chain(random.iter().map(String::as_str)) {
        for columns in 0..=60 {
            let fitted = fit_middle(sample, columns);
            assert!(width(&fitted) <= columns, "{sample:?} {columns} {fitted:?}");
            if width(sample) > columns && columns >= 3 {
                let first = sample.graphemes(true).next().unwrap_or_default();
                let last = sample.graphemes(true).next_back().unwrap_or_default();
                assert!(fitted.contains('…'));
                if columns >= 2 + width(first) + width(last) {
                    assert!(
                        fitted.starts_with(first) && fitted.ends_with(last),
                        "{fitted:?}"
                    );
                }
            } else if width(sample) <= columns {
                assert_eq!(fitted, sample);
            }
        }
    }
    assert_eq!(
        fit_middle("~/.local/share/mise/installs/node/22.12.0", 24),
        "~/.local/sha…ode/22.12.0"
    );
}

#[test]
fn soft_wrap_prefers_path_separators_and_never_drops_text() {
    let path = "/private/var/folders/41/jg31h24j12nbqh334m6yzkh40000gn/T/mo-app.31497-0/cwd";
    let mut rest = path;
    let mut parts = Vec::new();
    while !rest.is_empty() {
        let (part, tail) = rest.split_at(soft_wrap_len(rest, 30));
        assert!(width(part) <= 30 && !part.is_empty());
        parts.push(part);
        rest = tail;
    }
    assert_eq!(parts.concat(), path);
    assert_eq!(parts[0], "/private/var/folders/41/");
}

#[test]
fn six_agent_matrix_stays_a_grid_at_80_columns_and_becomes_cards_when_narrow() {
    let agents = ["Codex", "Grok", "agy", "Kimi", "MiMo", "ZCode"];
    let rows = vec![
        ("code-review".to_owned(), vec!["✓".into(); 6]),
        (
            "tdd".to_owned(),
            ["·", "✓", "✓", "⌀", "?", "≠"].map(String::from).to_vec(),
        ),
        (
            "a-very-long-skill-name-that-would-not-fit".to_owned(),
            vec!["✓".into(); 6],
        ),
    ];
    let grid = matrix_lines("技能", &agents, &rows, 77);
    assert_eq!(grid.len(), 4, "{grid:#?}");
    assert!(grid.iter().all(|line| width(line) <= 77), "{grid:#?}");
    assert!(grid[0].starts_with("技能") && grid[0].contains("ZCode"));
    let header_at = grid[0].find("Grok").unwrap_or_default();
    let cell_at = grid[2].find('✓').unwrap_or_default();
    assert_eq!(width(&grid[0][..header_at]) + 1, width(&grid[2][..cell_at]));
    let cards = matrix_lines("技能", &agents, &rows, 30);
    assert!(cards.iter().all(|line| width(line) <= 30), "{cards:#?}");
    assert!(cards.iter().any(|line| line.contains("Codex ✓ ·")));
    assert!(
        cards.len() < 6 * rows.len(),
        "not a vertical wall: {cards:#?}"
    );
}

#[test]
fn prop_aligned_members_hoists_root_and_aligns_within_budget() {
    let root = "~/.agents/skills";
    let uniform: Vec<_> = (0..9)
        .map(|i| (format!("skill-demo-{i:02}"), String::new()))
        .collect();
    let wide = aligned_members(root, "skills · 9 个技能", &uniform, 76);
    assert!(wide[1].contains(root));
    assert!(
        wide[3..].len() <= 4,
        "expected compact multi-column layout on wide terminal: {wide:?}"
    );
    assert!(
        wide[3..].iter().all(|l| !l.contains(root)),
        "root path must not repeat on member lines: {wide:?}"
    );
    assert!(
        wide.iter()
            .all(|l| width(l) <= 76 && !l.contains('\u{3000}'))
    );

    let tagged = vec![
        ("code-review".into(), "v1.2.0".into()),
        ("中文技能名".into(), "⚠ 同名冲突".into()),
        ("tdd".into(), String::new()),
    ];
    let mut rng = crate::prop_tests::property::Rng::from_salt(994);
    for cols in [12, 24, 40, 80]
        .into_iter()
        .chain((0..48).map(|_| 12 + rng.range(96)))
    {
        let lines = aligned_members(root, "gh-skill · 3 个技能", &tagged, cols);
        assert!(
            lines
                .iter()
                .all(|l| width(l) <= cols && !l.contains('\u{3000}')),
            "cols={cols} overflowed: {lines:?}"
        );
        if cols >= 40 {
            let m0 = &lines[3];
            let m1 = &lines[4];
            let p0 = width(m0.split("v1.2.0").next().unwrap_or_default());
            let p1 = width(m1.split('⚠').next().unwrap_or_default());
            assert_eq!(
                p0, p1,
                "second column must align by display width: {lines:?}"
            );
        }
    }
}

#[test]
fn prop_soft_wrap_is_lossless_and_stops_at_the_requested_page() {
    crate::prop_tests::property::check_prop(
        "visible rows agree with the whole transcript",
        986,
        120,
        |r| {
            (
                r.string_from(&['a', ' ', '/', '中', '\u{301}', '🐾', '_'], 100),
                (r.range(20), r.range(12)),
            )
        },
        |(line, (width, cap))| {
            let cols = width + 1;
            let chunks: Vec<_> = wrap_soft(line, cols).collect();
            let page = wrap_notes(std::slice::from_ref(line), cols, *cap);
            if chunks.concat() != *line || page != chunks[..chunks.len().min(*cap)] {
                return Err(format!("{chunks:?} vs {page:?}"));
            }
            Ok(())
        },
    );
    assert_eq!(wrap_soft("中", 1).collect::<Vec<_>>(), ["中"]);
    assert!(width("中") > 1);
}
