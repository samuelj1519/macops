mod common;

use common::{TestEnv, init_git_repo, install_step6_plugin, stderr, stdout, text};
use std::{fs, os::unix::fs::symlink};

#[test]
fn user_agent_catalog_validates_strictly_and_isolates_xdg_and_symlinks() {
    let env = TestEnv::new("agent-catalog");
    let cfg_dir = env.root.join("xdg/config/mo");
    fs::create_dir_all(&cfg_dir).unwrap();

    // Valid custom PATH-discovered agent appears read-only
    env.write_exec(
        "bin/myagent",
        "#!/bin/sh\necho should-not-run >> executed\nexit 99\n",
    );
    fs::write(
        cfg_dir.join("agents.json"),
        r#"{"schema_version":1,"agents":[{"name":"MyAgent","executable":"myagent"}]}"#,
    )
    .unwrap();
    let listed = env.run(&["agent", "list"]);
    assert!(listed.status.success(), "{}", text(&listed));
    assert!(stdout(&listed).contains("MyAgent"), "{}", text(&listed));
    assert!(
        !env.work.join("executed").exists(),
        "discovery must not execute binaries"
    );

    // `--json` and `--format tsv` output on `mo agent list`
    let json_list = env.run(&["agent", "list", "--json"]);
    assert!(json_list.status.success(), "{}", text(&json_list));
    assert!(
        stdout(&json_list).trim_start().starts_with('[') && stdout(&json_list).contains("MyAgent"),
        "{}",
        stdout(&json_list)
    );
    let tsv_list = env.run(&["agent", "list", "--format", "tsv"]);
    assert!(tsv_list.status.success(), "{}", text(&tsv_list));
    assert!(
        stdout(&tsv_list).contains("MyAgent\t"),
        "{}",
        stdout(&tsv_list)
    );

    // Malformed entries, builtin conflicts, path traversal, and invalid schema emit diagnostics without loading them
    for bad in [
        r#"{"schema_version":2,"agents":[]}"#,
        r#"{"schema_version":1,"agents":[{"name":"Bad","executable":"../evil"}]}"#,
        r#"{"schema_version":1,"agents":[{"name":"Dup","executable":"codex"}]}"#,
        r#"{"schema_version":1,"agents":[{"name":"","executable":"ok"}]}"#,
        "not json at all",
    ] {
        fs::write(cfg_dir.join("agents.json"), bad).unwrap();
        let out = env.run(&["agent", "list"]);
        let body = text(&out);
        assert!(
            body.contains("Agent config"),
            "expected diagnostic for `{bad}`:\n{body}"
        );
        assert!(
            !stdout(&out).contains("Bad") && !stdout(&out).contains("Dup"),
            "{body}"
        );
    }

    // Relative XDG_CONFIG_HOME is ignored in favor of $HOME/.config
    let rel_xdg = env
        .mo()
        .env("XDG_CONFIG_HOME", "relative/xdg")
        .args(["agent", "list"])
        .output()
        .unwrap();
    assert!(!text(&rel_xdg).contains("relative/xdg"));

    // Non-regular file (directory) and >1 MiB file are rejected cleanly without hanging
    fs::remove_file(cfg_dir.join("agents.json")).unwrap();
    fs::create_dir(cfg_dir.join("agents.json")).unwrap();
    let dir_out = env.run(&["agent", "list"]);
    assert!(
        text(&dir_out).contains("regular file"),
        "{}",
        text(&dir_out)
    );

    fs::remove_dir(cfg_dir.join("agents.json")).unwrap();
    fs::write(cfg_dir.join("agents.json"), " ".repeat(1024 * 1024 + 8)).unwrap();
    let big_out = env.run(&["agent", "list"]);
    assert!(
        text(&big_out).contains("1048576"),
        "expected >1 MiB byte-limit diagnostic:\n{}",
        text(&big_out)
    );

    // Spec migration (Phase 3): `catalog::user` reads via `util::read_regular_limited` (`O_NOFOLLOW`),
    // so symlinked `agents.json` is refused cleanly with an `Agent config` diagnostic rather than followed.
    let linked_cfg = env.write(
        "managed-agents.json",
        r#"{"schema_version":1,"agents":[{"name":"LinkedAgent","executable":"myagent"}]}"#,
    );
    fs::remove_file(cfg_dir.join("agents.json")).unwrap();
    symlink(&linked_cfg, cfg_dir.join("agents.json")).unwrap();
    let symlink_out = env.run(&["agent", "list"]);
    let symlink_text = text(&symlink_out);
    assert!(
        symlink_text.contains("Agent config") && !stdout(&symlink_out).contains("LinkedAgent"),
        "symlinked agents.json must be rejected cleanly:\n{symlink_text}"
    );
}

#[test]
fn ce_e8_agent_show_respects_explicit_manager_and_scope_flags() {
    // Regression for CE-E8 (audit CE-E7): `mo agent show codex --manager homebrew` and
    // `mo agent show codex --scope /nonexistent` must NOT silently discard user-supplied
    // `--manager` / `--scope` and fall back to showing a mise/PATH Codex installation.
    let env = TestEnv::new("agent-ce-e8");
    env.write_exec("bin/codex", "#!/bin/sh\nexit 0\n");

    // Baseline: plain `mo agent show codex` succeeds read-only
    let ok = env.run(&["agent", "show", "codex"]);
    assert!(ok.status.success(), "{}", text(&ok));
    assert!(stdout(&ok).contains("Codex"), "{}", stdout(&ok));

    // Explicit non-mise `--manager` or non-global `--scope` must fail cleanly
    for args in [
        &["agent", "show", "codex", "--manager", "homebrew"][..],
        &["agent", "show", "codex", "--scope", "/nonexistent"][..],
        &[
            "agent",
            "show",
            "codex",
            "--manager",
            "homebrew",
            "--scope",
            "/nonexistent",
        ][..],
    ] {
        let out = env.run(args);
        assert!(
            !out.status.success(),
            "explicit non-mise manager/scope {args:?} must be rejected (CE-E8):\n{}",
            text(&out)
        );
        assert!(
            stderr(&out).contains("--manager mise") && !stdout(&out).contains("Codex"),
            "{args:?}: {}",
            text(&out)
        );
    }
}

#[test]
fn claude_entries_never_scan_shared_agents_skills_and_reject_home_git_project_scope() {
    let env = TestEnv::new("agent-claude-boundaries");

    // Seed `~/.agents/skills/shared-only` (shared skill dir) and official `~/.claude`
    env.write(
        "home/.agents/skills/shared-only/SKILL.md",
        "---\nname: shared-only\n---\n",
    );
    env.write("home/.claude/settings.json", r#"{"enabledPlugins":{}}"#);

    // Install fake claude binary inside PATH
    install_step6_plugin(&env.bin.join("claude"));

    // 1. `mo agent show claude` shows official ~/.claude and NEVER surfaces `shared-only` from ~/.agents/skills
    let show = env.run(&["agent", "show", "claude"]);
    let show_text = text(&show);
    assert!(show.status.success(), "{show_text}");
    assert!(show_text.contains(".claude"), "{show_text}");
    assert!(
        !show_text.contains("shared-only"),
        "Claude entry must never scan ~/.agents/skills:\n{show_text}"
    );
    // Custom multi-Claude profiles are rejected
    let custom = env.run(&["agent", "show", "claude-kimi"]);
    assert!(
        !custom.status.success(),
        "custom Claude profile must be rejected:\n{}",
        text(&custom)
    );

    // 2. Even if `$HOME` itself has `.git` metadata, `--layer project` and `local` MUST fail with zero writes!
    init_git_repo(&env.home);
    let log = env.home.join(".claude/plugins/native.log");
    for layer in ["project", "local"] {
        let out = env.run_in(
            &env.home,
            &[
                "plugin",
                "install",
                "demo@fixture",
                "--host",
                "claude",
                "--layer",
                layer,
            ],
        );
        assert!(
            !out.status.success(),
            "$HOME/.git with --plugin-scope {layer} must be rejected:\n{}",
            text(&out)
        );
    }
    assert!(
        !log.exists(),
        "home .git plugin scope refusal must trigger zero writes"
    );
}

#[test]
fn uninstalled_claude_with_shims_and_config_dir_is_omitted_from_agent_list() {
    let env = TestEnv::new("agent-claude-uninstalled-shims");
    env.write("home/.claude/settings.json", r#"{"enabledPlugins":{}}"#);

    // Seed mise/shims, cmux-cli-shims, and a regular bin symlink pointing into cmux-cli-shims
    let mise_shim = env.write_exec("mise/shims/claude", "#!/bin/sh\nexit 0\n");
    let cmux_shim = env.write_exec(
        "cmux/cmux-cli-shims/SESSION-123/claude",
        "#!/bin/sh\nexit 0\n",
    );
    let link_dir = env.root.join("linked-bin");
    fs::create_dir_all(&link_dir).unwrap();
    symlink(&cmux_shim, link_dir.join("claude")).unwrap();

    let shim_path = format!(
        "{}:{}:{}:/usr/bin:/bin",
        cmux_shim.parent().unwrap().display(),
        mise_shim.parent().unwrap().display(),
        link_dir.display(),
    );

    // With only shims + ~/.claude config dir (and no mise/real binary), Claude Code must NOT be listed
    let listed = env
        .mo()
        .env("PATH", &shim_path)
        .args(["agent", "list", "--json"])
        .output()
        .unwrap();
    assert!(listed.status.success(), "{}", text(&listed));
    assert_eq!(
        stdout(&listed).trim(),
        "[]",
        "uninstalled Claude Code must not appear due to shims or ~/.claude:\n{}",
        stdout(&listed)
    );

    // When a real executable exists later in PATH, launcher must skip shims and resolve the real binary
    let real_bin = env.write_exec("real/bin/claude", "#!/bin/sh\nexit 0\n");
    let full_path = format!("{shim_path}:{}", real_bin.parent().unwrap().display());
    let with_real = env
        .mo()
        .env("PATH", &full_path)
        .args(["agent", "list", "--json"])
        .output()
        .unwrap();
    assert!(with_real.status.success(), "{}", text(&with_real));
    let rows: serde_json::Value = serde_json::from_str(&stdout(&with_real)).unwrap();
    let arr = rows.as_array().unwrap();
    assert_eq!(arr.len(), 1, "expected exactly Claude Code row: {rows}");
    assert_eq!(arr[0]["Terminal Agent"], "Claude Code");
    assert_eq!(
        arr[0]["Source"],
        real_bin.display().to_string(),
        "must resolve real executable instead of shims: {rows}"
    );
}
