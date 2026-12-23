use super::{Identity, Operation, path_chain, query};
use crate::{
    native_app::execution::{Launch, Workspace},
    object::ObjectKey,
};
use std::{
    cell::Cell,
    collections::BTreeMap,
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::ExitCode,
};

#[test]
fn a_bound_ancestor_cannot_be_replaced_by_a_symlink_or_regular_file() -> Result<(), String> {
    let scratch = Workspace::open()?;
    let base = scratch.scratch_dir("base")?;
    let original = base.join("original");
    let moved = base.join("moved");
    fs::create_dir(&original).map_err(|e| e.to_string())?;
    let leaf = original.join("member/SKILL.md");
    let chain = path_chain(&base, &leaf)?;
    assert_eq!(chain.len(), 2);
    fs::rename(&original, &moved).map_err(|e| e.to_string())?;
    symlink(&moved, &original).map_err(|e| e.to_string())?;
    assert!(path_chain(&base, &leaf).is_err());
    assert!(chain[1].check().is_err());
    fs::remove_file(&original).map_err(|e| e.to_string())?;
    fs::write(&original, "").map_err(|e| e.to_string())?;
    assert!(path_chain(&base, &leaf).is_err());
    assert!(Identity::directory(&original).is_err());
    let link = base.join("hardlink");
    fs::hard_link(&original, &link).map_err(|e| e.to_string())?;
    assert!(path_chain(&base, &link).is_err());
    Ok(())
}

#[test]
fn a_start_failure_never_calls_readback_and_preview_never_checks_or_launches()
-> Result<(), Box<dyn std::error::Error>> {
    let scratch = Workspace::open()?;
    let cwd = scratch.scratch_dir("target")?;
    let launch = Launch {
        program: cwd.join("missing"),
        leading: vec![],
        env: BTreeMap::new(),
    };
    let key = ObjectKey::new("fixture", "demo", &cwd.display().to_string());
    let check = Cell::new(0);
    let read = Cell::new(0);
    let after = Cell::new(0);
    let operation = Operation {
        action: "安装",
        action_id: "Install",
        kind: super::ActionKind::Other,
        key: &key,
        launch: &launch,
        cwd: &cwd,
        args: &[],
        project: false,
        environment: &[],
        impact: "fixture",
    };
    // Spec migration: native start failure returns exit code 6 per interaction.md exit-code table.
    for (preview, code) in [(true, ExitCode::SUCCESS), (false, ExitCode::from(6))] {
        let result = operation.run(
            preview,
            || {
                check.set(check.get() + 1);
                Ok(())
            },
            || {
                read.set(read.get() + 1);
                Ok((false, String::new()))
            },
            |_| {
                after.set(after.get() + 1);
                Ok(())
            },
        )?;
        assert_eq!(result, code);
    }
    assert_eq!(check.get(), 1);
    assert_eq!(read.get(), 0);
    assert_eq!(after.get(), 0);
    assert!(query(&launch, &cwd, &[]).is_err());

    let diagnostic = Launch {
        program: PathBuf::from("/bin/sh"),
        leading: vec![],
        env: BTreeMap::new(),
    };
    let result = query(
        &diagnostic,
        &cwd,
        &["-c".into(), "printf diagnostic >&2".into()],
    );
    assert!(result.is_err_and(|message| message.contains("diagnostic")));
    Ok(())
}

// Migrated from private `native_write` helper: Wave 3B inlined env setup into `Operation::run_plan`.
// Protected behavior: only allowlisted `environment` keys are overlaid from `launch.env`, and
// `GIT_*` redirect variables are stripped when `project == true` and left untouched when `false`.
#[test]
fn operation_overlays_selected_home_and_clears_only_project_redirects()
-> Result<(), Box<dyn std::error::Error>> {
    let scratch = Workspace::open()?;
    let cwd = scratch.scratch_dir("env-check")?;
    let out_project = cwd.join("out-project");
    let out_non_project = cwd.join("out-non-project");
    let launch = Launch {
        program: PathBuf::from("/bin/sh"),
        leading: vec![],
        env: BTreeMap::from([
            ("CODEX_HOME".into(), "/selected/codex".into()),
            ("MO_UNLISTED_SENTINEL".into(), "should-not-overlay".into()),
        ]),
    };
    let key = ObjectKey::new("fixture", "demo", &cwd.display().to_string());

    for (project, target) in [(true, &out_project), (false, &out_non_project)] {
        let script = format!(
            "printf '%s|%s|%s' \"${{CODEX_HOME-}}\" \"${{MO_UNLISTED_SENTINEL-}}\" \"${{GIT_WORK_TREE-}}\" > {}",
            crate::util::quote(&target.display().to_string())
        );
        let args = vec!["-c".to_owned(), script];
        let op = Operation::new(
            ("检查", &key, "fixture"),
            (&launch, &cwd, &args),
            (project, &["CODEX_HOME"]),
        );
        let code = op.run_native(false, || Ok(()))?;
        assert_eq!(code, ExitCode::SUCCESS);
    }

    assert_eq!(fs::read_to_string(&out_project)?, "/selected/codex||");
    assert!(
        fs::read_to_string(&out_non_project)?.starts_with("/selected/codex||"),
        "unlisted launch.env key must never be overlaid"
    );
    Ok(())
}

fn fake_gitdir(dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dir.join("objects"))?;
    fs::create_dir_all(dir.join("refs"))?;
    fs::write(dir.join("HEAD"), "ref: refs/heads/main\n")?;
    fs::write(dir.join("config"), "[core]\n\tbare = false\n")
}

/// Contract for the process-free work tree walk that replaced three `git rev-parse` calls.
#[test]
fn worktree_walk_accepts_real_and_linked_trees_and_rejects_bare_home_and_overrides()
-> Result<(), Box<dyn std::error::Error>> {
    use super::worktree;
    let scratch = Workspace::open()?;
    let home = scratch.scratch_dir("home")?.canonicalize()?;
    let repo = home.join("repo");
    fake_gitdir(&repo.join(".git"))?;
    fs::create_dir_all(repo.join("src/deep"))?;
    let tree = worktree(&repo.join("src/deep"), &home)?;
    assert_eq!(tree.root.path, repo);
    assert_eq!(tree.meta.1.path, repo.join(".git"));

    // Linked work tree: `.git` file with a relative `gitdir:` and a `commondir`.
    let linked = home.join("linked");
    let admin = repo.join(".git/worktrees/linked");
    fs::create_dir_all(&admin)?;
    fs::create_dir_all(&linked)?;
    fs::write(admin.join("HEAD"), "ref: refs/heads/topic\n")?;
    fs::write(admin.join("commondir"), "../..\n")?;
    fs::write(
        linked.join(".git"),
        "gitdir: ../repo/.git/worktrees/linked\n",
    )?;
    let tree = worktree(&linked, &home)?;
    assert_eq!(tree.root.path, linked);
    assert_eq!(tree.meta.1.path, admin);

    // Inside the git directory, a bare repository, `$HOME` itself and a repository at `$HOME`.
    assert!(worktree(&repo.join(".git/refs"), &home).is_err());
    let bare = home.join("bare.git");
    fake_gitdir(&bare)?;
    assert!(worktree(&bare, &home).is_err());
    assert!(worktree(&home, &home).is_err());
    fake_gitdir(&home.join(".git"))?;
    fs::create_dir_all(home.join("plain"))?;
    assert!(worktree(&home.join("plain"), &home).is_err());
    fs::remove_dir_all(home.join(".git"))?;

    // Configuration that moves or removes the work tree.
    for config in [
        "[core]\n\tbare = true\n",
        "[core]\n\tworktree = /elsewhere\n",
        "[include]\n\tpath = other\n",
    ] {
        fs::write(repo.join(".git/config"), config)?;
        assert!(worktree(&repo, &home).is_err(), "{config}");
    }
    fs::write(repo.join(".git/config"), "[core]\n\tbare = false # keep\n")?;
    assert!(worktree(&repo, &home).is_ok());

    // A symlinked `.git` and a `.git` file without `gitdir:` are refused.
    let odd = home.join("odd");
    fs::create_dir_all(&odd)?;
    symlink(repo.join(".git"), odd.join(".git"))?;
    assert!(worktree(&odd, &home).is_err());
    fs::remove_file(odd.join(".git"))?;
    fs::write(odd.join(".git"), "not a gitfile\n")?;
    assert!(worktree(&odd, &home).is_err());
    Ok(())
}

/// The walk agrees with `git rev-parse` on a repository made by real git.
#[test]
fn worktree_walk_matches_git_rev_parse_on_a_real_repository()
-> Result<(), Box<dyn std::error::Error>> {
    let git = Path::new("/usr/bin/git");
    if !git.exists() {
        return Ok(());
    }
    let scratch = Workspace::open()?;
    let home = scratch.scratch_dir("home")?.canonicalize()?;
    let repo = home.join("real");
    fs::create_dir_all(repo.join("nested"))?;
    let init = std::process::Command::new(git)
        .args(["init", "-q"])
        .current_dir(&repo)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()?;
    if !init.success() {
        return Ok(());
    }
    let tree = super::worktree(&repo.join("nested"), &home)?;
    let top = std::process::Command::new(git)
        .args(["rev-parse", "--show-toplevel", "--absolute-git-dir"])
        .current_dir(repo.join("nested"))
        .env_clear()
        .env("HOME", &home)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()?;
    let text = String::from_utf8(top.stdout)?;
    let mut lines = text.lines();
    assert_eq!(
        lines.next().map(PathBuf::from),
        Some(tree.root.path.clone())
    );
    assert_eq!(lines.next().map(PathBuf::from), Some(tree.meta.1.path));
    Ok(())
}

#[test]
fn core_override_parser_reads_only_the_core_section() {
    use super::core_overrides;
    assert!(core_overrides("[core]\nbare = true\n"));
    assert!(core_overrides("[CORE]\n  Bare = YES\n"));
    assert!(core_overrides("[core]\nbare\n"));
    assert!(core_overrides("[core]\nworktree = ../x\n"));
    assert!(core_overrides("[includeIf \"gitdir:~/\"]\npath = x\n"));
    assert!(!core_overrides(
        "[core]\nbare = false\n[remote \"origin\"]\nbare = true\n"
    ));
    assert!(!core_overrides("; bare = true\n# [core]\n"));
}

// Migrated from `executable_in`: Wave 3B consolidated PATH lookup into `super::executable`.
// Re-executes this test in an isolated child process so `PATH` is never mutated concurrently.
/// CE-F5: a `PATH` entry outside a rejected root that links into one is refused too.
#[test]
fn executable_rejects_links_that_resolve_into_rejected_roots()
-> Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::fs::PermissionsExt as _;
    const MODE: &str = "MACOPS_EXEC_TEST_MODE";
    if let Ok(mode) = std::env::var(MODE) {
        let want = std::env::var("MACOPS_EXEC_EXPECT").unwrap_or_default();
        match mode.as_str() {
            "reject_shims" => assert!(super::executable("tool", &["shims"]).is_err()),
            "allow_all" => assert!(super::executable("tool", &[]).is_ok()),
            "fallback_real" => {
                let found = super::executable("tool", &["shims"])?;
                assert_eq!(found.path, PathBuf::from(want));
            }
            other => panic!("unexpected mode {other}"),
        }
        return Ok(());
    }

    let scratch = Workspace::open()?;
    let shims = scratch.scratch_dir("mise/shims")?;
    let bin = scratch.scratch_dir("bin")?;
    let real = scratch.scratch_dir("real")?;
    for dir in [&shims, &real] {
        let tool = dir.join("tool");
        fs::write(&tool, "#!/bin/sh\n")?;
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o755))?;
    }
    symlink(shims.join("tool"), bin.join("tool"))?;
    let bin_and_shims = std::env::join_paths([&bin, &shims])?;
    let bin_and_real = std::env::join_paths([&bin, &real])?;
    let real_canon = real.join("tool").canonicalize()?;

    for (mode, path, expect) in [
        ("reject_shims", &bin_and_shims, ""),
        ("allow_all", &bin_and_shims, ""),
        (
            "fallback_real",
            &bin_and_real,
            real_canon.to_str().unwrap_or(""),
        ),
    ] {
        let out = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "dispatch::tests::executable_rejects_links_that_resolve_into_rejected_roots",
                "--nocapture",
            ])
            .env(MODE, mode)
            .env("PATH", path)
            .env("MACOPS_EXEC_EXPECT", expect)
            .output()?;
        assert!(
            out.status.success(),
            "mode {mode} failed:\n{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(())
}

// Migrated from `operation.line()`/`argv()`/`details()`: Wave 3B inlined preview formatting into
// `show_preview`. Protected behavior: `Operation::run_plan` runs readback twice on transient error,
// calls `after(true)` only when exit succeeded AND readback observed a change, and CE-F4 holds
// SIGINT in non-TTY mode so `child.wait()` and readback always complete.
#[test]
fn operation_readback_retries_once_and_non_tty_sigint_waits_and_reads_back()
-> Result<(), Box<dyn std::error::Error>> {
    let scratch = Workspace::open()?;
    let cwd = scratch.scratch_dir("readback")?;
    let launch = Launch {
        program: PathBuf::from("/bin/sh"),
        leading: vec![],
        env: BTreeMap::new(),
    };
    let key = ObjectKey::new("fixture", "demo", &cwd.display().to_string());
    let args = vec!["-c".to_owned(), "true".to_owned()];
    let op = Operation::new(
        ("更新", &key, "fixture"),
        (&launch, &cwd, &args),
        (false, &[]),
    );

    let reads = Cell::new(0);
    let after_val = Cell::new(None);
    let code = op.run(
        false,
        || Ok(()),
        || {
            let n = reads.get() + 1;
            reads.set(n);
            if n == 1 {
                Err("transient".into())
            } else {
                Ok((true, "version 2".into()))
            }
        },
        |changed| {
            after_val.set(Some(changed));
            Ok(())
        },
    )?;
    assert_eq!(code, ExitCode::SUCCESS);
    assert_eq!(reads.get(), 2);
    assert_eq!(after_val.get(), Some(true));

    // Non-zero exit must report `after(false)` even if readback says changed=true.
    let fail_args = vec!["-c".to_owned(), "exit 7".to_owned()];
    let fail_op = Operation::new(
        ("更新", &key, "fixture"),
        (&launch, &cwd, &fail_args),
        (false, &[]),
    );
    let fail_after = Cell::new(None);
    let code = fail_op.run(
        false,
        || Ok(()),
        || Ok((true, "changed".into())),
        |changed| {
            fail_after.set(Some(changed));
            Ok(())
        },
    )?;
    assert_eq!(code, ExitCode::from(7));
    assert_eq!(fail_after.get(), Some(false));

    // CE-F4: child interrupted by SIGINT still finishes `wait()` and executes readback.
    let int_args = vec!["-c".to_owned(), "kill -INT $$".to_owned()];
    let int_op = Operation::new(
        ("中断", &key, "fixture"),
        (&launch, &cwd, &int_args),
        (false, &[]),
    );
    let int_reads = Cell::new(0);
    let code = int_op.run(
        false,
        || Ok(()),
        || {
            int_reads.set(int_reads.get() + 1);
            Ok((false, "unchanged".into()))
        },
        |_| Ok(()),
    )?;
    // Spec migration: native SIGINT preserves exit code 130 per interaction.md exit-code table.
    assert_eq!(code, ExitCode::from(130));
    assert_eq!(int_reads.get(), 1, "CE-F4: readback must run after SIGINT");

    // #13 regression: valid Git config with non-ASCII UTF-8 section must not panic on byte slice.
    assert!(!super::core_overrides(
        "[diff \"中文\"]\n\tcommand = true\n"
    ));
    assert!(super::core_overrides(
        "[includeIf \"gitdir:~/中文/\"]\n\tpath = x\n"
    ));

    // #7 regression: write exit 0 with twice-failing readback returns exit code 5.
    let fail_reads = Cell::new(0);
    let ok_args = ["-c".into(), "true".into()];
    let ok_op = Operation::new(
        ("写", &key, "fixture"),
        (&launch, &cwd, &ok_args),
        (false, &[]),
    );
    let rb_code = ok_op.exec(
        false,
        || Ok(()),
        || {
            fail_reads.set(fail_reads.get() + 1);
            Err("permanent readback err".into())
        },
    )?;
    assert_eq!(rb_code, ExitCode::from(5));
    assert_eq!(fail_reads.get(), 2);
    Ok(())
}

#[test]
fn prop_readback_preserves_native_failure_and_only_retries_unknowns() {
    let key = ObjectKey::new("example", "id", "/fixture");
    let mut rng = crate::prop_tests::property::Rng::from_salt(883);
    for status in [0, 6, 130, 1 + u8::try_from(rng.range(255)).unwrap()] {
        for first in [None, Some(false), Some(true)] {
            for second in [None, Some(false), Some(true)] {
                let calls = Cell::new(0);
                let read = || {
                    let i = calls.replace(calls.get() + 1);
                    match [first, second][i] {
                        Some(changed) => super::ReadbackOutcome::Verified {
                            changed,
                            facts: "observed".into(),
                        },
                        None => super::ReadbackOutcome::Unverified("unknown".into()),
                    }
                };
                let (code, observed) =
                    super::readback(&key, ExitCode::from(status), status == 0, &read).unwrap();
                let fact = first.or(second);
                let expected = match (status, fact) {
                    (0, None) => 5,
                    _ => status,
                };
                assert_eq!(code, ExitCode::from(expected));
                assert_eq!(observed, fact.map(|v| v && status == 0));
                assert_eq!(calls.get(), if first.is_some() { 1 } else { 2 });
            }
        }
        // ConfirmedFailure must never retry and must preserve non-zero native status over exit_code.
        for fail_code in [1u8, 5u8] {
            let calls = Cell::new(0);
            let read = || {
                calls.set(calls.get() + 1);
                super::ReadbackOutcome::ConfirmedFailure {
                    exit_code: fail_code,
                    changed: false,
                    facts: "confirmed deviation".into(),
                }
            };
            let (code, observed) =
                super::readback(&key, ExitCode::from(status), status == 0, &read).unwrap();
            let expected = if status == 0 { fail_code } else { status };
            assert_eq!(code, ExitCode::from(expected));
            assert_eq!(observed, Some(false));
            assert_eq!(calls.get(), 1);
        }
    }
}

#[test]
fn prop_upgrade_verdict_classification_invariants() {
    use super::{ReadbackOutcome as Ro, classify_upgrade_outcome};
    use crate::terminal::presentation::Tone;
    let key = ObjectKey::new("mise", "aqua:openai/codex", "global");
    crate::prop_tests::property::check_prop(
        "upgrade verdict",
        4201,
        120,
        |r| {
            let code = match r.range(4) {
                0 => 0u8,
                1 => 130u8,
                _ => 1 + u8::try_from(r.range(254)).unwrap(),
            };
            let hint_flag = r.bool();
            let variant = u8::try_from(r.range(5)).unwrap();
            ((usize::from(code), hint_flag), usize::from(variant))
        },
        |((code_u, hint_flag), variant)| {
            let code = u8::try_from(*code_u).unwrap();
            let interrupted = code == 130;
            let hint = hint_flag.then_some("mise_agents.hint.bump");
            let outcome = match variant {
                0 => Ro::Verified {
                    changed: true,
                    facts: "1.0 → 2.0".into(),
                },
                1 => Ro::Verified {
                    changed: false,
                    facts: "Still at 1.0".into(),
                },
                2 => Ro::ConfirmedFailure {
                    exit_code: 5,
                    changed: true,
                    facts: "missing".into(),
                },
                3 => Ro::ConfirmedFailure {
                    exit_code: 1,
                    changed: false,
                    facts: "still present".into(),
                },
                _ => Ro::Unverified("io error".into()),
            };
            let v = classify_upgrade_outcome(&key, code, interrupted, hint, &outcome);
            let is_upgraded = code == 0 && matches!(outcome, Ro::Verified { changed: true, .. });
            let is_unchanged = code == 0 && matches!(outcome, Ro::Verified { changed: false, .. });
            if v.verified_changed == Some(true) && !is_upgraded {
                return Err(format!(
                    "false positive upgrade: code={code} outcome={outcome:?}"
                ));
            }
            if is_upgraded
                && (v.tone != Tone::Success || !v.headline.starts_with('✓') || v.exit_code != 0)
            {
                return Err(format!(
                    "upgraded verdict wrong: {} {:?}",
                    v.headline, v.tone
                ));
            }
            if is_unchanged && (v.tone == Tone::Success || !v.headline.starts_with('=')) {
                return Err(format!(
                    "unchanged styled as success: {} {:?}",
                    v.headline, v.tone
                ));
            }
            if is_unchanged && v.notes.len() != if hint.is_some() { 2 } else { 1 } {
                return Err(format!("unchanged notes count mismatch: {:?}", v.notes));
            }
            if code == 0
                && matches!(outcome, Ro::Unverified(_))
                && (v.exit_code != 5 || !v.headline.starts_with('?'))
            {
                return Err(format!(
                    "unverified verdict wrong: {} code={}",
                    v.headline, v.exit_code
                ));
            }
            if code == 0
                && let Ro::ConfirmedFailure { exit_code, .. } = outcome
                && (v.exit_code != exit_code
                    || v.tone != Tone::Error
                    || !v.headline.starts_with('✗'))
            {
                return Err(format!(
                    "anomaly verdict wrong: {} code={}",
                    v.headline, v.exit_code
                ));
            }
            if code != 0 && v.exit_code != code {
                return Err(format!(
                    "native exit code not preserved: want={code} got={}",
                    v.exit_code
                ));
            }
            if code != 0 && v.tone == Tone::Success {
                return Err(format!("failed upgrade styled as success: {}", v.headline));
            }
            Ok(())
        },
    );
}

#[test]
fn upgrade_exec_report_covers_all_five_outcomes() -> Result<(), Box<dyn std::error::Error>> {
    let scratch = Workspace::open()?;
    let cwd = scratch.scratch_dir("upgrade-report")?;
    let launch = Launch {
        program: PathBuf::from("/bin/sh"),
        leading: vec![],
        env: BTreeMap::new(),
    };
    let key = ObjectKey::new("fixture", "demo", &cwd.display().to_string());
    let ok_args = vec!["-c".to_owned(), "true".to_owned()];
    let fail_args = vec!["-c".to_owned(), "exit 9".to_owned()];
    let op_ok = Operation::new(
        ("Upgrade", &key, "fixture"),
        (&launch, &cwd, &ok_args),
        (false, &[]),
    )
    .with_upgrade(Some("mise_agents.hint.bump"));

    let rep_up = op_ok.exec_report(
        false,
        || Ok(()),
        || super::ReadbackOutcome::Verified {
            changed: true,
            facts: "1.0 → 2.0".into(),
        },
    )?;
    assert_eq!(rep_up.exit_code, ExitCode::SUCCESS);
    assert_eq!(rep_up.verified_changed, Some(true));
    assert!(rep_up.banner.as_deref().is_some_and(|b| b.starts_with('✓')));

    let rep_same = op_ok.exec_report(
        false,
        || Ok(()),
        || super::ReadbackOutcome::Verified {
            changed: false,
            facts: "Still at 1.0".into(),
        },
    )?;
    assert_eq!(rep_same.exit_code, ExitCode::SUCCESS);
    assert_eq!(rep_same.verified_changed, Some(false));
    assert!(
        rep_same
            .banner
            .as_deref()
            .is_some_and(|b| b.starts_with('='))
    );

    let rep_anom = op_ok.exec_report(
        false,
        || Ok(()),
        || super::ReadbackOutcome::ConfirmedFailure {
            exit_code: 5,
            changed: true,
            facts: "gone".into(),
        },
    )?;
    assert_eq!(rep_anom.exit_code, ExitCode::from(5));
    assert_eq!(rep_anom.verified_changed, Some(false));
    assert!(
        rep_anom
            .banner
            .as_deref()
            .is_some_and(|b| b.starts_with('✗'))
    );

    let rep_unv = op_ok.exec_report(
        false,
        || Ok(()),
        || super::ReadbackOutcome::Unverified("boom".into()),
    )?;
    assert_eq!(rep_unv.exit_code, ExitCode::from(5));
    assert_eq!(rep_unv.verified_changed, None);
    assert!(
        rep_unv
            .banner
            .as_deref()
            .is_some_and(|b| b.starts_with('?'))
    );

    let op_fail = Operation::new(
        ("Upgrade", &key, "fixture"),
        (&launch, &cwd, &fail_args),
        (false, &[]),
    )
    .with_upgrade(None);
    let rep_fail = op_fail.exec_report(
        false,
        || Ok(()),
        || super::ReadbackOutcome::Verified {
            changed: false,
            facts: "Still at 1.0".into(),
        },
    )?;
    assert_eq!(rep_fail.exit_code, ExitCode::from(9));
    assert_eq!(rep_fail.verified_changed, Some(false));
    assert!(
        rep_fail
            .banner
            .as_deref()
            .is_some_and(|b| b.starts_with('✗'))
    );
    Ok(())
}
