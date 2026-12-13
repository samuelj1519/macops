#![cfg(test)]
use super::*;

#[test]
fn keys_display_serialize_and_print_pasteable_selector_flags() -> Result<(), serde_json::Error> {
    let key = ObjectKey::new("mise", "node@22.12.0", "/work/my repo/mise.toml");
    assert_eq!(
        key.to_string(),
        "mise · node@22.12.0 · /work/my repo/mise.toml"
    );
    assert_eq!(
        key.flags(),
        "--manager mise --id node@22.12.0 --scope '/work/my repo/mise.toml'"
    );
    assert_eq!(
        serde_json::to_string(&key)?,
        r#"{"manager":"mise","id":"node@22.12.0","scope":"/work/my repo/mise.toml"}"#
    );
    Ok(())
}

#[test]
fn selectors_match_exactly_or_by_name_and_empty_matches_everything() {
    let keys = [
        ObjectKey::new("mise", "node@22.12.0", "global"),
        ObjectKey::new("homebrew", "homebrew/core/node", "/opt/homebrew/Cellar"),
        ObjectKey::new("mise", "python@3.13", "global"),
    ];
    assert_eq!(Selector::default(), Selector::new(None, None, None));
    assert_eq!(
        keys.iter()
            .filter(|key| Selector::default().matches(key))
            .count(),
        3
    );
    let mise = Selector::new(Some("mise"), None, Some("global"));
    assert_eq!(keys.iter().filter(|key| mise.matches(key)).count(), 2);
    let node = Selector::new(None, Some("node"), None);
    assert!(!node.matches(&keys[0]));
    assert!(node.matches_named(&keys[0], "node"));
    assert!(!node.matches_named(&keys[0], "different-alias"));
    assert!(node.matches_named(&keys[1], "node"));
    assert!(!node.matches_named(&keys[2], "python"));
    let exact = Selector::new(Some("homebrew"), Some("homebrew/core/node"), None);
    assert!(exact.matches(&keys[1]) && !exact.matches(&keys[0]));
}
