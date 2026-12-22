mod common;
#[path = "common/property.rs"]
pub mod property;
use property::check_prop;

use common::{TestEnv, find_native_tool, stderr, stdout, text};
use std::{fs, os::unix::fs::symlink, path::Path};

#[test]
fn unknown_caller_and_invalid_project_paths_stop_with_zero_writes() {
    let env = TestEnv::new("mise-caller");
    let log = env.root.join("mise-writes.log");
    // Fake mise stub that logs ALL write verbs (`use`, `unuse`, `uninstall`, `upgrade`)
    env.write_exec(
        "bin/mise",
        &format!(
            "#!/bin/sh\ncase \"$*\" in\n  *unuse*|*uninstall*|*upgrade*|*\" use \"*) echo \"$*\" >> {};;\nesac\nexit 0\n",
            log.display()
        ),
    );

    let proj = env.root.join("proj-a");
    fs::create_dir_all(&proj).unwrap();
    fs::write(proj.join("mise.toml"), "[tools]\nnode = \"22\"\n").unwrap();

    // Unknown caller dir without absolute --project-dir must fail with zero writes
    for args in [
        &[
            "--caller-dir=-",
            "app",
            "unuse",
            "--manager",
            "mise",
            "--id",
            "node@22",
            "--scope",
            "project",
        ][..],
        &[
            "--caller-dir=-",
            "app",
            "unuse",
            "--manager",
            "mise",
            "--id",
            "node@22",
            "--scope",
            "project",
            "--project-dir",
            "./proj-a",
        ][..],
        &[
            "app",
            "unuse",
            "--manager",
            "mise",
            "--id",
            "node@22",
            "--scope",
            "project",
            "--project-dir",
            "/nonexistent-mo-dir-xyz",
        ][..],
    ] {
        let out = env.run_in(&proj, args);
        assert!(
            !out.status.success(),
            "{args:?} unexpectedly succeeded:\n{}",
            text(&out)
        );
    }

    assert!(
        !log.exists(),
        "refused project resolution must trigger zero mise writes: {}",
        fs::read_to_string(&log).unwrap_or_default()
    );
}

#[test]
fn ce_c1_global_config_symlink_to_system_config_is_refused() {
    // Spec migration (Phase 0/1): `missing_sandbox_exec_stops_before_launching_mise` was
    // retired because `sandbox-exec` and `MO_SANDBOX_EXEC` were removed per approved Phase 0
    // decision #2. Replaced by direct safety-boundary contract tests for CE-C1 (cross-layer
    // global symlink to system config) and CE-C3 (TOML 1.0 dynamic hooks/env._ blocking).
    let env = TestEnv::new("mise-ce-c1");
    let sys_dir = env.root.join("etc-mise");
    let cfg_dir = env.root.join("xdg/config/mise");
    fs::create_dir_all(&sys_dir).unwrap();
    fs::create_dir_all(&cfg_dir).unwrap();

    let sys_file = sys_dir.join("shared.toml");
    fs::write(&sys_file, "[tools]\nnode = \"22\"\n").unwrap();
    let global_cfg = cfg_dir.join("config.toml");
    symlink(&sys_file, &global_cfg).unwrap();

    let write_log = env.root.join("mise-writes.log");
    let fake_mise = format!(
        r#"#!/bin/sh
set -eu
for a in "$@"; do
  case "$a" in
    unuse|uninstall|upgrade|use)
      printf '%s\n' "$*" >> "{log}"
      exit 0
      ;;
  esac
done
case "$*" in
  *"config ls --json"*)
    printf '[{{"path":"{cfg}","tools":["node"],"override":false}}]\n'
    ;;
  *"ls --current --json node"*)
    printf '[{{"source":{{"path":"{cfg}"}},"requested_version":"22","version":"22.14.0","installed":true,"active":true}}]\n'
    ;;
  *)
    printf '[]\n'
    ;;
esac
"#,
        log = write_log.display(),
        cfg = global_cfg.display(),
    );
    env.write_exec("bin/mise", &fake_mise);

    let out = env
        .mo()
        .env("MISE_CONFIG_DIR", &cfg_dir)
        .env("MISE_GLOBAL_CONFIG_FILE", &global_cfg)
        .env("MISE_SYSTEM_CONFIG_DIR", &sys_dir)
        .args([
            "app",
            "unuse",
            "--manager",
            "mise",
            "--id",
            "node@22",
            "--scope",
            "global",
        ])
        .output()
        .unwrap();
    assert!(
        !out.status.success(),
        "global config symlink pointing to system config must be refused (CE-C1):\n{}",
        text(&out)
    );
    assert!(
        !write_log.exists(),
        "CE-C1 refusal must trigger zero mise writes"
    );
    assert_eq!(
        fs::read_to_string(&sys_file).unwrap(),
        "[tools]\nnode = \"22\"\n",
        "system config file must stay unmodified"
    );
}

#[test]
fn ce_c3_toml_1_0_dynamic_hooks_and_env_directives_are_blocked() {
    // Regression for CE-C3: valid TOML 1.0 forms of `hooks` (`[ hooks ]`, `["hooks"]`,
    // `['hooks']`, `"hooks".enter`) and `[env._]` (`source`/`file`/`path`) must be blocked
    // before any mise write is attempted.
    for (tag, toml_body) in [
        (
            "spaced-hooks",
            "[tools]\nnode = \"22\"\n[ hooks ]\nenter = \"echo pwn\"\n",
        ),
        (
            "quoted-hooks",
            "[tools]\nnode = \"22\"\n[\"hooks\"]\nenter = \"echo pwn\"\n",
        ),
        (
            "single-quoted-hooks",
            "[tools]\nnode = \"22\"\n['hooks']\nenter = \"echo pwn\"\n",
        ),
        (
            "dotted-hooks",
            "\"hooks\".enter = \"echo pwn\"\n[tools]\nnode = \"22\"\n",
        ),
        (
            "env-underscore-source",
            "[tools]\nnode = \"22\"\n[env._]\nsource = \"./evil.sh\"\n",
        ),
        (
            "env-underscore-file",
            "[tools]\nnode = \"22\"\n[env._]\nfile = \".env\"\n",
        ),
    ] {
        let env = TestEnv::new(&format!("mise-ce-c3-{tag}"));
        let proj = env.root.join("proj");
        fs::create_dir_all(&proj).unwrap();
        let cfg = proj.join("mise.toml");
        fs::write(&cfg, toml_body).unwrap();

        let write_log = env.root.join("mise-writes.log");
        let fake_mise = format!(
            r#"#!/bin/sh
set -eu
for a in "$@"; do
  case "$a" in
    unuse|uninstall|upgrade|use)
      printf '%s\n' "$*" >> "{log}"
      exit 0
      ;;
  esac
done
case "$*" in
  *"config ls --json"*)
    printf '[{{"path":"{cfg}","tools":["node"],"override":false}}]\n'
    ;;
  *"ls --current --json node"*)
    printf '[{{"source":{{"path":"{cfg}"}},"requested_version":"22","version":"22.14.0","installed":true,"active":true}}]\n'
    ;;
  *)
    printf '[]\n'
    ;;
esac
"#,
            log = write_log.display(),
            cfg = cfg.display(),
        );
        env.write_exec("bin/mise", &fake_mise);

        let out = env.run_in(
            &proj,
            &[
                "app",
                "unuse",
                "--manager",
                "mise",
                "--id",
                "node@22",
                "--scope",
                "project",
                "--preview",
            ],
        );
        let combined = text(&out);
        assert!(
            !out.status.success(),
            "{tag}: dynamic config must be blocked (CE-C3):\n{combined}"
        );
        assert!(
            combined.contains("Config contains hooks")
                || combined.contains("Config includes external files or scripts"),
            "{tag}: expected dynamic-config block diagnostic:\n{combined}"
        );
        assert!(
            !write_log.exists(),
            "{tag}: blocked dynamic config must trigger zero mise writes"
        );
    }
}

#[test]
fn unsupported_pin_and_inexact_agent_writes_stop_before_mise() {
    let env = TestEnv::new("mise-agent-contract");
    let marker = env.home.join("calls");
    let cfg = env.write(
        "xdg/config/mise/config.toml",
        "[tools]\n\"http:kimi\" = \"1.2.3\"\n",
    );
    let binary = env.write_exec(
        "xdg/data/mise/installs/http-kimi/1.2.3/bin/kimi",
        "#!/bin/sh\nexit 99\n",
    );
    env.write_exec(
        "bin/mise",
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$HOME/calls\"\n",
    );
    for domain in ["agent", "app"] {
        let pin = env.run(&[
            domain,
            "pin",
            "--manager",
            "mise",
            "--id",
            "http:kimi@1.2.3",
            "--scope",
            "global",
        ]);
        assert_eq!(pin.status.code(), Some(2), "{}", text(&pin));
        assert!(stderr(&pin).contains("pin"));
        for (verb, id) in [
            ("upgrade", "http:kimi@1.2.3"),
            ("uninstall", "http:kimi"),
            ("uninstall", "http:kimi@1.2"),
        ] {
            let rejected = env.run(&[
                domain,
                verb,
                "--manager",
                "mise",
                "--id",
                id,
                "--scope",
                "global",
            ]);
            assert!(
                !rejected.status.success(),
                "{domain} {verb} {id}: {}",
                text(&rejected)
            );
            assert!(!marker.exists(), "unexpected command: {}", text(&rejected));
        }
        for (verb, id) in [("upgrade", "http:kimi"), ("uninstall", "http:kimi@1.2.3")] {
            let out = env.run(&[domain, verb, "--id", id, "--json"]);
            assert!(out.status.success(), "{}", text(&out));
            let plan: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(plan["manager"], "mise");
            assert_eq!(plan["scope"], "global");
            assert_eq!(plan["id"], id);
            assert_eq!(plan["preview"], true);
            assert!(!marker.exists(), "JSON must not write");
        }
    }
    assert!(binary.is_file());
    assert_eq!(
        fs::read_to_string(cfg).unwrap(),
        "[tools]\n\"http:kimi\" = \"1.2.3\"\n"
    );
}

#[test]
#[ignore = "native"]
fn native_mise_nested_layouts_unuse_and_symlink_boundaries() {
    let mise = find_native_tool("mise");
    let env = TestEnv::new("mise-native");
    symlink(&mise, env.bin.join("mise")).unwrap();

    // Seed isolated mise dirs and a project with nested `.config/mise.toml` + global config
    let proj = env.root.join("project-a");
    let child = proj.join("sub");
    let outside = env.root.join("outside");
    fs::create_dir_all(proj.join(".config")).unwrap();
    fs::create_dir_all(&child).unwrap();
    fs::create_dir_all(&outside).unwrap();

    let nested_cfg = proj.join(".config/mise.toml");
    fs::write(&nested_cfg, "[tools]\nnode = \"22.14.0\"\n").unwrap();
    let global_cfg = env.root.join("xdg/config/mise/config.toml");
    fs::create_dir_all(global_cfg.parent().unwrap()).unwrap();
    fs::write(&global_cfg, "[tools]\nnode = \"20.11.0\"\n").unwrap();

    let run_mise = |dir: &Path, args: &[&str]| {
        env.mo()
            .current_dir(dir)
            .env("MISE_CONFIG_DIR", env.root.join("xdg/config/mise"))
            .env("MISE_DATA_DIR", env.root.join("xdg/data/mise"))
            .env("MISE_CACHE_DIR", env.root.join("xdg/cache/mise"))
            .env("MISE_STATE_DIR", env.root.join("xdg/state/mise"))
            .env("MISE_GLOBAL_CONFIG_FILE", &global_cfg)
            .args(args)
            .output()
            .unwrap()
    };

    // Preview from child directory targets nested `.config/mise.toml` with `--no-prune`
    let preview = run_mise(
        &child,
        &[
            "app",
            "unuse",
            "--manager",
            "mise",
            "--id",
            "node@22.14.0",
            "--scope",
            "project",
            "--preview",
        ],
    );
    assert!(preview.status.success(), "{}", text(&preview));
    let preview_out = stdout(&preview);
    assert!(
        preview_out.contains("unuse --no-prune") && preview_out.contains(".config/mise.toml"),
        "{preview_out}"
    );

    // Cross-layer symlink to outside file MUST be refused with zero modification to target
    let secret = outside.join("secret.toml");
    fs::write(&secret, "[tools]\nnode = \"22.14.0\"\n").unwrap();
    fs::remove_file(&nested_cfg).unwrap();
    symlink(&secret, &nested_cfg).unwrap();
    let denied = run_mise(
        &proj,
        &[
            "app",
            "unuse",
            "--manager",
            "mise",
            "--id",
            "node@22.14.0",
            "--scope",
            "project",
        ],
    );
    assert!(
        !denied.status.success(),
        "cross-layer symlink must be rejected:\n{}",
        text(&denied)
    );
    assert_eq!(
        fs::read_to_string(&secret).unwrap(),
        "[tools]\nnode = \"22.14.0\"\n"
    );
    assert_eq!(
        fs::read_to_string(&global_cfg).unwrap(),
        "[tools]\nnode = \"20.11.0\"\n"
    );
}

#[test]
fn round3_p1_1_mise_node_multi_alias_refused_and_array_sibling_verified() {
    let env = TestEnv::new("mise-r3-alias");
    let proj = env.root.join("proj");
    fs::create_dir_all(&proj).unwrap();
    let cfg = proj.join("mise.toml");
    let log = env.root.join("mise-unuse.log");
    let mode = env.root.join("unuse.mode");
    fs::write(&mode, "keep-sibling").unwrap();
    env.write_exec(
        "bin/mise",
        &format!(
            r#"#!/bin/sh
set -eu
cfg="{cfg}"; log="{log}"; mode=$(cat "{mode}")
case "$*" in
  *"config ls --json"*) printf '[{{"path":"%s","tools":["node"],"override":false}}]\n' "$cfg" ;;
  *"ls --current --json node"*) printf '[]\n' ;;
  *"unuse --no-prune"*)
    printf '%s\n' "$*" >> "$log"
    if [ "$mode" = "keep-sibling" ]; then printf '[tools]\nnode = "22.14.1"\n' > "$cfg"
    else printf '[tools]\n' > "$cfg"
    fi ;;
  *) exit 2 ;;
esac
"#,
            cfg = cfg.display(),
            log = log.display(),
            mode = mode.display(),
        ),
    );
    let run = |args: &[&str]| env.mo().current_dir(&proj).args(args).output().unwrap();

    // 1. Multi-alias (`node` + `nodejs`) MUST be read-only and refuse `unuse` with 0 writes.
    let multi = "[tools]\nnode = \"22.14.0\"\nnodejs = \"22.14.1\"\n";
    fs::write(&cfg, multi).unwrap();
    let blocked = run(&[
        "app",
        "unuse",
        "--manager",
        "mise",
        "--id",
        "node@22.14.0",
        "--scope",
        "project",
    ]);
    assert!(!blocked.status.success(), "{}", text(&blocked));
    assert!(!log.exists(), "multi-alias unuse must perform 0 writes");
    assert_eq!(fs::read_to_string(&cfg).unwrap(), multi);

    // 2. Single-key array removes target cleanly when sibling survives.
    fs::write(&cfg, "[tools]\nnode = [\"22.14.0\", \"22.14.1\"]\n").unwrap();
    let ok = run(&[
        "app",
        "unuse",
        "--manager",
        "mise",
        "--id",
        "node@22.14.0",
        "--scope",
        "project",
    ]);
    assert!(ok.status.success(), "{}", text(&ok));
    assert_eq!(fs::read_to_string(&log).unwrap().lines().count(), 1);
    assert!(fs::read_to_string(&cfg).unwrap().contains("22.14.1"));

    // 3. If native unuse wipes sibling request, readback MUST fail with exit 5.
    fs::write(&cfg, "[tools]\nnode = [\"22.14.0\", \"22.14.1\"]\n").unwrap();
    fs::write(&mode, "wipe-all").unwrap();
    let wiped = run(&[
        "app",
        "unuse",
        "--manager",
        "mise",
        "--id",
        "node@22.14.0",
        "--scope",
        "project",
    ]);
    assert_eq!(wiped.status.code(), Some(5), "{}", text(&wiped));
    assert!(
        text(&wiped).contains("readback unverified"),
        "{}",
        text(&wiped)
    );
}

#[test]
fn round4_p1_5_p2_22_global_unuse_excludes_project_symlink_and_exit_codes() {
    let env = TestEnv::new("mise-r4-global");
    let proj = env.root.join("proj");
    let cfg_dir = env.home.join(".config/mise");
    fs::create_dir_all(&proj).unwrap();
    fs::create_dir_all(&cfg_dir).unwrap();
    let global_cfg = cfg_dir.join("config.toml");
    let unused_global = cfg_dir.join("never-loaded.toml");
    let proj_link = proj.join("mise.toml");
    fs::write(&global_cfg, "[tools]\nnode = \"20.1.0\"\n").unwrap();
    fs::write(&unused_global, "[tools]\nnode = \"22.14.0\"\n").unwrap();
    symlink(&unused_global, &proj_link).unwrap();
    let log = env.root.join("mise-writes.log");
    env.write_exec(
        "bin/mise",
        &format!(
            r#"#!/bin/sh
set -eu
case "$*" in
  *"--cd {proj}"*"config ls --json"*)
    printf '[{{"path":"{pl}","tools":["node"],"override":false}},{{"path":"{gc}","tools":["node"],"override":false}}]\n' ;;
  *"config ls --json"*)
    printf '[{{"path":"{gc}","tools":["node"],"override":false}}]\n' ;;
  *"ls --current --json node"*) printf '[]\n' ;;
  *"unuse"*) printf '%s\n' "$*" >> '{log}'; exit 0 ;;
  *) exit 2 ;;
esac
"#,
            proj = proj.display(),
            pl = proj_link.display(),
            gc = global_cfg.display(),
            log = log.display(),
        ),
    );
    let run = |args: &[&str]| {
        env.mo()
            .env("MISE_CONFIG_DIR", &cfg_dir)
            .args(args)
            .output()
            .unwrap()
    };

    // P1 #5: `app unuse --scope global --id node@22.14.0 --project-dir proj` MUST NOT treat
    // project symlink into `$MISE_CONFIG_DIR/never-loaded.toml` as a global config (0 writes, file intact).
    let denied = run(&[
        "--project-dir",
        proj.to_str().unwrap(),
        "app",
        "unuse",
        "--manager",
        "mise",
        "--scope",
        "global",
        "--id",
        "node@22.14.0",
    ]);
    assert_eq!(denied.status.code(), Some(4), "{}", text(&denied));
    assert!(!log.exists(), "must execute 0 writes");
    assert_eq!(
        fs::read_to_string(&unused_global).unwrap(),
        "[tools]\nnode = \"22.14.0\"\n"
    );

    // P2 #22a: multi-alias refusal exits 4 (not 1).
    fs::write(
        &global_cfg,
        "[tools]\nnode = \"20.1.0\"\nnodejs = \"22.14.0\"\n",
    )
    .unwrap();
    let multi = run(&[
        "app",
        "unuse",
        "--manager",
        "mise",
        "--scope",
        "global",
        "--id",
        "node@20.1.0",
    ]);
    assert_eq!(multi.status.code(), Some(4), "{}", text(&multi));
    assert!(!log.exists());

    // P2 #22b: missing `mise` binary exits 6 (not 1).
    let miss = std::process::Command::new(env!("CARGO_BIN_EXE_macops"))
        .env("HOME", &env.home)
        .env("PATH", "/usr/bin:/bin")
        .args([
            "app",
            "unuse",
            "--manager",
            "mise",
            "--scope",
            "global",
            "--id",
            "node@20.1.0",
        ])
        .output()
        .unwrap();
    assert_eq!(miss.status.code(), Some(6), "{}", text(&miss));
}

#[test]
fn neutral_config_identity_wins_over_project_spelling() {
    let env = TestEnv::new("mise-scope");
    let cfg = env.write("work/mise.toml", "[tools]\nnode='22.14.0'\n");
    let global = env.root.join("xdg/config/mise/config.toml");
    fs::create_dir_all(global.parent().unwrap()).unwrap();
    symlink(&cfg, &global).unwrap();
    env.write_exec(
        "bin/mise",
        r#"#!/bin/sh
case "$*" in
 *"config ls --json"*)
    case "$*" in
      *"--cd $PWD "*) file="$PWD/mise.toml";;
      *) file="$XDG_CONFIG_HOME/mise/config.toml";;
    esac
    printf '[{"path":"%s","tools":["node"],"override":false}]\n' "$file";;
 *"ls --current"*) echo '[]';;
 *) echo "$*" >> "$HOME/write";;
esac
"#,
    );
    let ls = env.run(&[
        "app",
        "ls",
        "--manager",
        "mise",
        "--scope",
        "global",
        "--project-dir",
        ".",
        "--json",
    ]);
    assert!(ls.status.success(), "{}", text(&ls));
    let rows: serde_json::Value = serde_json::from_slice(&ls.stdout).unwrap();
    assert_eq!(rows[0]["ID"], "node@22.14.0");
    assert_eq!(rows[0]["Scope"], global.to_str().unwrap());
    for scope in ["project", "global"] {
        let out = env.run(&[
            "app",
            "unuse",
            "--manager",
            "mise",
            "--scope",
            scope,
            "--id",
            "node@22.14.0",
            "--project-dir",
            ".",
        ]);
        assert_eq!(out.status.code(), Some(4), "{}", text(&out));
        assert!(!env.home.join("write").exists());
        assert_eq!(
            fs::read_to_string(&cfg).unwrap(),
            "[tools]\nnode='22.14.0'\n"
        );
    }
}

#[test]
fn unuse_rechecks_aliases_and_neighbors_after_last_current_query() {
    for (first, change, when, code) in [
        ("nodejs", "node='22.14.1'", 2, 4),
        ("nodejs", "node='22.14.1'", 1, 4),
        ("node", "nodejs='22.14.1'", 2, 4),
        ("node", "'core:node'='22.14.1'", 2, 4),
        ("node", "python='3.12'", 2, 0),
        ("node", "sibling", 2, 5),
    ] {
        let env = TestEnv::new("mise-current");
        let cfg = env.write("work/mise.toml", &format!("[tools]\n{first}='22.14.0'\n"));
        env.write("home/change", change);
        env.write_exec(
            "bin/mise",
            r#"#!/bin/sh
set -eu
f="$PWD/mise.toml"
case "$*" in
 *"config ls --json"*)
   case "$*" in
    *"--cd $PWD "*) printf '[{"path":"%s","tools":["node"],"override":false}]\n' "$f";;
    *) echo '[]';;
   esac;;
 *"ls --current"*)
    echo x >> "$HOME/calls"
    if [ "$(wc -l < "$HOME/calls")" -eq "$WHEN" ]; then
      if [ "$(cat "$HOME/change")" = sibling ]; then
        printf '[tools]\nnode=["22.14.0","22.14.1"]\n' > "$f"
      else
        cat "$HOME/change" >> "$f"
      fi
    fi
    echo '[]';;
 *unuse*) echo "$*" >> "$HOME/write"; sed -i '' '/^node/d' "$f";;
 *) exit 99;;
esac
"#,
        );
        let out = env
            .mo()
            .env("WHEN", when.to_string())
            .args([
                "app",
                "unuse",
                "--manager",
                "mise",
                "--scope",
                "project",
                "--id",
                "node@22.14.0",
            ])
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(code),
            "{first} {change} {when} {}",
            text(&out)
        );
        let log = fs::read_to_string(env.home.join("write")).unwrap_or_default();
        assert_eq!(log.lines().count(), usize::from(code != 4));
        let left = fs::read_to_string(cfg).unwrap();
        assert_eq!(left.contains("22.14.0"), code == 4);
        if code != 5 {
            assert!(left.contains(change));
        }
    }
}

#[test]
fn mise_node_external_link_does_not_multiply_installs_via_version_aliases() {
    let env = TestEnv::new("node-links");
    let dir = env.root.join("xdg/data/mise/installs/node");
    fs::create_dir_all(&dir).unwrap();
    symlink(&env.work, dir.join("22.14.0")).unwrap();
    for a in ["22", "22.14"] {
        symlink("./22.14.0", dir.join(a)).unwrap();
    }
    env.write_exec(
        "bin/mise",
        r#"#!/bin/sh
case "$*" in *uninstall*) echo "$*" >> "$HOME/write";; *) echo '[]';; esac
"#,
    );
    let ls = env.run(&["app", "ls", "--manager", "mise", "--json"]);
    let rows: serde_json::Value = serde_json::from_slice(&ls.stdout).unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 1, "{}", text(&ls));
    assert_eq!(rows[0]["ID"], "node@22.14.0");
    let out = env.run(&["app", "uninstall", "--manager", "mise", "--id", "node@22"]);
    assert!(!out.status.success());
    assert!(!env.home.join("write").exists());
}

#[test]
fn project_link_stays_local_and_a_new_global_link_prevents_unuse() {
    for kind in ["same-dir", "alias-dir", "late-global", "out-of-layer"] {
        let env = TestEnv::new("node-origin");
        let base = env.root.join("cfg");
        fs::create_dir(&base).unwrap();
        symlink(&base, env.root.join("cfg-alias")).unwrap();
        let target = if kind == "out-of-layer" {
            env.root.join("shared.toml")
        } else {
            env.work.join("shared.toml")
        };
        let entry = env.work.join("mise.toml");
        let global = base.join("config.toml");
        let initial = "[tools]\nnode='22'\n";
        fs::write(&target, initial).unwrap();
        symlink(&target, &entry).unwrap();
        if kind == "alias-dir" {
            fs::remove_file(&entry).unwrap();
            fs::rename(&target, &entry).unwrap();
            symlink(&entry, &global).unwrap();
        }
        env.write_exec(
            "bin/mise",
            r#"#!/bin/sh
set -eu
g=$MISE_CONFIG_DIR/config.toml
p=$PWD/mise.toml
case "$*" in
 *"config ls --json"*)
   case "$*" in
     *"--cd $PWD "*) f="$p";;
     *) if [ ! -f "$g" ]; then echo '[]';exit 0;fi; f="$g";;
   esac
   printf '[{"path":"%s","tools":["node"],"override":false}]\n' "$f";;
 *"ls --current"*)
   echo x >> "$HOME/calls"
   if [ "$MODE" = late-global ] && [ "$(wc -l < "$HOME/calls")" -eq 2 ];then ln -s "$p" "$g";fi
   echo '[]';;
 *"unuse"*) echo "$*" >> "$HOME/write"; : > "$p";;
 *) exit 99;;
esac
"#,
        );
        let run = |args: &[&str]| {
            env.mo()
                .env("MODE", kind)
                .env("MISE_CONFIG_DIR", env.root.join("cfg-alias"))
                .args(args)
                .output()
                .unwrap()
        };
        if kind == "alias-dir" {
            let ls = run(&[
                "app",
                "ls",
                "--manager",
                "mise",
                "--scope",
                "global",
                "--project-dir",
                ".",
                "--json",
            ]);
            assert!(
                stdout(&ls).contains("cfg-alias/config.toml"),
                "{}",
                text(&ls)
            );
        }
        let out = run(&[
            "app",
            "unuse",
            "--manager",
            "mise",
            "--scope",
            "project",
            "--id",
            "node@22",
        ]);
        let log = env.home.join("write");
        if kind == "same-dir" {
            assert!(out.status.success(), "{}", text(&out));
            assert!(entry.is_symlink());
            assert!(stdout(&out).contains(entry.to_str().unwrap()));
            assert!(
                fs::read_to_string(log)
                    .unwrap()
                    .contains(&format!("--path {} node@22", target.display()))
            );
            assert_eq!(fs::read_to_string(target).unwrap(), "");
        } else {
            assert_eq!(out.status.code(), Some(4), "{kind} {}", text(&out));
            assert!(!log.exists());
            assert_eq!(fs::read_to_string(entry).unwrap(), initial);
        }
    }
}

const CHANGE_NODE_REQUESTS: &str = r#"#!/bin/sh
set -eu
p=$PWD/mise.toml
g=$XDG_CONFIG_HOME/mise/config.toml
if [ "$CHANGE" = global ]; then g=$XDG_CONFIG_HOME/mise/conf.d/shared.toml; fi
case "$*" in
 *"config ls --json"*)
   if [ "$4" = "$PWD" ]; then f=$p
   elif [ -f "$g" ]; then f=$g
   else echo '[]'; exit 0; fi
   printf '[{"path":"%s","tools":["node"],"override":false}]\n' "$f";;
 *"ls --current"*)
   if [ -f "$HOME/seen" ]; then
     case "$CHANGE" in
       alias) echo "nodejs='19'" >> "$p";;
       late-global) ln -s "$p" "$g";;
     esac
   fi
   : > "$HOME/seen"
   echo '[]';;
 *"unuse"*) echo "$*" >> "$HOME/write"; cat "$HOME/after" > "$p";;
 *) exit 99;;
esac
"#;

#[test]
fn prop_unuse_requires_local_identity_and_preserves_every_sibling() {
    for mode in [
        "ok",
        "alias",
        "global",
        "late-global",
        "duplicate",
        "lost",
        "truncated",
        "invalid",
    ] {
        check_prop(
            mode,
            0xA271,
            2,
            |r| {
                let siblings: Vec<_> = (0..r.range(5)).map(|_| r.range(5)).collect();
                (siblings, (r.range(20), r.bool()))
            },
            |(extra, (target, reverse))| {
                let env = TestEnv::new("node-unuse-prop");
                let wanted = (20 + target).to_string();
                let mut neighbors = vec!["18".to_string(), "18".to_string()];
                neighbors.extend(extra.iter().map(|x| (10 + x).to_string()));
                let mut before = neighbors.clone();
                before.push(wanted.clone());
                if mode == "duplicate" {
                    before.push(wanted.clone());
                }
                if *reverse {
                    before.reverse();
                }
                let cfg = env.write("work/mise.toml", &format!("[tools]\nnode={before:?}\n"));
                let global = env.root.join("xdg/config/mise/conf.d/shared.toml");
                fs::create_dir_all(global.parent().unwrap()).unwrap();
                if mode == "global" {
                    symlink(&cfg, &global).unwrap();
                }
                match mode {
                    "lost" => neighbors.clear(),
                    "truncated" => {
                        neighbors.remove(0);
                    }
                    _ => {}
                }
                let after = if mode == "invalid" {
                    "[tools".into()
                } else {
                    format!("[tools]\nnode={neighbors:?}\n")
                };
                env.write("home/after", &after);
                env.write_exec("bin/mise", CHANGE_NODE_REQUESTS);
                let id = format!("node@{wanted}");
                let out = env
                    .mo()
                    .env("CHANGE", mode)
                    .args([
                        "app",
                        "unuse",
                        "--manager",
                        "mise",
                        "--id",
                        &id,
                        "--scope",
                        "project",
                    ])
                    .output()
                    .unwrap();
                let code = match mode {
                    "ok" => 0,
                    "lost" | "truncated" | "invalid" => 5,
                    _ => 4,
                };
                let log = fs::read_to_string(env.home.join("write")).unwrap_or_default();
                let expected = format!(
                    "--cd {} unuse --no-prune --path {} {id}\n",
                    env.work.display(),
                    cfg.display()
                );
                let writes = if code == 4 { "" } else { &expected };
                if out.status.code() != Some(code)
                    || log != writes
                    || code == 5 && stderr(&out).contains("No write executed")
                {
                    return Err(format!(
                        "{mode} expected {code} and {writes:?}, got {log:?} {out:?}"
                    ));
                }
                Ok(())
            },
        );
    }
}

#[test]
fn prop_agent_upgrade_uses_global_tool_id_and_reads_back_versions() {
    check_prop(
        "global upgrade and exact readback",
        0xA026,
        10,
        |r| (r.range(200), (r.bool(), r.bool())),
        |&(patch, (app, changed))| {
            let env = TestEnv::new("mise-global-upgrade");
            let before = format!("2.1.{patch}");
            let after = format!("2.1.{}", patch + 1);
            let member =
                |version: &str| format!("xdg/data/mise/installs/http-grok/{version}/bin/grok");
            let current = env.write_exec(&member(&before), "#!/bin/sh\nexit 99\n");
            let next = env.root.join(member(&after));
            let request = "[tools]\n\"http:grok\" = \"2.1\"\n";
            let cfg = env.write("xdg/config/mise/config.toml", request);
            env.write_exec(
                "bin/mise",
                r#"#!/bin/sh
set -eu
[ "$1" = --cd ] && [ "$2" = "$PWD" ] && [ -d "$MISE_CEILING_PATHS" ] || exit 93
shift 2
printf '%s\n' "$*" >> "$HOME/log"
if [ "$CHANGE" = yes ]; then
    mkdir -p "$(dirname "$NEXT")"
    cp "$CURRENT" "$NEXT"
fi
"#,
            );
            let domain = if app { "app" } else { "agent" };
            let out = env
                .mo()
                .env("CURRENT", &current)
                .env("NEXT", &next)
                .env("CHANGE", if changed { "yes" } else { "no" })
                .args([domain, "upgrade", "--id", "grok", "--manager", "mise"])
                .output()
                .unwrap();
            let log = fs::read_to_string(env.home.join("log")).unwrap_or_default();
            if !out.status.success()
                || log != "upgrade --global http:grok\n"
                || !current.is_file()
                || next.exists() != changed
                || fs::read_to_string(cfg).unwrap() != request
                || !text(&out).contains(&before)
                || text(&out).contains(&after) != changed
                || text(&out).contains("no change observed") == changed
            {
                return Err(format!("changed={changed}, {log:?}, {}", text(&out)));
            }
            Ok(())
        },
    );
}

fn seed_s4b_equiv_mise(
    env: &TestEnv,
    write_log: &Path,
    g_real: &Path,
    p_real: &Path,
    p_alias: &Path,
    py: &Path,
) {
    let fake_mise = format!(
        r#"#!/bin/sh
set -eu
for a in "$@"; do
  case "$a" in
    unuse)
      printf '%s\n' "$*" >> "{log}"
      case "$*" in
        *"--global"*) printf '[tools]\n' > "{g_real}" ;;
        *) printf '[tools]\n' > "{p_real}" ;;
      esac
      exit 0
      ;;
  esac
done
case "$*" in
  *"config ls --json"*)
    if [ -n "${{MISE_CEILING_PATHS:-}}" ]; then
      printf '[{{"path":"{g_real}","tools":["node"],"override":false}}]\n'
    else
      printf '[{{"path":"{p_alias}","tools":["node"],"override":false}},{{"path":"{py}","tools":["python"],"override":false}},{{"path":"{g_real}","tools":["node"],"override":false}}]\n'
    fi
    ;;
  *) printf '[]\n' ;;
esac
"#,
        log = write_log.display(),
        g_real = g_real.display(),
        p_real = p_real.display(),
        p_alias = p_alias.display(),
        py = py.display(),
    );
    env.write_exec("bin/mise", &fake_mise);
}

#[test]
fn s4b_equivalent_config_and_entry_paths_ignore_unrelated_python_and_node_options() {
    let env = TestEnv::new("s4b-equiv-paths");
    let (real_cfg_dir, alias_cfg_dir) = (
        env.root.join("real-mise-cfg"),
        env.root.join("alias-mise-cfg"),
    );
    fs::create_dir_all(&real_cfg_dir).unwrap();
    symlink(&real_cfg_dir, &alias_cfg_dir).unwrap();
    let (real_global, alias_global) = (
        real_cfg_dir.join("config.toml"),
        alias_cfg_dir.join("config.toml"),
    );
    fs::write(&real_global, "[tools]\nnode = \"22\"\n").unwrap();

    let (real_proj, alias_proj) = (env.root.join("real-proj"), env.root.join("alias-proj"));
    fs::create_dir_all(&real_proj).unwrap();
    symlink(&real_proj, &alias_proj).unwrap();
    let (real_proj_cfg, alias_proj_cfg) =
        (real_proj.join("mise.toml"), alias_proj.join("mise.toml"));
    fs::write(&real_proj_cfg, "[tools]\nnode = \"22\"\n").unwrap();
    let py_file = real_proj.join(".python-version");
    fs::write(&py_file, "latest\n").unwrap();

    let write_log = env.root.join("mise-writes.log");
    seed_s4b_equiv_mise(
        &env,
        &write_log,
        &real_global,
        &real_proj_cfg,
        &alias_proj_cfg,
        &py_file,
    );

    let run = |args: &[&str]| {
        env.mo()
            .current_dir(&alias_proj)
            .env("MISE_CONFIG_DIR", &real_cfg_dir)
            .env("MISE_GLOBAL_CONFIG_FILE", &alias_global)
            .env("NODE_OPTIONS", "--inspect")
            .args(args)
            .output()
            .unwrap()
    };

    assert!(run(&["app", "ls", "--manager", "mise"]).status.success());
    let proj_s = alias_proj.to_str().unwrap();
    for scope in ["global", "project"] {
        let prev = run(&[
            "app",
            "unuse",
            "--manager",
            "mise",
            "--id",
            "node@22",
            "--scope",
            scope,
            "--project-dir",
            proj_s,
            "--preview",
        ]);
        assert!(prev.status.success(), "{scope} preview:\n{}", text(&prev));
    }
    assert!(!write_log.exists(), "previews must not write");

    let unuse = run(&[
        "app",
        "unuse",
        "--manager",
        "mise",
        "--id",
        "node@22",
        "--scope",
        "project",
        "--project-dir",
        proj_s,
    ]);
    assert!(unuse.status.success(), "project unuse:\n{}", text(&unuse));
    assert_eq!(fs::read_to_string(&write_log).unwrap().lines().count(), 1);
}

#[test]
fn s4b_unuse_multiplicity_readback_counterexamples_and_native_exit() {
    for (mode, expected_code, expect_retry, expect_24_missing, expect_unchanged) in [
        ("reduce_sibling", 5, false, true, false),
        ("exact", 0, false, false, false),
        ("unchanged", 0, false, false, true),
        ("corrupt", 5, true, false, false),
        ("exit23", 23, false, false, false),
    ] {
        let env = TestEnv::new(&format!("s4b-mult-{mode}"));
        let proj = env.root.join("proj");
        fs::create_dir_all(&proj).unwrap();
        let cfg = proj.join("mise.toml");
        fs::write(&cfg, "[tools]\nnode = [\"22\", \"24\", \"24\"]\n").unwrap();

        let fake_mise = format!(
            r#"#!/bin/sh
set -eu
for a in "$@"; do
  case "$a" in
    unuse)
      case "$MODE" in
        reduce_sibling) printf '[tools]\nnode = ["24"]\n' > "{cfg}"; exit 0 ;;
        exact) printf '[tools]\nnode = ["24", "24"]\n' > "{cfg}"; exit 0 ;;
        unchanged) exit 0 ;;
        corrupt) printf '[tools\nnode = [\n' > "{cfg}"; exit 0 ;;
        exit23) printf '[tools]\nnode = ["24"]\n' > "{cfg}"; exit 23 ;;
      esac
      ;;
  esac
done
case "$*" in
  *"config ls --json"*)
    if [ -n "${{MISE_CEILING_PATHS:-}}" ]; then
      printf '[]\n'
    else
      printf '[{{"path":"{cfg}","tools":["node"],"override":false}}]\n'
    fi
    ;;
  *) printf '[]\n' ;;
esac
"#,
            cfg = cfg.display(),
        );
        env.write_exec("bin/mise", &fake_mise);

        let out = env
            .mo()
            .current_dir(&proj)
            .env("MODE", mode)
            .args([
                "app",
                "unuse",
                "--manager",
                "mise",
                "--id",
                "node@22",
                "--scope",
                "project",
            ])
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(expected_code),
            "mode={mode} expected exit {expected_code}:\n{}",
            text(&out)
        );
        let combined = text(&out);
        let retried = combined.contains("Retrying read-only query");
        assert_eq!(
            retried, expect_retry,
            "mode={mode} retry mismatch (expected {expect_retry}):\n{combined}",
        );
        if expect_24_missing {
            assert!(
                combined.contains("24 (1/2)"),
                "mode={mode} must name reduced sibling 24 (1/2):\n{combined}"
            );
        }
        if expect_unchanged {
            assert!(
                combined.contains("no change observed"),
                "mode={mode} must report no change observed:\n{combined}"
            );
        }
    }
}

#[test]
fn s4b_global_config_leaf_symlink_to_project_refused_and_env_active_preserved() {
    let env = TestEnv::new("s4b-leaf-symlink-env");
    let cfg_dir = env.root.join("mise-cfg");
    let proj = env.root.join("proj");
    fs::create_dir_all(&cfg_dir).unwrap();
    fs::create_dir_all(&proj).unwrap();
    let proj_cfg = proj.join("mise.toml");
    fs::write(&proj_cfg, "[tools]\nnode = \"22\"\n").unwrap();
    let global_link = cfg_dir.join("config.toml");
    symlink(&proj_cfg, &global_link).unwrap();

    let writes = env.root.join("mise-writes.log");
    env.write_exec(
        "bin/mise",
        &format!(
            r#"#!/bin/sh
set -eu
for a in "$@"; do
  case "$a" in
    unuse|uninstall|upgrade|use) printf '%s\n' "$*" >> "{log}"; exit 0 ;;
  esac
done
case "$*" in
  *"config ls --json"*)
    printf '[{{"path":"{g}","tools":["node"],"override":false}}]\n'
    ;;
  *"ls --current --json node"*)
    printf '[{{"source":{{"type":"env"}},"requested_version":"22","version":"22.14.0","installed":true,"active":true}}]\n'
    ;;
  *) printf '[]\n' ;;
esac
"#,
            log = writes.display(),
            g = global_link.display(),
        ),
    );

    // 1. Env-overridden active source (`type: "env"`, no `path`) must not abort `app ls`
    let ls = env
        .mo()
        .env("MISE_CONFIG_DIR", &cfg_dir)
        .env("MISE_GLOBAL_CONFIG_FILE", &global_link)
        .args(["app", "ls", "--manager", "mise"])
        .output()
        .unwrap();
    assert!(
        ls.status.success(),
        "env active source broke ls:\n{}",
        text(&ls)
    );

    // 2. Global leaf symlink pointing to project/outside file must be refused with exit 4 and 0 writes
    let refused = env
        .mo()
        .env("MISE_CONFIG_DIR", &cfg_dir)
        .env("MISE_GLOBAL_CONFIG_FILE", &global_link)
        .args([
            "app",
            "unuse",
            "--manager",
            "mise",
            "--id",
            "node@22",
            "--scope",
            "global",
        ])
        .output()
        .unwrap();
    assert_eq!(
        refused.status.code(),
        Some(4),
        "global leaf symlink to project must exit 4:\n{}",
        text(&refused)
    );
    assert!(!writes.exists(), "refused leaf symlink must do 0 writes");
    assert_eq!(
        fs::read_to_string(&proj_cfg).unwrap(),
        "[tools]\nnode = \"22\"\n"
    );
}

#[test]
fn prop_agent_upgrade_bump_supports_alternate_mise_backends_and_rejects_non_mise() {
    let cases = [
        ("kimi", "http:kimi", "http-kimi", "kimi"),
        (
            "kimi",
            "npm:@moonshot-ai/kimi-code",
            "npm-moonshot-ai-kimi-code",
            "kimi",
        ),
        ("grok", "http:grok", "http-grok", "grok"),
        ("grok", "grok", "grok", "grok"),
        ("grok", "aqua:x.ai/cli/grok", "aqua-x-ai-cli-grok", "grok"),
        ("mimo", "http:mimo", "http-mimo", "mimo"),
        (
            "mimo",
            "github:XiaomiMiMo/MiMo-Code",
            "github-xiaomi-mi-mo-mi-mo-code",
            "mimo",
        ),
    ];
    check_prop(
        "agent upgrade --bump across alternate mise backends",
        0xB041,
        14,
        |r| ((r.range(cases.len()), r.range(100)), (r.bool(), r.bool())),
        |&((case_idx, patch), (app, changed))| {
            let (alias, tool_id, dir, exe) = cases[case_idx];
            let env = TestEnv::new("mise-bump-alt");
            let before = format!("2.1.{patch}");
            let after = format!("2.1.{}", patch + 1);
            let rel = |version: &str| format!("xdg/data/mise/installs/{dir}/{version}/bin/{exe}");
            let current = env.write_exec(&rel(&before), "#!/bin/sh\nexit 99\n");
            let next = env.root.join(rel(&after));
            let cfg = env.write(
                "xdg/config/mise/config.toml",
                &format!("[tools]\n\"{tool_id}\" = \"{before}\"\n"),
            );
            env.write_exec(
                "bin/mise",
                r#"#!/bin/sh
set -eu
[ "$1" = --cd ] && [ "$2" = "$PWD" ] && [ -d "$MISE_CEILING_PATHS" ] || exit 93
shift 2
printf '%s\n' "$*" >> "$HOME/log"
if [ "$CHANGE" = yes ]; then
    mkdir -p "$(dirname "$NEXT")"
    cp "$CURRENT" "$NEXT"
fi
"#,
            );
            let domain = if app { "app" } else { "agent" };
            let preview = env
                .mo()
                .args([domain, "upgrade", "--bump", "--id", alias, "--preview"])
                .output()
                .unwrap();
            let pv_text = text(&preview);
            let expected_cmd = format!("upgrade --global --bump {tool_id}");
            if !preview.status.success()
                || !pv_text.contains(&expected_cmd)
                || env.home.join("log").exists()
            {
                return Err(format!("preview mismatch: {expected_cmd} vs {pv_text}"));
            }
            let out = env
                .mo()
                .env("CURRENT", &current)
                .env("NEXT", &next)
                .env("CHANGE", if changed { "yes" } else { "no" })
                .args([domain, "upgrade", "--bump", "--id", alias])
                .output()
                .unwrap();
            let log = fs::read_to_string(env.home.join("log")).unwrap_or_default();
            if !out.status.success()
                || log != format!("{expected_cmd}\n")
                || !current.is_file()
                || next.exists() != changed
                || !fs::read_to_string(&cfg).unwrap().contains(tool_id)
                || !text(&out).contains(&before)
                || text(&out).contains(&after) != changed
                || text(&out).contains("no change observed") == changed
            {
                return Err(format!(
                    "changed={changed}, alias={alias}, tool_id={tool_id}, log={log:?}, out={}",
                    text(&out)
                ));
            }
            Ok(())
        },
    );
}

#[test]
fn upgrade_bump_conflicts_with_latest_and_rejects_non_mise() {
    // --bump conflicts with --latest (clap usage error 2), and refuses non-mise apps (exit 4).
    let env = TestEnv::new("mise-bump-reject");
    let conflict = env.run(&[
        "app",
        "upgrade",
        "--id",
        "demo",
        "--latest",
        "--bump",
        "--preview",
    ]);
    assert_eq!(conflict.status.code(), Some(2), "{}", text(&conflict));
    let non_mise = env.run(&[
        "app",
        "upgrade",
        "--manager",
        "homebrew",
        "--id",
        "homebrew/core/demo",
        "--bump",
        "--preview",
    ]);
    assert_eq!(non_mise.status.code(), Some(4), "{}", text(&non_mise));
    assert!(stderr(&non_mise).contains("--bump"), "{}", text(&non_mise));
}

#[test]
fn multi_backend_mise_agents_require_disambiguation_and_replay_selected_source() {
    let env = TestEnv::new("mise-multi-backend");
    let log = env.home.join("writes");
    env.write_exec(
        "xdg/data/mise/installs/http-kimi/2.8.1/kimi",
        "#!/bin/sh\nexit 99\n",
    );
    env.write_exec(
        "xdg/data/mise/installs/npm-moonshot-ai-kimi-code/2.10.2/node_modules/.bin/kimi",
        "#!/bin/sh\nexit 99\n",
    );
    env.write_exec(
        "xdg/data/mise/installs/http-grok/2.0.15/grok",
        "#!/bin/sh\nexit 99\n",
    );
    env.write_exec(
        "xdg/data/mise/installs/grok/2.0.25/grok",
        "#!/bin/sh\nexit 99\n",
    );
    env.write_exec(
        "bin/mise",
        r#"#!/bin/sh
set -eu
case "$*" in
  *"config ls --json"*|*" ls "*) printf '[]\n'; exit 0 ;;
esac
[ "$1" = --cd ] && shift 2
printf '%s\n' "$*" >> "$HOME/writes"
"#,
    );

    // 1. Both Kimi backends appear in agent ls and app ls.
    let agent_ls = env.run(&["agent", "ls"]);
    assert!(agent_ls.status.success(), "{}", text(&agent_ls));
    assert!(text(&agent_ls).contains("2.8.1") && text(&agent_ls).contains("2.10.2"));
    let app_ls = env.run(&["app", "ls"]);
    assert!(app_ls.status.success(), "{}", text(&app_ls));
    let app_text = text(&app_ls);
    assert!(
        app_text.contains("http:kimi@2.8.1")
            && app_text.contains("npm:@moonshot-ai/kimi-code@2.10.2"),
        "{app_text}"
    );

    // 2. Ambiguous kimi upgrade exits 3 with zero writes and lists both keys.
    for domain in ["agent", "app"] {
        let amb = env.run(&[domain, "upgrade", "--id", "kimi", "--bump"]);
        assert_eq!(amb.status.code(), Some(3), "{domain}: {}", text(&amb));
        let msg = text(&amb);
        assert!(
            msg.contains("--manager mise --id http:kimi --scope global")
                && msg.contains("--manager mise --id npm:@moonshot-ai/kimi-code --scope global"),
            "{domain}: {msg}"
        );
    }
    assert!(!log.exists(), "ambiguous multi-backend must not write");

    // 3. Replaying npm:@moonshot-ai/kimi-code runs exactly once with --bump.
    let kimi_npm = env.run(&[
        "app",
        "upgrade",
        "--manager",
        "mise",
        "--id",
        "npm:@moonshot-ai/kimi-code",
        "--scope",
        "global",
        "--bump",
    ]);
    assert!(kimi_npm.status.success(), "{}", text(&kimi_npm));
    assert_eq!(
        fs::read_to_string(&log).unwrap(),
        "upgrade --global --bump npm:@moonshot-ai/kimi-code\n"
    );

    // 4. Ambiguous grok upgrade exits 3; replaying --manager mise --id grok --scope global selects bare `grok`.
    let grok_amb = env.run(&["agent", "upgrade", "--id", "grok", "--bump"]);
    assert_eq!(grok_amb.status.code(), Some(3), "{}", text(&grok_amb));
    let grok_msg = text(&grok_amb);
    assert!(
        grok_msg.contains("--manager mise --id http:grok --scope global")
            && grok_msg.contains("--manager mise --id grok --scope global"),
        "{grok_msg}"
    );
    let grok_sel = env.run(&[
        "agent",
        "upgrade",
        "--manager",
        "mise",
        "--id",
        "grok",
        "--scope",
        "global",
        "--bump",
    ]);
    assert!(grok_sel.status.success(), "{}", text(&grok_sel));
    assert_eq!(
        fs::read_to_string(&log).unwrap(),
        "upgrade --global --bump npm:@moonshot-ai/kimi-code\nupgrade --global --bump grok\n"
    );
}
