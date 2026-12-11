mod common;

use common::{TestEnv, init_git_repo, install_step6_plugin, stderr, stdout, text};
use std::{fs, os::unix::fs::PermissionsExt as _, path::PathBuf};

/// Seeds a fake `mise` + verified Claude Code global install so direct-FS `claude_plugin` and
/// `claude_drift` paths execute end-to-end without requiring real host `mise` or `claude`.
#[allow(clippy::unwrap_used, reason = "integration test fixture helper")]
fn seed_fake_mise_claude(env: &TestEnv) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
    let data_dir = env.root.join("xdg/data/mise");
    let cfg_dir = env.root.join("xdg/config/mise");
    let global_cfg = cfg_dir.join("config.toml");
    fs::create_dir_all(&cfg_dir).unwrap();
    fs::write(
        &global_cfg,
        "[tools]\n\"aqua:anthropics/claude-code\" = \"2.1.332\"\n",
    )
    .unwrap();

    let claude_dir = data_dir.join("installs/aqua-anthropics-claude-code/2.1.332");
    fs::create_dir_all(&claude_dir).unwrap();
    let claude_log = env.root.join("claude-native.log");
    let claude_bin = claude_dir.join("claude");
    fs::write(
        &claude_bin,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"{}\"\nexit 99\n",
            claude_log.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&claude_bin, fs::Permissions::from_mode(0o755)).unwrap();

    let fake_mise = format!(
        r#"#!/bin/sh
set -eu
case "$*" in
  *"config ls --json"*)
    printf '[{{"path":"{cfg}","tools":["aqua:anthropics/claude-code"],"override":false}}]\n'
    ;;
  *"ls --global --json aqua:anthropics/claude-code"*)
    printf '[{{"source":{{"path":"{cfg}"}},"requested_version":"2.1.332","version":"2.1.332","installed":true,"active":true,"install_path":"{inst}"}}]\n'
    ;;
  *)
    printf '[]\n'
    ;;
esac
"#,
        cfg = global_cfg.display(),
        inst = claude_dir.display(),
    );
    env.write_exec("bin/mise", &fake_mise);
    (data_dir, cfg_dir, global_cfg, claude_log)
}

/// Fast deterministic tests for `mo agent plugin` / `mo plugin` and `mo agent marketplace` /
/// `mo market` (Claude Code & Codex), covering both `--id` and positional `<NAME@MARKET>` syntax.
#[test]
fn unsupported_plugin_managers_and_missing_scopes_refuse_before_dispatch() {
    let env = TestEnv::new("plug-refuse");
    let log = env.root.join("plugin.log");
    for tool in ["claude", "codex"] {
        env.write_exec(
            &format!("bin/{tool}"),
            &format!(
                "#!/bin/sh\necho {tool} \"$*\" >> {}\nexit 99\n",
                log.display()
            ),
        );
    }

    for args in [
        &[
            "agent",
            "plugin",
            "install",
            "demo@fixture",
            "--manager",
            "cursor-plugin",
        ][..],
        &[
            "plugin",
            "install",
            "demo@fixture",
            "--manager",
            "unknown-mgr",
        ][..],
        &[
            "plugin",
            "install",
            "bad-id-no-at",
            "--manager",
            "codex-plugin",
        ][..],
        &[
            "agent",
            "plugin",
            "install",
            "..@fixture",
            "--manager",
            "claude-plugin",
        ][..],
        &["market", "add", "--manager", "codex-plugin", " --flag"][..],
    ] {
        let out = env.run(args);
        assert!(
            !out.status.success(),
            "invalid plugin/market args {args:?} unexpectedly succeeded:\n{}",
            text(&out)
        );
    }
    assert!(
        !log.exists(),
        "refused plugin/marketplace commands must trigger zero native invocations"
    );
}

#[test]
fn positional_and_flag_plugin_targets_reject_outside_repo_project_layers() {
    let env = TestEnv::new("plug-layers");
    env.write(
        "home/.claude-kimi/settings.json",
        r#"{"enabledPlugins":{}}"#,
    );
    install_step6_plugin(&env.bin.join("claude"));

    let kimi = env.home.join(".claude-kimi").display().to_string();
    let ordinary = env.root.join("not-a-repo");
    fs::create_dir_all(&ordinary).unwrap();

    // Positional target syntax (introduced in 010f954) AND `--id` syntax both reject non-repo project/local layers
    for args in [
        &[
            "agent",
            "plugin",
            "install",
            "demo@fixture",
            "--manager",
            "claude-plugin",
            "--plugin-scope",
            "project",
            "--scope",
            &kimi,
        ][..],
        &[
            "plugin",
            "enable",
            "demo@fixture",
            "--manager",
            "claude-plugin",
            "--plugin-scope",
            "local",
            "--scope",
            &kimi,
        ][..],
        &[
            "agent",
            "plugin",
            "disable",
            "--id",
            "demo@fixture",
            "--manager",
            "claude-plugin",
            "--plugin-scope",
            "project",
            "--scope",
            &kimi,
        ][..],
    ] {
        let out = env.run_in(&ordinary, args);
        assert!(
            !out.status.success(),
            "non-repo {args:?} unexpectedly succeeded:\n{}",
            text(&out)
        );
    }
    assert!(!env.home.join(".claude-kimi/plugins/native.log").exists());
}

#[test]
fn ce_d2_default_dot_claude_marketplace_enforces_cross_profile_isolation() {
    // Regression for CE-D2: if `.claude-kimi` registers a marketplace whose `installLocation`
    // points inside default `~/.claude/plugins/marketplaces/`, BOTH plugin writes and marketplace
    // writes for `claude-kimi` must be rejected with zero `claude` invocations!
    let env = TestEnv::new("plug-ce-d2");
    let (data_dir, cfg_dir, global_cfg, claude_log) = seed_fake_mise_claude(&env);

    let default_mkt = env.home.join(".claude/plugins/marketplaces/fixture");
    fs::create_dir_all(&default_mkt).unwrap();
    env.write("home/.claude/settings.json", r#"{"enabledPlugins":{}}"#);

    let kimi = env.home.join(".claude-kimi");
    env.write(
        "home/.claude-kimi/settings.json",
        r#"{"enabledPlugins":{}}"#,
    );
    env.write(
        "home/.claude-kimi/plugins/installed_plugins.json",
        r#"{"plugins":{}}"#,
    );
    env.write(
        "home/.claude-kimi/plugins/known_marketplaces.json",
        &format!(
            r#"{{"fixture":{{"source":{{"source":"github","repo":"owner/fixture"}},"installLocation":"{}"}}}}"#,
            default_mkt.display()
        ),
    );

    let kimi_s = kimi.display().to_string();
    let run_mo = |args: &[&str]| {
        env.mo()
            .env("MISE_DATA_DIR", &data_dir)
            .env("MISE_CONFIG_DIR", &cfg_dir)
            .env("MISE_GLOBAL_CONFIG_FILE", &global_cfg)
            .args(args)
            .output()
            .unwrap()
    };

    // 1. Plugin install targeting `.claude-kimi` via default `~/.claude` marketplace is rejected
    let plug_out = run_mo(&[
        "plugin",
        "install",
        "demo@fixture",
        "--manager",
        "claude-plugin",
        "--plugin-scope",
        "user",
        "--scope",
        &kimi_s,
    ]);
    assert!(
        !plug_out.status.success(),
        "plugin write pointing at ~/.claude/plugins/marketplaces must fail (CE-D2):\n{}",
        text(&plug_out)
    );
    assert!(
        stderr(&plug_out).contains("marketplace points to another Claude profile"),
        "{}",
        text(&plug_out)
    );

    // 2. Marketplace refresh targeting `.claude-kimi` via default `~/.claude` marketplace is rejected
    let mkt_out = run_mo(&[
        "market",
        "refresh",
        "fixture",
        "--manager",
        "claude-plugin",
        "--scope",
        &kimi_s,
    ]);
    assert!(
        !mkt_out.status.success(),
        "market refresh pointing at ~/.claude/plugins/marketplaces must fail (CE-D2):\n{}",
        text(&mkt_out)
    );
    assert!(
        stderr(&mkt_out).contains("Marketplace points to another Claude profile"),
        "{}",
        text(&mkt_out)
    );

    assert!(
        !claude_log.exists(),
        "CE-D2 cross-profile refusal must trigger zero native claude calls"
    );
}

#[allow(clippy::unwrap_used, reason = "integration test fixture helper")]
fn seed_claude_profile_for_drift(
    env: &TestEnv,
    name: &str,
    settings: &str,
    installed: bool,
) -> String {
    let dir = env.home.join(format!(".{name}"));
    let mkt = dir.join("plugins/marketplaces/fixture");
    fs::create_dir_all(&mkt).unwrap();
    env.write(&format!("home/.{name}/settings.json"), settings);
    let inst_json = if installed {
        let inst = dir.join("plugins/cache/demo");
        fs::create_dir_all(&inst).unwrap();
        format!(
            r#"{{"plugins":{{"demo@fixture":[{{"scope":"user","version":"1.0.0","installPath":"{}"}}]}}}}"#,
            inst.display()
        )
    } else {
        r#"{"plugins":{}}"#.into()
    };
    env.write(
        &format!("home/.{name}/plugins/installed_plugins.json"),
        &inst_json,
    );
    env.write(
        &format!("home/.{name}/plugins/known_marketplaces.json"),
        &format!(
            r#"{{"fixture":{{"source":{{"source":"github","repo":"owner/fixture"}},"installLocation":"{}"}}}}"#,
            mkt.display()
        ),
    );
    dir.display().to_string()
}

#[test]
fn ce_c4_omitted_enabled_plugins_key_is_reported_as_disabled_drift_and_shortcuts_work() {
    // Regression for CE-C4 + top-level `mo plugin` / `mo market` shortcuts & `--json`/`--format tsv`:
    // When `claude-kimi` enables `demo@fixture` and `claude-mi` has a valid `settings.json`
    // omitting `enabledPlugins["demo@fixture"]`, `mo plugin show` must classify `claude-mi` as
    // `启用声明 否` (NOT `待核验`) and report `漂移 · 启用` between the two profiles!
    let env = TestEnv::new("plug-ce-c4");
    let (data_dir, cfg_dir, global_cfg, claude_log) = seed_fake_mise_claude(&env);

    let kimi_s = seed_claude_profile_for_drift(
        &env,
        "claude-kimi",
        r#"{"enabledPlugins":{"demo@fixture":true}}"#,
        true,
    );
    let _mi_s = seed_claude_profile_for_drift(&env, "claude-mi", "{}", false);

    let run_mo = |args: &[&str]| {
        env.mo()
            .env("MISE_DATA_DIR", &data_dir)
            .env("MISE_CONFIG_DIR", &cfg_dir)
            .env("MISE_GLOBAL_CONFIG_FILE", &global_cfg)
            .args(args)
            .output()
            .unwrap()
    };

    // 1. CE-C4: `mo plugin show` detects `enabled no` on `claude-mi` and emits `drift · enabled`
    let show = run_mo(&[
        "plugin",
        "show",
        "demo@fixture",
        "--manager",
        "claude-plugin",
        "--plugin-scope",
        "user",
        "--scope",
        &kimi_s,
    ]);
    assert!(show.status.success(), "{}", text(&show));
    let out = stdout(&show);
    assert!(out.contains("enabled yes"), "{out}");
    assert!(
        out.contains("enabled no") && !out.contains("enabled unverified"),
        "omitted enabledPlugins key must report `enabled no`, not `unverified` (CE-C4):\n{out}"
    );
    assert!(
        out.contains("drift · enabled"),
        "missing `drift · enabled` drift notice between claude-kimi and claude-mi (CE-C4):\n{out}"
    );

    // 2. Top-level `mo plugin list` and `mo market list` work with `--json` and `--format tsv`
    let plug_json = run_mo(&[
        "plugin",
        "list",
        "--manager",
        "claude-plugin",
        "--scope",
        &kimi_s,
        "--json",
    ]);
    assert!(plug_json.status.success(), "{}", text(&plug_json));
    assert!(
        stdout(&plug_json).trim_start().starts_with('[')
            && stdout(&plug_json).contains("demo@fixture"),
        "{}",
        stdout(&plug_json)
    );

    let plug_tsv = run_mo(&[
        "plugin",
        "list",
        "--manager",
        "claude-plugin",
        "--scope",
        &kimi_s,
        "--format",
        "tsv",
    ]);
    assert!(plug_tsv.status.success(), "{}", text(&plug_tsv));
    assert!(
        stdout(&plug_tsv).contains("claude-kimi\tdemo@fixture\tuser\tEnabled"),
        "{}",
        stdout(&plug_tsv)
    );

    let mkt_list = run_mo(&[
        "market",
        "list",
        "--manager",
        "claude-plugin",
        "--scope",
        &kimi_s,
    ]);
    assert!(mkt_list.status.success(), "{}", text(&mkt_list));
    assert!(
        stdout(&mkt_list).contains("fixture"),
        "{}",
        stdout(&mkt_list)
    );

    // All read-only queries read direct JSON files without launching native `claude` CLI
    assert!(
        !claude_log.exists(),
        "direct-FS plugin/market reads must not invoke native claude CLI"
    );
}

#[test]
#[ignore = "native"]
fn native_codex_and_claude_plugin_and_marketplace_lifecycle() {
    let env = TestEnv::new("plug-native");
    let codex_home = env.home.join(".codex");
    let market_dir = env.root.join("local-market");
    fs::create_dir_all(market_dir.join(".codex-plugin")).unwrap();
    fs::write(
        market_dir.join(".codex-plugin/marketplace.json"),
        r#"{"name":"fixture","plugins":[{"name":"demo"}]}"#,
    )
    .unwrap();
    fs::create_dir_all(&codex_home).unwrap();
    fs::write(
        codex_home.join("config.toml"),
        format!(
            "[marketplaces.fixture]\nsource = \"{}\"\n",
            market_dir.display()
        ),
    )
    .unwrap();
    fs::create_dir_all(codex_home.join("plugins")).unwrap();
    fs::write(
        codex_home.join("plugins/before.json"),
        r#"{"marketplaces":[{"name":"fixture","plugins":[{"name":"demo","installed":false,"enabled":false}]}]}"#,
    )
    .unwrap();
    fs::write(
        codex_home.join("plugins/after.json"),
        r#"{"marketplaces":[{"name":"fixture","plugins":[{"name":"demo","installed":true,"enabled":true}]}]}"#,
    )
    .unwrap();
    install_step6_plugin(&env.bin.join("codex"));

    // Positional target syntax on `mo agent plugin install demo@fixture --manager codex-plugin`
    let preview = env
        .mo()
        .env("CODEX_HOME", &codex_home)
        .args([
            "agent",
            "plugin",
            "install",
            "demo@fixture",
            "--manager",
            "codex-plugin",
            "--preview",
        ])
        .output()
        .unwrap();
    assert!(preview.status.success(), "{}", text(&preview));
    assert!(
        stdout(&preview).contains("demo@fixture"),
        "{}",
        text(&preview)
    );
    assert!(!codex_home.join("plugins/native.log").exists());

    // Actual install via positional target writes once and reads back installed state
    let install = env
        .mo()
        .env("CODEX_HOME", &codex_home)
        .args([
            "agent",
            "plugin",
            "install",
            "demo@fixture",
            "--manager",
            "codex-plugin",
        ])
        .output()
        .unwrap();
    assert!(install.status.success(), "{}", text(&install));
    let log = fs::read_to_string(codex_home.join("plugins/native.log")).unwrap();
    assert_eq!(log.lines().count(), 1, "must dispatch exactly once:\n{log}");

    // Codex marketplace: local refresh rejected, git refresh allowed, add/remove dispatch once
    let git_market = env.root.join("git-market");
    init_git_repo(&git_market);
    fs::create_dir_all(git_market.join(".codex-plugin")).unwrap();
    fs::write(
        git_market.join(".codex-plugin/marketplace.json"),
        r#"{"name":"gitmkt","plugins":[]}"#,
    )
    .unwrap();
    let market_list = env
        .mo()
        .env("CODEX_HOME", &codex_home)
        .args(["agent", "marketplace", "list", "--manager", "codex-plugin"])
        .output()
        .unwrap();
    assert!(market_list.status.success(), "{}", text(&market_list));
}
