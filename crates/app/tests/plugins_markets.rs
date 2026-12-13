mod common;
use common::{TestEnv, install_step6_plugin, stderr, stdout, text};
use std::{fmt::Write as _, fs, process::Command};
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

#[test]
fn unsupported_plugin_hosts_and_invalid_ids_refuse_before_dispatch() {
    let env = TestEnv::new("plug-refuse");
    let log = env.root.join("plugin.log");
    for tool in ["codex", "mise"] {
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
            "codex",
        ][..],
        &[
            "plugin",
            "install",
            "demo@fixture",
            "--manager",
            "codex-plugin",
        ][..],
        &["plugin", "install", "demo@fixture", "--host", "cursor"][..],
        &["plugin", "install", "bad-id-no-at", "--host", "codex"][..],
        &["plugin", "install", "..@fixture", "--host", "codex"][..],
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
fn codex_plugin_reads_ignore_mise_templates_and_show_configured_versions() {
    let env = TestEnv::new("plug-codex");
    env.write(
        "xdg/config/mise/config.toml",
        r#"[tools]
"http:kimi" = { version = "2.8.1", url = "https://example.invalid/{{ version }}/kimi.tar.gz" }
"#,
    );
    env.write_exec(
        "bin/mise",
        "#!/bin/sh\necho query >> \"$HOME/mise.log\"; exit 99",
    );
    let run_mo = |args: &[&str]| env.run(args);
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

    assert!(!env.home.join("mise.log").exists());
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
fn native_codex_plugin_and_marketplace_lifecycle() {
    let env = TestEnv::new("plug-native");
    let codex_home = env.home.join(".codex");
    let market_dir = env.root.join("local-market");
    let demo_dir = market_dir.join("plugins/demo");
    env.write(
        "local-market/.codex-plugin/marketplace.json",
        r#"{"name":"fixture","plugins":[{"name":"demo"}]}"#,
    );
    fs::create_dir_all(&demo_dir).unwrap();
    env.write(
        "home/.codex/config.toml",
        &format!(
            "[marketplaces.fixture]\nsource = '{0}'\n",
            market_dir.display()
        ),
    );
    let market = json!({"name":"fixture","root":market_dir,"marketplaceSource":{"sourceType":"local","source":market_dir}});
    env.write(
        "home/.codex/plugins/markets.json",
        &json!({"marketplaces":[market]}).to_string(),
    );
    let plugin = |installed: bool| json!({"pluginId":"demo@fixture","marketplaceName":"fixture","source":{"source":"local","path":demo_dir},"installed":installed,"enabled":installed});
    env.write(
        "home/.codex/plugins/before.json",
        &json!({"installed":[],"available":[plugin(false)]}).to_string(),
    );
    env.write(
        "home/.codex/plugins/after.json",
        &json!({"installed":[plugin(true)],"available":[]}).to_string(),
    );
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
    assert!(
        stdout(&install).contains("· change observed ·")
            && !stdout(&install).contains("no change observed"),
        "{}",
        text(&install)
    );
    let log = fs::read_to_string(codex_home.join("plugins/native.log")).unwrap();
    assert_eq!(log.lines().next(), codex_home.to_str());
    assert_eq!(
        log.lines().skip(2).collect::<Vec<_>>(),
        ["plugin", "add", "demo@fixture"]
    );
    assert!(
        log.contains("demo@fixture") && log.lines().filter(|l| *l == "add").count() == 1,
        "must dispatch add exactly once:\n{log}"
    );

    // Codex marketplace list returns fixture cleanly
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

    // Missing native inventory must remain visible with local fallback.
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
        "missing Codex query must warn on stderr"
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
import fcntl, os, pty, select, subprocess, sys, termios, time
mo, codex_home, home, path, plugin = sys.argv[1:]
m, s = pty.openpty()
env = {"HOME": home, "PATH": path, "CODEX_HOME": codex_home, "TERM": "xterm-256color", "NO_COLOR": "1"}
p = subprocess.Popen([mo, "plugin", "show", plugin, "--host", "codex"], stdin=s, stdout=s, stderr=s, start_new_session=True, preexec_fn=lambda: fcntl.ioctl(0, termios.TIOCSCTTY, 0), env=env)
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
fn codex_strict_readback_and_partial_market_diagnostics() {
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
p = subprocess.Popen([mo, "plugin", "ls", "--host", "codex"], cwd=home, stdin=s, stdout=s, stderr=s, start_new_session=True, preexec_fn=lambda: fcntl.ioctl(0, termios.TIOCSCTTY, 0), env=env)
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
    end = time.monotonic() + 3
    while p.poll() is None and time.monotonic() < end:
        if select.select([m], [], [], 0.05)[0]:
            try:
                if not os.read(m, 4096):
                    break
            except OSError:
                break
    sys.exit(p.wait(timeout=max(0.1, end - time.monotonic())))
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
fn prop_partial_market_list_keeps_local_codex_rows_and_diagnostics() {
    check_prop(
        "configured rows and host columns",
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
            env.write_exec("bin/codex", "#!/bin/sh\nexit 23\n");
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

#[test]
fn removed_host_actions_and_layers_do_not_start_codex() {
    let env = codex_query_fixture("stable");
    for args in [
        &["plugin", "enable", "demo@side"][..],
        &["plugin", "disable", "demo@side"],
        &["plugin", "upgrade", "demo@side"],
        &["plugin", "update", "demo@side"],
        &["plugin", "ls", "--layer", "user"],
        &["plugin", "show", "demo@side", "--layer", "local"],
        &[
            "plugin",
            "install",
            "demo@side",
            "--layer",
            "project",
            "--host",
            "codex",
        ],
        &[
            "plugin",
            "disable",
            "--id",
            "demo@side",
            "--layer",
            "project",
        ],
    ] {
        let out = env.run(args);
        assert_eq!(out.status.code(), Some(2), "{args:?} {}", text(&out));
        assert_eq!(out.stdout, b"");
    }
    assert!(!env.home.join("queries").exists());
    assert!(!env.home.join("writes").exists());
}

#[test]
fn unknown_host_never_falls_back_to_codex_even_with_matching_scope() {
    let env = codex_query_fixture("stable");
    let scope = env.home.join(".codex");
    for command in [
        &["plugin", "ls"][..],
        &["plugin", "show", "demo@side"],
        &["plugin", "add", "demo@side"],
        &["plugin", "rm", "demo@side"],
        &["market", "ls"],
        &["market", "add", "owner/repo"],
        &["market", "refresh", "side"],
        &["market", "rm", "side"],
    ] {
        let out = env
            .mo()
            .args(command)
            .args(["--host", "claude", "--scope"])
            .arg(&scope)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{command:?} {}", text(&out));
        assert!(stderr(&out).contains("codex"));
        assert_eq!(out.stdout, b"");
    }
    assert!(!env.home.join("queries").exists());
    assert!(!env.home.join("writes").exists());
}

#[test]
fn writes_require_explicit_host_including_aliases_and_preview() {
    let env = codex_query_fixture("stable");
    for args in [
        ["plugin", "install", "demo@side"],
        ["plugin", "add", "demo@side"],
        ["plugin", "uninstall", "demo@side"],
        ["plugin", "remove", "demo@side"],
        ["plugin", "rm", "demo@side"],
        ["market", "add", "owner/repo"],
        ["market", "refresh", "side"],
        ["market", "remove", "side"],
        ["market", "rm", "side"],
    ] {
        for mode in [&[][..], &["--preview"], &["--json"]] {
            let out = env.mo().args(args).args(mode).output().unwrap();
            assert_eq!(
                out.status.code(),
                Some(2),
                "{args:?} {mode:?}: {}",
                text(&out)
            );
            assert!(stderr(&out).contains("--host"), "{}", text(&out));
            assert_eq!(out.stdout, b"");
        }
    }
    assert!(!env.home.join("queries").exists());
    assert!(!env.home.join("writes").exists());
}

#[test]
fn default_and_explicit_plugin_lists_preserve_script_fields() {
    let env = codex_query_fixture("stable");
    let expected =
        json!([{"Host":"codex","Plugin":"demo@side","Scope":"side","Status":"installable"}]);
    let detail =
        json!([{"Marketplace":"side","Plugin":"demo@side","Version":"—","State":"installable"}]);
    for args in [&["plugin", "--json"][..], &["plugin", "ls", "--json"]] {
        let out = env.run(args);
        assert_eq!(plugin_json(&out).unwrap(), expected);
        assert_eq!(out.stderr, b"");
    }
    let scoped = env.run(&["plugin", "list", "--host", "codex", "--json"]);
    assert_eq!(plugin_json(&scoped).unwrap(), detail);
    let table = env.run(&["plugin", "ls", "--format", "tsv"]);
    assert!(table.status.success(), "{}", text(&table));
    assert_eq!(
        stdout(&table),
        "Host\tPlugin\tScope\tStatus\ncodex\tdemo@side\tside\tinstallable\n"
    );
    assert!(!env.home.join("writes").exists());
}

#[test]
fn default_and_explicit_market_lists_preserve_script_fields() {
    let env = codex_query_fixture("stable");
    let root = env.home.join("first");
    let expected = json!([{"Host":"codex","Marketplace":"side","Source":root,"Location":root}]);
    let detail = json!([{"Marketplace":"side","Source":root,"Location":root}]);
    for args in [&["market", "--json"][..], &["market", "list", "--json"]] {
        let out = env.run(args);
        assert_eq!(plugin_json(&out).unwrap(), expected);
        assert_eq!(out.stderr, b"");
    }
    let scoped = env.run(&["market", "ls", "--host", "codex", "--json"]);
    assert_eq!(plugin_json(&scoped).unwrap(), detail);
    let table = env.run(&["market", "ls", "--format", "tsv"]);
    assert!(table.status.success(), "{}", text(&table));
    let path = root.display();
    assert_eq!(
        stdout(&table),
        format!("Host\tMarketplace\tSource\tLocation\ncodex\tside\t{path}\t{path}\n")
    );
    assert!(!env.home.join("writes").exists());
}

#[test]
fn codex_detail_with_and_without_host_uses_one_read_only_projection() {
    let env = codex_query_fixture("stable");
    let plain = env.run(&["plugin", "show", "demo@side", "--json"]);
    let named = env.run(&["plugin", "show", "demo@side", "--host", "codex", "--json"]);
    let doc = plugin_json(&plain).unwrap();
    assert_eq!(doc, plugin_json(&named).unwrap());
    assert_eq!(doc["host"], "codex");
    assert_eq!(doc["id"], "demo@side");
    assert_eq!(doc["market_root"], json!(env.home.join("first")));
    assert_eq!(doc["source"], json!(env.home.join("first/plugins/demo")));
    assert_eq!(
        doc["cache"],
        json!(env.home.join(".codex/plugins/cache/side/demo"))
    );
    assert_eq!(doc["version"], Value::Null);
    assert_eq!(doc["installed"], false);
    assert!(!env.home.join("writes").exists());
}

#[test]
fn malformed_plugin_target_is_rejected_before_discovering_any_home_or_binary() {
    let env = TestEnv::new("no-codex-home");
    for id in ["broken", "x@@y", ".@ok", "ok@..", "x@-market", "x@y/z"] {
        let out = env.run(&["plugin", "install", id, "--host", "codex"]);
        assert_eq!(out.status.code(), Some(4), "{}", text(&out));
        assert!(stderr(&out).contains("NAME@MARKET"));
        assert_eq!(out.stdout, b"");
    }
    assert!(!env.home.join(".codex").exists());
}

#[test]
fn direct_plugin_write_never_reverses_install_or_remove_to_fit_state() {
    let env = codex_query_fixture("stable");
    for verb in ["uninstall", "remove", "rm"] {
        let out = env.run(&["plugin", verb, "demo@side", "--host", "codex"]);
        assert_eq!(out.status.code(), Some(4), "{}", text(&out));
        assert!(stderr(&out).contains("does not match"));
        assert_eq!(out.stdout, b"");
    }
    let ok = env.run(&["plugin", "add", "demo@side", "--host", "codex", "--json"]);
    let preview = plugin_json(&ok).unwrap();
    assert_eq!(preview["id"], "demo@side");
    assert_eq!(
        preview["argv"],
        json!([env.bin.join("codex"), "plugin", "add", "demo@side"])
    );
    assert_eq!(preview["scope"], json!(env.home.join(".codex")));
    assert_eq!(preview["manager"], "codex-plugin");
    assert!(!env.home.join("writes").exists());
}

fn local_inventory(tag: &str) -> TestEnv {
    let env = TestEnv::new(tag);
    let root = env.home.join("checkout");
    env.write("home/checkout/.codex-plugin/marketplace.json", "{}");
    env.write("home/.codex/config.toml", "");
    env.write(
        "home/markets",
        &json!({"marketplaces":codex_markets("side",&root,&[],false)}).to_string(),
    );
    env.write_exec("bin/codex", CODEX_INVENTORY);
    env
}

fn demo_record(env: &TestEnv, installed: bool) -> Value {
    json!({"pluginId":"demo@side","marketplaceName":"side", "source":{"source":"local","path":env.home.join("checkout")}, "installed":installed,"enabled":installed})
}

#[test]
fn duplicate_plugin_across_native_arrays_cannot_resolve_to_a_single_target() {
    let env = local_inventory("repeated");
    let record = demo_record(&env, true);
    env.write(
        "home/plugins",
        &json!({"installed":[record],"available":[record]}).to_string(),
    );
    let show = env.run(&["plugin", "show", "demo@side", "--json"]);
    assert!(!show.status.success());
    assert_eq!(show.stdout, b"");
    assert!(stderr(&show).contains("unique"));
    let uninstall = env.run(&["plugin", "uninstall", "demo@side", "--host", "codex"]);
    assert_eq!(uninstall.status.code(), Some(3));
    assert!(stderr(&uninstall).contains("not unique"));
    assert!(!env.home.join("writes").exists());
}

#[test]
fn configured_fallback_is_inspectable_but_cannot_authorize_a_write() {
    let env = local_inventory("configured");
    env.write(
        "home/.codex/config.toml",
        "[plugins.'demo@side']\nenabled=false\n",
    );
    env.write("home/plugins", r#"{"available":[]}"#);
    let show = env.run(&["plugin", "show", "demo@side", "--json"]);
    let detail = plugin_json(&show).unwrap();
    assert_eq!(detail["installed"], true);
    assert_eq!(detail["state"], "disabled");
    assert_ne!(show.stderr, b"");
    let uninstall = env.run(&["plugin", "rm", "demo@side", "--host", "codex"]);
    assert_eq!(uninstall.status.code(), Some(4));
    assert_ne!(uninstall.stderr, b"");
    assert_eq!(uninstall.stdout, b"");
    assert!(!env.home.join("writes").exists());
}

#[test]
fn removing_market_previews_only_installed_records_not_available_candidates() {
    let env = local_inventory("installed");
    let installed = demo_record(&env, true);
    let mut available = demo_record(&env, false);
    available["pluginId"] = json!("another@side");
    env.write(
        "home/plugins",
        &json!({"installed":[installed], "available":[available]}).to_string(),
    );
    let out = env.run(&["market", "rm", "side", "--host", "codex", "--json"]);
    let preview = plugin_json(&out).unwrap();
    assert_eq!(
        preview["argv"],
        json!([
            env.bin.join("codex"),
            "plugin",
            "marketplace",
            "remove",
            "side"
        ])
    );
    assert_eq!(preview["scope"], json!(env.home.join(".codex")));
    let impact = preview["impact"].as_str().unwrap();
    assert!(impact.contains("demo@side"));
    assert!(!impact.contains("another@side"));
    assert!(!impact.contains("unverified"));
    assert!(!env.home.join("writes").exists());
}

#[test]
fn refresh_requires_a_git_market_and_maps_to_native_upgrade() {
    let env = local_inventory("fresh");
    let args = ["market", "refresh", "side", "--host", "codex"];
    let local = env.run(&args);
    assert_eq!(local.status.code(), Some(4));
    assert!(stderr(&local).contains("Git"));
    assert!(!env.home.join("writes").exists());
    env.write("home/markets",r#"{"marketplaces":[{"name":"side","marketplaceSource":{"sourceType":"git","source":"org/name"}}]}"#);
    let git = env.mo().args(args).arg("--json").output().unwrap();
    let preview = plugin_json(&git).unwrap();
    assert_eq!(preview["id"], "side");
    assert_eq!(
        preview["argv"],
        json!([
            env.bin.join("codex"),
            "plugin",
            "marketplace",
            "upgrade",
            "side"
        ])
    );
    assert_eq!(preview["preview"], true);
    assert!(!env.home.join("writes").exists());
}

#[test]
fn add_market_resolves_local_relative_paths_in_caller_directory_only() {
    let env = local_inventory("caller");
    env.write("work/my market/.codex-plugin/marketplace.json", "{}");
    let path = env.work.join("my market");
    let out = env.run(&["market", "add", "./my market", "--host", "codex", "--json"]);
    let preview = plugin_json(&out).unwrap();
    assert_eq!(preview["id"], json!(path));
    assert_eq!(
        preview["argv"],
        json!([env.bin.join("codex"), "plugin", "marketplace", "add", path])
    );
    assert_ne!(preview["cwd"], json!(env.work));
    assert_eq!(
        preview["env_diff"]["CODEX_HOME"],
        json!(env.home.join(".codex"))
    );
    assert!(!env.home.join("writes").exists());
}

#[test]
fn a_source_with_multiple_market_names_cannot_be_added_implicitly() {
    let env = local_inventory("ambiguous-source");
    env.write("home/markets",r#"{"marketplaces":[
        {"name":"one","marketplaceSource":{"sourceType":"git","source":"https://github.com/owner/repo.git"}},
        {"name":"two","marketplaceSource":{"sourceType":"git","source":"git@github.com:owner/repo"}}
    ]}"#);
    let out = env.run(&["market", "add", "owner/repo", "--host", "codex"]);
    assert_eq!(out.status.code(), Some(3), "{}", text(&out));
    assert!(stderr(&out).contains("not unique"));
    assert_eq!(out.stdout, b"");
    assert!(!env.home.join("writes").exists());
}

#[test]
fn prop_plugin_home_override_wins_for_listing_preview_write_and_readback() {
    check_prop(
        "same plugin id in two Codex homes",
        0x7380,
        6,
        |r| (r.range(8192), r.bool()),
        |(n, installed)| {
            let env = TestEnv::new("scope-pair");
            let id = format!("tool-{n}@fixture");
            let peer = env.home.join(".codex");
            let selected = env.home.join(format!("chosen {n}"));
            for (home, state) in [(&selected, *installed), (&peer, !installed)] {
                let market = json!({"name":"fixture", "root":home, "marketplaceSource":{"sourceType":"local","source":home}});
                let inventory = |active: bool| {
                    let p = json!({"pluginId":id,"marketplaceName":"fixture","source":{"source":"local","path":home},"installed":active,"enabled":active});
                    if active {
                        json!({"installed":[p]})
                    } else {
                        json!({"installed":[],"available":[p]})
                    }
                };
                fs::create_dir_all(home).unwrap();
                fs::write(
                    home.join("markets"),
                    json!({"marketplaces":[market]}).to_string(),
                )
                .unwrap();
                fs::write(home.join("before"), inventory(state).to_string()).unwrap();
                fs::write(home.join("after"), inventory(!state).to_string()).unwrap();
            }
            env.write_exec(
                "bin/codex",
                r#"#!/bin/sh
set -eu
cd "$CODEX_HOME"
case "$2" in
    marketplace) cat markets ;;
    list) if [ -f writes ]; then cat after; else cat before; fi ;;
    *) echo "$*" >> writes ;;
esac
"#,
            );
            let run = |args: &[&str]| {
                env.mo()
                    .env("CODEX_HOME", &peer)
                    .args(args)
                    .arg("--scope")
                    .arg(&selected)
                    .output()
                    .unwrap()
            };
            let record = plugin_json(&run(&["plugin", "show", &id, "--json"]))?;
            let markets = plugin_json(&run(&["market", "ls", "--json"]))?;
            let (action, verb) = if *installed {
                ("uninstall", "remove")
            } else {
                ("install", "add")
            };
            let plan = plugin_json(&run(&["plugin", action, &id, "--host", "codex", "--json"]))?;
            if record["installed"] != *installed
                || record["source"] != json!(selected)
                || markets[0]["Source"] != json!(selected)
                || plan["scope"] != json!(selected)
                || plan["env_diff"]["CODEX_HOME"] != json!(selected)
                || selected.join("writes").exists()
            {
                return Err(format!("{record} {markets} {plan}"));
            }
            let out = run(&["plugin", action, &id, "--host", "codex"]);
            plugin_dispatch(
                &out,
                &selected.join("writes"),
                0,
                Some(&format!("plugin {verb} {id}\n")),
            )?;
            let after = plugin_json(&run(&["plugin", "show", &id, "--json"]))?;
            if after["installed"] == *installed
                || peer.join("writes").exists()
                || !stdout(&out).contains("· change observed ·")
                || stdout(&out).contains("no change observed")
            {
                return Err(format!("{} {after}", text(&out)));
            }
            Ok(())
        },
    );
}

#[test]
fn prop_codex_plugin_market_source_is_stable_even_at_the_same_path() {
    let mut phases = (0..3).cycle();
    check_prop(
        "marketplace source changed at fixed checkout",
        0x7381,
        9,
        |r| (r.range(1000), (r.bool(), phases.next().unwrap())),
        |(n, (installed, phase))| {
            let env = local_inventory("source-check");
            let root = env.home.join("checkout");
            let market = |slug: &str| {
                json!({"marketplaces":[{"name":"side","root":root,
                "marketplaceSource":{"sourceType":"local","source":slug}}]})
            };
            env.write(
                "home/markets",
                &market(&format!("org/original{n}")).to_string(),
            );
            env.write(
                "home/replaced",
                &market(&format!("org/next{n}")).to_string(),
            );
            env.write("home/phase", &phase.to_string());
            let before = demo_record(&env, *installed);
            env.write("home/plugins", &json!({"installed":[before]}).to_string());
            env.write_exec(
                "bin/codex",
                r#"#!/bin/sh
set -eu
cd "$HOME"
case "$2" in
  marketplace)
    phase=$(cat phase)
    if { [ "$phase" = 1 ] && [ -f seen ]; } || { [ "$phase" = 2 ] && [ -f writes ]; }; then
        cat replaced
    else
        cat markets
    fi
    touch seen ;;
  list) cat plugins ;;
  *) echo "$*" >> writes ;;
esac
"#,
            );
            let (action, verb) = if *installed {
                ("uninstall", "remove")
            } else {
                ("install", "add")
            };
            let out = env.run(&["plugin", action, "demo@side", "--host", "codex"]);
            let expected = (*phase != 1).then(|| format!("plugin {verb} demo@side\n"));
            plugin_dispatch(
                &out,
                &env.home.join("writes"),
                [0, 4, 5][*phase],
                expected.as_deref(),
            )
        },
    );
}

#[test]
fn prop_malformed_sibling_never_grants_write_authority_to_matching_record() {
    let mut modes = (0..5).cycle();
    check_prop(
        "incomplete plugin list is not write evidence",
        0x7382,
        10,
        |r| (r.range(1024), (r.bool(), modes.next().unwrap())),
        |(n, (reverse, mode))| {
            let env = local_inventory("sibling");
            let target = demo_record(&env, true);
            let mut neighbor = target.clone();
            neighbor["pluginId"] = json!(format!("peer{n}@side"));
            match mode {
                0 => neighbor["marketplaceName"] = json!("other"),
                1 => neighbor["enabled"] = json!("true"),
                2 => neighbor["installed"] = Value::Null,
                3 => neighbor["source"]["source"] = json!("git"),
                _ => neighbor["source"]["path"] = json!(env.home.join("missing")),
            }
            let mut records = [target, neighbor];
            if *reverse {
                records.reverse();
            }
            env.write("home/plugins", &json!({"installed":records}).to_string());
            let out = env.run(&["plugin", "rm", "demo@side", "--host", "codex"]);
            if !out.stdout.is_empty() || out.stderr.is_empty() {
                return Err(text(&out));
            }
            plugin_dispatch(&out, &env.home.join("writes"), 4, None)
        },
    );
}

#[test]
fn prop_config_fallback_preserves_the_selected_home_and_cache_version() {
    check_prop(
        "same configured id in a pair of cache roots",
        0x7383,
        8,
        |r| (r.range(1024), r.bool()),
        |(n, enabled)| {
            let env = TestEnv::new("config-home");
            let id = format!("tool{n}@side");
            for (home, state, version) in [
                (".codex", !*enabled, "other"),
                ("custom", *enabled, "chosen"),
            ] {
                env.write(
                    &format!("home/{home}/config.toml"),
                    &format!("[plugins.'{id}']\nenabled={state}\n"),
                );
                env.write(
                    &format!("home/{home}/plugins/cache/side/tool{n}/{version}/manifest"),
                    "",
                );
            }
            let root = env.home.join("custom");
            let read = |args: &[&str]| {
                env.mo()
                    .args(args)
                    .arg("--scope")
                    .arg(&root)
                    .arg("--json")
                    .output()
                    .unwrap()
            };
            let row = plugin_json(&read(&["plugin", "show", &id]))?;
            let table = plugin_json(&read(&["plugin", "ls"]))?;
            let state = if *enabled { "enabled" } else { "disabled" };
            if row["version"] != "chosen"
                || row["state"] != state
                || table[0]["Status"] != state
                || row["source"] != json!(root.join(format!("plugins/cache/side/tool{n}/chosen")))
            {
                return Err(format!("{row} {table}"));
            }
            env.write(
                &format!("home/custom/plugins/cache/side/tool{n}/other/manifest"),
                "",
            );
            let uncertain = plugin_json(&read(&["plugin", "show", &id]))?;
            if !uncertain["version"].is_null()
                || uncertain["source"] != json!(root.join(format!("plugins/cache/side/tool{n}")))
                || uncertain["state"] != state
            {
                return Err(uncertain.to_string());
            }
            Ok(())
        },
    );
}

#[test]
fn prop_codex_market_working_directory_survives_each_command_and_readback() {
    check_prop(
        "market working directory",
        1021,
        5,
        |r| (r.range(1000), r.range(3)),
        |(n, repeats)| {
            let env = TestEnv::new("market-life");
            let name = format!("fresh{n}");
            let source = format!("org/market{n}");
            env.write("home/.codex/config.toml", "");
            env.write("home/markets", r#"{"marketplaces":[]}"#);
            let record =
                json!({"name":name,"marketplaceSource":{"sourceType":"git","source":source}});
            env.write(
                "home/registered",
                &json!({"marketplaces":[record]}).to_string(),
            );
            env.write_exec(
                "bin/codex",
                r#"#!/bin/sh
set -eu
test -d "$PWD"
pwd -P >> "$HOME/cwd"
case "$2:$3" in
    marketplace:list) cat "$HOME/markets"; exit 0 ;;
    list:*) echo '{"installed":[]}'; exit 0 ;;
    marketplace:add) cp "$HOME/registered" "$HOME/markets" ;;
    marketplace:upgrade) test -f "$HOME/markets" ;;
    marketplace:remove) echo '{"marketplaces":[]}' > "$HOME/markets" ;;
    *) exit 71 ;;
esac
echo "$*" >> "$HOME/writes"
"#,
            );
            let mut expected = String::new();
            let commands = std::iter::once(("add", source.as_str(), "add"))
                .chain(std::iter::repeat_n(
                    ("refresh", name.as_str(), "upgrade"),
                    repeats + 1,
                ))
                .chain([("remove", name.as_str(), "remove")]);
            for (verb, target, native) in commands {
                for preview in [true, false] {
                    let mut cmd = env.mo();
                    cmd.args(["market", verb, target, "--host", "codex"]);
                    if preview {
                        cmd.arg("--preview");
                    } else {
                        writeln!(expected, "plugin marketplace {native} {target}").unwrap();
                    }
                    let out = cmd.output().unwrap();
                    let cwd = fs::read_to_string(env.home.join("cwd")).unwrap_or_default();
                    let actual = fs::read_to_string(env.home.join("writes")).unwrap_or_default();
                    if !out.status.success()
                        || actual != expected
                        || cwd.is_empty()
                        || cwd.lines().any(|p| std::path::Path::new(p).exists())
                    {
                        return Err(format!("{} {actual} {cwd}", text(&out)));
                    }
                }
            }
            Ok(())
        },
    );
}

#[test]
fn prop_market_write_rechecks_home_after_last_native_query() {
    let mut phases = (0..3).cycle();
    check_prop(
        "selected home after marketplace query",
        0x7384,
        6,
        |r| (r.range(1024), (r.bool(), phases.next().unwrap())),
        |(n, (config, phase))| {
            let env = local_inventory("home-identity");
            let name = format!("market{n}");
            let record = json!({"name":name,"marketplaceSource":{"sourceType":"git","source":"org/original"}});
            env.write(
                "home/markets",
                &json!({"marketplaces":[record]}).to_string(),
            );
            env.write("home/phase", &phase.to_string());
            if *config {
                env.write("home/config", "");
            }
            env.write_exec(
                "bin/codex",
                r#"#!/bin/sh
set -eu
cd "$HOME"
case "$3" in
  list)
    phase=$(cat phase)
    if { [ "$phase" = 1 ] && [ -f seen ]; } || { [ "$phase" = 2 ] && [ -f writes ]; }; then
        if [ -f config ]; then
            mv .codex/config.toml previous; mkdir .codex/config.toml
        else
            mv .codex previous; mkdir .codex
        fi
    fi
    touch seen
    cat markets ;;
  upgrade) echo "$*" >> writes ;;
  *) exit 12 ;;
esac
"#,
            );
            let out = env.run(&["market", "refresh", &name, "--host", "codex"]);
            let expected = (*phase != 1).then(|| format!("plugin marketplace upgrade {name}\n"));
            plugin_dispatch(
                &out,
                &env.home.join("writes"),
                [0, 4, 5][*phase],
                expected.as_deref(),
            )
        },
    );
}

#[test]
fn s5_market_add_unknown_sources_abs_path_whitespace_and_malformed_optional_fields() {
    let env = TestEnv::new("s5-market-add");
    let codex_home = env.home.join(".codex");
    fs::create_dir_all(&codex_home).unwrap();
    let spaced = env.root.join("spaced market ");
    fs::create_dir_all(spaced.join(".codex-plugin")).unwrap();
    let markets_file = env.root.join("markets.json");
    let writes = env.root.join("writes.log");
    env.write_exec(
        "bin/codex",
        &format!(
            "#!/bin/sh\nset -eu\nif [ \"$1\" = plugin ] && [ \"$2\" = marketplace ] && [ \"$3\" = list ]; then cat '{}'; exit 0; fi\nprintf '%s\\n' \"$*\" >> '{}'\nexit 0\n",
            markets_file.display(),
            writes.display(),
        ),
    );
    let run = |args: &[&str]| {
        env.mo()
            .env("CODEX_HOME", &codex_home)
            .args(args)
            .output()
            .unwrap()
    };

    // 1. Omitted optional fields (`root` null/absent, `source` absent) and two uncomparable sources never collide
    fs::write(
        &markets_file,
        json!({"marketplaces": [
            {"name": "default"},
            {"name": "u1", "root": Value::Null, "marketplaceSource": {"sourceType": "git", "source": "a/../x"}},
            {"name": "u2", "marketplaceSource": {"sourceType": "git", "source": "b/../y"}},
        ]})
        .to_string(),
    )
    .unwrap();
    let unk_prev = run(&["market", "add", "c/../z", "--host", "codex", "--preview"]);
    assert!(
        unk_prev.status.success(),
        "unknown source must not collide with existing unknown sources:\n{}",
        text(&unk_prev)
    );

    // 2. Absolute path with trailing space ignores --caller-dir=- and preserves trailing space
    let abs_prev = run(&[
        "--caller-dir=-",
        "market",
        "add",
        spaced.to_str().unwrap(),
        "--host",
        "codex",
        "--preview",
        "--json",
    ]);
    assert!(abs_prev.status.success(), "{}", text(&abs_prev));
    let doc = plugin_json(&abs_prev).unwrap();
    let argv = doc["argv"].as_array().unwrap();
    assert_eq!(
        argv.last().and_then(Value::as_str),
        Some(spaced.canonicalize().unwrap().to_str().unwrap()),
        "absolute path must preserve trailing space in argv:\n{doc}"
    );
    let rel_bad = run(&[
        "--caller-dir=-",
        "market",
        "add",
        "./spaced market ",
        "--host",
        "codex",
        "--preview",
    ]);
    assert_eq!(rel_bad.status.code(), Some(4), "{}", text(&rel_bad));

    // 3. Malformed optional field (`root`: 123) warns on list and blocks writes (exit 4)
    fs::write(
        &markets_file,
        json!({"marketplaces": [
            {"name": "ok", "root": Value::Null, "marketplaceSource": {"sourceType": "git", "source": "owner/ok"}},
            {"name": "bad", "root": 123, "marketplaceSource": {"sourceType": "git", "source": "owner/bad"}},
        ]})
        .to_string(),
    )
    .unwrap();
    let ls = run(&["market", "ls", "--host", "codex"]);
    assert!(
        ls.status.success() && !stderr(&ls).is_empty(),
        "{}",
        text(&ls)
    );
    let blocked = run(&["market", "remove", "ok", "--host", "codex", "--preview"]);
    assert_eq!(blocked.status.code(), Some(4), "{}", text(&blocked));
    assert!(
        !writes.exists(),
        "no writes allowed during previews/refusals"
    );
}

fn seed_s5_readback_codex(
    env: &TestEnv,
    after_flag: &std::path::Path,
    read_cnt: &std::path::Path,
    mode_file: &std::path::Path,
    wexit_file: &std::path::Path,
) {
    let git_mkt = json!({"marketplaces": [
        {"name": "remote", "marketplaceSource": {"sourceType": "git", "source": "https://example.com/r.git"}}
    ]})
    .to_string();
    let empty_mkt = r#"{"marketplaces":[]}"#;
    env.write_exec(
        "bin/codex",
        &format!(
            r#"#!/bin/sh
set -eu
if [ "$1" = plugin ] && [ "$2" = marketplace ] && [ "$3" = list ]; then
  if [ -f '{flag}' ]; then
    printf '1\n' >> '{cnt}'
    mode=$(cat '{mode}' 2>/dev/null || echo same)
    case "$mode" in
      same) printf '%s\n' '{git}'; exit 0 ;;
      gone) printf '%s\n' '{empty}'; exit 0 ;;
      fail) echo 'list failed' >&2; exit 2 ;;
    esac
  fi
  printf '%s\n' '{git}'; exit 0
fi
if [ "$1" = plugin ] && [ "$2" = list ]; then
  printf '{{"installed":[],"available":[]}}\n'; exit 0
fi
touch '{flag}'
exit "$(cat '{wexit}' 2>/dev/null || echo 0)"
"#,
            flag = after_flag.display(),
            cnt = read_cnt.display(),
            mode = mode_file.display(),
            wexit = wexit_file.display(),
            git = git_mkt,
            empty = empty_mkt,
        ),
    );
}

#[test]
fn s5_market_remove_and_refresh_readback_counterexamples_and_native_exit() {
    let env = TestEnv::new("s5-market-readback");
    let codex_home = env.home.join(".codex");
    fs::create_dir_all(&codex_home).unwrap();
    let after_flag = env.root.join("did-write");
    let read_cnt = env.root.join("read-cnt");
    let mode_file = env.root.join("after-mode");
    let wexit_file = env.root.join("write-exit");
    seed_s5_readback_codex(&env, &after_flag, &read_cnt, &mode_file, &wexit_file);

    let run_case = |sub: &str, mode: &str, wexit: &str| {
        let _ = fs::remove_file(&after_flag);
        let _ = fs::remove_file(&read_cnt);
        fs::write(&mode_file, mode).unwrap();
        fs::write(&wexit_file, wexit).unwrap();
        let out = env
            .mo()
            .env("CODEX_HOME", &codex_home)
            .args(["market", sub, "remote", "--host", "codex"])
            .output()
            .unwrap();
        let reads = fs::read_to_string(&read_cnt)
            .unwrap_or_default()
            .lines()
            .count();
        (out, reads)
    };

    // Remove: same -> 0 (1 read), gone -> 0 (1 read), fail -> 5 (2 reads), exit 23 -> 23
    let (same, r1) = run_case("remove", "same", "0");
    assert_eq!((same.status.code(), r1), (Some(0), 1), "{}", text(&same));
    assert!(
        text(&same).contains("no change observed")
            && !text(&same).contains("Selected marketplace has been removed."),
        "{}",
        text(&same)
    );
    let (gone, r2) = run_case("remove", "gone", "0");
    assert_eq!((gone.status.code(), r2), (Some(0), 1), "{}", text(&gone));
    assert!(
        text(&gone).contains("Selected marketplace has been removed."),
        "{}",
        text(&gone)
    );
    let (fail, r3) = run_case("remove", "fail", "0");
    assert_eq!((fail.status.code(), r3), (Some(5), 2), "{}", text(&fail));
    let (e23, _) = run_case("remove", "same", "23");
    assert_eq!(e23.status.code(), Some(23), "{}", text(&e23));

    // Refresh: confirmed missing from complete list -> 5 (1 read!), fail -> 5 (2 reads), exit 23 -> 23
    let (rgone, r4) = run_case("refresh", "gone", "0");
    assert_eq!((rgone.status.code(), r4), (Some(5), 1), "{}", text(&rgone));
    let (rfail, r5) = run_case("refresh", "fail", "0");
    assert_eq!((rfail.status.code(), r5), (Some(5), 2), "{}", text(&rfail));
    let (re23, _) = run_case("refresh", "gone", "23");
    assert_eq!(re23.status.code(), Some(23), "{}", text(&re23));
}

#[test]
fn s5_plugin_relative_source_uses_market_root_and_zh_preview_keeps_english_action_id() {
    let env = TestEnv::new("s5-plugin-rel");
    let codex_home = env.home.join(".codex");
    let market_root = env.root.join("mkt-root");
    let rel_plug = market_root.join("plugins/demo");
    let other_cwd = env.root.join("elsewhere");
    fs::create_dir_all(&codex_home).unwrap();
    fs::create_dir_all(&rel_plug).unwrap();
    fs::create_dir_all(&other_cwd).unwrap();

    let mkts = json!({"marketplaces": [
        {"name": "side", "root": market_root, "marketplaceSource": {"sourceType": "local", "source": market_root}},
        {"name": "gitm", "marketplaceSource": {"sourceType": "git", "source": "https://example.com/g.git"}},
    ]})
    .to_string();
    let plugs = json!({"installed": [], "available": [{
        "pluginId": "demo@side",
        "marketplaceName": "side",
        "installed": false,
        "enabled": false,
        "version": Value::Null,
        "source": {"source": "local", "path": "plugins/demo"}
    }]})
    .to_string();
    env.write_exec(
        "bin/codex",
        &format!(
            "#!/bin/sh\nset -eu\nif [ \"$2\" = marketplace ] && [ \"$3\" = list ]; then printf '%s\\n' '{mkts}'; exit 0; fi\nif [ \"$2\" = list ]; then printf '%s\\n' '{plugs}'; exit 0; fi\nexit 0\n"
        ),
    );

    let pv_plug = env
        .mo()
        .current_dir(&other_cwd)
        .env("CODEX_HOME", &codex_home)
        .args([
            "--lang",
            "zh",
            "plugin",
            "install",
            "demo@side",
            "--host",
            "codex",
            "--preview",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(pv_plug.status.success(), "{}", text(&pv_plug));
    let j1 = plugin_json(&pv_plug).unwrap();
    assert_eq!(j1["action"], "Install plugin", "{j1}");

    let pv_mkt = env
        .mo()
        .current_dir(&other_cwd)
        .env("CODEX_HOME", &codex_home)
        .args([
            "--lang",
            "zh",
            "market",
            "remove",
            "gitm",
            "--host",
            "codex",
            "--preview",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(pv_mkt.status.success(), "{}", text(&pv_mkt));
    let j2 = plugin_json(&pv_mkt).unwrap();
    assert_eq!(j2["action"], "Remove marketplace", "{j2}");
}

#[test]
fn s6_codex_plugin_and_market_tsv_column_order_en_zh_and_json_null_version() {
    let env = TestEnv::new("s6-codex-tsv-cols");
    let codex_home = env.home.join(".codex");
    let mkt_root = env.root.join("side-location");
    let plug_src = mkt_root.join("plugins/demo");
    fs::create_dir_all(&codex_home).unwrap();
    fs::create_dir_all(&plug_src).unwrap();
    let mkt_source = env.root.join("side-source-url");
    let mkt_root_canon = mkt_root.canonicalize().unwrap();

    let mkts = json!({"marketplaces": [{
        "name": "side",
        "root": mkt_root,
        "marketplaceSource": {"sourceType": "local", "source": mkt_source}
    }]})
    .to_string();
    let plugs = json!({"installed": [], "available": [{
        "pluginId": "demo@side",
        "marketplaceName": "side",
        "installed": false,
        "enabled": false,
        "version": Value::Null,
        "source": {"source": "local", "path": plug_src}
    }]})
    .to_string();
    env.write_exec(
        "bin/codex",
        &format!(
            "#!/bin/sh\nset -eu\nif [ \"$2\" = marketplace ] && [ \"$3\" = list ]; then printf '%s\\n' '{mkts}'; exit 0; fi\nif [ \"$2\" = list ]; then printf '%s\\n' '{plugs}'; exit 0; fi\nexit 0\n"
        ),
    );

    let tsv = |args: &[&str]| {
        let out = env
            .mo()
            .env("CODEX_HOME", &codex_home)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}:\n{}", text(&out));
        let lines: Vec<Vec<String>> = stdout(&out)
            .lines()
            .map(|l| l.split('\t').map(str::to_owned).collect())
            .collect();
        assert_eq!(lines.len(), 2, "{args:?}:\n{}", stdout(&out));
        (lines[0].clone(), lines[1].clone())
    };

    let (src_s, root_s) = (
        mkt_source.display().to_string(),
        mkt_root_canon.display().to_string(),
    );
    for (lang, state_lbl) in [("en", "installable"), ("zh", "可安装")] {
        let (ph, pr) = tsv(&[
            "--lang", lang, "plugin", "ls", "--host", "codex", "--format", "tsv",
        ]);
        assert_eq!(ph, ["Plugin", "Version", "State", "Marketplace"]);
        assert_eq!(pr, ["demo@side", "—", state_lbl, "side"]);
        let (ah, ar) = tsv(&["--lang", lang, "plugin", "ls", "--format", "tsv"]);
        assert_eq!(ah, ["Host", "Plugin", "Scope", "Status"]);
        assert_eq!(ar, ["codex", "demo@side", "side", state_lbl]);
        let (mh, mr) = tsv(&[
            "--lang", lang, "market", "ls", "--host", "codex", "--format", "tsv",
        ]);
        assert_eq!(mh, ["Marketplace", "Source", "Location"]);
        assert_eq!(mr, ["side", src_s.as_str(), root_s.as_str()]);
        let (mah, mar) = tsv(&["--lang", lang, "market", "ls", "--format", "tsv"]);
        assert_eq!(mah, ["Host", "Marketplace", "Source", "Location"]);
        assert_eq!(mar, ["codex", "side", src_s.as_str(), root_s.as_str()]);
    }
    let show = |fmt: &[&str]| {
        env.mo()
            .env("CODEX_HOME", &codex_home)
            .args(["plugin", "show", "demo@side", "--host", "codex"])
            .args(fmt)
            .output()
            .unwrap()
    };
    let doc = plugin_json(&show(&["--json"])).unwrap();
    assert_eq!(
        (&doc["id"], &doc["version"], &doc["market"]),
        (&json!("demo@side"), &Value::Null, &json!("side"))
    );
    let tsv_out = show(&["--format", "tsv"]);
    assert!(tsv_out.status.success(), "{}", text(&tsv_out));
    let out_s = stdout(&tsv_out);
    assert!(
        out_s.starts_with("Field\tValue\n")
            && out_s.contains("version\tnull\n")
            && out_s.contains("id\t\"demo@side\"\n"),
        "{out_s}"
    );
}
