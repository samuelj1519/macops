#![cfg(test)]
use super::*;
use std::{fs, os::unix::fs::symlink};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn scratch(name: &str) -> std::io::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("mo-util-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

#[test]
fn quote_round_trips_through_a_posix_shell() -> TestResult {
    let samples = [
        "",
        "plain",
        "--package=skills@1.10.1",
        "with space",
        "it's",
        "$HOME",
        "a;b|c&d",
        "~/x",
        "中文 路径",
        "'",
    ];
    for sample in samples {
        let quoted = quote(sample);
        let echoed = std::process::Command::new("/bin/sh")
            .args(["-c", &format!("printf %s {quoted}")])
            .output()?;
        assert_eq!(String::from_utf8(echoed.stdout)?, sample, "{quoted}");
    }
    assert_eq!(quote(""), "''");
    assert_eq!(quote("--package=skills@1.10.1"), "--package=skills@1.10.1");
    Ok(())
}

#[test]
fn command_line_keeps_argv_order_and_never_carries_environment() {
    let args = vec!["update".to_owned(), String::new(), "two words".to_owned()];
    let line = command_line(Path::new("/nonexistent/bin/tool"), &args);
    assert_eq!(line, "/nonexistent/bin/tool update '' 'two words'");
    assert!(!line.contains("PATH="));
    let line = command_line(Path::new("/bin/sh"), &["-c".into()]);
    assert!(line == "sh -c" || line == "/bin/sh -c", "{line}");
}

#[test]
fn source_keys_are_canonical_and_reject_traversal_and_controls() {
    assert_eq!(
        source_key("https://github.com/MattPocock/Skills.git/").as_deref(),
        Some("mattpocock/skills")
    );
    assert_eq!(
        source_key("git@github.com:Owner/Pack").as_deref(),
        Some("owner/pack")
    );
    assert_eq!(
        source_key("/Local/Market/").as_deref(),
        Some("/Local/Market")
    );
    assert_eq!(source_key("owner/../escape"), None);
    assert_eq!(source_key("owner/\u{1b}[31m"), None);
    assert_eq!(source_key("   "), None);
}

#[test]
fn bounded_readers_refuse_links_and_oversize_and_cut_heads_on_char_boundaries() -> TestResult {
    let dir = scratch("read")?;
    let file = dir.join("SKILL.md");
    fs::write(&file, "---\nname: 中文\n---\nbody")?;
    assert_eq!(
        read_regular_limited(&file, 64)?,
        "---\nname: 中文\n---\nbody"
    );
    assert!(read_regular_limited(&file, 4).is_err());
    let head = read_head_bytes(&file, 14)?;
    assert!(
        "---\nname: 中文".starts_with(&head) && !head.is_empty(),
        "{head:?}"
    );
    let link = dir.join("link.md");
    symlink(&file, &link)?;
    assert!(read_regular_limited(&link, 64).is_err());
    assert!(read_head_bytes(&link, 64).is_err());
    assert!(read_regular_limited(&dir, 64).is_err());
    fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn strict_json_rejects_duplicates_at_every_depth_trailing_data_and_deep_nesting() {
    assert!(parse_json_strict(r#"{"a":1,"b":[{"c":true}]}"#).is_ok());
    assert!(parse_json_strict(r#"{"a":1,"a":2}"#).is_err());
    assert!(parse_json_strict(r#"{"x":[{"a":1,"a":2}]}"#).is_err());
    assert!(parse_json_strict(r#"{"a":1} trailing"#).is_err());
    assert!(parse_json_strict(r#""\ud800""#).is_err());
    let nested = |depth: usize| format!("{}{}", "[".repeat(depth), "]".repeat(depth));
    assert!(parse_json_strict(&nested(100)).is_ok());
    assert!(parse_json_strict(&nested(DEFAULT_MAX_DEPTH + 1)).is_err());
    assert!(parse_json_depth(&nested(33), 32).is_err());
    assert!(parse_json_depth(&nested(32), 32).is_ok());
}

#[test]
fn exit_codes_follow_native_status_and_signals() {
    use std::os::unix::process::ExitStatusExt as _;
    assert_eq!(exit_code(ExitStatus::from_raw(0)), ExitCode::SUCCESS);
    assert_eq!(exit_code(ExitStatus::from_raw(23 << 8)), ExitCode::from(23));
    assert_eq!(exit_code(ExitStatus::from_raw(2)), ExitCode::from(130));
    assert!(interrupted(ExitStatus::from_raw(2)));
    assert!(interrupted(ExitStatus::from_raw(130 << 8)));
    assert!(!interrupted(ExitStatus::from_raw(1 << 8)));
}

#[test]
fn fuzzy_finds_word_starts_and_ranks_them_above_scattered_hits() {
    assert!(fuzzy_score("kimi", "claude-kimi").is_some());
    assert!(fuzzy_score("skills", "mattpocock/skills").is_some());
    assert!(fuzzy_score("技能", "共享 技能 目录").is_some());
    assert!(fuzzy_score("xyz", "claude-kimi").is_none());
    assert_eq!(fuzzy_score("", "anything"), Some(0));
    let boundary = fuzzy_score("ck", "claude-kimi");
    let scattered = fuzzy_score("ck", "acaxkx");
    assert!(boundary > scattered, "{boundary:?} {scattered:?}");
    let prefix = fuzzy_score("cla", "claude");
    let inner = fuzzy_score("cla", "uncla");
    assert!(prefix > inner, "{prefix:?} {inner:?}");
}

/// Property: every prefix hit is a fuzzy hit, and every fuzzy hit contains the query as a
/// case-insensitive subsequence.
#[test]
fn prop_fuzzy_is_a_superset_of_prefix_and_implies_subsequence() {
    let alphabet: Vec<char> = "abcAB-/_.@: 中文kim".chars().collect();
    let mut state: u64 = 0x00F0_771E_2026;
    let mut next = |bound: usize| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(state >> 33).unwrap_or(0) % bound.max(1)
    };
    for _ in 0..2000 {
        let length = next(12);
        let candidate: String = (0..length)
            .map(|_| alphabet[next(alphabet.len())])
            .collect();
        let query: String = if next(2) == 0 {
            candidate.chars().take(next(length + 1)).collect()
        } else {
            (0..next(4))
                .map(|_| alphabet[next(alphabet.len())])
                .collect()
        };
        let lowered = query.to_lowercase();
        if candidate.to_lowercase().starts_with(&lowered) {
            assert!(
                fuzzy_score(&query, &candidate).is_some(),
                "{query:?} {candidate:?}"
            );
        }
        if fuzzy_score(&query, &candidate).is_some() {
            let mut rest = candidate
                .to_lowercase()
                .chars()
                .collect::<Vec<_>>()
                .into_iter();
            assert!(
                lowered
                    .chars()
                    .all(|wanted| rest.any(|seen| seen == wanted)),
                "{query:?} {candidate:?}"
            );
        }
    }
}

#[test]
fn home_dir_is_absolute_and_canonical() -> TestResult {
    let home = home_dir()?;
    assert!(home.is_absolute());
    assert_eq!(home.canonicalize()?, home);
    Ok(())
}
