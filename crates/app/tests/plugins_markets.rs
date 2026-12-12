mod common;

use common::{TestEnv, init_git_repo, install_step6_plugin, stderr, stdout, text};
use std::{fs, os::unix::fs::PermissionsExt as _, path::PathBuf, process::Command};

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

/// Fast deterministic tests for `mo plugin` and `mo market` (Claude Code & Codex),
/// covering both `--id` and positional `<NAME@MARKET>` syntax plus retired legacy flags.
#[test]
fn unsupported_plugin_hosts_and_invalid_ids_refuse_before_dispatch() {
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
            "--host",
            "claude",
        ][..],
        &[
            "plugin",
            "install",
            "demo@fixture",
            "--manager",
            "claude-plugin",
        ][..],
        &["plugin", "install", "demo@fixture", "--host", "cursor"][..],
        &["plugin", "install", "bad-id-no-at", "--host", "codex"][..],
        &["plugin", "install", "..@fixture", "--host", "claude"][..],
        &["market", "add", "--host", "codex", " --flag"][..],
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
    env.write("home/.claude/settings.json", r#"{"enabledPlugins":{}}"#);
    install_step6_plugin(&env.bin.join("claude"));

    let ordinary = env.root.join("not-a-repo");
    fs::create_dir_all(&ordinary).unwrap();

    // Invalid flag forms (clap exit 2) AND valid ClaudePluginWrite forms (non-repo worktree refusal)
    // must both reject outside-repo project/local layers with zero native writes.
    for (args, expect_worktree_err) in [
        (
            &[
                "plugin",
                "install",
                "demo@fixture",
                "--host",
                "claude",
                "--layer",
                "project",
            ][..],
            true,
        ),
        (
            &[
                "plugin",
                "enable",
                "demo@fixture",
                "--host",
                "claude",
                "--layer",
                "local",
            ][..],
            false,
        ),
        (
            &[
                "plugin",
                "disable",
                "--id",
                "demo@fixture",
                "--host",
                "claude",
                "--layer",
                "project",
            ][..],
            false,
        ),
        (
            &["plugin", "enable", "demo@fixture", "--layer", "local"][..],
            true,
        ),
        (
            &["plugin", "disable", "demo@fixture", "--layer", "project"][..],
            true,
        ),
    ] {
        let out = env.run_in(&ordinary, args);
        assert!(
            !out.status.success(),
            "non-repo {args:?} unexpectedly succeeded:\n{}",
            text(&out)
        );
        if expect_worktree_err {
            assert_ne!(
                out.status.code(),
                Some(2),
                "expected worktree refusal, not clap arg error for {args:?}:\n{}",
                text(&out)
            );
        }
    }
    assert!(!env.home.join(".claude/plugins/native.log").exists());
}

#[test]
fn custom_claude_profile_scopes_are_rejected_with_zero_native_calls() {
    // Migrated from multi-profile CE-D2: custom `.claude-*` profile scopes are removed;
    // any plugin or marketplace command targeting `.claude-kimi` must be rejected with zero native calls.
    let env = TestEnv::new("plug-custom-claude-rejected");
    let (data_dir, cfg_dir, global_cfg, claude_log) = seed_fake_mise_claude(&env);

    env.write("home/.claude/settings.json", r#"{"enabledPlugins":{}}"#);
    let kimi = env.home.join(".claude-kimi");
    env.write(
        "home/.claude-kimi/settings.json",
        r#"{"enabledPlugins":{}}"#,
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

    for args in [
        vec![
            "plugin",
            "install",
            "demo@fixture",
            "--host",
            "claude",
            "--layer",
            "user",
            "--scope",
            &kimi_s,
        ],
        vec![
            "market", "refresh", "fixture", "--host", "claude", "--scope", &kimi_s,
        ],
        vec!["plugin", "list", "--host", "claude", "--scope", &kimi_s],
    ] {
        let out = run_mo(&args);
        assert!(!out.status.success(), "{args:?}:\n{}", text(&out));
        assert!(
            stderr(&out).contains("official ~/.claude"),
            "{args:?}:\n{}",
            text(&out)
        );
    }

    assert!(
        !claude_log.exists(),
        "custom Claude profile refusal must trigger zero native claude calls"
    );
}

#[allow(clippy::unwrap_used, reason = "integration test fixture helper")]
fn seed_official_claude_plugins(env: &TestEnv, settings: &str, installed: bool) -> String {
    let dir = env.home.join(".claude");
    let mkt = dir.join("plugins/marketplaces/fixture");
    fs::create_dir_all(&mkt).unwrap();
    env.write("home/.claude/settings.json", settings);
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
    env.write("home/.claude/plugins/installed_plugins.json", &inst_json);
    env.write(
        "home/.claude/plugins/known_marketplaces.json",
        &format!(
            r#"{{"fixture":{{"source":{{"source":"github","repo":"owner/fixture"}},"installLocation":"{}"}}}}"#,
            mkt.display()
        ),
    );
    dir.display().to_string()
}

#[test]
fn official_claude_plugin_reads_ignore_mise_templates_and_codex_reads_config_toml() {
    // Regression for Issue #6b (direct JSON read decoupled from mise template guard)
    // and Issue #6c (Codex `[plugins.*]` direct config.toml + cache read).
    let env = TestEnv::new("plug-official-and-codex");
    let (data_dir, cfg_dir, global_cfg, claude_log) = seed_fake_mise_claude(&env);

    // Inject a Tera template into mise config.toml (e.g., http:kimi download URL)
    fs::write(
        &global_cfg,
        "[tools]\n\"aqua:anthropics/claude-code\" = \"2.1.332\"\n\"http:kimi\" = { version = \"2.8.1\", url = \"https://example.invalid/{{ version }}/kimi.tar.gz\" }\n",
    )
    .unwrap();

    let claude_s = seed_official_claude_plugins(&env, "{}", true);

    let run_mo = |args: &[&str]| {
        env.mo()
            .env("MISE_DATA_DIR", &data_dir)
            .env("MISE_CONFIG_DIR", &cfg_dir)
            .env("MISE_GLOBAL_CONFIG_FILE", &global_cfg)
            .args(args)
            .output()
            .unwrap()
    };

    // 1. Omitted `enabledPlugins` key reports `enabled no` (not `unverified`), and mise templates never block reads!
    let show = run_mo(&[
        "plugin",
        "show",
        "demo@fixture",
        "--host",
        "claude",
        "--layer",
        "user",
    ]);
    assert!(show.status.success(), "{}", text(&show));
    let out = stdout(&show);
    assert!(
        out.contains("installed yes")
            && out.contains("enabled no")
            && !out.contains("enabled unverified"),
        "{out}"
    );

    // 2. Top-level `mo plugin list` and `mo market list` succeed with `--json` and `--format tsv` despite mise templates
    let plug_json = run_mo(&["plugin", "list", "--host", "claude", "--json"]);
    assert!(plug_json.status.success(), "{}", text(&plug_json));
    assert!(
        stdout(&plug_json).trim_start().starts_with('[')
            && stdout(&plug_json).contains("demo@fixture"),
        "{}",
        stdout(&plug_json)
    );

    let plug_tsv = run_mo(&[
        "plugin", "list", "--host", "claude", "--scope", &claude_s, "--format", "tsv",
    ]);
    assert!(plug_tsv.status.success(), "{}", text(&plug_tsv));
    assert!(
        stdout(&plug_tsv).contains("claude\tdemo@fixture\tuser\tDisabled"),
        "{}",
        stdout(&plug_tsv)
    );

    let mkt_list = run_mo(&["market", "list", "--host", "claude"]);
    assert!(mkt_list.status.success(), "{}", text(&mkt_list));
    assert!(
        stdout(&mkt_list).contains("fixture"),
        "{}",
        stdout(&mkt_list)
    );

    assert!(
        !claude_log.exists(),
        "direct-FS plugin/market reads must not invoke native claude CLI"
    );

    // 3. Issue #6c + unified aggregation: Codex `[plugins.*]` in ~/.codex/config.toml + cache version
    // read directly via `--host codex` AND aggregated alongside Claude in `mo plugin list` / `mo market list`.
    seed_codex_plugins_and_markets(&env);
    let cx = run_mo(&["plugin", "list", "--host", "codex", "--json"]);
    assert!(cx.status.success(), "{}", text(&cx));
    let cx_out = stdout(&cx);
    assert!(
        cx_out.contains("pstack@cursor-plugins")
            && cx_out.contains("0.15.51")
            && cx_out.contains("helper@openai-curated"),
        "Codex [plugins.*] missing from `mo plugin list --host codex --json`:\n{cx_out}"
    );

    // Default `mo plugin list --json` and `mo market list --json` aggregate BOTH Claude and Codex
    let all_plug = run_mo(&["plugin", "list", "--json"]);
    assert!(all_plug.status.success(), "{}", text(&all_plug));
    let ap = stdout(&all_plug);
    assert!(
        ap.contains("demo@fixture") && ap.contains("pstack@cursor-plugins"),
        "aggregated `mo plugin list` must include both Claude and Codex:\n{ap}"
    );

    let all_mkt = run_mo(&["market", "list", "--json"]);
    assert!(all_mkt.status.success(), "{}", text(&all_mkt));
    let am = stdout(&all_mkt);
    assert!(
        am.contains("fixture") && am.contains("cursor-plugins"),
        "aggregated `mo market list` must include both Claude and Codex:\n{am}"
    );
}

#[allow(clippy::unwrap_used, reason = "integration test fixture helper")]
fn seed_codex_plugins_and_markets(env: &TestEnv) {
    env.write(
        "home/.codex/config.toml",
        r#"[marketplaces.cursor-plugins]
source_type = "git"
source = "https://github.com/cursor/plugins.git"

[plugins."pstack@cursor-plugins"]
enabled = true

[plugins."helper@openai-curated"]
enabled = false
"#,
    );
    fs::create_dir_all(
        env.home
            .join(".codex/plugins/cache/cursor-plugins/pstack/0.15.51"),
    )
    .unwrap();
    env.write_exec(
        "bin/codex",
        r#"#!/bin/sh
if [ "$1" = "plugin" ] && [ "$2" = "marketplace" ] && [ "$3" = "list" ]; then
  printf '{"marketplaces":[{"name":"cursor-plugins","marketplaceSource":{"sourceType":"git","source":"https://github.com/cursor/plugins.git"}}]}\n'
  exit 0
fi
exit 1
"#,
    );
}

#[test]
#[ignore = "native"]
fn native_codex_and_claude_plugin_and_marketplace_lifecycle() {
    let env = TestEnv::new("plug-native");
    let codex_home = env.home.join(".codex");
    let market_dir = env.root.join("local-market");
    let demo_dir = market_dir.join("plugins/demo");
    fs::create_dir_all(market_dir.join(".codex-plugin")).unwrap();
    fs::create_dir_all(&demo_dir).unwrap();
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
        codex_home.join("plugins/markets.json"),
        format!(
            r#"{{"marketplaces":[{{"name":"fixture","root":"{}","marketplaceSource":{{"sourceType":"local","source":"{}"}}}}]}}"#,
            market_dir.display(),
            market_dir.display()
        ),
    )
    .unwrap();
    fs::write(
        codex_home.join("plugins/before.json"),
        format!(
            r#"{{"installed":[],"available":[{{"pluginId":"demo@fixture","marketplaceName":"fixture","source":{{"source":"local","path":"{}"}},"installed":false,"enabled":false}}]}}"#,
            demo_dir.display()
        ),
    )
    .unwrap();
    fs::write(
        codex_home.join("plugins/after.json"),
        format!(
            r#"{{"installed":[{{"pluginId":"demo@fixture","marketplaceName":"fixture","source":{{"source":"local","path":"{}"}},"installed":true,"enabled":true}}],"available":[]}}"#,
            demo_dir.display()
        ),
    )
    .unwrap();
    install_step6_plugin(&env.bin.join("codex"));

    // Positional target syntax on `mo plugin install demo@fixture --host codex`
    let preview = env
        .mo()
        .env("CODEX_HOME", &codex_home)
        .args([
            "plugin",
            "install",
            "demo@fixture",
            "--host",
            "codex",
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
        .args(["plugin", "install", "demo@fixture", "--host", "codex"])
        .output()
        .unwrap();
    assert!(install.status.success(), "{}", text(&install));
    let log = fs::read_to_string(codex_home.join("plugins/native.log")).unwrap();
    assert!(
        log.contains("demo@fixture") && log.lines().filter(|l| *l == "add").count() == 1,
        "must dispatch add exactly once:\n{log}"
    );

    // Codex marketplace list returns fixture cleanly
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
        .args(["market", "list", "--host", "codex"])
        .output()
        .unwrap();
    assert!(market_list.status.success(), "{}", text(&market_list));
    assert!(
        stdout(&market_list).contains("fixture"),
        "{}",
        text(&market_list)
    );
}

#[test]
fn review_regressions_codex_read_only_show_no_binary_stderr_and_market_remove_preview() {
    let env = TestEnv::new("plug-review-regs");
    let codex_home = env.home.join(".codex");
    let market_dir = env.root.join("codex-mkt");
    fs::create_dir_all(market_dir.join(".codex-plugin")).unwrap();
    fs::write(
        market_dir.join(".codex-plugin/marketplace.json"),
        r#"{"name":"fixture","plugins":[]}"#,
    )
    .unwrap();
    fs::create_dir_all(codex_home.join("plugins/cache/fixture/demo/1.0.0")).unwrap();
    fs::write(
        codex_home.join("config.toml"),
        format!(
            "[marketplaces.fixture]\nsource = \"{}\"\n[plugins.\"demo@fixture\"]\nenabled = true\n",
            market_dir.display()
        ),
    )
    .unwrap();

    // #17b: without `codex` binary in PATH, local config.toml + cache plugins & markets still list.
    let no_bin_ls = env
        .mo()
        .env("CODEX_HOME", &codex_home)
        .args(["plugin", "ls", "--host", "codex"])
        .output()
        .unwrap();
    assert!(no_bin_ls.status.success(), "{}", text(&no_bin_ls));
    assert!(
        stdout(&no_bin_ls).contains("demo@fixture"),
        "{}",
        text(&no_bin_ls)
    );

    // #17a: broken Claude `installed_plugins.json` reports diagnostic on stderr while still listing Codex.
    fs::create_dir_all(env.home.join(".claude/plugins")).unwrap();
    fs::write(
        env.home.join(".claude/plugins/installed_plugins.json"),
        "{broken",
    )
    .unwrap();
    let agg = env
        .mo()
        .env("CODEX_HOME", &codex_home)
        .args(["plugin", "ls"])
        .output()
        .unwrap();
    assert!(agg.status.success(), "{}", text(&agg));
    assert!(stdout(&agg).contains("demo@fixture"), "{}", text(&agg));
    assert!(
        !stderr(&agg).trim().is_empty(),
        "broken Claude query must warn on stderr"
    );

    // #2 + #11: `plugin show demo@fixture --host codex` is read-only and supports `--json`.
    let show_j = env
        .mo()
        .env("CODEX_HOME", &codex_home)
        .args([
            "plugin",
            "show",
            "demo@fixture",
            "--host",
            "codex",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(show_j.status.success(), "{}", text(&show_j));
    let sv: serde_json::Value = serde_json::from_str(&stdout(&show_j)).unwrap();
    assert_eq!(sv["id"], "demo@fixture");

    // #18: `market remove fixture --host codex --preview` lists affected installed plugin `demo@fixture`.
    let write_log = env.root.join("codex-writes.log");
    let mkt_json = format!(
        r#"{{"marketplaces":[{{"name":"fixture","root":"{}","marketplaceSource":{{"sourceType":"local","source":"{}"}}}}]}}"#,
        market_dir.display(),
        market_dir.display()
    );
    let plug_json = format!(
        r#"{{"installed":[{{"pluginId":"demo@fixture","marketplaceName":"fixture","installed":true,"enabled":true,"version":"1.0.0","source":{{"source":"local","path":"{}"}}}}],"available":[]}}"#,
        market_dir.display()
    );
    env.write_exec(
        "bin/codex",
        &format!(
            "#!/bin/sh\nif [ \"$1\" = plugin ] && [ \"$2\" = marketplace ] && [ \"$3\" = list ]; then printf '%s\\n' '{}'; exit 0; fi\nif [ \"$1\" = plugin ] && [ \"$2\" = list ]; then printf '%s\\n' '{}'; exit 0; fi\nprintf '%s\\n' \"$*\" >> '{}'\nexit 0\n",
            mkt_json,
            plug_json,
            write_log.display()
        ),
    );
    let args = [
        "market",
        "remove",
        "fixture",
        "--host",
        "codex",
        "--preview",
    ];
    let rm_pv = env
        .mo()
        .env("CODEX_HOME", &codex_home)
        .args(args)
        .output()
        .unwrap();
    assert!(rm_pv.status.success(), "{}", text(&rm_pv));
    assert!(stdout(&rm_pv).contains("demo@fixture"), "{}", text(&rm_pv));
}

#[test]
fn round2_regression_codex_show_under_real_pty_is_read_only() {
    let env = TestEnv::new("plug-r2-pty");
    let codex_home = env.home.join(".codex");
    let market_dir = env.root.join("codex-mkt");
    let write_log = env.root.join("codex-writes.log");
    fs::create_dir_all(market_dir.join(".codex-plugin")).unwrap();
    fs::create_dir_all(&codex_home).unwrap();
    let mkt_json = format!(
        r#"{{"marketplaces":[{{"name":"fixture","root":"{}","marketplaceSource":{{"sourceType":"local","source":"{}"}}}}]}}"#,
        market_dir.display(),
        market_dir.display()
    );
    let plug_json = format!(
        r#"{{"installed":[{{"pluginId":"demo@fixture","marketplaceName":"fixture","installed":true,"enabled":true,"version":"1.0.0","source":{{"source":"local","path":"{}"}}}}],"available":[]}}"#,
        market_dir.display()
    );
    env.write_exec(
        "bin/codex",
        &format!(
            "#!/bin/sh\nif [ \"$1\" = plugin ] && [ \"$2\" = marketplace ] && [ \"$3\" = list ]; then printf '%s\\n' '{mkt_json}'; exit 0; fi\nif [ \"$1\" = plugin ] && [ \"$2\" = list ]; then printf '%s\\n' '{plug_json}'; exit 0; fi\nprintf '%s\\n' \"$*\" >> '{}'\nexit 0\n",
            write_log.display()
        ),
    );
    let py_pty = r#"
import os, pty, select, subprocess, sys, time
mo, codex_home, home, path = sys.argv[1:]
m, s = pty.openpty()
env = {"HOME": home, "PATH": path, "CODEX_HOME": codex_home, "TERM": "xterm-256color", "NO_COLOR": "1"}
p = subprocess.Popen([mo, "plugin", "show", "demo@fixture", "--host", "codex"], stdin=s, stdout=s, stderr=s, env=env)
os.close(s)
os.write(m, b"\r\r")
out = bytearray()
end = time.monotonic() + 5
while time.monotonic() < end:
    r, _, _ = select.select([m], [], [], 0.1)
    if r:
        try:
            chunk = os.read(m, 4096)
            if not chunk: break
            out.extend(chunk)
        except OSError:
            break
    elif p.poll() is not None:
        break
rc = p.wait(timeout=2)
os.close(m)
sys.stdout.buffer.write(out)
sys.exit(rc)
"#;
    let pty_out = Command::new("python3")
        .args([
            "-c",
            py_pty,
            env!("CARGO_BIN_EXE_macops"),
            codex_home.to_str().unwrap(),
            env.home.to_str().unwrap(),
            &format!("{}:/usr/bin:/bin", env.bin.display()),
        ])
        .output()
        .unwrap();
    assert!(pty_out.status.success(), "{}", text(&pty_out));
    assert!(
        stdout(&pty_out).contains("demo@fixture"),
        "{}",
        text(&pty_out)
    );
    assert!(
        !write_log.exists(),
        "plugin show under PTY must never write to codex"
    );
}

#[test]
fn round2_regressions_codex_strict_readback_and_claude_missing_scope_non_bool() {
    let env = TestEnv::new("plug-round2");
    let codex_home = env.home.join(".codex");
    let local_mkt = env.root.join("local-mkt");
    let fail_flag = env.root.join("codex-fail-list");
    fs::create_dir_all(local_mkt.join(".codex-plugin")).unwrap();
    fs::write(
        local_mkt.join(".codex-plugin/marketplace.json"),
        r#"{"name":"local","plugins":[]}"#,
    )
    .unwrap();
    fs::create_dir_all(&codex_home).unwrap();
    fs::write(
        codex_home.join("config.toml"),
        format!(
            "[marketplaces.local]\nsource = \"{}\"\n",
            local_mkt.display()
        ),
    )
    .unwrap();
    let list_ok = format!(
        r#"{{"marketplaces":[{{"name":"local","root":"{}","marketplaceSource":{{"sourceType":"local","source":"{}"}}}},{{"name":"remote","root":"{}","marketplaceSource":{{"sourceType":"git","source":"https://example.com/r.git"}}}}]}}"#,
        local_mkt.display(),
        local_mkt.display(),
        local_mkt.display()
    );
    let local_plug = format!(
        r#"{{"installed":[{{"pluginId":"ok@local","marketplaceName":"local","installed":true,"enabled":true,"version":"1.0.0","source":{{"source":"local","path":"{}"}}}}],"available":[]}}"#,
        local_mkt.display()
    );
    env.write_exec(
        "bin/codex",
        &format!(
            "#!/bin/sh\nif [ \"$1\" = plugin ] && [ \"$2\" = marketplace ] && [ \"$3\" = list ]; then\n  if [ -f '{}' ]; then echo 'query err' >&2; exit 23; fi\n  printf '%s\\n' '{}'; exit 0\nfi\nif [ \"$1\" = plugin ] && [ \"$2\" = marketplace ] && [ \"$3\" = remove ]; then\n  touch '{}'; exit 0\nfi\nif [ \"$1\" = plugin ] && [ \"$2\" = list ]; then\n  if [ \"$4\" = local ]; then printf '%s\\n' '{}'; exit 0; fi\n  echo 'mkt failed' >&2; exit 2\nfi\nexit 0\n",
            fail_flag.display(),
            list_ok,
            fail_flag.display(),
            local_plug
        ),
    );
    // P1 #8: Codex market remove readback failure (exit 23) must exit 5, NOT falsely report removed!
    let rm = env
        .mo()
        .env("CODEX_HOME", &codex_home)
        .args(["market", "remove", "remote", "--host", "codex"])
        .output()
        .unwrap();
    assert_eq!(rm.status.code(), Some(5), "{}", text(&rm));
    assert!(!text(&rm).contains("Marketplace removed"), "{}", text(&rm));

    // P2 #13: Codex partial marketplace plugin query failure warns on stderr and target remove preview warns.
    let _ = fs::remove_file(&fail_flag);
    let bad_mkt = env.root.join("bad-mkt");
    fs::create_dir_all(bad_mkt.join(".codex-plugin")).unwrap();
    let list_two = format!(
        r#"{{"marketplaces":[{{"name":"local","root":"{}","marketplaceSource":{{"sourceType":"local","source":"{}"}}}},{{"name":"broken","root":"{}","marketplaceSource":{{"sourceType":"local","source":"{}"}}}}]}}"#,
        local_mkt.display(),
        local_mkt.display(),
        bad_mkt.display(),
        bad_mkt.display()
    );
    env.write_exec(
        "bin/codex",
        &format!(
            "#!/bin/sh\nif [ \"$1\" = plugin ] && [ \"$2\" = marketplace ] && [ \"$3\" = list ]; then printf '%s\\n' '{list_two}'; exit 0; fi\nif [ \"$1\" = plugin ] && [ \"$2\" = list ]; then\n  if [ \"$4\" = local ]; then printf '%s\\n' '{local_plug}'; exit 0; fi\n  echo 'broken mkt err' >&2; exit 2\nfi\nexit 0\n"
        ),
    );
    let ls_part = env
        .mo()
        .env("CODEX_HOME", &codex_home)
        .args(["plugin", "ls", "--host", "codex"])
        .output()
        .unwrap();
    assert!(ls_part.status.success(), "{}", text(&ls_part));
    assert!(stdout(&ls_part).contains("ok@local"), "{}", text(&ls_part));
    assert!(
        stderr(&ls_part).contains("broken"),
        "partial market failure must warn on stderr:\n{}",
        text(&ls_part)
    );
    let pv_bad = env
        .mo()
        .env("CODEX_HOME", &codex_home)
        .args(["market", "remove", "broken", "--host", "codex", "--preview"])
        .output()
        .unwrap();
    assert!(pv_bad.status.success(), "{}", text(&pv_bad));
    assert!(
        stdout(&pv_bad).contains("could not be verified"),
        "{}",
        text(&pv_bad)
    );
}

#[test]
fn round2_regression_claude_missing_scope_and_non_bool_enabled_plugins() {
    let env = TestEnv::new("plug-r2-claude");
    // P1 #9: Claude missing `scope` blocks install with 0 writes;
    // non-bool `enabledPlugins` causes disable readback exit 5; valid neighbor still works.
    let claude_dir = env.home.join(".claude");
    let claude_mkt = claude_dir.join("plugins/marketplaces/mkt");
    let claude_log = env.root.join("claude-writes.log");
    fs::create_dir_all(&claude_mkt).unwrap();
    fs::write(
        claude_dir.join("plugins/known_marketplaces.json"),
        format!(
            r#"{{"mkt":{{"source":{{"source":"path","path":"{}"}},"installLocation":"{}"}}}}"#,
            claude_mkt.display(),
            claude_mkt.display()
        ),
    )
    .unwrap();
    fs::write(
        claude_dir.join("plugins/installed_plugins.json"),
        r#"{"plugins":{"bad@mkt":[{"version":"1.0"}],"good@mkt":[{"scope":"user","version":"1.0"}]}}"#,
    )
    .unwrap();
    fs::write(
        claude_dir.join("settings.json"),
        r#"{"enabledPlugins":{"good@mkt":true}}"#,
    )
    .unwrap();
    let claude_bin = env
        .root
        .join("mise-data/installs/aqua-anthropics-claude-code/1.0.0/claude");
    fs::create_dir_all(claude_bin.parent().unwrap()).unwrap();
    fs::write(
        &claude_bin,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nexit 0\n",
            claude_log.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&claude_bin, fs::Permissions::from_mode(0o755)).unwrap();
    let cfg = env.home.join(".config/mise/config.toml");
    fs::create_dir_all(cfg.parent().unwrap()).unwrap();
    fs::write(
        &cfg,
        "[tools]\n\"aqua:anthropics/claude-code\" = \"1.0.0\"\n",
    )
    .unwrap();
    env.write_exec(
        "bin/mise",
        &format!(
            "#!/bin/sh\ncase \"$*\" in\n  *\"config ls\"*) printf '[{{\"path\":\"{}\",\"tools\":[\"aqua:anthropics/claude-code\"],\"override\":false}}]\\n' ;;\n  *\"ls --global\"*) printf '[{{\"version\":\"1.0.0\",\"requested_version\":\"1.0.0\",\"installed\":true,\"active\":true,\"install_path\":\"{}\",\"source\":{{\"path\":\"{}\"}}}}]\\n' ;;\n  *) exit 1 ;;\nesac\n",
            cfg.display(),
            claude_bin.parent().unwrap().display(),
            cfg.display()
        ),
    );
    let run_cl = |args: &[&str]| {
        env.mo()
            .env("MISE_DATA_DIR", env.root.join("mise-data"))
            .env("MISE_CONFIG_DIR", env.home.join(".config/mise"))
            .args(args)
            .output()
            .unwrap()
    };
    let inst = run_cl(&["plugin", "install", "bad@mkt", "--host", "claude"]);
    assert!(!inst.status.success(), "{}", text(&inst));
    assert!(!claude_log.exists());

    // Valid neighbor `good@mkt` is still queryable via `plugin show`.
    let sg = run_cl(&["plugin", "show", "good@mkt", "--host", "claude"]);
    assert!(
        sg.status.success() && stdout(&sg).contains("good@mkt"),
        "{}",
        text(&sg)
    );

    // Non-bool `enabledPlugins` during disable readback exits 5.
    fs::write(
        &claude_bin,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nprintf '{{\"enabledPlugins\":{{\"good@mkt\":\"yes\"}}}}\\n' > '{}'\nexit 0\n",
            claude_log.display(),
            claude_dir.join("settings.json").display()
        ),
    )
    .unwrap();
    let dis = run_cl(&["plugin", "disable", "good@mkt"]);
    assert_eq!(dis.status.code(), Some(5), "{}", text(&dis));
}
