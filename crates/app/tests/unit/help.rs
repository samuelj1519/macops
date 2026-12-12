#![cfg(test)]

use crate::cli::Cli;
use crate::help::{index_block, stamped, vercel_update_scope};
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
fn every_leaf_help_contains_its_generated_usage() {
    with_lang(Lang::En, || {
        let root = stamped();
        let mut paths = Vec::new();
        walk(&root, &mut Vec::new(), &mut paths);
        assert!(
            paths.len() >= 30,
            "expected >=30 leaves, got {}",
            paths.len()
        );
        for path in paths {
            let mut cur = &root;
            for seg in &path {
                cur = cur
                    .find_subcommand(seg)
                    .unwrap_or_else(|| panic!("missing subcommand {seg} in {path:?}"));
            }
            let before = cur.get_before_help().unwrap().to_string();
            let shown = format!("mo {}", path.join(" "));
            assert!(before.contains(&shown), "missing `{shown}` in:\n{before}");
        }
    });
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
        let zh_root = command.render_long_help().to_string();
        assert_localized(&mut command);
        // Regression: every subcommand must receive its own localized `cli.cmd.<path>` about
        // string rather than falling back to the root `cli.cmd.mo` description.
        for expected in [
            "查看和管理本机应用",
            "按来源查看和管理能力包",
            "检查并清理失效的技能软链",
            "列出 Claude Code 与 Codex 已装插件",
            "查看或保存显示语言（en 或 zh）",
        ] {
            assert!(
                zh_root.contains(expected),
                "zh root help missing distinct subcommand description `{expected}`:\n{zh_root}"
            );
        }
    });
}

#[test]
fn root_index_is_flat_seven_domains_aligned_by_display_width() {
    let plain = index_block(&Cli::command(), false);
    for expected in [
        "mo app list",
        "mo agent list",
        "mo skill list",
        "mo pack list",
        "mo plugin list",
        "mo market list",
        "mo config list",
        "mo lang",
    ] {
        assert!(plain.contains(expected), "missing `{expected}`:\n{plain}");
    }
    for removed in [
        "mo cap",
        "mo agent plugin",
        "mo agent marketplace",
        "mo skill configure",
        "mo pack configure",
        "mo pack doctor",
        "mo tldr",
        "mo recommend",
        "--caller-dir",
    ] {
        assert!(!plain.contains(removed), "unexpected `{removed}`:\n{plain}");
    }
    assert!(!plain.contains('\u{1b}'));

    let colored = index_block(&Cli::command(), true);
    assert!(colored.contains('\u{1b}'));
    assert!(colored.contains("mo app list"));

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

        let pack_update = command
            .find_subcommand("pack")
            .and_then(|pack| pack.find_subcommand("native"))
            .and_then(|nat| nat.find_subcommand("update"))
            .unwrap();
        let note = pack_update.get_after_help().unwrap().to_string();
        assert!(note.contains(vercel_update_scope()), "{note}");
        assert!(
            pack_update
                .get_before_help()
                .unwrap()
                .to_string()
                .contains("mo pack native update")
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

#[test]
fn prop_command_descriptions_follow_the_selected_catalog() {
    let mut paths = Vec::new();
    walk(&Cli::command(), &mut Vec::new(), &mut paths);
    let mut rng = crate::prop_tests::property::Rng::from_salt(989);
    for lang in [Lang::En, Lang::ZhCn] {
        with_lang(lang, || {
            let root = crate::help::localized_root();
            for path in &paths {
                let mut command = &root;
                let mut argv = vec!["mo"];
                for (i, name) in path.iter().enumerate() {
                    command = command.find_subcommand(name).unwrap();
                    let names: Vec<_> = command.get_all_aliases().chain([name.as_str()]).collect();
                    argv.push(rng.pick(&names));
                    let key = format!("cli.cmd.{}", path[..=i].join("."));
                    let expected = i18n::t_dyn(&key).unwrap();
                    assert_eq!(command.get_about().unwrap().to_string(), expected);
                }
                argv.push(if rng.bool() { "-h" } else { "--help" });
                let help = root.clone().try_get_matches_from(&argv).unwrap_err();
                assert_eq!(help.kind(), clap::error::ErrorKind::DisplayHelp);
                assert!(
                    help.to_string()
                        .contains(&command.get_about().unwrap().to_string()),
                    "{argv:?}"
                );
            }
        });
    }
}
