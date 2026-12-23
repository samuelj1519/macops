mod common;
#[path = "common/property.rs"]
pub mod property;
use property::check_prop;

use common::{TestEnv, stderr, stdout, text};
use std::{
    fs,
    os::unix::fs::{PermissionsExt as _, symlink},
};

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
fn agent_show_requires_a_known_target_and_does_not_read_shared_skills() {
    let env = TestEnv::new("agent-boundaries");
    env.write(
        "home/.agents/skills/shared-only/SKILL.md",
        "---\nname: shared-only\n---\n",
    );
    let marker = r#"#!/bin/sh
echo "$*" >> "$HOME/unexpected"
exit 99
"#;
    for exe in ["codex", "mise", "other"] {
        env.write_exec(&format!("bin/{exe}"), marker);
    }
    let shared = env.home.join(".agents/skills");
    fs::set_permissions(&shared, fs::Permissions::from_mode(0o000)).unwrap();
    let show = env.run(&["agent", "show", "codex"]);
    fs::set_permissions(&shared, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(show.status.success(), "{}", text(&show));
    assert!(stdout(&show).contains("Codex"));
    assert!(!text(&show).contains("shared-only"));
    let none = env.run(&["agent", "show", "--json"]);
    assert_eq!(none.status.code(), Some(2), "{}", text(&none));
    assert_eq!(none.stdout, b"");
    for verb in ["show", "upgrade", "uninstall"] {
        let unknown = env.run(&["agent", verb, "--id", "other"]);
        assert!(!unknown.status.success(), "{}", text(&unknown));
        assert!(!stdout(&unknown).contains("Codex"));
    }
    assert!(!env.home.join("unexpected").exists());
}

#[test]
fn uninstalled_codex_with_shims_and_config_dir_is_omitted_from_agent_list() {
    let env = TestEnv::new("agent-codex-uninstalled-shims");
    env.write("home/.codex/config.toml", "[plugins]");

    // Seed mise/shims, cmux-cli-shims, and a regular bin symlink pointing into cmux-cli-shims
    let mise_shim = env.write_exec("mise/shims/codex", "#!/bin/sh\nexit 0\n");
    let cmux_shim = env.write_exec(
        "cmux/cmux-cli-shims/SESSION-123/codex",
        "#!/bin/sh\nexit 0\n",
    );
    let link_dir = env.root.join("linked-bin");
    fs::create_dir_all(&link_dir).unwrap();
    symlink(&cmux_shim, link_dir.join("codex")).unwrap();

    let shim_path = format!(
        "{}:{}:{}:/usr/bin:/bin",
        cmux_shim.parent().unwrap().display(),
        mise_shim.parent().unwrap().display(),
        link_dir.display(),
    );

    // With only shims + ~/.codex config dir (and no mise/real binary), Codex must NOT be listed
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
        "uninstalled Codex must not appear due to shims or ~/.codex:\n{}",
        stdout(&listed)
    );

    // When a real executable exists later in PATH, launcher must skip shims and resolve the real binary
    let real_bin = env.write_exec("real/bin/codex", "#!/bin/sh\nexit 0\n");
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
    assert_eq!(arr.len(), 1, "expected exactly Codex row: {rows}");
    assert_eq!(arr[0]["Terminal Agent"], "Codex");
    assert_eq!(
        arr[0]["Source"],
        real_bin.display().to_string(),
        "must resolve real executable instead of shims: {rows}"
    );

    // #15b: plain text `mo agent list` must ALSO omit uninstalled Codex.
    let text_uninstalled = env
        .mo()
        .env("PATH", &shim_path)
        .args(["agent", "list"])
        .output()
        .unwrap();
    assert!(
        !stdout(&text_uninstalled).contains("Codex"),
        "plain text agent list must match --json and omit uninstalled Codex:\n{}",
        text(&text_uninstalled)
    );
}

#[test]
fn path_only_user_agent_is_viewable_and_zcode_is_ignored() {
    let env = TestEnv::new("agent-path-only-user");
    // #15a (ignore ZCode): PATH-only user-registered agent is viewable via `mo agent show customcli`
    // (text & JSON), while a stray `zcode` binary on PATH is NOT discovered as a built-in agent.
    env.write(
        "xdg/config/mo/agents.json",
        r#"{"schema_version":1,"agents":[{"name":"CustomCli","executable":"customcli"}]}"#,
    );
    let custom_bin = env.write_exec("custom-bin/customcli", "#!/bin/sh\nexit 0\n");
    env.write_exec("custom-bin/zcode", "#!/bin/sh\nexit 0\n");
    let cpath = format!("{}:/usr/bin:/bin", custom_bin.parent().unwrap().display());
    let cshow = env
        .mo()
        .env("PATH", &cpath)
        .args(["agent", "show", "customcli"])
        .output()
        .unwrap();
    assert!(cshow.status.success(), "{}", text(&cshow));
    assert!(stdout(&cshow).contains("CustomCli"), "{}", text(&cshow));
    let cjson = env
        .mo()
        .env("PATH", &cpath)
        .args(["agent", "show", "customcli", "--json"])
        .output()
        .unwrap();
    assert!(cjson.status.success(), "{}", text(&cjson));
    let cv: serde_json::Value = serde_json::from_str(&stdout(&cjson)).unwrap();
    assert_eq!(cv["executable"], "customcli");
    for domain in ["agent", "app"] {
        let scoped = env
            .mo()
            .env("PATH", &cpath)
            .args([
                domain,
                "show",
                "--id",
                "customcli",
                "--manager",
                "mise",
                "--json",
            ])
            .output()
            .unwrap();
        assert!(
            !scoped.status.success() && scoped.stdout.is_empty(),
            "{}",
            text(&scoped)
        );
    }
    let zshow = env
        .mo()
        .env("PATH", &cpath)
        .env("MISE_DATA_DIR", "relative/bad")
        .args(["agent", "show", "zcode", "--json"])
        .output()
        .unwrap();
    assert!(
        !zshow.status.success(),
        "zcode must not be discovered as a built-in agent:\n{}",
        text(&zshow)
    );
    let ztext = env
        .mo()
        .env("PATH", &cpath)
        .args(["agent", "show", "zcode"])
        .output()
        .unwrap();
    assert!(
        !ztext.status.success(),
        "zcode must not be discovered in text mode:\n{}",
        text(&ztext)
    );
}

#[test]
fn round2_regression_user_agent_ambiguity_and_filters() {
    let env = TestEnv::new("agent-r2-user");
    // P2 #17: duplicate user agent names in agents.toml return exit 3 (ambiguous), and
    // `--manager` / `--scope` filters are respected on user agents.
    let cfg_dir = env.root.join("xdg/config/mo");
    fs::create_dir_all(&cfg_dir).unwrap();
    let d1 = env.write_exec("user-bin/dup1", "#!/bin/sh\nexit 0\n");
    let _d2 = env.write_exec("user-bin/dup2", "#!/bin/sh\nexit 0\n");
    let upath = format!("{}:/usr/bin:/bin", d1.parent().unwrap().display());
    fs::write(
        cfg_dir.join("agents.json"),
        r#"{"schema_version":1,"agents":[{"name":"Dup","executable":"dup1"},{"name":"Dup","executable":"dup2"}]}"#,
    )
    .unwrap();
    let dup = env
        .mo()
        .env("PATH", &upath)
        .args(["agent", "show", "Dup"])
        .output()
        .unwrap();
    assert_eq!(
        dup.status.code(),
        Some(3),
        "duplicate user agent must exit 3:\n{}",
        text(&dup)
    );
    let filtered = env
        .mo()
        .env("PATH", &upath)
        .args(["agent", "show", "dup1", "--manager", "homebrew"])
        .output()
        .unwrap();
    assert!(
        !filtered.status.success(),
        "mismatched --manager must not match user agent:\n{}",
        text(&filtered)
    );
    let bad_sc = env
        .mo()
        .env("PATH", &upath)
        .args(["agent", "show", "dup1", "--scope", "project"])
        .output()
        .unwrap();
    assert!(
        !bad_sc.status.success(),
        "mismatched --scope must not match user agent:\n{}",
        text(&bad_sc)
    );
}

#[test]
fn round3_p1_8_user_agent_exact_mise_id_beats_builtin_alias() {
    let env = TestEnv::new("agent-r3-uid");
    let cfg_dir = env.root.join("xdg/config/mo");
    fs::create_dir_all(&cfg_dir).unwrap();
    let one_bin = env.write_exec("user-bin/one", "#!/bin/sh\nexit 0\n");
    let mise_log = env.root.join("mise-writes.log");
    let mise_bin = env.write_exec(
        "user-bin/mise",
        &format!(
            "#!/bin/sh\ncase \"$*\" in *ls*) printf '{{}}\\n' ;; *) printf '%s\\n' \"$*\" >> '{}'; exit 0 ;; esac\n",
            mise_log.display()
        ),
    );
    let upath = format!("{}:/usr/bin:/bin", one_bin.parent().unwrap().display());
    assert!(mise_bin.exists());
    // Seed builtin codex install too so a broken rewrite would actually find & mutate it!
    env.write_exec(
        "xdg/data/mise/installs/aqua-openai-codex/0.20.0/bin/codex",
        "#!/bin/sh\nexit 0\n",
    );
    fs::write(
        cfg_dir.join("agents.json"),
        r#"{"schema_version":1,"agents":[{"name":"One","executable":"one","mise_id":"codex"}]}"#,
    )
    .unwrap();
    let run = |args: &[&str]| env.mo().env("PATH", &upath).args(args).output().unwrap();

    // `agent show --id codex --json` MUST open user agent `One`, not builtin `Codex`.
    let show = run(&["agent", "show", "--id", "codex", "--json"]);
    assert!(show.status.success(), "{}", text(&show));
    let doc: serde_json::Value = serde_json::from_str(&stdout(&show)).unwrap();
    assert_eq!(doc["agent"], "One", "{doc}");
    assert_eq!(doc["executable"], "one", "{doc}");

    // `agent upgrade --id codex` and `agent uninstall --id codex@0.20.0` MUST refuse with 0 mise writes.
    let up = run(&["agent", "upgrade", "--id", "codex"]);
    assert!(!up.status.success(), "{}", text(&up));
    let rm = run(&["agent", "uninstall", "--id", "codex@0.20.0"]);
    assert!(!rm.status.success(), "{}", text(&rm));
    assert!(
        !mise_log.exists(),
        "user exact mise_id must never mutate builtin codex"
    );
}

#[test]
fn round4_p2_17_22_agent_empty_user_mise_stderr_and_missing_mise_exit6() {
    let env = TestEnv::new("agent-r4-p2");
    let cfg_dir = env.root.join("xdg/config/mo");
    fs::create_dir_all(&cfg_dir).unwrap();
    let one_bin = env.write_exec("user-bin/one", "#!/bin/sh\nexit 0\n");
    // Fake `mise` returning `[]` for user agent's `mise_id`, while builtin codex exists on disk.
    env.write_exec(
        "user-bin/mise",
        "#!/bin/sh\ncase \"$*\" in *ls*) printf '[]\\n' ;; *) exit 0 ;; esac\n",
    );
    env.write_exec(
        "xdg/data/mise/installs/aqua-openai-codex/0.20.0/bin/codex",
        "#!/bin/sh\nexit 0\n",
    );
    fs::write(
        cfg_dir.join("agents.json"),
        r#"{"schema_version":1,"agents":[{"name":"One","executable":"one","mise_id":"npm:@example/one"}]}"#,
    )
    .unwrap();
    let upath = format!("{}:/usr/bin:/bin", one_bin.parent().unwrap().display());

    // P2 #17b: `agent ls --json` still lists builtin agents + user agent cleanly and reports notice on stderr.
    let ls = env
        .mo()
        .env("PATH", &upath)
        .args(["agent", "ls", "--json"])
        .output()
        .unwrap();
    assert!(ls.status.success(), "{}", text(&ls));
    let jls: serde_json::Value = serde_json::from_str(&stdout(&ls)).unwrap();
    assert!(
        jls.as_array()
            .is_some_and(|a| a.iter().any(|r| r["Terminal Agent"] == "Codex")),
        "{jls}"
    );
    assert!(
        !ls.stderr.is_empty(),
        "expected user-agent mise diagnostic on stderr"
    );

    // P2 #22: missing `mise` on `agent uninstall` exits 6.
    let miss = std::process::Command::new(env!("CARGO_BIN_EXE_macops"))
        .env("HOME", &env.home)
        .env("XDG_DATA_HOME", env.root.join("xdg/data"))
        .env("PATH", "/usr/bin:/bin")
        .args(["agent", "uninstall", "--id", "aqua:openai/codex@0.20.0"])
        .output()
        .unwrap();
    assert_eq!(miss.status.code(), Some(6), "{}", text(&miss));
}

#[test]
fn prop_agent_catalog_first_valid_unique_rows_only() {
    use serde_json::{Value, json};
    check_prop(
        "catalog order",
        0xC401,
        12,
        |r| {
            (0..(3 + r.range(9)))
                .map(|_| (r.range(5), (r.range(5), r.bool())))
                .collect::<Vec<_>>()
        },
        |cases| {
            let env = TestEnv::new("agent-order");
            env.write_exec(
                "bin/mise",
                r#"#!/bin/sh
case "$*" in
  *"--no-config ls --installed --json") echo '{}';;
  *) echo "$*" >> "$HOME/unexpected"; exit 91;;
esac
"#,
            );
            let mut rows = vec![
                json!({"name":"Invalid","executable":"-bad","mise_id":"tool0"}),
                json!({"name":"Builtin","executable":"CoDeX","mise_id":"tool0"}),
                json!({"name":"Invalid","executable":"run0","mise_id":"bad value"}),
                json!({"name":"Builtin","executable":"run0","mise_id":"AQUA:OPENAI/CODEX"}),
            ];
            let mut accepted = Vec::new();
            for (exe, (id, upper)) in [
                (0, (0, false)),
                (1, (0, true)),
                (1, (1, false)),
                (1, (2, true)),
                (2, (2, false)),
            ]
            .iter()
            .chain(cases)
            {
                let name = format!("Unique-{}", rows.len());
                let executable = format!("{}{exe}", if *upper { "RUN" } else { "run" });
                let mise_id = format!("{}{id}", if *upper { "TOOL" } else { "tool" });
                env.write_exec(
                    &format!("bin/{executable}"),
                    "#!/bin/sh\necho run >> \"$HOME/unexpected\"\n",
                );
                rows.push(json!({"name":name,"executable":executable,"mise_id":mise_id}));
                if !accepted.iter().any(|(e, i, _)| e == exe || i == id) {
                    accepted.push((*exe, *id, name));
                }
            }
            env.write(
                "xdg/config/mo/agents.json",
                &json!({"schema_version":1,"agents":rows}).to_string(),
            );
            let out = env.run(&["agent", "ls", "--json"]);
            let got: Vec<Value> =
                serde_json::from_slice(&out.stdout).map_err(|e| format!("{e}: {out:?}"))?;
            let names = got.iter().map(|r| &r["Terminal Agent"]);
            if !out.status.success()
                || out.stderr.is_empty()
                || env.home.join("unexpected").exists()
                || !names.eq(accepted.iter().map(|(_, _, name)| name))
            {
                return Err(format!("expected {accepted:?}, got {out:?}"));
            }
            Ok(())
        },
    );
}

#[test]
fn prop_builtin_installation_is_visible_without_a_mise_program() {
    property::check_prop(
        "disk-only agent discovery",
        1016,
        8,
        |r| (r.bool(), r.range(100)),
        |(dsh, n)| {
            let env = TestEnv::new("offline-discovery");
            let (dir, name, id) = if *dsh {
                ("npm-deepseek-ai-dsh", "dsh", "npm:@deepseek-ai/dsh")
            } else {
                ("aqua-openai-codex", "codex", "aqua:openai/codex")
            };
            let version = format!("1.{n}.0");
            let file = format!("xdg/data/mise/installs/{dir}/{version}/bin/{name}");
            env.write_exec(&file, "#!/bin/sh\necho unexpected > \"$HOME/writes\"\n");
            let list = env.run(&["agent", "list", "--json"]);
            if !list.status.success() || !stdout(&list).contains(&version) {
                return Err(text(&list));
            }
            for section in ["agent", "app"] {
                let out = env.run(&[section, "show", name, "--manager", "mise", "--json"]);
                let row: serde_json::Value =
                    serde_json::from_slice(&out.stdout).map_err(|_| text(&out))?;
                if !out.status.success() || row["id"] != id || row["version"] != version {
                    return Err(text(&out));
                }
            }
            if env.home.join("writes").exists() {
                return Err("candidate executed".into());
            }
            Ok(())
        },
    );
}

#[test]
fn prop_ambiguous_registration_lists_each_candidate_and_preserves_exact_id() {
    property::check_prop(
        "agent name collisions",
        1017,
        9,
        |r| (r.bool(), r.range(5)),
        |(lower, count)| {
            let env = TestEnv::new("agent-collision");
            let key = if *lower { "codex" } else { "Codex" };
            let users: Vec<_> = (0..=*count)
                .map(|i| {
                    env.write_exec(&format!("bin/other{i}"), "#!/bin/sh\nexit 80\n");
                    serde_json::json!({"name":"Codex","executable":format!("other{i}")})
                })
                .collect();
            env.write(
                "xdg/config/mo/agents.json",
                &serde_json::json!({"schema_version":1,"agents":users}).to_string(),
            );
            env.write_exec("bin/codex", "#!/bin/sh\nexit 80\n");
            let id = "aqua:openai/codex";
            for args in [
                vec!["agent", "show", key, "--json"],
                vec!["app", "show", key, "--json"],
                vec!["agent", "upgrade", "--id", key, "--preview"],
            ] {
                let out = env.run(&args);
                let msg = text(&out);
                if out.status.code() != Some(3)
                    || !msg.contains(id)
                    || (0..=*count).any(|i| !msg.contains(&format!("other{i}")))
                {
                    return Err(msg);
                }
            }
            for (token, expected) in [(id, "codex"), ("other0", "other0")] {
                let out = env.run(&["agent", "show", "--id", token, "--json"]);
                let row: serde_json::Value =
                    serde_json::from_slice(&out.stdout).map_err(|_| text(&out))?;
                if !out.status.success() || row["executable"] != expected {
                    return Err(text(&out));
                }
            }
            Ok(())
        },
    );
}

#[test]
fn prop_path_only_agent_and_json_queries_need_no_global_declaration() {
    property::check_prop(
        "launcher-only discovery and machine output",
        1022,
        6,
        |r| (r.range(10000), r.bool()),
        |(n, zh)| {
            let env = TestEnv::new("launcher");
            env.write("home/.codex/config.toml", "[plugins]");
            env.write_exec(
                "xdg/data/mise/installs/http-kimi/1.2.3/bin/kimi",
                "#!/bin/sh\nexit 88\n",
            );
            env.write_exec("bin/mise", "#!/bin/sh\necho '[]'\n");
            env.write(
                "xdg/config/mo/agents.json",
                r#"{"schema_version":1,"agents":[{"name":"CustomCli","executable":"customcli"}]}"#,
            );
            let dir = format!("custom {n}");
            let launch = env.write_exec(&format!("{dir}/customcli"), "#!/bin/sh\nexit 88\n");
            env.write_exec(&format!("{dir}/zcode"), "#!/bin/sh\nexit 88\n");
            let member = format!("demo{n}");
            env.write_exec(
                "bin/skills",
                &format!("#!/bin/sh\nprintf '│    Available Skills\\n│    {member}\\n└\\n'\n"),
            );
            let run = |args: &[&str]| {
                env.mo()
                    .env(
                        "PATH",
                        format!(
                            "{}:{}:/usr/bin:/bin",
                            launch.parent().unwrap().display(),
                            env.bin.display()
                        ),
                    )
                    .env("MO_LANG", if *zh { "zh" } else { "en" })
                    .args(args)
                    .output()
                    .unwrap()
            };
            for args in [vec!["agent", "list"], vec!["agent", "show", "customcli"]] {
                let out = run(&args);
                if !out.status.success()
                    || !stdout(&out).contains("CustomCli")
                    || stdout(&out).contains("Codex")
                    || stdout(&out).contains("ZCode")
                {
                    return Err(text(&out));
                }
            }
            for (args, expected) in [
                (vec!["agent", "list", "--json"], "CustomCli"),
                (
                    vec!["agent", "show", "customcli", "--json"],
                    launch.to_str().unwrap(),
                ),
                (vec!["app", "show", "kimi", "--json"], "http:kimi"),
                (
                    vec!["skill", "doctor", "--fix", "--json"],
                    "skill_doctor_fix",
                ),
                (
                    vec!["pack", "catalog", "owner/pack", "--json"],
                    member.as_str(),
                ),
            ] {
                let out = run(&args);
                let doc: serde_json::Value = serde_json::from_slice(&out.stdout)
                    .map_err(|_| format!("{args:?} {}", text(&out)))?;
                if !out.status.success() || !doc.to_string().contains(expected) {
                    return Err(format!("{args:?} {}", text(&out)));
                }
            }
            Ok(())
        },
    );
}

#[test]
fn prop_targeted_agent_queries_isolate_unrelated_installation_errors() {
    check_prop(
        "selected agent inventory",
        0xA027,
        8,
        |r| (r.range(100), r.bool()),
        |&(patch, registered)| {
            let env = TestEnv::new("agent-targeted");
            env.write("xdg/data/mise/installs/http-grok", "not a directory");
            env.write_exec(
                "bin/mise",
                "#!/bin/sh\necho unexpected >> \"$HOME/log\"\nexit 70\n",
            );
            let version = format!("1.2.{patch}");
            let (target, expected) = if registered {
                env.write(
                    "xdg/config/mo/agents.json",
                    r#"{"schema_version":1,"agents":[{"name":"Example","executable":"example"}]}"#,
                );
                env.write_exec("bin/example", "#!/bin/sh\nexit 90\n");
                ("example", "Example")
            } else {
                env.write_exec(
                    &format!("xdg/data/mise/installs/aqua-openai-codex/{version}/bin/codex"),
                    "#!/bin/sh\nexit 90\n",
                );
                ("codex", "Codex")
            };
            let list = env.run(&["agent", "list", "--json"]);
            if !list.status.success()
                || !stderr(&list).contains("http:grok")
                || !stdout(&list).contains(expected)
            {
                return Err(text(&list));
            }
            for domain in ["agent", "app"] {
                let out = env.run(&[domain, "show", target, "--json"]);
                let detail: serde_json::Value =
                    serde_json::from_slice(&out.stdout).map_err(|_| text(&out))?;
                if !out.status.success()
                    || detail["agent"] != expected
                    || !out.stderr.is_empty()
                    || env.home.join("log").exists()
                {
                    return Err(format!("{domain} {target} {}", text(&out)));
                }
            }
            Ok(())
        },
    );
}

#[test]
fn prop_app_candidates_round_trip_without_inventing_mise_ownership_or_versions() {
    check_prop(
        "agent selection round trip",
        1071,
        4,
        |r| r.range(8000),
        |n| {
            let env = TestEnv::new("registration-round-trip");
            let path_only = format!("tool{n}");
            env.write_exec(&format!("bin/{path_only}"), "#!/bin/sh\nexit 90\n");
            env.write_exec(
                "xdg/data/mise/installs/aqua-openai-codex/1.0.0/bin/codex",
                "#!/bin/sh\nexit 90\n",
            );
            env.write(
                "xdg/config/mo/agents.json",
                &serde_json::json!({
                    "schema_version":1, "agents":[
                        {"name":"Codex","executable":path_only},
                        {"name":path_only,"executable":"alternate"},
                        {"name":"Registered","executable":"mytool","mise_id":"custom"}
                    ]
                })
                .to_string(),
            );
            let versions: Vec<_> = ["1.0.0", "2.0.0"]
                .iter()
                .map(|v| {
                    let root = env.root.join(format!("xdg/data/mise/installs/custom/{v}"));
                    env.write_exec(
                        &format!("xdg/data/mise/installs/custom/{v}/bin/mytool"),
                        "#!/bin/sh\nexit 90\n",
                    );
                    serde_json::json!({"version":v,"installed":true,"install_path":root})
                })
                .collect();
            env.write_exec(
                "bin/mise",
                &format!(
                    "#!/bin/sh\nprintf '%s\\n' '{}'\n",
                    serde_json::json!({"custom":versions})
                ),
            );

            let ambiguous = env.run(&["app", "show", "codex", "--json"]);
            let suggestion = format!("mo agent show --id {path_only}");
            if ambiguous.status.code() != Some(3)
                || !stderr(&ambiguous).contains(&suggestion)
                || stderr(&ambiguous).contains(&format!("--manager mise --id {path_only}"))
            {
                return Err(text(&ambiguous));
            }
            let versioned = env.run(&["app", "show", "codex@1.0.0", "--json"]);
            let row: serde_json::Value =
                serde_json::from_slice(&versioned.stdout).map_err(|_| text(&versioned))?;
            if !versioned.status.success() || row["id"] != "aqua:openai/codex@1.0.0" {
                return Err(text(&versioned));
            }
            // Spec migration (S3, native-first-rebuild-plan.md): absent alias `alternate` must not
            // create false ambiguity; once `bin/alternate` is actually visible, `agent show` exits 3.
            let unique_when_absent = env.run(&["agent", "show", &path_only, "--json"]);
            let absent_doc: serde_json::Value = serde_json::from_slice(&unique_when_absent.stdout)
                .map_err(|_| text(&unique_when_absent))?;
            if !unique_when_absent.status.success() || absent_doc["executable"] != path_only {
                return Err(text(&unique_when_absent));
            }
            env.write_exec("bin/alternate", "#!/bin/sh\nexit 90\n");
            let by_name = env.run(&["agent", "show", &path_only, "--json"]);
            if by_name.status.code() != Some(3) || !stderr(&by_name).contains(&suggestion) {
                return Err(text(&by_name));
            }
            let retry = env.run(&["agent", "show", "--id", &path_only, "--json"]);
            let doc: serde_json::Value =
                serde_json::from_slice(&retry.stdout).map_err(|_| text(&retry))?;
            if !retry.status.success() || doc["executable"] != path_only || !doc["id"].is_null() {
                return Err(text(&retry));
            }
            for token in [format!("{path_only}@99"), "custom@9.0.0".into()] {
                let out = env.run(&["app", "show", "--id", &token, "--json"]);
                if out.status.success() || !out.stdout.is_empty() {
                    return Err(text(&out));
                }
            }
            let out = env.run(&["app", "show", "--id", "custom@2.0.0", "--json"]);
            let doc: serde_json::Value =
                serde_json::from_slice(&out.stdout).map_err(|_| text(&out))?;
            if !out.status.success()
                || doc["version"] != "2.0.0"
                || doc["installs"].as_array().map(Vec::len) != Some(1)
            {
                return Err(text(&out));
            }
            Ok(())
        },
    );
}

#[test]
fn s3_brew_codex_and_npm_kimi_own_launcher_unique_and_independent_entries_ambiguous() {
    let env = TestEnv::new("s3-launcher-own");
    // 1. Homebrew codex + symlinked launcher pointing into its Cellar version bin -> unique!
    let prefix = env.root.join("brew");
    let keg_bin = prefix.join("Cellar/codex/1.0.0/bin/codex");
    env.write_exec("brew/Cellar/codex/1.0.0/bin/codex", "#!/bin/sh\nexit 0\n");
    env.write(
        "brew/Cellar/codex/1.0.0/INSTALL_RECEIPT.json",
        r#"{"source":{"tap":"homebrew/core"}}"#,
    );
    fs::create_dir_all(prefix.join("bin")).unwrap();
    symlink(&keg_bin, prefix.join("bin/codex")).unwrap();
    env.write_exec(
        "brew/bin/brew",
        &format!(
            "#!/bin/sh\ncase \"$1\" in --cellar) echo '{}/Cellar';; --caskroom) echo '{}/Caskroom';; --prefix) echo '{}';; esac\n",
            prefix.display(),
            prefix.display(),
            prefix.display()
        ),
    );
    let path_brew = format!("{}:/usr/bin:/bin", prefix.join("bin").display());
    let brew_only = env
        .mo()
        .env("PATH", &path_brew)
        .args(["app", "show", "codex", "--json"])
        .output()
        .unwrap();
    assert!(brew_only.status.success(), "{}", text(&brew_only));
    let doc: serde_json::Value = serde_json::from_str(&stdout(&brew_only)).unwrap();
    assert_eq!(doc["manager"], "homebrew", "{doc}");

    // Adding an independent mise Codex installation makes short name `codex` genuinely ambiguous (exit 3).
    env.write_exec(
        "xdg/data/mise/installs/aqua-openai-codex/0.20.0/bin/codex",
        "#!/bin/sh\nexit 0\n",
    );
    let with_mise = env
        .mo()
        .env("PATH", &path_brew)
        .args(["app", "show", "codex", "--json"])
        .output()
        .unwrap();
    assert_eq!(with_mise.status.code(), Some(3), "{}", text(&with_mise));

    // 2. npm kimi + its own bin symlink pointing to package.json bin target -> unique!
    // Spec migration (ignore ZCode): uses built-in Kimi instead of removed ZCode.
    let env2 = TestEnv::new("s3-npm-kimi");
    let nprefix = env2.root.join("npmprefix");
    env2.write_exec("npmprefix/bin/node", "#!/bin/sh\nexit 0\n");
    env2.write(
        "npmprefix/lib/node_modules/npm/package.json",
        r#"{"name":"npm","version":"12.2.2"}"#,
    );
    env2.write_exec(
        "npmprefix/lib/node_modules/npm/bin/npm-cli.js",
        "#!/bin/sh\nexit 0\n",
    );
    symlink(
        nprefix.join("lib/node_modules/npm/bin/npm-cli.js"),
        nprefix.join("bin/npm"),
    )
    .unwrap();
    env2.write(
        "npmprefix/lib/node_modules/kimi/package.json",
        r#"{"name":"kimi","version":"1.2.3","bin":{"kimi":"bin/kimi.js"}}"#,
    );
    let kscript = env2.write_exec(
        "npmprefix/lib/node_modules/kimi/bin/kimi.js",
        "#!/bin/sh\nexit 0\n",
    );
    symlink(&kscript, nprefix.join("bin/kimi")).unwrap();
    let path_npm = format!("{}:/usr/bin:/bin", nprefix.join("bin").display());
    let npm_show = env2
        .mo()
        .env("PATH", &path_npm)
        .args(["app", "show", "kimi", "--json"])
        .output()
        .unwrap();
    assert!(npm_show.status.success(), "{}", text(&npm_show));
    let ndoc: serde_json::Value = serde_json::from_str(&stdout(&npm_show)).unwrap();
    assert_eq!(ndoc["manager"], "npm", "{ndoc}");
}

#[test]
fn s3_absent_alias_exact_id_multi_version_uninstall_and_path_only_user_agent_without_mise() {
    let env = TestEnv::new("s3-absent-and-versions");
    env.write_exec(
        "xdg/data/mise/installs/aqua-openai-codex/0.20.0/bin/codex",
        "#!/bin/sh\nexit 0\n",
    );
    env.write_exec(
        "xdg/data/mise/installs/aqua-openai-codex/0.21.0/bin/codex",
        "#!/bin/sh\nexit 0\n",
    );
    env.write_exec(
        "bin/mise",
        r#"#!/bin/sh
case "$*" in
  *"--no-config ls --installed --json") echo '{}';;
  *"uninstall"*)
    echo "$*" >> "$HOME/mise.writes"
    # Simulate sibling 0.22.0 appearing while selected 0.20.0 remains
    mkdir -p "$XDG_DATA_HOME/mise/installs/aqua-openai-codex/0.22.0/bin"
    printf '#!/bin/sh\nexit 0\n' > "$XDG_DATA_HOME/mise/installs/aqua-openai-codex/0.22.0/bin/codex"
    chmod +x "$XDG_DATA_HOME/mise/installs/aqua-openai-codex/0.22.0/bin/codex"
    ;;
  *) echo "$*" >> "$HOME/mise.writes";;
esac
"#,
    );
    // Absent user registration named "Codex" must NOT cause ambiguity on upgrade preview.
    // Spec migration (ignore ZCode): include a PATH-only user registration `SoloCli`.
    env.write(
        "xdg/config/mo/agents.json",
        r#"{"schema_version":1,"agents":[{"name":"Codex","executable":"missing-codex"},{"name":"SoloCli","executable":"solocli"}]}"#,
    );
    let up_agent = env.run(&["agent", "upgrade", "codex", "--preview"]);
    assert!(up_agent.status.success(), "{}", text(&up_agent));
    let up_app = env.run(&["app", "upgrade", "codex", "--preview"]);
    assert!(up_app.status.success(), "{}", text(&up_app));

    // Multi-version uninstall without explicit `@version` must exit 3 listing both full IDs.
    for domain in ["agent", "app"] {
        let amb = env.run(&[domain, "uninstall", "--id", "codex", "--preview"]);
        assert_eq!(amb.status.code(), Some(3), "{domain}: {}", text(&amb));
        assert!(
            stderr(&amb).contains("aqua:openai/codex@0.20.0")
                && stderr(&amb).contains("aqua:openai/codex@0.21.0"),
            "{domain}: {}",
            text(&amb)
        );
    }

    // `action_targets` from `app show` replay cleanly, and uninstalling 0.20.0 while 0.22.0 appears reports `no change observed` (exit 0).
    let show = env.run(&[
        "app",
        "show",
        "--id",
        "aqua:openai/codex@0.20.0",
        "--manager",
        "mise",
        "--json",
    ]);
    assert!(show.status.success(), "{}", text(&show));
    let sdoc: serde_json::Value = serde_json::from_str(&stdout(&show)).unwrap();
    assert_eq!(sdoc["action_targets"]["upgrade"]["id"], "aqua:openai/codex");
    let uninstall_id = sdoc["action_targets"]["uninstall"]["id"].as_str().unwrap();
    assert_eq!(uninstall_id, "aqua:openai/codex@0.20.0");
    let un_run = env.run(&[
        "app",
        "uninstall",
        "--manager",
        "mise",
        "--id",
        uninstall_id,
    ]);
    assert_eq!(un_run.status.code(), Some(0), "{}", text(&un_run));
    assert!(
        stdout(&un_run).contains("no change observed")
            && !text(&un_run).contains("Retrying read-only query"),
        "{}",
        text(&un_run)
    );

    // PATH-only user-registered agent with only launcher on PATH and NO mise binary
    // (plus invalid relative MISE_DATA_DIR) still works.
    let sbin = env.write_exec("soloonly/solocli", "#!/bin/sh\nexit 0\n");
    let spath = format!("{}:/usr/bin:/bin", sbin.parent().unwrap().display());
    for domain in ["agent", "app"] {
        let sout = env
            .mo()
            .env("PATH", &spath)
            .env("MISE_DATA_DIR", "relative/bad")
            .args([domain, "show", "solocli", "--json"])
            .output()
            .unwrap();
        assert!(sout.status.success(), "{domain}: {}", text(&sout));
    }

    // Invalid MISE_DATA_DIR on `agent list` preserves diagnostic on stderr instead of swallowing it.
    let bad_ls = env
        .mo()
        .env("PATH", &spath)
        .env("MISE_DATA_DIR", "relative/bad")
        .args(["agent", "list", "--json"])
        .output()
        .unwrap();
    assert!(bad_ls.status.success(), "{}", text(&bad_ls));
    assert!(
        !bad_ls.stderr.is_empty(),
        "invalid MISE_DATA_DIR diagnostic must be preserved on stderr"
    );
}

#[test]
fn s3_brew_cask_codex_owns_its_caskroom_payload_launcher() {
    let env = TestEnv::new("s3-cask-launcher");
    let prefix = env.root.join("brew");
    let cask_bin = prefix.join("Caskroom/codex/0.25.0/codex");
    env.write_exec("brew/Caskroom/codex/0.25.0/codex", "#!/bin/sh\nexit 0\n");
    env.write(
        "brew/Caskroom/codex/.metadata/INSTALL_RECEIPT.json",
        r#"{"source":{"tap":"homebrew/cask","version":"0.25.0"}}"#,
    );
    env.write(
        "brew/Caskroom/codex/.metadata/0.25.0/20260101000000.000/Casks/codex.rb",
        "# synthetic cask\n",
    );
    fs::create_dir_all(prefix.join("bin")).unwrap();
    symlink(&cask_bin, prefix.join("bin/codex")).unwrap();
    env.write_exec(
        "brew/bin/brew",
        &format!(
            "#!/bin/sh\ncase \"$1\" in --cellar) echo '{}/Cellar';; --caskroom) echo '{}/Caskroom';; --prefix) echo '{}';; esac\n",
            prefix.display(),
            prefix.display(),
            prefix.display()
        ),
    );
    let path_brew = format!("{}:/usr/bin:/bin", prefix.join("bin").display());
    let out = env
        .mo()
        .env("PATH", &path_brew)
        .args(["app", "show", "codex", "--json"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "Homebrew cask with its own Caskroom payload launcher must be unique:\n{}",
        text(&out)
    );
    let doc: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(doc["manager"], "homebrew", "{doc}");
    assert_eq!(doc["id"], "homebrew/cask/codex", "{doc}");
}

#[test]
fn s5_agent_upgrade_verdicts_hints_and_missing_target() {
    let env = TestEnv::new("s5-agent-verdicts");
    env.write_exec(
        "xdg/data/mise/installs/aqua-openai-codex/0.20.0/bin/codex",
        "#!/bin/sh\nexit 0\n",
    );
    env.write_exec(
        "bin/mise",
        r#"#!/bin/sh
case "$*" in
  *"--no-config ls --installed --json") echo '{}';;
  *"upgrade"*)
    case "${FAKE_MODE:-same}" in
      same) exit 0;;
      add)
        mkdir -p "$XDG_DATA_HOME/mise/installs/aqua-openai-codex/0.21.0/bin"
        printf '#!/bin/sh\nexit 0\n' > "$XDG_DATA_HOME/mise/installs/aqua-openai-codex/0.21.0/bin/codex"
        chmod +x "$XDG_DATA_HOME/mise/installs/aqua-openai-codex/0.21.0/bin/codex"
        exit 0;;
      fail) echo "network error" >&2; exit 1;;
      vanish) rm -rf "$XDG_DATA_HOME/mise/installs/aqua-openai-codex/0.20.0"; exit 0;;
    esac
    ;;
esac
"#,
    );

    // 1. Unchanged without --bump shows `= Not upgraded`, Still at, and --bump hint.
    let same = env
        .mo()
        .env("FAKE_MODE", "same")
        .args(["agent", "upgrade", "codex"])
        .output()
        .unwrap();
    assert_eq!(same.status.code(), Some(0), "{}", text(&same));
    let s_out = stdout(&same);
    assert!(
        s_out.contains("= Not upgraded (unchanged)")
            && s_out.contains("Still at 0.20.0")
            && s_out.contains("--bump"),
        "{s_out}"
    );

    // 2. Unchanged with --bump omits the --bump hint.
    let same_bump = env
        .mo()
        .env("FAKE_MODE", "same")
        .args(["agent", "upgrade", "codex", "--bump"])
        .output()
        .unwrap();
    assert_eq!(same_bump.status.code(), Some(0), "{}", text(&same_bump));
    let bump_out = stdout(&same_bump);
    assert!(
        bump_out.contains("= Not upgraded (unchanged)") && !bump_out.contains("rerun with --bump"),
        "{bump_out}"
    );

    // 3. Failure preserves native exit 1 and reports No local change.
    let fail = env
        .mo()
        .env("FAKE_MODE", "fail")
        .args(["agent", "upgrade", "codex"])
        .output()
        .unwrap();
    assert_eq!(fail.status.code(), Some(1), "{}", text(&fail));
    assert!(
        stdout(&fail).contains("✗ Upgrade failed (exit status 1)")
            && stdout(&fail).contains("No local change"),
        "{}",
        text(&fail)
    );

    // 4. Additive upgrade shows `✓ Upgraded` and `Added 0.21.0`.
    let add = env
        .mo()
        .env("FAKE_MODE", "add")
        .args(["agent", "upgrade", "codex"])
        .output()
        .unwrap();
    assert_eq!(add.status.code(), Some(0), "{}", text(&add));
    assert!(
        stdout(&add).contains("✓ Upgraded")
            && stdout(&add).contains("Added 0.21.0 (installed: 0.20.0, 0.21.0)"),
        "{}",
        text(&add)
    );

    // 5. Target vanishing on exit 0 returns exit 5 with anomaly verdict.
    let _ = fs::remove_dir_all(
        env.root
            .join("xdg/data/mise/installs/aqua-openai-codex/0.21.0"),
    );
    let gone = env
        .mo()
        .env("FAKE_MODE", "vanish")
        .args(["agent", "upgrade", "codex"])
        .output()
        .unwrap();
    assert_eq!(gone.status.code(), Some(5), "{}", text(&gone));
    assert!(
        stdout(&gone).contains("✗ Upgrade verification failed (exit status 5)")
            && stderr(&gone).contains("readback unverified"),
        "{}",
        text(&gone)
    );
}

#[test]
fn s6_agent_upgrade_labels_keep_stable_action_ids_and_detail_shows_global_config() {
    let env = TestEnv::new("s6-agent-labels-config");
    env.write_exec(
        "xdg/data/mise/installs/aqua-openai-codex/0.20.0/bin/codex",
        "#!/bin/sh\nexit 0\n",
    );
    let cfg = env.write(
        "xdg/config/mise/config.toml",
        "[tools]\n\"aqua:openai/codex\" = \"0.20.0\"\n",
    );
    env.write_exec(
        "bin/mise",
        "#!/bin/sh\ncase \"$*\" in *\"ls --installed --json\") echo '{}';; esac\n",
    );

    let pv_std = env
        .mo()
        .env("MISE_GLOBAL_CONFIG_FILE", &cfg)
        .args(["agent", "upgrade", "codex", "--preview", "--json"])
        .output()
        .unwrap();
    assert!(pv_std.status.success(), "{}", text(&pv_std));
    let doc_std: serde_json::Value = serde_json::from_str(&stdout(&pv_std)).unwrap();
    assert_eq!(doc_std["action"], "Upgrade");
    assert_eq!(doc_std["action_label"], "Upgrade (within config)");

    let pv_bump = env
        .mo()
        .env("MISE_GLOBAL_CONFIG_FILE", &cfg)
        .args(["agent", "upgrade", "codex", "--bump", "--preview", "--json"])
        .output()
        .unwrap();
    assert!(pv_bump.status.success(), "{}", text(&pv_bump));
    let doc_bump: serde_json::Value = serde_json::from_str(&stdout(&pv_bump)).unwrap();
    assert_eq!(doc_bump["action"], "Upgrade (--bump)");
    assert_eq!(
        doc_bump["action_label"],
        "Upgrade to latest & edit config (--bump)"
    );

    let py = r#"
import fcntl, os, pty, select, subprocess, sys, termios, time
mo, home, path, cfg, xdg_data = sys.argv[1:]
m, s = pty.openpty()
env = {"HOME": home, "PATH": path, "XDG_DATA_HOME": xdg_data, "MISE_GLOBAL_CONFIG_FILE": cfg, "TERM": "xterm-256color", "NO_COLOR": "1"}
p = subprocess.Popen([mo, "agent", "show", "codex"], cwd=home, stdin=s, stdout=s, stderr=s, start_new_session=True, preexec_fn=lambda: fcntl.ioctl(0, termios.TIOCSCTTY, 0), env=env)
os.close(s)
buf, quit_sent = bytearray(), False
end = time.monotonic() + 8
while time.monotonic() < end and p.poll() is None:
    if select.select([m], [], [], 0.1)[0]:
        try:
            c = os.read(m, 4096)
            if not c: break
            buf.extend(c)
        except OSError: break
    if not quit_sent and b"Global config" in buf and b"Upgrade (within config)" in buf:
        quit_sent = True
        os.write(m, b"q")
try:
    rc = p.wait(timeout=3)
finally:
    if p.poll() is None: p.kill(); p.wait()
    os.close(m)
    sys.stdout.buffer.write(buf)
assert quit_sent, buf.decode("utf-8", "replace")
sys.exit(rc)
"#;
    let path = format!("{}:/usr/bin:/bin", env.root.join("bin").display());
    let xdg_data = env.root.join("xdg/data");
    let pty_out = std::process::Command::new("python3")
        .args([
            "-c",
            py,
            env!("CARGO_BIN_EXE_macops"),
            env.home.to_str().unwrap(),
            &path,
            cfg.to_str().unwrap(),
            xdg_data.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let body = String::from_utf8_lossy(&pty_out.stdout);
    assert_eq!(pty_out.status.code(), Some(0), "{body}");
    assert!(
        body.contains("Version")
            && body.contains("Global config")
            && body.contains("0.20.0")
            && body.contains("Upgrade (within config)")
            && body.contains("Upgrade to latest & edit config (--bump)"),
        "{body}"
    );
}

#[test]
fn dynamic_mise_backend_metadata_discovers_short_names_and_supports_write_preview() {
    let env = TestEnv::new("mise-dynamic-backend-meta");
    env.write_exec("bin/mise", "#!/bin/sh\necho '[]'\n");
    for (dir, full, ver, exe) in [
        (
            "agy",
            "aqua:google-antigravity/antigravity-cli",
            "1.6.3",
            "agy",
        ),
        ("codex", "aqua:openai/codex", "0.179.0", "codex"),
        ("oh-my-pi", "github:can1357/oh-my-pi", "19.8.6", "omp"),
    ] {
        env.write(
            &format!("xdg/data/mise/installs/{dir}/.mise.backend.toml"),
            &format!("short = \"{dir}\"\nfull = \"{full}\"\nexplicit_backend = false\n"),
        );
        env.write_exec(
            &format!("xdg/data/mise/installs/{dir}/{ver}/bin/{exe}"),
            "#!/bin/sh\nexit 0\n",
        );
    }

    // Unrelated tool directory must NOT be claimed as Codex.
    env.write(
        "xdg/data/mise/installs/codex-other/.mise.backend.toml",
        "short = \"codex-other\"\nfull = \"aqua:other/tool\"\n",
    );
    env.write_exec(
        "xdg/data/mise/installs/codex-other/1.0.0/bin/one",
        "#!/bin/sh\nexit 0\n",
    );

    // Symlinked .mise.backend.toml must be ignored.
    let target = env.write(
        "outside.toml",
        "short = \"grok\"\nfull = \"http:grok\"\nexplicit_backend = false\n",
    );
    env.write_exec(
        "xdg/data/mise/installs/evil/9.9.9/bin/grok",
        "#!/bin/sh\nexit 0\n",
    );
    symlink(
        &target,
        env.root
            .join("xdg/data/mise/installs/evil/.mise.backend.toml"),
    )
    .unwrap();

    env.write(
        "xdg/config/mise/config.toml",
        "[tools]\nagy = \"latest\"\ncodex = \"latest\"\noh-my-pi = \"latest\"\n",
    );

    let list = env.run(&["agent", "list", "--json"]);
    assert!(list.status.success(), "{}", text(&list));
    let rows: serde_json::Value = serde_json::from_str(&stdout(&list)).unwrap();
    let list_text = rows.to_string();
    for expected in [
        "agy (Antigravity CLI)",
        "1.6.3",
        "Codex",
        "0.179.0",
        "omp (Oh My Pi)",
        "19.8.6",
    ] {
        assert!(list_text.contains(expected), "missing {expected}: {rows}");
    }
    assert!(!list_text.contains("9.9.9"), "symlink dir leaked: {rows}");
    assert!(
        !list_text.contains("codex-other"),
        "unrelated leaked: {rows}"
    );

    let show_omp = env.run(&["agent", "show", "oh-my-pi", "--json"]);
    assert!(show_omp.status.success(), "{}", text(&show_omp));
    let omp_doc: serde_json::Value = serde_json::from_str(&stdout(&show_omp)).unwrap();
    assert_eq!(omp_doc["id"], "oh-my-pi", "{omp_doc}");
    assert_eq!(omp_doc["version"], "19.8.6", "{omp_doc}");

    for id in ["oh-my-pi", "agy", "codex"] {
        let up = env.run(&["agent", "upgrade", "--id", id, "--preview"]);
        assert!(
            up.status.success() && stdout(&up).contains(&format!("upgrade --global {id}")),
            "{id}: {}",
            text(&up)
        );
    }
    let rm_agent = env.run(&["agent", "uninstall", "--id", "oh-my-pi@19.8.6", "--preview"]);
    assert!(
        rm_agent.status.success() && stdout(&rm_agent).contains("uninstall oh-my-pi@19.8.6"),
        "{}",
        text(&rm_agent)
    );
    let rm_app = env.run(&[
        "app",
        "uninstall",
        "--manager",
        "mise",
        "--id",
        "agy@1.6.3",
        "--preview",
    ]);
    assert!(
        rm_app.status.success() && stdout(&rm_app).contains("uninstall agy@1.6.3"),
        "{}",
        text(&rm_app)
    );
}
