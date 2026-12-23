#![cfg(test)]
use super::*;

const HOSTILE: &str = "路径\u{1b}[31m红\u{1b}]0;title\u{7}\u{202e}反转";

// Migrated from `message`/`result`: Wave 3B compacted operation primitives into `msg`/`unknown`/`emit`.
// Protected behavior: CE-F3 non-interactive sanitization of controls/BiDi, and CE-F6 same-stream
// delivery for `unknown` heading + body.
#[test]
fn plain_messages_and_unknown_results_are_sanitized_and_stay_on_one_stream() -> io::Result<()> {
    let mut out = Vec::new();
    msg(&mut out, HOSTILE, Some(Tone::Warning))?;
    // CE-F6: heading and body of `unknown` share the caller's stream.
    unknown(&mut out, HOSTILE)?;
    let text = String::from_utf8_lossy(&out);
    assert!(
        !text.contains('\u{1b}') && !text.contains('\u{7}') && !text.contains('\u{202e}'),
        "CE-F3 unsanitized output: {text:?}"
    );
    assert_eq!(text.matches("路径").count(), 2, "{text}");
    Ok(())
}

#[test]
fn rich_emit_uses_one_rail_and_wraps_without_dropping_text() -> io::Result<()> {
    let mut out = Vec::new();
    let value = format!("{HOSTILE} {}", "/very/long/path".repeat(12));
    emit(&mut out, &value, None, Tone::Muted)?;
    let text = String::from_utf8_lossy(&out);
    assert!(text.lines().all(|line| line.starts_with("▍ ")), "{text}");
    assert!(
        !text.contains('\u{1b}') && !text.contains('\u{7}') && !text.contains('\u{202e}'),
        "{text:?}"
    );
    let joined: String = text.lines().map(|line| &line["▍ ".len()..]).collect();
    assert_eq!(joined, sanitize(&value, true));
    Ok(())
}

#[test]
fn machine_formats_are_stable_and_sanitize_tsv_cells() -> io::Result<()> {
    let rows = vec![vec![
        "a\tb".to_owned(),
        "c\nd".to_owned(),
        "e\x1b[31m\u{202e}".to_owned(),
    ]];
    let mut out = Vec::new();
    OutputFormat::Tsv.rows(&mut out, &["列1", "列2", "列3"], &rows)?;
    let tsv = String::from_utf8_lossy(&out);
    assert!(
        !tsv.contains('\x1b') && !tsv.contains('\u{202e}'),
        "{tsv:?}"
    );
    assert_eq!(tsv, "列1\t列2\t列3\na b\tc d\te\\u{1b}[31m\\u{202e}\n");

    let clean = vec![vec!["node".to_owned(), "mise".to_owned()]];
    let mut out = Vec::new();
    OutputFormat::Json.rows(&mut out, &["name", "manager"], &clean)?;
    assert_eq!(
        String::from_utf8_lossy(&out),
        "[{\"manager\":\"mise\",\"name\":\"node\"}]\n"
    );
    Ok(())
}

#[test]
fn prop_json_rows_keep_order_and_exact_cell_bytes() {
    crate::prop_tests::property::check_prop(
        "json rows",
        1013,
        72,
        |r| {
            (0..r.range(12))
                .map(|_| {
                    (0..r.range(6))
                        .map(|_| r.string_from(&['中', 'x', '\\', '\n', '\t', '"', '\u{202e}'], 18))
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>()
        },
        |rows| {
            let keys = ["z", "a", "b", "a"];
            let mut buf = Vec::new();
            OutputFormat::Json.rows(&mut buf, &keys, rows).unwrap();
            let expected: Vec<_> = rows
                .iter()
                .map(|row| {
                    let mut record = serde_json::json!({});
                    for (name, value) in keys.iter().zip(row) {
                        record[name] = value.clone().into();
                    }
                    record
                })
                .collect();
            let text = format!("{}\n", serde_json::Value::Array(expected));
            if buf != text.as_bytes() {
                return Err(format!("expected {text}, got {buf:?}"));
            }
            Ok(())
        },
    );
}

#[test]
fn verdict_result_to_sanitizes_and_renders_plain_and_rich() -> io::Result<()> {
    let ok = std::process::Command::new("/bin/sh")
        .args(["-c", "exit 0"])
        .status()?;
    let notes = [(Tone::Muted, format!("note {HOSTILE}"))];
    let mut plain = Vec::new();
    verdict_result_to(
        &mut plain,
        (false, false, 80),
        Tone::Active,
        &format!("= headline {HOSTILE}"),
        ok,
        &notes,
        Some(&format!("Readback {HOSTILE}")),
    )?;
    let plain_text = String::from_utf8_lossy(&plain);
    assert!(
        !plain_text.contains('\u{1b}')
            && !plain_text.contains('\u{7}')
            && !plain_text.contains('\u{202e}'),
        "{plain_text:?}"
    );
    let lines: Vec<_> = plain_text.lines().collect();
    assert_eq!(lines.len(), 4, "{plain_text}");
    assert!(lines[0].starts_with("= headline "), "{plain_text}");
    assert!(lines[1].starts_with("note "), "{plain_text}");
    assert!(lines[2].contains("Exited with status 0"), "{plain_text}");
    assert!(lines[3].starts_with("Readback "), "{plain_text}");

    let mut rich = Vec::new();
    verdict_result_to(
        &mut rich,
        (true, true, 80),
        Tone::Success,
        "✓ Upgraded · demo · 1.0 → 2.0",
        ok,
        &notes,
        Some("Readback · demo · /p · change observed · 1.0 → 2.0"),
    )?;
    let rich_text = String::from_utf8_lossy(&rich);
    assert!(rich_text.contains("▍ "), "{rich_text}");
    assert!(rich_text.contains("\x1b[32m"), "{rich_text}");
    assert!(
        rich_text.contains("✓ Upgraded · demo · 1.0 → 2.0"),
        "{rich_text}"
    );
    assert!(rich_text.contains("Exited with status 0"), "{rich_text}");
    assert!(
        !rich_text.contains('\u{202e}') && !rich_text.contains('\u{7}'),
        "{rich_text:?}"
    );
    Ok(())
}
