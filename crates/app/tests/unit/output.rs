use super::sanitize;

#[test]
fn terminal_text_escapes_control_and_bidi_characters() {
    let input = "配置\nplan\x1b\u{202e}\u{2066}";
    assert_eq!(sanitize(input, true), "配置\nplan\\u{1b}\\u{202e}\\u{2066}");
    assert_eq!(
        sanitize(input, false),
        "配置\\nplan\\u{1b}\\u{202e}\\u{2066}"
    );
}
