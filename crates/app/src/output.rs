pub(crate) fn escaped(ch: char) -> bool {
    let bidi = matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    ch.is_control() || bidi
}
pub(crate) fn sanitize(value: &str, multiline: bool) -> String {
    let mut clean = String::with_capacity(value.len());
    for ch in value.chars() {
        if (ch != '\n' || !multiline) && escaped(ch) {
            clean.extend(ch.escape_default());
        } else {
            clean.push(ch);
        }
    }
    clean
}
#[cfg(test)]
#[path = "../tests/unit/output.rs"]
mod tests;
