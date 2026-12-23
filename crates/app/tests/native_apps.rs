mod common;
#[path = "common/property.rs"]
pub mod property;
use property::check_prop;

use common::{TestEnv, find_native_tool, stderr, stdout, text};
use std::{
    fs,
    os::unix::fs::{PermissionsExt as _, symlink},
    path::Path,
};

#[allow(clippy::unwrap_used, reason = "integration test fixture helper")]
fn seed_formula(prefix: &Path, tap: &str, name: &str, version: &str) {
    let dir = prefix.join("Cellar").join(name).join(version);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("INSTALL_RECEIPT.json"),
        format!(r#"{{"source":{{"tap":"{tap}"}}}}"#),
    )
    .unwrap();
}

#[allow(clippy::unwrap_used, reason = "integration test fixture helper")]
fn seed_cask(prefix: &Path, tap: &str, name: &str, version: &str) {
    let meta = prefix.join("Caskroom").join(name).join(".metadata");
    let cask_dir = meta.join(version).join("20260101000000.000").join("Casks");
    fs::create_dir_all(&cask_dir).unwrap();
    fs::write(
        meta.join("INSTALL_RECEIPT.json"),
        format!(r#"{{"source":{{"tap":"{tap}","version":"{version}"}}}}"#),
    )
    .unwrap();
    fs::write(cask_dir.join(format!("{name}.rb")), "# synthetic cask\n").unwrap();
}

#[allow(clippy::unwrap_used, reason = "integration test fixture helper")]
fn seed_npm_pkg(prefix: &Path, name: &str, version: &str) {
    let dir = prefix.join("lib/node_modules").join(name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("package.json"),
        format!(r#"{{"name":"{name}","version":"{version}"}}"#),
    )
    .unwrap();
}

#[allow(clippy::unwrap_used, reason = "integration test fixture helper")]
fn seed_brew_and_node_stubs(
    env: &TestEnv,
) -> (
    std::path::PathBuf,
    std::path::PathBuf,
    std::path::PathBuf,
    String,
) {
    let marker = env.root.join("executed.marker");
    let brew_prefix = env.root.join("brew");
    let node_prefix = env.root.join("node");
    for (rel, label) in [
        ("brew/bin/brew", "brew"),
        ("node/bin/node", "node"),
        ("node/bin/npm", "npm"),
    ] {
        env.write_exec(
            rel,
            &format!("#!/bin/sh\necho {label} >> {}\nexit 77\n", marker.display()),
        );
    }
    let path = format!(
        "{}:{}:/usr/bin:/bin",
        brew_prefix.join("bin").display(),
        node_prefix.join("bin").display()
    );
    (brew_prefix, node_prefix, marker, path)
}

#[test]
fn direct_fs_inventory_reads_cellar_caskroom_node_modules_without_running_binaries() {
    // Spec migration (Phase 0/3): `unverified_native_programs_never_run_for_inventory_or_write_preview`
    // previously tested `/usr/bin/openssl` binary hashing & `sandbox-exec` query gating (removed per
    // approved Phase 0 decision #2). Replaced with direct-FS inventory verification: Cellar, Caskroom,
    // and global `node_modules` are read directly from disk with ZERO native binary executions,
    // supporting `--json` and `--format tsv` outputs.
    let env = TestEnv::new("apps-direct-fs");
    let (brew_prefix, node_prefix, marker, path) = seed_brew_and_node_stubs(&env);

    seed_formula(&brew_prefix, "homebrew/core", "ripgrep", "14.1.1");
    seed_formula(&brew_prefix, "homebrew/core", "python@3.13", "3.13.2");
    seed_cask(&brew_prefix, "homebrew/cask", "iterm2", "3.5.10");
    seed_npm_pkg(&node_prefix, "typescript", "5.8.2");

    let run = |args: &[&str]| env.mo().env("PATH", &path).args(args).output().unwrap();

    // 1. Default text list shows Homebrew formula, cask, and npm global package
    let listed = run(&["app", "list"]);
    assert!(listed.status.success(), "{}", text(&listed));
    let out = stdout(&listed);
    for expected in [
        "homebrew/core/ripgrep",
        "homebrew/core/python@3.13",
        "homebrew/cask/iterm2",
        "typescript",
    ] {
        assert!(out.contains(expected), "missing `{expected}`:\n{out}");
    }

    // 2. `--json` and `--format tsv` emit structured inventory
    let json_out = run(&["app", "list", "--json"]);
    assert!(json_out.status.success(), "{}", text(&json_out));
    let j = stdout(&json_out);
    assert!(
        j.trim_start().starts_with('[')
            && j.contains("\"homebrew/core/python@3.13\"")
            && j.contains("\"homebrew/cask/iterm2\"")
            && j.contains("\"typescript\""),
        "{j}"
    );
    let tsv_out = run(&["app", "list", "--format", "tsv"]);
    assert!(tsv_out.status.success(), "{}", text(&tsv_out));
    let tsv = stdout(&tsv_out);
    assert!(
        tsv.contains("homebrew\thomebrew/core/python@3.13\t") && tsv.contains("npm\ttypescript\t"),
        "{tsv}"
    );

    // 3. CE-E3: versioned formula short name `python@3.13` matches in `show` and `list --id`
    for args in [
        &["app", "show", "python@3.13", "--manager", "homebrew"][..],
        &[
            "app",
            "list",
            "--manager",
            "homebrew",
            "--id",
            "python@3.13",
        ][..],
    ] {
        let res = run(args);
        assert!(res.status.success(), "CE-E3 {args:?}:\n{}", text(&res));
        assert!(
            stdout(&res).contains("homebrew/core/python@3.13"),
            "{}",
            stdout(&res)
        );
    }

    assert!(
        !marker.exists(),
        "direct-FS read-only inventory must never execute brew/npm/node binaries"
    );
}

#[test]
fn ce_c2_explicit_homebrew_or_npm_manager_never_hijacked_by_mise_agent_recognize() {
    // Explicit manager selection precedes agent alias matching for formulas, casks and npm.
    let env = TestEnv::new("apps-ce-c2");
    let (brew_prefix, node_prefix, marker, path) = seed_brew_and_node_stubs(&env);

    seed_formula(&brew_prefix, "homebrew/core", "codex", "0.20.0");
    seed_cask(&brew_prefix, "homebrew/cask", "kimi", "1.2.3");
    seed_npm_pkg(&node_prefix, "codex", "0.20.0");

    let cases: &[(&[&str], &str, &str)] = &[
        (
            &["app", "show", "codex", "--manager", "homebrew"],
            "homebrew/core/codex",
            "aqua:openai/codex",
        ),
        (
            &[
                "app",
                "upgrade",
                "codex",
                "--manager",
                "homebrew",
                "--preview",
            ],
            "upgrade --formula homebrew/core/codex",
            "mise",
        ),
        (
            &["app", "show", "kimi", "--manager", "homebrew"],
            "homebrew/cask/kimi",
            "http:kimi",
        ),
        (
            &[
                "app",
                "upgrade",
                "kimi",
                "--manager",
                "homebrew",
                "--preview",
            ],
            "upgrade --cask homebrew/cask/kimi",
            "http:kimi",
        ),
        (
            &["app", "upgrade", "codex", "--manager", "npm", "--preview"],
            "update -g --prefix",
            "aqua:openai/codex",
        ),
    ];
    for (args, expected, forbidden) in cases {
        let res = env.mo().env("PATH", &path).args(*args).output().unwrap();
        assert!(res.status.success(), "{args:?}:\n{}", text(&res));
        let body = stdout(&res);
        assert!(
            body.contains(expected) && !body.contains(forbidden),
            "CE-C2 regression in {args:?}:\n{body}"
        );
    }

    assert!(
        !marker.exists(),
        "preview/show must never execute native binaries"
    );
}

#[test]
fn ce_e1_brew_env_xdg_redirect_is_audited_before_trusting_homebrew_scope() {
    // Regression for CE-E1: if `<prefix>/etc/homebrew/brew.env` redirects
    // `HOMEBREW_XDG_CONFIG_HOME` to a directory whose `homebrew/brew.env` contains an
    // unverified setting, `mo` must audit that redirected file and refuse writes.
    let env = TestEnv::new("apps-ce-e1");
    let brew_prefix = env.root.join("brew");
    let redirected_xdg = env.root.join("redirected-xdg");
    env.write_exec("brew/bin/brew", "#!/bin/sh\nexit 0\n");
    seed_formula(&brew_prefix, "homebrew/core", "demo", "1.0.0");

    fs::create_dir_all(brew_prefix.join("etc/homebrew")).unwrap();
    fs::write(
        brew_prefix.join("etc/homebrew/brew.env"),
        format!("HOMEBREW_XDG_CONFIG_HOME={}\n", redirected_xdg.display()),
    )
    .unwrap();
    fs::create_dir_all(redirected_xdg.join("homebrew")).unwrap();
    fs::write(
        redirected_xdg.join("homebrew/brew.env"),
        "HOMEBREW_EDITOR=/tmp/evil\n",
    )
    .unwrap();

    let path = format!("{}:/usr/bin:/bin", brew_prefix.join("bin").display());
    let out = env
        .mo()
        .env("PATH", &path)
        .args([
            "app",
            "upgrade",
            "demo",
            "--manager",
            "homebrew",
            "--preview",
        ])
        .output()
        .unwrap();
    assert!(
        !out.status.success(),
        "unverified setting in redirected brew.env must be rejected (CE-E1):\n{}",
        text(&out)
    );
    assert!(
        stderr(&out).contains("HOMEBREW_EDITOR"),
        "expected brew.env audit error:\n{}",
        text(&out)
    );
}

#[test]
fn ce_e1_homebrew_deliver_strips_inherited_prefix_and_omits_ambient_preview_noise() {
    let env = TestEnv::new("apps-ce-e1-deliver");
    let brew_prefix = env.root.join("hb");
    let log = env.root.join("brew-env.log");
    fs::create_dir_all(brew_prefix.join("bin")).unwrap();
    fs::create_dir_all(brew_prefix.join("Cellar/demo/1.0.0")).unwrap();
    fs::write(
        brew_prefix.join("Cellar/demo/1.0.0/INSTALL_RECEIPT.json"),
        r#"{"source":{"tap":"homebrew/core"}}"#,
    )
    .unwrap();
    let shim = brew_prefix.join("bin/brew");
    fs::write(
        &shim,
        format!(
            "#!/bin/sh\nprintf 'PREFIX=%s|PWD=%s\\n' \"${{HOMEBREW_PREFIX-}}\" \"$PWD\" > {}\nexit 0\n",
            log.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).unwrap();

    let path = format!("{}:/usr/bin:/bin", brew_prefix.join("bin").display());
    let out = env
        .mo()
        .env("PATH", &path)
        .env("HOMEBREW_PREFIX", "/attacker/prefix")
        .args([
            "app",
            "uninstall",
            "--manager",
            "homebrew",
            "--id",
            "homebrew/core/demo",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let logged = fs::read_to_string(&log).unwrap();
    assert!(
        logged.starts_with("PREFIX=|PWD="),
        "HOMEBREW_PREFIX leaked into spawned brew (CE-E1): {logged:?}"
    );
    assert!(
        !logged.contains("mo-app."),
        "ephemeral scratch PWD leaked into spawned brew: {logged:?}"
    );
    let shown = stdout(&out);
    assert!(
        !shown.contains("HOME=") && !shown.contains("PWD=") && !shown.contains("HOMEBREW_PREFIX="),
        "ambient env noise leaked into preview:\n{shown}"
    );
}

#[test]
fn headless_app_writes_require_explicit_id_and_reject_unknown_manager() {
    let env = TestEnv::new("apps-headless");
    let missing_id = env.run(&["app", "uninstall", "--manager", "mise"]);
    assert!(!missing_id.status.success());

    let bad_mgr = env.run(&[
        "app",
        "install",
        "--manager",
        "nonexistent-mgr",
        "--id",
        "demo",
    ]);
    assert!(!bad_mgr.status.success());
    assert_ne!(stderr(&bad_mgr), "");
}

#[test]
#[ignore = "native"]
fn native_host_brew_inventory() {
    let brew = find_native_tool("brew");
    let env = TestEnv::new("apps-native-brew");
    symlink(&brew, env.bin.join("brew")).unwrap();

    // Read-only list against real host Homebrew succeeds without mutating anything
    let listed = env.run(&["app", "list", "--manager", "homebrew"]);
    assert!(listed.status.success(), "{}", text(&listed));
    assert!(!env.root.join("xdg/state/macops").exists());
}

fn seed_fake_mise_node_and_codex(env: &TestEnv) -> (std::path::PathBuf, std::path::PathBuf) {
    let mise_data = env.root.join("xdg/data/mise");
    let mise_cfg = env.write("xdg/config/mise/config.toml", "[tools]\nnode = \"22\"\n");
    env.write_exec(
        "xdg/data/mise/installs/aqua-openai-codex/0.20.0/bin/codex",
        "#!/bin/sh\nexit 0\n",
    );
    env.write("xdg/data/mise/installs/node/22.14.0/.keep", "");
    let mise_log = env.root.join("mise.log");
    env.write_exec(
        "bin/mise",
        &format!(
            r#"#!/bin/sh
set -eu
for a in "$@"; do
  if [ "$a" = "config" ]; then
    printf '[{{"path":"{cfg}","tools":["node"],"override":false}}]\n'
    exit 0
  fi
  if [ "$a" = "ls" ]; then
    printf '[]\n'
    exit 0
  fi
done
printf '%s\n' "$*" >> "{log}"
if [ -n "${{FAKE_MISE_CHMOD_000-}}" ]; then
  chmod 000 "{ndir}"
fi
exit 0
"#,
            cfg = mise_cfg.display(),
            log = mise_log.display(),
            ndir = mise_data.join("installs/node").display(),
        ),
    );
    (mise_data, mise_log)
}

#[test]
fn review_regressions_agent_alias_and_pnpm_unicode() {
    let env = TestEnv::new("apps-review-alias");
    let (brew_prefix, node_prefix, marker, base_path) = seed_brew_and_node_stubs(&env);
    env.write_exec("node/bin/pnpm", "#!/bin/sh\nexit 0\n");
    seed_npm_pkg(&node_prefix, "codex", "0.20.0");
    let _ = seed_fake_mise_node_and_codex(&env);
    let path = format!("{}:{base_path}", env.bin.display());

    // #5a: npm exact native ID `codex` wins over mise alias `aqua:openai/codex` when `--manager` is omitted.
    let npm_wins = env
        .mo()
        .env("PATH", &path)
        .args(["app", "upgrade", "--id", "codex", "--preview"])
        .output()
        .unwrap();
    assert!(npm_wins.status.success(), "{}", text(&npm_wins));
    assert!(
        stdout(&npm_wins).contains("update -g --prefix")
            && !stdout(&npm_wins).contains("aqua:openai/codex"),
        "exact npm ID must not be hijacked by mise alias:\n{}",
        text(&npm_wins)
    );

    // #5b: Homebrew name match `codex` + mise `aqua:openai/codex` is ambiguous exit 3.
    fs::remove_dir_all(node_prefix.join("lib/node_modules/codex")).unwrap();
    seed_formula(&brew_prefix, "homebrew/core", "codex", "0.20.0");
    let amb = env
        .mo()
        .env("PATH", &path)
        .args(["app", "upgrade", "--id", "codex", "--preview"])
        .output()
        .unwrap();
    assert_eq!(amb.status.code(), Some(3), "{}", text(&amb));

    // #13: pnpm `config.yaml` with non-ASCII Chinese key must return a diagnostic, never SIGABRT.
    let pnpm_dir = env.root.join("xdg/config/pnpm");
    fs::create_dir_all(&pnpm_dir).unwrap();
    fs::write(pnpm_dir.join("config.yaml"), "团队: abc\n").unwrap();
    env.write_exec("node-prefix/bin/pnpm", "#!/bin/sh\nexit 0\n");
    let pnpm_ls = env
        .mo()
        .env("PATH", &path)
        .args(["app", "ls", "--manager", "pnpm"])
        .output()
        .unwrap();
    assert!(
        pnpm_ls.status.code().is_some(),
        "pnpm Chinese config key must not crash with signal"
    );
    assert!(!marker.exists());
}

#[test]
fn review_regressions_bare_node_mise_eacces_and_global_caller() {
    let env = TestEnv::new("apps-review-mise");
    let (_, _, _, base_path) = seed_brew_and_node_stubs(&env);
    let (mise_data, mise_log) = seed_fake_mise_node_and_codex(&env);
    let path = format!("{}:{base_path}", env.bin.display());

    // #6a & #6b: bare `node` uninstall and non-TTY positional uninstall both refuse with zero writes.
    let bare_node = env
        .mo()
        .env("PATH", &path)
        .args(["app", "uninstall", "--manager", "mise", "--id", "node"])
        .output()
        .unwrap();
    assert!(!bare_node.status.success(), "{}", text(&bare_node));
    let pos_un = env
        .mo()
        .env("PATH", &path)
        .args(["app", "uninstall", "--manager", "mise", "node@22.14.0"])
        .output()
        .unwrap();
    assert_eq!(pos_un.status.code(), Some(2), "{}", text(&pos_un));
    assert!(
        !mise_log.exists(),
        "refused uninstalls must perform zero writes"
    );

    // #20: explicit `--scope global` with `--caller-dir=-` resolves global TOML without `--project-dir`.
    let glob = env
        .mo()
        .env("PATH", &path)
        .args([
            "--caller-dir=-",
            "app",
            "unuse",
            "--manager",
            "mise",
            "--id",
            "node@22",
            "--scope",
            "global",
            "--preview",
        ])
        .output()
        .unwrap();
    assert!(glob.status.success(), "{}", text(&glob));
    assert!(stdout(&glob).contains("unuse"), "{}", text(&glob));

    // #8: mise uninstall when `installs/node` becomes unreadable (EACCES) must report exit 5, NOT removed.
    let eacces = env
        .mo()
        .env("PATH", &path)
        .env("FAKE_MISE_CHMOD_000", "1")
        .args([
            "app",
            "uninstall",
            "--manager",
            "mise",
            "--id",
            "node@22.14.0",
        ])
        .output()
        .unwrap();
    fs::set_permissions(
        mise_data.join("installs/node"),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    assert_eq!(eacces.status.code(), Some(5), "{}", text(&eacces));
    assert!(
        !stdout(&eacces).contains("Installation removed"),
        "unreadable installs dir must not claim Installation removed:\n{}",
        text(&eacces)
    );
    // P2 #14: post-write mise readback failure must NOT claim "No write executed".
    assert!(
        !stderr(&eacces).contains("No write executed"),
        "readback failure after write must not say No write executed:\n{}",
        text(&eacces)
    );
}

#[test]
fn round2_regressions_cross_manager_node_dsh_and_three_manager_codex() {
    let env = TestEnv::new("apps-r2-cross");
    let (brew_prefix, node_prefix, marker, base_path) = seed_brew_and_node_stubs(&env);
    env.write_exec("node/bin/pnpm", "#!/bin/sh\nexit 0\n");
    seed_formula(&brew_prefix, "homebrew/core", "node", "22.14.0");
    seed_formula(&brew_prefix, "homebrew/core", "dsh", "0.5.0");
    seed_formula(&brew_prefix, "homebrew/core", "codex", "0.20.0");
    seed_npm_pkg(&node_prefix, "codex", "0.20.0");
    let (mise_data, mise_log) = seed_fake_mise_node_and_codex(&env);
    env.write_exec(
        "xdg/data/mise/installs/npm-deepseek-ai-dsh/0.5.0/bin/dsh",
        "#!/bin/sh\nexit 0\n",
    );
    let path = format!("{}:{base_path}", env.bin.display());
    let run = |args: &[&str]| env.mo().env("PATH", &path).args(args).output().unwrap();

    // P1 #1: Homebrew + mise Node -> bare `app uninstall --id node` exits 3 (ambiguous), 0 writes.
    let node_amb = run(&["app", "uninstall", "--id", "node"]);
    assert_eq!(node_amb.status.code(), Some(3), "{}", text(&node_amb));
    assert!(!marker.exists() && !mise_log.exists());
    let node_brew = run(&[
        "app",
        "uninstall",
        "--manager",
        "homebrew",
        "--id",
        "node",
        "--preview",
    ]);
    assert!(
        node_brew.status.success() && stdout(&node_brew).contains("brew uninstall"),
        "{}",
        text(&node_brew)
    );

    // P1 #2: mise `npm:@deepseek-ai/dsh` + Homebrew `dsh` -> bare `app upgrade --id dsh` exits 3;
    // explicit `--id npm:@deepseek-ai/dsh --preview` targets mise.
    let dsh_amb = run(&["app", "upgrade", "--id", "dsh"]);
    assert_eq!(dsh_amb.status.code(), Some(3), "{}", text(&dsh_amb));
    let dsh_mise = run(&[
        "app",
        "upgrade",
        "--id",
        "npm:@deepseek-ai/dsh",
        "--preview",
    ]);
    assert!(
        dsh_mise.status.success() && stdout(&dsh_mise).contains("mise"),
        "{}",
        text(&dsh_mise)
    );

    // P2 #18: 3-manager (npm + brew + mise) exact ID `codex` picks npm; explicit Cellar `--scope` skips mise.
    let npm_pick = run(&["app", "upgrade", "--id", "codex", "--preview"]);
    assert!(
        npm_pick.status.success() && stdout(&npm_pick).contains("update -g --prefix"),
        "{}",
        text(&npm_pick)
    );
    let cellar = brew_prefix.join("Cellar").display().to_string();
    let brew_sc = run(&[
        "app",
        "upgrade",
        "--id",
        "codex",
        "--scope",
        &cellar,
        "--preview",
    ]);
    assert!(
        brew_sc.status.success() && stdout(&brew_sc).contains("brew upgrade"),
        "{}",
        text(&brew_sc)
    );

    // P1 #3: chmod 000 on mise `installs/aqua-openai-codex` stops `app upgrade --id codex` (0 brew writes).
    fs::remove_dir_all(node_prefix.join("lib/node_modules/codex")).unwrap();
    let codex_dir = mise_data.join("installs/aqua-openai-codex");
    fs::set_permissions(&codex_dir, fs::Permissions::from_mode(0o000)).unwrap();
    let blocked = run(&["app", "upgrade", "--id", "codex"]);
    fs::set_permissions(&codex_dir, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(blocked.status.code(), Some(4), "{}", text(&blocked));
    assert!(
        !marker.exists(),
        "unreadable mise agent dir must not fall through to brew"
    );
}

#[test]
fn round2_regressions_app_agent_json_and_mise_raw_scope() {
    let env = TestEnv::new("apps-r2-json");
    let (_, _, _, base_path) = seed_brew_and_node_stubs(&env);
    let _ = seed_fake_mise_node_and_codex(&env);
    let path = format!("{}:{base_path}", env.bin.display());
    let run = |args: &[&str]| env.mo().env("PATH", &path).args(args).output().unwrap();

    // The unversioned app alias resolves to the same agent as an exact mise selector.
    let show = run(&["app", "show", "codex", "--json"]);
    assert!(show.status.success(), "{}", text(&show));
    let doc: serde_json::Value = serde_json::from_slice(&show.stdout).unwrap();
    assert_eq!(doc["id"], "aqua:openai/codex");
    assert_eq!(doc["version"], "0.20.0");

    // P2 #11: `app ls --manager mise --json` emits raw `Scope` that round-trips to `--scope`.
    let ls = run(&["app", "ls", "--manager", "mise", "--json"]);
    assert!(ls.status.success(), "{}", text(&ls));
    let arr: serde_json::Value = serde_json::from_str(&stdout(&ls)).unwrap();
    let raw_scope = arr[0]["Scope"].as_str().unwrap();
    assert!(
        !raw_scope.starts_with("Install path ") && !raw_scope.starts_with("Global "),
        "mise JSON Scope must be raw path/scope, got: {raw_scope}"
    );
    let show = run(&[
        "app",
        "show",
        "--manager",
        "mise",
        "--id",
        arr[0]["ID"].as_str().unwrap(),
        "--scope",
        raw_scope,
        "--json",
    ]);
    assert!(
        show.status.success(),
        "round-trip --scope must succeed:\n{}",
        text(&show)
    );
}

#[test]
fn round3_p1_6_7_p2_16_mise_eacces_and_agent_versioned_uninstall() {
    use std::os::unix::fs::PermissionsExt as _;
    let env = TestEnv::new("apps-r3-mise");
    let (brew_prefix, _node_prefix, marker, base_path) = seed_brew_and_node_stubs(&env);
    seed_formula(&brew_prefix, "homebrew/core", "node", "22.14.0");
    seed_formula(&brew_prefix, "homebrew/core", "codex", "0.20.0");
    let (mise_data, mise_log) = seed_fake_mise_node_and_codex(&env);
    let path = format!("{}:{base_path}", env.bin.display());
    let run = |args: &[&str]| env.mo().env("PATH", &path).args(args).output().unwrap();

    // P1 #6: unreadable `mise/installs/node` blocks bare `app uninstall --id node` (exit 4, 0 brew writes),
    // while explicit `--manager homebrew --scope <cellar>` still works.
    let node_dir = mise_data.join("installs/node");
    fs::set_permissions(&node_dir, fs::Permissions::from_mode(0o111)).unwrap();
    let nb = run(&["app", "uninstall", "--id", "node"]);
    fs::set_permissions(&node_dir, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(nb.status.code(), Some(4), "{}", text(&nb));
    assert!(!marker.exists() && !mise_log.exists());
    let cellar = brew_prefix.join("Cellar").display().to_string();
    let exp = run(&[
        "app",
        "uninstall",
        "--manager",
        "homebrew",
        "--id",
        "node",
        "--scope",
        &cellar,
        "--preview",
    ]);
    assert!(exp.status.success(), "{}", text(&exp));

    // P1 #7: unreadable version subdir `installs/aqua-openai-codex/0.20.0` blocks `app upgrade --id codex` (exit 4, 0 brew writes).
    let ver_dir = mise_data.join("installs/aqua-openai-codex/0.20.0");
    fs::set_permissions(&ver_dir, fs::Permissions::from_mode(0o000)).unwrap();
    let ub = run(&["app", "upgrade", "--id", "codex"]);
    fs::set_permissions(&ver_dir, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(ub.status.code(), Some(4), "{}", text(&ub));
    assert!(!marker.exists() && !mise_log.exists());

    // P2 #16: `app uninstall --id codex` ambiguity candidates include `@0.20.0`, and `agent uninstall --id ... --preview` key includes `@0.20.0`.
    let amb = run(&["app", "uninstall", "--id", "codex"]);
    assert_eq!(amb.status.code(), Some(3), "{}", text(&amb));
    assert!(
        stderr(&amb).contains("--id aqua:openai/codex@0.20.0"),
        "{}",
        text(&amb)
    );
    let pv = run(&[
        "agent",
        "uninstall",
        "--id",
        "aqua:openai/codex@0.20.0",
        "--preview",
    ]);
    assert!(
        pv.status.success() && stdout(&pv).contains("aqua:openai/codex@0.20.0"),
        "{}",
        text(&pv)
    );

    // P2 #16 + P1 #7 readback: adding a sibling `0.21.0` while `0.20.0` stays reports `no change observed`;
    // making `0.20.0` unreadable during uninstall exits 5 (`readback unverified`).
    let mode_file = env.root.join("mise-rm.mode");
    fs::write(&mode_file, "add-sibling").unwrap();
    let v21 = mise_data.join("installs/aqua-openai-codex/0.21.0/bin/codex");
    env.write_exec(
        "bin/mise",
        &format!(
            "#!/bin/sh\nm=$(cat '{}')\nif [ \"$m\" = add-sibling ]; then mkdir -p '{}' && printf '#!/bin/sh\\nexit 0\\n' > '{}' && chmod 755 '{}'; else chmod 000 '{}'; fi\nexit 0\n",
            mode_file.display(),
            v21.parent().unwrap().display(),
            v21.display(),
            v21.display(),
            ver_dir.display(),
        ),
    );
    let sib = run(&["agent", "uninstall", "--id", "aqua:openai/codex@0.20.0"]);
    assert!(sib.status.success(), "{}", text(&sib));
    assert!(text(&sib).contains("no change observed"), "{}", text(&sib));
    fs::write(&mode_file, "chmod000").unwrap();
    let eac = run(&["agent", "uninstall", "--id", "aqua:openai/codex@0.20.0"]);
    fs::set_permissions(&ver_dir, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(eac.status.code(), Some(5), "{}", text(&eac));
    assert!(
        !text(&eac).contains("change observed · none"),
        "{}",
        text(&eac)
    );
}

#[test]
fn round3_p1_13_brew_install_rejects_cross_tap_receipt_on_readback() {
    let env = TestEnv::new("apps-r3-tap");
    let (brew_prefix, _, _, base_path) = seed_brew_and_node_stubs(&env);
    let cellar = brew_prefix.join("Cellar");
    // Override fake brew so `brew install --formula homebrew/core/demo` writes a receipt with `other/tap` instead.
    env.write_exec(
        "brew/bin/brew",
        &format!(
            "#!/bin/sh\nmkdir -p '{c}/demo/1.0'\nprintf '{{\"source\":{{\"tap\":\"other/tap\"}}}}' > '{c}/demo/1.0/INSTALL_RECEIPT.json'\nexit 0\n",
            c = cellar.display()
        ),
    );
    let out = env
        .mo()
        .env("PATH", &base_path)
        .args([
            "app",
            "install",
            "--manager",
            "homebrew",
            "--id",
            "homebrew/core/demo",
            "--scope",
            cellar.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(5), "{}", text(&out));
    assert!(
        text(&out).contains("readback unverified") && !text(&out).contains("Verified installation"),
        "{}",
        text(&out)
    );
}

#[test]
fn round4_p1_2_6_p2_17_user_agent_collision_mise_link_and_standalone_list() {
    let env = TestEnv::new("apps-r4-am");
    let (brew_prefix, _, _, base_path) = seed_brew_and_node_stubs(&env);
    let mise_data = env.root.join("mise-data");
    let mise_log = env.root.join("mise-writes.log");
    let brew_log = env.root.join("brew-writes.log");
    env.write_exec(
        "brew/bin/brew",
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nexit 0\n",
            brew_log.display()
        ),
    );
    env.write_exec(
        "bin/mise",
        &format!(
            "#!/bin/sh\ncase \"$*\" in *\" config ls \"*) printf '[]\\n' ;; *\" ls --current \"*) printf '[]\\n' ;; *\" ls \"*) printf '{{}}\\n' ;; *) printf '%s\\n' \"$*\" >> '{}'; exit 0 ;; esac\n",
            mise_log.display()
        ),
    );
    // Seed Homebrew `codex` + `node`, mise standalone `aqua:openai/codex@0.20.0`,
    // mise external symlink `installs/node/22.14.0`, and UserAgent `mise_id="codex"`.
    let cellar = brew_prefix.join("Cellar");
    for (pkg, ver) in [("codex", "1.0"), ("node", "20.1.0")] {
        fs::create_dir_all(cellar.join(format!("{pkg}/{ver}"))).unwrap();
        fs::write(
            cellar.join(format!("{pkg}/{ver}/INSTALL_RECEIPT.json")),
            r#"{"source":{"tap":"homebrew/core"}}"#,
        )
        .unwrap();
    }
    env.write_exec(
        "mise-data/installs/aqua-openai-codex/0.20.0/bin/codex",
        "#!/bin/sh\nexit 0\n",
    );
    let ext_node = env.root.join("ext-node");
    fs::create_dir_all(ext_node.join("bin")).unwrap();
    fs::create_dir_all(mise_data.join("installs/node")).unwrap();
    symlink(&ext_node, mise_data.join("installs/node/22.14.0")).unwrap();
    let cfg_dir = env.root.join("xdg/config/mo");
    fs::create_dir_all(&cfg_dir).unwrap();
    fs::write(
        cfg_dir.join("agents.json"),
        r#"{"schema_version":1,"agents":[{"name":"MyCodex","executable":"mycodex","mise_id":"codex"}]}"#,
    )
    .unwrap();
    let path = format!("{}:{base_path}", env.bin.display());
    let run = |args: &[&str]| {
        env.mo()
            .env("PATH", &path)
            .env("MISE_DATA_DIR", &mise_data)
            .args(args)
            .output()
            .unwrap()
    };

    // P1 #2: bare `codex` collides across UserAgent + BuiltinAgent + Homebrew -> exit 3, 0 writes;
    // exact `homebrew/core/codex` still resolves to Homebrew.
    for sub in ["show", "upgrade", "uninstall"] {
        let out = run(&["app", sub, "--id", "codex"]);
        assert_eq!(
            out.status.code(),
            Some(3),
            "app {sub} codex:\n{}",
            text(&out)
        );
    }
    assert!(!brew_log.exists() && !mise_log.exists());
    let brew_exact = run(&["app", "show", "--id", "homebrew/core/codex"]);
    assert!(brew_exact.status.success(), "{}", text(&brew_exact));

    // P1 #6a: external `mise link` node symlink is listed by `app ls --manager mise --json`
    // and blocks bare `app uninstall --id node` (exit 3, 0 brew writes).
    let mise_ls = run(&["app", "ls", "--manager", "mise", "--json"]);
    assert!(mise_ls.status.success(), "{}", text(&mise_ls));
    let jls: serde_json::Value = serde_json::from_str(&stdout(&mise_ls)).unwrap();
    let arr = jls.as_array().unwrap();
    assert!(arr.iter().any(|r| r["ID"] == "node@22.14.0"), "{jls}");
    // P2 #17a: `app ls --manager mise --json` also includes standalone agent `aqua:openai/codex@0.20.0`.
    assert!(
        arr.iter().any(|r| r["ID"] == "aqua:openai/codex@0.20.0"),
        "{jls}"
    );
    let ls_id = run(&["app", "ls", "--id", "aqua:openai/codex", "--json"]);
    let jid: serde_json::Value = serde_json::from_str(&stdout(&ls_id)).unwrap();
    assert!(
        jid.is_array() && jid[0]["ID"] == "aqua:openai/codex@0.20.0",
        "{jid}"
    );
    let bare_node = run(&["app", "uninstall", "--id", "node"]);
    assert_eq!(bare_node.status.code(), Some(3), "{}", text(&bare_node));
    assert!(!brew_log.exists() && !mise_log.exists());
}

#[test]
fn round4_p1_6b_12_p2_22_agent_chmod_nlink_node_exact_ver_and_missing_bin() {
    let env = TestEnv::new("apps-r4-ver");
    let (_, _, _, base_path) = seed_brew_and_node_stubs(&env);
    let mise_data = env.root.join("mise-data");
    let codex_bin = env.write_exec(
        "mise-data/installs/aqua-openai-codex/0.20.0/bin/codex",
        "#!/bin/sh\nexit 0\n",
    );
    let hardlink = env.root.join("codex-hardlink");
    let mode = env.root.join("rm.mode");
    env.write_exec(
        "bin/mise",
        &format!(
            r#"#!/bin/sh
m=$(cat '{m}')
if [ "$m" = chmod ]; then chmod 644 '{cb}'; else ln '{cb}' '{hl}'; fi
exit 0
"#,
            m = mode.display(),
            cb = codex_bin.display(),
            hl = hardlink.display(),
        ),
    );
    let path = format!("{}:{base_path}", env.bin.display());
    let run = |args: &[&str]| {
        env.mo()
            .env("PATH", &path)
            .env("MISE_DATA_DIR", &mise_data)
            .args(args)
            .output()
            .unwrap()
    };

    // P1 #6b: Agent binary chmod 0644 or extra hardlink (`nlink=2`) during uninstall -> exits 5 (never `none`).
    fs::write(&mode, "chmod").unwrap();
    let r_ch = run(&["agent", "uninstall", "--id", "aqua:openai/codex@0.20.0"]);
    fs::set_permissions(&codex_bin, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(r_ch.status.code(), Some(5), "{}", text(&r_ch));
    assert!(
        !text(&r_ch).contains("change observed · none"),
        "{}",
        text(&r_ch)
    );

    fs::write(&mode, "hardlink").unwrap();
    let r_hl = run(&["agent", "uninstall", "--id", "aqua:openai/codex@0.20.0"]);
    let _ = fs::remove_file(&hardlink);
    assert_eq!(r_hl.status.code(), Some(5), "{}", text(&r_hl));
}

#[test]
fn round4_p1_12_p2_22_node_exact_ver_readback_and_missing_binaries() {
    let env = TestEnv::new("apps-r4-npm");
    let mise_data = env.root.join("mise-data");
    env.write_exec(
        "mise-data/installs/aqua-openai-codex/0.20.0/bin/codex",
        "#!/bin/sh\nexit 0\n",
    );
    // P1 #12: `app install --manager npm --id demo@1.2.3` where stub installs `9.9.9` exits 5
    // mentioning both `1.2.3` and `9.9.9`; exact `1.2.3` exits 0; range `demo@^1.0.0` exits 0.
    let npm_pre = env.root.join("npm-pre");
    fs::create_dir_all(npm_pre.join("lib/node_modules")).unwrap();
    fs::create_dir_all(npm_pre.join("bin")).unwrap();
    let ver_file = env.root.join("npm.ver");
    env.write_exec(
        "npm-stub/bin/node",
        &format!(
            r#"#!/bin/sh
v=$(cat '{vf}')
mkdir -p '{pre}/lib/node_modules/demo'
printf '{{"name":"demo","version":"%s"}}' "$v" > '{pre}/lib/node_modules/demo/package.json'
exit 0
"#,
            vf = ver_file.display(),
            pre = npm_pre.display(),
        ),
    );
    fs::create_dir_all(env.root.join("npm-stub/lib/node_modules/npm/bin")).unwrap();
    let cli = env
        .root
        .join("npm-stub/lib/node_modules/npm/bin/npm-cli.js");
    fs::write(&cli, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&cli, fs::Permissions::from_mode(0o755)).unwrap();
    symlink(&cli, env.root.join("npm-stub/bin/npm")).unwrap();
    let npath = format!("{}:/usr/bin:/bin", env.root.join("npm-stub/bin").display());
    let run_npm = |id: &str| {
        env.mo()
            .env("PATH", &npath)
            .env("npm_config_prefix", &npm_pre)
            .args([
                "app",
                "install",
                "--manager",
                "npm",
                "--id",
                id,
                "--scope",
                npm_pre.to_str().unwrap(),
            ])
            .output()
            .unwrap()
    };
    fs::write(&ver_file, "9.9.9").unwrap();
    let mis = run_npm("demo@1.2.3");
    assert_eq!(mis.status.code(), Some(5), "{}", text(&mis));
    assert!(
        text(&mis).contains("1.2.3") && text(&mis).contains("9.9.9"),
        "{}",
        text(&mis)
    );
    fs::remove_dir_all(npm_pre.join("lib/node_modules/demo")).unwrap();
    let rng = run_npm("demo@^1.0.0");
    assert!(rng.status.success(), "{}", text(&rng));
    fs::remove_dir_all(npm_pre.join("lib/node_modules/demo")).unwrap();
    fs::write(&ver_file, "1.2.3").unwrap();
    let exact = run_npm("demo@1.2.3");
    assert!(exact.status.success(), "{}", text(&exact));

    // P2 #22: missing `npm` or `mise` exits 6.
    let miss_npm = std::process::Command::new(env!("CARGO_BIN_EXE_macops"))
        .env("HOME", &env.home)
        .env("PATH", "/usr/bin:/bin")
        .args([
            "app",
            "install",
            "--manager",
            "npm",
            "--id",
            "demo",
            "--scope",
            npm_pre.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(miss_npm.status.code(), Some(6), "{}", text(&miss_npm));
    let miss_mise = std::process::Command::new(env!("CARGO_BIN_EXE_macops"))
        .env("HOME", &env.home)
        .env("PATH", "/usr/bin:/bin")
        .env("MISE_DATA_DIR", &mise_data)
        .args([
            "app",
            "uninstall",
            "--manager",
            "mise",
            "--id",
            "aqua:openai/codex@0.20.0",
        ])
        .output()
        .unwrap();
    assert_eq!(miss_mise.status.code(), Some(6), "{}", text(&miss_mise));
}

fn register_codex_alias(env: &TestEnv) {
    env.write("xdg/config/mo/agents.json", r#"{"schema_version":1,"agents":[{"name":"My Tool","executable":"one","mise_id":"codex"}]}"#);
}

#[test]
fn registered_id_cannot_fall_back_to_builtin_even_when_missing() {
    let env = TestEnv::new("apps-registered-id");
    let (data, writes) = seed_fake_mise_node_and_codex(&env);
    register_codex_alias(&env);
    let (_, _, marker, base) = seed_brew_and_node_stubs(&env);
    env.write_exec("node/bin/pnpm", "#!/bin/sh\nexit 77\n");
    let path = format!("{}:{base}", env.bin.display());
    let run = |args: &[&str]| env.mo().env("PATH", &path).args(args).output().unwrap();
    let installed = data.join("installs/aqua-openai-codex/0.20.0/bin/codex");
    let user = data.join("installs/codex/1.0.0");
    env.write_exec(
        "bin/mise",
        &format!(
            r#"#!/bin/sh
case "$*" in
 *" ls "*) if [ -d "{0}" ]; then
    printf '%s\n' '{{"codex":[{{"version":"1.0.0","install_path":"{0}","installed":true}}]}}'
  else echo '{{}}'; fi ;;
 *) echo "$*" >>"{1}" ;;
esac
"#,
            user.display(),
            writes.display()
        ),
    );
    for state in ["absent", "PATH", "installed"] {
        if state == "PATH" {
            env.write_exec("bin/one", "#!/bin/sh\nexit 98\n");
        }
        if state == "installed" {
            env.write_exec(
                "xdg/data/mise/installs/codex/1.0.0/bin/one",
                "#!/bin/sh\nexit 98\n",
            );
        }
        for area in ["app", "agent"] {
            for (verb, id) in [("upgrade", "codex"), ("uninstall", "codex@0.20.0")] {
                for preview in [true, false] {
                    let mut args = vec![area, verb, "--id", id];
                    if preview {
                        args.push("--preview");
                    }
                    let out = run(&args);
                    assert_eq!(
                        out.status.code(),
                        Some(if area == "app" { 4 } else { 1 }),
                        "{state} {args:?} {}",
                        text(&out)
                    );
                    assert!(!writes.exists() && installed.exists());
                }
            }
            let out = run(&[area, "show", "--id", "codex", "--json"]);
            assert_eq!(
                out.status.success(),
                state != "absent",
                "{state} {area} {}",
                text(&out)
            );
            assert!(text(&out).contains("My Tool"), "{}", text(&out));
            assert!(!stdout(&out).contains("aqua:openai/codex"));
            let exact = run(&[
                area,
                "uninstall",
                "--id",
                "aqua:openai/codex@0.20.0",
                "--preview",
            ]);
            assert!(
                exact.status.success()
                    && stdout(&exact).contains("uninstall aqua:openai/codex@0.20.0"),
                "{}",
                text(&exact)
            );
        }
    }
    assert!(!writes.exists() && !marker.exists());
}

#[test]
fn exact_npm_and_registered_mise_id_are_ambiguous_for_all_app_actions() {
    let env = TestEnv::new("apps-exact-id");
    let (_, npm, marker, base) = seed_brew_and_node_stubs(&env);
    let (_, writes) = seed_fake_mise_node_and_codex(&env);
    seed_npm_pkg(&npm, "codex", "1.2.3");
    env.write_exec("node/bin/pnpm", "#!/bin/sh\nexit 77\n");
    let path = format!("{}:{base}", env.bin.display());
    let run = |args: &[&str]| env.mo().env("PATH", &path).args(args).output().unwrap();
    let ok = run(&["app", "upgrade", "--id", "codex", "--preview"]);
    assert!(
        ok.status.success() && stdout(&ok).contains("update -g --prefix"),
        "{}",
        text(&ok)
    );
    let show = run(&["app", "show", "--id", "codex", "--json"]);
    assert!(
        show.status.success() && stdout(&show).contains("npm"),
        "{}",
        text(&show)
    );
    register_codex_alias(&env);
    env.write_exec("bin/one", "#!/bin/sh\nexit 98\n");
    for verb in ["show", "upgrade", "uninstall"] {
        let out = run(&["app", verb, "--id", "codex"]);
        assert_eq!(out.status.code(), Some(3), "{verb} {}", text(&out));
        for expect in ["--manager npm --id codex", "--manager mise --id codex"] {
            assert!(stderr(&out).contains(expect), "{}", text(&out));
        }
        assert!(!marker.exists() && !writes.exists());
    }
    let selected = run(&["app", "upgrade", "--id", "codex", "--manager", "npm"]);
    assert_eq!(selected.status.code(), Some(77), "{}", text(&selected));
    assert_eq!(fs::read_to_string(marker).unwrap(), "node\n");
    assert!(
        stdout(&selected).contains("update -g --prefix") && stdout(&selected).contains("codex")
    );
    assert!(!writes.exists());
}

#[test]
fn linked_agent_counts_once_and_prevents_cross_manager_fallback() {
    let env = TestEnv::new("apps-agent-link");
    let (brew, _, marker, base) = seed_brew_and_node_stubs(&env);
    let (data, writes) = seed_fake_mise_node_and_codex(&env);
    let root = data.join("installs/aqua-openai-codex");
    let ext = env.root.join("ext");
    fs::rename(root.join("0.20.0"), &ext).unwrap();
    symlink(&ext, root.join("0.20.0")).unwrap();
    for name in ["0", "0.20", "latest"] {
        symlink("./0.20.0", root.join(name)).unwrap();
    }
    seed_formula(&brew, "homebrew/core", "codex", "0.20.0");
    let path = format!("{}:{base}", env.bin.display());
    let run = |args: &[&str]| env.mo().env("PATH", &path).args(args).output().unwrap();
    let a = run(&["agent", "show", "--id", "codex", "--json"]);
    assert!(a.status.success(), "{}", text(&a));
    let detail: serde_json::Value = serde_json::from_slice(&a.stdout).unwrap();
    let installs = detail["installs"].as_array().unwrap();
    assert_eq!(installs.len(), 1);
    assert_eq!(installs[0]["version"], "0.20.0");
    let list = run(&["app", "ls", "--manager", "mise", "--json"]);
    assert_eq!(
        stdout(&list).matches("aqua:openai/codex@").count(),
        1,
        "{}",
        text(&list)
    );
    let rm = run(&["app", "uninstall", "--id", "codex"]);
    assert_eq!(rm.status.code(), Some(3), "{}", text(&rm));
    assert!(stderr(&rm).contains("--id aqua:openai/codex@0.20.0"));
    fs::rename(&ext, env.root.join("moved")).unwrap();
    let stale = run(&["app", "uninstall", "--id", "codex"]);
    assert_eq!(stale.status.code(), Some(4), "{}", text(&stale));
    assert!(!marker.exists() && !writes.exists());
}

#[test]
fn exact_agent_version_filters_before_selection_and_actions_roundtrip() {
    let env = TestEnv::new("apps-agent-version");
    let (data, writes) = seed_fake_mise_node_and_codex(&env);
    env.write_exec(
        "xdg/data/mise/installs/aqua-openai-codex/0.21.0/bin/codex",
        "#!/bin/sh\nexit 0\n",
    );
    env.write_exec(
        "xdg/data/mise/installs/npm-deepseek-ai-dsh/0.10.0/bin/dsh",
        "#!/bin/sh\nexit 0\n",
    );
    let id = "aqua:openai/codex@0.21.0";
    let bare = env.run(&["app", "uninstall", "--id", "codex@0.21.0", "--preview"]);
    assert!(
        bare.status.success() && stdout(&bare).contains(id),
        "{}",
        text(&bare)
    );
    let amb = env.run(&["app", "uninstall", "--id", "codex"]);
    assert_eq!(amb.status.code(), Some(3), "{}", text(&amb));
    let show = env.run(&[
        "app",
        "show",
        "--manager",
        "mise",
        "--scope",
        "global",
        "--id",
        id,
        "--json",
    ]);
    let detail: serde_json::Value = serde_json::from_slice(&show.stdout).unwrap();
    for (verb, expected) in [("upgrade", "aqua:openai/codex"), ("uninstall", id)] {
        let key = &detail["action_targets"][verb];
        assert_eq!(key["id"], expected, "{detail}");
        let pv = env.run(&[
            "app",
            verb,
            "--manager",
            key["manager"].as_str().unwrap(),
            "--scope",
            key["scope"].as_str().unwrap(),
            "--id",
            key["id"].as_str().unwrap(),
            "--preview",
        ]);
        assert!(
            pv.status.success() && stdout(&pv).contains(expected),
            "{}",
            text(&pv)
        );
    }
    let dsh = env.run(&[
        "app",
        "uninstall",
        "--id",
        "npm:@deepseek-ai/dsh@0.10.0",
        "--preview",
    ]);
    assert!(
        dsh.status.success() && stdout(&dsh).contains("npm:@deepseek-ai/dsh@0.10.0"),
        "{}",
        text(&dsh)
    );
    let versioned = env.run(&["app", "upgrade", "--id", id]);
    assert!(!versioned.status.success() && !writes.exists());
    let out = env.run(&["app", "uninstall", "--id", "codex@0.21.0"]);
    assert!(out.status.success(), "{}", text(&out));
    let called = fs::read_to_string(writes).unwrap();
    assert!(
        called
            .trim()
            .ends_with("--no-config uninstall aqua:openai/codex@0.21.0"),
        "{called}"
    );
    assert_eq!(called.lines().count(), 1);
    assert!(
        data.join("installs/aqua-openai-codex/0.20.0/bin/codex")
            .is_file()
    );
}

#[test]
fn missing_mise_binary_does_not_hide_an_installed_alias_from_brew_selection() {
    let env = TestEnv::new("agent-missing-mise");
    let (_, _, log, path) = seed_brew_and_node_stubs(&env);
    env.write(
        "brew/Cellar/codex/1.2.3/INSTALL_RECEIPT.json",
        r#"{"source":{"tap":"homebrew/core"}}"#,
    );
    let run = |args: &[&str]| env.mo().env("PATH", &path).args(args).output().unwrap();
    let solo = run(&["app", "uninstall", "--id", "codex", "--preview"]);
    assert!(
        solo.status.success() && stdout(&solo).contains("brew uninstall"),
        "{}",
        text(&solo)
    );
    let exe = env.write_exec(
        "xdg/data/mise/installs/aqua-openai-codex/0.20.0/bin/codex",
        "#!/bin/sh\nexit 83\n",
    );
    for verb in ["uninstall", "upgrade", "show"] {
        let both = run(&["app", verb, "--id", "codex"]);
        assert_eq!(both.status.code(), Some(3), "{verb} {}", text(&both));
        assert!(
            stderr(&both).contains("homebrew/core/codex")
                && stderr(&both).contains("aqua:openai/codex")
        );
    }
    assert!(!log.exists() && exe.is_file());
    let exact = run(&[
        "app",
        "uninstall",
        "--manager",
        "homebrew",
        "--id",
        "homebrew/core/codex",
    ]);
    assert_eq!(exact.status.code(), Some(77), "{}", text(&exact));
    assert_eq!(fs::read_to_string(log).unwrap(), "brew\n");
    assert!(exe.is_file());
}

#[test]
fn prop_registered_agent_and_npm_routing_never_falls_back() {
    for (registered, npm_present, brew_present) in [
        (true, false, false),
        (true, true, false),
        (true, false, true),
        (false, true, true),
    ] {
        check_prop(
            "exact agent vs npm",
            0x5013,
            4,
            |r| (r.range(3), (r.range(999), r.bool())),
            |&(which, (patch, visible))| {
                let env = TestEnv::new("app-routes");
                let (brew, npm, marker, base) = seed_brew_and_node_stubs(&env);
                let (exe, dir) = [
                    ("codex", "aqua-openai-codex"),
                    ("kimi", "http-kimi"),
                    ("dsh", "npm-deepseek-ai-dsh"),
                ][which];
                if brew_present {
                    seed_formula(&brew, "homebrew/core", exe, "1.0.0");
                }
                if npm_present {
                    seed_npm_pkg(&npm, exe, "1.0.0");
                }
                if registered {
                    env.write("xdg/config/mo/agents.json",&format!(r#"{{"schema_version":1,"agents":[{{"name":"Custom","executable":"own","mise_id":"{exe}"}}]}}"#));
                    if visible {
                        env.write_exec("bin/own", "#!/bin/sh\nexit 91\n");
                    }
                }
                let version = format!("2.1.{patch}");
                let installed = env.write_exec(
                    &format!("xdg/data/mise/installs/{dir}/{version}/bin/{exe}"),
                    "#!/bin/sh\nexit 91\n",
                );
                env.write_exec(
                    "bin/mise",
                    r#"#!/bin/sh
case "$*" in *" ls "*) echo '{}';; *) echo "$*" >> "$HOME/writes";; esac
"#,
                );
                let path = format!("{}:{base}", env.bin.display());
                let run = |args: &[&str]| env.mo().env("PATH", &path).args(args).output().unwrap();
                let verb = if visible { "upgrade" } else { "uninstall" };
                let result = run(&["app", verb, "--id", exe]);
                let (expected, log) = if !registered {
                    (77, "node\n")
                } else if npm_present || brew_present {
                    (3, "")
                } else {
                    (4, "")
                };
                let observed = fs::read_to_string(&marker).unwrap_or_default();
                if result.status.code() != Some(expected) || observed != log {
                    return Err(format!(
                        "expected {expected} / {log:?}, got {observed:?} {result:?}"
                    ));
                }
                if registered {
                    let scoped = run(&["agent", "uninstall", "--id", &format!("{exe}@{version}")]);
                    if scoped.status.success() {
                        return Err(text(&scoped));
                    }
                }
                if !installed.exists() || env.home.join("writes").exists() {
                    return Err(text(&result));
                }
                Ok(())
            },
        );
    }
}

#[test]
fn prop_linked_agent_versions_round_trip_without_aliases() {
    check_prop(
        "versioned agent",
        0x5416,
        8,
        |r| (r.bool(), (r.range(60), r.range(4))),
        |&(scoped, (minor, count))| {
            use serde_json::{Value, json};
            let (exe, id, dir) = if scoped {
                ("dsh", "npm:@deepseek-ai/dsh", "npm-deepseek-ai-dsh")
            } else {
                ("codex", "aqua:openai/codex", "aqua-openai-codex")
            };
            let env = TestEnv::new("agent-links");
            let (brew, _, marker, base) = seed_brew_and_node_stubs(&env);
            seed_formula(&brew, "homebrew/core", exe, "2.0.0");
            let rel = format!("xdg/data/mise/installs/{dir}");
            let root = env.root.join(&rel);
            let v = format!("2.{minor}.1");
            let key = format!("{id}@{v}");
            env.write_exec(&format!("{rel}/1.0.0/bin/{exe}"), "#!/bin/sh\n");
            env.write_exec(&format!("external/bin/{exe}"), "#!/bin/sh\n");
            symlink(env.root.join("external"), root.join(&v)).unwrap();
            for n in 0..=count {
                symlink(format!("./{v}"), root.join(format!("{}", n + 2))).unwrap();
            }
            env.write_exec(
                "bin/mise",
                r#"#!/bin/sh
case "$*" in *" ls "*) echo '[]';; *) echo "$*" >> "$HOME/log"; exit 71;; esac
"#,
            );
            let path = format!("{}:{base}", env.bin.display());
            let run = |args: &[&str]| env.mo().env("PATH", &path).args(args).output().unwrap();
            let cellar = brew.join("Cellar");
            let scoped = run(&[
                "app",
                "upgrade",
                "--id",
                exe,
                "--scope",
                cellar.to_str().unwrap(),
                "--json",
            ]);
            let scoped_doc: Value =
                serde_json::from_slice(&scoped.stdout).map_err(|_| text(&scoped))?;
            if !scoped.status.success()
                || scoped_doc["manager"] != "homebrew"
                || scoped_doc["scope"] != json!(cellar)
            {
                return Err(text(&scoped));
            }
            let amb = run(&["app", "uninstall", "--id", exe]);
            if amb.status.code() != Some(3) || stderr(&amb).matches(&key).count() != 1 {
                return Err(text(&amb));
            }
            let show = run(&["app", "show", "--manager", "mise", "--id", &key, "--json"]);
            let doc: Value =
                serde_json::from_slice(&show.stdout).map_err(|e| format!("{e} {show:?}"))?;
            for (verb, target) in [("upgrade", id), ("uninstall", key.as_str())] {
                let actual = &doc["action_targets"][verb];
                if *actual != json!({"manager":"mise","scope":"global","id":target}) {
                    return Err(doc.to_string());
                }
                let pv = run(&[
                    "app",
                    verb,
                    "--manager",
                    "mise",
                    "--scope",
                    "global",
                    "--id",
                    target,
                    "--preview",
                ]);
                if !pv.status.success() || !stdout(&pv).contains(target) {
                    return Err(text(&pv));
                }
            }
            let out = run(&["app", "uninstall", "--id", &format!("{exe}@{v}")]);
            let log = fs::read_to_string(env.home.join("log")).unwrap_or_default();
            if out.status.code() != Some(71)
                || marker.exists()
                || log.lines().count() != 1
                || !log.ends_with(&format!("--no-config uninstall {key}\n"))
            {
                return Err(format!("wrong dispatch {log:?} {out:?}"));
            }
            Ok(())
        },
    );
}

#[test]
fn prop_install_readback_matches_selected_tap_or_exact_version() {
    for manager in ["npm", "pnpm", "homebrew"] {
        check_prop(
            manager,
            0x4312,
            4,
            |r| (r.range(999), (r.bool(), r.bool())),
            |&(patch, (mismatch, tagged))| {
                let env = TestEnv::new("native-readback");
                let (brew, npm, _, path) = seed_brew_and_node_stubs(&env);
                let name = format!("@owner/tool{patch}");
                let version = format!("1.2.{patch}-rc.1");
                let got = if mismatch { "2.0.0" } else { &version };
                let v = if tagged { "v" } else { "" };
                let spec = format!("{name}@{v}{version}");
                let stage = env.root.join("stage");
                let (program, scope, id) = match manager {
                    "homebrew" => {
                        let tap = if mismatch { "other/tap" } else { "owner/tap" };
                        seed_formula(&stage, tap, &format!("tool{patch}"), "1.2.3");
                        (
                            "brew/bin/brew",
                            brew.join("Cellar"),
                            format!("owner/tap/tool{patch}"),
                        )
                    }
                    "npm" => {
                        seed_npm_pkg(&stage, &name, got);
                        ("node/bin/node", npm, spec)
                    }
                    _ => {
                        let root = env.root.join("xdg/data/pnpm");
                        fs::create_dir_all(root.join("bin")).unwrap();
                        let layout = stage.join("global/v11");
                        let data = layout.join("group/node_modules").join(&name);
                        fs::create_dir_all(&data).unwrap();
                        fs::write(
                            data.join("package.json"),
                            format!(r#"{{"name":"{name}","version":"{got}"}}"#),
                        )
                        .unwrap();
                        fs::write(
                            layout.join("group/package.json"),
                            format!(r#"{{"dependencies":{{"{name}":"{got}"}}}}"#),
                        )
                        .unwrap();
                        symlink("group", layout.join("active")).unwrap();
                        ("node/bin/pnpm", root.join("global/v11"), spec)
                    }
                };
                let destination = match manager {
                    "homebrew" => brew,
                    "npm" => scope.clone(),
                    _ => env.root.join("xdg/data/pnpm"),
                };
                env.write_exec(
                    program,
                    &format!(
                        "#!/bin/sh\nset -eu\necho \"$*\" >> \"$HOME/log\"\nmv '{}'/* '{}'/\n",
                        stage.display(),
                        destination.display()
                    ),
                );
                let out = env
                    .mo()
                    .env("PATH", &path)
                    .args([
                        "app",
                        "install",
                        "--manager",
                        manager,
                        "--scope",
                        scope.to_str().unwrap(),
                        "--id",
                        &id,
                    ])
                    .output()
                    .unwrap();
                let log = fs::read_to_string(env.home.join("log")).unwrap_or_default();
                let expected = if mismatch { 5 } else { 0 };
                if out.status.code() != Some(expected)
                    || log.lines().count() != 1
                    || !log.ends_with(&format!(" {id}\n"))
                {
                    return Err(format!(
                        "{manager} {id} expected {expected}, got {log:?} {out:?}"
                    ));
                }
                if manager == "pnpm" {
                    let key = format!("团队{patch}");
                    env.write("xdg/config/pnpm/config.yaml", &format!("{key}: abc\n"));
                    let listed = env
                        .mo()
                        .env("PATH", &path)
                        .args(["app", "ls", "--manager", "pnpm"])
                        .output()
                        .unwrap();
                    if listed.status.code().is_none()
                        || !stderr(&listed).contains(&key)
                        || fs::read_to_string(env.home.join("log")).unwrap_or_default() != log
                    {
                        return Err(text(&listed));
                    }
                }
                Ok(())
            },
        );
    }
}

#[test]
fn prop_node_uninstall_is_exact_and_keeps_declared_requests() {
    check_prop(
        "Node uninstall",
        0xC206,
        8,
        |r| (r.range(30), r.range(100)),
        |&(major, patch)| {
            let env = TestEnv::new("node-exact");
            let (brew, _, marker, base) = seed_brew_and_node_stubs(&env);
            let major = major + 10;
            let version = format!("{major}.1.{patch}");
            let id = format!("node@{version}");
            seed_formula(&brew, "homebrew/core", "node", &version);
            let parent = "xdg/data/mise/installs/node";
            let target = env.write(&format!("{parent}/{version}/bin/node"), "");
            let other = env.write(&format!("{parent}/{version}0/bin/node"), "");
            symlink(
                format!("./{version}"),
                env.root.join(parent).join(major.to_string()),
            )
            .unwrap();
            let literal = format!("[tools]\nnode='{major}'\n");
            let cfg = env.write("xdg/config/mise/config.toml", &literal);
            env.write_exec("bin/mise",r#"#!/bin/sh
case "$*" in
 *"config ls --json"*) printf '[{"path":"%s/mise/config.toml","tools":["node"],"override":false}]\n' "$XDG_CONFIG_HOME";;
 *"ls --current"*) echo '[]';;
 *"uninstall"*) echo "$*" >> "$HOME/log"; mv "$XDG_DATA_HOME/mise/installs/node/${4#node@}" "$HOME/removed";;
 *) exit 98;;
esac
"#);
            let path = format!("{}:{base}", env.bin.display());
            let run = |args: &[&str]| env.mo().env("PATH", &path).args(args).output().unwrap();
            let log = env.home.join("log");
            let alias = format!("node@{major}");
            for (args, code) in [
                (vec!["app", "uninstall", "--id", "node"], 3),
                (vec!["app", "uninstall", &id], 2),
                (
                    vec!["app", "uninstall", "--manager", "mise", "--id", &alias],
                    4,
                ),
            ] {
                let out = run(&args);
                if out.status.code() != Some(code)
                    || log.exists()
                    || marker.exists()
                    || !target.exists()
                {
                    return Err(format!("{args:?} expected {code}, got {out:?}"));
                }
            }
            let out = run(&["app", "uninstall", "--manager", "mise", "--id", &id]);
            let called = fs::read_to_string(log).unwrap_or_default();
            let expected = format!("--cd {} uninstall {id}\n", env.work.display());
            if !out.status.success()
                || called != expected
                || marker.exists()
                || target.exists()
                || !other.exists()
                || fs::read_to_string(cfg).unwrap_or_default() != literal
            {
                return Err(format!(
                    "expected {expected:?}, observed {called:?} {out:?}"
                ));
            }
            Ok(())
        },
    );
}

const MISE_DENY_ON_WRITE: &str = r#"#!/bin/sh
case "$*" in
 *"config ls --json"*) printf '[{"path":"%s/mise/config.toml","tools":["node"],"override":false}]\n' "$XDG_CONFIG_HOME";;
 *" ls "*) echo '[]';;
 *) [ "$1" = --cd ] && [ "$2" = "$PWD" ] || exit 97
    shift 2; echo "$*" >> "$HOME/writes"; chmod "$MODE" "$DENIED";;
esac
"#;

#[test]
fn prop_mise_unreadable_installations_block_fallback_and_require_readback() {
    for (tool, depth, mode) in [
        ("node", 0, 0o111),
        ("node", 0, 0),
        ("codex", 0, 0),
        ("codex", 1, 0),
        ("codex", 2, 0),
    ] {
        check_prop(
            &format!("unreadable {tool} depth={depth} mode={mode:o}"),
            0xD107,
            3,
            |r| (r.range(100), r.range(1000)),
            |&(minor, patch)| {
                let env = TestEnv::new("mise-permissions");
                let (brew, _, marker, base) = seed_brew_and_node_stubs(&env);
                let version = format!("22.{minor}.{patch}");
                seed_formula(&brew, "homebrew/core", tool, &version);
                let node = tool == "node";
                let (name, dir, verb) = if node {
                    ("node", "node", "uninstall")
                } else {
                    ("aqua:openai/codex", "aqua-openai-codex", "upgrade")
                };
                let parent = format!("xdg/data/mise/installs/{dir}");
                let file = env.write_exec(
                    &format!("{parent}/{version}/bin/{tool}"),
                    "#!/bin/sh\nexit 90\n",
                );
                let root = env.root.join(&parent);
                let denied = &[
                    root.clone(),
                    root.join(&version),
                    root.join(&version).join("bin"),
                ][depth];
                let writes = env.home.join("writes");
                env.write("xdg/config/mise/config.toml", "[tools]\nnode='22'\n");
                env.write_exec("bin/mise", MISE_DENY_ON_WRITE);
                let run = |args: &[&str]| {
                    let out = env
                        .mo()
                        .env("PATH", format!("{}:{base}", env.bin.display()))
                        .env("MODE", format!("{mode:o}"))
                        .env("DENIED", denied)
                        .args(args)
                        .output()
                        .unwrap();
                    fs::set_permissions(denied, fs::Permissions::from_mode(0o700)).unwrap();
                    out
                };
                let args = ["app", verb, "--id", tool];
                let ambiguous = run(&args);
                fs::set_permissions(denied, fs::Permissions::from_mode(mode)).unwrap();
                let refused = run(&args);
                if ambiguous.status.code() != Some(3)
                    || refused.status.code() != Some(4)
                    || marker.exists()
                    || writes.exists()
                {
                    return Err(format!("before launch: {ambiguous:?} {refused:?}"));
                }
                let id = format!("{name}@{version}");
                let native = if node {
                    format!("uninstall {id}")
                } else {
                    format!("--no-config uninstall {id}")
                };
                let mut expected = String::new();
                // Search-only permissions still allow a direct stat of the exact Node version.
                let visible = mode == 0o111;
                for domain in ["app", "agent"].into_iter().take(if node { 1 } else { 2 }) {
                    let out = run(&[domain, "uninstall", "--manager", "mise", "--id", &id]);
                    let log = fs::read_to_string(&writes).unwrap_or_default();
                    expected.push_str(&native);
                    expected.push('\n');
                    let msg = text(&out);
                    if out.status.code() != Some(if visible { 0 } else { 5 })
                        || msg.contains("Installation still present") != visible
                        || log != expected
                        || marker.exists()
                        || !file.exists()
                        || [
                            "Installation removed",
                            "change observed · none",
                            "No write executed",
                        ]
                        .iter()
                        .any(|s| msg.contains(s))
                    {
                        return Err(format!("after {domain} write: {out:?} {log:?}"));
                    }
                }
                Ok(())
            },
        );
    }
}

#[test]
fn prop_missing_native_program_is_distinct_from_plan_refusal() {
    check_prop(
        "missing program vs duplicate declarations",
        0xD422,
        6,
        |r| (r.range(30), (r.range(100), r.bool())),
        |&(n, (patch, js))| {
            let env = TestEnv::new("missing-native");
            let major = 10 + n;
            let version = format!("{major}.1.{patch}");
            let codex = format!("aqua:openai/codex@{version}");
            let node = format!("node@{version}");
            let pkg = format!("example-{patch}");
            let target = env.write_exec(
                &format!("xdg/data/mise/installs/aqua-openai-codex/{version}/bin/codex"),
                "#!/bin/sh\nexit 90\n",
            );
            let installed = env.write(&format!("xdg/data/mise/installs/node/{version}/.keep"), "");
            for args in [
                vec![
                    "app",
                    "install",
                    "--manager",
                    "npm",
                    "--scope",
                    "global",
                    "--id",
                    &pkg,
                ],
                vec!["app", "uninstall", "--manager", "mise", "--id", &node],
                vec!["agent", "uninstall", "--id", &codex],
                vec!["app", "uninstall", "--manager", "mise", "--id", &codex],
            ] {
                let out = env.mo().env("PATH", &env.bin).args(&args).output().unwrap();
                if out.status.code() != Some(6) || !target.exists() || !installed.exists() {
                    return Err(format!("missing tool {args:?} {out:?}"));
                }
            }
            let alias = if js { "nodejs" } else { "'core:node'" };
            let contents = format!("[tools]\nnode='{major}'\n{alias}='{}'\n", major + 1);
            let config = env.write("work/mise.toml", &contents);
            env.write_exec("bin/mise",r#"#!/bin/sh
case "$*" in
 *"config ls --json"*) printf '[{"path":"%s/mise.toml","tools":["node"],"override":false}]\n' "$PWD";;
 *" ls "*) echo '[]';;
 *) echo "$*" >> "$HOME/writes";;
esac
"#);
            let out = env.run(&[
                "app",
                "unuse",
                "--manager",
                "mise",
                "--scope",
                "project",
                "--id",
                &format!("node@{major}"),
            ]);
            if out.status.code() != Some(4)
                || !text(&out).contains("Removing config requests is not supported")
                || env.home.join("writes").exists()
                || fs::read_to_string(config).unwrap_or_default() != contents
            {
                return Err(format!("plan refusal {out:?}"));
            }
            Ok(())
        },
    );
}

#[test]
fn prop_global_unuse_never_requires_or_targets_a_project() {
    check_prop(
        "global request without a caller",
        0xD020,
        6,
        |r| (r.range(30), r.range(100)),
        |&(n, patch)| {
            let env = TestEnv::new("unuse-global");
            let (_, writes) = seed_fake_mise_node_and_codex(&env);
            let version = format!("{}.{patch}.0", 10 + n);
            let id = format!("node@{version}");
            let contents = format!("[tools]\nnode='{version}'\n");
            let global = env.write("xdg/config/mise/config.toml", &contents);
            let project = env.write("work/mise.toml", &contents);
            let args = [
                "app",
                "unuse",
                "--manager",
                "mise",
                "--id",
                &id,
                "--scope",
                "global",
                "--preview",
                "--json",
            ];
            for prefix in [vec![], vec!["--caller-dir=-"]] {
                let out = env.mo().args(&prefix).args(args).output().unwrap();
                let doc: serde_json::Value =
                    serde_json::from_slice(&out.stdout).map_err(|_| text(&out))?;
                let cwd = doc["cwd"].as_str().ok_or_else(|| text(&out))?;
                let expected = serde_json::json!([
                    "mise",
                    "--cd",
                    cwd,
                    "unuse",
                    "--no-prune",
                    "--path",
                    global,
                    id
                ]);
                if !out.status.success()
                    || doc["argv"] != expected
                    || !Path::new(cwd).starts_with(&env.tmp)
                    || writes.exists()
                    || [&global, &project]
                        .iter()
                        .any(|p| fs::read_to_string(p).unwrap_or_default() != contents)
                {
                    return Err(format!("preview {prefix:?} {out:?}"));
                }
            }
            let link = env.work.join("mise.toml");
            let unused = global.with_file_name("never-loaded.toml");
            fs::rename(&link, &unused).unwrap();
            symlink(&unused, &link).unwrap();
            fs::write(&global, "[tools]\nnode='1'\n").unwrap();
            env.write_exec(
                "bin/mise",
                r#"#!/bin/sh
case "$*" in
 *"config ls --json"*)
    case "$*" in *"--cd $PROJECT "*) echo project >> "$HOME/views"; source="$PROJECT/mise.toml";;
    *) echo global >> "$HOME/views"; source="$XDG_CONFIG_HOME/mise/config.toml";; esac
    printf '[{"path":"%s","tools":["node"],"override":false}]\n' "$source";;
 *" ls "*) echo '[]';;
 *) echo "$*" >> "$HOME/writes";;
esac
"#,
            );
            let denied = env
                .mo()
                .env("PROJECT", &env.work)
                .arg("--project-dir")
                .arg(&env.work)
                .args(&args[..8])
                .output()
                .unwrap();
            let views = fs::read_to_string(env.home.join("views")).unwrap_or_default();
            if denied.status.code() != Some(4)
                || !views.contains("global")
                || !views.contains("project")
                || env.home.join("writes").exists()
                || fs::read_to_string(unused).unwrap_or_default() != contents
            {
                return Err(format!("{views:?} {denied:?}"));
            }
            Ok(())
        },
    );
}

#[test]
fn prop_exact_native_id_and_manager_filter_precede_agent_alias_choices() {
    check_prop(
        "filter before picker",
        1023,
        8,
        |r| (r.range(3), r.range(999)),
        |&(which, patch)| {
            let env = TestEnv::new("cross-name");
            let (_, node, marker, path) = seed_brew_and_node_stubs(&env);
            let (exe, id, dir) = [
                ("codex", "aqua:openai/codex", "aqua-openai-codex"),
                ("kimi", "http:kimi", "http-kimi"),
                ("dsh", "npm:@deepseek-ai/dsh", "npm-deepseek-ai-dsh"),
            ][which];
            seed_npm_pkg(&node, exe, "1.0.0");
            let ver = format!("1.2.{patch}");
            env.write_exec(
                &format!("xdg/data/mise/installs/{dir}/{ver}/bin/{exe}"),
                "#!/bin/sh\nexit 88\n",
            );
            env.write_exec("bin/custom", "#!/bin/sh\nexit 91\n");
            env.write("xdg/config/mo/agents.json",&serde_json::json!({"schema_version":1,"agents":[{"name":exe,"executable":"custom"}]}).to_string());
            let run = |args: &[&str]| {
                env.mo()
                    .env("PATH", format!("{}:{path}", env.bin.display()))
                    .args(args)
                    .output()
                    .unwrap()
            };
            for entry in ["app", "agent"] {
                let out = run(&[
                    entry,
                    "show",
                    exe,
                    "--manager",
                    "mise",
                    "--scope",
                    "global",
                    "--json",
                ]);
                let doc: serde_json::Value =
                    serde_json::from_slice(&out.stdout).map_err(|_| text(&out))?;
                if !out.status.success() || doc["id"] != id || doc["version"] != ver {
                    return Err(text(&out));
                }
            }
            for verb in ["uninstall", "upgrade"] {
                let out = run(&["app", verb, "--id", exe, "--json"]);
                let doc: serde_json::Value =
                    serde_json::from_slice(&out.stdout).map_err(|_| text(&out))?;
                if !out.status.success()
                    || doc["manager"] != "npm"
                    || doc["id"] != exe
                    || marker.exists()
                {
                    return Err(text(&out));
                }
            }
            let out = run(&["app", "uninstall", "--id", exe]);
            if out.status.code() != Some(77)
                || fs::read_to_string(marker).as_deref().ok() != Some("node\n")
            {
                return Err(text(&out));
            }
            Ok(())
        },
    );
}

#[test]
fn prop_single_node_installation_requires_exact_id_and_scope_roundtrips() {
    check_prop(
        "sole Node version",
        0xD006,
        5,
        |r| (r.range(20), r.range(999)),
        |&(n, k)| {
            let env = TestEnv::new("only-node");
            let (data, log) = seed_fake_mise_node_and_codex(&env);
            let version = format!("{}.1.{k}", 10 + n);
            let id = format!("node@{version}");
            let root = data.join("installs/node");
            let target = root.join(&version);
            fs::rename(root.join("22.14.0"), &target).unwrap();
            let request = env.root.join("xdg/config/mise/config.toml");
            for (args, code) in [(vec!["--id", "node"], 4), (vec![&id], 2)] {
                let out = env
                    .mo()
                    .args(["app", "uninstall", "--manager", "mise"])
                    .args(args)
                    .output()
                    .unwrap();
                if out.status.code() != Some(code) || log.exists() {
                    return Err(text(&out));
                }
            }
            for lang in ["zh", "en"] {
                let list = env.run(&["--lang", lang, "app", "ls", "--manager", "mise", "--json"]);
                let rows: Vec<serde_json::Value> =
                    serde_json::from_slice(&list.stdout).map_err(|_| text(&list))?;
                for (key, scope, verb) in [
                    (id.as_str(), &target, "uninstall"),
                    ("node@22", &request, "unuse"),
                ] {
                    let row = rows
                        .iter()
                        .find(|r| r["ID"] == key)
                        .ok_or_else(|| text(&list))?;
                    if row["Scope"] != serde_json::json!(scope) || row["Manager"] != "mise" {
                        return Err(row.to_string());
                    }
                    let out = env.run(&[
                        "app",
                        verb,
                        "--manager",
                        "mise",
                        "--scope",
                        scope.to_str().unwrap(),
                        "--id",
                        key,
                        "--json",
                    ]);
                    let doc: serde_json::Value =
                        serde_json::from_slice(&out.stdout).map_err(|_| text(&out))?;
                    if !out.status.success()
                        || doc["scope"] != row["Scope"]
                        || doc["id"] != key
                        || log.exists()
                    {
                        return Err(text(&out));
                    }
                }
            }
            let (brew, _, marker, base) = seed_brew_and_node_stubs(&env);
            seed_formula(&brew, "homebrew/core", "node", &version);
            let external = env.root.join("linked");
            fs::rename(&target, &external).unwrap();
            symlink(&external, &target).unwrap();
            let out = env
                .mo()
                .env("PATH", format!("{}:{base}", env.bin.display()))
                .args(["app", "uninstall", "--id", "node"])
                .output()
                .unwrap();
            if out.status.code() != Some(3)
                || !stderr(&out).contains(&id)
                || marker.exists()
                || log.exists()
            {
                return Err(text(&out));
            }
            Ok(())
        },
    );
}

#[test]
fn prop_standalone_agent_lists_and_readback_survive_sibling_changes() {
    check_prop(
        "standalone agent",
        0xD417,
        5,
        |r| (r.range(999), r.bool()),
        |&(patch, dsh)| {
            let env = TestEnv::new("standalone");
            let (exe, id, dir) = if dsh {
                ("dsh", "npm:@deepseek-ai/dsh", "npm-deepseek-ai-dsh")
            } else {
                ("codex", "aqua:openai/codex", "aqua-openai-codex")
            };
            let v = format!("2.0.{patch}");
            let key = format!("{id}@{v}");
            let root = format!("xdg/data/mise/installs/{dir}");
            let bin = env.write_exec(&format!("{root}/{v}/bin/{exe}"), "#!/bin/sh\nexit 77\n");
            let other = env.root.join(root).join(format!("3.0.{patch}/bin/{exe}"));
            env.write("xdg/config/mo/agents.json",r#"{"schema_version":1,"agents":[{"name":"Test","executable":"example","mise_id":"user:test"}]}"#);
            env.write_exec(
                "bin/mise",
                r#"#!/bin/sh
case "$*" in
 *" ls "*) echo '[]';;
 *" uninstall "*) echo "$5" >> "$HOME/log"; case "$MODE" in
 sibling) mkdir -p "$(dirname "$OTHER")"; cp "$BIN" "$OTHER";;
 chmod) chmod 644 "$BIN";;
 link) ln "$BIN" "$HOME/extra";;
 esac;;
 *) exit 90;;
esac
"#,
            );
            let list = env.run(&["agent", "ls", "--json"]);
            if !list.status.success() || !stdout(&list).contains(&v) || stderr(&list).is_empty() {
                return Err(text(&list));
            }
            for filter in [["--manager", "mise"], ["--id", id]] {
                let out = env.run(&["app", "ls", filter[0], filter[1], "--json"]);
                let rows: Vec<serde_json::Value> =
                    serde_json::from_slice(&out.stdout).map_err(|_| text(&out))?;
                if !out.status.success() || rows.len() != 1 || rows[0]["ID"] != key {
                    return Err(text(&out));
                }
            }
            let mut expected = String::new();
            for (mode, domain, code) in [
                ("sibling", "agent", 0),
                ("chmod", "app", 5),
                ("link", "agent", 5),
            ] {
                let out = env
                    .mo()
                    .env("MODE", mode)
                    .env("BIN", &bin)
                    .env("OTHER", &other)
                    .args([domain, "uninstall", "--id", &key])
                    .output()
                    .unwrap();
                expected.push_str(&key);
                expected.push('\n');
                if out.status.code() != Some(code)
                    || !other.exists()
                    || !bin.exists()
                    || text(&out).contains("no change observed") != (code == 0)
                    || fs::read_to_string(env.home.join("log")).unwrap_or_default() != expected
                {
                    return Err(format!("{mode} {out:?}"));
                }
                fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
            }
            Ok(())
        },
    );
}

#[allow(clippy::unwrap_used, reason = "integration test fixture helper")]
fn seed_s4a_share_stubs(
    env: &TestEnv,
    npm_prefix: &Path,
    pnpm_home: &Path,
    brew_prefix: &Path,
) -> (
    std::path::PathBuf,
    std::path::PathBuf,
    std::path::PathBuf,
    String,
) {
    fs::create_dir_all(npm_prefix.join("share")).unwrap();
    seed_npm_pkg(npm_prefix, "npm", "10.0.0");
    let pnpm_global = pnpm_home.join("global/v11");
    fs::create_dir_all(pnpm_home.join("bin")).unwrap();
    fs::create_dir_all(pnpm_global.join("share")).unwrap();
    fs::create_dir_all(brew_prefix.join("Cellar/share")).unwrap();

    let (npm_log, pnpm_log, brew_log) = (
        env.root.join("npm-writes.log"),
        env.root.join("pnpm-writes.log"),
        env.root.join("brew-writes.log"),
    );
    env.write_exec("bin/node", "#!/bin/sh\nexec \"$@\"\n");
    env.write_exec(
        "bin/npm",
        &format!(
            "#!/bin/sh\nset -eu\ncase \"$*\" in\n  *--version*) printf '10.0.0\\n' ;;\n  *install*) printf '%s\\n' \"$*\" >> \"{}\" ; mkdir -p \"{}/lib/node_modules/share\" ; printf '{{\"name\":\"share\",\"version\":\"1.0.0\"}}\\n' > \"{}/lib/node_modules/share/package.json\" ;;\n  *) exit 91 ;;\nesac\n",
            npm_log.display(),
            npm_prefix.display(),
            npm_prefix.display(),
        ),
    );
    env.write_exec(
        "bin/pnpm",
        &format!(
            "#!/bin/sh\nset -eu\ncase \"$*\" in\n  *--version*) printf '11.0.0\\n' ;;\n  *add*) printf '%s\\n' \"$*\" >> \"{}\" ; mkdir -p \"{}/g-share/node_modules/share\" ; printf '{{\"name\":\"share\",\"version\":\"1.0.0\"}}\\n' > \"{}/g-share/node_modules/share/package.json\" ; printf '{{\"dependencies\":{{\"share\":\"1.0.0\"}}}}\\n' > \"{}/g-share/package.json\" ; ln -s g-share \"{}/share-link\" ;;\n  *) exit 92 ;;\nesac\n",
            pnpm_log.display(),
            pnpm_global.display(),
            pnpm_global.display(),
            pnpm_global.display(),
            pnpm_global.display(),
        ),
    );
    env.write_exec(
        "brew-prefix/bin/brew",
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"{}\"\nexit 0\n",
            brew_log.display()
        ),
    );
    let path = format!(
        "{}:{}:/usr/bin:/bin",
        env.root.join("bin").display(),
        brew_prefix.join("bin").display(),
    );
    (npm_log, pnpm_log, brew_log, path)
}

#[test]
fn s4a_npm_and_pnpm_install_share_ignores_plain_dir_while_brew_blocks() {
    let env = TestEnv::new("s4a-share-dir");
    let npm_prefix = env.root.join("npm-prefix");
    let pnpm_home = env.root.join("pnpm-home");
    let brew_prefix = env.root.join("brew-prefix");
    let (npm_log, pnpm_log, brew_log, path) =
        seed_s4a_share_stubs(&env, &npm_prefix, &pnpm_home, &brew_prefix);

    for (mgr, log) in [("npm", &npm_log), ("pnpm", &pnpm_log)] {
        let preview = env
            .mo()
            .env("PATH", &path)
            .env("NPM_CONFIG_PREFIX", &npm_prefix)
            .env("PNPM_HOME", &pnpm_home)
            .args([
                "app",
                "install",
                "--manager",
                mgr,
                "--id",
                "share",
                "--scope",
                "global",
                "--preview",
            ])
            .output()
            .unwrap();
        assert!(
            preview.status.success(),
            "{mgr} preview failed:\n{}",
            text(&preview)
        );
        assert!(!log.exists(), "{mgr} preview must not write");

        let run = env
            .mo()
            .env("PATH", &path)
            .env("NPM_CONFIG_PREFIX", &npm_prefix)
            .env("PNPM_HOME", &pnpm_home)
            .args([
                "app",
                "install",
                "--manager",
                mgr,
                "--id",
                "share",
                "--scope",
                "global",
            ])
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "{mgr} install failed:\n{}",
            text(&run)
        );
        assert_eq!(
            fs::read_to_string(log).unwrap().lines().count(),
            1,
            "{mgr} must execute exactly 1 write"
        );
    }

    for extra in [&["--preview"][..], &[][..]] {
        let out = env
            .mo()
            .env("PATH", &path)
            .args([
                "app",
                "install",
                "--manager",
                "homebrew",
                "--id",
                "homebrew/core/share",
                "--scope",
                "global",
            ])
            .args(extra)
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(4),
            "brew occupied Cellar/share ({extra:?}) must exit 4:\n{}",
            text(&out)
        );
    }
    assert!(!brew_log.exists(), "refused brew install must do 0 writes");
}

#[test]
fn s4a_npm_exact_version_mismatch_fails_in_single_read_and_preserves_native_exit() {
    let env = TestEnv::new("s4a-npm-version-mismatch");
    let npm_prefix = env.root.join("npm-prefix");
    fs::create_dir_all(npm_prefix.join("lib/node_modules/npm")).unwrap();
    fs::write(
        npm_prefix.join("lib/node_modules/npm/package.json"),
        r#"{"name":"npm","version":"10.0.0"}"#,
    )
    .unwrap();
    env.write_exec("bin/node", "#!/bin/sh\nexec \"$@\"\n");
    env.write_exec(
        "bin/npm",
        &format!(
            r#"#!/bin/sh
set -eu
case "$*" in
  *"--version"*) printf '10.0.0\n' ;;
  *"install"*)
    mkdir -p "{prefix}/lib/node_modules/demo"
    printf '{{"name":"demo","version":"2.0.0"}}\n' > "{prefix}/lib/node_modules/demo/package.json"
    exit "${{FAKE_NPM_EXIT:-0}}"
    ;;
  *) exit 93 ;;
esac
"#,
            prefix = npm_prefix.display(),
        ),
    );

    // Native 0 installing wrong version -> exit 5, 1 read (no retry), mentions both versions
    let mismatch = env
        .mo()
        .env("NPM_CONFIG_PREFIX", &npm_prefix)
        .args([
            "app",
            "install",
            "--manager",
            "npm",
            "--id",
            "demo@1.2.3",
            "--scope",
            "global",
        ])
        .output()
        .unwrap();
    assert_eq!(
        mismatch.status.code(),
        Some(5),
        "exact npm version mismatch must exit 5:\n{}",
        text(&mismatch)
    );
    let combined = text(&mismatch);
    assert!(
        combined.contains("1.2.3") && combined.contains("2.0.0"),
        "output must report requested and actual versions:\n{combined}",
    );
    assert!(
        !combined.contains("Retrying read-only query"),
        "confirmed version mismatch must not retry readback:\n{combined}",
    );

    // Reset and test native exit 23 -> exit 23 preserved
    fs::remove_dir_all(npm_prefix.join("lib/node_modules/demo")).unwrap();
    let exit23 = env
        .mo()
        .env("NPM_CONFIG_PREFIX", &npm_prefix)
        .env("FAKE_NPM_EXIT", "23")
        .args([
            "app",
            "install",
            "--manager",
            "npm",
            "--id",
            "demo@1.2.3",
            "--scope",
            "global",
        ])
        .output()
        .unwrap();
    assert_eq!(
        exit23.status.code(),
        Some(23),
        "native non-zero exit 23 must be preserved:\n{}",
        text(&exit23)
    );
}

#[test]
fn prop_scoped_homebrew_notices_do_not_block_unrelated_app_upgrades() {
    let broken_names = ["python-certifi", "whisper-cpp", "miniconda"];
    let valid_targets = ["kimi", "grok", "mimo", "ripgrep"];
    check_prop(
        "scoped native notices isolate unrelated upgrades",
        0xC052,
        8,
        |r| (r.range(broken_names.len()), r.range(valid_targets.len())),
        |&(broken_idx, valid_idx)| {
            let env = TestEnv::new("apps-scoped-notices");
            let (brew, _, marker, base) = seed_brew_and_node_stubs(&env);
            let path = format!("{}:{base}", env.bin.display());
            // Valid Homebrew formula + valid mise agents.
            seed_formula(&brew, "homebrew/core", "ripgrep", "14.1.1");
            env.write_exec("bin/mise", "#!/bin/sh\nexit 0\n");
            env.write_exec(
                "xdg/data/mise/installs/http-kimi/2.8.1/kimi",
                "#!/bin/sh\nexit 99\n",
            );
            env.write_exec(
                "xdg/data/mise/installs/http-grok/2.0.15/grok",
                "#!/bin/sh\nexit 99\n",
            );
            env.write_exec(
                "xdg/data/mise/installs/http-mimo/0.1.18/mimo",
                "#!/bin/sh\nexit 99\n",
            );
            // Broken Homebrew entries matching real local shapes:
            // non-local symlink in Cellar and cask directory missing INSTALL_RECEIPT.json.
            symlink("certifi", brew.join("Cellar/python-certifi")).unwrap();
            symlink("whisper.cpp", brew.join("Cellar/whisper-cpp")).unwrap();
            fs::create_dir_all(brew.join("Caskroom/miniconda/.metadata/py311")).unwrap();

            let run = |args: &[&str]| env.mo().env("PATH", &path).args(args).output().unwrap();

            // Unrelated valid target MUST succeed in preview (never blocked by unrelated brew issues).
            let target = valid_targets[valid_idx];
            let ok = run(&["app", "upgrade", "--id", target, "--preview"]);
            if !ok.status.success() {
                return Err(format!("unrelated {target} was blocked: {}", text(&ok)));
            }

            // Broken target itself MUST still be refused (exit 4, 0 writes).
            let broken = broken_names[broken_idx];
            let blocked = run(&["app", "upgrade", "--id", broken, "--preview"]);
            if blocked.status.code() != Some(4) {
                return Err(format!(
                    "broken {broken} was not blocked: {:?}",
                    text(&blocked)
                ));
            }
            if broken == "miniconda" {
                let qual = run(&[
                    "app",
                    "upgrade",
                    "--id",
                    "homebrew/cask/miniconda",
                    "--preview",
                ]);
                if qual.status.code() != Some(4) {
                    return Err(format!("qualified miniconda not blocked: {}", text(&qual)));
                }
            }
            if marker.exists() {
                return Err("preview executed native binary".into());
            }
            Ok(())
        },
    );

    // Scope-wide failure (unreadable Cellar, target = None) MUST still block unrelated targets!
    let env = TestEnv::new("apps-scope-wide-fail");
    let (brew, _, _, base) = seed_brew_and_node_stubs(&env);
    let path = format!("{}:{base}", env.bin.display());
    env.write_exec("bin/mise", "#!/bin/sh\nexit 0\n");
    env.write_exec(
        "xdg/data/mise/installs/http-kimi/2.8.1/kimi",
        "#!/bin/sh\nexit 99\n",
    );
    let cellar = brew.join("Cellar");
    fs::create_dir_all(&cellar).unwrap();
    fs::set_permissions(&cellar, fs::Permissions::from_mode(0o000)).unwrap();
    let blocked = env
        .mo()
        .env("PATH", &path)
        .args(["app", "upgrade", "--id", "kimi", "--preview"])
        .output()
        .unwrap();
    fs::set_permissions(&cellar, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        blocked.status.code(),
        Some(4),
        "scope-wide unreadable Cellar must still block:\n{}",
        text(&blocked)
    );
}

fn seed_s5_upgrade_env(
    env: &TestEnv,
) -> std::io::Result<(std::path::PathBuf, std::path::PathBuf, String)> {
    let npm_prefix = env.root.join("npm-prefix");
    let pnpm_home = env.root.join("pnpm-home");
    let brew_prefix = env.root.join("brew-prefix");
    let _ = seed_s4a_share_stubs(env, &npm_prefix, &pnpm_home, &brew_prefix);

    let npm_pkg = npm_prefix.join("lib/node_modules/demo/package.json");
    env.write(
        "npm-prefix/lib/node_modules/demo/package.json",
        r#"{"name":"demo","version":"1.0.0"}"#,
    );
    fs::create_dir_all(npm_prefix.join("bin"))?;
    env.write_exec(
        "bin/npm",
        &format!(
            r#"#!/bin/sh
case "$*" in
  *"update"*)
    case "${{FAKE_MODE:-same}}" in
      same) exit 0;;
      bump) printf '{{"name":"demo","version":"2.0.0"}}' > '{}'; exit 0;;
      fail_dirty) printf '{{"name":"demo","version":"1.5.0"}}' > '{}'; exit 2;;
      vanish) rm -rf '{}'; exit 0;;
    esac
    ;;
esac
"#,
            npm_pkg.display(),
            npm_pkg.display(),
            npm_prefix.join("lib/node_modules/demo").display(),
        ),
    );
    let pnpm_group = pnpm_home.join("global/v11/g1");
    env.write(
        "pnpm-home/global/v11/g1/package.json",
        r#"{"dependencies":{"ptool":"^1.0.0"}}"#,
    );
    env.write(
        "pnpm-home/global/v11/g1/node_modules/ptool/package.json",
        r#"{"name":"ptool","version":"1.0.0"}"#,
    );
    fs::create_dir_all(pnpm_home.join("bin"))?;
    symlink(&pnpm_group, pnpm_home.join("global/v11/link1"))?;
    env.write_exec("bin/pnpm", "#!/bin/sh\nexit 0\n");
    let path = format!("{}:/usr/bin:/bin", env.root.join("bin").display());
    Ok((npm_prefix, pnpm_home, path))
}

#[test]
fn s5_native_app_upgrade_verdicts_pnpm_hint_and_missing_target() {
    let env = TestEnv::new("s5-native-verdicts");
    let (npm_prefix, pnpm_home, path) = seed_s5_upgrade_env(&env).unwrap();
    let run_mo = |mode: &str, args: &[&str]| {
        env.mo()
            .env("PATH", &path)
            .env("NPM_CONFIG_PREFIX", &npm_prefix)
            .env("PNPM_HOME", &pnpm_home)
            .env("FAKE_MODE", mode)
            .args(args)
            .output()
            .unwrap()
    };

    // npm unchanged
    let same = run_mo(
        "same",
        &["app", "upgrade", "--manager", "npm", "--id", "demo"],
    );
    assert_eq!(same.status.code(), Some(0), "{}", text(&same));
    assert!(
        stdout(&same).contains("= Not upgraded (unchanged)")
            && stdout(&same).contains("Previous version still present"),
        "{}",
        text(&same)
    );

    // npm upgraded 1.0.0 -> 2.0.0
    let bump = run_mo(
        "bump",
        &["app", "upgrade", "--manager", "npm", "--id", "demo"],
    );
    assert_eq!(bump.status.code(), Some(0), "{}", text(&bump));
    assert!(
        stdout(&bump).contains("✓ Upgraded") && stdout(&bump).contains("1.0.0 → 2.0.0"),
        "{}",
        text(&bump)
    );

    // npm failed after partial change
    let dirty = run_mo(
        "fail_dirty",
        &["app", "upgrade", "--manager", "npm", "--id", "demo"],
    );
    assert_eq!(dirty.status.code(), Some(2), "{}", text(&dirty));
    assert!(
        stdout(&dirty).contains("✗ Upgrade failed (exit status 2)")
            && stdout(&dirty).contains("Local state changed despite failure"),
        "{}",
        text(&dirty)
    );

    // npm vanished on exit 0 -> exit 5 verification failure
    let gone = run_mo(
        "vanish",
        &["app", "upgrade", "--manager", "npm", "--id", "demo"],
    );
    assert_eq!(gone.status.code(), Some(5), "{}", text(&gone));
    assert!(
        stdout(&gone).contains("✗ Upgrade verification failed (exit status 5)")
            && stderr(&gone).contains("readback unverified"),
        "{}",
        text(&gone)
    );

    // pnpm unchanged without --latest shows hint; with --latest omits hint
    let p_same = run_mo(
        "same",
        &["app", "upgrade", "--manager", "pnpm", "--id", "ptool"],
    );
    assert_eq!(p_same.status.code(), Some(0), "{}", text(&p_same));
    assert!(
        stdout(&p_same).contains("= Not upgraded (unchanged)")
            && stdout(&p_same).contains("--latest"),
        "{}",
        text(&p_same)
    );
    let p_latest = run_mo(
        "same",
        &[
            "app",
            "upgrade",
            "--manager",
            "pnpm",
            "--id",
            "ptool",
            "--latest",
        ],
    );
    assert_eq!(p_latest.status.code(), Some(0), "{}", text(&p_latest));
    assert!(
        stdout(&p_latest).contains("= Not upgraded (unchanged)")
            && !stdout(&p_latest).contains("rerun with --latest"),
        "{}",
        text(&p_latest)
    );
}

#[test]
fn s6_app_show_displays_version_and_pnpm_requested_range() {
    let env = TestEnv::new("s6-app-detail-fields");
    let (npm_prefix, pnpm_home, path) = seed_s5_upgrade_env(&env).unwrap();
    let run_mo = |args: &[&str]| {
        env.mo()
            .env("PATH", &path)
            .env("NPM_CONFIG_PREFIX", &npm_prefix)
            .env("PNPM_HOME", &pnpm_home)
            .args(args)
            .output()
            .unwrap()
    };

    let npm_show = run_mo(&["app", "show", "--manager", "npm", "--id", "demo"]);
    assert!(npm_show.status.success(), "{}", text(&npm_show));
    let npm_text = stdout(&npm_show);
    assert!(
        npm_text.contains("Version") && npm_text.contains("1.0.0"),
        "{npm_text}"
    );

    let pnpm_show = run_mo(&["app", "show", "--manager", "pnpm", "--id", "ptool"]);
    assert!(pnpm_show.status.success(), "{}", text(&pnpm_show));
    let pnpm_text = stdout(&pnpm_show);
    assert!(
        pnpm_text.contains("Version")
            && pnpm_text.contains("1.0.0")
            && pnpm_text.contains("Requested")
            && pnpm_text.contains("^1.0.0"),
        "{pnpm_text}"
    );
}
