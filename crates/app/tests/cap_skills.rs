use std::{
    fs, io,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};

struct Fixture(PathBuf);

static FIXTURE_ID: AtomicUsize = AtomicUsize::new(0);

impl Fixture {
    fn new() -> io::Result<Self> {
        let parent = std::env::temp_dir().canonicalize()?;
        let root = parent.join(format!(
            "mo-cap-skills-{}-{}",
            std::process::id(),
            FIXTURE_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root)?;
        for path in ["bin", "home/.agents/skills"] {
            fs::create_dir_all(root.join(path))?;
        }
        let fixture = Self(root);
        fixture.script(
            "npx",
            r#"#!/bin/sh
set -eu
printf '%s\n' "$*" >> "$HOME/npx.log"
[ "$1" = --prefix ]
[ -d "$2" ]
[ -z "$(/bin/ls -A "$2")" ]
shift 2
[ "$1" = --package=skills@1.10.1 ]
[ "$2" = -- ]
[ "$3" = /usr/bin/env ]
[ "$4" = -C ]
[ "$5" != "$PWD" ]
[ -d "$5" ]
[ "$6" = skills ]
shift 6
case "$1" in
add)
    [ "$*" = "add owner/pack --agent codex --global --skill demo" ]
    mkdir -p "$HOME/.agents/skills/demo"
    printf '%s\n' '---' 'name: demo' '---' > "$HOME/.agents/skills/demo/SKILL.md"
    printf '%s' '{"version":3,"skills":{"demo":{"source":"owner/pack"}}}' > "$HOME/.agents/.skill-lock.json"
    ;;
remove)
    if [ "$*" = "remove demo other --agent codex --global" ]; then
        rm -r "$HOME/.agents/skills/demo" "$HOME/.agents/skills/other"
        printf '%s' '{"version":3,"skills":{"keep":{"source":"owner/keep"}}}' > "$HOME/.agents/.skill-lock.json"
    elif [ "$*" != "remove demo --agent codex --global" ]; then
        exit 17
    fi
    ;;
*)
    exit 19
    ;;
esac
"#,
        )?;
        Ok(fixture)
    }

    fn script(&self, name: &str, source: &str) -> io::Result<()> {
        let path = self.0.join("bin").join(name);
        fs::write(&path, source)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
    }

    fn home(&self) -> PathBuf {
        self.0.join("home")
    }

    fn mo(&self, args: &[&str]) -> io::Result<Output> {
        self.command(args)?.output()
    }

    fn command(&self, args: &[&str]) -> io::Result<Command> {
        let mut command = Command::new(env!("CARGO_BIN_EXE_macops"));
        command
            .args(args)
            .env_clear()
            .env(
                "PATH",
                std::env::join_paths([
                    self.0.join("bin").as_path(),
                    Path::new("/usr/bin"),
                    Path::new("/bin"),
                ])
                .map_err(io::Error::other)?,
            )
            .env("HOME", self.home())
            .env("TMPDIR", &self.0)
            .current_dir(self.home());
        if let Some(profile) = std::env::var_os("LLVM_PROFILE_FILE") {
            command.env("LLVM_PROFILE_FILE", profile);
        }
        Ok(command)
    }

    fn skill(&self, name: &str) -> io::Result<()> {
        let dir = self.home().join(".agents/skills").join(name);
        fs::create_dir_all(&dir)?;
        fs::write(dir.join("SKILL.md"), format!("---\nname: {name}\n---\n"))
    }

    fn lock(&self, contents: &str) -> io::Result<()> {
        fs::write(self.home().join(".agents/.skill-lock.json"), contents)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn native_pack_scripts_pass_only_explicit_targets_and_keep_the_native_status() -> io::Result<()> {
    let fix = Fixture::new()?;
    fix.script("npx", NATIVE_INTERACTION)?;
    for options in [
        &[
            "add",
            "owner/pack",
            "--global",
            "--agent",
            "codex",
            "--skill",
            "demo",
            "--yes",
        ][..],
        &["update", "--global", "--source", "owner/pack", "--yes"],
        &["update", "--project", "--source", "owner/pack", "--yes"],
        &[
            "remove",
            "owner/pack",
            "--agent",
            "codex",
            "--global",
            "--yes",
        ],
    ] {
        let mut args = vec!["pack", "native"];
        args.extend_from_slice(options);
        let output = fix.mo(&args)?;
        let out = text(&output);
        assert_eq!(output.status.code(), Some(23), "{out}");
        assert!(out.contains("Exited with status 23"), "{out}");
        assert!(
            !out.contains("Readback") && !out.contains("readback"),
            "{out}"
        );
    }
    let log = fix.home().join("native.log");
    let launched = fs::read_to_string(&log)?;
    assert_eq!(
        launched.lines().collect::<Vec<_>>(),
        [
            "add owner/pack --skill demo --agent codex --global --yes",
            "update --source owner/pack --global --yes",
            "update --source owner/pack --project --yes",
            "remove owner/pack --agent codex --global --yes",
        ]
    );
    for (options, code) in [
        (&["add"][..], 1),
        (
            &["add", "owner/pack", "--global", "--skill", "demo", "--yes"],
            1,
        ),
        (&["update"], 1),
        (&["update", "--source", "owner/pack", "--global"], 1),
        (&["update", "--source", "owner/pack", "--yes"], 1),
        (&["update", "--source=-y", "--project", "--yes"], 1),
        (&["update", "--global", "--project"], 2),
        (&["update", "--agent", "codex"], 2),
        (&["remove", "--global", "--agent=--yes"], 1),
        (&["remove", "--", "--all"], 1),
        (&["remove", "--global", "--agent", "codex", "--yes"], 1),
    ] {
        let mut args = vec!["pack", "native"];
        args.extend_from_slice(options);
        let output = fix.mo(&args)?;
        assert_eq!(
            output.status.code(),
            Some(code),
            "{args:?} {}",
            text(&output)
        );
    }
    let preview = fix.mo(&[
        "pack",
        "native",
        "update",
        "--source",
        "owner/pack",
        "--preview",
    ])?;
    assert!(preview.status.success(), "{}", text(&preview));
    assert!(text(&preview).contains("update --source owner/pack"));
    fix.skill("demo")?;
    fix.lock(r#"{"version":3,"skills":{"demo":{"source":"owner/pack"}}}"#)?;
    let preview = fix.mo(&["pack", "upgrade", "owner/pack", "--preview"])?;
    assert!(preview.status.success(), "{}", text(&preview));
    assert!(text(&preview).contains("update --global --source owner/pack"));
    assert_eq!(fs::read_to_string(log)?, launched);
    Ok(())
}

const NATIVE_INTERACTION: &str = r#"#!/bin/sh
set -eu
[ "$1" = --prefix ]
[ -d "$2" ]
[ -z "$(/bin/ls -A "$2")" ]
shift 2
[ "$1" = --package=skills@1.10.1 ]
[ "$2" = -- ]
[ "$3" = /usr/bin/env ]
[ "$4" = -C ]
[ "$5" != "$PWD" ]
[ -d "$5" ]
[ "$6" = skills ]
shift 6
printf '%s\n' "$*" >> "$HOME/native.log"
if [ -t 0 ]; then
  printf '%s\n' 'Native fixture prompt'
  read -r reply
  [ "$reply" = cancel ] && exit 0
fi
exit 23
"#;

#[test]
#[ignore = "native"]
fn native_pack_tty_preserves_the_remaining_choices_and_waits_for_explicit_handoff() -> io::Result<()>
{
    let fix = Fixture::new()?;
    fix.script("npx", NATIVE_INTERACTION)?;
    fix.skill("demo")?;
    fix.lock(r#"{"version":3,"skills":{"demo":{"source":"owner/pack"}}}"#)?;
    let output = Command::new("python3")
        .args([
            "-B",
            "-c",
            include_str!("fixtures/native-pack-pty.py"),
            env!("CARGO_BIN_EXE_macops"),
        ])
        .arg(&fix.0)
        .output()?;
    assert!(output.status.success(), "{}", text(&output));
    assert_eq!(
        fs::read_to_string(fix.home().join("native.log"))?
            .lines()
            .collect::<Vec<_>>(),
        [
            "update --global --source owner/pack",
            "update",
            "update --source owner/pack",
            "add owner/pack",
            "add owner/pack --agent codex --global",
            "remove",
            "add owner/pack --agent codex --global",
        ]
    );
    Ok(())
}

#[test]
fn pinned_vercel_install_and_pack_remove_use_one_shared_native_command() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let install = [
        "skill",
        "install",
        "demo",
        "--source",
        "owner/pack",
        "--scope",
        "user",
    ];
    let mut args = install.to_vec();
    args.push("--preview");
    let preview = fixture.mo(&args)?;
    assert!(preview.status.success(), "{}", text(&preview));
    assert!(text(&preview).contains("--prefix "));
    assert!(text(&preview).contains("--package=skills@1.10.1 -- /usr/bin/env -C"));
    assert!(text(&preview).contains("skills add owner/pack --agent codex --global --skill demo"));
    assert!(!fixture.home().join("npx.log").exists());
    let shadow = fixture.0.join("repo/node_modules/.bin");
    fs::create_dir_all(&shadow)?;
    let impostor = shadow.join("npx");
    fs::write(
        &impostor,
        "#!/bin/sh\ntouch \"$HOME/unexpected-npx\"\nexit 33\n",
    )?;
    fs::set_permissions(&impostor, fs::Permissions::from_mode(0o700))?;
    let path = std::env::join_paths([
        shadow,
        fixture.0.join("bin"),
        "/usr/bin".into(),
        "/bin".into(),
    ])
    .map_err(io::Error::other)?;
    let output = fixture.command(&install)?.env("PATH", path).output()?;
    assert!(output.status.success(), "{}", text(&output));
    assert!(!fixture.home().join("unexpected-npx").exists());
    let install_stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        install_stdout.contains("· change observed ·")
            && !install_stdout.contains("no change observed"),
        "{}",
        text(&output)
    );
    let show = fixture.mo(&["pack", "show", "owner/pack", "--scope", "user"])?;
    assert!(show.status.success(), "{}", text(&show));
    assert!(text(&show).contains("demo · skills · source owner/pack"));
    let skill = fixture.mo(&[
        "skill",
        "list",
        "demo",
        "--manager",
        "skills",
        "--scope",
        "user",
    ])?;
    assert!(skill.status.success(), "{}", text(&skill));
    assert!(text(&skill).contains("demo · skills · source owner/pack"));
    let update = fixture.mo(&["pack", "upgrade", "owner/pack", "--scope", "user"])?;
    assert_eq!(update.status.code(), Some(1));
    assert!(text(&update).contains("update --global --source owner/pack"));
    let retain = fixture.mo(&["skill", "uninstall", "demo", "--scope", "user"])?;
    assert!(!retain.status.success(), "{}", text(&retain));
    assert!(
        text(&retain).contains("Still present · demo") && text(&retain).contains("--all-agents"),
        "{}",
        text(&retain)
    );

    fixture.skill("keep")?;
    fixture.skill("other")?;
    fixture.lock(r#"{"version":3,"skills":{"demo":{"source":"owner/pack"},"other":{"source":"owner/pack"},"keep":{"source":"owner/keep"}}}"#)?;
    let remove = fixture.mo(&["pack", "uninstall", "owner/pack", "--scope", "user"])?;
    assert!(remove.status.success(), "{}", text(&remove));
    assert!(text(&remove).contains("All removed"), "{}", text(&remove));
    assert!(
        fixture
            .home()
            .join(".agents/skills/keep/SKILL.md")
            .is_file()
    );
    assert_eq!(
        fs::read_to_string(fixture.home().join("npx.log"))?
            .lines()
            .count(),
        3
    );
    Ok(())
}

#[test]
fn gh_pack_upgrade_passes_only_members_from_the_selected_source_once() -> io::Result<()> {
    let fixture = Fixture::new()?;
    for name in ["demo", "other", "keep"] {
        fixture.skill(name)?;
    }
    let entry = |name, source| {
        format!(
            r#"{{"skillName":"{name}","sourceURL":"https://github.com/{source}","version":"1","path":"{}"}}"#,
            fixture.home().join(".agents/skills").join(name).display()
        )
    };
    fs::write(
        fixture.home().join("gh.json"),
        format!(
            "[{},{},{}]",
            entry("demo", "owner/pack"),
            entry("other", "owner/pack"),
            entry("keep", "owner/keep")
        ),
    )?;
    fixture.script(
        "gh",
        r#"#!/bin/sh
set -eu
[ "$1" = skill ]
case "$2" in
list) cat "$HOME/gh.json" ;;
update)
    [ "$3 $4 $5 $6" = "demo other --dir $HOME/.agents/skills" ]
    printf '%s\n' "$*" >> "$HOME/gh.log"
    printf '%s\n' 'new' >> "$HOME/.agents/skills/demo/SKILL.md"
    ;;
*) exit 1 ;;
esac
"#,
    )?;
    let args = [
        "pack",
        "upgrade",
        "owner/pack",
        "--scope",
        "user",
        "--manager",
        "gh-skill",
    ];
    let mut preview = args.to_vec();
    preview.push("--preview");
    let output = fixture.mo(&preview)?;
    assert!(output.status.success(), "{}", text(&output));
    assert!(text(&output).contains("skill update demo other --dir"));
    assert!(!fixture.home().join("gh.log").exists());
    let output = fixture.mo(&args)?;
    assert!(output.status.success(), "{}", text(&output));
    assert!(
        text(&output).contains("· change observed ·")
            && !text(&output).contains("no change observed"),
        "{}",
        text(&output)
    );
    assert_eq!(
        fs::read_to_string(fixture.home().join("gh.log"))?
            .lines()
            .count(),
        1
    );
    assert_eq!(
        fs::read_to_string(fixture.home().join(".agents/skills/keep/SKILL.md"))?,
        "---\nname: keep\n---\n"
    );
    Ok(())
}

#[test]
fn ambiguous_vercel_lock_and_headless_install_without_members_start_no_process() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fixture.skill("demo")?;
    fixture.lock(
        r#"{"version":3,"skills":{"demo":{"source":"owner/pack"},"Demo":{"source":"owner/keep"}}}"#,
    )?;
    let remove = fixture.mo(&["pack", "uninstall", "owner/pack", "--scope", "user"])?;
    assert_eq!(remove.status.code(), Some(1));
    assert!(text(&remove).contains("Vercel native name may match another skill"));
    let install = fixture.mo(&["pack", "install", "owner/pack", "--scope", "user"])?;
    assert_eq!(install.status.code(), Some(1));
    assert!(text(&install).contains("Non-interactive install"));
    assert!(!fixture.home().join("npx.log").exists());
    Ok(())
}

#[test]
fn pack_preview_selects_shared_scope_and_recognizes_project_lock() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let preview = fixture.mo(&["pack", "install", "owner/pack", "--preview"])?;
    assert!(preview.status.success(), "{}", text(&preview));
    assert!(text(&preview).contains("--package=skills@1.10.1 -- /usr/bin/env -C"));
    assert!(text(&preview).contains("skills add owner/pack --agent codex --global"));
    let all = fixture.mo(&[
        "pack",
        "install",
        "owner/pack",
        "--all-members",
        "--preview",
    ])?;
    assert!(all.status.success(), "{}", text(&all));
    assert!(text(&all).contains("--global --skill '*'"));

    let project = fixture.0.join("repo");
    fs::create_dir_all(project.join(".agents/skills/demo"))?;
    fs::write(
        project.join(".agents/skills/demo/SKILL.md"),
        "---\nname: demo\n---\n",
    )?;
    fs::write(
        project.join("skills-lock.json"),
        r#"{"version":1,"skills":{"demo":{"source":"owner/pack"}}}"#,
    )?;
    let init = Command::new("/usr/bin/git")
        .args(["init", "--quiet"])
        .env_clear()
        .env("HOME", fixture.home())
        .current_dir(&project)
        .output()?;
    assert!(init.status.success(), "{}", text(&init));
    let project = project
        .to_str()
        .ok_or_else(|| io::Error::other("test fixture path"))?;
    let install = fixture.mo(&[
        "--project-dir",
        project,
        "pack",
        "install",
        "owner/pack",
        "--preview",
    ])?;
    assert!(install.status.success(), "{}", text(&install));
    assert!(text(&install).contains("add owner/pack --agent codex"));
    assert!(!text(&install).contains("--global"));
    let update = fixture.mo(&[
        "--project-dir",
        project,
        "pack",
        "upgrade",
        "owner/pack",
        "--scope",
        "project",
    ])?;
    assert_eq!(update.status.code(), Some(1));
    assert!(text(&update).contains("update --project --source owner/pack"));
    let remove = fixture.mo(&[
        "--project-dir",
        project,
        "pack",
        "uninstall",
        "owner/pack",
        "--scope",
        "project",
        "--preview",
    ])?;
    assert!(remove.status.success(), "{}", text(&remove));
    assert!(text(&remove).contains("remove demo --agent codex"));
    assert!(!text(&remove).contains("--global"));
    assert!(!fixture.home().join("npx.log").exists());
    Ok(())
}

#[test]
fn local_pack_actions_exclude_a_distinct_source_nested_under_the_selected_source() -> io::Result<()>
{
    let fixture = Fixture::new()?;
    let parent = fixture.0.join("sources/pack");
    let other = parent.join("another-pack");
    fs::create_dir_all(&other)?;
    fixture.skill("demo")?;
    fixture.skill("other")?;
    fixture.lock(&format!(
        r#"{{"version":3,"skills":{{"demo":{{"source":"file://{}"}},"other":{{"source":"{}"}}}}}}"#,
        parent.display(),
        other.display(),
    ))?;
    let parent = parent
        .to_str()
        .ok_or_else(|| io::Error::other("fixture path"))?;
    let show = fixture.mo(&["pack", "show", parent, "--scope", "user"])?;
    assert!(show.status.success(), "{}", text(&show));
    assert!(text(&show).contains("demo · skills"));
    assert!(!text(&show).contains("other · skills"));
    let remove = fixture.mo(&["pack", "uninstall", parent, "--scope", "user", "--preview"])?;
    assert!(remove.status.success(), "{}", text(&remove));
    assert!(text(&remove).contains("remove demo --agent codex --global"));
    assert!(!text(&remove).contains("remove demo other"));
    assert!(!fixture.home().join("npx.log").exists());
    Ok(())
}

#[test]
fn pack_discovery_explains_absence_invalid_selectors_and_missing_npx() -> io::Result<()> {
    let fixture = Fixture::new()?;
    for (args, diagnostic) in [
        (&["pack", "show"][..], "OWNER/REPO"),
        (&["skill", "show", "owner/pack"][..], "Search by skill name"),
        (&["pack", "list", "plain-name"][..], "OWNER/REPO"),
        (&["pack", "list", "--manager", "brew"][..], "gh-skill"),
        (&["skill", "install", "demo"][..], "requires --source"),
        (
            &["skill", "install", "owner/pack"][..],
            "Single-skill install requires a skill name",
        ),
        (&["pack", "upgrade"][..], "Specify a target"),
        (
            &["skill", "uninstall", "owner/pack"][..],
            "Invalid target identifier",
        ),
        (
            &["pack", "upgrade", "owner/missing"][..],
            "Installed target owner/missing not found",
        ),
    ] {
        let output = fixture.mo(args)?;
        assert_eq!(output.status.code(), Some(1), "{}", text(&output));
        assert!(
            text(&output).contains(diagnostic),
            "{args:?} missing `{diagnostic}`:\n{}",
            text(&output)
        );
    }

    // `pack install` no longer accepts `--source` (removed in 7-domain CLI cleanup -> exit 2)
    let bad_src = fixture.mo(&["pack", "install", "owner/pack", "--source", "other/pack"])?;
    assert_eq!(bad_src.status.code(), Some(2), "{}", text(&bad_src));

    fixture.lock("invalid native lock")?;
    let unavailable = fixture.mo(&["pack", "show", "owner/pack", "--manager", "skills"])?;
    assert_eq!(unavailable.status.code(), Some(1));
    assert!(
        text(&unavailable).contains("Vercel skills lock"),
        "{}",
        text(&unavailable)
    );
    fs::remove_file(fixture.home().join(".agents/.skill-lock.json"))?;
    fs::remove_file(fixture.0.join("bin/npx"))?;
    let no_npx = fixture.mo(&["pack", "install", "owner/pack", "--preview"])?;
    assert_eq!(no_npx.status.code(), Some(1));
    assert!(text(&no_npx).contains("npx not found"));
    assert!(!fixture.home().join("npx.log").exists());
    Ok(())
}

#[test]
fn shared_and_project_pack_targets_require_a_scope_in_scripts() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let record = r#"{"version":3,"skills":{"demo":{"source":"owner/pack"}}}"#;
    fixture.skill("demo")?;
    fixture.lock(record)?;
    let project = fixture.0.join("repo");
    fs::create_dir_all(project.join(".agents/skills/demo"))?;
    fs::write(
        project.join(".agents/skills/demo/SKILL.md"),
        "---\nname: demo\n---\n",
    )?;
    fs::write(project.join("skills-lock.json"), record)?;
    let init = Command::new("/usr/bin/git")
        .args(["init", "--quiet"])
        .env_clear()
        .env("HOME", fixture.home())
        .current_dir(&project)
        .output()?;
    assert!(init.status.success(), "{}", text(&init));
    let project = project
        .to_str()
        .ok_or_else(|| io::Error::other("test fixture path"))?;
    let list = fixture.mo(&["--project-dir", project, "pack", "list"])?;
    assert!(list.status.success(), "{}", text(&list));
    assert!(text(&list).contains(&format!("{project}/.agents/skills")));
    assert!(text(&list).contains(&format!("{}/.agents/skills", fixture.home().display())));
    // Spec migration (#10): ambiguous multi-scope non-TTY target exits with code 3.
    let ambiguous = fixture.mo(&["--project-dir", project, "pack", "uninstall", "owner/pack"])?;
    assert_eq!(ambiguous.status.code(), Some(3));
    assert!(
        text(&ambiguous).contains("multiple scopes or managers"),
        "{}",
        text(&ambiguous)
    );
    assert!(!fixture.home().join("npx.log").exists());
    Ok(())
}

#[test]
fn repo_local_node_modules_bin_is_stripped_from_npx_path_even_under_repo_tmpdir() -> io::Result<()>
{
    // Spec migration (Phase 0/3):
    // - `MO_PREVIEW_GATE` production hook was removed per approved Phase 0 decision #2 (replacing
    //   `changed_npm_prefix_stops_before_any_vercel_write`).
    // - `Npx::open` now isolates every run with a fresh empty `--prefix <ws>/query/npm-prefix`
    //   and strips any `*/node_modules/.bin` entries from `PATH` so repo-local shims can never be
    //   executed even when `TMPDIR` sits inside a repo.
    let fixture = Fixture::new()?;
    let repo = fixture.0.join("repo");
    let temp = repo.join("tmp");
    let local_bin = repo.join("node_modules/.bin");
    fs::create_dir_all(&temp)?;
    fs::create_dir_all(&local_bin)?;
    for name in ["node", "npx"] {
        let impostor = local_bin.join(name);
        fs::write(
            &impostor,
            format!("#!/bin/sh\ntouch \"$HOME/unexpected-{name}\"\nexit 33\n"),
        )?;
        fs::set_permissions(&impostor, fs::Permissions::from_mode(0o700))?;
    }
    let path = std::env::join_paths([
        local_bin.as_path(),
        fixture.0.join("bin").as_path(),
        Path::new("/usr/bin"),
        Path::new("/bin"),
    ])
    .map_err(io::Error::other)?;
    let output = fixture
        .command(&[
            "skill",
            "install",
            "demo",
            "--source",
            "owner/pack",
            "--scope",
            "user",
        ])?
        .env("PATH", path)
        .env("TMPDIR", &temp)
        .output()?;
    assert!(output.status.success(), "{}", text(&output));
    assert!(!fixture.home().join("unexpected-node").exists());
    assert!(!fixture.home().join("unexpected-npx").exists());
    assert!(fixture.home().join("npx.log").is_file());
    // Temporary workspace created inside TMPDIR is cleaned up on drop
    assert!(fs::read_dir(&temp)?.next().is_none());
    Ok(())
}

#[test]
fn gh_explicit_pack_install_previews_only_the_selected_source() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let source = fixture.0.join("source");
    fs::create_dir_all(source.join("demo"))?;
    fs::write(source.join("demo/SKILL.md"), "---\nname: demo\n---\n")?;
    fixture.script(
        "gh",
        r#"#!/bin/sh
set -eu
case "$2" in
list) printf '[]' ;;
install)
    [ "$#" = 7 ] && exit 44
    printf 'demo\tDescription\n'
    ;;
*) exit 14 ;;
esac
"#,
    )?;
    let source = source
        .to_str()
        .ok_or_else(|| io::Error::other("fixture path"))?;
    let output = fixture.mo(&[
        "pack",
        "install",
        source,
        "--all-members",
        "--manager",
        "gh-skill",
        "--scope",
        "user",
        "--preview",
    ])?;
    assert!(output.status.success(), "{}", text(&output));
    assert!(text(&output).contains(&format!("skill install {source} --all --from-local --dir")));
    assert!(!fixture.home().join(".agents/skills/demo").exists());
    Ok(())
}

#[test]
fn ce_d1_vercel_sanitize_name_blocks_symlink_escape_at_actual_destination() -> io::Result<()> {
    // Regression for CE-D1: Vercel `sanitizeName` collapses `"foo--bar"` to `"foo-bar"`.
    // `mutation_paths` must inspect `~/.agents/skills/foo-bar` (NOT `foo--bar`), catching a
    // symlink at the real destination before launching `npx`.
    let fixture = Fixture::new()?;
    let outside = fixture.0.join("outside");
    fs::create_dir_all(&outside)?;
    symlink(&outside, fixture.home().join(".agents/skills/foo-bar"))?;

    let out = fixture.mo(&[
        "skill",
        "install",
        "foo--bar",
        "--source",
        "owner/pack",
        "--scope",
        "user",
        "--preview",
    ])?;
    assert!(
        !out.status.success(),
        "symlink at sanitized Vercel destination `foo-bar` must be rejected (CE-D1):\n{}",
        text(&out)
    );
    assert!(
        text(&out).contains("Target or ancestor was redirected"),
        "expected path_chain symlink diagnostic:\n{}",
        text(&out)
    );
    assert!(!fixture.home().join("npx.log").exists());
    Ok(())
}

#[test]
fn ce_d4_xdg_state_home_equal_home_checks_actual_vercel_lock_path() -> io::Result<()> {
    // Regression for CE-D4 (audit CE-D3): when `XDG_STATE_HOME=$HOME`, Vercel writes
    // `$HOME/skills/.skill-lock.json` (NOT `$HOME/.agents/.skill-lock.json`).
    // `mutation_paths` must check `$HOME/skills` for symlink escape, and `pack list` must read it.
    let fixture = Fixture::new()?;
    let outside = fixture.0.join("outside");
    fs::create_dir_all(&outside)?;
    symlink(&outside, fixture.home().join("skills"))?;

    let blocked = fixture
        .command(&[
            "skill",
            "install",
            "demo",
            "--source",
            "owner/pack",
            "--scope",
            "user",
            "--preview",
        ])?
        .env("XDG_STATE_HOME", fixture.home())
        .output()?;
    assert!(
        !blocked.status.success(),
        "symlinked $XDG_STATE_HOME/skills when XDG_STATE_HOME=$HOME must be blocked (CE-D4):\n{}",
        text(&blocked)
    );
    assert!(
        text(&blocked).contains("Target or ancestor was redirected"),
        "{}",
        text(&blocked)
    );
    assert!(!fixture.home().join("npx.log").exists());

    // Replace symlink with real lock directory under XDG_STATE_HOME=$HOME -> pack list reads it
    fs::remove_file(fixture.home().join("skills"))?;
    fs::create_dir_all(fixture.home().join("skills"))?;
    fixture.skill("demo")?;
    fs::write(
        fixture.home().join("skills/.skill-lock.json"),
        r#"{"version":3,"skills":{"demo":{"source":"owner/xdg-pack"}}}"#,
    )?;
    let listed = fixture
        .command(&["pack", "list", "--manager", "skills", "--scope", "user"])?
        .env("XDG_STATE_HOME", fixture.home())
        .output()?;
    assert!(listed.status.success(), "{}", text(&listed));
    assert!(
        text(&listed).contains("owner/xdg-pack"),
        "{}",
        text(&listed)
    );
    Ok(())
}

#[test]
fn ce_d5_mixed_case_and_tree_sources_deduplicate_into_single_pack() -> io::Result<()> {
    // Regression for CE-D5 (audit CE-D4): lock entries from `Owner/Pack` and
    // `https://github.com/owner/pack/tree/main/skills/other` must normalize to the same
    // canonical `owner/pack` group in `pack list`, `pack show`, and `pack uninstall --preview`.
    let fixture = Fixture::new()?;
    fixture.skill("demo")?;
    fixture.skill("other")?;
    fixture.lock(
        r#"{"version":3,"skills":{"demo":{"source":"Owner/Pack"},"other":{"source":"https://github.com/owner/pack/tree/main/skills/other"}}}"#,
    )?;

    let show = fixture.mo(&["pack", "show", "owner/pack", "--scope", "user"])?;
    assert!(show.status.success(), "{}", text(&show));
    let show_out = text(&show);
    assert!(
        show_out.contains("2 skills") && show_out.contains("demo") && show_out.contains("other"),
        "mixed-case and /tree/ sources must group together (CE-D5):\n{show_out}"
    );

    let rm_pv = fixture.mo(&[
        "pack",
        "uninstall",
        "owner/pack",
        "--manager",
        "skills",
        "--scope",
        "user",
        "--preview",
    ])?;
    assert!(
        rm_pv.status.success(),
        "pack uninstall --preview must not fail with false ambiguity on mixed-case/tree sources:\n{}",
        text(&rm_pv)
    );
    let rm_out = text(&rm_pv);
    assert!(
        rm_out.contains("demo") && rm_out.contains("other"),
        "{rm_out}"
    );
    Ok(())
}

#[test]
fn ce_d9_gh_skill_accepts_namespaced_member_containing_skills_substring() -> io::Result<()> {
    // Regression for CE-D9 (audit CE-D8): a namespaced member `my-skills/demo` must NOT be
    // misclassified as an exact `skills/` relative path by substring matching.
    let fixture = Fixture::new()?;
    let source = fixture.0.join("local-repo");
    fs::create_dir_all(source.join("skills/my-skills/demo"))?;
    fs::write(
        source.join("skills/my-skills/demo/SKILL.md"),
        "---\nname: demo\n---\n",
    )?;
    fixture.script(
        "gh",
        r#"#!/bin/sh
set -eu
case "$2" in
list) printf '[]' ;;
install) printf 'my-skills/demo\tNamespaced skill\n' ;;
*) exit 14 ;;
esac
"#,
    )?;
    let src_str = source
        .to_str()
        .ok_or_else(|| io::Error::other("source path"))?;
    let preview = fixture.mo(&[
        "pack",
        "install",
        src_str,
        "--manager",
        "gh-skill",
        "--scope",
        "user",
        "--member",
        "my-skills/demo",
        "--preview",
    ])?;
    assert!(
        preview.status.success(),
        "namespaced member `my-skills/demo` must resolve cleanly (CE-D9):\n{}",
        text(&preview)
    );
    assert!(
        text(&preview).contains(&format!("skill install {src_str} demo --from-local --dir")),
        "{}",
        text(&preview)
    );
    Ok(())
}

fn pack_menu(fixture: &Fixture, manager: &str) -> io::Result<()> {
    let output = Command::new("/usr/bin/python3")
        .args([
            "-B",
            "-c",
            include_str!("fixtures/hosted-pack-pty.py"),
            env!("CARGO_BIN_EXE_macops"),
        ])
        .arg(&fixture.0)
        .arg(manager)
        .output()?;
    assert!(output.status.success(), "{}", text(&output));
    Ok(())
}

#[test]
#[ignore = "native"]
fn pack_menu_escape_never_loads_shared_packs() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fixture.script("gh", "#!/bin/sh\ntouch \"$HOME/query\"; echo '[]'\n")?;
    pack_menu(&fixture, "escape")?;
    assert!(!fixture.home().join("query").exists());
    Ok(())
}

#[test]
#[ignore = "native"]
fn pack_menu_reports_invalid_manager_and_incomplete_inventory() -> io::Result<()> {
    let fixture = Fixture::new()?;
    pack_menu(&fixture, "invalid")?;
    fixture.lock("{}")?;
    pack_menu(&fixture, "incomplete")?;
    Ok(())
}

#[test]
#[ignore = "native"]
fn pack_menu_matches_native_local_source_including_file_url_and_suffix() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fixture.skill("demo")?;
    for raw in ["file:///tmp/pack/", "/tmp/pack/"] {
        fixture.lock(&serde_json::json!({"skills":{"demo":{"source":raw}}}).to_string())?;
        let preview = fixture.mo(&[
            "pack",
            "upgrade",
            "/tmp/pack",
            "--manager",
            "skills",
            "--preview",
        ])?;
        assert!(preview.status.success(), "{}", text(&preview));
        assert!(
            text(&preview).contains(&format!("update --global --source {raw}")),
            "{}",
            text(&preview)
        );
        pack_menu(&fixture, "local")?;
    }
    assert!(!fixture.home().join("npx.log").exists());
    Ok(())
}

#[test]
#[ignore = "native"]
fn pack_menu_reads_installed_members_and_allows_return_without_changes() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fixture.skill("demo")?;
    fixture.lock(r#"{"version":3,"skills":{"demo":{"source":"owner/pack"}}}"#)?;
    let gh_row = serde_json::json!([{
        "skillName":"demo", "sourceURL":"owner/pack",
        "path":fixture.home().join(".agents/skills/demo"),"version":"1"
    }]);
    fs::write(fixture.home().join("gh.json"), gh_row.to_string())?;
    fixture.script("gh", "#!/bin/sh\nif [ \"$2\" = list ]; then cat \"$HOME/gh.json\"; else touch \"$HOME/write\"; exit 71; fi\n")?;
    for manager in ["skills", "gh-skill"] {
        pack_menu(&fixture, manager)?;
    }
    assert!(!fixture.home().join("write").exists());
    assert!(
        fixture
            .home()
            .join(".agents/skills/demo/SKILL.md")
            .is_file()
    );
    assert!(!fixture.home().join("npx.log").exists());
    Ok(())
}

#[test]
fn skill_profiles_json_ignored_and_codex_same_name_does_not_block_or_warn() -> io::Result<()> {
    let fixture = Fixture::new()?;
    // Seed a contradictory `skill-profiles.json` control plane that mo MUST ignore (skills-and-plugins.md)
    fs::create_dir_all(fixture.home().join(".agents"))?;
    fs::write(
        fixture.home().join(".agents/skill-profiles.json"),
        r#"{"skills":{"demo":{"enabled":false,"hosts":["codex"]},"phantom":{"enabled":true}}}"#,
    )?;
    // Seed an unrelated same-name skill in `~/.codex/skills/demo` (a host mo DOES scan, unlike removed ~/.cursor)
    fs::create_dir_all(fixture.home().join(".codex/skills/demo"))?;
    fs::write(
        fixture.home().join(".codex/skills/demo/SKILL.md"),
        "---\nname: demo\n---\n",
    )?;

    // Install into user shared root must succeed without being blocked by `~/.codex/skills/demo` or `skill-profiles.json`
    let preview = fixture.mo(&[
        "skill",
        "install",
        "demo",
        "--source",
        "owner/pack",
        "--scope",
        "user",
        "--preview",
    ])?;
    assert!(preview.status.success(), "{}", text(&preview));
    let out = text(&preview);
    assert!(
        !out.contains("phantom"),
        "skill-profiles.json must be ignored:\n{out}"
    );
    assert!(
        !out.contains("warning") && !out.contains("Warning"),
        "unrelated codex same-name should not warn on install:\n{out}"
    );

    // Installing writes into `~/.agents/skills/demo` and leaves `~/.codex/skills/demo` intact
    let install = fixture.mo(&[
        "skill",
        "install",
        "demo",
        "--source",
        "owner/pack",
        "--scope",
        "user",
    ])?;
    assert!(install.status.success(), "{}", text(&install));
    assert!(
        fixture
            .home()
            .join(".agents/skills/demo/SKILL.md")
            .is_file()
    );
    assert!(fixture.home().join(".codex/skills/demo/SKILL.md").is_file());

    // Skill detail shows both records cleanly, excludes self from same-name records, and lists shared discovery hosts
    let show = fixture.mo(&[
        "skill",
        "show",
        "demo",
        "--manager",
        "skills",
        "--scope",
        "user",
    ])?;
    assert!(show.status.success(), "{}", text(&show));
    let detail = text(&show);
    assert!(
        detail.contains("Codex") && detail.contains("Grok"),
        "{detail}"
    );
    assert!(detail.contains(".codex/skills/demo"), "{detail}");
    assert!(!detail.contains("phantom"), "{detail}");
    Ok(())
}

#[test]
fn skill_git_worktree_bare_repo_spoofing_and_symlink_escape_boundaries() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let script = include_str!("fixtures/step6-skills.sh");
    fixture.script("gh", script)?;
    fixture.script("npx", script)?;
    fixture.script("skills", script)?;

    // 1. Bare repo and non-repo reject `--scope project` with zero writes
    let bare = fixture.0.join("bare.git");
    assert!(
        Command::new("/usr/bin/git")
            .args(["init", "--bare", "-q"])
            .arg(&bare)
            .status()?
            .success()
    );
    let bare_out = fixture
        .command(&[
            "skill",
            "install",
            "one",
            "--manager",
            "gh-skill",
            "--source",
            "owner/pack",
            "--scope",
            "project",
        ])?
        .current_dir(&bare)
        .output()?;
    assert!(
        !bare_out.status.success(),
        "bare repo must reject project scope"
    );

    // 2. Spoofing GIT_DIR / GIT_WORK_TREE from `$HOME` must be rejected
    let repo = fixture.0.join("real-repo");
    fs::create_dir_all(&repo)?;
    assert!(
        Command::new("/usr/bin/git")
            .args(["init", "-q"])
            .current_dir(&repo)
            .status()?
            .success()
    );
    let spoof = fixture
        .command(&[
            "skill",
            "install",
            "one",
            "--manager",
            "gh-skill",
            "--source",
            "owner/pack",
            "--scope",
            "project",
        ])?
        .env("GIT_DIR", repo.join(".git"))
        .env("GIT_WORK_TREE", &repo)
        .output()?;
    assert!(
        !spoof.status.success(),
        "GIT_DIR spoofing from $HOME must fail"
    );

    // 3. Symlinked `.agents/skills` pointing outside must fail before write
    let outside = fixture.0.join("escaped");
    fs::create_dir_all(&outside)?;
    fs::create_dir_all(repo.join(".agents"))?;
    symlink(&outside, repo.join(".agents/skills"))?;
    let linked = fixture
        .command(&[
            "skill",
            "install",
            "one",
            "--manager",
            "gh-skill",
            "--source",
            "owner/pack",
            "--scope",
            "project",
            "--preview",
        ])?
        .current_dir(&repo)
        .output()?;
    assert!(
        !linked.status.success(),
        "symlinked .agents/skills must be rejected"
    );
    assert!(fs::read_dir(&outside)?.next().is_none());

    // 4. Default `--manager skills`, explicit `--manager gh-skill`, and `--manager skills` work for `mo pack catalog`
    for args in [
        &["pack", "catalog", "owner/pack"][..],
        &["pack", "catalog", "owner/pack", "--manager", "gh-skill"][..],
        &["pack", "catalog", "owner/pack", "--manager", "skills"][..],
    ] {
        let cat = fixture.mo(args)?;
        assert!(cat.status.success(), "{args:?}: {}", text(&cat));
        assert!(text(&cat).contains("one"), "{args:?}: {}", text(&cat));
    }
    Ok(())
}

#[test]
fn skill_show_displays_readonly_five_agent_guidance_and_retired_configure_exits_2() -> io::Result<()>
{
    // Spec migration (clean-break 7-domain CLI, ignore ZCode): `mo skill configure` /
    // `mo pack configure` / `mo pack doctor` were retired; read-only 5-Agent status +
    // `mo config edit` / `mo config apply` guidance now live directly inside `mo skill show`.
    let fixture = Fixture::new()?;
    fixture.skill("demo")?;
    fixture.skill("other")?;
    fixture.lock(
        r#"{"version":3,"skills":{"demo":{"source":"owner/pack"},"other":{"source":"owner/pack"}}}"#,
    )?;
    let before_demo = fs::read(fixture.home().join(".agents/skills/demo/SKILL.md"))?;
    let before_other = fs::read(fixture.home().join(".agents/skills/other/SKILL.md"))?;

    // 1. Single-skill show displays all 5 agents + native config edit/apply guidance
    let single = fixture.mo(&[
        "skill",
        "show",
        "demo",
        "--manager",
        "skills",
        "--scope",
        "user",
    ])?;
    assert!(single.status.success(), "{}", text(&single));
    let out = text(&single);
    for expected in [
        "Codex",
        "Grok",
        "agy",
        "Kimi",
        "MiMo",
        "demo",
        ".codex/config.toml",
        ".grok/config.toml",
        "mo config edit",
        "mo config apply",
    ] {
        assert!(out.contains(expected), "missing `{expected}`:\n{out}");
    }
    assert!(
        !out.contains("ZCode") && !out.contains(".zcode/cli/config.json"),
        "ZCode must be ignored:\n{out}"
    );
    assert!(!out.contains("other"), "{out}");

    // 2. Retired `skill configure`, `pack configure`, and `pack doctor` fail cleanly at CLI parsing (exit 2)
    for retired in [
        &["skill", "configure", "demo"][..],
        &["pack", "configure", "owner/pack"][..],
        &["pack", "doctor"][..],
    ] {
        let rej = fixture.mo(retired)?;
        assert_eq!(rej.status.code(), Some(2), "{retired:?}:\n{}", text(&rej));
    }

    // Zero writes occurred anywhere
    assert!(!fixture.home().join(".codex/config.toml").exists());
    assert!(!fixture.home().join(".zcode/cli/config.json").exists());
    assert_eq!(
        fs::read(fixture.home().join(".agents/skills/demo/SKILL.md"))?,
        before_demo
    );
    assert_eq!(
        fs::read(fixture.home().join(".agents/skills/other/SKILL.md"))?,
        before_other
    );
    assert!(!fixture.home().join("npx.log").exists());
    Ok(())
}

#[test]
fn ce_a1_skill_show_honors_codex_home_grok_home_private_skills_and_symlinks() -> io::Result<()> {
    // Regression for CE-A1 (migrated from retired `configure` to `mo skill show`):
    // custom `CODEX_HOME`, `GROK_HOME`, private `~/.codex/skills` scope, and symlinked skill
    // directories are honored in read-only `mo skill show` guidance.
    let fixture = Fixture::new()?;
    fixture.skill("demo")?;
    fixture.lock(r#"{"version":3,"skills":{"demo":{"source":"owner/pack"}}}"#)?;

    let custom_codex = fixture.home().join("custom-codex");
    let custom_grok = fixture.home().join("custom-grok");
    let real_priv = fixture.0.join("real-private-skill");
    fs::create_dir_all(&real_priv)?;
    fs::write(real_priv.join("SKILL.md"), "---\nname: priv\n---\n")?;
    fs::create_dir_all(custom_codex.join("skills"))?;
    symlink(&real_priv, custom_codex.join("skills/priv"))?;

    let codex_scope = custom_codex.join("skills").display().to_string();
    let priv_show = fixture
        .command(&[
            "skill",
            "show",
            "priv",
            "--manager",
            "codex",
            "--scope",
            &codex_scope,
        ])?
        .env("CODEX_HOME", &custom_codex)
        .output()?;
    assert!(
        priv_show.status.success(),
        "private CODEX_HOME/skills symlinked skill must be accepted (CE-A1):\n{}",
        text(&priv_show)
    );
    let priv_out = text(&priv_show);
    assert!(
        priv_out.contains(&custom_codex.join("config.toml").display().to_string())
            && priv_out.contains("mo config edit"),
        "{priv_out}"
    );

    let grok_show = fixture
        .command(&[
            "skill",
            "show",
            "demo",
            "--manager",
            "skills",
            "--scope",
            "user",
        ])?
        .env("GROK_HOME", &custom_grok)
        .output()?;
    assert!(grok_show.status.success(), "{}", text(&grok_show));
    assert!(
        text(&grok_show).contains(&custom_grok.join("config.toml").display().to_string()),
        "{}",
        text(&grok_show)
    );
    Ok(())
}

#[test]
fn malformed_configs_and_frontmatter_stay_unverified_without_crashing() -> io::Result<()> {
    // Spec migration (Phase 0 decision #4): read-only `skill_invocation` surfaces invalid
    // TOML/JSON/frontmatter as unverified rather than failing read-only discovery.
    let fixture = Fixture::new()?;
    let skill = fixture.home().join(".agents/skills/demo");
    fs::create_dir_all(&skill)?;
    fixture.lock(r#"{"version":3,"skills":{"demo":{"source":"owner/pack"}}}"#)?;

    // 1. Invalid Codex TOML shows `TOML unverified`
    fs::write(skill.join("SKILL.md"), "---\nname: demo\n---\n")?;
    fs::create_dir_all(fixture.home().join(".codex"))?;
    fs::write(fixture.home().join(".codex/config.toml"), "[[broken toml")?;
    let show_bad_toml = fixture.mo(&[
        "skill",
        "show",
        "demo",
        "--manager",
        "skills",
        "--scope",
        "user",
    ])?;
    assert!(show_bad_toml.status.success(), "{}", text(&show_bad_toml));
    assert!(
        text(&show_bad_toml).contains("Codex · TOML unverified"),
        "{}",
        text(&show_bad_toml)
    );

    // 2. Duplicate frontmatter keys / malformed frontmatter show `frontmatter unverified`
    fs::write(
        skill.join("SKILL.md"),
        "---\nname: demo\ndisable-model-invocation: true\ndisable-model-invocation: false\n---\n",
    )?;
    let duplicate = fixture.mo(&[
        "skill",
        "show",
        "demo",
        "--manager",
        "skills",
        "--scope",
        "user",
    ])?;
    assert!(duplicate.status.success(), "{}", text(&duplicate));
    assert!(
        text(&duplicate).contains("frontmatter unverified"),
        "{}",
        text(&duplicate)
    );

    fs::write(skill.join("SKILL.md"), "---\nnot-a-mapping\n---\n")?;
    let malformed = fixture.mo(&[
        "skill",
        "show",
        "demo",
        "--manager",
        "skills",
        "--scope",
        "user",
    ])?;
    assert!(malformed.status.success(), "{}", text(&malformed));
    assert!(
        text(&malformed).contains("frontmatter unverified"),
        "{}",
        text(&malformed)
    );
    Ok(())
}

#[test]
fn zcode_config_is_ignored_and_codex_path_rule_overrides_name() -> io::Result<()> {
    // Spec migration (ignore ZCode): `~/.zcode/cli/config.json` is never surfaced;
    // Codex last-rule-wins path override remains verified.
    let fixture = Fixture::new()?;
    fixture.skill("demo")?;
    fixture.lock(r#"{"version":3,"skills":{"demo":{"source":"owner/pack"}}}"#)?;
    let manifest = fixture
        .home()
        .join(".agents/skills/demo/SKILL.md")
        .canonicalize()?;
    fs::create_dir_all(fixture.home().join(".zcode/cli"))?;
    fs::write(
        fixture.home().join(".zcode/cli/config.json"),
        format!(
            r#"{{"skills":{{"enabled":false,"{}":{{"enable":true}}}}}}"#,
            manifest.display()
        ),
    )?;
    fs::create_dir_all(fixture.home().join(".codex"))?;
    fs::write(
        fixture.home().join(".codex/config.toml"),
        format!(
            "[[skills.config]]\nname = \"demo\"\nenabled = false\n\n[[skills.config]]\npath = \"{}\"\nenabled = true\n",
            manifest.display()
        ),
    )?;
    let show = fixture.mo(&[
        "skill",
        "show",
        "demo",
        "--manager",
        "skills",
        "--scope",
        "user",
    ])?;
    assert!(show.status.success(), "{}", text(&show));
    let out = text(&show);
    assert!(
        out.contains("Codex · enabled in config")
            && out.contains(".codex/config.toml")
            && out.contains("mo config edit"),
        "{out}"
    );
    assert!(
        !out.contains("ZCode") && !out.contains(".zcode/cli/config.json"),
        "ZCode must be ignored:\n{out}"
    );
    Ok(())
}

#[test]
fn skill_show_reports_five_agent_config_states_and_paths() -> io::Result<()> {
    // Spec migration (Phase 0 decision #4, ignore ZCode): verifies read-only 5-Agent
    // config/frontmatter observation lines in `mo skill show` and that ZCode is ignored.
    let fixture = Fixture::new()?;
    let skill = fixture.home().join(".agents/skills/demo");
    fs::create_dir_all(&skill)?;
    fs::write(
        skill.join("SKILL.md"),
        "---\nname: demo\ndescription: synthetic\ndisable-model-invocation: true # native comment\ndisableModelInvocation: true\ndisable-slash-command: true # native comment\nhidden: false\ntype: flow\n---\nbody must not affect policy\n",
    )?;
    let manifest = skill.join("SKILL.md").canonicalize()?;
    fs::create_dir_all(fixture.home().join(".codex"))?;
    fs::write(
        fixture.home().join(".codex/config.toml"),
        format!(
            "[[skills.config]]\nname = \"demo\"\nenabled = true\n\n[[skills.config]]\npath = \"{}\"\nenabled = false\n",
            manifest.display()
        ),
    )?;
    fs::create_dir_all(fixture.home().join(".grok"))?;
    fs::write(
        fixture.home().join(".grok/config.toml"),
        "[skills]\ndisabled = [\n  \"demo\",\n]\n",
    )?;
    fs::create_dir_all(fixture.home().join(".zcode/cli"))?;
    fs::write(
        fixture.home().join(".zcode/cli/config.json"),
        format!(
            r#"{{"skills":{{"{}":{{"enable":false}}}}}}"#,
            manifest.display()
        ),
    )?;

    let show = fixture.mo(&[
        "skill",
        "show",
        "demo",
        "--manager",
        "disk",
        "--scope",
        "user",
    ])?;
    assert!(show.status.success(), "{}", text(&show));
    let out = text(&show);
    for expected in [
        "Codex · disabled in config · config",
        "Grok · disabled in config · config",
        "agy · restricted invocation",
        "Kimi · restricted invocation",
        "MiMo · restricted invocation",
    ] {
        assert!(out.contains(expected), "missing {expected}:\n{out}");
    }
    assert!(
        !out.contains("ZCode") && !out.contains(".zcode/cli/config.json"),
        "ZCode must be ignored:\n{out}"
    );
    Ok(())
}

#[test]
fn skill_show_matches_codex_config_through_a_same_name_symlink() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fixture.skill("demo")?;
    let shared = fixture.home().join(".agents/skills/demo");

    fs::create_dir_all(fixture.home().join(".codex/skills"))?;
    symlink(&shared, fixture.home().join(".codex/skills/demo"))?;
    let config = fixture.home().join(".codex/config.toml");
    let link = fixture.home().join(".codex/skills/demo/SKILL.md");
    let rule = format!(
        "[[skills.config]]\npath='{}'\nenabled=false\n",
        link.display()
    );
    fs::write(&config, &rule)?;
    let show = fixture.mo(&[
        "skill",
        "show",
        "demo",
        "--manager",
        "disk",
        "--scope",
        "user",
    ])?;
    assert!(show.status.success(), "{}", text(&show));
    let out = text(&show);
    assert!(out.contains("Codex · disabled in config"), "{out}");
    assert!(
        out.contains("Same name · demo · codex"),
        "codex same-name skill should be listed:\n{out}"
    );
    assert_eq!(fs::read_to_string(config)?, rule);
    Ok(())
}

#[test]
fn regressions_issues_1a_and_2a_all_agents_and_retired_configure() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fixture.skill("demo")?;
    fixture.lock(r#"{"version":3,"skills":{"demo":{"source":"owner/pack"}}}"#)?;

    let all_pv = fixture.mo(&[
        "skill",
        "uninstall",
        "demo",
        "--scope",
        "user",
        "--all-agents",
        "--preview",
    ])?;
    assert!(all_pv.status.success(), "{}", text(&all_pv));
    assert!(
        text(&all_pv).contains("--agent '*'"),
        "expected --agent '*' in --all-agents preview:\n{}",
        text(&all_pv)
    );

    for bad_args in [
        &["skill", "configure", "demo", "--agent", "grok", "--disable"][..],
        &["skill", "configure", "demo", "--agent", "grok", "--enable"][..],
        &["skill", "configure", "demo", "--scope", "user"][..],
        &["skill", "configure", "demo", "--host", "continue"][..],
    ] {
        let rej = fixture.mo(bad_args)?;
        assert_eq!(rej.status.code(), Some(2), "{bad_args:?}:\n{}", text(&rej));
    }
    let show = fixture.mo(&["skill", "show", "demo", "--scope", "user"])?;
    assert!(show.status.success(), "{}", text(&show));
    assert!(
        text(&show).contains(".codex/config.toml") && text(&show).contains(".grok/config.toml"),
        "{}",
        text(&show)
    );
    Ok(())
}

#[test]
fn regressions_issues_3_4_5_6a_doctor_native_errors_silent_empty_agy_mode() -> io::Result<()> {
    let fixture = Fixture::new()?;

    // Issue #5a: inside a git repo without `.agents/skills`, `mo skill list` emits ZERO stderr noise
    // even when `gh` returns `stat ...: no such file or directory` for missing dirs.
    let fake_gh = fixture.0.join("bin/gh");
    fs::write(
        &fake_gh,
        "#!/bin/sh\nfor a in \"$@\"; do\n  case \"$a\" in\n    */.agents/skills) [ -d \"$a\" ] || { printf 'stat %s: no such file or directory\\n' \"$a\" >&2; exit 1; } ;;\n  esac\ndone\nprintf '[]\\n'\n",
    )?;
    fs::set_permissions(&fake_gh, fs::Permissions::from_mode(0o700))?;
    let repo = fixture.0.join("empty-repo");
    fs::create_dir_all(&repo)?;
    let st = Command::new("/usr/bin/git")
        .args(["init", "-q"])
        .current_dir(&repo)
        .status()?;
    assert!(st.success());
    let list_empty = fixture
        .command(&["skill", "list"])?
        .current_dir(&repo)
        .output()?;
    assert!(list_empty.status.success(), "{}", text(&list_empty));
    let se = String::from_utf8_lossy(&list_empty.stderr);
    assert!(
        se.trim().is_empty(),
        "empty project .agents/skills must not emit gh-skill stderr noise:\n{se}"
    );

    // Issue #5b + #6a: `agy` recognizes `disable-model-invocation: true`, `MiMo` does NOT misclassify `false`,
    // and `mo skill list --json` includes `Mode` with `--mode auto|manual` filtering.
    let manual_dir = fixture.home().join(".agents/skills/manual-skill");
    let auto_dir = fixture.home().join(".agents/skills/auto-skill");
    fs::create_dir_all(&manual_dir)?;
    fs::create_dir_all(&auto_dir)?;
    fs::write(
        manual_dir.join("SKILL.md"),
        "---\nname: manual-skill\ndisable-model-invocation: true\n---\nbody\n",
    )?;
    fs::write(
        auto_dir.join("SKILL.md"),
        "---\nname: auto-skill\ndisable-model-invocation: false\nhidden: false\n---\nbody\n",
    )?;
    let show_manual = fixture.mo(&["skill", "show", "manual-skill", "--scope", "user"])?;
    assert!(show_manual.status.success(), "{}", text(&show_manual));
    assert!(
        text(&show_manual).contains("agy · restricted invocation"),
        "agy must recognize disable-model-invocation: true:\n{}",
        text(&show_manual)
    );
    let show_auto = fixture.mo(&["skill", "show", "auto-skill", "--scope", "user"])?;
    assert!(show_auto.status.success(), "{}", text(&show_auto));
    assert!(
        text(&show_auto).contains("MiMo · auto + manual"),
        "MiMo must NOT misclassify disable-model-invocation: false / hidden: false:\n{}",
        text(&show_auto)
    );

    let list_json = fixture.mo(&["skill", "list", "--json"])?;
    assert!(list_json.status.success(), "{}", text(&list_json));
    let j = String::from_utf8_lossy(&list_json.stdout);
    assert!(
        j.contains("\"Mode\":\"manual\"") && j.contains("\"Mode\":\"auto\""),
        "skill list --json must include Mode:\n{j}"
    );
    let only_manual = fixture.mo(&["skill", "list", "--mode", "manual", "--json"])?;
    assert!(only_manual.status.success(), "{}", text(&only_manual));
    let jm = String::from_utf8_lossy(&only_manual.stdout);
    assert!(
        jm.contains("manual-skill") && !jm.contains("auto-skill"),
        "--mode manual filter mismatch:\n{jm}"
    );

    // Issue #4: `mo pack native remove demo --global --yes` reports missing `--agent <HOST>` (not `scope`)
    let nat_err = fixture.mo(&["pack", "native", "remove", "demo", "--global", "--yes"])?;
    assert!(!nat_err.status.success());
    let ne = text(&nat_err);
    assert!(
        ne.contains("--agent <HOST>")
            && ne.contains("--agent '*'")
            && !ne.contains("target and scope"),
        "pack native remove error must name exact missing flag:\n{ne}"
    );

    // Issue #3: `mo skill doctor` detects and `--fix` cleans dangling symlinks in `~/.agents/skills`
    // while keeping valid symlinks untouched.
    let shared_skills = fixture.home().join(".agents/skills");
    fs::create_dir_all(&shared_skills)?;
    let dangling = shared_skills.join("stale-skill");
    let valid = shared_skills.join("auto-skill-link");
    symlink(fixture.home().join(".agents/skills/missing"), &dangling)?;
    symlink(&auto_dir, &valid)?;

    let doc_json = fixture.mo(&["skill", "doctor", "--json"])?;
    assert!(doc_json.status.success(), "{}", text(&doc_json));
    let dj = String::from_utf8_lossy(&doc_json.stdout);
    assert!(
        dj.contains("stale-skill") && !dj.contains("auto-skill"),
        "doctor must list only dangling symlinks:\n{dj}"
    );
    let doc_pv = fixture.mo(&["skill", "doctor", "--fix", "--preview"])?;
    assert!(doc_pv.status.success(), "{}", text(&doc_pv));
    assert!(dangling.symlink_metadata().is_ok());

    let doc_fix = fixture.mo(&["skill", "doctor", "--fix"])?;
    assert!(doc_fix.status.success(), "{}", text(&doc_fix));
    assert!(
        dangling.symlink_metadata().is_err(),
        "dangling symlink must be removed"
    );
    assert!(
        valid.symlink_metadata().is_ok(),
        "valid symlink must remain untouched"
    );
    Ok(())
}

#[test]
fn doctor_skips_chezmoi_managed_symlinks_and_fails_closed_on_chezmoi_error() -> io::Result<()> {
    // Regression for DevNorm health blocker hf-df1e924b-8b5:
    // 1. `mo skill doctor` must query `chezmoi managed --include=symlinks` and preserve managed symlinks.
    // 2. When `chezmoi` is installed and fails, `mo skill doctor --fix` must fail closed without deleting anything.
    let fixture = Fixture::new()?;
    let cz_src = fixture.0.join("chezmoi-source");
    fs::create_dir_all(&cz_src)?;
    let shared_skills = fixture.home().join(".agents/skills");
    fs::create_dir_all(&shared_skills)?;
    let managed = shared_skills.join("managed-link");
    let unmanaged = shared_skills.join("local-stale");
    symlink(fixture.home().join(".agents/skills/missing-a"), &managed)?;
    symlink(fixture.home().join(".agents/skills/missing-b"), &unmanaged)?;

    fixture.script(
        "chezmoi",
        &format!(
            r#"#!/bin/sh
set -eu
for a in "$@"; do
  case "$a" in
    source-path) printf '%s\n' "{src}"; exit 0 ;;
    target-path) printf '%s\n' "$HOME"; exit 0 ;;
    --include=symlinks) printf '%s\0' "{mgd}"; exit 0 ;;
    --include=files) exit 0 ;;
  esac
done
exit 0
"#,
            src = cz_src.display(),
            mgd = managed.display(),
        ),
    )?;

    let json_out = fixture.mo(&["skill", "doctor", "--json"])?;
    assert!(json_out.status.success(), "{}", text(&json_out));
    let body = String::from_utf8_lossy(&json_out.stdout);
    assert!(
        body.contains("\"Managed\":\"chezmoi\"") && body.contains("\"Managed\":\"local\""),
        "doctor --json must distinguish chezmoi-managed vs local symlinks:\n{body}"
    );

    let fix_out = fixture.mo(&["skill", "doctor", "--fix"])?;
    assert!(fix_out.status.success(), "{}", text(&fix_out));
    assert!(
        managed.symlink_metadata().is_ok(),
        "chezmoi-managed symlink must be preserved:\n{}",
        text(&fix_out)
    );
    assert!(
        unmanaged.symlink_metadata().is_err(),
        "unmanaged dangling symlink must be removed:\n{}",
        text(&fix_out)
    );

    // Now break chezmoi (e.g. template/lock error) and seed another dangling symlink -> fail closed!
    let unverified = shared_skills.join("unverified-stale");
    symlink(fixture.home().join(".agents/skills/missing-c"), &unverified)?;
    fixture.script("chezmoi", "#!/bin/sh\necho 'boom' >&2\nexit 1\n")?;

    let unv_json = fixture.mo(&["skill", "doctor", "--json"])?;
    assert!(unv_json.status.success(), "{}", text(&unv_json));
    assert!(
        String::from_utf8_lossy(&unv_json.stdout).contains("\"Managed\":\"unverified\""),
        "{}",
        text(&unv_json)
    );
    let fail_closed = fixture.mo(&["skill", "doctor", "--fix"])?;
    assert!(
        !fail_closed.status.success(),
        "doctor --fix must fail closed when chezmoi fails:\n{}",
        text(&fail_closed)
    );
    assert!(
        unverified.symlink_metadata().is_ok() && managed.symlink_metadata().is_ok(),
        "fail-closed doctor --fix must not delete any symlink"
    );
    Ok(())
}

#[test]
fn review_regressions_doctor_json_eacces() -> io::Result<()> {
    // #1 & #3: `doctor --fix --json` performs zero deletions and outputs valid JSON;
    // `doctor --fix` preserves symlinks whose target parent dir returns EACCES.
    let fixture = Fixture::new()?;
    let shared_skills = fixture.home().join(".agents/skills");
    fs::create_dir_all(&shared_skills)?;
    let restricted_parent = fixture.home().join("restricted");
    let valid_target = restricted_parent.join("kept-skill");
    fs::create_dir_all(&valid_target)?;
    fs::write(
        valid_target.join("SKILL.md"),
        "---\nname: kept-skill\n---\n",
    )?;
    let eacces_link = shared_skills.join("kept-skill");
    symlink(&valid_target, &eacces_link)?;
    let real_dangling = shared_skills.join("really-gone");
    symlink(
        fixture.home().join(".agents/skills/missing-real"),
        &real_dangling,
    )?;

    fs::set_permissions(&restricted_parent, fs::Permissions::from_mode(0o000))?;
    let json_fix = fixture.mo(&["skill", "doctor", "--fix", "--json"])?;
    assert!(json_fix.status.success(), "{}", text(&json_fix));
    let jdoc: serde_json::Value =
        serde_json::from_slice(&json_fix.stdout).expect("doctor --fix --json must be valid JSON");
    assert_eq!(jdoc["preview"], true);
    assert!(
        real_dangling.symlink_metadata().is_ok(),
        "json mode must not remove symlinks"
    );
    assert!(eacces_link.symlink_metadata().is_ok());

    let real_fix = fixture.mo(&["skill", "doctor", "--fix"])?;
    fs::set_permissions(&restricted_parent, fs::Permissions::from_mode(0o700))?;
    assert_eq!(
        real_fix.status.code(),
        Some(5),
        "unverified EACCES symlink must report exit 5:\n{}",
        text(&real_fix)
    );
    assert!(
        real_dangling.symlink_metadata().is_err(),
        "truly dangling symlink should be removed"
    );
    assert!(
        eacces_link.symlink_metadata().is_ok(),
        "EACCES symlink pointing to valid target MUST NOT be deleted"
    );
    Ok(())
}

#[test]
fn review_regressions_corrupt_lock_gh_unchanged_and_ssh() -> io::Result<()> {
    // #4: corrupt project `skills-lock.json` must stop `skill uninstall` (zero npx calls)
    // rather than silently targeting user-level same-name skill.
    let fixture = Fixture::new()?;
    let proj = fixture.home().join("proj-corrupt");
    fs::create_dir_all(proj.join(".agents/skills/demo"))?;
    fs::write(
        proj.join(".agents/skills/demo/SKILL.md"),
        "---\nname: demo\n---\n",
    )?;
    fs::write(proj.join("skills-lock.json"), "{not valid json")?;
    let init = Command::new("/usr/bin/git")
        .args(["init", "--quiet"])
        .env_clear()
        .env("HOME", fixture.home())
        .current_dir(&proj)
        .output()?;
    assert!(init.status.success(), "{}", text(&init));
    fixture.skill("demo")?;
    fixture
        .lock(r#"{"version":3,"skills":{"demo":{"source":"git@github.com:owner/pack.git"}}}"#)?;
    let blocked = fixture.mo(&[
        "--project-dir",
        proj.to_str().unwrap(),
        "skill",
        "uninstall",
        "demo",
        "--manager",
        "skills",
    ])?;
    assert_eq!(blocked.status.code(), Some(4), "{}", text(&blocked));
    assert!(
        !fixture.home().join("npx.log").exists(),
        "corrupt project lockfile must prevent user-level uninstall"
    );

    // #19: SSH source `git@github.com:owner/pack.git` displayed as `owner/pack` matches `pack show`.
    let pshow = fixture.mo(&[
        "pack",
        "show",
        "owner/pack",
        "--scope",
        "user",
        "--manager",
        "skills",
    ])?;
    assert!(pshow.status.success(), "{}", text(&pshow));
    assert!(text(&pshow).contains("demo"), "{}", text(&pshow));

    // An absent host setting is distinct from explicit enablement.
    fs::create_dir_all(fixture.home().join(".codex"))?;
    let sshow = fixture.mo(&[
        "skill",
        "show",
        "demo",
        "--scope",
        "user",
        "--manager",
        "skills",
    ])?;
    assert!(sshow.status.success(), "{}", text(&sshow));
    assert!(
        text(&sshow).contains("Codex · not configured")
            && text(&sshow).contains("Grok · auto + manual")
            && !text(&sshow).contains("ZCode"),
        "unconfigured hosts must be identified and ZCode ignored:\n{}",
        text(&sshow)
    );
    assert!(
        !text(&sshow).contains("enabled in config"),
        "must not fabricate enabled status:\n{}",
        text(&sshow)
    );

    // #9: `gh-skill` upgrade that changes neither version nor SKILL.md reports `no change observed`.
    let gh_json = format!(
        r#"[{{"skillName":"demo","sourceURL":"https://github.com/owner/pack","version":"v1","path":"{}"}}]"#,
        fixture.home().join(".agents/skills/demo").display()
    );
    fs::write(fixture.home().join("gh.json"), gh_json)?;
    fixture.script(
        "gh",
        "#!/bin/sh\ncase \"$2\" in\nlist) cat \"$HOME/gh.json\" ;;\nupdate) exit 0 ;;\n*) exit 1 ;;\nesac\n",
    )?;
    let up = fixture.mo(&[
        "skill",
        "upgrade",
        "demo",
        "--scope",
        "user",
        "--manager",
        "gh-skill",
    ])?;
    assert!(up.status.success(), "{}", text(&up));
    assert!(
        text(&up).contains("no change observed"),
        "unchanged gh upgrade must report no change observed:\n{}",
        text(&up)
    );
    Ok(())
}

#[test]
fn round2_regressions_unverifiable_project_doctor_chezmoi_and_remove_eacces() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let proj = fixture.home().join("repo");
    fs::create_dir_all(proj.join(".git/objects"))?;
    fs::create_dir_all(proj.join(".git/refs"))?;
    fs::write(proj.join(".git/HEAD"), "ref: refs/heads/main\n")?;
    fixture.skill("demo")?;
    fixture.lock(r#"{"version":3,"skills":{"demo":{"source":"owner/pack"}}}"#)?;
    fixture.script(
        "npx",
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$HOME/npx.log\"\nexit 0\n",
    )?;

    // P1 #4a: project lockfile missing `source` blocks user-level uninstall (exit 4, 0 writes).
    fs::create_dir_all(proj.join(".agents/skills/demo"))?;
    fs::write(
        proj.join(".agents/skills/demo/SKILL.md"),
        "---\nname: demo\n---\n",
    )?;
    fs::write(
        proj.join("skills-lock.json"),
        r#"{"version":3,"skills":{"demo":{}}}"#,
    )?;
    let rm_proj = || {
        fixture.mo(&[
            "--project-dir",
            proj.to_str().unwrap(),
            "skill",
            "uninstall",
            "demo",
            "--manager",
            "skills",
        ])
    };
    let b1 = rm_proj()?;
    assert_eq!(b1.status.code(), Some(4), "{}", text(&b1));
    assert!(!fixture.home().join("npx.log").exists());

    // P1 #4b: project skill dir chmod 000 blocks user-level uninstall (exit 4, 0 writes).
    fs::write(
        proj.join("skills-lock.json"),
        r#"{"version":3,"skills":{"demo":{"source":"owner/pack"}}}"#,
    )?;
    fs::set_permissions(
        proj.join(".agents/skills/demo"),
        fs::Permissions::from_mode(0o000),
    )?;
    let b2 = rm_proj()?;
    fs::set_permissions(
        proj.join(".agents/skills/demo"),
        fs::Permissions::from_mode(0o700),
    )?;
    assert_eq!(b2.status.code(), Some(4), "{}", text(&b2));
    assert!(!fixture.home().join("npx.log").exists());

    // P1 #4c: Git repo with `[include]` (unverifiable worktree) blocks silent fallback to user-level uninstall!
    fs::write(proj.join(".git/config"), "[include]\n  path = other\n")?;
    let b3 = Command::new(env!("CARGO_BIN_EXE_macops"))
        .current_dir(&proj)
        .env("HOME", fixture.home())
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", fixture.0.join("bin").display()),
        )
        .args(["skill", "uninstall", "demo", "--manager", "skills"])
        .output()?;
    assert_eq!(b3.status.code(), Some(4), "{}", text(&b3));
    assert!(!fixture.home().join("npx.log").exists());

    // P1 #5: PATH missing `chezmoi` when `~/.config/chezmoi` footprint exists refuses `doctor --fix` (exit 4)
    // and preserves the dangling symlink.
    let dangle = fixture.home().join(".agents/skills/broken-link");
    symlink(fixture.home().join("missing-target"), &dangle)?;
    fs::create_dir_all(fixture.home().join(".config/chezmoi"))?;
    let doc_blk = Command::new(env!("CARGO_BIN_EXE_macops"))
        .current_dir(fixture.home())
        .env("HOME", fixture.home())
        .env("PATH", "/usr/bin:/bin")
        .args(["skill", "doctor", "--fix"])
        .output()?;
    assert_eq!(doc_blk.status.code(), Some(4), "{}", text(&doc_blk));
    assert!(
        dangle.symlink_metadata().is_ok(),
        "dangling symlink must be preserved when chezmoi footprint is unverified"
    );
    fs::remove_file(&dangle)?;
    fs::remove_dir_all(fixture.home().join(".config/chezmoi"))?;

    // P1 #7: `skill uninstall` when fake npx clears lock + chmod 000 `.agents/skills` exits 5, NOT `All removed`.
    fixture.script(
        "npx",
        "#!/bin/sh\nprintf '{\"version\":3,\"skills\":{}}' > \"$HOME/.agents/.skill-lock.json\"\nchmod 000 \"$HOME/.agents/skills\"\nexit 0\n",
    )?;
    let rm_ea = fixture.mo(&[
        "skill",
        "uninstall",
        "demo",
        "--scope",
        "user",
        "--manager",
        "skills",
    ])?;
    fs::set_permissions(
        fixture.home().join(".agents/skills"),
        fs::Permissions::from_mode(0o700),
    )?;
    assert_eq!(rm_ea.status.code(), Some(5), "{}", text(&rm_ea));
    assert!(!text(&rm_ea).contains("All removed"), "{}", text(&rm_ea));
    Ok(())
}

#[test]
fn round2_regressions_doctor_catalog_show_json_env_diff_and_gh_md_eacces() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let proj = fixture.home().join("repo");
    fs::create_dir_all(proj.join(".git/objects"))?;
    fs::create_dir_all(proj.join(".git/refs"))?;
    fs::write(proj.join(".git/HEAD"), "ref: refs/heads/main\n")?;
    fixture.skill("demo")?;
    fixture.lock(r#"{"version":3,"skills":{"demo":{"source":"owner/pack"}}}"#)?;
    fs::create_dir_all(proj.join(".agents/skills/demo"))?;
    fs::write(
        proj.join(".agents/skills/demo/SKILL.md"),
        "---\nname: demo\n---\n",
    )?;
    fs::write(
        proj.join("skills-lock.json"),
        r#"{"version":3,"skills":{"demo":{"source":"owner/pack"}}}"#,
    )?;

    // P2 #10a: `skill doctor --fix --json` emits valid JSON even when clean.
    let dj = fixture.mo(&["skill", "doctor", "--fix", "--json"])?;
    assert!(dj.status.success(), "{}", text(&dj));
    let dv: serde_json::Value = serde_json::from_str(&String::from_utf8_lossy(&dj.stdout)).unwrap();
    assert_eq!(dv["action"], "skill_doctor_fix");

    // P2 #10b: `pack catalog owner/pack --json` emits pure JSON on stdout (network notice goes to stderr).
    fixture.script(
        "skills",
        "#!/bin/sh\nprintf '│    Available Skills\\n│    demo\\n└\\n'\n",
    )?;
    let cj = fixture.mo(&["pack", "catalog", "owner/pack", "--json"])?;
    assert!(cj.status.success(), "{}", text(&cj));
    let cv: serde_json::Value = serde_json::from_str(&String::from_utf8_lossy(&cj.stdout)).unwrap();
    assert_eq!(cv[0]["Member"], "demo");

    // P2 #14: ambiguous `skill show demo --json` exits 3 with empty stdout.
    let sj = fixture.mo(&[
        "--project-dir",
        proj.to_str().unwrap(),
        "skill",
        "show",
        "demo",
        "--json",
    ])?;
    assert_eq!(sj.status.code(), Some(3), "{}", text(&sj));
    let sj_out = String::from_utf8_lossy(&sj.stdout);
    assert!(
        sj_out.trim().is_empty(),
        "ambiguous JSON show must not print plain text to stdout:\n{sj_out}"
    );

    // P2 #12: project JSON preview `env_diff` includes stripped `GIT_DIR: null`.
    fixture.script("npx", "#!/bin/sh\nexit 0\n")?;
    let pv = Command::new(env!("CARGO_BIN_EXE_macops"))
        .current_dir(&proj)
        .env("HOME", fixture.home())
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", fixture.0.join("bin").display()),
        )
        .env("GIT_DIR", "/tmp/injected-git")
        .args([
            "skill",
            "uninstall",
            "demo",
            "--scope",
            "project",
            "--manager",
            "skills",
            "--json",
        ])
        .output()?;
    assert!(pv.status.success(), "{}", text(&pv));
    let pvj: serde_json::Value =
        serde_json::from_str(&String::from_utf8_lossy(&pv.stdout)).unwrap();
    assert_eq!(
        pvj["env_diff"]["GIT_DIR"],
        serde_json::Value::Null,
        "GIT_DIR strip must appear in env_diff: {pvj}"
    );

    // P2 #16: unreadable `SKILL.md` on `gh` upgrade readback exits 5.
    let gh_json = format!(
        r#"[{{"skillName":"demo","sourceURL":"https://github.com/owner/pack","version":"v1","path":"{}"}}]"#,
        fixture.home().join(".agents/skills/demo").display()
    );
    fs::write(fixture.home().join("gh.json"), gh_json)?;
    fixture.script(
        "gh",
        "#!/bin/sh\ncase \"$2\" in\nlist) cat \"$HOME/gh.json\" ;;\nupdate) chmod 000 \"$HOME/.agents/skills/demo/SKILL.md\"; exit 0 ;;\n*) exit 1 ;;\nesac\n",
    )?;
    let up = fixture.mo(&[
        "skill",
        "upgrade",
        "demo",
        "--scope",
        "user",
        "--manager",
        "gh-skill",
    ])?;
    fs::set_permissions(
        fixture.home().join(".agents/skills/demo/SKILL.md"),
        fs::Permissions::from_mode(0o644),
    )?;
    assert_eq!(
        up.status.code(),
        Some(5),
        "unreadable SKILL.md on gh upgrade readback must exit 5:\n{}",
        text(&up)
    );
    Ok(())
}

#[test]
fn round3_p1_2_5_p2_17_19_doctor_xdg_skills_blocking_and_raw_scope() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fixture.skill("demo")?;
    fixture.lock(r#"{"version":3,"skills":{"demo":{"source":"owner/pack"}}}"#)?;
    let broken_link = fixture.home().join(".agents/skills/managed-link");
    symlink("/nonexistent-chezmoi-target", &broken_link)?;

    // P1 #2a: without chezmoi in PATH, `XDG_CONFIG_DIRS` containing chezmoi config blocks `skill doctor --fix` (exit 4).
    let xdg_sys = fixture.0.join("xdg-sys");
    fs::create_dir_all(xdg_sys.join("chezmoi"))?;
    fs::write(xdg_sys.join("chezmoi/chezmoi.toml"), "")?;
    let mut cmd = fixture.command(&["skill", "doctor", "--fix"])?;
    let d1 = cmd.env("XDG_CONFIG_DIRS", &xdg_sys).output()?;
    assert_eq!(d1.status.code(), Some(4), "{}", text(&d1));
    assert!(broken_link.symlink_metadata().is_ok());

    // P1 #2b: unreadable `~/.local/share` blocks `skill doctor --fix` (exit 4, symlink preserved).
    let share = fixture.home().join(".local/share");
    fs::create_dir_all(&share)?;
    fs::set_permissions(&share, fs::Permissions::from_mode(0o000))?;
    let d2 = fixture.mo(&["skill", "doctor", "--fix"])?;
    fs::set_permissions(&share, fs::Permissions::from_mode(0o755))?;
    assert_eq!(d2.status.code(), Some(4), "{}", text(&d2));
    assert!(broken_link.symlink_metadata().is_ok());

    // P2 #19a: unreadable `~/.agents/skills` (0400 -> entries EACCES on stat) exits 5 (not clean/0).
    let skills_dir = fixture.home().join(".agents/skills");
    fs::set_permissions(&skills_dir, fs::Permissions::from_mode(0o400))?;
    let d3 = fixture.mo(&["skill", "doctor", "--fix"])?;
    fs::set_permissions(&skills_dir, fs::Permissions::from_mode(0o755))?;
    assert_eq!(d3.status.code(), Some(5), "{}", text(&d3));

    // P1 #5: invalid `--project-dir` or unreadable project skill dir blocks bare `skill uninstall demo` (0 writes).
    let u1 = fixture.mo(&[
        "--project-dir",
        "/nonexistent-r3-proj",
        "skill",
        "uninstall",
        "demo",
    ])?;
    assert!(!u1.status.success(), "{}", text(&u1));
    let proj = fixture.0.join("proj");
    fs::create_dir_all(&proj)?;
    let gi = Command::new("/usr/bin/git")
        .args(["init", "-q"])
        .current_dir(&proj)
        .status()?;
    assert!(gi.success());
    let proj_demo = proj.join(".agents/skills/demo");
    fs::create_dir_all(&proj_demo)?;
    fs::set_permissions(&proj_demo, fs::Permissions::from_mode(0o000))?;
    let u2 = fixture.mo(&[
        "--project-dir",
        proj.to_str().unwrap_or(""),
        "skill",
        "uninstall",
        "demo",
    ])?;
    fs::set_permissions(&proj_demo, fs::Permissions::from_mode(0o755))?;
    assert_eq!(u2.status.code(), Some(4), "{}", text(&u2));
    assert!(!fixture.home().join("npx.log").exists());

    // P2 #17: `skill ls --json` emits raw absolute Scope path; missing `pack show --json` exits 4 with empty stdout.
    let lsj = fixture.mo(&["skill", "ls", "--json"])?;
    assert!(lsj.status.success(), "{}", text(&lsj));
    let v: serde_json::Value = serde_json::from_slice(&lsj.stdout).map_err(io::Error::other)?;
    let scope_str = v[0]["Scope"].as_str().unwrap_or("");
    assert!(
        scope_str.starts_with('/') && !scope_str.starts_with("~/"),
        "JSON Scope must be raw path: {v}"
    );
    let pmiss = fixture.mo(&["pack", "show", "owner/missing", "--json"])?;
    assert_eq!(pmiss.status.code(), Some(4), "{}", text(&pmiss));
    assert!(pmiss.stdout.is_empty(), "{}", text(&pmiss));

    // P2 #19b: Git repo with `[include]` prints project notice on stderr for `skill ls`.
    fs::write(proj.join(".git/config"), "[include]\n\tpath = extra\n")?;
    let lsg = fixture
        .command(&["skill", "ls"])?
        .current_dir(&proj)
        .output()?;
    assert!(lsg.status.success(), "{}", text(&lsg));
    assert!(!lsg.stderr.is_empty(), "expected git [include] stderr note");
    Ok(())
}

#[test]
fn round3_p1_9_p2_15_vercel_recheck_collision_and_gh_member_swap() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fixture.skill("demo")?;
    // P1 #9: lockfile has case-colliding `Demo` alongside `demo` -> upgrade refused with 0 writes.
    fixture.lock(
        r#"{"version":3,"skills":{"demo":{"source":"owner/pack"},"Demo":{"source":"owner/pack"}}}"#,
    )?;
    let col = fixture.mo(&["skill", "upgrade", "demo", "--scope", "user"])?;
    assert!(!col.status.success(), "{}", text(&col));
    assert!(!fixture.home().join("npx.log").exists());

    // P2 #15: `gh` pack upgrade where native command swaps member `alpha` -> `beta` exits 5 (readback unverified).
    fixture.skill("alpha")?;
    let before = format!(
        r#"[{{"skillName":"alpha","sourceURL":"https://github.com/owner/swap","version":"v1","path":"{}"}}]"#,
        fixture.home().join(".agents/skills/alpha").display()
    );
    let after = format!(
        r#"[{{"skillName":"beta","sourceURL":"https://github.com/owner/swap","version":"v2","path":"{}"}}]"#,
        fixture.home().join(".agents/skills/beta").display()
    );
    fs::write(fixture.home().join("gh-before.json"), before)?;
    fs::write(fixture.home().join("gh-after.json"), after)?;
    fixture.script(
        "gh",
        "#!/bin/sh\ncase \"$2\" in\nlist) if [ -f \"$HOME/swapped\" ]; then cat \"$HOME/gh-after.json\"; else cat \"$HOME/gh-before.json\"; fi ;;\nupdate) mkdir -p \"$HOME/.agents/skills/beta\"; printf '%s\\n' '---' 'name: beta' '---' > \"$HOME/.agents/skills/beta/SKILL.md\"; touch \"$HOME/swapped\"; exit 0 ;;\n*) exit 1 ;;\nesac\n",
    )?;
    let swap = fixture.mo(&["pack", "upgrade", "owner/swap", "--scope", "user"])?;
    assert_eq!(swap.status.code(), Some(5), "{}", text(&swap));
    assert!(
        text(&swap).contains("readback unverified"),
        "{}",
        text(&swap)
    );
    Ok(())
}

#[test]
fn round4_p1_3_4_9_gh_manual_skill_doctor_case_symlink_and_pack_unverified_project()
-> io::Result<()> {
    let fixture = Fixture::new()?;
    // P1 #3: `gh skill list` returns BOTH a sourced gh skill AND a manual/Vercel skill with `"sourceURL":""`.
    fixture.skill("manual")?;
    fixture.skill("gh-one")?;
    let gh_json = format!(
        r#"[{{"skillName":"gh-one","sourceURL":"https://github.com/owner/ghpack","version":"v1","path":"{}"}},{{"skillName":"manual","sourceURL":"","version":"","path":"{}"}}]"#,
        fixture.home().join(".agents/skills/gh-one").display(),
        fixture.home().join(".agents/skills/manual").display()
    );
    fs::write(fixture.home().join("gh-list.json"), &gh_json)?;
    fixture.script(
        "gh",
        "#!/bin/sh\ncase \"$2\" in\nlist) cat \"$HOME/gh-list.json\" ;;\ninstall) if [ \"$4\" = \"--help\" ]; then printf 'gh-one\\tdesc\\n'; else exit 0; fi ;;\n*) exit 0 ;;\nesac\n",
    )?;
    let ls = fixture.mo(&["skill", "ls", "--scope", "user", "--json"])?;
    assert!(ls.status.success(), "{}", text(&ls));
    let jls: serde_json::Value = serde_json::from_slice(&ls.stdout).map_err(io::Error::other)?;
    assert!(jls.as_array().is_some_and(|a| a.len() == 2), "{jls}");
    let pls = fixture.mo(&["pack", "ls", "--scope", "user"])?;
    assert!(
        pls.status.success() && text(&pls).contains("owner/ghpack"),
        "{}",
        text(&pls)
    );

    // P1 #4: case-variant chezmoi-managed dangling symlink (`Kept` vs `kept`) preserved by `doctor --fix`,
    // while unrelated dangling symlink `stray` is cleaned.
    let sk_dir = fixture.home().join(".agents/skills");
    let cz_link = sk_dir.join("Kept");
    let stray = sk_dir.join("stray");
    symlink(fixture.home().join("missing-a"), &cz_link)?;
    symlink(fixture.home().join("missing-b"), &stray)?;
    let cz_src = fixture.home().join("cz-src");
    fs::create_dir_all(&cz_src)?;
    fixture.script(
        "chezmoi",
        &format!(
            "#!/bin/sh\ncase \"$*\" in\n  *source-path*) printf '%s\\n' '{}' ;;\n  *target-path*) printf '%s\\n' '{}' ;;\n  *managed*) printf '%s\\0' '{}' ;;\nesac\nexit 0\n",
            cz_src.display(),
            fixture.home().display(),
            sk_dir.join("kept").display()
        ),
    )?;
    let doc = fixture.mo(&["skill", "doctor", "--fix"])?;
    assert!(doc.status.success(), "{}", text(&doc));
    assert!(
        cz_link.symlink_metadata().is_ok(),
        "case-variant chezmoi link must stay"
    );
    assert!(
        stray.symlink_metadata().is_err(),
        "unmanaged dangling link must be cleaned"
    );

    // P1 #9: `pack uninstall owner/pack` with user pack present AND unverified project `demo/SKILL.md`
    // (project lockfile deleted) MUST refuse with exit 4 and 0 writes; explicit `--scope user` succeeds.
    fixture.skill("demo")?;
    fixture.lock(r#"{"version":3,"skills":{"demo":{"source":"owner/pack"}}}"#)?;
    let proj = fixture.0.join("proj-r4");
    fs::create_dir_all(proj.join(".agents/skills/demo"))?;
    fs::write(
        proj.join(".agents/skills/demo/SKILL.md"),
        "---\nname: demo\n---\n",
    )?;
    let gi = Command::new("/usr/bin/git")
        .args(["init", "-q"])
        .current_dir(&proj)
        .status()?;
    assert!(gi.success());
    let blk = fixture.mo(&[
        "--project-dir",
        proj.to_str().unwrap_or(""),
        "pack",
        "uninstall",
        "owner/pack",
        "--manager",
        "skills",
    ])?;
    assert_eq!(blk.status.code(), Some(4), "{}", text(&blk));
    assert!(!fixture.home().join("npx.log").exists());
    let ok = fixture.mo(&[
        "--project-dir",
        proj.to_str().unwrap_or(""),
        "pack",
        "uninstall",
        "owner/pack",
        "--manager",
        "skills",
        "--scope",
        "user",
        "--preview",
    ])?;
    assert!(ok.status.success(), "{}", text(&ok));
    Ok(())
}

#[test]
fn round4_p1_10_vercel_pack_upgrade_pty_collision_and_symlink_kills_mutation2() -> io::Result<()> {
    // Runs real PTY `pack upgrade owner/pack --scope user --manager skills`, mutating lockfile/root
    // AFTER the selection screen opens and BEFORE Enter confirms, killing Mutation 2.
    let run_case = |case: &str| -> io::Result<(i32, bool, String)> {
        let fixture = Fixture::new()?;
        fixture.skill("demo")?;
        fixture.lock(r#"{"version":3,"skills":{"demo":{"source":"owner/pack"}}}"#)?;
        fixture.script(
            "npx",
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$HOME/npx.log\"\nexit 0\n",
        )?;
        let py = r#"
import fcntl, json, os, pty, select, shutil, subprocess, sys, termios, time
mo, home, path, case = sys.argv[1:]
lock = os.path.join(home, ".agents/.skill-lock.json")
sk = os.path.join(home, ".agents/skills")
m, s = pty.openpty()
env = {"HOME": home, "PATH": path, "TERM": "xterm-256color", "NO_COLOR": "1"}
p = subprocess.Popen([mo, "pack", "upgrade", "owner/pack", "--scope", "user", "--manager", "skills"], cwd=home, stdin=s, stdout=s, stderr=s, start_new_session=True, preexec_fn=lambda: fcntl.ioctl(0, termios.TIOCSCTTY, 0), env=env)
os.close(s)
buf, mutated = bytearray(), False
end = time.monotonic() + 8
while time.monotonic() < end and p.poll() is None:
    if select.select([m], [], [], 0.1)[0]:
        try:
            c = os.read(m, 4096)
            if not c: break
            buf.extend(c)
        except OSError: break
    if not mutated and b"owner/pack" in buf and b"Enter confirm" in buf:
        if case == "member-collision":
            open(lock, "w").write(json.dumps({"version":3,"skills":{"demo":{"source":"owner/pack"},"Demo":{"source":"other/pack"}}}))
        elif case == "new-peer-collision":
            open(lock, "w").write(json.dumps({"version":3,"skills":{"demo":{"source":"owner/pack"},"peer":{"source":"owner/pack"},"Peer":{"source":"other/pack"}}}))
        elif case == "member-symlink":
            shutil.rmtree(os.path.join(sk, "demo"))
            os.symlink(os.path.join(home, "elsewhere"), os.path.join(sk, "demo"))
        elif case == "unrelated-ok":
            open(lock, "w").write(json.dumps({"version":3,"skills":{"demo":{"source":"owner/pack"},"other":{"source":"other/other"}}}))
        mutated = True
        os.write(m, b"\r")
try:
    rc = p.wait(timeout=3)
finally:
    if p.poll() is None: p.kill(); p.wait()
    os.close(m)
    sys.stdout.buffer.write(buf)
assert mutated
sys.exit(rc)
"#;
        let path = format!("{}:/usr/bin:/bin", fixture.0.join("bin").display());
        let out = Command::new("python3")
            .args([
                "-c",
                py,
                env!("CARGO_BIN_EXE_macops"),
                fixture.home().to_str().unwrap_or(""),
                &path,
                case,
            ])
            .output()?;
        Ok((
            out.status.code().unwrap_or(-1),
            fixture.home().join("npx.log").exists(),
            text(&out),
        ))
    };

    for bad in ["member-collision", "new-peer-collision", "member-symlink"] {
        let (code, wrote, out) = run_case(bad)?;
        assert_eq!(code, 4, "{bad} must exit 4:\n{out}");
        assert!(!wrote, "{bad} must execute 0 writes:\n{out}");
    }
    let (ok_code, ok_wrote, ok_out) = run_case("unrelated-ok")?;
    assert_eq!(ok_code, 0, "unrelated-ok must succeed:\n{ok_out}");
    assert!(ok_wrote, "unrelated-ok must run native upgrade:\n{ok_out}");
    Ok(())
}

#[test]
fn round4_p1_11_p2_19_skill_install_collision_disk_manager_project_and_doctor_include()
-> io::Result<()> {
    let fixture = Fixture::new()?;
    // P1 #11 (shared): pre-existing `demo`/`Demo` collision refuses `skill install` with 0 writes (exit 4).
    fixture.lock(
        r#"{"version":3,"skills":{"demo":{"source":"owner/pack"},"Demo":{"source":"other/pack"}}}"#,
    )?;
    let pre = fixture.mo(&[
        "skill",
        "install",
        "demo",
        "--source",
        "owner/pack",
        "--scope",
        "user",
    ])?;
    assert_eq!(pre.status.code(), Some(4), "{}", text(&pre));
    assert!(!fixture.home().join("npx.log").exists());

    // P1 #11 (shared readback): post-write `demo`/`Demo` collision exits 5 (never `Verified 2`).
    fixture.lock(r#"{"version":3,"skills":{}}"#)?;
    fixture.script(
        "npx",
        "#!/bin/sh\nmkdir -p \"$HOME/.agents/skills/demo\"\nprintf '%s\\n' '---' 'name: demo' '---' > \"$HOME/.agents/skills/demo/SKILL.md\"\nprintf '{\"version\":3,\"skills\":{\"demo\":{\"source\":\"owner/pack\"},\"Demo\":{\"source\":\"other/pack\"}}}' > \"$HOME/.agents/.skill-lock.json\"\nexit 0\n",
    )?;
    let post = fixture.mo(&[
        "skill",
        "install",
        "demo",
        "--source",
        "owner/pack",
        "--scope",
        "user",
    ])?;
    assert_eq!(post.status.code(), Some(5), "{}", text(&post));
    assert!(!text(&post).contains("Verified 2"), "{}", text(&post));

    // P2 #19a: `skill ls --json` emits round-trippable `"disk"` manager for unmanaged disk skills.
    fixture.lock(r#"{"version":3,"skills":{}}"#)?;
    fixture.skill("manual")?;
    let ls = fixture.mo(&["skill", "ls", "--scope", "user", "--json"])?;
    let jls: serde_json::Value = serde_json::from_slice(&ls.stdout).map_err(io::Error::other)?;
    let row = jls
        .as_array()
        .and_then(|a| a.iter().find(|r| r["Skill"] == "manual"))
        .unwrap();
    assert_eq!(row["Channel"], "disk", "{jls}");
    let sh_disk = fixture.mo(&[
        "skill",
        "show",
        "manual",
        "--manager",
        "disk",
        "--scope",
        "user",
    ])?;
    assert!(sh_disk.status.success(), "{}", text(&sh_disk));

    // A project member and a dangling sibling remain independently discoverable.
    let proj = fixture.0.join("project");
    fs::create_dir_all(proj.join(".agents/skills/demo"))?;
    fs::write(
        proj.join(".agents/skills/demo/SKILL.md"),
        "---\nname: demo\n---\n",
    )?;
    let stale = proj.join(".agents/skills/stale");
    symlink(proj.join("missing-target"), &stale)?;
    let gi = Command::new("/usr/bin/git")
        .args(["init", "-q"])
        .current_dir(&proj)
        .status()?;
    assert!(gi.success());
    let project_show = fixture.mo(&[
        "--project-dir",
        proj.to_str().unwrap_or(""),
        "skill",
        "show",
        "demo",
        "--scope",
        "project",
    ])?;
    assert!(project_show.status.success(), "{}", text(&project_show));
    assert!(text(&project_show).contains(&proj.display().to_string()));
    let pending = fixture.mo(&[
        "--project-dir",
        proj.to_str().unwrap(),
        "skill",
        "doctor",
        "--json",
    ])?;
    assert!(pending.status.success(), "{}", text(&pending));
    assert!(text(&pending).contains(&stale.display().to_string()));
    assert!(stale.is_symlink());

    // P2 #19c: `skill doctor --fix` emits unverified diagnostic & exits 5 when project `.git/config` has `[include]`.
    fs::write(proj.join(".git/config"), "[include]\n\tpath = extra\n")?;
    let doc = fixture.mo(&[
        "--project-dir",
        proj.to_str().unwrap_or(""),
        "skill",
        "doctor",
        "--fix",
    ])?;
    assert_eq!(doc.status.code(), Some(5), "{}", text(&doc));
    assert!(text(&doc).contains("Unverified"), "{}", text(&doc));
    Ok(())
}

#[test]
fn shared_install_checks_request_and_actual_write_set() -> io::Result<()> {
    let f = Fixture::new()?;
    let home = f.home();
    let op = [
        "pack",
        "install",
        "owner/pack",
        "--scope",
        "user",
        "--manager",
        "skills",
    ];
    let go = |args: &[&str]| f.mo(&[&op[..], args].concat());
    let dup = go(&["--member", "demo", "--member", "Demo"])?;
    assert_eq!(dup.status.code(), Some(4), "{}", text(&dup));
    assert!(text(&dup).contains("Vercel native name may match another skill"));
    let outside = home.join("outside");
    fs::create_dir(&outside)?;
    fs::write(outside.join("SKILL.md"), "unchanged")?;
    f.skill("demo")?;
    symlink(&outside, home.join(".agents/skills/other"))?;
    let both = r#"{"version":3,"skills":{"demo":{"source":"owner/pack"},"other":{"source":"owner/pack"}}}"#;
    f.lock(both)?;
    for args in [&["--member", "other"][..], &["--all-members"]] {
        let out = go(args)?;
        assert_eq!(out.status.code(), Some(4), "{}", text(&out));
    }
    assert!(!home.join("npx.log").exists());
    f.script("npx", "#!/bin/sh\necho \"$*\" >> \"$HOME/npx.log\"\n")?;
    let one = go(&["--member", "demo"])?;
    assert_eq!(one.status.code(), Some(0), "{}", text(&one));
    assert_eq!(fs::read_to_string(outside.join("SKILL.md"))?, "unchanged");
    fs::remove_file(home.join(".agents/skills/other"))?;
    fs::create_dir_all(home.join(".agents/skills/other/SKILL.md"))?;
    for args in [&["--member", "other"][..], &["--all-members"]] {
        let out = go(args)?;
        assert_eq!(out.status.code(), Some(4), "{}", text(&out));
        assert_eq!(fs::read_to_string(home.join("npx.log"))?.lines().count(), 1);
    }
    fs::remove_dir(home.join(".agents/skills/other/SKILL.md"))?;
    f.skill("other")?;
    let all = go(&["--all-members"])?;
    assert_eq!(all.status.code(), Some(0), "{}", text(&all));
    let log = fs::read_to_string(home.join("npx.log"))?;
    let calls: Vec<_> = log.lines().collect();
    assert_eq!(calls.len(), 2);
    assert!(calls[0].ends_with("skills add owner/pack --agent codex --global --skill demo"));
    assert!(calls[1].ends_with("skills add owner/pack --agent codex --global --skill *"));
    Ok(())
}

#[test]
fn single_vercel_member_ignores_unrelated_pack_collisions() -> io::Result<()> {
    let f = Fixture::new()?;
    f.skill("demo")?;
    f.skill("other")?;
    f.lock(r#"{"version":3,"skills":{"demo":{"source":"owner/pack"},"other":{"source":"owner/pack"},"Other":{"source":"another/pack"}}}"#)?;
    f.script("npx", "#!/bin/sh\necho \"$*\" >> \"$HOME/npx.log\"\n")?;
    for (args, rc) in [
        (
            &[
                "skill",
                "install",
                "demo",
                "--source",
                "owner/pack",
                "--scope",
                "user",
            ][..],
            0,
        ),
        (
            &["skill", "upgrade", "demo", "--scope", "user", "--preview"],
            0,
        ),
        (
            &[
                "pack",
                "upgrade",
                "owner/pack",
                "--scope",
                "user",
                "--preview",
            ],
            4,
        ),
        (
            &[
                "skill",
                "install",
                "other",
                "--source",
                "owner/pack",
                "--scope",
                "user",
            ],
            4,
        ),
    ] {
        let out = f.mo(args)?;
        assert_eq!(out.status.code(), Some(rc), "{args:?} {}", text(&out));
    }
    assert_eq!(
        fs::read_to_string(f.home().join("npx.log"))?
            .lines()
            .count(),
        1
    );
    f.lock(r#"{"version":3,"skills":{"demo":{"source":"owner/pack"},"other":{}}}"#)?;
    let args = [
        "skill",
        "upgrade",
        "demo",
        "--scope",
        "user",
        "--manager",
        "skills",
        "--preview",
    ];
    let out = f.mo(&args)?;
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    f.lock(r#"{"version":3,"skills":{"demo":{"source":"owner/pack"},"Demo":{}}}"#)?;
    let out = f.mo(&args)?;
    assert!(!out.status.success(), "{}", text(&out));
    Ok(())
}

#[test]
fn shared_install_requires_each_requested_member_in_the_selected_source() -> io::Result<()> {
    for (mode, rc) in [
        ("complete", 0),
        ("no-lock", 5),
        ("missing-record", 5),
        ("missing-file", 5),
        ("wrong-source", 5),
    ] {
        let f = Fixture::new()?;
        for n in ["demo", "peer", "neighbor"] {
            f.skill(n)?;
        }
        let mut lock = serde_json::json!({"version":3,"skills":{"demo":{"source":"owner/pack"},"peer":{"source":"owner/pack"},"neighbor":{"source":"owner/pack"}}});
        match mode {
            "missing-record" => {
                lock["skills"].as_object_mut().unwrap().remove("peer");
            }
            "missing-file" => fs::remove_file(f.home().join(".agents/skills/peer/SKILL.md"))?,
            "wrong-source" => lock["skills"]["peer"]["source"] = "other/repo".into(),
            _ => {}
        }
        let write = if mode == "no-lock" {
            String::new()
        } else {
            format!("printf '%s' '{lock}' > \"$HOME/.agents/.skill-lock.json\"")
        };
        f.script(
            "npx",
            &format!("#!/bin/sh\necho \"$*\" >> \"$HOME/npx.log\"\n{write}\n"),
        )?;
        let out = f.mo(&[
            "pack",
            "install",
            "owner/pack",
            "--scope",
            "user",
            "--member",
            "demo",
            "--member",
            "peer",
        ])?;
        assert_eq!(out.status.code(), Some(rc), "{mode} {}", text(&out));
        let calls = fs::read_to_string(f.home().join("npx.log"))?;
        assert_eq!(calls.lines().count(), 1);
        assert!(calls.trim_end().ends_with("--skill demo peer"));
        if rc == 5 {
            assert!(
                text(&out).contains("readback unverified") && !text(&out).contains("Verified ")
            );
        }
    }
    Ok(())
}

#[test]
fn explicit_invalid_project_never_cleans_only_the_home() -> io::Result<()> {
    let f = Fixture::new()?;
    let d = f.home().join(".agents/skills/stale");
    symlink("missing", &d)?;
    for p in ["missing", "not-a-repo"] {
        if p == "not-a-repo" {
            fs::create_dir(f.home().join(p))?;
        }
        let out = f.mo(&["--project-dir", p, "skill", "doctor", "--fix"])?;
        assert_eq!(out.status.code(), Some(5), "{}", text(&out));
        assert!(!text(&out).contains("No dangling") && !out.stderr.is_empty());
        assert_eq!(d.read_link().ok().as_deref(), Some(Path::new("missing")));
    }
    Ok(())
}

#[test]
fn wrong_host_field_types_are_not_default_values() -> io::Result<()> {
    let f = Fixture::new()?;
    f.skill("demo")?;
    for dir in [".codex", ".grok", ".zcode/cli"] {
        fs::create_dir_all(f.home().join(dir))?;
    }
    let show = || f.mo(&["skill", "show", "demo", "--scope", "user", "--json"]);
    let manifest = f.home().join(".agents/skills/demo/SKILL.md");
    let invalid_mapping =
        serde_json::json!({"skills":{manifest.to_string_lossy():{"enable":"off"}}}).to_string();
    for (cx, gr, zc) in [
        (
            "[[skills.config]]\nname='demo'\nenabled='false'",
            "[skills]\ndisabled='demo'",
            r#"{"skills":[]}"#,
        ),
        (
            "[skills]\nconfig=1",
            "[skills]\ndisabled=['other',1]",
            r#"{"skills":{"enabled":"false"}}"#,
        ),
        ("skills=true", "skills=[]", "[]"),
        (
            "[[skills.config]]\nname=42",
            "[skills]\ndisabled=false",
            &invalid_mapping,
        ),
    ] {
        fs::write(f.home().join(".codex/config.toml"), cx)?;
        fs::write(f.home().join(".grok/config.toml"), gr)?;
        fs::write(f.home().join(".zcode/cli/config.json"), zc)?;
        let result = show()?;
        assert!(result.status.success(), "{}", text(&result));
        let doc: serde_json::Value = serde_json::from_slice(&result.stdout)?;
        for state in [
            "Codex · TOML unverified",
            "Grok · TOML unverified",
            "Kimi · auto + manual",
            "agy · auto + manual",
        ] {
            assert!(doc.to_string().contains(state), "{state}: {doc}");
        }
        assert!(
            !doc.to_string().contains("ZCode"),
            "ZCode must be ignored: {doc}"
        );
    }
    Ok(())
}

fn project_upgrade(f: &Fixture, case: &str, subdir: &str) -> io::Result<Output> {
    let driver = r#"
import json,os,pty,select,shutil,subprocess,sys,time
mo,home,path,case,subdir=sys.argv[1:]
root=os.path.join(home,'proj')
sub=os.path.join(root,subdir)
os.makedirs(os.path.join(root,'.agents/skills/demo'))
os.makedirs(sub)
def init(repo):
    for name in ['refs','objects']: os.makedirs(os.path.join(repo,'.git',name))
    open(os.path.join(repo,'.git/HEAD'),'w').write('ref: refs/heads/main\n')
init(root)
single=case=='single'
if single:
    os.mkdir(home+'/other')
    open(home+'/other/SKILL.md','w').write('---\nname: other\n---\n')
    os.symlink(home+'/other',root+'/.agents/skills/other')
open(root+'/skills-lock.json','w').write('{"version":3,"skills":{"demo":{"source":"owner/pack"},"other":{"source":"owner/pack"}}}')
open(os.path.join(root,'.agents/skills/demo/SKILL.md'),'w').write('---\nname: demo\n---\n')
m,s=pty.openpty()
import fcntl,termios
env=dict(HOME=home,PATH=path,TERM='xterm-256color',NO_COLOR='1')
cmd=['skill','upgrade','demo'] if single else ['pack','upgrade','owner/pack']
p=subprocess.Popen([mo,'--project-dir',sub,*cmd,'--scope','project','--manager','skills'],cwd=home,stdin=s,stdout=s,stderr=s,start_new_session=True,preexec_fn=lambda:fcntl.ioctl(0,termios.TIOCSCTTY,0),env=env)
os.close(s)
seen=False
buf=bytearray()
end=time.monotonic()+7
try:
    while time.monotonic()<end and p.poll() is None:
        if select.select([m],[],[],0.2)[0]:
            try: data=os.read(m,8192)
            except OSError: break
            if not data: break
            buf.extend(data)
        if not seen and (b'demo' if single else b'owner/pack') in buf:
            if case=='lost': os.rename(root+'/.git',root+'/.old')
            elif case=='replace':
                os.rename(root,root+'-old')
                shutil.copytree(root+'-old',root)
            elif case=='nested': init(sub)
            elif case=='collision':
                k='peer-'+os.path.basename(sub)
                lock=root+'/skills-lock.json'
                data=json.load(open(lock))
                data['skills'][k]={'source':'owner/pack'}
                data['skills'][k.upper()]={'source':'other/pack'}
                json.dump(data,open(lock,'w'))
            elif case=='link':
                os.rename(root+'/.agents/skills',home+'/away')
                os.symlink(home+'/away',root+'/.agents/skills')
            else: open(root+'/unrelated','w').write('local edit')
            seen=True
            os.write(m,b'\r')
    assert seen
    rc=p.wait(timeout=3)
finally:
    if p.poll() is None: p.kill();p.wait()
    os.close(m)
sys.stdout.buffer.write(buf)
sys.exit(rc)
"#;
    f.script(
        "npx",
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$HOME/npx.log\"\n",
    )?;
    let path = format!("{}:/usr/bin:/bin", f.0.join("bin").display());
    Command::new("python3")
        .args(["-c", driver, env!("CARGO_BIN_EXE_macops")])
        .arg(f.home())
        .args([&path, case, subdir])
        .output()
}

#[test]
fn project_upgrade_rechecks_selected_worktree_after_picker() -> io::Result<()> {
    for case in ["edit", "single", "lost", "replace", "nested"] {
        let f = Fixture::new()?;
        let out = project_upgrade(&f, case, "sub")?;
        let log = f.home().join("npx.log");
        if matches!(case, "edit" | "single") {
            assert_eq!(out.status.code(), Some(0), "{case}: {}", text(&out));
            let writes = fs::read_to_string(log)?;
            assert_eq!(writes.lines().count(), 1);
            let member = if case == "single" { "demo " } else { "" };
            assert!(
                writes.contains(&format!(
                    "-C {}/proj skills update {member}--project --source owner/pack",
                    f.home().display()
                )),
                "{writes}"
            );
        } else {
            assert_eq!(out.status.code(), Some(4), "{case}: {}", text(&out));
            assert!(!log.exists(), "{case}");
        }
    }
    Ok(())
}

#[test]
fn gh_upgrade_checks_member_paths_after_final_list() -> io::Result<()> {
    for (at, what) in [
        (0, "demo"),
        (1, "demo"),
        (3, "demo"),
        (3, "root"),
        (4, "demo"),
    ] {
        let f = Fixture::new()?;
        f.skill("demo")?;
        f.script("gh",&format!(r#"#!/bin/sh
set -eu
root="$HOME/.agents/skills"
case "$2" in
list)
    echo list >> "$HOME/lists"
    printf '[{{"skillName":"demo","sourceURL":"https://github.com/owner/pack","path":"%s/demo"}}]' "$root"
    if [ "$(wc -l < "$HOME/lists")" -eq {at} ]; then
        dir="$root/demo"
        if [ "{what}" = root ]; then dir="$root"; fi
        mv "$dir" "$HOME/away"
        ln -s "$HOME/away" "$dir"
    fi
    ;;
update) echo "$*" >> "$HOME/writes"; if [ {at} = 4 ]; then exit 0; fi; exit 23 ;;
*) exit 91 ;;
esac
"#))?;
        let out = f.mo(&[
            "skill",
            "upgrade",
            "demo",
            "--manager",
            "gh-skill",
            "--scope",
            "user",
        ])?;
        let log = f.home().join("writes");
        if at == 4 {
            assert_eq!(out.status.code(), Some(5), "{}", text(&out));
            assert_eq!(fs::read_to_string(log)?.lines().count(), 1);
            assert_eq!(
                fs::read_to_string(f.home().join("lists"))?.lines().count(),
                5
            );
            assert!(f.home().join("away").is_dir());
        } else if at == 0 {
            assert_eq!(out.status.code(), Some(23), "{}", text(&out));
            assert_eq!(
                fs::read_to_string(log)?,
                format!(
                    "skill update demo --dir {}/.agents/skills\n",
                    f.home().display()
                )
            );
        } else {
            assert_eq!(out.status.code(), Some(4), "{at} {what}: {}", text(&out));
            assert!(!log.exists());
            assert!(f.home().join("away").is_dir());
        }
    }
    Ok(())
}

#[test]
fn gh_install_proves_member_source_and_destination() -> io::Result<()> {
    for (mode, rc) in [
        ("exact", 0),
        ("missing", 5),
        ("peer", 5),
        ("duplicate", 5),
        ("other-dir", 5),
        ("link", 5),
    ] {
        let f = Fixture::new()?;
        let h = f.home();
        let source = h.join("src");
        for (dir, name) in [("unlike-name", "demo"), ("peer", "peer")] {
            let p = source.join("skills").join(dir);
            fs::create_dir_all(&p)?;
            fs::write(
                p.join("SKILL.md"),
                format!("---\nname: {name}\ndescription: test\n---\n"),
            )?;
        }
        f.skill("manual")?;
        let sk = h.join(".agents/skills");
        let manual =
            serde_json::json!({"skillName":"manual","sourceURL":"","path":sk.join("manual")});
        let origin = match mode {
            "missing" => PathBuf::new(),
            "peer" => source.join("skills/peer"),
            _ => source.join("skills/unlike-name"),
        };
        let p = if mode == "other-dir" { "other" } else { "demo" };
        let mut rows = vec![
            manual,
            serde_json::json!({"skillName":"demo","sourceURL":origin,"path":sk.join(p)}),
        ];
        if mode == "duplicate" {
            rows.push(
                serde_json::json!({"skillName":"demo","sourceURL":"","path":sk.join("demo")}),
            );
        }
        fs::write(h.join("after.json"), serde_json::to_vec(&rows)?)?;
        f.script("gh",&format!(r#"#!/bin/sh
set -eu
case "$2" in
list)
    if [ -f "$HOME/writes" ]; then echo read >> "$HOME/reads"; cat "$HOME/after.json"; else echo '[]'; fi ;;
install)
    if [ "$4" = --dir ]; then printf 'demo\tDesc\npeer\tOther\n'; exit 0; fi
    echo "$*" >> "$HOME/writes"
    if [ "{mode}" = link ]; then
        ln -s "$HOME/src/skills/unlike-name" "$HOME/.agents/skills/{p}"
    else
        mkdir -p "$HOME/.agents/skills/{p}"
        cp "$HOME/src/skills/unlike-name/SKILL.md" "$HOME/.agents/skills/{p}/SKILL.md"
    fi ;;
*) exit 91 ;;
esac
"#))?;
        let out = f.mo(&[
            "skill",
            "install",
            "demo",
            "--source",
            source.to_str().unwrap(),
            "--scope",
            "user",
            "--manager",
            "gh-skill",
        ])?;
        assert_eq!(out.status.code(), Some(rc), "{mode}: {}", text(&out));
        assert_eq!(fs::read_to_string(h.join("writes"))?.lines().count(), 1);
        assert_eq!(
            fs::read_to_string(h.join("reads"))?.lines().count(),
            if rc == 0 { 1 } else { 2 }
        );
        assert_eq!(text(&out).contains("Confirmed 1/1"), rc == 0);
        assert_eq!(
            fs::read_to_string(sk.join("manual/SKILL.md"))?,
            "---\nname: manual\n---\n"
        );
    }
    Ok(())
}

#[test]
fn targeted_changes_preserve_unreadable_unrelated_managed_skills() -> io::Result<()> {
    let f = Fixture::new()?;
    f.skill("demo")?;
    f.skill("other")?;
    f.script("npx", "#!/bin/sh\necho write >> \"$HOME/writes\"\n")?;
    let other = f.home().join(".agents/skills/other/SKILL.md");
    for source in ["owner/pack", "owner/another"] {
        f.lock(&serde_json::json!({"version":3,"skills":{"demo":{"source":"owner/pack"},"other":{"source":source}}}).to_string())?;
        for args in [
            &["skill", "upgrade", "demo", "--scope", "user", "--preview"][..],
            &[
                "skill",
                "upgrade",
                "demo",
                "--scope",
                "user",
                "--manager",
                "skills",
                "--preview",
            ],
            &[
                "skill",
                "uninstall",
                "demo",
                "--scope",
                "user",
                "--manager",
                "skills",
                "--preview",
            ],
        ] {
            fs::set_permissions(&other, fs::Permissions::from_mode(0o000))?;
            let run = f.mo(args);
            fs::set_permissions(&other, fs::Permissions::from_mode(0o600))?;
            let out = run?;
            assert_eq!(out.status.code(), Some(0), "{args:?}: {}", text(&out));
            assert!(text(&out).contains("demo"));
            assert!(!f.home().join("writes").exists());
        }
    }
    Ok(())
}

#[path = "common/property.rs"]
pub mod property;

// Exercise every transition while varying the number, spelling and location of its members.
fn skill_cases(
    name: &str,
    salt: u64,
    variants: usize,
    replay: impl Fn(usize, usize, usize) -> io::Result<()>,
) {
    let mut i = 0;
    let generate = |rng: &mut property::Rng| {
        let variant = i % variants;
        i += 1;
        (variant, (rng.range(6), rng.range(1000)))
    };
    property::check_prop(
        name,
        salt,
        12.max(2 * variants),
        generate,
        |&(variant, (n, key))| replay(variant, n, key).map_err(|e| e.to_string()),
    );
}

fn check_run(out: &Output, code: i32, evidence: bool) -> io::Result<()> {
    if out.status.code() != Some(code) || !evidence {
        return Err(io::Error::other(format!(
            "expected {code}, got {:?}: {}",
            out.status.code(),
            text(out)
        )));
    }
    Ok(())
}

#[test]
fn prop_shared_install_checks_the_exact_requested_destinations() {
    skill_cases("shared_install", 0x507, 6, |change, n, key| {
        let f = Fixture::new()?;
        let names: Vec<_> = (0..n + 2).map(|i| format!("tool-{key}-{i}")).collect();
        let mut lock = serde_json::json!({"version":3,"skills":{}});
        for name in &names {
            f.skill(name)?;
            lock["skills"][name] = serde_json::json!({"source":"owner/pack"});
        }
        let chosen = &names[key % names.len()];
        let alias = chosen.to_ascii_uppercase();
        let log = f.home().join("npx.log");
        let bad = format!("other-{key}");
        let outside = f.home().join("outside");
        fs::create_dir(&outside)?;
        fs::write(outside.join("SKILL.md"), "neighbor")?;
        symlink(&outside, f.home().join(".agents/skills").join(&bad))?;
        lock["skills"][&bad] = serde_json::json!({"source":"owner/pack"});
        f.lock(&lock.to_string())?;
        let base = ["pack", "install", "owner/pack", "--scope", "user"];
        let mut args = base.to_vec();
        for name in &names {
            args.extend(["--member", name]);
        }
        let duplicate = [&args[..], &["--member", &alias]].concat();
        let all = [&base[..], &["--all-members"]].concat();
        for invalid in [&duplicate, &all] {
            let out = f.mo(invalid)?;
            check_run(&out, 4, !log.exists())?;
        }
        let one = f.mo(&[
            "skill",
            "upgrade",
            chosen,
            "--scope",
            "user",
            "--manager",
            "skills",
            "--preview",
        ])?;
        check_run(&one, 0, !log.exists())?;
        match change {
            0 => {}
            1 => {
                lock["skills"].as_object_mut().unwrap().remove(chosen);
            }
            2 => lock["skills"][chosen]["source"] = "other/repo".into(),
            3 => lock["skills"][&alias] = serde_json::json!({"source":"other/repo"}),
            4 => lock["skills"] = serde_json::json!({}),
            _ => fs::remove_file(
                f.home()
                    .join(".agents/skills")
                    .join(chosen)
                    .join("SKILL.md"),
            )?,
        }
        f.script("npx",&format!("#!/bin/sh\necho \"$*\" >> \"$HOME/npx.log\"\nprintf '%s' '{lock}' > \"$HOME/.agents/.skill-lock.json\"\n"))?;
        let out = f.mo(&args)?;
        let calls = fs::read_to_string(log)?;
        let exact = calls.lines().count() == 1
            && calls
                .trim_end()
                .ends_with(&format!("--skill {}", names.join(" ")));
        let kept = fs::read_to_string(outside.join("SKILL.md"))? == "neighbor";
        check_run(
            &out,
            if change == 0 { 0 } else { 5 },
            exact && kept && text(&out).contains("readback unverified") == (change != 0),
        )
    });
}

#[test]
fn prop_competing_project_members_never_redirect_to_user() {
    skill_cases("skill_scope", 0x409, 5, |change, depth, key| {
        let f = Fixture::new()?;
        let name = format!("tool-{key}");
        let source = format!("owner/repo-{key}");
        let ssh = format!("git@github.com:{source}.git");
        let lock = serde_json::json!({"skills":{&name:{"source":ssh}}});
        f.skill(&name)?;
        f.lock(&lock.to_string())?;
        let root = f.home().join("repo");
        for part in [".git/refs", ".git/objects"] {
            fs::create_dir_all(root.join(part))?;
        }
        fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n")?;
        fs::write(root.join(".git/config"), format!("[diff \"中文{key}\"]\n"))?;
        let sub = root.join("sub/".repeat(depth));
        fs::create_dir_all(&sub)?;
        let dir = root.join(".agents/skills").join(&name);
        fs::create_dir_all(&dir)?;
        fs::write(dir.join("SKILL.md"), format!("---\nname: {name}\n---\n"))?;
        let path = root.join("skills-lock.json");
        match change {
            0 => fs::write(&path, lock.to_string())?,
            1 => fs::write(&path, "{")?,
            2 => fs::write(&path, serde_json::json!({"skills":{&name:{}}}).to_string())?,
            3 => fs::write(&path, r#"{"skills":{}}"#)?,
            _ => {}
        }
        let run = |args: &[&str]| f.command(args)?.current_dir(&sub).output();
        let show = run(&["skill", "show", &name, "--json"])?;
        check_run(&show, 3, show.stdout.is_empty())?;
        let expected = if change == 0 { 3 } else { 4 };
        let no_writes = || !f.home().join("npx.log").exists();
        for (kind, id) in [("skill", &name), ("pack", &source)] {
            let remove = run(&[kind, "uninstall", id, "--manager", "skills"])?;
            check_run(&remove, expected, no_writes())?;
        }
        if change == 1 {
            let partial = run(&["pack", "ls", "--json"])?;
            check_run(
                &partial,
                0,
                !partial.stderr.is_empty() && text(&partial).contains(&source),
            )?;
        }
        let listed = run(&["skill", "ls", "--scope", "user", "--json"])?;
        let rows: serde_json::Value = serde_json::from_slice(&listed.stdout)?;
        let scope = rows[0]["Scope"].as_str().unwrap_or("");
        let mgr = rows[0]["Channel"].as_str().unwrap_or("");
        check_run(
            &listed,
            0,
            rows.as_array().is_some_and(|v| v.len() == 1)
                && mgr == "skills"
                && Path::new(scope) == f.home().join(".agents/skills"),
        )?;
        let pack = run(&[
            "pack",
            "show",
            &source,
            "--scope",
            scope,
            "--manager",
            mgr,
            "--json",
        ])?;
        let packs: serde_json::Value = serde_json::from_slice(&pack.stdout)?;
        check_run(
            &pack,
            0,
            packs[0]["source"] == source && packs[0]["members"][0]["name"] == name && no_writes(),
        )?;
        if change == 0 {
            check_project_evidence(&f, &root, &name, run)?;
        }
        Ok(())
    });
}

fn check_project_evidence(
    f: &Fixture,
    root: &Path,
    name: &str,
    run: impl Fn(&[&str]) -> io::Result<Output>,
) -> io::Result<()> {
    let listed = run(&["skill", "ls", "--scope", "project", "--json"])?;
    let rows: serde_json::Value = serde_json::from_slice(&listed.stdout)?;
    let scope = rows[0]["Scope"].as_str().unwrap_or("");
    let channel = rows[0]["Channel"].as_str().unwrap_or("");
    check_run(
        &listed,
        0,
        Path::new(scope) == root.join(".agents/skills") && channel == "skills",
    )?;
    let detail = run(&[
        "skill",
        "show",
        name,
        "--scope",
        scope,
        "--manager",
        channel,
        "--json",
    ])?;
    let row: serde_json::Value = serde_json::from_slice(&detail.stdout)?;
    check_run(
        &detail,
        0,
        row["scope"] == scope && row["name"] == name && row["manager"] == channel,
    )?;
    let dir = root.join(".agents/skills").join(name);
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o000))?;
    let blocked = run(&["skill", "uninstall", name]);
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
    check_run(&blocked?, 4, !f.home().join("npx.log").exists())?;
    let miss = run(&["pack", "show", &format!("owner/missing-{name}"), "--json"])?;
    check_run(&miss, 4, miss.stdout.is_empty())?;
    let stale = root.join(".agents/skills").join(format!("missing-{name}"));
    symlink("missing", &stale)?;
    let config = f.home().join(".codex");
    fs::create_dir_all(&config)?;
    let manifest = dir.join("SKILL.md");
    fs::write(
        config.join("config.toml"),
        format!(
            "[[skills.config]]\npath='{}'\nenabled=false",
            manifest.display()
        ),
    )?;
    let show = run(&["skill", "show", name, "--scope", "project"])?;
    check_run(&show, 0, text(&show).contains("Codex · disabled in config"))?;
    let user = run(&["skill", "show", name, "--scope", "user"])?;
    check_run(&user, 0, text(&user).contains("Codex · not configured"))?;
    let pending = run(&["skill", "doctor", "--json"])?;
    check_run(
        &pending,
        0,
        text(&pending).contains(&stale.display().to_string()) && stale.is_symlink(),
    )?;
    f.script(
        "gh",
        &format!(
            r#"#!/bin/sh
if [ "$2" != list ]; then touch "$HOME/writes"; exit 71; fi
if [ -f "$4/{name}/SKILL.md" ]; then
    printf '[{{"skillName":"{name}","sourceURL":"owner/repo","path":"%s/{name}"}}]' "$4"
else echo '[]'; fi
"#
        ),
    )?;
    let upgrade = || run(&["skill", "upgrade", name, "--manager", "gh-skill"]);
    check_run(&upgrade()?, 3, !f.home().join("writes").exists())?;
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o000))?;
    let result = upgrade();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
    check_run(&result?, 4, !f.home().join("writes").exists())?;
    fs::write(
        root.join(".git/config"),
        format!("[include]\n path = extra-{name}\n"),
    )?;
    let partial = run(&["skill", "ls", "--json"])?;
    check_run(&partial, 0, !partial.stderr.is_empty())?;
    let doctor = run(&["skill", "doctor", "--fix"])?;
    check_run(
        &doctor,
        5,
        text(&doctor).contains("Unverified") && stale.is_symlink(),
    )?;
    Ok(())
}

#[test]
fn prop_gh_install_requires_unique_member_name_source_and_directory() {
    skill_cases("gh_install", 0x513, 6, |change, n, key| {
        let f = Fixture::new()?;
        let h = f.home();
        let root = h.join(".agents/skills");
        let names: Vec<_> = (0..n + 2).map(|i| format!("tool-{key}-{i}")).collect();
        let mut rows = vec![];
        let mut catalog = String::new();
        for name in &names {
            f.skill(name)?;
            catalog.push_str(name);
            catalog.push_str("\tdesc\n");
            rows.push(serde_json::json!({"skillName":name,"sourceURL":format!("https://github.com/owner/pack/tree/main/skills/{name}"),"path":root.join(name)}));
        }
        let i = key % names.len();
        let peer = &names[(i + 1) % names.len()];
        f.skill("manual")?;
        let mut manual =
            serde_json::json!({"skillName":"manual","sourceURL":"","path":root.join("manual")});
        match change {
            0 => {}
            1 => rows[i]["sourceURL"] = "".into(),
            2 => {
                rows[i]["sourceURL"] =
                    format!("https://github.com/owner/pack/tree/main/skills/{peer}").into();
            }
            3 => rows[i]["path"] = root.join(peer).to_string_lossy().into_owned().into(),
            4 => manual["skillName"] = names[i].clone().into(),
            _ => manual["path"] = rows[i]["path"].clone(),
        }
        rows.insert(key % (rows.len() + 1), manual);
        fs::write(h.join("catalog"), catalog)?;
        fs::write(h.join("installed"), serde_json::to_vec(&rows)?)?;
        f.script("gh",r#"#!/bin/sh
set -eu
case "$2" in
  install) if [ "$4" = --dir ]; then cat "$HOME/catalog"; else echo "$*" >> "$HOME/writes"; fi ;;
  list) if [ -e "$HOME/writes" ]; then echo list >> "$HOME/reads"; cat "$HOME/installed"; else echo list >> "$HOME/before"; echo '[]'; fi ;;
  *) exit 91 ;;
esac
"#)?;
        let args = [
            "pack",
            "install",
            "owner/pack",
            "--scope",
            "user",
            "--manager",
            "gh-skill",
            "--all-members",
        ];
        let preview = if key % 2 == 0 { "--json" } else { "--preview" };
        let preview = f.mo(&[&args[..], &[preview]].concat())?;
        check_run(
            &preview,
            0,
            !h.join("before").exists()
                && !h.join("writes").exists()
                && text(&preview).contains("--all"),
        )?;
        let out = f.mo(&args)?;
        let writes = fs::read_to_string(h.join("writes"))?;
        let reads = fs::read_to_string(h.join("reads"))?;
        let exact = writes == format!("skill install owner/pack --all --dir {}\n", root.display());
        let complete = text(&out).contains(&format!("Confirmed {0}/{0}", names.len()));
        check_run(
            &out,
            if change == 0 { 0 } else { 5 },
            exact
                && complete == (change == 0)
                && fs::read_to_string(h.join("before"))? == "list\n"
                && reads.lines().count() == if change == 0 { 1 } else { 2 },
        )
    });
}

#[test]
fn prop_project_upgrade_preserves_the_selected_worktree_and_write_set() {
    skill_cases("project_handoff", 0x509, 7, |change, depth, key| {
        let f = Fixture::new()?;
        let case = [
            "edit",
            "single",
            "lost",
            "nested",
            "replace",
            "collision",
            "link",
        ][change];
        let subdir = format!("{}sub-{key}", "nested/".repeat(depth));
        let out = project_upgrade(&f, case, &subdir)?;
        let log = f.home().join("npx.log");
        if change >= 2 {
            return check_run(&out, 4, !log.exists());
        }
        let calls = fs::read_to_string(log)?;
        let member = if change == 1 { "demo " } else { "" };
        let exact = format!(
            "-C {}/proj skills update {member}--project --source owner/pack\n",
            f.home().display()
        );
        check_run(
            &out,
            0,
            calls.ends_with(&exact) && calls.lines().count() == 1,
        )
    });
}

#[test]
fn prop_gh_upgrade_rechecks_paths_after_the_last_query_and_never_replays() {
    skill_cases("gh_upgrade", 0x512, 8, |change, n, key| {
        let f = Fixture::new()?;
        let h = f.home();
        let root = h.join(".agents/skills");
        let names: Vec<_> = (0..n + 2).map(|i| format!("member-{key}-{i}")).collect();
        let target = &names[key % names.len()];
        let mut rows = vec![];
        for name in &names {
            f.skill(name)?;
            rows.push(serde_json::json!({"skillName":name,"sourceURL":"owner/pack","version":"v1","path":root.join(name)}));
        }
        fs::write(h.join("rows"), serde_json::to_vec(&rows)?)?;
        let at = [0, 3, 3, 4, 4, 0, 0, 0][change];
        let moved = if matches!(change, 2 | 4) {
            root.clone()
        } else {
            root.join(target)
        };
        let write = match change {
            5 => format!("echo changed >> \"$HOME/.agents/skills/{target}/SKILL.md\""),
            6 => format!("chmod 000 \"$HOME/.agents/skills/{target}/SKILL.md\""),
            7 => {
                let other = format!("other-{key}");
                f.skill(&other)?;
                let row = &mut rows[key % names.len()];
                row["skillName"] = other.as_str().into();
                row["path"] = serde_json::json!(root.join(&other));
                fs::write(h.join("swapped"), serde_json::to_vec(&rows)?)?;
                "mv \"$HOME/swapped\" \"$HOME/rows\"".into()
            }
            _ => String::new(),
        };
        f.script(
            "gh",
            &format!(
                r#"#!/bin/sh
set -eu
case "$2" in
  list)
    echo list >> "$HOME/lists"
    cat "$HOME/rows"
    if [ "$(wc -l < "$HOME/lists")" -eq {at} ]; then
      dir="{}"
      mv "$dir" "$HOME/away"
      ln -s "$HOME/away" "$dir"
    fi ;;
  update) echo "$*" >> "$HOME/writes"
    {write} ;;
  *) exit 91 ;;
esac
"#,
                moved.display()
            ),
        )?;
        let out = f.mo(&[
            "pack",
            "upgrade",
            "owner/pack",
            "--manager",
            "gh-skill",
            "--scope",
            "user",
        ])?;
        let log = h.join("writes");
        if at == 3 {
            return check_run(&out, 4, !log.exists() && moved.is_symlink());
        }
        let calls = fs::read_to_string(log)?;
        let same = calls
            == format!(
                "skill update {} --dir {}\n",
                names.join(" "),
                root.display()
            );
        if change >= 6 {
            return check_run(&out, 5, same && text(&out).contains("readback unverified"));
        }
        if at == 4 {
            return check_run(
                &out,
                5,
                same && moved.is_symlink()
                    && fs::read_to_string(h.join("lists"))?.lines().count() == 5,
            );
        }
        check_run(
            &out,
            0,
            same && text(&out).contains("· no change observed ·") == (change == 0)
                && text(&out).contains("· change observed ·") == (change != 0),
        )
    });
}

fn check_doctor_preview(
    f: &Fixture,
    root: &Path,
    kept: &Path,
    stale: &[PathBuf],
    restricted: bool,
) -> io::Result<()> {
    let intact = || kept.is_symlink() && stale.iter().all(|p| p.is_symlink());
    let preview = f.mo(&["skill", "doctor", "--fix", "--json"])?;
    let doc: serde_json::Value = serde_json::from_slice(&preview.stdout)?;
    check_run(
        &preview,
        0,
        doc["preview"] == true
            && doc["removable"]
                .as_array()
                .is_some_and(|v| v.len() == stale.len() + 1)
            && intact(),
    )?;
    if restricted {
        let xdg = f.home().join(format!("system-{}", stale.len()));
        fs::create_dir_all(xdg.join("chezmoi"))?;
        fs::write(xdg.join("chezmoi/chezmoi.toml"), "")?;
        let blocked = f
            .command(&["skill", "doctor", "--fix"])?
            .env("XDG_CONFIG_DIRS", &xdg)
            .output()?;
        check_run(&blocked, 4, intact())?;
        let share = f.home().join(".local/share");
        fs::create_dir_all(&share)?;
        fs::set_permissions(&share, fs::Permissions::from_mode(0o000))?;
        let blocked = f.mo(&["skill", "doctor", "--fix"]);
        fs::set_permissions(&share, fs::Permissions::from_mode(0o700))?;
        check_run(&blocked?, 4, intact())?;
        fs::set_permissions(root, fs::Permissions::from_mode(0o400))?;
        let unreadable = f.mo(&["skill", "doctor", "--fix"]);
        fs::set_permissions(root, fs::Permissions::from_mode(0o700))?;
        check_run(&unreadable?, 5, intact())?;
    }
    Ok(())
}

#[test]
fn prop_doctor_requires_verified_scope_and_unmanaged_dangling_links() {
    skill_cases("doctor_evidence", 0x519, 4, |change, n, key| {
        let f = Fixture::new()?;
        let home = f.home();
        let root = home.join(".agents/skills");
        let private = home.join([".claude/skills", ".continue/skills"][key % 2]);
        fs::create_dir_all(&private)?;
        let other_host = private.join(format!("private-{key}"));
        symlink("missing", &other_host)?;
        fs::create_dir_all(&root)?;
        let kept = root.join(format!("Managed-{key}"));
        let valid = root.join(format!("valid-{key}"));
        symlink("missing", &kept)?;
        symlink(&home, &valid)?;
        let mut stale = Vec::new();
        for i in 0..=n {
            let p = root.join(format!("stale-{i}"));
            symlink(format!("missing-{i}"), &p)?;
            stale.push(p);
        }
        check_doctor_preview(&f, &root, &kept, &stale, change == 2)?;
        let project = home.join(format!("not-repo-{key}"));
        if key % 2 == 0 {
            fs::create_dir(&project)?;
        }
        let bad = f.mo(&[
            "--project-dir",
            project.to_str().unwrap(),
            "skill",
            "doctor",
            "--fix",
        ])?;
        check_run(
            &bad,
            5,
            !text(&bad).contains("No dangling")
                && kept.is_symlink()
                && stale.iter().all(|p| p.is_symlink()),
        )?;
        let src = home.join("cz-src");
        fs::create_dir(&src)?;
        let alias = root.join(format!("managed-{key}"));
        let listed = if change == 0 && alias.is_symlink() {
            &alias
        } else {
            &kept
        };
        match change {
            0 | 1 => f.script(
                "chezmoi",
                &format!(
                    r#"#!/bin/sh
case "$*" in
  *source-path*) printf '%s\n' '{}' ;;
  *target-path*) printf '%s\n' '{}' ;;
  *managed*) printf '%s\0' '{}' ;;
esac
"#,
                    src.display(),
                    home.display(),
                    listed.display()
                ),
            )?,
            2 => f.script("chezmoi", "#!/bin/sh\nexit 22\n")?,
            _ => fs::create_dir_all(home.join(".config/chezmoi"))?,
        }
        let out = f.mo(&["skill", "doctor", "--fix"])?;
        let clean = change < 2;
        check_run(
            &out,
            if clean { 0 } else { 4 },
            kept.is_symlink()
                && other_host.is_symlink()
                && valid.is_symlink()
                && stale.iter().all(|p| p.is_symlink() != clean),
        )?;
        if clean {
            let parent = home.join(format!("access-{key}"));
            fs::create_dir_all(parent.join("target"))?;
            let link = root.join(format!("inaccessible-{n}"));
            symlink(parent.join("target"), &link)?;
            fs::set_permissions(&parent, fs::Permissions::from_mode(0o000))?;
            let blocked = f.mo(&["skill", "doctor", "--fix"]);
            fs::set_permissions(&parent, fs::Permissions::from_mode(0o700))?;
            check_run(&blocked?, 5, link.is_symlink() && link.is_dir())?;
        }
        Ok(())
    });
}

#[test]
fn prop_host_fields_and_absence_remain_distinct_from_enabled() {
    skill_cases("skill_configuration", 0x419, 4, |bad, n, key| {
        let f = Fixture::new()?;
        let home = f.home();
        let name = format!("demo-{key}");
        f.skill(&name)?;
        for dir in [".codex", ".grok", ".zcode/cli", ".claude"] {
            fs::create_dir_all(home.join(dir))?;
        }
        let boolean = if bad == 0 {
            format!("'{key}'")
        } else {
            "false".into()
        };
        fs::write(
            home.join(".codex/config.toml"),
            format!("[[skills.config]]\nname='{name}'\nenabled={boolean}"),
        )?;
        let mut disabled = vec![format!("'{name}'"); n + 1];
        if bad == 1 {
            disabled.insert(key % (n + 1), key.to_string());
        }
        fs::write(
            home.join(".grok/config.toml"),
            format!("[skills]\ndisabled=[{}]", disabled.join(",")),
        )?;
        let mf = home.join(".agents/skills").join(&name).join("SKILL.md");
        let setting = if bad == 2 {
            serde_json::json!([key])
        } else {
            false.into()
        };
        fs::write(
            home.join(".zcode/cli/config.json"),
            serde_json::json!({"skills":{mf.to_string_lossy():{"enable":setting}}}).to_string(),
        )?;
        let list = f.mo(&["skill", "ls", "--scope", "user", "--json"])?;
        let rows: serde_json::Value = serde_json::from_slice(&list.stdout)?;
        check_run(&list, 0, rows[0]["Channel"] == "disk")?;
        let out = f.mo(&[
            "skill",
            "show",
            &name,
            "--manager",
            "disk",
            "--scope",
            "user",
            "--json",
        ])?;
        let doc: serde_json::Value = serde_json::from_slice(&out.stdout)?;
        let states = doc["hosts"].to_string();
        let ok = ["Codex · TOML unverified", "Grok · TOML unverified"]
            .iter()
            .enumerate()
            .all(|(i, msg)| states.contains(msg) == (bad == i))
            && !states.contains("ZCode")
            && !states.contains(".zcode");
        fs::remove_file(home.join(".codex/config.toml"))?;
        let absent = f.mo(&["skill", "show", &name, "--json"])?;
        let plain: serde_json::Value = serde_json::from_slice(&absent.stdout)?;
        let without_setting = plain["hosts"].to_string();
        check_run(
            &absent,
            0,
            without_setting.contains("Codex · not configured")
                && !without_setting.contains("Codex · enabled in config"),
        )?;
        check_run(
            &out,
            0,
            ok && states.contains("Kimi · auto + manual")
                && doc.get("claude").is_none()
                && doc["hosts"].as_array().is_some_and(|h| h.len() == 5)
                && !states.contains("enabled in config"),
        )
    });
}

#[test]
fn prop_removal_proves_both_the_directory_and_the_lock_are_gone() {
    use std::fmt::Write as _;
    skill_cases("skill_removal", 0x207, 4, |change, n, key| {
        let f = Fixture::new()?;
        let names: Vec<_> = (0..=n).map(|i| format!("member-{key}-{i}")).collect();
        let target = &names[key % names.len()];
        let mut lock = serde_json::json!({"skills":{}});
        for name in &names {
            f.skill(name)?;
            lock["skills"][name] = serde_json::json!({"source":"owner/pack"});
        }
        f.lock(&lock.to_string())?;
        let mut after = serde_json::json!({"skills":{}});
        if change == 1 {
            after["skills"][target.to_ascii_uppercase()] =
                serde_json::json!({"source":"owner/pack"});
        }
        let mut script = String::from("#!/bin/sh\nset -eu\necho \"$*\" >> \"$HOME/writes\"\n");
        for name in &names {
            if name != target || change < 2 {
                writeln!(script, "rm -r \"$HOME/.agents/skills/{name}\"").unwrap();
            }
        }
        writeln!(
            script,
            "printf '%s' '{after}' > \"$HOME/.agents/.skill-lock.json\""
        )
        .unwrap();
        if change == 3 {
            script.push_str("chmod 000 \"$HOME/.agents/skills\"\n");
        }
        f.script("npx", &script)?;
        let result = f.mo(&[
            "pack",
            "uninstall",
            "owner/pack",
            "--scope",
            "user",
            "--manager",
            "skills",
        ]);
        let root = f.home().join(".agents/skills");
        if change == 3 {
            fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
        }
        let out = result?;
        let calls = fs::read_to_string(f.home().join("writes"))?;
        let expected = format!("skills remove {} --agent codex --global\n", names.join(" "));
        check_run(
            &out,
            [0, 5, 1, 5][change],
            calls.ends_with(&expected)
                && calls.lines().count() == 1
                && root.join(target).exists() == (change >= 2)
                && text(&out).contains("All removed") == (change == 0),
        )
    });
}

#[test]
fn s1_unverified_include_project_blocks_implicit_install_while_explicit_user_succeeds()
-> io::Result<()> {
    let f = Fixture::new()?;
    let repo = f.0.join("include-repo");
    fs::create_dir_all(repo.join(".git/objects"))?;
    fs::create_dir_all(repo.join(".git/refs"))?;
    fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n")?;
    fs::write(
        repo.join(".git/config"),
        "[core]\n\tbare = false\n[include]\n\tpath = extra.cfg\n",
    )?;
    // Implicit scope preview inside a repo with `[include]` must stop with exit 4 (never infer `--global`).
    let implicit = f
        .command(&["pack", "install", "owner/pack", "--preview"])?
        .current_dir(&repo)
        .output()?;
    assert_eq!(implicit.status.code(), Some(4), "{}", text(&implicit));
    assert!(!text(&implicit).contains("--global"), "{}", text(&implicit));
    assert!(!f.home().join("npx.log").exists());

    // Non-TTY execution missing explicit scope or members exits 1 with zero writes.
    let no_scope = f
        .command(&["pack", "install", "owner/pack", "--member", "demo"])?
        .current_dir(&repo)
        .output()?;
    assert_eq!(no_scope.status.code(), Some(1), "{}", text(&no_scope));
    assert!(!f.home().join("npx.log").exists());

    // Explicit `--scope user` still succeeds inside the `[include]` repo.
    let explicit = f
        .command(&[
            "pack",
            "install",
            "owner/pack",
            "--scope",
            "user",
            "--member",
            "demo",
        ])?
        .current_dir(&repo)
        .output()?;
    assert_eq!(explicit.status.code(), Some(0), "{}", text(&explicit));
    assert!(
        text(&explicit).contains("· change observed ·"),
        "{}",
        text(&explicit)
    );

    // gh project multi-member subset is rejected with zero writes.
    let valid_repo = f.0.join("valid-repo");
    fs::create_dir_all(&valid_repo)?;
    let init = Command::new("/usr/bin/git")
        .args(["init", "--quiet"])
        .env_clear()
        .env("HOME", f.home())
        .current_dir(&valid_repo)
        .output()?;
    assert!(init.status.success(), "{}", text(&init));
    f.script(
        "gh",
        "#!/bin/sh\nif [ \"$2\" = install ] && [ \"$4\" = --dir ]; then printf 'alpha\\tdesc\\nbeta\\tdesc\\n'; exit 0; fi\necho \"$*\" >> \"$HOME/gh.log\"\n",
    )?;
    let subset = f
        .command(&[
            "pack",
            "install",
            "owner/pack",
            "--manager",
            "gh-skill",
            "--scope",
            "project",
            "--member",
            "alpha",
            "--member",
            "beta",
        ])?
        .current_dir(&valid_repo)
        .output()?;
    assert!(!subset.status.success(), "{}", text(&subset));
    assert!(!f.home().join("gh.log").exists());
    Ok(())
}

#[test]
fn s1_fixed_root_confirmed_missing_and_all_members_read_once() -> io::Result<()> {
    let f = Fixture::new()?;
    // Fixed user root requesting alpha & beta when only beta is installed -> confirmed missing, 5, NO retry.
    f.script(
        "npx",
        r#"#!/bin/sh
set -eu
mkdir -p "$HOME/.agents/skills/beta"
printf '%s\n' '---' 'name: beta' '---' > "$HOME/.agents/skills/beta/SKILL.md"
printf '%s' '{"version":3,"skills":{"beta":{"source":"owner/pack"}}}' > "$HOME/.agents/.skill-lock.json"
"#,
    )?;
    let missing = f.mo(&[
        "pack",
        "install",
        "owner/pack",
        "--scope",
        "user",
        "--member",
        "alpha",
        "--member",
        "beta",
    ])?;
    assert_eq!(missing.status.code(), Some(5), "{}", text(&missing));
    assert!(text(&missing).contains("alpha"), "{}", text(&missing));
    assert!(
        !text(&missing).contains("Retrying read-only query"),
        "confirmed missing member must not retry:\n{}",
        text(&missing)
    );

    // Fixed user root `--all-members` with zero same-source records -> 5, no retry.
    f.script(
        "npx",
        r#"#!/bin/sh
set -eu
rm -rf "$HOME/.agents/skills/beta"
printf '{"version":3,"skills":{}}' > "$HOME/.agents/.skill-lock.json"
"#,
    )?;
    let empty_all = f.mo(&[
        "pack",
        "install",
        "owner/pack",
        "--scope",
        "user",
        "--all-members",
    ])?;
    assert_eq!(empty_all.status.code(), Some(5), "{}", text(&empty_all));
    assert!(
        !text(&empty_all).contains("Retrying read-only query"),
        "{}",
        text(&empty_all)
    );
    Ok(())
}

#[test]
fn s1_gh_install_conflict_retries_once_while_absent_reads_once() -> io::Result<()> {
    let f = Fixture::new()?;
    let root = f.home().join(".agents/skills");
    for (mode, expect_code, expect_reads) in [
        ("recover", 0, 2usize),
        ("conflict", 5, 2),
        ("absent", 5, 1),
        ("native23", 23, 1),
    ] {
        let _ = fs::remove_file(f.home().join("gh_reads"));
        let _ = fs::remove_dir_all(root.join("alpha"));
        f.skill("alpha")?;
        f.script(
            "gh",
            &format!(
                r#"#!/bin/sh
set -eu
case "$2" in
  install)
    if [ "$4" = --dir ]; then printf 'alpha\tdesc\n'; exit 0; fi
    if [ "{mode}" = native23 ]; then exit 23; fi
    ;;
  list)
    echo r >> "$HOME/gh_reads"
    n=$(wc -l < "$HOME/gh_reads")
    if [ "$n" -eq 1 ]; then printf '[]'; exit 0; fi
    case "{mode}" in
      absent|native23) printf '[]' ;;
      conflict) printf '[{{"skillName":"alpha","sourceURL":"https://github.com/other/repo","path":"%s/alpha"}}]' "$HOME/.agents/skills" ;;
      recover)
        if [ "$n" -eq 2 ]; then
          printf '[{{"skillName":"alpha","sourceURL":"https://github.com/other/repo","path":"%s/alpha"}}]' "$HOME/.agents/skills"
        else
          printf '[{{"skillName":"alpha","sourceURL":"https://github.com/owner/pack","path":"%s/alpha"}}]' "$HOME/.agents/skills"
        fi
        ;;
    esac
    ;;
esac
"#
            ),
        )?;
        let out = f.mo(&[
            "skill",
            "install",
            "alpha",
            "--source",
            "owner/pack",
            "--manager",
            "gh-skill",
            "--scope",
            "user",
        ])?;
        assert_eq!(
            out.status.code(),
            Some(expect_code),
            "mode={mode}: {}",
            text(&out)
        );
        // Subtract 1 pre-write `observed_gh` read.
        let total_reads = fs::read_to_string(f.home().join("gh_reads"))?
            .lines()
            .count();
        assert_eq!(
            total_reads - 1,
            expect_reads,
            "mode={mode}: total_reads={total_reads}\n{}",
            text(&out)
        );
    }
    Ok(())
}

#[test]
fn s1_native_scope_choice_in_pty_never_merges_roots_and_reports_per_root_observations()
-> io::Result<()> {
    let f = Fixture::new()?;
    let repo = f.0.join("repo");
    fs::create_dir_all(repo.join(".agents/skills/beta"))?;
    fs::write(
        repo.join(".agents/skills/beta/SKILL.md"),
        "---\nname: beta\n---\n",
    )?;
    fs::write(
        repo.join("skills-lock.json"),
        r#"{"version":1,"skills":{"beta":{"source":"owner/pack"}}}"#,
    )?;
    let init = Command::new("/usr/bin/git")
        .args(["init", "--quiet"])
        .env_clear()
        .env("HOME", f.home())
        .current_dir(&repo)
        .output()?;
    assert!(init.status.success(), "{}", text(&init));

    // User root already has alpha; project root has beta.
    f.skill("alpha")?;
    f.lock(r#"{"version":3,"skills":{"alpha":{"source":"owner/pack"}}}"#)?;
    f.script("npx", "#!/bin/sh\necho \"$*\" >> \"$HOME/npx.log\"\n")?;

    let py = r#"
import fcntl, os, pty, select, subprocess, sys, termios, time
mo, home, path, cwd, *args = sys.argv[1:]
m, s = pty.openpty()
env = {"HOME": home, "PATH": path, "TERM": "xterm-256color", "NO_COLOR": "1"}
p = subprocess.Popen(
    [mo, *args], cwd=cwd, stdin=s, stdout=s, stderr=s,
    start_new_session=True, preexec_fn=lambda: fcntl.ioctl(0, termios.TIOCSCTTY, 0), env=env,
)
os.close(s)
buf = bytearray()
end = time.monotonic() + 8
while time.monotonic() < end:
    if select.select([m], [], [], 0.1)[0]:
        try:
            c = os.read(m, 8192)
            if not c: break
            buf.extend(c)
        except OSError:
            break
    elif p.poll() is not None:
        break
rc = p.wait(timeout=2)
os.close(m)
sys.stdout.buffer.write(buf)
sys.exit(rc)
"#;
    let path_env = format!("{}:/usr/bin:/bin", f.0.join("bin").display());

    // 1. Native scope choice + explicit members (alpha, beta): MUST NOT pass --global, MUST NOT merge roots, exits 5!
    let explicit = Command::new("python3")
        .args([
            "-B",
            "-c",
            py,
            env!("CARGO_BIN_EXE_macops"),
            f.home().to_str().unwrap(),
            &path_env,
            repo.to_str().unwrap(),
            "pack",
            "install",
            "owner/pack",
            "--member",
            "alpha",
            "--member",
            "beta",
        ])
        .output()?;
    assert_eq!(explicit.status.code(), Some(5), "{}", text(&explicit));
    let log = fs::read_to_string(f.home().join("npx.log"))?;
    assert!(
        !log.contains("--global"),
        "project default must omit --global: {log}"
    );
    assert!(
        text(&explicit).contains("alpha") && text(&explicit).contains("beta"),
        "must report per-root observations:\n{}",
        text(&explicit)
    );

    // 2. Native scope choice + native member choice: exits 0 reporting per-root observations even with zero changes.
    let native_both = Command::new("python3")
        .args([
            "-B",
            "-c",
            py,
            env!("CARGO_BIN_EXE_macops"),
            f.home().to_str().unwrap(),
            &path_env,
            repo.to_str().unwrap(),
            "pack",
            "install",
            "owner/pack",
        ])
        .output()?;
    assert_eq!(native_both.status.code(), Some(0), "{}", text(&native_both));
    assert!(
        text(&native_both).contains("alpha") && text(&native_both).contains("beta"),
        "{}",
        text(&native_both)
    );
    Ok(())
}

#[test]
fn s2_gh_custom_dir_and_vercel_symlink_escape_exit_4() -> io::Result<()> {
    let f = Fixture::new()?;
    let root = f.home().join(".agents/skills");
    // 1. gh skill named `demo` lives in `<root>/custom-dir` (directory name != skillName).
    let custom = root.join("custom-dir");
    fs::create_dir_all(&custom)?;
    fs::write(custom.join("SKILL.md"), "---\nname: demo\n---\n")?;
    f.script(
        "gh",
        &format!(
            r#"#!/bin/sh
set -eu
case "$2" in
  list) printf '[{{"skillName":"demo","sourceURL":"https://github.com/owner/pack","path":"{}"}}]' ;;
  update) echo "$*" >> "$HOME/gh.log"; printf 'updated\n' >> "{}/SKILL.md" ;;
  *) exit 91 ;;
esac
"#,
            custom.display(),
            custom.display(),
        ),
    )?;
    let up_ok = f.mo(&[
        "skill",
        "upgrade",
        "demo",
        "--manager",
        "gh-skill",
        "--scope",
        "user",
    ])?;
    assert_eq!(up_ok.status.code(), Some(0), "{}", text(&up_ok));
    assert!(
        text(&up_ok).contains("· change observed ·"),
        "{}",
        text(&up_ok)
    );

    // Replace `<root>/custom-dir` with a symlink escape -> MUST exit 4 with zero new gh writes.
    let outside = f.0.join("outside-gh");
    fs::create_dir_all(&outside)?;
    fs::write(outside.join("SKILL.md"), "---\nname: demo\n---\n")?;
    fs::remove_dir_all(&custom)?;
    symlink(&outside, &custom)?;
    let before_log = fs::read_to_string(f.home().join("gh.log"))?;
    let up_esc = f.mo(&[
        "skill",
        "upgrade",
        "demo",
        "--manager",
        "gh-skill",
        "--scope",
        "user",
    ])?;
    assert_eq!(up_esc.status.code(), Some(4), "{}", text(&up_esc));
    assert_eq!(fs::read_to_string(f.home().join("gh.log"))?, before_log);

    // 2. Vercel symlink escape on uninstall MUST exit 4 (not 1) with zero writes.
    let f2 = Fixture::new()?;
    let out2 = f2.0.join("outside-vercel");
    fs::create_dir_all(&out2)?;
    fs::write(out2.join("SKILL.md"), "---\nname: demo\n---\n")?;
    symlink(&out2, f2.home().join(".agents/skills/demo"))?;
    f2.lock(r#"{"version":3,"skills":{"demo":{"source":"owner/pack"}}}"#)?;
    let rm_esc = f2.mo(&["skill", "uninstall", "demo", "--scope", "user"])?;
    assert_eq!(rm_esc.status.code(), Some(4), "{}", text(&rm_esc));
    assert!(!f2.home().join("npx.log").exists());
    Ok(())
}

#[test]
fn s2_uninstall_still_present_reads_once_and_unobservable_root_retries_once() -> io::Result<()> {
    // 1. Two skills in user root: alpha removed, beta still present -> exit 1, NO retry!
    let f = Fixture::new()?;
    f.skill("alpha")?;
    f.skill("beta")?;
    f.lock(r#"{"version":3,"skills":{"alpha":{"source":"owner/pack"},"beta":{"source":"owner/pack"}}}"#)?;
    f.script(
        "npx",
        r#"#!/bin/sh
set -eu
rm -rf "$HOME/.agents/skills/alpha"
printf '{"version":3,"skills":{"beta":{"source":"owner/pack"}}}' > "$HOME/.agents/.skill-lock.json"
"#,
    )?;
    let partial = f.mo(&["pack", "uninstall", "owner/pack", "--scope", "user"])?;
    assert_eq!(partial.status.code(), Some(1), "{}", text(&partial));
    assert!(
        text(&partial).contains("Still present · beta"),
        "{}",
        text(&partial)
    );
    assert!(
        !text(&partial).contains("Retrying read-only query"),
        "confirmed still-present must read once without retrying:\n{}",
        text(&partial)
    );

    // 2. Original root becomes unreadable while a sibling project root is empty -> exit 5, 2 reads!
    let f2 = Fixture::new()?;
    f2.skill("alpha")?;
    f2.lock(r#"{"version":3,"skills":{"alpha":{"source":"owner/pack"}}}"#)?;
    f2.script(
        "npx",
        r#"#!/bin/sh
set -eu
rm -rf "$HOME/.agents/skills/alpha"
printf '{"version":3,"skills":{}}' > "$HOME/.agents/.skill-lock.json"
chmod 000 "$HOME/.agents/skills"
"#,
    )?;
    let root2 = f2.home().join(".agents/skills");
    let unobs = f2.mo(&["skill", "uninstall", "alpha", "--scope", "user"]);
    let _ = fs::set_permissions(&root2, fs::Permissions::from_mode(0o700));
    let unobs = unobs?;
    assert_eq!(unobs.status.code(), Some(5), "{}", text(&unobs));
    assert!(
        text(&unobs).contains("Retrying read-only query"),
        "unobservable original root must retry once:\n{}",
        text(&unobs)
    );

    // 3. Native exit 23 is preserved even when skills remain.
    let f3 = Fixture::new()?;
    f3.skill("alpha")?;
    f3.lock(r#"{"version":3,"skills":{"alpha":{"source":"owner/pack"}}}"#)?;
    f3.script("npx", "#!/bin/sh\nexit 23\n")?;
    let fail23 = f3.mo(&["skill", "uninstall", "alpha", "--scope", "user"])?;
    assert_eq!(fail23.status.code(), Some(23), "{}", text(&fail23));
    Ok(())
}

#[test]
fn s2_doctor_preserves_chezmoi_diagnostics_across_json_and_tsv() -> io::Result<()> {
    let f = Fixture::new()?;
    symlink(f.0.join("missing"), f.home().join(".agents/skills/stale"))?;
    f.script(
        "chezmoi",
        "#!/bin/sh\necho 'chezmoi unavailable' >&2\nexit 17\n",
    )?;
    for args in [
        &["skill", "doctor", "--json"][..],
        &["skill", "doctor", "--format", "tsv"],
    ] {
        let out = f.mo(args)?;
        assert_eq!(out.status.code(), Some(0), "{args:?}: {}", text(&out));
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains("chezmoi"),
            "{args:?} must preserve chezmoi diagnostic on stderr:\nstdout={}\nstderr={err}",
            String::from_utf8_lossy(&out.stdout)
        );
    }
    Ok(())
}

fn run_s5_gh_skill_upgrade_case() -> io::Result<()> {
    let f = Fixture::new()?;
    f.skill("demo")?;
    let p = f.home().join(".agents/skills/demo");
    fs::write(
        f.home().join("gh_v1.json"),
        format!(
            r#"[{{"skillName":"demo","sourceURL":"https://github.com/owner/pack","version":"v1","path":"{}"}}]"#,
            p.display()
        ),
    )?;
    fs::write(
        f.home().join("gh_v2.json"),
        format!(
            r#"[{{"skillName":"demo","sourceURL":"https://github.com/owner/pack","version":"v2","path":"{}"}}]"#,
            p.display()
        ),
    )?;
    fs::write(
        f.home().join("gh.json"),
        fs::read(f.home().join("gh_v1.json"))?,
    )?;
    f.script(
        "gh",
        r#"#!/bin/sh
case "$2" in
  list) cat "$HOME/gh.json" ;;
  update)
    if [ "${GH_BUMP:-0}" = "1" ]; then
      cp "$HOME/gh_v2.json" "$HOME/gh.json"
    fi
    exit 0 ;;
  *) exit 1 ;;
esac
"#,
    )?;
    let same = f.mo(&[
        "skill",
        "upgrade",
        "demo",
        "--scope",
        "user",
        "--manager",
        "gh-skill",
    ])?;
    assert_eq!(same.status.code(), Some(0), "{}", text(&same));
    assert!(
        text(&same).contains("= Not upgraded (unchanged)")
            && text(&same).contains("1 skill(s) unchanged"),
        "{}",
        text(&same)
    );

    let bumped = Command::new(env!("CARGO_BIN_EXE_macops"))
        .args([
            "skill",
            "upgrade",
            "demo",
            "--scope",
            "user",
            "--manager",
            "gh-skill",
        ])
        .env("HOME", f.home())
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", f.0.join("bin").display()),
        )
        .env("GH_BUMP", "1")
        .output()?;
    assert_eq!(bumped.status.code(), Some(0), "{}", text(&bumped));
    assert!(
        text(&bumped).contains("✓ Upgraded")
            && text(&bumped).contains("Updated 1/1 skill(s): demo: v1 → v2"),
        "{}",
        text(&bumped)
    );
    Ok(())
}

#[test]
fn s5_gh_skill_upgrade_verdicts_and_vercel_shared_root_readback() -> io::Result<()> {
    run_s5_gh_skill_upgrade_case()?;
    // Targeted Vercel upgrade via PTY reports shared-root readback for unchanged and updated.
    for change in [false, true] {
        let vf = Fixture::new()?;
        vf.skill("demo")?;
        vf.lock(r#"{"version":3,"skills":{"demo":{"source":"owner/pack"}}}"#)?;
        let script = if change {
            "#!/bin/sh\necho updated > \"$HOME/.agents/skills/demo/SKILL.md\"\nexit 0\n"
        } else {
            "#!/bin/sh\nexit 0\n"
        };
        vf.script("npx", script)?;
        let py = r#"
import fcntl, os, pty, select, subprocess, sys, termios, time
mo, home, path = sys.argv[1:]
m, s = pty.openpty()
env = {"HOME": home, "PATH": path, "TERM": "xterm-256color", "NO_COLOR": "1"}
p = subprocess.Popen([mo, "pack", "upgrade", "owner/pack", "--scope", "user", "--manager", "skills"], cwd=home, stdin=s, stdout=s, stderr=s, start_new_session=True, preexec_fn=lambda: fcntl.ioctl(0, termios.TIOCSCTTY, 0), env=env)
os.close(s)
buf, confirmed = bytearray(), False
end = time.monotonic() + 8
while time.monotonic() < end and p.poll() is None:
    if select.select([m], [], [], 0.1)[0]:
        try:
            c = os.read(m, 4096)
            if not c: break
            buf.extend(c)
        except OSError: break
    if not confirmed and b"owner/pack" in buf and b"Enter confirm" in buf:
        confirmed = True
        os.write(m, b"\r")
try:
    rc = p.wait(timeout=3)
finally:
    if p.poll() is None: p.kill(); p.wait()
    os.close(m)
    sys.stdout.buffer.write(buf)
assert confirmed
sys.exit(rc)
"#;
        let path = format!("{}:/usr/bin:/bin", vf.0.join("bin").display());
        let out = Command::new("python3")
            .args([
                "-c",
                py,
                env!("CARGO_BIN_EXE_macops"),
                vf.home().to_str().unwrap_or(""),
                &path,
            ])
            .output()?;
        let body = String::from_utf8_lossy(&out.stdout);
        assert_eq!(out.status.code(), Some(0), "{body}");
        assert!(
            body.contains("selected shared root only"),
            "missing shared root note:\n{body}"
        );
        if change {
            assert!(
                body.contains("✓ Upgraded") && body.contains("Updated 1/1 skill(s): demo"),
                "{body}"
            );
        } else {
            assert!(
                body.contains("= Not upgraded (unchanged)")
                    && body.contains("1 skill(s) unchanged"),
                "{body}"
            );
        }
    }
    Ok(())
}
