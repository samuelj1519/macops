use crate::i18n::{self, Lang, Source};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

fn manifest_dir() -> PathBuf {
    std::env::var_os("CARGO_MANIFEST_DIR")
        .map_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")), PathBuf::from)
}

fn catalog(lang: &str) -> BTreeMap<String, String> {
    let raw = fs::read_to_string(manifest_dir().join(format!("locales/{lang}.toml"))).unwrap();
    let mut stack = vec![(String::new(), toml::from_str::<toml::Table>(&raw).unwrap())];
    let mut map = BTreeMap::new();
    while let Some((prefix, table)) = stack.pop() {
        for (name, value) in table {
            let key = format!("{prefix}{name}");
            if let toml::Value::Table(inner) = value {
                stack.push((format!("{key}."), inner));
            } else {
                assert!(
                    map.insert(key, value.as_str().unwrap().to_owned())
                        .is_none()
                );
            }
        }
    }
    map
}

fn sources(mut read: impl FnMut(&std::path::Path, &str)) {
    let src_root = manifest_dir().join("src");
    let mut stack = vec![src_root];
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
            read(&p, &fs::read_to_string(&p).unwrap());
        }
    }
}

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
    let en = catalog("en");
    let zh = catalog("zh-CN");
    assert!(!en.is_empty(), "en.toml must not be empty");
    let en_keys: BTreeSet<&str> = en.keys().map(String::as_str).collect();
    assert!(i18n::compiled_keys().eq(en_keys.iter().copied()));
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
        for (lang, expected) in [(Lang::En, ev), (Lang::ZhCn, zv)] {
            let actual = i18n::with_test_lang(lang, || i18n::t_dyn(k));
            assert_eq!(actual, Some(expected.as_str()), "{lang:?} {k}");
        }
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
    let en = catalog("en");
    let mut missing = Vec::new();
    sources(|p, text| {
        for pat in ["i18n::t(\"", "i18n::tf(\"", "t(\"", "tf(\""] {
            let mut rest = text;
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
    });
    assert!(
        missing.is_empty(),
        "missing i18n keys in en.toml: {missing:#?}"
    );
}

#[test]
fn production_sources_contain_no_hardcoded_cjk_literals() {
    let mut offenders = Vec::new();
    sources(|p, text| {
        for (idx, line) in text.lines().enumerate() {
            if line.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)) {
                offenders.push(format!("{}:{}: {}", p.display(), idx + 1, line.trim()));
            }
        }
    });
    assert!(
        offenders.is_empty(),
        "hardcoded CJK found in production Rust sources (move to crates/app/locales/*.toml):\n{}",
        offenders.join("\n")
    );
}

#[test]
fn every_locale_key_is_referenced_in_production_source_or_cli_tree() {
    use crate::cli::Cli;
    use clap::CommandFactory as _;

    fn collect_cli(
        cmd: &clap::Command,
        parents: &[String],
        root: bool,
        out: &mut BTreeSet<String>,
    ) {
        let mut path = parents.to_vec();
        if root {
            out.insert("cli.cmd.mo".into());
        } else {
            path.push(cmd.get_name().to_owned());
            out.insert(format!("cli.cmd.{}", path.join(".")));
        }
        for arg in cmd.get_arguments() {
            out.insert(format!("cli.arg.{}", arg.get_id().as_str()));
            if let Some(vns) = arg.get_value_names() {
                for vn in vns {
                    out.insert(format!("cli.val.{vn}"));
                }
            }
        }
        for sub in cmd.get_subcommands() {
            collect_cli(sub, &path, false, out);
        }
    }

    let en = catalog("en");
    let mut cli_keys = BTreeSet::new();
    collect_cli(&Cli::command(), &[], true, &mut cli_keys);

    let mut all_src = String::new();
    sources(|_, text| {
        all_src.push_str(text);
        all_src.push('\n');
    });

    let mut unused = Vec::new();
    for key in en.keys() {
        if key.starts_with("clap.") || cli_keys.contains(key) {
            continue;
        }
        let quoted = format!("\"{key}\"");
        if !all_src.contains(&quoted) {
            unused.push(key.clone());
        }
    }
    assert!(
        unused.is_empty(),
        "unused locale keys in en.toml (remove from both en.toml and zh-CN.toml): {unused:#?}"
    );
}

#[test]
fn prop_interpolation_treats_supplied_values_as_literal_text() {
    crate::prop_tests::property::check_prop(
        "literal display values",
        991,
        32,
        |r| r.string_from(&['a', '中', '/', '{', '}', ' '], 32),
        |s| {
            let value = format!("{s}{{scope}}");
            for lang in [Lang::En, Lang::ZhCn] {
                let line = i18n::with_test_lang(lang, || {
                    i18n::tf2("dispatch.preview_header", "title", &value, "scope", "/tmp")
                });
                if !line.contains(&value) || !line.ends_with("/tmp") {
                    return Err(line);
                }
            }
            Ok(())
        },
    );
}
