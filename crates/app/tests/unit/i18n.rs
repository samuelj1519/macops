use crate::i18n::{self, Lang, Source};
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

fn placeholders(s: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'{'
            && let Some(end) = bytes[i + 1..].iter().position(|&b| b == b'}')
        {
            let inner = &s[i + 1..i + 1 + end];
            if !inner.is_empty()
                && inner
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                out.insert(inner.to_owned());
            }
            i += end + 2;
            continue;
        }
        i += 1;
    }
    out
}

#[test]
fn locale_catalogs_have_identical_keys_and_placeholders() {
    let (en_raw, zh_raw) = i18n::raw_catalogs();
    let en = i18n::parse_catalog(en_raw);
    let zh = i18n::parse_catalog(zh_raw);
    assert!(!en.is_empty(), "en.toml must not be empty");
    let en_keys: BTreeSet<&str> = en.keys().map(String::as_str).collect();
    let zh_keys: BTreeSet<&str> = zh.keys().map(String::as_str).collect();
    let missing_in_zh: Vec<_> = en_keys.difference(&zh_keys).copied().collect();
    let extra_in_zh: Vec<_> = zh_keys.difference(&en_keys).copied().collect();
    assert!(
        missing_in_zh.is_empty(),
        "keys in en.toml missing from zh-CN.toml: {missing_in_zh:?}"
    );
    assert!(
        extra_in_zh.is_empty(),
        "extra keys in zh-CN.toml missing from en.toml: {extra_in_zh:?}"
    );
    for (k, ev) in &en {
        let zv = &zh[k];
        assert_eq!(
            placeholders(ev),
            placeholders(zv),
            "placeholder mismatch for i18n key `{k}`:\n  en: {ev}\n  zh: {zv}"
        );
    }
}

#[test]
fn lang_resolution_follows_flag_env_config_default_precedence() {
    assert_eq!(
        i18n::resolve_with(None, None, None),
        (Lang::En, Source::Default)
    );
    assert_eq!(
        i18n::resolve_with(None, None, Some("lang = \"zh-CN\"\n")),
        (Lang::ZhCn, Source::Config)
    );
    assert_eq!(
        i18n::resolve_with(None, Some("en"), Some("lang = \"zh-CN\"\n")),
        (Lang::En, Source::Env)
    );
    assert_eq!(
        i18n::resolve_with(Some("zh"), Some("en"), Some("lang = \"en\"\n")),
        (Lang::ZhCn, Source::Flag)
    );
    // Invalid values fall through cleanly to lower-priority sources / default English.
    assert_eq!(
        i18n::resolve_with(Some("invalid"), Some("zh"), None),
        (Lang::ZhCn, Source::Env)
    );
    assert_eq!(
        i18n::resolve_with(None, Some("bogus"), Some("lang = \"nope\"")),
        (Lang::En, Source::Default)
    );
}

#[test]
fn all_static_i18n_keys_in_source_exist_in_en_catalog() {
    let (en_raw, _) = i18n::raw_catalogs();
    let en = i18n::parse_catalog(en_raw);
    let src_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut stack = vec![src_root];
    let mut missing = Vec::new();
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let p = entry.unwrap().path();
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            if p.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name == "tests.rs" || name.ends_with("_tests.rs") {
                continue;
            }
            let text = fs::read_to_string(&p).unwrap();
            for pat in ["i18n::t(\"", "i18n::tf(\"", "t(\"", "tf(\""] {
                let mut rest = text.as_str();
                while let Some(idx) = rest.find(pat) {
                    let after = &rest[idx + pat.len()..];
                    if let Some(end) = after.find('"') {
                        let key = &after[..end];
                        if key.contains('.') && !en.contains_key(key) {
                            missing.push(format!("{}: `{key}`", p.display()));
                        }
                    }
                    rest = after;
                }
            }
        }
    }
    assert!(
        missing.is_empty(),
        "missing i18n keys in en.toml: {missing:#?}"
    );
}

#[test]
fn production_sources_contain_no_hardcoded_cjk_literals() {
    let src_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut stack = vec![src_root];
    let mut offenders = Vec::new();
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let p = entry.unwrap().path();
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            if p.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name == "tests.rs" || name.ends_with("_tests.rs") {
                continue;
            }
            let text = fs::read_to_string(&p).unwrap();
            for (idx, line) in text.lines().enumerate() {
                if line.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)) {
                    offenders.push(format!("{}:{}: {}", p.display(), idx + 1, line.trim()));
                }
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "hardcoded CJK found in production Rust sources (move to crates/app/locales/*.toml):\n{}",
        offenders.join("\n")
    );
}
