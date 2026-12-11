use std::{
    fs, io,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};

const PACK: &str = "owner/pack";
const KIMI: &str = ".claude-kimi";
const OTHER: &str = ".claude-official";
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
        let mut full = vec!["cap", "pack"];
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

    fn tracked_claude(&self) -> io::Result<()> {
        self.put(&format!("{KIMI}/settings.json"), "{}")?;
        self.put(&format!("{KIMI}/skills/demo/SKILL.md"), "original\n")?;
        self.put(&format!("{KIMI}/{LOCK}"), INITIAL)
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
fn claude_pack_lifecycle_preserves_other_profiles_shared_and_other_source() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fixture.put(&format!("{KIMI}/settings.json"), "{}")?;
    fixture.put(&format!("{OTHER}/settings.json"), "{}")?;
    fixture.put(
        &format!("{OTHER}/skills/demo/SKILL.md"),
        "unselected profile",
    )?;
    fixture.put(&format!("{OTHER}/{LOCK}"), INITIAL)?;
    fixture.put(".agents/skills/shared-only/SKILL.md", "shared content")?;
    fixture.put(&format!("{KIMI}/skills/keep/SKILL.md"), "separate package")?;
    let keep = r#"{"version":3,"skills":{"keep":{"source":"owner/keep","installMode":"copy","updatedAt":"2099-01-01T00:00:00.000Z"}}}"#;
    fixture.put(&format!("{KIMI}/{LOCK}"), keep)?;

    let command = ["install", PACK, "--profile", "claude-kimi"];
    let preview = fixture.cli(&[&command[..], &["--preview"]].concat())?;
    assert!(preview.contains("skills add owner/pack"), "{preview}");
    assert!(preview.contains("--agent claude-code"), "{preview}");
    assert!(preview.contains("--copy"), "{preview}");
    assert!(preview.contains(&format!("{KIMI}/skills")), "{preview}");
    assert_eq!(fixture.calls()?, "");
    assert!(!fixture.home().join(KIMI).join("skills/demo").exists());

    let output = fixture
        .command(&command)?
        .env("CLAUDE_CONFIG_DIR", fixture.home().join(OTHER))
        .env("XDG_STATE_HOME", fixture.0.join("ambient-state"))
        .output()?;
    assert!(output.status.success(), "{}", outcome(&output));
    let root = fixture.home().join(KIMI);
    assert!(root.join("skills/demo/SKILL.md").is_file());
    assert!(root.join("skills/retired/SKILL.md").is_file());
    assert_eq!(fixture.calls()?.lines().count(), 1);
    assert!(!fixture.0.join("ambient-state").exists());
    let list = fixture.cli(&["list", "--host", "claude", "--profile", "kimi"])?;
    assert!(list.contains(PACK) && list.contains("owner/keep"), "{list}");

    // Verify top-level `mo pack list --json` and `--format tsv` against hosted packs
    let json_list = fixture
        .raw_command(&["pack", "list", "--profile", "kimi", "--json"])?
        .output()?;
    assert!(json_list.status.success(), "{}", outcome(&json_list));
    let j = String::from_utf8_lossy(&json_list.stdout);
    assert!(
        j.trim_start().starts_with('[') && j.contains(PACK) && j.contains("owner/keep"),
        "{j}"
    );
    let tsv_list = fixture
        .raw_command(&["pack", "list", "--profile", "kimi", "--format", "tsv"])?
        .output()?;
    assert!(tsv_list.status.success(), "{}", outcome(&tsv_list));
    assert!(
        String::from_utf8_lossy(&tsv_list.stdout).contains(&format!("{PACK}\t")),
        "{}",
        outcome(&tsv_list)
    );

    fixture.put("mode", "refresh")?;
    fixture.cli(&["upgrade", PACK, "--host", "claude", "--profile", "kimi"])?;
    assert!(fs::read_to_string(root.join("skills/demo/SKILL.md"))?.contains("new"));
    assert!(root.join("skills/fresh/SKILL.md").is_file());
    assert!(root.join("skills/retired/SKILL.md").is_file());
    let details = fixture.cli(&["show", PACK, "--profile", "kimi"])?;
    for member in ["demo", "fresh", "retired"] {
        assert!(details.contains(member), "{details}");
    }
    assert_eq!(fixture.calls()?.lines().count(), 2);

    fixture.put("mode", "")?;
    fixture.cli(&["uninstall", PACK, "--profile", "kimi"])?;
    for member in ["demo", "fresh", "retired"] {
        assert!(!root.join("skills").join(member).exists());
    }
    assert!(root.join("skills/keep/SKILL.md").is_file());
    assert_eq!(fixture.calls()?.lines().count(), 3);
    assert_eq!(
        fs::read_to_string(fixture.home().join(format!("{OTHER}/skills/demo/SKILL.md")))?,
        "unselected profile"
    );
    assert_eq!(
        fs::read_to_string(fixture.home().join(format!("{OTHER}/{LOCK}")))?,
        INITIAL
    );
    assert_eq!(
        fs::read_to_string(fixture.home().join(".agents/skills/shared-only/SKILL.md"))?,
        "shared content"
    );
    Ok(())
}

#[test]
fn claude_profile_name_collisions_require_exact_paths() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fixture.put(&format!("{KIMI}/settings.json"), "{}")?;
    fixture.put(".claude-claude-kimi/settings.json", "{}")?;
    let rejected =
        fixture.reject_without_native_call(&["install", PACK, "--profile", "claude-kimi"])?;
    assert!(
        rejected.contains("Claude profile is ambiguous"),
        "{rejected}"
    );
    let selected = fixture.home().join(KIMI);
    assert!(
        rejected.contains(&selected.display().to_string()),
        "{rejected}"
    );
    assert!(rejected.contains("/.claude-claude-kimi"), "{rejected}");
    let preview = fixture.cli(&[
        "install",
        PACK,
        "--profile",
        selected
            .to_str()
            .ok_or_else(|| io::Error::other("profile path"))?,
        "--preview",
    ])?;
    assert!(
        preview.contains(&format!("CLAUDE_CONFIG_DIR={}", selected.display())),
        "{preview}"
    );
    assert_eq!(fixture.calls()?, "");
    Ok(())
}

#[test]
fn default_claude_profile_uses_claude_with_default_as_input_alias() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fixture.put(".claude/settings.json", "{}")?;
    let selected = fixture.home().join(".claude");
    for name in ["claude", "default"] {
        let preview = fixture.cli(&["install", PACK, "--profile", name, "--preview"])?;
        assert!(
            preview.contains(&format!("CLAUDE_CONFIG_DIR={}", selected.display())),
            "{preview}"
        );
    }
    assert_eq!(fixture.calls()?, "");
    Ok(())
}

#[test]
fn each_supported_non_claude_host_gets_a_separate_native_scope() -> io::Result<()> {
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
    fixture.put(&format!("{KIMI}/settings.json"), "{}")?;
    fixture.put(&format!("{OTHER}/settings.json"), "{}")?;
    fixture.put(&format!("{KIMI}/skills/demo/SKILL.md"), "unmanaged")?;
    fixture.put(".agents/.skill-lock.json", INITIAL)?;
    for arguments in [
        vec!["upgrade", PACK, "--profile", "kimi"],
        vec!["uninstall", PACK, "--profile", "kimi"],
        vec!["uninstall", PACK, "--host", "claude"],
        vec!["install", PACK, "--host", "windsurf", "--profile", "kimi"],
        vec!["install", PACK, "--profile", "missing"],
        vec!["install", PACK, "--profile", "kimi", "--scope", "project"],
        vec!["install", PACK, "--profile", "kimi", "--member", "demo"],
    ] {
        fixture.reject_without_native_call(&arguments)?;
    }
    assert_eq!(
        fs::read_to_string(fixture.home().join(KIMI).join("skills/demo/SKILL.md"))?,
        "unmanaged"
    );
    assert_eq!(
        fs::read_to_string(fixture.home().join(".agents/.skill-lock.json"))?,
        INITIAL
    );
    assert!(!fixture.home().join(KIMI).join(LOCK).exists());
    Ok(())
}

#[test]
fn uninstall_rejects_ambiguous_native_names_and_a_dangling_shared_entry() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fixture.tracked_claude()?;
    fixture.put(
        &format!("{KIMI}/{LOCK}"),
        r#"{"version":3,"skills":{"demo":{"source":"owner/pack","installMode":"copy","updatedAt":"2099-01-01T00:00:00.000Z"},"DEMO":{"source":"owner/other","installMode":"copy","updatedAt":"2099-01-01T00:00:00.000Z"}}}"#,
    )?;
    fixture.reject_without_native_call(&["uninstall", PACK, "--profile", "kimi"])?;
    fixture.put(&format!("{KIMI}/{LOCK}"), INITIAL)?;
    fs::create_dir_all(fixture.home().join(".agents/skills"))?;
    let shared = fixture.home().join(".agents/skills/demo");
    symlink(fixture.0.join("missing-target"), &shared)?;
    fixture.reject_without_native_call(&["uninstall", PACK, "--profile", "kimi"])?;
    assert!(shared.symlink_metadata()?.is_symlink());
    assert!(
        fixture
            .home()
            .join(KIMI)
            .join("skills/demo/SKILL.md")
            .is_file()
    );
    Ok(())
}

#[test]
fn shared_same_name_skill_blocks_host_uninstall_without_native_call() -> io::Result<()> {
    // Spec migration (Phase 0 decision #2): `MO_PREVIEW_GATE` production test hook was removed;
    // replaced with a deterministic check verifying that an existing same-name shared skill under
    // `~/.agents/skills/<name>` blocks hosted-pack removal before any `npx` invocation.
    let fixture = Fixture::new()?;
    fixture.tracked_claude()?;
    fixture.put(".agents/skills/demo/SKILL.md", "shared skill copy")?;

    let denied = fixture.reject_without_native_call(&["uninstall", PACK, "--profile", "kimi"])?;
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
            .join(KIMI)
            .join("skills/demo/SKILL.md")
            .is_file()
    );
    Ok(())
}

#[test]
fn ce_d6_stale_colliding_lock_keys_never_leak_as_verified_installed_pack() -> io::Result<()> {
    // Regression for CE-D6 (audit CE-D5): when a host lock file contains two keys that fold to
    // the same `vercel_name` (`"demo"` valid + `"Demo"` stale `updatedAt`), `Host::snap` /
    // `Host::groups` must NOT leak the stale `owner/stale-pack` as a verified installed pack
    // and must block mutations on both sources with zero native calls.
    let fixture = Fixture::new()?;
    fixture.tracked_claude()?;
    fixture.put(
        &format!("{KIMI}/{LOCK}"),
        r#"{"version":3,"skills":{"demo":{"source":"owner/pack","installMode":"copy","updatedAt":"2099-01-01T00:00:00.000Z"},"Demo":{"source":"owner/stale-pack","installMode":"copy","updatedAt":"2000-01-01T00:00:00.000Z"}}}"#,
    )?;

    let listed = fixture.cli(&["list", "--profile", "kimi"])?;
    assert!(
        !listed.contains("owner/stale-pack") && !listed.contains(PACK),
        "colliding stale lock key must never leak into verified pack list (CE-D6):\n{listed}"
    );

    for verb in ["show", "upgrade", "uninstall"] {
        fixture.reject_without_native_call(&[verb, "owner/stale-pack", "--profile", "kimi"])?;
    }
    // Even for the non-stale `owner/pack`, uninstall refuses because two lock keys collapse to `demo`
    let clash = fixture.reject_without_native_call(&["uninstall", PACK, "--profile", "kimi"])?;
    assert!(clash.contains("Cannot uniquely identify skill"), "{clash}");
    assert!(
        fixture
            .home()
            .join(KIMI)
            .join("skills/demo/SKILL.md")
            .is_file()
    );
    Ok(())
}

#[test]
fn native_exit_and_effect_are_independent_for_host_removal() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fixture.tracked_claude()?;
    let command = ["uninstall", PACK, "--profile", "kimi"];
    fixture.put("mode", "retain")?;
    let output = fixture.cli(&command)?;
    assert!(
        output.contains("Still present") || output.contains("no change observed"),
        "{output}"
    );
    assert!(
        fixture
            .home()
            .join(KIMI)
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
    assert!(!fixture.home().join(KIMI).join("skills/demo").exists());
    assert_eq!(
        fs::read_to_string(fixture.home().join(KIMI).join(LOCK))?
            .matches(PACK)
            .count(),
        1
    );
    let listed = fixture.cli(&["list", "--profile", "kimi"])?;
    assert!(!listed.contains("demo"), "{listed}");
    fixture.reject_without_native_call(&["upgrade", PACK, "--profile", "kimi"])?;
    assert_eq!(fixture.calls()?.lines().count(), 3);
    Ok(())
}

#[test]
fn local_hosted_origin_matches_the_whole_path_not_its_descendants() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fixture.tracked_claude()?;
    let source = fixture.0.join("outer source");
    let nested = source.join("nested source");
    fs::create_dir_all(&nested)?;
    fixture.put(&format!("{KIMI}/skills/keep/SKILL.md"), "nested package")?;
    let source = source
        .to_str()
        .ok_or_else(|| io::Error::other("source path"))?;
    let nested = nested
        .to_str()
        .ok_or_else(|| io::Error::other("nested path"))?;
    fixture.put(
        &format!("{KIMI}/{LOCK}"),
        &format!(
            r#"{{"version":3,"skills":{{"demo":{{"source":{source:?},"updatedAt":"2099-01-01T00:00:00.000Z"}},"keep":{{"source":{nested:?},"updatedAt":"2099-01-01T00:00:00.000Z"}}}}}}"#
        ),
    )?;
    fixture.cli(&["uninstall", source, "--profile", "kimi"])?;
    let root = fixture.home().join(KIMI);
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
    fixture.put(".claude/settings.json", "{}")?;
    fixture.put("mode", "cancel")?;
    run_menu(&fixture, "cancel")?;
    let calls = fixture.calls()?;
    assert_eq!(calls.lines().count(), 1, "{calls}");
    assert!(calls.contains("/.claude\t"), "{calls}");
    assert!(!fixture.home().join(".claude/skills/demo").exists());
    assert!(!fixture.home().join(".claude").join(LOCK).exists());
    Ok(())
}

#[test]
#[ignore = "native"]
fn installed_pack_menu_binds_the_profile_for_refresh_and_removal() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fixture.tracked_claude()?;
    fixture.put(&format!("{OTHER}/settings.json"), "{}")?;
    fixture.put(
        &format!("{OTHER}/skills/demo/SKILL.md"),
        "unselected profile",
    )?;
    fixture.put(&format!("{OTHER}/{LOCK}"), INITIAL)?;
    run_menu(&fixture, "manage")?;
    let calls = fixture.calls()?;
    assert_eq!(calls.lines().count(), 2, "{calls}");
    assert!(calls.contains("/.claude-kimi\t") && !calls.contains("/.claude-official\t"));
    assert!(calls.contains("\tadd\towner/pack\t") && calls.contains("\tremove\tdemo\tretired\t"));
    assert!(!fixture.home().join(KIMI).join("skills/demo").exists());
    assert_eq!(
        fs::read_to_string(fixture.home().join(OTHER).join("skills/demo/SKILL.md"))?,
        "unselected profile"
    );
    Ok(())
}

#[test]
fn stale_native_record_cannot_remove_a_new_same_named_directory() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fixture.tracked_claude()?;
    let arguments = ["uninstall", PACK, "--profile", "kimi"];
    let planned = fixture.cli(&[&arguments[..], &["--preview"]].concat())?;
    assert!(planned.contains("skills remove demo"), "{planned}");
    assert_eq!(fixture.calls()?, "");
    let member = fixture.home().join(KIMI).join("skills/demo");
    fs::remove_dir_all(&member)?;
    fixture.put(
        &format!("{KIMI}/skills/demo/SKILL.md"),
        "unrelated replacement",
    )?;
    fixture.put(
        &format!("{KIMI}/{LOCK}"),
        &INITIAL.replace("2099-01-01T00:00:00.000Z", "2000-01-01T00:00:00.000Z"),
    )?;
    for verb in ["uninstall", "upgrade"] {
        let denied = fixture.reject_without_native_call(&[verb, PACK, "--profile", "kimi"])?;
        assert!(
            denied.contains("Cannot confirm installed members for this source"),
            "{denied}"
        );
    }
    let listed = fixture.cli(&["list", "--profile", "kimi"])?;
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
    fixture.tracked_claude()?;

    // Malformed lock timestamp blocks mutation (calendar edge cases covered by prop_hosted_pack_iso_utc_ms)
    fixture.put(
        &format!("{KIMI}/{LOCK}"),
        &INITIAL.replace("2099-01-01T00:00:00.000Z", "unknown"),
    )?;
    let denied =
        fixture.reject_without_native_call(&["upgrade", PACK, "--profile", "kimi", "--preview"])?;
    assert!(
        denied.contains("Cannot confirm installed members for this source"),
        "{denied}"
    );

    // Copy-pasted absolute host skills directory accepted as `--scope` + `--host claude-code` alias
    fixture.put(&format!("{KIMI}/{LOCK}"), INITIAL)?;
    let skills_scope = fixture
        .home()
        .join(KIMI)
        .join("skills")
        .display()
        .to_string();
    let preview = fixture.cli(&[
        "upgrade",
        PACK,
        "--host",
        "claude-code",
        "--profile",
        "kimi",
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

    // `mo cap skill` and top-level `mo skill` reject `--host` / `--profile` with zero native invocations
    for args in [
        &["cap", "skill", "list", "--host", "claude"][..],
        &["skill", "list", "--host", "claude"][..],
    ] {
        let bad_skill_host = fixture.raw_command(args)?.output()?;
        assert!(!bad_skill_host.status.success());
        assert!(
            outcome(&bad_skill_host).contains("mo cap pack"),
            "{}",
            outcome(&bad_skill_host)
        );
    }
    assert_eq!(fixture.calls()?, "");
    Ok(())
}

#[test]
fn in_place_edits_keep_the_member_identified_by_its_native_record() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fixture.put(&format!("{KIMI}/settings.json"), "{}")?;
    fixture.cli(&["install", PACK, "--profile", "kimi"])?;
    fixture.put(&format!("{KIMI}/skills/demo/SKILL.md"), "edited in place")?;
    fixture.cli(&["uninstall", PACK, "--profile", "kimi"])?;
    assert_eq!(fixture.calls()?.lines().count(), 2);
    assert!(
        !fixture
            .home()
            .join(KIMI)
            .join("skills/demo/SKILL.md")
            .exists()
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
