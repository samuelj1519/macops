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
    let (pty_out, written) = codex_detail_double_enter("demo@fixture", true).unwrap();
    assert!(pty_out.status.success(), "{}", text(&pty_out));
    assert!(
        stdout(&pty_out).contains("demo@fixture"),
        "{}",
        text(&pty_out)
    );
    assert!(!written, "plugin show under PTY must never write to codex");
}
#[test]
fn prop_codex_detail_double_enter_never_writes() {
    check_prop(
        "Codex PTY detail",
        0x7211,
        6,
        |r| (r.range(1024), r.bool()),
        |(n, enabled)| {
            let id = format!("sample-{n}@fixture");
            let (out, written) =
                codex_detail_double_enter(&id, *enabled).map_err(|e| e.to_string())?;
            if !out.status.success() || !stdout(&out).contains(&id) || written {
                return Err(text(&out));
            }
            Ok(())
        },
    );
}

fn codex_detail_double_enter(
    id: &str,
    enabled: bool,
) -> std::io::Result<(std::process::Output, bool)> {
    let env = TestEnv::new("plug-r2-pty");
    let codex_home = env.home.join(".codex");
    let market_dir = env.root.join("codex-mkt");
    let write_log = env.root.join("codex-writes.log");
    fs::create_dir_all(market_dir.join(".codex-plugin"))?;
    fs::create_dir_all(&codex_home)?;
    let mkt_json = format!(
        r#"{{"marketplaces":[{{"name":"fixture","root":"{}","marketplaceSource":{{"sourceType":"local","source":"{}"}}}}]}}"#,
        market_dir.display(),
        market_dir.display()
    );
    let plug_json = format!(
        r#"{{"installed":[{{"pluginId":"{id}","marketplaceName":"fixture","installed":true,"enabled":{enabled},"version":"1.0.0","source":{{"source":"local","path":"{}"}}}}],"available":[]}}"#,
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
mo, codex_home, home, path, plugin = sys.argv[1:]
m, s = pty.openpty()
env = {"HOME": home, "PATH": path, "CODEX_HOME": codex_home, "TERM": "xterm-256color", "NO_COLOR": "1"}
p = subprocess.Popen([mo, "plugin", "show", plugin, "--host", "codex"], stdin=s, stdout=s, stderr=s, env=env)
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
        .args(["-c", py_pty, env!("CARGO_BIN_EXE_macops")])
        .arg(&codex_home)
        .arg(&env.home)
        .arg(format!("{}:/usr/bin:/bin", env.bin.display()))
        .arg(id)
        .output()?;
    Ok((pty_out, write_log.exists()))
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

#[test]
fn round3_p1_4_10_p2_18_20_codex_strict_market_local_pin_and_exit_codes() {
    let env = TestEnv::new("plug-r3-codex");
    let codex_home = env.home.join(".codex");
    let mkt_dir = env.root.join("local-mkt");
    let not_dir = env.root.join("plain-file");
    let write_log = env.root.join("codex-writes.log");
    fs::create_dir_all(mkt_dir.join(".codex-plugin")).unwrap();
    fs::create_dir_all(&codex_home).unwrap();
    fs::write(&not_dir, "not a dir\n").unwrap();
    fs::write(
        codex_home.join("config.toml"),
        format!(
            "[marketplaces.local]\nsource = \"{}\"\n[plugins.\"a@local\"]\nenabled = true\n",
            mkt_dir.display()
        ),
    )
    .unwrap();
    let run_cx = |args: &[&str]| {
        env.mo()
            .env("CODEX_HOME", &codex_home)
            .args(args)
            .output()
            .unwrap()
    };

    // P2 #20: missing `codex` binary exits 6 (not 1).
    let miss = Command::new(env!("CARGO_BIN_EXE_macops"))
        .env("HOME", &env.home)
        .env("CODEX_HOME", &codex_home)
        .env("PATH", "/usr/bin:/bin")
        .args([
            "market",
            "add",
            mkt_dir.to_str().unwrap(),
            "--host",
            "codex",
        ])
        .output()
        .unwrap();
    assert_eq!(miss.status.code(), Some(6), "{}", text(&miss));

    // P1 #4: malformed marketplace list (entry missing `name`) must fail strict plugin uninstall with 0 writes.
    env.write_exec(
        "bin/codex",
        &format!(
            "#!/bin/sh\nif [ \"$1\" = plugin ] && [ \"$2\" = marketplace ] && [ \"$3\" = list ]; then printf '{{\"marketplaces\":[{{\"root\":\"{}\"}}]}}'; exit 0; fi\nprintf '%s\\n' \"$*\" >> '{}'\nexit 0\n",
            mkt_dir.display(),
            write_log.display()
        ),
    );
    let bad_un = run_cx(&["plugin", "uninstall", "a@local", "--host", "codex"]);
    assert!(!bad_un.status.success(), "{}", text(&bad_un));
    assert!(!write_log.exists(), "strict market error must not write");

    // P2 #18a + #18b: non-array `installed` fails `plugin ls`; failed `plugin list` in `market remove --preview`
    // surfaces BOTH config.toml's `a@local` AND the unverified warning.
    let list_ok = format!(
        r#"{{"marketplaces":[{{"name":"local","root":"{}","marketplaceSource":{{"sourceType":"local","source":"{}"}}}}]}}"#,
        mkt_dir.display(),
        mkt_dir.display()
    );
    env.write_exec(
        "bin/codex",
        &format!(
            "#!/bin/sh\nif [ \"$1\" = plugin ] && [ \"$2\" = marketplace ] && [ \"$3\" = list ]; then printf '%s\\n' '{list_ok}'; exit 0; fi\nif [ \"$1\" = plugin ] && [ \"$2\" = list ]; then printf '{{\"installed\":\"oops\"}}'; exit 0; fi\nprintf '%s\\n' \"$*\" >> '{}'\nexit 0\n",
            write_log.display()
        ),
    );
    let ls_bad = run_cx(&["plugin", "ls", "--host", "codex"]);
    assert!(
        stderr(&ls_bad).contains("complete JSON"),
        "non-array installed must surface parse error:\n{}",
        text(&ls_bad)
    );
    let pv_rm = run_cx(&["market", "remove", "local", "--host", "codex", "--preview"]);
    assert!(pv_rm.status.success(), "{}", text(&pv_rm));
    assert!(
        stdout(&pv_rm).contains("a@local") && stdout(&pv_rm).contains("could not be verified"),
        "{}",
        text(&pv_rm)
    );

    // P1 #10 + P2 #20: local file path for `market add` exits 4 with 0 writes; missing target `market remove` exits 4.
    let add_file = run_cx(&[
        "market",
        "add",
        not_dir.to_str().unwrap(),
        "--host",
        "codex",
    ]);
    assert_eq!(add_file.status.code(), Some(4), "{}", text(&add_file));
    let rm_miss = run_cx(&["market", "remove", "missing", "--host", "codex"]);
    assert_eq!(rm_miss.status.code(), Some(4), "{}", text(&rm_miss));
    assert!(!write_log.exists(), "refused writes must not invoke codex");
}

const R3_CLAUDE_PTY_PY: &str = r#"
import os, pty, select, subprocess, sys, time
mo, cwd, home, path, md, mc, *args = sys.argv[1:]
m, s = pty.openpty()
env = {"HOME": home, "PATH": path, "MISE_DATA_DIR": md, "MISE_CONFIG_DIR": mc, "TERM": "xterm-256color", "NO_COLOR": "1"}
p = subprocess.Popen([mo, *args], cwd=cwd, stdin=s, stdout=s, stderr=s, env=env)
os.close(s)
buf, stage = bytearray(), 0
end = time.monotonic() + 8
while time.monotonic() < end and p.poll() is None:
    if select.select([m], [], [], 0.1)[0]:
        try:
            chunk = os.read(m, 4096)
            if not chunk: break
            buf.extend(chunk)
        except OSError: break
    try:
        if stage == 0 and b"proj@mkt" in buf:
            os.write(m, b"\r"); stage = 1; time.sleep(0.15)
        elif stage == 1:
            os.write(m, b"\r"); stage = 2; time.sleep(0.2)
        elif stage == 2:
            os.write(m, b"\rq"); stage = 3; time.sleep(0.15)
        elif stage == 3:
            os.write(m, b"q"); stage = 4
    except OSError:
        break
rc = p.wait(timeout=2)
os.close(m)
sys.stdout.buffer.write(buf)
sys.exit(rc)
"#;

#[test]
fn round3_p1_11_p2_18_20_21_claude_lenient_list_unknown_scope_and_preview_impact() {
    let env = TestEnv::new("plug-r3-claude");
    let claude_dir = env.home.join(".claude");
    let claude_mkt = claude_dir.join("plugins/marketplaces/mkt");
    let (data_dir, cfg_dir, _, claude_log) = seed_fake_mise_claude(&env);
    fs::create_dir_all(claude_mkt.join(".claude-plugin")).unwrap();
    fs::write(
        claude_mkt.join(".claude-plugin/marketplace.json"),
        r#"{"plugins":[{"name":"bad"},{"name":"good"}]}"#,
    )
    .unwrap();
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
        r#"{"plugins":{"bad@mkt":[{"scope":"usre","version":"1.0"}],"good@mkt":[{"scope":"user","version":"1.0"}]}}"#,
    )
    .unwrap();
    fs::write(
        claude_dir.join("settings.json"),
        r#"{"enabledPlugins":{"good@mkt":true}}"#,
    )
    .unwrap();
    let run_cl = |args: &[&str]| {
        env.mo()
            .env("MISE_DATA_DIR", &data_dir)
            .env("MISE_CONFIG_DIR", &cfg_dir)
            .args(args)
            .output()
            .unwrap()
    };

    // P1 #11: unknown scope `"usre"` blocks install (exit 4, 0 writes).
    let inst_bad = run_cl(&["plugin", "install", "bad@mkt", "--host", "claude"]);
    assert_eq!(inst_bad.status.code(), Some(4), "{}", text(&inst_bad));
    assert!(!claude_log.exists());

    // P2 #18c: `plugin ls --host claude` keeps valid `good@mkt`, warns on stderr about `bad@mkt`,
    // and NEVER shows `bad@mkt` as Available.
    let ls = run_cl(&["plugin", "ls", "--host", "claude"]);
    assert!(ls.status.success(), "{}", text(&ls));
    assert!(
        stdout(&ls).contains("good@mkt") && !stdout(&ls).contains("bad@mkt"),
        "{}",
        text(&ls)
    );
    assert!(stderr(&ls).contains("bad@mkt"), "{}", text(&ls));

    // P2 #21: Claude plugin uninstall preview surfaces uninstall impact.
    let pv = run_cl(&[
        "plugin",
        "uninstall",
        "good@mkt",
        "--host",
        "claude",
        "--preview",
    ]);
    assert!(pv.status.success(), "{}", text(&pv));
    assert!(
        stdout(&pv).contains("uninstalling may also remove plugin data"),
        "{}",
        text(&pv)
    );

    // P1 #11b: non-object `settings.json` (`[]`) fails enable/disable readback with exit 5.
    let claude_bin = data_dir.join("installs/aqua-anthropics-claude-code/2.1.332/claude");
    fs::write(
        &claude_bin,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nprintf '[]\\n' > '{}'\nexit 0\n",
            claude_log.display(),
            claude_dir.join("settings.json").display()
        ),
    )
    .unwrap();
    let dis = run_cl(&["plugin", "disable", "good@mkt"]);
    assert_eq!(dis.status.code(), Some(5), "{}", text(&dis));
}

#[test]
fn round3_p1_3_claude_tui_respects_project_scope_and_locks_mismatched_rows() {
    let env = TestEnv::new("plug-r3-pty");
    let claude_dir = env.home.join(".claude");
    let repo = env.root.join("repo");
    init_git_repo(&repo);
    let (data_dir, cfg_dir, _, claude_log) = seed_fake_mise_claude(&env);
    fs::create_dir_all(claude_dir.join("plugins")).unwrap();
    fs::create_dir_all(repo.join(".claude")).unwrap();
    fs::write(claude_dir.join("settings.json"), r#"{"enabledPlugins":{}}"#).unwrap();
    fs::write(
        repo.join(".claude/settings.json"),
        r#"{"enabledPlugins":{"proj@mkt":true}}"#,
    )
    .unwrap();
    fs::write(
        claude_dir.join("plugins/installed_plugins.json"),
        format!(
            r#"{{"plugins":{{"proj@mkt":[{{"scope":"project","projectPath":"{}","version":"1.0"}}]}}}}"#,
            repo.display()
        ),
    )
    .unwrap();
    let path = format!("{}:/usr/bin:/bin", env.bin.display());
    let run_pty = |args: &[&str]| {
        Command::new("python3")
            .args([
                "-c",
                R3_CLAUDE_PTY_PY,
                env!("CARGO_BIN_EXE_macops"),
                repo.to_str().unwrap(),
                env.home.to_str().unwrap(),
                &path,
                data_dir.to_str().unwrap(),
                cfg_dir.to_str().unwrap(),
            ])
            .args(args)
            .output()
            .unwrap()
    };

    // Half 1: `scoped_list("user")` fails (bad `known_marketplaces.json`) and falls back to `list()`,
    // displaying `proj@mkt` (scope=project) under user TUI -> row MUST be read-only (0 writes).
    fs::write(claude_dir.join("plugins/known_marketplaces.json"), "bad").unwrap();
    let p1 = run_pty(&["plugin", "ls", "--host", "claude"]);
    assert!(p1.status.success(), "{}", text(&p1));
    assert!(
        !claude_log.exists(),
        "project-scoped row in user TUI must be read-only"
    );

    // Half 2: explicit `--scope project` under TUI MUST invoke `--scope project` (never `--scope user`).
    let claude_bin = data_dir.join("installs/aqua-anthropics-claude-code/2.1.332/claude");
    fs::write(
        &claude_bin,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nprintf '{{\"enabledPlugins\":{{\"proj@mkt\":false}}}}\\n' > '{}'\nexit 0\n",
            claude_log.display(),
            repo.join(".claude/settings.json").display()
        ),
    )
    .unwrap();
    let claude_mkt = claude_dir.join("plugins/marketplaces/mkt");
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
    let p2 = run_pty(&["plugin", "ls", "--host", "claude", "--layer", "project"]);
    assert!(p2.status.success(), "{}", text(&p2));
    let logged = fs::read_to_string(&claude_log).unwrap_or_default();
    assert!(
        logged.contains("--scope project") && !logged.contains("--scope user"),
        "project TUI must target --scope project, got:\n{logged}\nPTY:\n{}",
        text(&p2)
    );
}

#[test]
fn round4_p1_1_claude_marketplace_add_refresh_remove_keeps_scratch_alive() {
    let env = TestEnv::new("plug-r4-mkt");
    let claude_dir = env.home.join(".claude");
    let fresh = env.root.join("fresh-mkt");
    let existing = claude_dir.join("plugins/marketplaces/mkt");
    fs::create_dir_all(fresh.join(".claude-plugin")).unwrap();
    fs::create_dir_all(existing.join(".claude-plugin")).unwrap();
    fs::write(
        claude_dir.join("plugins/installed_plugins.json"),
        r#"{"plugins":{}}"#,
    )
    .unwrap();
    let km = claude_dir.join("plugins/known_marketplaces.json");
    fs::write(
        &km,
        format!(
            r#"{{"mkt":{{"source":{{"source":"path","path":"{}"}},"installLocation":"{}"}}}}"#,
            existing.display(),
            existing.display()
        ),
    )
    .unwrap();
    let (data_dir, cfg_dir, _, claude_log) = seed_fake_mise_claude(&env);
    let claude_bin = data_dir.join("installs/aqua-anthropics-claude-code/2.1.332/claude");
    fs::write(
        &claude_bin,
        format!(
            r#"#!/bin/sh
set -eu
[ -d "$PWD" ] || exit 88
printf '%s\n' "$*" >> '{log}'
case "$*" in
  *"marketplace add"*)
    printf '{{"mkt":{{"source":{{"source":"path","path":"{ex}"}},"installLocation":"{ex}"}},"fresh":{{"source":{{"source":"path","path":"{fr}"}},"installLocation":"{fr}"}}}}' > '{km}' ;;
  *"marketplace remove"*)
    printf '{{"mkt":{{"source":{{"source":"path","path":"{ex}"}},"installLocation":"{ex}"}}}}' > '{km}' ;;
esac
exit 0
"#,
            log = claude_log.display(),
            ex = existing.display(),
            fr = fresh.display(),
            km = km.display(),
        ),
    )
    .unwrap();
    let run_cl = |args: &[&str]| {
        env.mo()
            .env("MISE_DATA_DIR", &data_dir)
            .env("MISE_CONFIG_DIR", &cfg_dir)
            .args(args)
            .output()
            .unwrap()
    };
    let fresh_s = fresh.to_str().unwrap();
    let pv = run_cl(&["market", "add", fresh_s, "--host", "claude", "--preview"]);
    assert!(pv.status.success(), "{}", text(&pv));
    assert!(!claude_log.exists(), "preview must not invoke claude");

    let add = run_cl(&["market", "add", fresh_s, "--host", "claude"]);
    assert!(add.status.success(), "{}", text(&add));
    let ref_out = run_cl(&["market", "refresh", "fresh", "--host", "claude"]);
    assert!(ref_out.status.success(), "{}", text(&ref_out));
    let rm = run_cl(&["market", "remove", "fresh", "--host", "claude"]);
    assert!(rm.status.success(), "{}", text(&rm));
    assert_eq!(fs::read_to_string(&claude_log).unwrap().lines().count(), 3);
}

#[test]
fn round4_p1_7_codex_market_source_mutation_during_first_and_second_query() {
    let env = TestEnv::new("plug-r4-mkt-mut");
    let codex_home = env.home.join(".codex");
    fs::create_dir_all(&codex_home).unwrap();
    let mkt = env.root.join("local-mkt");
    let alt = env.root.join("alt-mkt");
    fs::create_dir_all(mkt.join(".codex-plugin")).unwrap();
    fs::create_dir_all(alt.join(".codex-plugin")).unwrap();
    let cnt = env.root.join("q-count");
    let mode = env.root.join("q-mode");
    let log = env.root.join("codex-writes.log");
    env.write_exec(
        "bin/codex",
        &format!(
            r#"#!/bin/sh
set -eu
if [ "$1" = plugin ] && [ "$2" = marketplace ] && [ "$3" = list ]; then
  n=$(cat '{cnt}' 2>/dev/null || echo 0)
  n=$((n + 1)); echo "$n" > '{cnt}'
  m=$(cat '{mode}')
  if [ "$m" = "first" ] && [ "$n" = "1" ]; then rm -rf '{mkt}'; printf 'file\n' > '{mkt}'; fi
  if [ "$m" = "second" ] && [ "$n" = "2" ]; then rm -rf '{mkt}'; ln -s '{alt}' '{mkt}'; fi
  printf '{{"marketplaces":[]}}\n'; exit 0
fi
printf '%s\n' "$*" >> '{log}'
exit 0
"#,
            cnt = cnt.display(),
            mode = mode.display(),
            mkt = mkt.display(),
            alt = alt.display(),
            log = log.display(),
        ),
    );
    let run_cx = |args: &[&str]| {
        env.mo()
            .env("CODEX_HOME", &codex_home)
            .args(args)
            .output()
            .unwrap()
    };

    // Mutate local source during 2nd `marketplace list` query (kills Mutation 3).
    fs::write(&mode, "second").unwrap();
    let r2 = run_cx(&["market", "add", mkt.to_str().unwrap(), "--host", "codex"]);
    assert_eq!(r2.status.code(), Some(4), "{}", text(&r2));
    assert!(!log.exists(), "2nd-query source swap must not write");

    // Reset and mutate local source during 1st `marketplace list` query.
    let _ = fs::remove_file(&mkt);
    fs::create_dir_all(mkt.join(".codex-plugin")).unwrap();
    let _ = fs::remove_file(&cnt);
    fs::write(&mode, "first").unwrap();
    let r1 = run_cx(&["market", "add", mkt.to_str().unwrap(), "--host", "codex"]);
    assert_eq!(r1.status.code(), Some(4), "{}", text(&r1));
    assert!(!log.exists(), "1st-query source replacement must not write");
}

#[test]
fn round4_p1_8_claude_project_layer_pinned_blocks_parent_fallback() {
    let (env, out, parent) = project_action("sub", "project", true).unwrap();
    let claude_log = env.root.join("claude-native.log");
    assert!(
        !claude_log.exists(),
        "subrepo .git removal must block parent switch:\n{}",
        text(&out)
    );
    assert!(
        fs::read_to_string(parent.join(".claude/settings.json"))
            .unwrap()
            .contains("true")
    );
}

#[test]
fn prop_claude_project_dock_never_retargets_after_selection() {
    for (moved, fallback) in [(true, false), (false, false), (false, true)] {
        check_prop(
            "Claude worktree at Enter",
            0x7213,
            3,
            |r| (r.range(999), r.bool()),
            |(n, local)| {
                let layer = if fallback {
                    "user"
                } else if *local {
                    "local"
                } else {
                    "project"
                };
                let name = format!("nested {n}");
                let (env, out, parent) =
                    project_action(&name, layer, moved).map_err(|e| e.to_string())?;
                let parent_cfg = parent.join(".claude").join(layer_settings(layer));
                let sub = parent.join(name);
                if sub.join(".git").exists() == moved
                    || !stdout(&out).contains("demo@mkt")
                    || !fs::read_to_string(parent_cfg).unwrap().contains("true")
                {
                    return Err(text(&out));
                }
                let expected = format!("plugin disable --scope {layer} demo@mkt\n");
                plugin_dispatch(
                    &out,
                    &env.root.join("claude-native.log"),
                    0,
                    (!moved && !fallback).then_some(expected.as_str()),
                )
            },
        );
    }
}

fn layer_settings(layer: &str) -> &'static str {
    if layer == "local" {
        "settings.local.json"
    } else {
        "settings.json"
    }
}

fn project_action(
    name: &str,
    layer: &str,
    moved: bool,
) -> std::io::Result<(TestEnv, std::process::Output, PathBuf)> {
    let env = TestEnv::new("plug-r4-pin");
    let claude_dir = env.home.join(".claude");
    let parent = env.root.join("parent");
    let sub = parent.join(name);
    init_git_repo(&parent);
    init_git_repo(&sub);
    let (data_dir, cfg_dir, _, _) = seed_fake_mise_claude(&env);
    let claude_mkt = claude_dir.join("plugins/marketplaces/mkt");
    fs::create_dir_all(claude_mkt.join(".claude-plugin"))?;
    fs::write(
        claude_mkt.join(".claude-plugin/marketplace.json"),
        r#"{"plugins":[{"name":"demo"}]}"#,
    )?;
    fs::write(
        claude_dir.join("plugins/known_marketplaces.json"),
        format!(
            r#"{{"mkt":{{"source":{{"source":"path","path":"{}"}},"installLocation":"{}"}}}}"#,
            claude_mkt.display(),
            claude_mkt.display()
        ),
    )?;
    let installed_layer = if layer == "user" {
        fs::write(claude_dir.join("plugins/known_marketplaces.json"), "bad")?;
        "project"
    } else {
        layer
    };
    for r in [&claude_dir, &parent.join(".claude"), &sub.join(".claude")] {
        fs::create_dir_all(r)?;
        fs::write(
            r.join(layer_settings(layer)),
            r#"{"enabledPlugins":{"demo@mkt":true}}"#,
        )?;
    }
    fs::write(
        claude_dir.join("plugins/installed_plugins.json"),
        format!(
            r#"{{"plugins":{{"demo@mkt":[{{"scope":"{installed_layer}","projectPath":"{}","version":"1.0"}},{{"scope":"{installed_layer}","projectPath":"{}","version":"1.0"}}]}}}}"#,
            parent.display(),
            sub.display()
        ),
    )?;
    let path = format!("{}:/usr/bin:/bin", env.bin.display());
    let py = r#"
import os, pty, select, shutil, subprocess, sys, time
mo, sub, home, path, md, mc, layer, moved = sys.argv[1:]
m, s = pty.openpty()
env = {"HOME": home, "PATH": path, "MISE_DATA_DIR": md, "MISE_CONFIG_DIR": mc, "TERM": "xterm-256color", "NO_COLOR": "1"}
p = subprocess.Popen([mo, "plugin", "ls", "--host", "claude", "--layer", layer, "--project-dir", sub], cwd=sub, stdin=s, stdout=s, stderr=s, env=env)
os.close(s)
buf, stage = bytearray(), 0
end = time.monotonic() + 8
while time.monotonic() < end and p.poll() is None:
    if select.select([m], [], [], 0.1)[0]:
        try:
            c = os.read(m, 4096)
            if not c: break
            buf.extend(c)
        except OSError: break
    try:
        if stage == 0 and b"demo@mkt" in buf:
            os.write(m, b"\r"); stage = 1; time.sleep(0.15)
        elif stage == 1:
            if moved == "true": shutil.rmtree(os.path.join(sub, ".git"))
            os.write(m, b"\r"); stage = 2; time.sleep(0.25)
        elif stage == 2:
            os.write(m, b"\rq"); stage = 3; time.sleep(0.15)
        elif stage == 3:
            os.write(m, b"q"); stage = 4
    except OSError: break
rc = p.wait(timeout=3); os.close(m); sys.stdout.buffer.write(buf); sys.exit(rc)
"#;
    let out = Command::new("python3")
        .args(["-c", py, env!("CARGO_BIN_EXE_macops")])
        .arg(&sub)
        .arg(&env.home)
        .arg(&path)
        .arg(&data_dir)
        .arg(&cfg_dir)
        .arg(layer)
        .arg(moved.to_string())
        .output()?;
    Ok((env, out, parent))
}

#[test]
fn round4_mutation1_claude_cli_fallback_locks_project_row_in_user_tui() {
    let (out, written) = fallback_project_row("repo", "proj@mkt").unwrap();
    assert!(out.status.success(), "{}", text(&out));
    assert!(
        !written,
        "Mutation 1: project row in CLI-fallback user TUI must remain read-only:\n{}",
        text(&out)
    );
}

#[test]
fn prop_fallback_project_row_stays_read_only_next_to_same_user_id() {
    check_prop(
        "ambiguous fallback in user dock",
        1026,
        4,
        |r| (r.range(2048), r.range(1024)),
        |(n, m)| {
            let id = format!("plug-{n}@mkt");
            let (out, written) =
                fallback_project_row(&format!("repo {m}"), &id).map_err(|e| e.to_string())?;
            if !out.status.success() || written || !stdout(&out).contains(&id) {
                return Err(text(&out));
            }
            Ok(())
        },
    );
}

fn fallback_project_row(
    repo_name: &str,
    id: &str,
) -> std::io::Result<(std::process::Output, bool)> {
    let env = TestEnv::new("plug-r4-m1");
    let claude_dir = env.home.join(".claude");
    let repo = env.root.join(repo_name);
    init_git_repo(&repo);
    let (data_dir, cfg_dir, _, claude_log) = seed_fake_mise_claude(&env);
    let claude_mkt = claude_dir.join("plugins/marketplaces/mkt");
    fs::create_dir_all(claude_mkt.join(".claude-plugin"))?;
    fs::write(
        claude_dir.join("plugins/known_marketplaces.json"),
        format!(
            r#"{{"mkt":{{"source":{{"source":"path","path":"{}"}},"installLocation":"{}"}}}}"#,
            claude_mkt.display(),
            claude_mkt.display()
        ),
    )?;
    fs::write(
        claude_dir.join("settings.json"),
        json!({"enabledPlugins":{id:true}}).to_string(),
    )?;
    let claude_bin = data_dir.join("installs/aqua-anthropics-claude-code/2.1.332/claude");
    fs::write(
        &claude_bin,
        format!(
            r#"#!/bin/sh
case "$*" in
  *"--available"*) exit 21 ;;
  *"plugin list --json"*)
    printf '[{{"id":"{id}","scope":"project","projectPath":"{p}","enabled":true}},{{"id":"{id}","scope":"user","enabled":true}}]\n'
    exit 0 ;;
  *) printf '%s\n' "$*" >> '{log}'; exit 0 ;;
esac
"#,
            p = repo.display(),
            log = claude_log.display(),
        ),
    )?;
    let path = format!("{}:/usr/bin:/bin", env.bin.display());
    let out = Command::new("python3")
        .arg("-c")
        .arg(R3_CLAUDE_PTY_PY.replace("proj@mkt", id))
        .arg(env!("CARGO_BIN_EXE_macops"))
        .arg(&repo)
        .arg(&env.home)
        .arg(path)
        .arg(data_dir)
        .arg(cfg_dir)
        .args(["plugin", "ls", "--host", "claude"])
        .output()?;
    Ok((out, claude_log.exists()))
}

#[test]
fn round4_p2_13_15_codex_show_best_effort_and_missing_installed_key() {
    let env = TestEnv::new("plug-r4-cx");
    let codex_home = env.home.join(".codex");
    let side_dir = env.root.join("side-mkt");
    let plugin_dir = side_dir.join("plugins/demo");
    fs::create_dir_all(side_dir.join(".codex-plugin")).unwrap();
    fs::create_dir_all(&plugin_dir).unwrap();
    fs::write(side_dir.join(".codex-plugin/marketplace.json"), "{}").unwrap();
    fs::create_dir_all(&codex_home).unwrap();
    fs::write(
        codex_home.join("config.toml"),
        format!(
            "[marketplaces.side]\nsource = \"{}\"\n[plugins.\"demo@side\"]\nenabled = true\n",
            side_dir.display()
        ),
    )
    .unwrap();
    let mode = env.root.join("cx.mode");
    fs::write(&mode, "partial").unwrap();
    env.write_exec(
        "bin/codex",
        &format!(
            r#"#!/bin/sh
m=$(cat '{m}')
if [ "$1" = plugin ] && [ "$2" = marketplace ] && [ "$3" = list ]; then
  if [ "$m" = partial ]; then exit 21; fi
  printf '{{"marketplaces":[{{"name":"side","root":"{sd}","marketplaceSource":{{"sourceType":"local","source":"{sd}"}}}}]}}'; exit 0
fi
if [ "$1" = plugin ] && [ "$2" = list ]; then
  if [ "$m" = partial ]; then
    printf '{{"installed":[],"available":[{{"pluginId":"demo@side","marketplaceName":"side","source":{{"source":"local","path":"{pd}"}},"installed":false,"enabled":false}}]}}\n'
    exit 0
  fi
  printf '{{"available":[]}}\n'; exit 0
fi
exit 0
"#,
            m = mode.display(),
            sd = side_dir.display(),
            pd = plugin_dir.display(),
        ),
    );
    let run = |args: &[&str]| {
        env.mo()
            .env("CODEX_HOME", &codex_home)
            .args(args)
            .output()
            .unwrap()
    };

    // P2 #13: `plugin show` matches `plugin ls` when `marketplace list` fails (exit 21) and single-market query succeeds.
    let ls = run(&["plugin", "ls", "--host", "codex", "--json"]);
    let sh = run(&["plugin", "show", "demo@side", "--host", "codex", "--json"]);
    assert!(
        ls.status.success() && sh.status.success(),
        "{}\n{}",
        text(&ls),
        text(&sh)
    );
    let jsh: serde_json::Value = serde_json::from_str(&stdout(&sh)).unwrap();
    assert_eq!(jsh["installed"], false, "{jsh}");
    assert!(!sh.stderr.is_empty(), "expected stderr warning");

    // P2 #15a: `{"available":[]}` (missing `installed`) preserves configured plugin + unverified note in `market remove`.
    fs::write(&mode, "no-installed").unwrap();
    let pv_rm = run(&["market", "remove", "side", "--host", "codex", "--preview"]);
    assert!(pv_rm.status.success(), "{}", text(&pv_rm));
    assert!(
        stdout(&pv_rm).contains("demo@side") && stdout(&pv_rm).contains("could not be verified"),
        "{}",
        text(&pv_rm)
    );
}

#[test]
fn round4_p2_15_16_21_claude_non_array_sibling_cli_corrupt_settings_and_preview() {
    let env = TestEnv::new("plug-r4-cl");
    let claude_dir = env.home.join(".claude");
    let claude_mkt = claude_dir.join("plugins/marketplaces/mkt");
    let (data_dir, cfg_dir, _, _) = seed_fake_mise_claude(&env);
    fs::create_dir_all(claude_mkt.join(".claude-plugin")).unwrap();
    fs::write(
        claude_mkt.join(".claude-plugin/marketplace.json"),
        r#"{"plugins":[{"name":"good"},{"name":"other"},{"name":"proj"}]}"#,
    )
    .unwrap();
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
        r#"{"plugins":{"bad@mkt":{},"good@mkt":[{"scope":"user","version":"1.0"}],"proj@mkt":[{"scope":"project","version":"1.0"}]}}"#,
    )
    .unwrap();
    fs::write(
        claude_dir.join("settings.json"),
        r#"{"enabledPlugins":{"good@mkt":true}}"#,
    )
    .unwrap();
    let run = |args: &[&str]| {
        env.mo()
            .env("MISE_DATA_DIR", &data_dir)
            .env("MISE_CONFIG_DIR", &cfg_dir)
            .args(args)
            .output()
            .unwrap()
    };

    // P2 #15b: non-array `bad@mkt` preserves `good@mkt`; missing `projectPath` blocks `proj@mkt` from installable candidates.
    let good = run(&["plugin", "show", "good@mkt", "--host", "claude"]);
    assert!(
        good.status.success() && stdout(&good).contains("good@mkt"),
        "{}",
        text(&good)
    );
    let repo = env.root.join("repo");
    init_git_repo(&repo);
    let args_proj = [
        "--project-dir",
        repo.to_str().unwrap(),
        "plugin",
        "ls",
        "--host",
        "claude",
        "--layer",
        "project",
        "--json",
    ];
    let ls_proj = run(&args_proj);
    assert!(ls_proj.status.success(), "{}", text(&ls_proj));
    let jproj: serde_json::Value = serde_json::from_str(&stdout(&ls_proj)).unwrap();
    let has_proj = jproj
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["Plugin"] == "proj@mkt");
    assert!(
        !has_proj,
        "missing projectPath must not be installable: {jproj}"
    );

    // P2 #21: install preview mentions dependencies; upgrade preview mentions restart.
    let pv_in = run(&["plugin", "install", "other@mkt", "--preview"]);
    assert!(stdout(&pv_in).contains("dependencies"), "{}", text(&pv_in));
    let pv_up = run(&["plugin", "upgrade", "good@mkt", "--preview"]);
    assert!(stdout(&pv_up).contains("restart"), "{}", text(&pv_up));

    // P2 #16: CLI fallback (no installed_plugins.json) + corrupt `settings.json` -> disable readback exits 5.
    fs::remove_file(claude_dir.join("plugins/installed_plugins.json")).unwrap();
    let claude_bin = data_dir.join("installs/aqua-anthropics-claude-code/2.1.332/claude");
    fs::write(
        &claude_bin,
        format!(
            r#"#!/bin/sh
case "$*" in
  *"plugin list --json"*) printf '[{{"id":"good@mkt","scope":"user","enabled":true}}]\n' ;;
  *"plugin disable"*) printf '[]\n' > '{}' ;;
esac
exit 0
"#,
            claude_dir.join("settings.json").display()
        ),
    )
    .unwrap();
    let dis = run(&["plugin", "disable", "good@mkt"]);
    assert_eq!(dis.status.code(), Some(5), "{}", text(&dis));
}

fn codex_query_fixture(mode: &str) -> TestEnv {
    let env = TestEnv::new("cx-source");
    for dir in ["first", "next"] {
        env.write(&format!("home/{dir}/.codex-plugin/marketplace.json"), "{}");
        env.write(&format!("home/{dir}/plugins/demo/marker"), dir);
    }
    env.write("home/mode", mode);
    env.write(
        "home/.codex/config.toml",
        &format!(
            "[marketplaces.side]\nsource = \"{}/first\"\n",
            env.home.display()
        ),
    );
    env.write_exec("bin/codex", r#"#!/bin/sh
set -eu
cd "$HOME"
mode=$(cat mode)
root="$HOME/first"
if grep -q '/next' .codex/config.toml; then root="$HOME/next"; fi
case "$2" in
    marketplace)
        echo market >> queries
        if [ "$mode" = partial ]; then exit 21; fi
        extra=''
        if [ "$mode" = collision ]; then extra=',{"name":"side","marketplaceSource":{"sourceType":"git"}}'; fi
        printf '{"marketplaces":[{"name":"side","root":"%s","marketplaceSource":{"sourceType":"local","source":"%s"}}%s]}' "$root" "$root" "$extra"
        ;;
    list)
        echo list >> queries
        if [ -f seen ] || [ "$mode" = early ]; then
            case "$mode" in
                early|redirect) mkdir -p .codex/plugins other; ln -s "$HOME/other" .codex/plugins/cache ;;
                config-dir) mv .codex/config.toml old; mkdir .codex/config.toml ;;
                cache-file) mkdir -p .codex/plugins/cache/side; touch .codex/plugins/cache/side/demo ;;
                switch) sed 's@/first@/next@g' .codex/config.toml > temp; mv temp .codex/config.toml ;;
            esac
        fi
        touch seen
        printf '{"installed":[],"available":[{"pluginId":"demo@side","marketplaceName":"side","source":{"source":"local","path":"%s/plugins/demo"},"installed":false,"enabled":false}]}' "$root"
        ;;
    *) echo "$* $(cat "$root/plugins/demo/marker")" >> writes; exit 12 ;;
esac
"#);
    env
}

#[test]
fn codex_invalid_detail_never_queries_native_hosts() {
    let env = codex_query_fixture("stable");
    for id in ["invalid", "demo@@side", "demo@"] {
        let out = env.run(&["plugin", "show", id, "--host", "codex", "--json"]);
        assert!(!out.status.success(), "{}", text(&out));
        assert!(!env.home.join("queries").exists(), "{}", text(&out));
    }
    assert!(!env.home.join("writes").exists());
}

#[test]
fn codex_detail_rejects_local_and_git_market_name_collision() {
    let env = codex_query_fixture("collision");
    env.write(
        "home/.codex/config.toml",
        "[plugins.\"demo@side\"]\nenabled = false\n",
    );
    let show = env.run(&["plugin", "show", "demo@side", "--host", "codex", "--json"]);
    assert!(!show.status.success(), "{}", text(&show));
    assert!(
        stderr(&show).contains("not unique") && show.stdout.is_empty(),
        "{}",
        text(&show)
    );
    let list = env.run(&["plugin", "ls", "--host", "codex", "--json"]);
    assert!(
        !stdout(&list).contains("demo@side") && stderr(&list).contains("not unique"),
        "{}",
        text(&list)
    );
    let install = env.run(&["plugin", "install", "demo@side", "--host", "codex"]);
    assert_eq!(install.status.code(), Some(3), "{}", text(&install));
    assert!(!env.home.join("writes").exists());
}

#[test]
fn codex_market_fallback_reports_partial_results_for_both_entrypoints() {
    let env = codex_query_fixture("partial");
    seed_official_claude_plugins(&env, "{}", false);
    for args in [
        &["market", "ls", "--host", "codex", "--json"][..],
        &["market", "ls", "--json"],
    ] {
        let out = env.run(args);
        assert!(
            out.status.success() && stderr(&out).contains("21"),
            "{}",
            text(&out)
        );
        assert!(serde_json::from_slice::<Vec<serde_json::Value>>(&out.stdout).is_ok());
        assert!(stdout(&out).contains("side"), "{}", text(&out));
    }
    assert!(!env.home.join("writes").exists());
}

#[test]
fn codex_install_rechecks_paths_after_last_plugin_query() {
    for mode in [
        "stable",
        "early",
        "redirect",
        "cache-file",
        "config-dir",
        "switch",
    ] {
        let env = codex_query_fixture(mode);
        let out = env.run(&["plugin", "install", "demo@side", "--host", "codex"]);
        let writes = env.home.join("writes");
        if mode == "stable" {
            assert_eq!(out.status.code(), Some(12), "{}", text(&out));
            assert_eq!(
                fs::read_to_string(writes).unwrap(),
                "plugin add demo@side first\n"
            );
        } else {
            let queries = fs::read_to_string(env.home.join("queries")).unwrap();
            assert_eq!(
                queries.matches("list").count(),
                if mode == "early" { 1 } else { 2 },
                "{mode}: {}",
                text(&out)
            );
            assert_eq!(out.status.code(), Some(4), "{mode}: {}", text(&out));
            assert!(!writes.exists(), "{mode}: {}", text(&out));
        }
    }
}

const CODEX_DOCK: &str = r#"
import fcntl, os, pathlib, pty, select, struct, subprocess, sys, termios, time
mo, home, path, mode = sys.argv[1:]
m, s = pty.openpty()
fcntl.ioctl(s, termios.TIOCSWINSZ, struct.pack('HHHH', 30, 200, 0, 0))
env = dict(HOME=home, PATH=path, TERM="xterm-256color", NO_COLOR="1")
p = subprocess.Popen([mo, "plugin", "ls", "--host", "codex"], cwd=home, stdin=s, stdout=s, stderr=s, env=env)
os.close(s)
def wait_for(text):
    buf = bytearray()
    end = time.monotonic() + 8
    while text not in buf and time.monotonic() < end:
        if select.select([m], [], [], 0.1)[0]:
            buf.extend(os.read(m, 4096))
    assert text in buf, buf
    return bytes(buf)
try:
    wait_for(b"demo@side")
    os.write(m, b"\r")
    assert b"/first/plugins/demo" in wait_for(b"plugin add")
    if mode == "swap":
        cfg = pathlib.Path(home, ".codex/config.toml")
        cfg.write_text(cfg.read_text().replace("/first", "/next"))
    os.write(m, b"\x1b" if mode == "cancel" else b"\r")
    if mode != "cancel":
        sys.stdout.buffer.write(wait_for("↵ Back".encode()))
        os.write(m, b"\r")
    wait_for(b"demo@side")
    os.write(m, b"q")
    sys.exit(p.wait(timeout=3))
finally:
    if p.poll() is None:
        p.kill()
        p.wait()
    os.close(m)
"#;

#[test]
fn codex_dock_keeps_selected_source_through_enter() {
    let py = CODEX_DOCK;
    for mode in ["stable", "cancel", "swap"] {
        let env = codex_query_fixture("stable");
        let out = Command::new("python3")
            .args([
                "-c",
                py,
                env!("CARGO_BIN_EXE_macops"),
                env.home.to_str().unwrap(),
                &format!("{}:/usr/bin:/bin", env.bin.display()),
                mode,
            ])
            .output()
            .unwrap();
        assert!(out.status.success(), "{mode}: {}", text(&out));
        let log = env.home.join("writes");
        if mode == "stable" {
            assert_eq!(
                fs::read_to_string(log).unwrap(),
                "plugin add demo@side first\n"
            );
        } else {
            assert!(!log.exists(), "{mode}: {}", text(&out));
            if mode == "swap" {
                assert!(stdout(&out).contains("changed"), "{}", text(&out));
            }
        }
    }
}

#[test]
fn claude_project_plugin_uses_worktree_identity_for_all_entrypoints() {
    let env = TestEnv::new("cl-case");
    let (_, _, _, writes) = seed_fake_mise_claude(&env);
    seed_official_claude_plugins(&env, "{}", false);
    env.write(
        "home/.claude/plugins/marketplaces/fixture/.claude-plugin/marketplace.json",
        r#"{"plugins":[{"name":"demo"}]}"#,
    );
    let root = env.root.join("nested");
    let alternate = env.root.join("Nested");
    init_git_repo(&root);
    env.write(
        "nested/.claude/settings.json",
        r#"{"enabledPlugins":{"demo@fixture":true}}"#,
    );
    let same = alternate.is_dir();
    if !same {
        init_git_repo(&alternate);
        env.write("Nested/.claude/settings.json", "{}");
    }
    let row = |d: &std::path::Path| serde_json::json!({"scope":"project","projectPath":d});
    let install_records = |records: Vec<serde_json::Value>| {
        env.write(
            "home/.claude/plugins/installed_plugins.json",
            &serde_json::json!({"plugins":{"demo@fixture":records}}).to_string(),
        );
    };
    let run = |verb, args: &[&str]| {
        let mut cmd = env.mo();
        cmd.current_dir(&root)
            .args(["plugin", verb, "--layer", "project"]);
        if verb == "ls" {
            cmd.args(["--host", "claude"]);
        }
        if verb != "ls" {
            cmd.arg("demo@fixture");
        }
        cmd.args(args).output().unwrap()
    };
    install_records(vec![row(&alternate)]);
    let list = run("ls", &["--json"]);
    let show = run("show", &["--json"]);
    let st: serde_json::Value = serde_json::from_slice(&show.stdout).unwrap();
    assert_eq!(st["installed"], same, "{st}");
    assert!(
        stdout(&list).contains(if same { "Enabled" } else { "Available" }),
        "{}",
        text(&list)
    );
    if same {
        assert_eq!(run("install", &[]).status.code(), Some(4));
        assert!(run("disable", &["--preview"]).status.success());
    }
    install_records(vec![row(&alternate), row(&root)]);
    let out = run("disable", &[]);
    assert_eq!(
        out.status.code(),
        Some(if same { 3 } else { 99 }),
        "{}",
        text(&out)
    );
    assert_eq!(writes.exists(), !same);

    install_records(vec![row(&env.root.join("unresolved"))]);
    let unverified = run("show", &["--json"]);
    let st: serde_json::Value = serde_json::from_slice(&unverified.stdout).unwrap();
    assert!(st["installed"].is_null(), "{st}");
    assert_eq!(run("install", &[]).status.code(), Some(4));
    assert_eq!(writes.exists(), !same);
}

fn claude_cli_fixture(mode: &str) -> std::io::Result<TestEnv> {
    let env = TestEnv::new("cl-fallback");
    let (data, _, _, _) = seed_fake_mise_claude(&env);
    let enabled = r#"{"enabledPlugins":{"demo@fixture":true}}"#;
    seed_official_claude_plugins(&env, enabled, false);
    fs::remove_file(env.home.join(".claude/plugins/installed_plugins.json"))?;
    fs::create_dir(env.home.join("replacement"))?;
    env.write("home/mode", mode);
    for name in ["parent", "parent/sub", "new"] {
        init_git_repo(&env.home.join(name));
        env.write(&format!("home/{name}/.claude/settings.json"), enabled);
    }
    let exe = data.join("installs/aqua-anthropics-claude-code/2.1.332/claude");
    fs::write(
        exe,
        r#"#!/bin/sh
set -eu
cd "$HOME"
mode=$(cat mode)
if [ "$2" = marketplace ]; then
    echo market >> queries
    if [ -f queried-market ]; then
        case "$mode" in
            new-market) printf '{"fixture":{"installLocation":"%s/replacement"}}' "$HOME" > .claude/plugins/known_marketplaces.json ;;
            dual-repo) printf '{"fixture":{"source":{"source":"github","repo":"other/fixture"},"installLocation":"%s/.claude/plugins/marketplaces/fixture"}}' "$HOME" > .claude/plugins/known_marketplaces.json ;;
            new-records) printf '{"plugins":{"demo@fixture":[{"scope":"user"},{"scope":"user"}]}}' > .claude/plugins/installed_plugins.json ;;
            removed-records) rm .claude/plugins/installed_plugins.json ;;
        esac
    fi
    touch queried-market
    printf '[{"name":"fixture","source":"github","repo":"owner/fixture","installLocation":"%s/.claude/plugins/marketplaces/fixture"}]' "$HOME"
    exit 0
fi
if [ "$2" = list ]; then
    ts=before
    repo=owner/fixture
    if [ "$mode" = repo ]; then repo=other/fixture; fi
    if [ -f first ]; then
        case "$mode" in
            repo|ref) printf '{"fixture":{"source":{"source":"github","repo":"%s","ref":"main"},"installLocation":"%s/.claude/plugins/marketplaces/fixture"}}' "$repo" "$HOME" > .claude/plugins/known_marketplaces.json ;;
            timestamp) ts=after ;;
            parent) mv parent/sub/.git parent/sub/hidden ;;
            replace) mv parent/sub/.git parent/sub/hidden; mv new/.git parent/sub/.git ;;
            market) printf '{"fixture":{"installLocation":"%s/replacement"}}' "$HOME" > .claude/plugins/known_marketplaces.json ;;
        esac
    fi
    touch first
    echo list >> queries
    active=true
    if [ "$mode" = off ] && [ -f writes ]; then active=false; fi
    row=$(printf '{"id":"demo@fixture","scope":"user","enabled":%s,"lastUpdated":"%s"}' "$active" "$ts")
    project=$(printf '{"id":"demo@fixture","scope":"project","projectPath":"%s/parent/sub","enabled":true}' "$HOME")
    if [ "${4:-}" = "--available" ]; then printf '{"installed":[%s,%s],"available":[]}' "$row" "$project"; else printf '[%s,%s]' "$row" "$project"; fi
    exit 0
fi
echo "$*" >> writes
case "$mode" in
    empty) echo '{}' > .claude/settings.json ;;
    conflict|off) echo '{"enabledPlugins":{"demo@fixture":false}}' > .claude/settings.json ;;
    *) exit 12 ;;
esac
"#,
    )?;
    Ok(env)
}

#[test]
fn claude_last_query_cannot_change_project_or_market() {
    for mode in ["stable", "market", "parent", "replace"] {
        let env = claude_cli_fixture(mode).unwrap();
        let sub = env.home.join("parent/sub");
        let act = if mode == "market" {
            "upgrade"
        } else {
            "disable"
        };
        let out = env.run_in(
            &sub,
            &[
                "plugin",
                act,
                "demo@fixture",
                "--layer",
                "project",
                "--project-dir",
                sub.to_str().unwrap(),
            ],
        );
        let log = env.home.join("writes");
        if mode == "stable" {
            assert_eq!(out.status.code(), Some(12), "{}", text(&out));
            assert_eq!(
                fs::read_to_string(log).unwrap(),
                "plugin disable --scope project demo@fixture\n"
            );
        } else {
            assert_eq!(out.status.code(), Some(4), "{mode}: {}", text(&out));
            assert_eq!(
                fs::read_to_string(env.home.join("queries")).unwrap(),
                "list\nlist\n"
            );
            assert!(!log.exists());
        }
        assert!(
            fs::read_to_string(env.home.join("parent/.claude/settings.json"))
                .unwrap()
                .contains("true")
        );
    }
}

#[test]
fn claude_cli_state_matches_detail_and_list_when_settings_clear_or_conflict() {
    for mode in ["off", "empty", "conflict"] {
        let env = claude_cli_fixture(mode).unwrap();
        let out = env.run(&["plugin", "disable", "demo@fixture"]);
        let show = env.run(&["plugin", "show", "demo@fixture", "--json"]);
        let list = env.run(&[
            "plugin", "ls", "--host", "claude", "--layer", "user", "--json",
        ]);
        let st: serde_json::Value = serde_json::from_slice(&show.stdout).unwrap();
        assert_eq!(
            fs::read_to_string(env.home.join("writes")).unwrap(),
            "plugin disable --scope user demo@fixture\n"
        );
        if mode == "conflict" {
            assert_eq!(out.status.code(), Some(5), "{}", text(&out));
            assert!(st["enabled"].is_null(), "{st}");
            assert!(
                !list.status.success() && !stderr(&list).is_empty(),
                "{}",
                text(&list)
            );
        } else {
            assert_eq!(out.status.code(), Some(0), "{mode}: {}", text(&out));
            let enabled = mode == "empty";
            assert_eq!(st["enabled"], enabled, "{st}");
            assert!(
                stdout(&list).contains(if enabled { "Enabled" } else { "Disabled" }),
                "{}",
                text(&list)
            );
            for expected in if enabled {
                ["no change observed", "installed · enabled", "enabled yes"]
            } else {
                ["change observed", "installed · disabled", "enabled no"]
            } {
                assert!(stdout(&out).contains(expected), "{mode}: {}", text(&out));
            }
        }
    }
}

#[test]
fn claude_market_fallback_rechecks_native_files_changed_during_query() {
    for mode in ["stable", "new-market", "new-records", "removed-records"] {
        let env = claude_cli_fixture(mode).unwrap();
        fs::remove_file(env.home.join(".claude/plugins/known_marketplaces.json")).unwrap();
        if mode == "removed-records" {
            env.write(
                "home/.claude/plugins/installed_plugins.json",
                r#"{"plugins":{"demo@fixture":[{"scope":"user"}]}}"#,
            );
        }
        let out = env.run(&["plugin", "upgrade", "demo@fixture"]);
        let writes = env.home.join("writes");
        if mode == "stable" {
            assert_eq!(out.status.code(), Some(12), "{}", text(&out));
            assert_eq!(
                fs::read_to_string(writes).unwrap(),
                "plugin update --scope user demo@fixture\n"
            );
        } else {
            assert_eq!(out.status.code(), Some(4), "{mode}: {}", text(&out));
            let queries = if mode == "removed-records" {
                "market\nmarket\n"
            } else {
                "list\nmarket\nlist\nmarket\n"
            };
            assert_eq!(
                fs::read_to_string(env.home.join("queries")).unwrap(),
                queries
            );
            assert!(!writes.exists());
        }
    }
}

#[test]
fn claude_market_identity_includes_source_and_ignores_plugin_timestamp() -> std::io::Result<()> {
    for mode in ["timestamp", "repo", "ref", "dual-repo"] {
        let env = claude_cli_fixture(mode)?;
        let market = env.home.join(".claude/plugins/known_marketplaces.json");
        if mode == "dual-repo" {
            fs::remove_file(&market)?;
        } else if mode == "repo" {
            let text = fs::read_to_string(&market)?;
            fs::write(
                &market,
                text.replace(r#""owner/fixture""#, r#""owner/fixture","ref":"main""#),
            )?;
        }
        let out = env.run(&["plugin", "upgrade", "demo@fixture"]);
        let log = env.home.join("writes");
        if mode == "timestamp" {
            assert_eq!(out.status.code(), Some(12), "{}", text(&out));
            assert_eq!(
                fs::read_to_string(log)?,
                "plugin update --scope user demo@fixture\n"
            );
        } else {
            assert_eq!(out.status.code(), Some(4), "{mode}: {}", text(&out));
            assert!(!log.exists());
            assert!(fs::read_to_string(market)?.contains(if mode == "ref" {
                "main"
            } else {
                "other/fixture"
            }));
        }
    }
    Ok(())
}

#[path = "common/property.rs"]
pub mod property;
use property::{Rng, check_prop};
use serde_json::{Value, json};

fn plugin_json(out: &std::process::Output) -> Result<Value, String> {
    if !out.status.success() {
        return Err(text(out));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("{e}: {}", text(out)))
}

fn plugin_dispatch(
    out: &std::process::Output,
    log: &std::path::Path,
    code: i32,
    expected: Option<&str>,
) -> Result<(), String> {
    let writes = fs::read_to_string(log).ok();
    if out.status.code() != Some(code) || writes.as_deref() != expected {
        return Err(format!(
            "expected {code} {expected:?}, got {writes:?}: {}",
            text(out)
        ));
    }
    Ok(())
}

const CODEX_INVENTORY: &str = r#"#!/bin/sh
set -eu
cd "$HOME"
case "$2" in
  marketplace) echo m >> queries; [ ! -f fail ] || exit 21; cat markets ;;
  list) echo p >> queries; cat plugins ;;
  *) echo "$*" >> writes; exit 12 ;;
esac
"#;

fn codex_markets(name: &str, root: &std::path::Path, peers: &[usize], reverse: bool) -> Vec<Value> {
    let local = json!({"name":name, "root":root, "marketplaceSource":{"sourceType":"local"}});
    let mut markets = vec![local.clone()];
    for (i, kind) in peers.iter().enumerate() {
        markets.push(match kind {
            0 => json!({"name":format!("{name}-{i}"), "marketplaceSource":{"sourceType":"git"}}),
            1 => json!({"name":name,"marketplaceSource":{"sourceType":"git"}}),
            2 => local.clone(),
            _ => json!({}),
        });
    }
    if reverse {
        markets.reverse();
    }
    markets
}

#[test]
fn prop_codex_market_evidence_precedes_local_filter_and_writes() {
    let mut scenarios = (0..8).cycle();
    check_prop(
        "Codex read visibility and write authority",
        0xc0de,
        16,
        |r: &mut Rng| {
            let case = scenarios.next().unwrap_or_default();
            let mut peers = vec![0; r.range(4)];
            if case > 1 {
                peers.push(1 + r.range(2));
            }
            if case > 4 {
                peers.insert(r.range(peers.len() + 1), 3);
            }
            ((r.range(1024), r.bool()), (case == 1, peers))
        },
        |((n, installed), (partial, peers))| {
            let env = TestEnv::new("cx-mkt-prop");
            let root = env.home.join("checkout");
            let name = format!("m{n}");
            let id = format!("demo_{n}@{name}");
            env.write("home/checkout/.codex-plugin/marketplace.json", "{}");
            env.write(
                "home/.codex/config.toml",
                &format!(
                    "[marketplaces.{name}]\nsource='{}'\n[plugins.'{id}']\nenabled=true\n",
                    root.display()
                ),
            );
            let markets = codex_markets(&name, &root, peers, n % 2 == 0);
            let row = json!({"pluginId":id, "marketplaceName":name,
                "source":{"source":"local","path":root}, "enabled":false,"installed":installed});
            let state = if *installed {
                json!({"installed":[row]})
            } else {
                json!({"installed":[], "available":[row]})
            };
            env.write("home/markets", &json!({"marketplaces":markets}).to_string());
            env.write("home/plugins", &state.to_string());
            if *partial {
                env.write("home/fail", "");
            }
            env.write_exec("bin/codex", CODEX_INVENTORY);
            let show = |key: &str| env.run(&["plugin", "show", key, "--host", "codex", "--json"]);
            let invalid = show(&format!("{id}@{n}"));
            if invalid.status.success() || env.home.join("queries").exists() {
                return Err(format!("invalid ID started a lookup: {}", text(&invalid)));
            }
            let conflict = peers.iter().any(|kind| matches!(kind, 1 | 2));
            let malformed = peers.contains(&3);
            let fallback = *partial;
            let out = show(&id);
            if conflict {
                if out.status.success()
                    || !out.stdout.is_empty()
                    || !stderr(&out).contains("not unique")
                {
                    return Err(format!("masked collision: {}", text(&out)));
                }
            } else {
                let doc = plugin_json(&out)?;
                if doc["id"] != id || doc["installed"] != *installed || doc["source"] != json!(root)
                {
                    return Err(format!("wrong source or stale state: {doc}"));
                }
            }
            if ((malformed || fallback) && stderr(&out).is_empty())
                || env.home.join("writes").exists()
            {
                return Err(format!("partial or read-only detail: {}", text(&out)));
            }
            let (action, verb) = if *installed {
                ("uninstall", "remove")
            } else {
                ("install", "add")
            };
            let out = env.run(&["plugin", action, &id, "--host", "codex"]);
            let code = if malformed || fallback {
                4
            } else if conflict {
                3
            } else {
                12
            };
            let expected = (code == 12).then(|| format!("plugin {verb} {id}\n"));
            plugin_dispatch(&out, &env.home.join("writes"), code, expected.as_deref())
        },
    );
}

fn claude_worktree() -> Result<(TestEnv, PathBuf, PathBuf), String> {
    let env = TestEnv::new("cl-scope-prop");
    let (_, _, _, log) = seed_fake_mise_claude(&env);
    seed_official_claude_plugins(&env, "{}", false);
    env.write("work/.git/HEAD", "ref: refs/heads/main\n");
    env.write("work/.git/objects/marker", "");
    env.write("work/.git/refs/marker", "");
    let alias = env.root.join("same-work");
    std::os::unix::fs::symlink(&env.work, &alias).map_err(|e| e.to_string())?;
    Ok((env, log, alias))
}

fn write_layers(
    env: &TestEnv,
    local: bool,
    records: &Value,
    candidates: &[Value],
    settings: Value,
    opposite: Value,
) {
    env.write(
        "home/.claude/plugins/installed_plugins.json",
        &json!({"plugins":records}).to_string(),
    );
    env.write(
        "home/.claude/plugins/marketplaces/fixture/.claude-plugin/marketplace.json",
        &json!({"plugins":candidates}).to_string(),
    );
    let settings = if local {
        [opposite, settings]
    } else {
        [settings, opposite]
    };
    for (file, data) in ["settings.json", "settings.local.json"]
        .into_iter()
        .zip(settings)
    {
        let file = format!("work/.claude/{file}");
        env.write(&file, &json!({"enabledPlugins":data}).to_string());
    }
}

#[test]
fn prop_claude_layer_inventory_and_authority() {
    let mut scenarios = (0..6).cycle();
    check_prop(
        "Claude project identity, layer and candidate set",
        0xc1a0,
        12,
        |r| {
            let states: Vec<_> = (0..r.range(7)).map(|_| r.bool()).collect();
            (
                (r.bool(), scenarios.next().unwrap_or_default()),
                (r.bool(), states),
            )
        },
        |((local, kind), (on, peers))| {
            let (env, log, alias) = claude_worktree()?;
            let (layer, other) = if *local {
                ("local", "project")
            } else {
                ("project", "local")
            };
            let mut records = json!({});
            let mut settings = json!({});
            let mut opposite = json!({});
            let mut candidates = Vec::new();
            let mut expected = Vec::new();
            let values = [*on, !*on].into_iter().chain(peers.iter().copied());
            for (i, enabled) in values.enumerate() {
                let leaf = format!("p{i}");
                let key = format!("{leaf}@fixture");
                let mut rows = vec![
                    json!({"scope":layer,"projectPath":env.home}),
                    json!({"scope":other,"projectPath":env.work}),
                    json!({"scope":"user"}),
                ];
                let selected = json!({"scope":layer,"projectPath":alias});
                let status = if enabled { "Enabled" } else { "Disabled" };
                settings[&key] = json!(enabled);
                opposite[&key] = json!(!enabled);
                candidates.extend(vec![json!({"name": leaf}); 2]);
                let mut include = |st: &str| {
                    expected.push(json!({"Plugin":key,"Scope":layer,"Status":st,"Host":"claude"}));
                };
                match if i == 0 { *kind } else { 0 } {
                    1 => rows.push(json!({"scope":"usre"})),
                    2 => rows.push(json!({"scope":layer})),
                    3 => {
                        rows.push(selected);
                        settings[&key] = json!("false");
                    }
                    4 => {
                        rows.extend([selected, json!({"scope":layer,"projectPath":env.work})]);
                        include(status);
                        include(status);
                    }
                    5 => include("Available"),
                    _ => {
                        rows.push(selected);
                        include(status);
                    }
                }
                records[&key] = json!(rows);
            }
            candidates.push(json!({"name":format!("unknown{}",peers.len())}));
            records[format!("broken{}@fixture", peers.len())] = json!({"scope":layer});
            records[format!("unknown{}@fixture", peers.len())] = json!([{"version":"2"}]);
            write_layers(&env, *local, &records, &candidates, settings, opposite);
            let list = env.run(&[
                "plugin", "ls", "--host", "claude", "--layer", layer, "--json",
            ]);
            expected.sort_by_key(|p| p["Status"] == "Available");
            if plugin_json(&list)? != json!(expected) {
                return Err(format!("expected {expected:?}, got {}", text(&list)));
            }
            let id = "p0@fixture";
            let show = env.run(&["plugin", "show", id, "--layer", layer, "--json"]);
            let doc = plugin_json(&show)?;
            let (state, action, code) = match kind {
                0 => (json!(on), if *on { "disable" } else { "enable" }, 99),
                4 => (Value::Null, "uninstall", 3),
                5 => (json!(false), "install", 99),
                _ => (Value::Null, "install", 4),
            };
            if doc["enabled"] != state || log.exists() {
                return Err(format!("expected {state}, got {doc}"));
            }
            let out = env.run(&["plugin", action, id, "--layer", layer]);
            let expected = (code == 99).then(|| format!("plugin {action} --scope {layer} {id}\n"));
            plugin_dispatch(&out, &log, code, expected.as_deref())
        },
    );
}

#[test]
fn prop_codex_dock_pins_both_market_and_plugin() {
    let mut modes = 0..8;
    check_prop(
        "Codex focus survives only unchanged source or cancellation",
        0xc0d8,
        8,
        |r| {
            let mode = modes.next().unwrap_or_default();
            (
                (r.range(500), mode & 1 != 0),
                (mode & 2 != 0, mode >= 4 && r.bool()),
            )
        },
        |((n, market_changed), (plugin_changed, cancel))| {
            let env = codex_query_fixture("stable");
            let first = env.home.join("first");
            let next = env.home.join(format!("next-{n}"));
            let replacement = next.join("plugins/demo");
            fs::create_dir_all(&replacement).map_err(|e| e.to_string())?;
            let original = first.join("plugins/demo");
            for (key, market, source) in [
                ("first", &first, &original),
                (
                    "next",
                    if *market_changed { &next } else { &first },
                    if *plugin_changed {
                        &replacement
                    } else {
                        &original
                    },
                ),
            ] {
                let m =
                    json!({"name":"side","root":market,"marketplaceSource":{"sourceType":"local"}});
                let p = json!({"pluginId":"demo@side","marketplaceName":"side","installed":false,
                    "enabled":false,"source":{"source":"local","path":source}});
                env.write(
                    &format!("home/{key}.market"),
                    &json!({"marketplaces":[m]}).to_string(),
                );
                env.write(
                    &format!("home/{key}.list"),
                    &json!({"installed":[],"available":[p]}).to_string(),
                );
            }
            env.write_exec(
                "bin/codex",
                r#"#!/bin/sh
set -eu
cd "$HOME"
key=first
if grep -q '/next' .codex/config.toml; then key=next; fi
case "$2" in
  marketplace) cat "$key.market" ;;
  list) cat "$key.list" ;;
  *) echo "$*" >> writes; exit 12 ;;
esac
"#,
            );
            let mode = if *cancel { "cancel" } else { "swap" };
            let out = Command::new("python3")
                .args(["-c", CODEX_DOCK, env!("CARGO_BIN_EXE_macops")])
                .arg(&env.home)
                .args([&format!("{}:/usr/bin:/bin", env.bin.display()), mode])
                .output()
                .map_err(|e| e.to_string())?;
            let authorized = !cancel && !market_changed && !plugin_changed;
            let expected = authorized.then_some("plugin add demo@side\n");
            plugin_dispatch(&out, &env.home.join("writes"), 0, expected)
        },
    );
}

#[test]
fn prop_claude_cli_settings_and_market_identity() {
    let mut cases = (0..6).cycle();
    check_prop(
        "Claude final market query and enabled state",
        0xc1a1,
        12,
        |r| {
            (
                (r.range(99), r.bool()),
                (cases.next().unwrap_or_default(), r.bool()),
            )
        },
        |((n, initial), (kind, current))| {
            let env = TestEnv::new("cl-query-prop");
            let (data, _, _, _) = seed_fake_mise_claude(&env);
            let id = format!("p{n}@fixture");
            let settings = |v: Value| json!({"enabledPlugins":{&id:v}});
            seed_official_claude_plugins(&env, &settings(json!(initial)).to_string(), false);
            fs::remove_file(env.home.join(".claude/plugins/installed_plugins.json"))
                .map_err(|e| e.to_string())?;
            let plugin = |enabled: bool| json!([{"scope":"user","id":id,"enabled":enabled}]);
            env.write("home/before", &plugin(*initial).to_string());
            env.write("home/after", &plugin(*current).to_string());
            let after = match kind {
                1 => json!({}),
                2 => settings(json!(!current)),
                3 => settings(json!("false")),
                _ => settings(json!(current)),
            };
            env.write("home/settings", &after.to_string());
            let moved = matches!(*kind, 4 | 5);
            if moved {
                let path = env.home.join(".claude/plugins/marketplaces/fixture");
                let mut src = json!({"source":"github","repo":"owner/fixture"});
                src[if *kind == 4 { "repo" } else { "ref" }] = json!(format!("other/v{n}"));
                let next = json!({"fixture":{"source":src,"installLocation":path}});
                env.write("home/new-market", &next.to_string());
            }
            let exe = data.join("installs/aqua-anthropics-claude-code/2.1.332/claude");
            fs::write(exe,r#"#!/bin/sh
set -eu
cd "$HOME"
if [ "$2" = list ]; then
  if [ -f seen ] && [ -f new-market ]; then cp new-market .claude/plugins/known_marketplaces.json; fi
  touch seen
  if [ -f writes ]; then cat after; else cat before; fi
else
  echo "$*" >> writes
  cp settings .claude/settings.json
fi
"#).map_err(|e| e.to_string())?;
            let verb = if *initial { "disable" } else { "enable" };
            let out = env.run(&["plugin", verb, &id]);
            let conflict = matches!(*kind, 2 | 3);
            let code = if moved {
                4
            } else if conflict {
                5
            } else {
                0
            };
            let expected = (!moved).then(|| format!("plugin {verb} --scope user {id}\n"));
            let shown = env.run(&["plugin", "show", &id, "--json"]);
            let state = if moved {
                json!(initial)
            } else if conflict {
                Value::Null
            } else {
                json!(current)
            };
            if plugin_json(&shown)?["enabled"] != state {
                return Err(format!("expected {state}, got {}", text(&shown)));
            }
            plugin_dispatch(&out, &env.home.join("writes"), code, expected.as_deref())
        },
    );
}

const CODEX_LAST_QUERY: &str = r#"#!/bin/sh
set -eu
cd "$HOME"
if [ -f trigger ] && [ "$2" = "$(cat trigger)" ]; then
    if [ -f seen ]; then
        target=$(cat path)
        mv "$target" before
        if [ -f link ]; then ln -s "$HOME/other" "$target"; else touch "$target"; fi
        mv trigger changed
    fi
    touch seen
fi
case "$2 $3" in
  "marketplace list") if [ -f writes ]; then exit 21; fi; cat markets ;;
  "list "*) cat rows ;;
  *) echo "$*" >> writes; if [ "$3" = remove ]; then exit 0; fi; exit 12 ;;
esac
"#;

#[test]
fn prop_codex_last_query_and_partial_readback() {
    let mut modes = (0..5).cycle();
    check_prop(
        "Codex final path type check precedes one write and strict readback",
        0xc0d9,
        10,
        |r| {
            (
                (r.range(2048), r.bool()),
                (modes.next().unwrap_or_default(), r.bool()),
            )
        },
        |((n, first), (mode, link))| {
            let env = TestEnv::new("cx-check-prop");
            let id = format!("p{n}@side");
            let source = env.home.join(format!("market-{n}"));
            let cache = env.home.join(format!(".codex/plugins/cache/side/p{n}"));
            let register = *mode < 2;
            let remove = *mode == 4;
            let path = if register { &source } else { &cache };
            fs::create_dir_all(path).map_err(|e| e.to_string())?;
            env.write("home/other/marker", "unchanged");
            env.write("home/side/.codex-plugin/marketplace.json", "{}");
            let side = env.home.join("side");
            env.write(
                "home/.codex/config.toml",
                &format!("[marketplaces.side]\nsource='{}'", side.display()),
            );
            let row = json!({"pluginId":id, "marketplaceName":"side", "installed":false,
                "enabled":false,"source":{"source":"local","path":side}});
            env.write(
                "home/rows",
                &json!({"installed":[],"available":[row]}).to_string(),
            );
            let market =
                json!({"name":"side","root":side,"marketplaceSource":{"sourceType":"local"}});
            let git =
                json!({"name":"old","marketplaceSource":{"sourceType":"git","source":"owner/old"}});
            env.write(
                "home/markets",
                &json!({"marketplaces":[market,git]}).to_string(),
            );
            env.write("home/path", path.to_str().unwrap());
            let drift = matches!(*mode, 1 | 3);
            if drift {
                env.write(
                    "home/trigger",
                    if register { "marketplace" } else { "list" },
                );
            }
            if *first {
                env.write("home/seen", "");
            }
            if *link {
                env.write("home/link", "");
            }
            env.write_exec("bin/codex", CODEX_LAST_QUERY);
            let (out, expected) = if register {
                (
                    env.run(&["market", "add", source.to_str().unwrap(), "--host", "codex"]),
                    format!("plugin marketplace add {}\n", source.display()),
                )
            } else if remove {
                (
                    env.run(&["market", "remove", "old", "--host", "codex"]),
                    "plugin marketplace remove old\n".into(),
                )
            } else {
                (
                    env.run(&["plugin", "install", &id, "--host", "codex"]),
                    format!("plugin add {id}\n"),
                )
            };
            if env.home.join("changed").exists() != drift
                || fs::read_to_string(env.home.join("other/marker"))
                    .as_deref()
                    .ok()
                    != Some("unchanged")
            {
                return Err(format!(
                    "missed trigger or affected neighbor: {}",
                    text(&out)
                ));
            }
            let code = if drift {
                4
            } else if remove {
                5
            } else {
                12
            };
            plugin_dispatch(
                &out,
                &env.home.join("writes"),
                code,
                (!drift).then_some(&expected),
            )
        },
    );
}

#[test]
fn prop_claude_detail_keeps_original_settings_after_fallback() {
    property::check_prop(
        "fallback settings identity",
        1015,
        6,
        |r| (r.bool(), r.range(50)),
        |(moved, id)| {
            let env = claude_cli_fixture(if *moved { "parent" } else { "stable" }).unwrap();
            env.write("home/first", "");
            env.write(
                "home/parent/.claude/settings.json",
                r#"{"enabledPlugins":{"demo@fixture":false}}"#,
            );
            let project = env.home.join("parent/sub");
            let nested = project.join(format!("folder-{id}"));
            fs::create_dir_all(&nested).unwrap();
            let out = env.run_in(
                &nested,
                &[
                    "plugin",
                    "show",
                    "demo@fixture",
                    "--layer",
                    "project",
                    "--json",
                ],
            );
            let row: serde_json::Value =
                serde_json::from_slice(&out.stdout).map_err(|_| text(&out))?;
            if !out.status.success()
                || row["enabled"] != true
                || row["settings"] != project.join(".claude/settings.json").to_str().unwrap()
                || env.home.join("writes").exists()
                || project.join("hidden").exists() != *moved
            {
                return Err(text(&out));
            }
            Ok(())
        },
    );
}

#[test]
fn prop_market_preview_tracks_removed_environment_and_native_action() {
    check_prop(
        "preview removed variables",
        1019,
        8,
        |r| (r.range(32), r.range(10000)),
        |(mask, n)| {
            let env = TestEnv::new("market-env");
            env.write("home/.codex/config.toml", "");
            let keys = [
                "GIT_DIR",
                "GIT_COMMON_DIR",
                "GIT_WORK_TREE",
                "GIT_INDEX_FILE",
                "GIT_PREFIX",
            ];
            let name = format!("repo{n}");
            env.write("home/markets", &json!({"marketplaces":[{"name":name,"marketplaceSource":{"sourceType":"git","source":"owner/old"}}]}).to_string());
            env.write("home/rows", r#"{"installed":[],"available":[]}"#);
            env.write_exec(
                "bin/codex",
                &CODEX_LAST_QUERY.replace(
                    "echo \"$*\" >> writes",
                    "env > observed; echo \"$*\" >> writes",
                ),
            );
            let run = |lang: Option<&str>| {
                let mut cmd = env.mo();
                for (i, k) in keys.iter().enumerate() {
                    if mask & (1 << i) != 0 {
                        cmd.env(k, "fixture");
                    }
                }
                cmd.args(["market", "remove", &name, "--host", "codex"]);
                if let Some(lang) = lang {
                    cmd.args(["--lang", lang, "--json"]);
                }
                cmd.output().unwrap()
            };
            let en = plugin_json(&run(Some("en")))?;
            let zh = plugin_json(&run(Some("zh")))?;
            let diff = &en["env_diff"];
            if en["action"].as_str().is_none()
                || en["action"] != zh["action"]
                || zh["env_diff"] != *diff
                || env.home.join("writes").exists()
                || keys
                    .iter()
                    .enumerate()
                    .any(|(i, k)| diff.get(*k) != (mask & (1 << i) != 0).then_some(&Value::Null))
            {
                return Err(format!("{en}, {zh}"));
            }
            let out = run(None);
            let actual = fs::read_to_string(env.home.join("observed")).map_err(|_| text(&out))?;
            if keys.iter().any(|k| actual.contains(&format!("{k}="))) {
                return Err(actual);
            }
            plugin_dispatch(
                &out,
                &env.home.join("writes"),
                5,
                Some(&format!("plugin marketplace remove {name}\n")),
            )
        },
    );
}

#[test]
fn prop_partial_host_list_keeps_local_codex_rows_and_diagnostics() {
    check_prop(
        "local and aggregate hosts",
        1020,
        8,
        |r| (r.range(2048), r.bool()),
        |(n, enabled)| {
            let env = TestEnv::new("agg");
            let id = format!("demo{n}@fixture");
            env.write(
                "home/.codex/config.toml",
                &format!("[plugins.'{id}']\nenabled={enabled}\n"),
            );
            env.write(
                &format!("home/.codex/plugins/cache/fixture/demo{n}/1.0.0/plugin.json"),
                "{}",
            );
            env.write(
                "home/.claude/plugins/installed_plugins.json",
                &format!("{{broken{n}"),
            );
            let one = env.run(&["plugin", "list", "--host", "codex", "--json"]);
            let all = env.run(&["plugin", "list", "--json"]);
            if !plugin_json(&one)?.to_string().contains(&id)
                || !plugin_json(&all)?.to_string().contains(&id)
                || all.stderr.is_empty()
            {
                return Err(format!("host: {}, all: {}", text(&one), text(&all)));
            }
            Ok(())
        },
    );
}

#[test]
fn prop_claude_market_scratch_lives_through_each_native_command() {
    check_prop(
        "market working directory",
        1021,
        5,
        |r| (r.range(1000), r.range(3)),
        |(n, repeats)| {
            let env = TestEnv::new("live-scratch");
            let name = format!("fresh{n}");
            let root = env.root.join(format!("market copy {n}"));
            fs::create_dir_all(root.join(".claude-plugin")).unwrap();
            env.write(
                "home/.claude/plugins/installed_plugins.json",
                r#"{"plugins":{}}"#,
            );
            env.write("home/.claude/plugins/known_marketplaces.json", "{}");
            env.write(
                "home/registered",
                &json!({&name:{"source":{"source":"path","path":root},"installLocation":root}})
                    .to_string(),
            );
            let (data, cfg, _, _) = seed_fake_mise_claude(&env);
            fs::write(
                data.join("installs/aqua-anthropics-claude-code/2.1.332/claude"),
                r#"#!/bin/sh
set -eu
test -d "$PWD"
pwd -P >> "$HOME/commands"
km="$HOME/.claude/plugins/known_marketplaces.json"
case "$*" in
    *"marketplace add"*) cat "$HOME/registered" > "$km";;
    *"marketplace remove"*) echo '{}' > "$km";;
esac
"#,
            )
            .unwrap();
            let run = |verb: &str, target: &str, preview: bool| {
                let mut cmd = env.mo();
                cmd.env("MISE_DATA_DIR", &data)
                    .env("MISE_CONFIG_DIR", &cfg)
                    .args(["market", verb, target, "--host", "claude"]);
                if preview {
                    cmd.arg("--preview");
                }
                cmd.output().unwrap()
            };
            let log = env.home.join("commands");
            let commands = std::iter::once(("add", root.to_str().unwrap()))
                .chain(std::iter::repeat_n(("refresh", name.as_str()), repeats + 1))
                .chain([("remove", name.as_str())]);
            for (i, (verb, target)) in commands.enumerate() {
                for preview in [true, false] {
                    let out = run(verb, target, preview);
                    let actual = fs::read_to_string(&log).unwrap_or_default();
                    if !out.status.success() || actual.lines().count() != i + usize::from(!preview)
                    {
                        return Err(format!("{} {actual}", text(&out)));
                    }
                }
            }
            Ok(())
        },
    );
}

#[test]
fn prop_codex_incomplete_market_keeps_configured_impact_and_valid_peer() {
    let mut modes = (0..4).cycle();
    check_prop(
        "Codex incomplete market",
        0x7212,
        8,
        |r| (r.range(10000), (r.bool(), modes.next().unwrap())),
        |(n, (reverse, mode))| {
            let env = TestEnv::new("cx-partial");
            let name = format!("broken{n}");
            let id = format!("entry{n}@{name}");
            let root = env.home.join("catalog");
            env.write("home/catalog/.codex-plugin/marketplace.json", "{}");
            env.write(
                "home/.codex/config.toml",
                &format!(
                    "[marketplaces.{name}]\nsource='{}'\n[plugins.'{id}']\nenabled=true\n",
                    root.display()
                ),
            );
            for args in [
                ["plugin", "uninstall", &id, "--host", "codex"],
                ["market", "remove", &name, "--host", "codex"],
            ] {
                let miss = env.run(&args);
                if miss.status.code() != Some(6) {
                    return Err(text(&miss));
                }
            }
            let market = |m: &str| {
                json!({"name":m, "root":root,
                "marketplaceSource":{"sourceType":"local","source":root}})
            };
            let mut markets = [market(&name), market("peer")];
            if *reverse {
                markets.reverse();
            }
            env.write("home/markets", &json!({"marketplaces":markets}).to_string());
            let peer = json!({"pluginId":"good@peer","marketplaceName":"peer","installed":true,
                "enabled":true,"source":{"source":"local","path":root}});
            env.write("home/peer", &json!({"installed":[peer]}).to_string());
            if *mode != 0 {
                env.write(
                    "home/partial",
                    ["", "{}", r#"{"installed":"oops"}"#, r#"{"available":[]}"#][*mode],
                );
            }
            env.write_exec(
                "bin/codex",
                r#"#!/bin/sh
cd "$HOME"
case "$2:$4" in
    marketplace:*) cat markets ;;
    list:peer) cat peer ;;
    list:*) [ -f partial ] && cat partial || exit 21 ;;
    *) echo "$*" >> writes; exit 12 ;;
esac
"#,
            );
            let list = env.run(&["plugin", "ls", "--host", "codex", "--json"]);
            let pv = env.run(&["market", "remove", &name, "--host", "codex", "--json"]);
            let doc = plugin_json(&pv)?;
            let impact = doc["impact"].as_str().unwrap_or_default();
            if !plugin_json(&list)?.to_string().contains("good@peer")
                || list.stderr.is_empty()
                || !impact.contains(&id)
                || !impact.contains("could not be verified")
                || env.home.join("writes").exists()
            {
                return Err(format!("{} {doc}", text(&list)));
            }
            Ok(())
        },
    );
}
