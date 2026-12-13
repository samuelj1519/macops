mod common;

use common::{TestEnv, stderr, stdout, text};
use std::process::Command;

#[test]
fn help_and_version_work_offline_without_native_tools() {
    let env = TestEnv::new("cli-help");

    let version = env.run(&["--version"]);
    assert!(version.status.success());
    assert_eq!(
        stdout(&version).trim(),
        format!("macops {}", env!("CARGO_PKG_VERSION"))
    );

    let root_help = env.run(&["--help"]);
    assert!(root_help.status.success());
    let help_text = stdout(&root_help);
    for expected in [
        "Usage",
        "mo app list",
        "mo agent list",
        "mo skill list",
        "mo pack list",
        "mo plugin list",
        "mo market list",
        "mo config list",
        "mo lang",
        "--json",
        "--format",
        "--lang",
        "Options:",
    ] {
        assert!(
            help_text.contains(expected),
            "missing `{expected}`:\n{help_text}"
        );
    }
    for removed in [
        "mo cap",
        "mo agent plugin",
        "mo agent marketplace",
        "mo skill configure",
        "mo pack configure",
        "mo tldr",
        "mo recommend",
        "--caller-dir",
    ] {
        assert!(
            !help_text.contains(removed),
            "removed `{removed}` must not appear in --help:\n{help_text}"
        );
    }
    assert!(!help_text.contains("Usage:") && !help_text.contains("用法"));
    assert!(!help_text.contains('\u{1b}'));

    // Builtin `help` subcommand forms must use custom templates cleanly (Bug B11.1 regression)
    for args in [
        &["help", "app"][..],
        &["app", "help"][..],
        &["skill", "--help"][..],
        &["pack", "--help"][..],
        &["plugin", "--help"][..],
        &["market", "--help"][..],
    ] {
        let out = env.run(args);
        assert!(out.status.success(), "{args:?}: {}", text(&out));
        let body = stdout(&out);
        assert!(
            body.contains("Usage")
                && !body.contains("Usage:")
                && body.contains("Print help and options")
                && !body.contains("用法"),
            "{body}"
        );
    }

    // `config apply --help` brackets optional `[--preview]` and shows `<HOME_PATH>` as required
    let cfg_help = env.run(&["config", "apply", "--help"]);
    assert!(cfg_help.status.success(), "{}", text(&cfg_help));
    let body = stdout(&cfg_help);
    assert!(body.contains("[--preview]"), "{body}");
    assert!(body.contains("mo config apply <HOME_PATH>"), "{body}");
    assert!(!body.contains("mo config apply [<HOME_PATH>]"), "{body}");

    // Read-only help must not touch HOME or XDG state
    assert_eq!(std::fs::read_dir(&env.home).unwrap().count(), 0);
    assert!(!env.root.join("xdg/state/macops").exists());
}

#[test]
fn cli_error_messages_sanitize_ansi_and_control_sequences() {
    // Regression for CE-F2: unknown subcommands with ANSI/OSC/BiDi control characters
    // must be sanitized in stderr so zero raw escape sequences reach the terminal.
    let env = TestEnv::new("cli-ce-f2");
    let payloads = [
        "\x1b[31mINJECTED\x1b[0m",
        "\x1b]8;;https://evil.example\x07LINK\x1b]8;;\x07",
        "bad\u{202e}bidi\r\nnewline",
    ];
    for payload in payloads {
        let out = env.run(&[payload]);
        assert_eq!(out.status.code(), Some(2), "{}", text(&out));
        let err = stderr(&out);
        assert!(
            !err.contains('\x1b') && !err.contains('\x07') && !err.contains('\u{202e}'),
            "raw control/escape sequence leaked into stderr: {err:?}"
        );
        assert!(
            !stdout(&out).contains('\x1b'),
            "raw escape sequence leaked into stdout"
        );
    }
}

#[test]
fn short_aliases_and_clean_subcommands_work_offline() {
    let env = TestEnv::new("cli-aliases");
    env.write(
        "home/.agents/skills/demo/SKILL.md",
        "---\nname: demo\n---\n",
    );

    let full = env.run(&["skill", "list", "--json"]);
    let short = env.run(&["skill", "ls", "--json"]);
    assert!(full.status.success(), "{}", text(&full));
    assert!(short.status.success(), "{}", text(&short));
    assert_eq!(stdout(&full), stdout(&short));
    assert!(stdout(&short).contains("\"demo\""), "{}", stdout(&short));

    let pack_full = env.run(&["pack", "list", "--json"]);
    let pack_short = env.run(&["pack", "ls", "--json"]);
    assert!(pack_full.status.success(), "{}", text(&pack_full));
    assert!(pack_short.status.success(), "{}", text(&pack_short));
    assert_eq!(stdout(&pack_full), stdout(&pack_short));
}

#[test]
fn retired_and_invalid_commands_exit_before_touching_native_tools() {
    let env = TestEnv::new("cli-retired");
    let log = env.root.join("native.log");
    for tool in ["chezmoi", "mise", "gh", "npx", "codex", "brew"] {
        env.write_exec(
            &format!("bin/{tool}"),
            &format!(
                "#!/bin/sh\necho {tool} \"$*\" >> {}\nexit 99\n",
                log.display()
            ),
        );
    }

    let retired: &[&[&str]] = &[
        &["recommend"],
        &["agent", "pin", "codex"],
        &["agent", "show", "kimi", "--id", "codex"],
        &["app", "pin", "codex"],
        &["plugin", "ls", "--host", "retired"],
        &["pack", "install", "test/pack", "--host", "retired"],
        &["plugin", "install", "a@demo"],
        &["plugin", "uninstall", "a@demo"],
        &["market", "remove", "demo"],
        &[
            "plugin", "install", "a@demo", "--host", "codex", "--layer", "user",
        ],
        &["plugin", "enable", "a@demo"],
        &["plugin", "disable", "a@demo"],
        &["plugin", "upgrade", "a@demo"],
        &["tldr"],
        &["cap", "skill", "list"],
        &["cap", "pack", "list"],
        &["agent", "plugin", "list"],
        &["agent", "marketplace", "list"],
        &["skill", "configure", "demo"],
        &["pack", "configure", "owner/repo"],
        &["pack", "doctor"],
        &["config", "apply", "--all"],
        &["quickstart"],
    ];
    for args in retired {
        let out = env.run(args);
        assert_eq!(
            out.status.code(),
            Some(2),
            "expected exit 2 for retired {args:?}, got {:?}\n{}",
            out.status.code(),
            text(&out)
        );
    }

    // Spec migration (#10): bare and blank `config apply` are refused with exit code 4.
    let bare_apply = env.run(&["config", "apply"]);
    assert_eq!(bare_apply.status.code(), Some(4), "{}", text(&bare_apply));
    assert!(
        stderr(&bare_apply).contains("required arguments were not provided"),
        "{}",
        text(&bare_apply)
    );

    let blank_apply = env.run(&["config", "apply", "   "]);
    assert_eq!(blank_apply.status.code(), Some(4), "{}", text(&blank_apply));
    assert!(stderr(&blank_apply).contains("Refused apply without a target"));

    let bad_targets: &[&[&str]] = &[
        &["app", "install"],
        &["app", "upgrade"],
        &["app", "uninstall"],
        &["skill", "install"],
        &["pack", "install"],
        &["plugin", "install"],
        &["market", "add"],
    ];
    for args in bad_targets {
        let out = env.run(args);
        assert!(!out.status.success(), "{args:?} unexpectedly succeeded");
    }

    assert!(
        !log.exists(),
        "retired/invalid commands must never launch native tools: {}",
        std::fs::read_to_string(&log).unwrap_or_default()
    );
}

#[test]
fn lang_command_and_locale_precedence_default_to_english_and_switch_to_chinese() {
    let env = TestEnv::new("cli-lang");
    let config_file = env.root.join("xdg/config/macops/config.toml");
    let cfg_path = config_file.display().to_string();
    let run_with = |envs: &[(&str, &str)], args: &[&str]| {
        let mut cmd = env.mo();
        for &(k, v) in envs {
            cmd.env(k, v);
        }
        cmd.args(args).output().unwrap()
    };
    let assert_en_help = |out: &std::process::Output| {
        assert!(out.status.success(), "{}", text(out));
        let body = stdout(out);
        assert!(
            body.contains("Usage") && body.contains("Options:") && !body.contains("用法"),
            "{body}"
        );
    };
    let assert_zh_help = |out: &std::process::Output| {
        assert!(out.status.success(), "{}", text(out));
        let body = stdout(out);
        assert!(
            body.contains("用法") && body.contains("选项") && !body.contains("Options:"),
            "{body}"
        );
    };
    let assert_lang_json = |out: &std::process::Output, lang: &str, source: &str| {
        assert!(out.status.success(), "{}", text(out));
        let parsed: serde_json::Value =
            serde_json::from_str(&stdout(out)).expect("valid JSON from `mo lang --json`");
        assert_eq!(parsed["lang"], lang);
        assert_eq!(parsed["source"], source);
        assert_eq!(parsed["config_path"], cfg_path);
    };

    assert_en_help(&run_with(
        &[("LANG", "zh_CN.UTF-8"), ("LC_ALL", "zh_CN.UTF-8")],
        &["--help"],
    ));
    let lang_default = run_with(&[("LANG", "zh_CN.UTF-8")], &["lang"]);
    assert!(lang_default.status.success(), "{}", text(&lang_default));
    let lang_out = stdout(&lang_default);
    assert!(
        lang_out.contains("Language")
            && lang_out.contains("en")
            && lang_out.contains("default (en)"),
        "{lang_out}"
    );
    assert_lang_json(&env.run(&["lang", "--json"]), "en", "default");
    assert!(!env.home.join(".config/macops").exists());
    assert!(!env.home.join(".local/state/macops").exists());
    assert!(!env.root.join("xdg/config/macops").exists());
    assert!(!env.root.join("xdg/state/macops").exists());

    assert_zh_help(&run_with(&[("MO_LANG", "zh")], &["--help"]));
    assert_zh_help(&env.run(&["--lang", "zh", "--help"]));

    let invalid = env.run(&["--lang", "invalid"]);
    assert_eq!(invalid.status.code(), Some(2), "{}", text(&invalid));
    assert!(
        stderr(&invalid).contains("unsupported language"),
        "{}",
        text(&invalid)
    );

    // `mo lang zh --preview` prints preview without creating `config.toml`.
    let preview = env.run(&["lang", "zh", "--preview"]);
    assert!(preview.status.success(), "{}", text(&preview));
    let preview_out = stdout(&preview);
    assert!(
        preview_out.contains("Preview") && preview_out.contains("lang = \"zh-CN\""),
        "{preview_out}"
    );
    assert!(!config_file.exists(), "preview must not create config.toml");

    // `mo lang zh` persists `lang = "zh-CN"`, `MO_LANG=en` overrides config, `--lang zh` overrides `MO_LANG=en`.
    let set_zh = env.run(&["lang", "zh"]);
    assert!(set_zh.status.success(), "{}", text(&set_zh));
    let saved = std::fs::read_to_string(&config_file).unwrap();
    assert!(saved.contains("lang = \"zh-CN\""), "{saved}");
    assert_zh_help(&env.run(&["--help"]));
    assert_en_help(&run_with(&[("MO_LANG", "en")], &["--help"]));
    assert_zh_help(&run_with(&[("MO_LANG", "en")], &["--lang", "zh", "--help"]));

    assert_lang_json(&env.run(&["lang", "--json"]), "zh-CN", "config");
    assert_lang_json(
        &run_with(&[("MO_LANG", "en")], &["--lang", "zh", "lang", "--json"]),
        "zh-CN",
        "flag",
    );
}

#[test]
fn review_regressions_lang_json_preview_and_quoted_toml_keys() {
    // #1 regression: `mo lang zh --json` must preview without writing config.toml.
    let env_json = TestEnv::new("cli-lang-json-preview");
    let json_cfg = env_json.root.join("xdg/config/macops/config.toml");
    let lang_json_write = env_json.run(&["lang", "zh", "--json"]);
    assert!(
        lang_json_write.status.success(),
        "{}",
        text(&lang_json_write)
    );
    assert!(!json_cfg.exists(), "lang --json must never write config");
    let pv_val: serde_json::Value = serde_json::from_str(&stdout(&lang_json_write)).unwrap();
    assert_eq!(pv_val["preview"], true);
    assert_eq!(pv_val["lang"], "zh-CN");

    // #14 regression: quoted and multiline TOML `lang` keys update cleanly without duplicate keys.
    let check_lang = |want: &str| {
        let out = env_json.run(&["lang", "--json"]);
        assert!(out.status.success(), "{}", text(&out));
        let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
        assert_eq!(v["lang"], want);
        assert_eq!(v["source"], "config");
    };
    std::fs::create_dir_all(json_cfg.parent().unwrap()).unwrap();
    std::fs::write(&json_cfg, "\"lang\" = \"en\"\n").unwrap();
    let upd1 = env_json.run(&["lang", "zh"]);
    assert!(upd1.status.success(), "{}", text(&upd1));
    check_lang("zh-CN");
    let upd2 = env_json.run(&["lang", "en"]);
    assert!(upd2.status.success(), "{}", text(&upd2));
    check_lang("en");
    std::fs::write(&json_cfg, "lang = \"\"\"\nen\n\"\"\"\n").unwrap();
    let upd3 = env_json.run(&["lang", "zh"]);
    assert!(upd3.status.success(), "{}", text(&upd3));
    check_lang("zh-CN");
}

#[test]
fn round3_p2_22_lang_config_symlink_chain_and_flag_output_lang() {
    let env = TestEnv::new("cli-lang-r3");
    // P2 #22a: `~/.config` symlinked to another dir refuses `mo lang zh` with exit 4 and 0 writes.
    let target = env.root.join("outside-cfg");
    std::fs::create_dir_all(&target).unwrap();
    std::os::unix::fs::symlink(&target, env.home.join(".config")).unwrap();
    let sym = env
        .mo()
        .env_remove("XDG_CONFIG_HOME")
        .args(["lang", "zh"])
        .output()
        .unwrap();
    assert_eq!(sym.status.code(), Some(4), "{}", text(&sym));
    assert!(
        !target.join("macops/config.toml").exists(),
        "must not follow symlinked ~/.config"
    );

    // P2 #22b: `mo --lang en lang zh` persists `zh-CN` while printing output in English (`--lang en`).
    let env2 = TestEnv::new("cli-lang-flag-r3");
    let out = env2.run(&["--lang", "en", "lang", "zh"]);
    assert!(out.status.success(), "{}", text(&out));
    let body = stdout(&out);
    assert!(
        body.contains("Language set to") && !body.contains("语言已设为"),
        "explicit --lang en must keep output in English:\n{body}"
    );
    let saved = std::fs::read_to_string(env2.root.join("xdg/config/macops/config.toml")).unwrap();
    assert!(saved.contains("zh-CN"), "must persist zh-CN:\n{saved}");
}

#[test]
fn round4_p2_20_xdg_ancestor_symlink_and_mo_lang_env_output() {
    use std::os::unix::fs::symlink;
    let env = TestEnv::new("cli-r4-lang");
    let target = env.root.join("real-target");
    let sym_base = env.root.join("sym-base");
    std::fs::create_dir_all(&target).unwrap();
    symlink(&target, &sym_base).unwrap();

    // 1. Existing child under symlinked XDG_CONFIG_HOME ancestor -> refused (exit 4, 0 writes).
    let existing = sym_base.join("child-exists");
    std::fs::create_dir_all(target.join("child-exists")).unwrap();
    let r1 = env
        .mo()
        .env("XDG_CONFIG_HOME", &existing)
        .args(["lang", "zh"])
        .output()
        .unwrap();
    assert_eq!(r1.status.code(), Some(4), "{}", text(&r1));
    assert!(!target.join("child-exists/macops/config.toml").exists());

    // 2. Non-existent child under symlinked XDG_CONFIG_HOME ancestor -> refused (exit 4, 0 writes).
    let missing = sym_base.join("child-missing");
    let r2 = env
        .mo()
        .env("XDG_CONFIG_HOME", &missing)
        .args(["lang", "zh"])
        .output()
        .unwrap();
    assert_eq!(r2.status.code(), Some(4), "{}", text(&r2));
    assert!(!target.join("child-missing").exists());

    // 3. `MO_LANG=en mo lang zh` persists `zh-CN` while keeping output in English.
    let r3 = env
        .mo()
        .env("MO_LANG", "en")
        .args(["lang", "zh"])
        .output()
        .unwrap();
    assert!(r3.status.success(), "{}", text(&r3));
    let out = stdout(&r3);
    assert!(
        out.contains("Language set to") && !out.contains("语言已设为"),
        "MO_LANG=en must govern output:\n{out}"
    );
    let saved = std::fs::read_to_string(env.root.join("xdg/config/macops/config.toml")).unwrap();
    assert!(saved.contains("zh-CN"), "must persist zh-CN:\n{saved}");
}

#[test]
#[ignore = "native"]
fn interactive_main_menu_opens_and_cancels_in_real_pty() {
    let env = TestEnv::new("cli-pty");
    let script = r#"
import fcntl, os, pty, select, subprocess, termios, time
master, slave = pty.openpty()
original = termios.tcgetattr(master)
proc = subprocess.Popen(
    [os.environ["MO_BIN"]],
    stdin=slave, stdout=slave, stderr=slave, close_fds=True,
    start_new_session=True, preexec_fn=lambda: fcntl.ioctl(0, termios.TIOCSCTTY, 0),
    env={k: v for k, v in os.environ.items() if k != "NO_COLOR"},
)
buf = bytearray()
deadline = time.monotonic() + 5
sent = False
while time.monotonic() < deadline:
    if select.select([master], [], [], 0.1)[0]:
        chunk = os.read(master, 4096)
        if not chunk:
            break
        buf.extend(chunk)
        if not sent and b"app" in buf and b"config" in buf:
            os.write(master, b"q")
            sent = True
    if proc.poll() is not None:
        break
assert proc.wait(timeout=3) == 0, buf
assert sent, buf
assert termios.tcgetattr(master) == original
os.close(slave); os.close(master)
"#;
    let out = Command::new("python3")
        .args(["-c", script])
        .env("MO_BIN", env!("CARGO_BIN_EXE_macops"))
        .env("HOME", &env.home)
        .env("TERM", "xterm-256color")
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
}

#[test]
fn lang_replaces_only_the_top_level_toml_value() {
    let env = TestEnv::new("lang-roundtrip");
    let before = "note = '''\nlang = \"en\"\n'''\n\"lang\" = 'en' # chosen\n[other]\nlang = 'en'\n";
    let path = env.write("xdg/config/macops/config.toml", before);
    let result = env.run(&["lang", "zh"]);
    assert!(result.status.success(), "{}", text(&result));
    let content = std::fs::read_to_string(path).unwrap();
    assert_eq!(
        content,
        before.replace("'en' # chosen", "\"zh-CN\" # chosen")
    );
}

#[path = "common/property.rs"]
pub mod property;

#[test]
fn prop_lang_only_updates_the_requested_top_level_value() {
    property::check_prop(
        "preference preservation",
        993,
        16,
        |r| (r.range(10000), (r.range(4), r.bool())),
        |(id, (syntax, linked))| {
            let env = TestEnv::new("lang-prop");
            let key = ["lang", "'lang'", "\"lang\"", r#""l\u0061ng""#][*syntax];
            let prefix = format!("note = '''\nlang = 'en'\n{id}'''\n{key}  = ");
            let suffix = format!(" # {id}\n[other]\nlang = 'en'\n");
            let before = format!("{prefix}'en'{suffix}");
            let path = env.write("xdg/config/macops/config.toml", &before);
            let mut base = env.root.join("xdg/config");
            if *linked {
                std::os::unix::fs::symlink(env.root.join("xdg"), env.root.join("redirect"))
                    .unwrap();
                base = env.root.join("redirect/config");
            }
            let run = |extra: &[&str]| {
                env.mo()
                    .env("XDG_CONFIG_HOME", &base)
                    .env("MO_LANG", "en")
                    .args(["lang", "zh"])
                    .args(extra)
                    .output()
                    .unwrap()
            };
            for extra in [&["--json"][..], &["--format", "json"], &["--preview"], &[]] {
                let out = run(extra);
                let writes = !linked && extra.is_empty();
                let after = format!("{prefix}\"zh-CN\"{suffix}");
                if out.status.code() != Some(if *linked { 4 } else { 0 })
                    || std::fs::read_to_string(&path).unwrap()
                        != if writes { &after } else { &before }.as_str()
                    || (writes && !stdout(&out).contains("Language set to"))
                {
                    return Err(text(&out));
                }
            }
            Ok(())
        },
    );
}

#[test]
fn s6_pack_native_missing_subcommand_exits_2_across_formats_while_help_exits_0() {
    let env = TestEnv::new("s6-pack-native-exit2");
    for args in [
        &["pack", "native"][..],
        &["pack", "native", "--json"][..],
        &["pack", "native", "--format", "tsv"][..],
        &["--lang", "zh", "pack", "native"][..],
    ] {
        let out = env.run(args);
        assert_eq!(
            out.status.code(),
            Some(2),
            "{args:?} must exit 2:\n{}",
            text(&out)
        );
        assert!(
            out.stdout.is_empty(),
            "{args:?} must keep stdout empty:\n{}",
            text(&out)
        );
        assert!(
            !out.stderr.is_empty(),
            "{args:?} must print usage/error to stderr"
        );
    }
    for help_args in [
        &["pack", "native", "--help"][..],
        &["--help"][..],
        &["--lang", "zh", "--help"][..],
    ] {
        let out = env.run(help_args);
        assert_eq!(
            out.status.code(),
            Some(0),
            "{help_args:?} must exit 0:\n{}",
            text(&out)
        );
        assert!(!out.stdout.is_empty(), "{help_args:?} must print help");
    }
}

fn parse_tsv_kv(raw: &str) -> std::collections::BTreeMap<String, serde_json::Value> {
    let mut lines = raw.lines();
    assert_eq!(
        lines.next(),
        Some("Field\tValue"),
        "expected Field\\tValue header:\n{raw}"
    );
    let mut map = std::collections::BTreeMap::new();
    for line in lines {
        let parts: Vec<&str> = line.split('\t').collect();
        assert_eq!(
            parts.len(),
            2,
            "TSV kv row must have exactly 2 columns: {line:?}"
        );
        let parsed: Result<serde_json::Value, _> = serde_json::from_str(parts[1]);
        assert!(
            parsed.is_ok(),
            "invalid JSON cell {:?}: {parsed:?}",
            parts[1]
        );
        if let Ok(val) = parsed {
            map.insert(parts[0].to_owned(), val);
        }
    }
    map
}

#[test]
fn s6_bare_skill_matches_skill_ls_and_lang_tsv_contracts() {
    let env = TestEnv::new("s6-bare-skill-lang");
    let cfg = env.root.join("xdg/config/macops/config.toml");

    // 1. Bare `skill` in JSON/TSV mode matches `skill ls` on invalid --project-dir (empty stdout, non-zero exit)
    for args in [
        &["--project-dir", "/nonexistent-s6-dir", "skill", "--json"][..],
        &[
            "--project-dir",
            "/nonexistent-s6-dir",
            "skill",
            "ls",
            "--json",
        ][..],
        &[
            "--project-dir",
            "/nonexistent-s6-dir",
            "skill",
            "--format",
            "tsv",
        ][..],
        &[
            "--project-dir",
            "/nonexistent-s6-dir",
            "skill",
            "ls",
            "--format",
            "tsv",
        ][..],
    ] {
        let out = env.run(args);
        assert!(!out.status.success(), "{args:?} must fail:\n{}", text(&out));
        assert!(
            out.stdout.is_empty(),
            "{args:?} stdout must be empty:\n{}",
            text(&out)
        );
        assert!(
            !out.stderr.is_empty(),
            "{args:?} must report error on stderr"
        );
    }

    // 2. Read-only `lang` never creates config file; TSV stays headerless 3 cols; preview uses Field/Value
    let lang_tsv = env.run(&["lang", "--format", "tsv"]);
    assert!(
        lang_tsv.status.success() && !cfg.exists(),
        "{}",
        text(&lang_tsv)
    );
    let lang_raw = stdout(&lang_tsv);
    let lang_cols: Vec<&str> = lang_raw.trim_end().split('\t').collect();
    assert_eq!(lang_cols.len(), 3, "{lang_raw}");
    assert_eq!((lang_cols[0], lang_cols[1]), ("en", "default"));

    let lang_prev = env.run(&["lang", "zh", "--preview", "--format", "tsv"]);
    assert!(
        lang_prev.status.success() && !cfg.exists(),
        "{}",
        text(&lang_prev)
    );
    let kv = parse_tsv_kv(&stdout(&lang_prev));
    assert_eq!(kv.get("action"), Some(&serde_json::json!("lang_set")));
    assert_eq!(kv.get("lang"), Some(&serde_json::json!("zh-CN")));
    assert_eq!(kv.get("preview"), Some(&serde_json::json!(true)));

    // 3. `lang zh --format tsv` WITHOUT `--preview` still writes config; precedence flag > env > config
    let lang_set = env.run(&["lang", "zh", "--format", "tsv"]);
    assert!(
        lang_set.status.success() && cfg.is_file(),
        "{}",
        text(&lang_set)
    );
    assert!(stdout(&env.run(&["lang", "--format", "tsv"])).starts_with("zh-CN\tconfig\t"));
    let env_over = env
        .mo()
        .env("MO_LANG", "en")
        .args(["lang", "--format", "tsv"])
        .output()
        .unwrap();
    assert!(stdout(&env_over).starts_with("en\tenv\t"));
    let flag_over = env
        .mo()
        .env("MO_LANG", "en")
        .args(["--lang", "zh", "lang", "--format", "tsv"])
        .output()
        .unwrap();
    assert!(stdout(&flag_over).starts_with("zh-CN\tflag\t"));
}

#[test]
fn s6_skill_and_pack_tsv_detail_and_preview_contracts() {
    let env = TestEnv::new("s6-skill-pack-tsv");

    let doc_prev = env.run(&["skill", "doctor", "--fix", "--preview", "--format", "tsv"]);
    assert!(doc_prev.status.success(), "{}", text(&doc_prev));
    let dkv = parse_tsv_kv(&stdout(&doc_prev));
    assert_eq!(
        dkv.get("action"),
        Some(&serde_json::json!("skill_doctor_fix"))
    );
    assert_eq!(dkv.get("preview"), Some(&serde_json::json!(true)));

    env.write(
        "home/.agents/skills/demo/SKILL.md",
        "---\nname: demo\ndescription: demo skill\n---\nbody\n",
    );
    env.write(
        "xdg/state/skills/.skill-lock.json",
        r#"{"version":3,"skills":{"demo":{"source":"owner/demo-pack","sourceType":"github","skillPath":"skills/demo/SKILL.md"}}}"#,
    );
    let skill_show = env.run(&["skill", "show", "demo", "--format", "tsv"]);
    assert!(skill_show.status.success(), "{}", text(&skill_show));
    let skv = parse_tsv_kv(&stdout(&skill_show));
    assert_eq!(skv.get("name"), Some(&serde_json::json!("demo")));
    assert_eq!(skv.get("manager"), Some(&serde_json::json!("skills")));

    let pack_show = env.run(&["pack", "show", "owner/demo-pack", "--format", "tsv"]);
    assert!(pack_show.status.success(), "{}", text(&pack_show));
    let pkv = parse_tsv_kv(&stdout(&pack_show));
    assert!(
        pkv.get("result")
            .and_then(|v| v.as_array())
            .is_some_and(|a| a.len() == 1),
        "pack show array must be emitted under `result` row:\n{}",
        stdout(&pack_show)
    );
}
