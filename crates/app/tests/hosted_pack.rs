use std::{
    fs, io,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};

const PACK: &str = "owner/pack";
const CONTINUE: &str = ".continue";
const LOCK: &str = ".local/state/skills/.skill-lock.json";
const INITIAL: &str = r#"{"version":3,"skills":{"demo":{"source":"owner/pack","installMode":"copy","updatedAt":"2099-01-01T00:00:00.000Z"}}}"#;

struct Fixture(PathBuf);

static NEXT_FIXTURE: AtomicUsize = AtomicUsize::new(0);

impl Fixture {
    fn new() -> io::Result<Self> {
        let dir = std::env::temp_dir().canonicalize()?.join(format!(
            "mo-hosted-pack-{}-{}",
            std::process::id(),
            NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir)?;
        let fixture = Self(dir);
        fs::create_dir(fixture.home())?;
        fs::create_dir(fixture.0.join("bin"))?;
        fs::write(
            fixture.0.join("hosted-pack-npx.py"),
            include_str!("fixtures/hosted-pack-npx.py"),
        )?;
        let runner = fixture.0.join("bin/npx");
        fs::write(
            &runner,
            "#!/bin/sh\nexec /usr/bin/python3 -B \"$HOME/../hosted-pack-npx.py\" \"$@\"\n",
        )?;
        fs::set_permissions(&runner, fs::Permissions::from_mode(0o700))?;
        Ok(fixture)
    }

    fn home(&self) -> PathBuf {
        self.0.join("home")
    }

    fn put(&self, relative: &str, contents: &str) -> io::Result<()> {
        let path = self.home().join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, contents)
    }

    fn raw_command(&self, args: &[&str]) -> io::Result<Command> {
        let mut command = Command::new(env!("CARGO_BIN_EXE_macops"));
        let path = std::env::join_paths([
            self.0.join("bin").as_path(),
            Path::new("/usr/bin"),
            Path::new("/bin"),
        ])
        .map_err(io::Error::other)?;
        command.args(args).env_clear();
        command
            .env("PATH", path)
            .env("HOME", self.home())
            .env("TMPDIR", &self.0)
            .current_dir(self.home());
        if let Some(profile) = std::env::var_os("LLVM_PROFILE_FILE") {
            command.env("LLVM_PROFILE_FILE", profile);
        }
        Ok(command)
    }

    fn command(&self, args: &[&str]) -> io::Result<Command> {
        let mut full = vec!["pack"];
        full.extend_from_slice(args);
        self.raw_command(&full)
    }

    fn run(&self, args: &[&str]) -> io::Result<Output> {
        self.command(args)?.output()
    }

    fn cli(&self, args: &[&str]) -> io::Result<String> {
        let output = self.run(args)?;
        let text = outcome(&output);
        assert!(output.status.success(), "{args:?}: {text}");
        Ok(text)
    }

    fn calls(&self) -> io::Result<String> {
        match fs::read_to_string(self.home().join("native.log")) {
            Ok(log) => Ok(log),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
            Err(error) => Err(error),
        }
    }

    fn reject_without_native_call(&self, args: &[&str]) -> io::Result<String> {
        let before = self.calls()?;
        let output = self.run(args)?;
        let text = outcome(&output);
        assert!(!output.status.success(), "{args:?}: {text}");
        assert_eq!(self.calls()?, before, "{args:?}: {text}");
        Ok(text)
    }

    fn tracked_continue(&self) -> io::Result<()> {
        self.put(&format!("{CONTINUE}/skills/demo/SKILL.md"), "original\n")?;
        self.put(&format!("{CONTINUE}/{LOCK}"), INITIAL)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn outcome(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn continue_pack_lifecycle_preserves_shared_and_other_source() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fs::create_dir_all(fixture.home().join(CONTINUE))?;
    fixture.put(".agents/skills/shared-only/SKILL.md", "shared content")?;
    fixture.put(
        &format!("{CONTINUE}/skills/keep/SKILL.md"),
        "separate package",
    )?;
    let keep = r#"{"version":3,"skills":{"keep":{"source":"owner/keep","installMode":"copy","updatedAt":"2099-01-01T00:00:00.000Z"}}}"#;
    fixture.put(&format!("{CONTINUE}/{LOCK}"), keep)?;

    let command = ["install", PACK, "--host", "continue"];
    let preview = fixture.cli(&[&command[..], &["--preview"]].concat())?;
    assert!(preview.contains("skills add owner/pack"), "{preview}");
    assert!(preview.contains("--agent continue"), "{preview}");
    assert!(preview.contains("--copy"), "{preview}");
    assert!(preview.contains(&format!("{CONTINUE}/skills")), "{preview}");
    assert_eq!(fixture.calls()?, "");
    assert!(!fixture.home().join(CONTINUE).join("skills/demo").exists());

    let output = fixture
        .command(&command)?
        .env("XDG_STATE_HOME", fixture.0.join("ambient-state"))
        .output()?;
    assert!(output.status.success(), "{}", outcome(&output));
    let root = fixture.home().join(CONTINUE);
    assert!(root.join("skills/demo/SKILL.md").is_file());
    assert!(root.join("skills/retired/SKILL.md").is_file());
    assert_eq!(fixture.calls()?.lines().count(), 1);
    assert!(!fixture.0.join("ambient-state").exists());
    let list = fixture.cli(&["list", "--host", "continue"])?;
    assert!(list.contains(PACK) && list.contains("owner/keep"), "{list}");

    // Verify top-level `mo pack list --json` and `--format tsv` against hosted packs
    let json_list = fixture
        .raw_command(&["pack", "list", "--host", "continue", "--json"])?
        .output()?;
    assert!(json_list.status.success(), "{}", outcome(&json_list));
    let j = String::from_utf8_lossy(&json_list.stdout);
    assert!(
        j.trim_start().starts_with('[') && j.contains(PACK) && j.contains("owner/keep"),
        "{j}"
    );
    let tsv_list = fixture
        .raw_command(&["pack", "list", "--host", "continue", "--format", "tsv"])?
        .output()?;
    assert!(tsv_list.status.success(), "{}", outcome(&tsv_list));
    assert!(
        String::from_utf8_lossy(&tsv_list.stdout).contains(&format!("{PACK}\t")),
        "{}",
        outcome(&tsv_list)
    );

    fixture.put("mode", "refresh")?;
    fixture.cli(&["upgrade", PACK, "--host", "continue"])?;
    assert!(fs::read_to_string(root.join("skills/demo/SKILL.md"))?.contains("new"));
    assert!(root.join("skills/fresh/SKILL.md").is_file());
    assert!(root.join("skills/retired/SKILL.md").is_file());
    let details = fixture.cli(&["show", PACK, "--host", "continue"])?;
    for member in ["demo", "fresh", "retired"] {
        assert!(details.contains(member), "{details}");
    }
    assert_eq!(fixture.calls()?.lines().count(), 2);

    fixture.put("mode", "")?;
    fixture.cli(&["uninstall", PACK, "--host", "continue"])?;
    for member in ["demo", "fresh", "retired"] {
        assert!(!root.join("skills").join(member).exists());
    }
    assert!(root.join("skills/keep/SKILL.md").is_file());
    assert_eq!(fixture.calls()?.lines().count(), 3);
    assert_eq!(
        fs::read_to_string(fixture.home().join(".agents/skills/shared-only/SKILL.md"))?,
        "shared content"
    );
    Ok(())
}

#[test]
fn private_pack_selection_never_redirects_unknown_hosts_or_mismatched_scopes() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fixture.tracked_continue()?;
    let state_dir = fixture.home().join(CONTINUE).join(".local/state");
    let preview = fixture.cli(&["install", PACK, "--host", "continue", "--preview"])?;
    assert!(
        preview.contains(&format!("XDG_STATE_HOME={}", state_dir.display())),
        "{preview}"
    );
    for bad in ["claude", "claude-code", "unknown"] {
        for verb in ["install", "upgrade", "uninstall"] {
            let output = fixture.run(&[verb, PACK, "--host", bad])?;
            assert_eq!(output.status.code(), Some(2), "{}", outcome(&output));
        }
    }
    fixture.reject_without_native_call(&["install", PACK, "--profile", "other"])?;
    let scope = fixture.home().join(".gemini/config/skills");
    fixture.reject_without_native_call(&[
        "uninstall",
        PACK,
        "--host",
        "continue",
        "--scope",
        scope.to_str().unwrap(),
    ])?;
    assert_eq!(fixture.calls()?, "");
    assert!(
        fixture
            .home()
            .join(".continue/skills/demo/SKILL.md")
            .is_file()
    );
    Ok(())
}

#[test]
fn each_supported_host_gets_a_separate_native_scope() -> io::Result<()> {
    let fixture = Fixture::new()?;
    for (host, root, native) in [
        ("agy", ".gemini/config", "antigravity-cli"),
        ("continue", ".continue", "continue"),
        ("windsurf", ".codeium/windsurf", "windsurf"),
    ] {
        fs::create_dir_all(fixture.home().join(root))?;
        fixture.cli(&["install", PACK, "--host", host])?;
        let files = fixture.home().join(root);
        assert!(files.join(LOCK).is_file());
        assert!(files.join("skills/demo/SKILL.md").is_file());
        assert!(fixture.calls()?.contains(&format!("\t--agent\t{native}\t")));
    }
    fixture.cli(&["uninstall", PACK, "--host", "continue"])?;
    assert!(!fixture.home().join(".continue/skills/demo").exists());
    assert!(fixture.home().join(".gemini/config/skills/demo").exists());
    assert!(
        fixture
            .home()
            .join(".codeium/windsurf/skills/demo")
            .exists()
    );
    assert!(!fixture.home().join(".agents/skills/demo").exists());
    assert_eq!(fixture.calls()?.lines().count(), 4);
    Ok(())
}

#[test]
fn invalid_or_untracked_host_setup_leaves_native_state_unmodified() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fs::create_dir_all(fixture.home().join(CONTINUE))?;
    fixture.put(&format!("{CONTINUE}/skills/demo/SKILL.md"), "unmanaged")?;
    fixture.put(".agents/.skill-lock.json", INITIAL)?;
    for arguments in [
        vec!["upgrade", PACK, "--host", "continue"],
        vec!["uninstall", PACK, "--host", "continue"],
        vec!["install", PACK, "--host", "continue", "--scope", "project"],
        vec!["install", PACK, "--host", "continue", "--member", "demo"],
    ] {
        fixture.reject_without_native_call(&arguments)?;
    }
    assert_eq!(
        fs::read_to_string(fixture.home().join(CONTINUE).join("skills/demo/SKILL.md"))?,
        "unmanaged"
    );
    assert_eq!(
        fs::read_to_string(fixture.home().join(".agents/.skill-lock.json"))?,
        INITIAL
    );
    assert!(!fixture.home().join(CONTINUE).join(LOCK).exists());
    Ok(())
}

#[test]
fn uninstall_rejects_ambiguous_native_names_and_a_dangling_shared_entry() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fixture.tracked_continue()?;
    fixture.put(
        &format!("{CONTINUE}/{LOCK}"),
        r#"{"version":3,"skills":{"demo":{"source":"owner/pack","installMode":"copy","updatedAt":"2099-01-01T00:00:00.000Z"},"DEMO":{"source":"owner/other","installMode":"copy","updatedAt":"2099-01-01T00:00:00.000Z"}}}"#,
    )?;
    fixture.reject_without_native_call(&["uninstall", PACK, "--host", "continue"])?;
    fixture.put(&format!("{CONTINUE}/{LOCK}"), INITIAL)?;
    fs::create_dir_all(fixture.home().join(".agents/skills"))?;
    let shared = fixture.home().join(".agents/skills/demo");
    symlink(fixture.0.join("missing-target"), &shared)?;
    fixture.reject_without_native_call(&["uninstall", PACK, "--host", "continue"])?;
    assert!(shared.symlink_metadata()?.is_symlink());
    assert!(
        fixture
            .home()
            .join(CONTINUE)
            .join("skills/demo/SKILL.md")
            .is_file()
    );
    Ok(())
}

#[test]
fn shared_same_name_skill_blocks_host_uninstall_without_native_call() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fixture.tracked_continue()?;
    fixture.put(".agents/skills/demo/SKILL.md", "shared skill copy")?;

    let denied = fixture.reject_without_native_call(&["uninstall", PACK, "--host", "continue"])?;
    assert!(
        denied.contains("A shared skill with the same name exists at"),
        "{denied}"
    );
    assert!(
        fixture
            .home()
            .join(".agents/skills/demo/SKILL.md")
            .is_file()
    );
    assert!(
        fixture
            .home()
            .join(CONTINUE)
            .join("skills/demo/SKILL.md")
            .is_file()
    );
    Ok(())
}

#[test]
fn ce_d6_stale_colliding_lock_keys_never_leak_as_verified_installed_pack() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fixture.tracked_continue()?;
    fixture.put(
        &format!("{CONTINUE}/{LOCK}"),
        r#"{"version":3,"skills":{"demo":{"source":"owner/pack","installMode":"copy","updatedAt":"2099-01-01T00:00:00.000Z"},"Demo":{"source":"owner/stale-pack","installMode":"copy","updatedAt":"2000-01-01T00:00:00.000Z"}}}"#,
    )?;

    let listed = fixture.cli(&["list", "--host", "continue"])?;
    assert!(
        !listed.contains("owner/stale-pack") && !listed.contains(PACK),
        "colliding stale lock key must never leak into verified pack list (CE-D6):\n{listed}"
    );

    for verb in ["show", "upgrade", "uninstall"] {
        fixture.reject_without_native_call(&[verb, "owner/stale-pack", "--host", "continue"])?;
    }
    let clash = fixture.reject_without_native_call(&["uninstall", PACK, "--host", "continue"])?;
    assert!(clash.contains("Cannot uniquely identify skill"), "{clash}");
    assert!(
        fixture
            .home()
            .join(CONTINUE)
            .join("skills/demo/SKILL.md")
            .is_file()
    );
    Ok(())
}

#[test]
fn native_exit_and_effect_are_independent_for_host_removal() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fixture.tracked_continue()?;
    let command = ["uninstall", PACK, "--host", "continue"];
    fixture.put("mode", "retain")?;
    // Issue #1A fail-closed: native exit 0 with skill still present on disk MUST exit non-zero
    let retained = fixture.run(&command)?;
    assert!(!retained.status.success(), "{}", outcome(&retained));
    let output = outcome(&retained);
    assert!(
        output.contains("Still present") || output.contains("no change observed"),
        "{output}"
    );
    assert!(
        fixture
            .home()
            .join(CONTINUE)
            .join("skills/demo/SKILL.md")
            .is_file()
    );
    fixture.put("mode", "fail")?;
    let failed = fixture.run(&command)?;
    assert_eq!(failed.status.code(), Some(23), "{}", outcome(&failed));
    assert!(outcome(&failed).contains("fixture native error"));
    fixture.put("mode", "retain-record")?;
    let removed = fixture.cli(&command)?;
    assert!(removed.contains("All removed"), "{removed}");
    assert!(!fixture.home().join(CONTINUE).join("skills/demo").exists());
    assert_eq!(
        fs::read_to_string(fixture.home().join(CONTINUE).join(LOCK))?
            .matches(PACK)
            .count(),
        1
    );
    let listed = fixture.cli(&["list", "--host", "continue"])?;
    assert!(!listed.contains("demo"), "{listed}");
    fixture.reject_without_native_call(&["upgrade", PACK, "--host", "continue"])?;
    assert_eq!(fixture.calls()?.lines().count(), 3);
    Ok(())
}

#[test]
fn local_hosted_origin_matches_the_whole_path_not_its_descendants() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fixture.tracked_continue()?;
    let source = fixture.0.join("outer source");
    let nested = source.join("nested source");
    fs::create_dir_all(&nested)?;
    fixture.put(
        &format!("{CONTINUE}/skills/keep/SKILL.md"),
        "nested package",
    )?;
    let source = source
        .to_str()
        .ok_or_else(|| io::Error::other("source path"))?;
    let nested = nested
        .to_str()
        .ok_or_else(|| io::Error::other("nested path"))?;
    fixture.put(
        &format!("{CONTINUE}/{LOCK}"),
        &format!(
            r#"{{"version":3,"skills":{{"demo":{{"source":{source:?},"updatedAt":"2099-01-01T00:00:00.000Z"}},"keep":{{"source":{nested:?},"updatedAt":"2099-01-01T00:00:00.000Z"}}}}}}"#
        ),
    )?;
    fixture.cli(&["uninstall", source, "--host", "continue"])?;
    let root = fixture.home().join(CONTINUE);
    assert!(!root.join("skills/demo").exists());
    assert_eq!(
        fs::read_to_string(root.join("skills/keep/SKILL.md"))?,
        "nested package"
    );
    assert!(fixture.calls()?.contains("\tremove\tdemo\t"));
    assert!(!fixture.calls()?.contains("\tkeep\t"));
    Ok(())
}

#[test]
#[ignore = "native"]
fn pack_menu_hands_install_confirmation_to_native_cli() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fs::create_dir_all(fixture.home().join(CONTINUE))?;
    fixture.put("mode", "cancel")?;
    run_menu(&fixture, "cancel")?;
    let calls = fixture.calls()?;
    assert_eq!(calls.lines().count(), 1, "{calls}");
    assert!(calls.contains("/.continue\t"), "{calls}");
    assert!(!fixture.home().join(".continue/skills/demo").exists());
    assert!(!fixture.home().join(".continue").join(LOCK).exists());
    Ok(())
}

#[test]
fn stale_native_record_cannot_remove_a_new_same_named_directory() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fixture.tracked_continue()?;
    let arguments = ["uninstall", PACK, "--host", "continue"];
    let planned = fixture.cli(&[&arguments[..], &["--preview"]].concat())?;
    assert!(planned.contains("skills remove demo"), "{planned}");
    assert_eq!(fixture.calls()?, "");
    let member = fixture.home().join(CONTINUE).join("skills/demo");
    fs::remove_dir_all(&member)?;
    fixture.put(
        &format!("{CONTINUE}/skills/demo/SKILL.md"),
        "unrelated replacement",
    )?;
    fixture.put(
        &format!("{CONTINUE}/{LOCK}"),
        &INITIAL.replace("2099-01-01T00:00:00.000Z", "2000-01-01T00:00:00.000Z"),
    )?;
    for verb in ["uninstall", "upgrade"] {
        let denied = fixture.reject_without_native_call(&[verb, PACK, "--host", "continue"])?;
        assert!(
            denied.contains("Cannot confirm installed members for this source"),
            "{denied}"
        );
    }
    let listed = fixture.cli(&["list", "--host", "continue"])?;
    assert!(!listed.contains(PACK), "{listed}");
    assert_eq!(
        fs::read_to_string(member.join("SKILL.md"))?,
        "unrelated replacement"
    );
    Ok(())
}

#[test]
fn hosted_pack_aliases_exact_scope_and_skill_host_rejection() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fixture.tracked_continue()?;

    fixture.put(
        &format!("{CONTINUE}/{LOCK}"),
        &INITIAL.replace("2099-01-01T00:00:00.000Z", "unknown"),
    )?;
    let denied = fixture.reject_without_native_call(&[
        "upgrade",
        PACK,
        "--host",
        "continue",
        "--preview",
    ])?;
    assert!(
        denied.contains("Cannot confirm installed members for this source"),
        "{denied}"
    );

    // The host directory from the list is accepted as an exact scope.
    fixture.put(&format!("{CONTINUE}/{LOCK}"), INITIAL)?;
    let skills_scope = fixture
        .home()
        .join(CONTINUE)
        .join("skills")
        .display()
        .to_string();
    let preview = fixture.cli(&[
        "upgrade",
        PACK,
        "--host",
        "continue",
        "--scope",
        &skills_scope,
        "--preview",
    ])?;
    assert!(preview.contains("skills add owner/pack"), "{preview}");

    // `--host antigravity-cli` alias targets `~/.gemini/config/skills`
    let agy_preview = fixture.cli(&["install", PACK, "--host", "antigravity-cli", "--preview"])?;
    assert!(
        agy_preview.contains(".gemini/config/skills"),
        "{agy_preview}"
    );

    // `mo skill` rejects `--host` cleanly at CLI parse time with zero native invocations
    let bad_skill_host = fixture
        .raw_command(&["skill", "list", "--host", "continue"])?
        .output()?;
    assert!(!bad_skill_host.status.success());
    assert!(
        outcome(&bad_skill_host).contains("unexpected argument '--host'"),
        "{}",
        outcome(&bad_skill_host)
    );
    assert_eq!(fixture.calls()?, "");
    Ok(())
}

#[test]
fn in_place_edits_keep_the_member_identified_by_its_native_record() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fs::create_dir_all(fixture.home().join(CONTINUE))?;
    fixture.cli(&["install", PACK, "--host", "continue"])?;
    fixture.put(
        &format!("{CONTINUE}/skills/demo/SKILL.md"),
        "edited in place",
    )?;
    fixture.cli(&["uninstall", PACK, "--host", "continue"])?;
    assert_eq!(fixture.calls()?.lines().count(), 2);
    assert!(
        !fixture
            .home()
            .join(CONTINUE)
            .join("skills/demo/SKILL.md")
            .exists()
    );
    Ok(())
}

#[test]
fn round2_regression_hosted_refresh_detects_skill_md_content_change() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fs::create_dir_all(fixture.home().join(CONTINUE))?;
    fixture.cli(&["install", PACK, "--host", "continue"])?;
    // Edit SKILL.md locally, then refresh so fake npx rewrites SKILL.md back to fixture content
    // without changing the member list. Readback must report `· change observed ·`.
    fixture.put(&format!("{CONTINUE}/skills/demo/SKILL.md"), "old content")?;
    let out = fixture.cli(&["upgrade", PACK, "--host", "continue"])?;
    assert!(
        out.contains("· change observed ·") && !out.contains("no change observed"),
        "hosted pack refresh must detect SKILL.md byte changes:\n{out}"
    );
    Ok(())
}

#[test]
fn round3_p2_15_hosted_missing_source_and_unreadable_skill_md_readback() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fs::create_dir_all(fixture.home().join(CONTINUE))?;
    fixture.cli(&["install", PACK, "--host", "continue"])?;

    // P2 #15a: lockfile record missing `"source"` blocks hosted pack upgrade with 0 native calls.
    fixture.put(
        &format!("{CONTINUE}/{LOCK}"),
        r#"{"version":3,"skills":{"demo":{"installMode":"copy","updatedAt":"2099-01-01T00:00:00.000Z"}}}"#,
    )?;
    let before_calls = fixture.calls()?;
    let bad = fixture.run(&["upgrade", PACK, "--host", "continue"])?;
    assert!(!bad.status.success(), "{}", outcome(&bad));
    assert_eq!(fixture.calls()?, before_calls);

    // P2 #15b: on `pack upgrade`, member set changes (`mode=refresh` adds `fresh`) AND `demo/SKILL.md`
    // becomes unreadable (000) -> readback MUST exit 5 (md_map must NOT be short-circuited by `||`).
    fixture.put(&format!("{CONTINUE}/{LOCK}"), INITIAL)?;
    fixture.put("mode", "refresh")?;
    let runner = fixture.0.join("bin/npx");
    fs::write(
        &runner,
        "#!/bin/sh\n/usr/bin/python3 -B \"$HOME/../hosted-pack-npx.py\" \"$@\"\nrc=$?\nchmod 000 \"$HOME/.continue/skills/demo/SKILL.md\"\nexit $rc\n",
    )?;
    fs::set_permissions(&runner, fs::Permissions::from_mode(0o700))?;
    let up = fixture.run(&["upgrade", PACK, "--host", "continue"])?;
    fs::set_permissions(
        fixture.home().join(CONTINUE).join("skills/demo/SKILL.md"),
        fs::Permissions::from_mode(0o644),
    )?;
    assert_eq!(up.status.code(), Some(5), "{}", outcome(&up));
    assert!(
        outcome(&up).contains("readback unverified"),
        "{}",
        outcome(&up)
    );
    Ok(())
}

#[test]
fn round4_p1_11_p2_18_hosted_collision_and_missing_lock_readback() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fs::create_dir_all(fixture.home().join(CONTINUE))?;
    fixture.cli(&["install", PACK, "--host", "continue"])?;

    // P1 #11 (hosted pre-write): colliding `demo` / `Demo` lock entries refuse `pack upgrade` with 0 writes.
    fixture.put(
        &format!("{CONTINUE}/{LOCK}"),
        r#"{"version":3,"skills":{"demo":{"source":"owner/pack","installMode":"copy"},"Demo":{"source":"other/pack","installMode":"copy"}}}"#,
    )?;
    let before_calls = fixture.calls()?;
    let col = fixture.run(&["upgrade", PACK, "--host", "continue"])?;
    assert!(!col.status.success(), "{}", outcome(&col));
    assert_eq!(fixture.calls()?, before_calls);

    // P1 #11 (hosted post-write): collision appearing after upgrade exits 5 (`readback unverified`).
    fixture.put(&format!("{CONTINUE}/{LOCK}"), INITIAL)?;
    let runner = fixture.0.join("bin/npx");
    fs::write(
        &runner,
        format!(
            "#!/bin/sh\nprintf '%s' '{{\"version\":3,\"skills\":{{\"demo\":{{\"source\":\"owner/pack\",\"installMode\":\"copy\"}},\"Demo\":{{\"source\":\"other/pack\",\"installMode\":\"copy\"}}}}}}' > \"$HOME/{CONTINUE}/{LOCK}\"\nexit 0\n"
        ),
    )?;
    fs::set_permissions(&runner, fs::Permissions::from_mode(0o700))?;
    let post = fixture.run(&["upgrade", PACK, "--host", "continue"])?;
    assert_eq!(post.status.code(), Some(5), "{}", outcome(&post));
    assert!(
        outcome(&post).contains("readback unverified"),
        "{}",
        outcome(&post)
    );

    // P2 #18: `pack upgrade` where lockfile vanishes while `SKILL.md` stays exits 5 (never 0).
    fixture.put(&format!("{CONTINUE}/{LOCK}"), INITIAL)?;
    fs::write(
        &runner,
        format!("#!/bin/sh\nrm -f \"$HOME/{CONTINUE}/{LOCK}\"\nexit 0\n"),
    )?;
    fs::set_permissions(&runner, fs::Permissions::from_mode(0o700))?;
    let vanished = fixture.run(&["upgrade", PACK, "--host", "continue"])?;
    assert_eq!(vanished.status.code(), Some(5), "{}", outcome(&vanished));
    assert!(
        outcome(&vanished).contains("readback unverified"),
        "{}",
        outcome(&vanished)
    );
    Ok(())
}

fn run_menu(fixture: &Fixture, scenario: &str) -> io::Result<()> {
    let driver = include_str!("fixtures/hosted-pack-pty.py");
    let output = Command::new("/usr/bin/python3")
        .args(["-B", "-c", driver, env!("CARGO_BIN_EXE_macops")])
        .arg(&fixture.0)
        .arg(scenario)
        .output()?;
    assert!(output.status.success(), "{}", outcome(&output));
    Ok(())
}

#[test]
fn hosted_install_rejects_a_directory_at_the_manifest_path() -> io::Result<()> {
    let f = Fixture::new()?;
    f.tracked_continue()?;
    let path = f.home().join(format!("{CONTINUE}/skills/demo/SKILL.md"));
    fs::remove_file(&path)?;
    fs::create_dir(&path)?;
    // Preview skips the content read, which would also reject a directory.
    let preview = f.run(&["install", PACK, "--host", "continue", "--preview"])?;
    assert_eq!(preview.status.code(), Some(1), "{}", outcome(&preview));
    assert!(outcome(&preview).contains("Previewed path is no longer valid"));
    assert!(outcome(&preview).contains("skills/demo/SKILL.md"));
    assert_eq!(f.calls()?, "");
    let out = f.run(&["install", PACK, "--host", "continue"])?;
    assert_eq!(f.calls()?, "");
    assert_eq!(out.status.code(), Some(1), "{}", outcome(&out));
    assert!(outcome(&out).contains("Previewed path is no longer valid"));
    assert!(path.is_dir());
    Ok(())
}

#[test]
fn valid_host_timestamps_exercise_uniqueness_before_and_after_refresh() -> io::Result<()> {
    let f = Fixture::new()?;
    f.tracked_continue()?;
    let lock = format!("{CONTINUE}/{LOCK}");
    let conflict = r#"{"version":3,"skills":{"demo":{"source":"owner/pack","installMode":"copy","updatedAt":"2099-01-01T00:00:00.000Z"},"Demo":{"source":"other/pack","installMode":"copy","updatedAt":"2099-01-01T00:00:00.000Z"}}}"#;
    f.put(&lock, conflict)?;
    let op = ["upgrade", PACK, "--host", "continue"];
    let pre = f.run(&op)?;
    assert_eq!(f.calls()?, "");
    assert_eq!(pre.status.code(), Some(1), "{}", outcome(&pre));
    assert!(
        outcome(&pre).contains("Cannot uniquely identify skill · demo"),
        "{}",
        outcome(&pre)
    );
    assert_eq!(fs::read_to_string(f.home().join(&lock))?, conflict);
    f.put(&lock, INITIAL)?;
    fs::write(
        f.0.join("bin/npx"),
        format!(
            "#!/bin/sh\necho call >> \"$HOME/native.log\"\nprintf '%s' '{conflict}' > \"$HOME/{lock}\"\n"
        ),
    )?;
    let post = f.run(&op)?;
    assert_eq!(post.status.code(), Some(5), "{}", outcome(&post));
    assert_eq!(
        outcome(&post)
            .matches("Cannot uniquely identify skill · demo")
            .count(),
        2,
        "{}",
        outcome(&post)
    );
    assert_eq!(f.calls()?, "call\n");
    assert_eq!(fs::read_to_string(f.home().join(&lock))?, conflict);
    assert_eq!(
        fs::read_to_string(f.home().join(".continue/skills/demo/SKILL.md"))?,
        "original\n"
    );
    Ok(())
}

#[test]
fn refresh_preserves_each_previously_owned_member_and_accepts_additions() -> io::Result<()> {
    for (mutation, rc) in [
        ("pass", 0),
        ("del s['demo']", 5),
        ("s['demo']['source']='owner/other'", 5),
        ("os.remove('skills/demo/SKILL.md')", 5),
        ("s['new']=s.pop('demo')", 5),
        ("s['new']=s['demo']", 0),
    ] {
        let f = Fixture::new()?;
        f.tracked_continue()?;
        let mut before: serde_json::Value = serde_json::from_str(INITIAL)?;
        before["skills"]["peer"] = before["skills"]["demo"].clone();
        f.put(&format!("{CONTINUE}/{LOCK}"), &before.to_string())?;
        f.put(".continue/skills/peer/SKILL.md", "peer")?;
        fs::write(
            f.0.join("bin/npx"),
            format!(
                r"#!/usr/bin/python3
import json, os
os.chdir(os.path.expanduser('~/.continue'))
open('../native.log','a').write('call\n')
p='{LOCK}'
doc=json.load(open(p))
s=doc['skills']
{mutation}
if 'new' in s:
    os.mkdir('skills/new')
    open('skills/new/SKILL.md','w').write('new')
json.dump(doc,open(p,'w'))
"
            ),
        )?;
        let out = f.run(&["upgrade", PACK, "--host", "continue"])?;
        assert_eq!(out.status.code(), Some(rc), "{mutation}: {}", outcome(&out));
        assert_eq!(f.calls()?, "call\n");
        assert_eq!(
            fs::read_to_string(f.home().join(".continue/skills/peer/SKILL.md"))?,
            "peer"
        );
        if rc == 5 {
            assert!(outcome(&out).contains("readback unverified"));
        }
    }
    Ok(())
}

#[path = "common/property.rs"]
pub mod property;

#[test]
fn prop_host_refresh_requires_each_original_member_and_a_unique_fresh_record() {
    use property::{Rng, check_prop};
    let mut step = 0;
    let make = |rng: &mut Rng| {
        let change = step % 5;
        step += 1;
        ((rng.range(3), rng.range(8)), (rng.range(1000), change))
    };
    let run =
        |&((host, n), (suffix, change)): &((usize, usize), (usize, usize))| -> io::Result<()> {
            let (arg, dir) = [
                ("continue", ".continue"),
                ("agy", ".gemini/config"),
                ("windsurf", ".codeium/windsurf"),
            ][host];
            let f = Fixture::new()?;
            let op = ["upgrade", PACK, "--host", arg];
            let mut initial = serde_json::json!({"version":3, "skills":{}});
            let fresh = format!("2096-02-29T23:59:59.{suffix:03}Z");
            let item = serde_json::json!({"updatedAt":fresh, "source":PACK});
            let lock = format!("{dir}/{LOCK}");
            let names: Vec<_> = (0..n + 2).map(|i| format!("skill-{suffix}-{i}")).collect();
            for name in &names {
                initial["skills"][name] = item.clone();
                f.put(&format!("{dir}/skills/{name}/SKILL.md"), name)?;
            }
            let target = &names[suffix % names.len()];
            let mut collision = initial.clone();
            collision["skills"][target.to_ascii_uppercase()] =
                serde_json::json!({"updatedAt":fresh, "source":"other/repo"});
            fs::write(
                f.0.join("bin/npx"),
                format!(
                    "#!/bin/sh\necho call >> \"$HOME/native.log\"\ncp \"$HOME/after\" \"$HOME/{lock}\"\n"
                ),
            )?;
            let reason = format!("Cannot uniquely identify skill · {target}");
            let collision = collision.to_string();
            f.put("after", &collision)?;
            f.put(&lock, &collision)?;
            let pre = f.run(&op)?;
            if pre.status.code() != Some(1)
                || !outcome(&pre).contains(&reason)
                || !f.calls()?.is_empty()
            {
                return Err(io::Error::other(outcome(&pre)));
            }
            f.put(&lock, &initial.to_string())?;
            let post = f.run(&op)?;
            if post.status.code() != Some(5)
                || outcome(&post).matches(&reason).count() != 2
                || f.calls()? != "call\n"
                || fs::read_to_string(f.home().join(&lock))? != collision
            {
                return Err(io::Error::other(outcome(&post)));
            }
            f.put(&lock, &initial.to_string())?;
            let mut after = initial;
            after["skills"]["extra"] = item;
            f.put(&format!("{dir}/skills/extra/SKILL.md"), "extra")?;
            match change {
                0 => {}
                1 => {
                    after["skills"].as_object_mut().unwrap().remove(target);
                }
                2 => after["skills"][target]["source"] = "other/repo".into(),
                3 => after["skills"][target]["updatedAt"] = "2000-01-01T00:00:00.000Z".into(),
                _ => after["skills"][target]["updatedAt"] = "2100-02-29T00:00:00.000Z".into(),
            }
            f.put("after", &after.to_string())?;
            let res = f.run(&op)?;
            let expected = if change == 0 { 0 } else { 5 };
            if res.status.code() != Some(expected)
                || f.calls()? != "call\ncall\n"
                || fs::read_to_string(f.home().join(format!("{dir}/skills/{target}/SKILL.md")))?
                    != *target
            {
                return Err(io::Error::other(outcome(&res)));
            }
            Ok(())
        };
    check_prop("hosted_ownership", 0x514, 12, make, |case| {
        run(case).map_err(|e| e.to_string())
    });
}

#[test]
fn prop_content_only_refresh_distinguishes_changes_from_unreadable_files() {
    property::check_prop(
        "hosted content",
        1025,
        5,
        |r| (r.range(10000), r.bool()),
        |(n, fail)| {
            let f = Fixture::new().unwrap();
            f.tracked_continue().unwrap();
            let body = format!("changed-{n}");
            let file = f.home().join(".continue/skills/demo/SKILL.md");
            let mode = if *fail { "000" } else { "600" };
            fs::write(f.0.join("bin/npx"),format!("#!/bin/sh\necho call >> \"$HOME/native.log\"\np=\"$HOME/.continue/skills/demo/SKILL.md\"\necho {body} > \"$p\"\nchmod {mode} \"$p\"\n")).unwrap();
            let out = f.run(&["upgrade", PACK, "--host", "continue"]).unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
            let (rc, msg) = if *fail {
                (5, "readback unverified")
            } else {
                (0, "· change observed ·")
            };
            if out.status.code() != Some(rc)
                || !outcome(&out).contains(msg)
                || f.calls().unwrap() != "call\n"
                || fs::read_to_string(file).unwrap().trim() != body
            {
                return Err(outcome(&out));
            }
            Ok(())
        },
    );
}

#[test]
fn s5_hosted_refresh_reports_updated_and_unchanged_verdicts() -> io::Result<()> {
    let f = Fixture::new()?;
    f.tracked_continue()?;
    fs::write(f.0.join("bin/npx"), "#!/bin/sh\nexit 0\n")?;
    let same = f.run(&["upgrade", PACK, "--host", "continue"])?;
    assert_eq!(same.status.code(), Some(0), "{}", outcome(&same));
    assert!(
        outcome(&same).contains("= Not upgraded (unchanged)")
            && outcome(&same).contains("1 skill(s) unchanged"),
        "{}",
        outcome(&same)
    );

    fs::write(
        f.0.join("bin/npx"),
        "#!/bin/sh\necho updated-body > \"$HOME/.continue/skills/demo/SKILL.md\"\nexit 0\n",
    )?;
    let up = f.run(&["upgrade", PACK, "--host", "continue"])?;
    assert_eq!(up.status.code(), Some(0), "{}", outcome(&up));
    assert!(
        outcome(&up).contains("✓ Upgraded") && outcome(&up).contains("Updated 1/1 skill(s): demo"),
        "{}",
        outcome(&up)
    );
    Ok(())
}
