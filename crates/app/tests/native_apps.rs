mod common;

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
    // Regression for CE-C2: `mo app show|upgrade codex|claude --manager homebrew` (and npm)
    // must NOT be rewritten into `aqua:openai/codex` / `aqua:anthropics/claude-code` or routed
    // into `claude_install::run`.
    let env = TestEnv::new("apps-ce-c2");
    let (brew_prefix, node_prefix, marker, path) = seed_brew_and_node_stubs(&env);

    seed_formula(&brew_prefix, "homebrew/core", "codex", "0.20.0");
    seed_cask(&brew_prefix, "homebrew/cask", "claude", "1.2.3");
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
            &["app", "show", "claude", "--manager", "homebrew"],
            "homebrew/cask/claude",
            "aqua:anthropics/claude-code",
        ),
        (
            &[
                "app",
                "upgrade",
                "claude",
                "--manager",
                "homebrew",
                "--preview",
            ],
            "upgrade --cask homebrew/cask/claude",
            "aqua:anthropics/claude-code",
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
