mod common;

use common::{TestEnv, stderr, stdout, text};
use std::process::Command;

#[test]
fn help_version_and_tldr_work_offline_without_native_tools() {
    let env = TestEnv::new("cli-help");

    let version = env.run(&["--version"]);
    assert!(version.status.success());
    assert_eq!(
        stdout(&version).trim(),
        format!("macops {}", env!("CARGO_PKG_VERSION"))
    );

    // Spec migration (Phase 0/4): `mo recommend` was removed from the CLI (delegated to
    // `skills/mo/SKILL.md`), and top-level shortcuts `mo skill`, `mo pack`, `mo plugin`,
    // `mo market` were added alongside `mo cap` and `mo agent`.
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
        "mo cap skill",
        "mo cap pack",
        "mo config list",
        "mo lang show",
        "mo tldr",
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
    assert!(
        !help_text.contains("mo recommend"),
        "removed `recommend` must not appear in --help:\n{help_text}"
    );
    assert!(!help_text.contains("Usage:") && !help_text.contains("用法"));
    assert!(!help_text.contains('\u{1b}'));

    // Builtin `help` subcommand forms must use custom templates cleanly (Bug B11.1 regression)
    for args in [
        &["help", "app"][..],
        &["app", "help"][..],
        &["cap", "--help"][..],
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

    // Top-level shortcuts resolve cleanly in `mo tldr` offline without touching native tools
    for (shortcut, expected) in [
        (&["tldr", "skill"][..], "mo skill list"),
        (&["tldr", "pack"][..], "mo pack list"),
        (&["tldr", "plugin"][..], "mo plugin list"),
        (&["tldr", "market"][..], "mo market list"),
        (&["tldr", "cap"][..], "mo cap skill list"),
    ] {
        let out = env.run(shortcut);
        assert!(out.status.success(), "{shortcut:?}: {}", text(&out));
        let body = stdout(&out);
        assert!(body.contains(expected), "{shortcut:?}:\n{body}");
        assert!(!body.contains("npx "), "{shortcut:?}:\n{body}");
    }

    // Help & tldr bracket optional `[--preview]` and show `<HOME_PATH>` as required on `config apply`
    for args in [
        &["config", "apply", "--help"][..],
        &["tldr", "config", "apply"][..],
    ] {
        let out = env.run(args);
        assert!(out.status.success(), "{args:?}: {}", text(&out));
        let body = stdout(&out);
        assert!(
            body.contains("[--preview]"),
            "`--preview` must be bracketed as optional in {args:?}:\n{body}"
        );
        assert!(
            body.contains("mo config apply <HOME_PATH>"),
            "`config apply` target must be shown as required in {args:?}:\n{body}"
        );
        assert!(
            !body.contains("mo config apply [<HOME_PATH>]"),
            "`config apply` target must not be shown as optional in {args:?}:\n{body}"
        );
    }

    let bad_tldr = env.run(&["tldr", "nonexistent-sub"]);
    assert_eq!(bad_tldr.status.code(), Some(2), "{}", text(&bad_tldr));
    assert!(stderr(&bad_tldr).contains("unknown command"));

    // Read-only help must not touch HOME or XDG state
    assert_eq!(std::fs::read_dir(&env.home).unwrap().count(), 0);
    assert!(!env.root.join("xdg/state/macops").exists());
}

#[test]
fn tldr_sanitizes_ansi_and_control_sequences_in_unknown_command_errors() {
    // Regression for CE-F2: `mo tldr` with embedded ANSI/OSC/BiDi control characters
    // must escape/strip them in stderr so zero raw escape sequences reach the terminal.
    let env = TestEnv::new("cli-ce-f2");
    let payloads = [
        "\x1b[31mINJECTED\x1b[0m",
        "\x1b]8;;https://evil.example\x07LINK\x1b]8;;\x07",
        "bad\u{202e}bidi\r\nnewline",
    ];
    for payload in payloads {
        let out = env.run(&["tldr", payload]);
        assert_eq!(out.status.code(), Some(2), "{}", text(&out));
        let err = stderr(&out);
        assert!(err.contains("unknown command"), "{err}");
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
fn top_level_shortcuts_route_identically_to_nested_aliases() {
    // Verify Phase 4 top-level shortcuts (`skill`, `pack`, `plugin`, `market`) reach the same
    // offline read/validation paths as `cap skill`, `cap pack`, `agent plugin`, `agent marketplace`.
    let env = TestEnv::new("cli-shortcuts");
    env.write(
        "home/.agents/skills/demo/SKILL.md",
        "---\nname: demo\n---\n",
    );

    let cap_skill = env.run(&["cap", "skill", "list", "--json"]);
    let top_skill = env.run(&["skill", "list", "--json"]);
    assert!(cap_skill.status.success(), "{}", text(&cap_skill));
    assert!(top_skill.status.success(), "{}", text(&top_skill));
    assert_eq!(stdout(&cap_skill), stdout(&top_skill));
    assert!(
        stdout(&top_skill).contains("\"demo\""),
        "{}",
        stdout(&top_skill)
    );

    let cap_pack = env.run(&["cap", "pack", "list", "--json"]);
    let top_pack = env.run(&["pack", "list", "--json"]);
    assert!(cap_pack.status.success(), "{}", text(&cap_pack));
    assert!(top_pack.status.success(), "{}", text(&top_pack));
    assert_eq!(stdout(&cap_pack), stdout(&top_pack));

    // `mo plugin` and `mo market` reject unsupported managers identically to `mo agent plugin|marketplace`
    let agent_plugin = env.run(&[
        "agent",
        "plugin",
        "install",
        "demo@fixture",
        "--manager",
        "cursor-plugin",
    ]);
    let top_plugin = env.run(&[
        "plugin",
        "install",
        "demo@fixture",
        "--manager",
        "cursor-plugin",
    ]);
    assert!(!agent_plugin.status.success() && !top_plugin.status.success());
    assert_eq!(stderr(&agent_plugin), stderr(&top_plugin));

    let agent_market = env.run(&["agent", "marketplace", "list", "--manager", "unknown"]);
    let top_market = env.run(&["market", "list", "--manager", "unknown"]);
    assert!(!agent_market.status.success() && !top_market.status.success());
    assert_eq!(stderr(&agent_market), stderr(&top_market));
}

#[test]
fn retired_and_invalid_commands_exit_before_touching_native_tools() {
    let env = TestEnv::new("cli-retired");
    let log = env.root.join("native.log");
    for tool in ["chezmoi", "mise", "gh", "npx", "claude", "codex", "brew"] {
        env.write_exec(
            &format!("bin/{tool}"),
            &format!(
                "#!/bin/sh\necho {tool} \"$*\" >> {}\nexit 99\n",
                log.display()
            ),
        );
    }

    // Spec migration (Phase 0/4):
    // - `mo skill` / `mo pack` are now first-class top-level shortcuts (tested above).
    // - `mo recommend` was removed from the CLI (now handled by `skills/mo/SKILL.md`) and must
    //   fail at CLI parse time (exit 2) with zero native tool invocations.
    // - Retired nested paths (`cap skill catalog`, `cap plugin`, `cap marketplace`, `config apply --all`,
    //   `quickstart`) remain rejected at CLI parse time (exit 2).
    let retired: &[&[&str]] = &[
        &["recommend"],
        &["recommend", "install node"],
        &["cap", "skill", "catalog", "owner/repo"],
        &["cap", "plugin", "list"],
        &["cap", "plugin", "install", "--id", "demo@fixture"],
        &["cap", "marketplace", "list"],
        &["cap", "marketplace", "add", "owner/repo"],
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

    // Spec migration (Phase 4): bare `config apply` now has `required = true` in clap (exit 2),
    // while empty/whitespace target `""` is still refused by `config.rs` (exit 1) before launching chezmoi.
    let bare_apply = env.run(&["config", "apply"]);
    assert_eq!(bare_apply.status.code(), Some(2), "{}", text(&bare_apply));
    assert!(
        stderr(&bare_apply).contains("required arguments were not provided"),
        "{}",
        text(&bare_apply)
    );

    let blank_apply = env.run(&["config", "apply", "   "]);
    assert_eq!(blank_apply.status.code(), Some(1), "{}", text(&blank_apply));
    assert!(stderr(&blank_apply).contains("Refused apply without a target"));

    // Bad write targets fail fast before querying native tools
    let bad_targets: &[&[&str]] = &[
        &["app", "install"],
        &["app", "upgrade"],
        &["app", "uninstall"],
        &["cap", "skill", "install"],
        &["skill", "install"],
        &["cap", "pack", "install"],
        &["pack", "install"],
        &["agent", "plugin", "install"],
        &["plugin", "install"],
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

    // 1. Default `mo --help` and `mo lang` are English even when `LANG=zh_CN.UTF-8` is set,
    //    and read-only calls create NO files in config or state directories.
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

    // 2. `MO_LANG=zh mo --help` and `mo --lang zh --help` output Chinese (`用法`, `选项`).
    assert_zh_help(&run_with(&[("MO_LANG", "zh")], &["--help"]));
    assert_zh_help(&env.run(&["--lang", "zh", "--help"]));

    // 3. `mo --lang invalid` exits with code 2.
    let invalid = env.run(&["--lang", "invalid"]);
    assert_eq!(invalid.status.code(), Some(2), "{}", text(&invalid));
    assert!(
        stderr(&invalid).contains("unsupported language"),
        "{}",
        text(&invalid)
    );

    // 4. `mo lang set zh --preview` prints preview without creating `config.toml`.
    let preview = env.run(&["lang", "set", "zh", "--preview"]);
    assert!(preview.status.success(), "{}", text(&preview));
    let preview_out = stdout(&preview);
    assert!(
        preview_out.contains("Preview") && preview_out.contains("lang = \"zh-CN\""),
        "{preview_out}"
    );
    assert!(!config_file.exists(), "preview must not create config.toml");

    // 5. `mo lang set zh` persists `lang = "zh-CN"`, `MO_LANG=en` overrides config,
    //    and `--lang zh` overrides `MO_LANG=en`.
    let set_zh = env.run(&["lang", "set", "zh"]);
    assert!(set_zh.status.success(), "{}", text(&set_zh));
    let saved = std::fs::read_to_string(&config_file).unwrap();
    assert!(saved.contains("lang = \"zh-CN\""), "{saved}");
    assert_zh_help(&env.run(&["--help"]));
    assert_en_help(&run_with(&[("MO_LANG", "en")], &["--help"]));
    assert_zh_help(&run_with(&[("MO_LANG", "en")], &["--lang", "zh", "--help"]));

    // 6. `mo lang --json` emits valid JSON with `"lang"`, `"source"`, `"config_path"`.
    assert_lang_json(&env.run(&["lang", "--json"]), "zh-CN", "config");
    assert_lang_json(
        &run_with(&[("MO_LANG", "en")], &["--lang", "zh", "lang", "--json"]),
        "zh-CN",
        "flag",
    );
}

#[test]
#[ignore = "native"]
fn interactive_main_menu_opens_and_cancels_in_real_pty() {
    let env = TestEnv::new("cli-pty");
    let script = r#"
import os, pty, select, subprocess, termios, time
master, slave = pty.openpty()
original = termios.tcgetattr(slave)
proc = subprocess.Popen(
    [os.environ["MO_BIN"]],
    stdin=slave, stdout=slave, stderr=slave, close_fds=True,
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
assert termios.tcgetattr(slave) == original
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
