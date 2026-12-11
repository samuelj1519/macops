#![cfg(test)]

use crate::cli::Cli;
use crate::help::{index_block, page, stamped, vercel_update_scope};
use crate::i18n::{self, Lang};
use crate::terminal::presentation;
use clap::CommandFactory as _;

fn with_lang<T>(lang: Lang, f: impl FnOnce() -> T) -> T {
    i18n::with_test_lang(lang, f)
}

fn walk(command: &clap::Command, prefix: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
    let mut visible_children = false;
    for sub in command.get_subcommands() {
        if sub.is_hide_set() || sub.get_name() == "help" {
            continue;
        }
        visible_children = true;
        prefix.push(sub.get_name().to_owned());
        walk(sub, prefix, out);
        prefix.pop();
    }
    if !visible_children && !prefix.is_empty() {
        out.push(prefix.clone());
    }
}

fn assert_localized(command: &mut clap::Command) {
    let text = command.render_long_help().to_string();
    for banned in [
        "Usage:",
        "Commands:",
        "Options:",
        "Arguments:",
        "Print this message",
        "Print help",
    ] {
        assert!(
            !text.contains(banned),
            "command `{}` leaked English clap text `{banned}`:\n{text}",
            command.get_name()
        );
    }
    for subcommand in command.get_subcommands_mut() {
        assert_localized(subcommand);
    }
}

#[test]
fn every_leaf_page_contains_its_generated_usage() {
    let root = Cli::command();
    let mut paths = Vec::new();
    walk(&root, &mut Vec::new(), &mut paths);
    assert!(paths.len() > 20, "expected >20 leaves, got {}", paths.len());
    for path in paths {
        let text = page(&path).unwrap_or_else(|error| panic!("{path:?}: {error}"));
        let shown = format!("mo {}", path.join(" "));
        assert!(text.contains(&shown), "missing `{shown}` in:\n{text}");
    }
}

#[test]
fn every_command_including_builtin_help_is_localized_in_chinese_and_defaults_to_english() {
    with_lang(Lang::En, || {
        let mut command = stamped();
        let text = command.render_long_help().to_string();
        assert!(text.contains("Usage") && text.contains("Options:"));
        assert!(!text.contains("用法") && !text.contains("选项:"));
    });
    with_lang(Lang::ZhCn, || {
        let mut command = stamped();
        assert_localized(&mut command);
    });
}

// Migrated from legacy `skill` -> `cap` alias test: top-level `mo skill`, `mo pack`,
// `mo plugin`, and `mo market` are now first-class shortcuts alongside `mo cap`/`mo agent`,
// and unknown `tldr` paths must sanitize ANSI/OSC/BiDi characters (CE-F2).
#[test]
fn top_level_shortcuts_work_and_unknown_tldr_paths_are_sanitized() {
    for shortcut in [
        &["skill", "list"][..],
        &["pack", "catalog"],
        &["plugin", "list"],
        &["market", "list"],
    ] {
        let args: Vec<String> = shortcut.iter().map(|s| (*s).to_owned()).collect();
        let text = page(&args).unwrap_or_else(|error| panic!("{args:?}: {error}"));
        assert!(text.contains(&format!("mo {}", shortcut.join(" "))));
    }

    with_lang(Lang::En, || {
        let missing = page(&["missing".into()]).unwrap_err();
        assert!(missing.contains("unknown command") && missing.contains("mo missing"));

        // CE-F2: unknown tldr path tokens must be sanitized before display.
        let hostile = "\x1b[31mINJECTED\x1b[0m\x1b]0;pwned\x07\u{202e}spoof";
        let err = page(&[hostile.into()]).unwrap_err();
        assert!(err.contains("unknown command"));
        assert!(
            !err.contains('\x1b') && !err.contains('\x07') && !err.contains('\u{202e}'),
            "CE-F2 unsanitized tldr error: {err:?}"
        );
    });
    with_lang(Lang::ZhCn, || {
        let missing = page(&["missing".into()]).unwrap_err();
        assert!(missing.contains("没有这个命令") && missing.contains("mo missing"));
    });
}

// Migrated from `mo recommend` assertion: CLI dropped `recommend` (owned by `skills/mo/SKILL.md`)
// and promoted `skill`/`pack`/`plugin`/`market` to top-level shortcuts.
// Protected behavior: root index stays compact, lists top-level shortcuts, respects color flag,
// and aligns CJK/ASCII entries by display width (B11.2 / kills M6e).
#[test]
fn root_index_aligns_entries_by_display_width_and_respects_color_flag() {
    let plain = index_block(&Cli::command(), false);
    assert!(plain.contains("mo app list"));
    assert!(plain.contains("mo cap skill"));
    assert!(plain.contains("mo skill list"));
    assert!(plain.contains("mo pack list"));
    assert!(plain.contains("mo plugin list"));
    assert!(plain.contains("mo market list"));
    assert!(!plain.contains("mo cap skill list"));
    assert!(!plain.contains("--manager") && !plain.contains("--preview"));
    assert!(plain.contains("mo tldr") && !plain.contains("mo recommend"));
    assert!(!plain.contains('\u{1b}'));

    let colored = index_block(&Cli::command(), true);
    assert!(colored.contains('\u{1b}'));
    assert!(colored.contains("mo app list"));
    assert!(colored.contains("app"));

    // B11.2 / kills M6e: mixed CJK and ASCII command labels align descriptions by display width.
    let synthetic = clap::Command::new("mo")
        .subcommand(clap::Command::new("app").about("描述"))
        .subcommand(clap::Command::new("配置").about("描述"))
        .subcommand(clap::Command::new("技能管理").about("描述"));
    let block = index_block(&synthetic, false);
    let cols: Vec<usize> = block
        .lines()
        .filter_map(|line| {
            line.find("描述")
                .map(|idx| presentation::width(&line[..idx]))
        })
        .collect();
    assert_eq!(cols.len(), 3, "expected 3 aligned rows:\n{block}");
    assert!(
        cols.windows(2).all(|w| w[0] == w[1]),
        "B11.2 CJK display-width misalignment {cols:?}:\n{block}"
    );
}

// Migrated from `crate::guide::VERCEL_UPDATE_SCOPE`: constant now lives in `crate::help`,
// and optional `--preview` renders in brackets `[--preview]`.
#[test]
fn help_subcommand_stops_at_positionals_and_write_notes_stay_visible() {
    with_lang(Lang::En, || {
        let command = stamped();
        let install = command
            .find_subcommand("app")
            .and_then(|app| app.find_subcommand("install"))
            .unwrap();
        let before = install.get_before_help().unwrap().to_string();
        assert!(before.contains("mo app install") && before.contains("[--preview]"));

        let show = command
            .find_subcommand("config")
            .and_then(|config| config.find_subcommand("show"))
            .unwrap();
        assert!(show.find_subcommand("help").is_none());

        let cap_page = page(&["cap".into()]).unwrap();
        assert!(cap_page.contains(vercel_update_scope()));
        assert!(!cap_page.contains("npx "));
        assert!(
            cap_page
                .lines()
                .any(|line| line.contains("mo cap pack native update")
                    && line.contains("[--preview]"))
        );

        let pack_page = page(&["pack".into()]).unwrap();
        assert!(pack_page.contains(vercel_update_scope()));
        assert!(
            pack_page
                .lines()
                .any(|line| line.contains("mo pack native update") && line.contains("[--preview]"))
        );

        let uninstall = command
            .find_subcommand("app")
            .and_then(|app| app.find_subcommand("uninstall"))
            .unwrap();
        assert!(
            uninstall
                .get_after_help()
                .unwrap()
                .to_string()
                .contains("exact-version")
        );
    });
}
