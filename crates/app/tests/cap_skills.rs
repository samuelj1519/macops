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
        let mut args = vec!["cap", "pack", "native"];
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
        let mut args = vec!["cap", "pack", "native"];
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
        "cap",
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
    let preview = fix.mo(&["cap", "pack", "upgrade", "owner/pack", "--preview"])?;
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
        "cap",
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
    assert!(
        output
            .stdout
            .windows("change observed".len())
            .any(|part| part == "change observed".as_bytes())
    );
    let show = fixture.mo(&["cap", "pack", "show", "owner/pack", "--scope", "user"])?;
    assert!(show.status.success(), "{}", text(&show));
    assert!(text(&show).contains("demo · skills · source owner/pack"));
    let skill = fixture.mo(&[
        "cap",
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
    let update = fixture.mo(&["cap", "pack", "upgrade", "owner/pack", "--scope", "user"])?;
    assert_eq!(update.status.code(), Some(1));
    assert!(text(&update).contains("update --global --source owner/pack"));
    let retain = fixture.mo(&["cap", "skill", "uninstall", "demo", "--scope", "user"])?;
    assert!(retain.status.success(), "{}", text(&retain));
    assert!(
        text(&retain).contains("Still present · demo"),
        "{}",
        text(&retain)
    );

    fixture.skill("keep")?;
    fixture.skill("other")?;
    fixture.lock(r#"{"version":3,"skills":{"demo":{"source":"owner/pack"},"other":{"source":"owner/pack"},"keep":{"source":"owner/keep"}}}"#)?;
    let remove = fixture.mo(&["cap", "pack", "uninstall", "owner/pack", "--scope", "user"])?;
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
        "cap",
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
    assert!(text(&output).contains("change observed"));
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
    let remove = fixture.mo(&["cap", "pack", "uninstall", "owner/pack", "--scope", "user"])?;
    assert_eq!(remove.status.code(), Some(1));
    assert!(text(&remove).contains("Vercel native name may match another skill"));
    let install = fixture.mo(&["cap", "pack", "install", "owner/pack", "--scope", "user"])?;
    assert_eq!(install.status.code(), Some(1));
    assert!(text(&install).contains("Non-interactive install"));
    assert!(!fixture.home().join("npx.log").exists());
    Ok(())
}

#[test]
fn pack_preview_selects_shared_scope_and_recognizes_project_lock() -> io::Result<()> {
    let fixture = Fixture::new()?;
    let preview = fixture.mo(&["cap", "pack", "install", "owner/pack", "--preview"])?;
    assert!(preview.status.success(), "{}", text(&preview));
    assert!(text(&preview).contains("--package=skills@1.10.1 -- /usr/bin/env -C"));
    assert!(text(&preview).contains("skills add owner/pack --agent codex --global"));
    let all = fixture.mo(&[
        "cap",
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
        "cap",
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
        "cap",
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
        "cap",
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
    let show = fixture.mo(&["cap", "pack", "show", parent, "--scope", "user"])?;
    assert!(show.status.success(), "{}", text(&show));
    assert!(text(&show).contains("demo · skills"));
    assert!(!text(&show).contains("other · skills"));
    let remove = fixture.mo(&[
        "cap",
        "pack",
        "uninstall",
        parent,
        "--scope",
        "user",
        "--preview",
    ])?;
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
        (&["cap", "pack", "show"][..], "OWNER/REPO"),
        (
            &["cap", "skill", "show", "owner/pack"][..],
            "Search by skill name",
        ),
        (&["cap", "pack", "list", "plain-name"][..], "OWNER/REPO"),
        (
            &["cap", "pack", "list", "--manager", "brew"][..],
            "gh-skill",
        ),
        (
            &[
                "cap",
                "pack",
                "install",
                "owner/pack",
                "--source",
                "other/pack",
            ][..],
            "positional argument",
        ),
        (
            &["cap", "skill", "install", "demo"][..],
            "requires --source",
        ),
        (
            &["cap", "skill", "install", "owner/pack"][..],
            "Single-skill install requires a skill name",
        ),
        (&["cap", "pack", "upgrade"][..], "Specify a target"),
        (
            &["cap", "skill", "uninstall", "owner/pack"][..],
            "Invalid target identifier",
        ),
        (
            &["cap", "pack", "upgrade", "owner/missing"][..],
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

    fixture.lock("invalid native lock")?;
    let unavailable = fixture.mo(&["cap", "pack", "show", "owner/pack", "--manager", "skills"])?;
    assert_eq!(unavailable.status.code(), Some(1));
    assert!(
        text(&unavailable).contains("Vercel skills lock"),
        "{}",
        text(&unavailable)
    );
    fs::remove_file(fixture.home().join(".agents/.skill-lock.json"))?;
    fs::remove_file(fixture.0.join("bin/npx"))?;
    let no_npx = fixture.mo(&["cap", "pack", "install", "owner/pack", "--preview"])?;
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
    let list = fixture.mo(&["--project-dir", project, "cap", "pack", "list"])?;
    assert!(list.status.success(), "{}", text(&list));
    assert!(text(&list).contains(&format!("{project}/.agents/skills")));
    assert!(text(&list).contains(&format!("{}/.agents/skills", fixture.home().display())));
    let ambiguous = fixture.mo(&[
        "--project-dir",
        project,
        "cap",
        "pack",
        "uninstall",
        "owner/pack",
    ])?;
    assert_eq!(ambiguous.status.code(), Some(1));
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
            "cap",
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
        "cap",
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
        "cap",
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
            "cap",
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
        .command(&[
            "cap",
            "pack",
            "list",
            "--manager",
            "skills",
            "--scope",
            "user",
        ])?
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
    // canonical `owner/pack` group in `pack list`, `pack show`, and `pack configure`.
    let fixture = Fixture::new()?;
    fixture.skill("demo")?;
    fixture.skill("other")?;
    fixture.lock(
        r#"{"version":3,"skills":{"demo":{"source":"Owner/Pack"},"other":{"source":"https://github.com/owner/pack/tree/main/skills/other"}}}"#,
    )?;

    let show = fixture.mo(&["cap", "pack", "show", "owner/pack", "--scope", "user"])?;
    assert!(show.status.success(), "{}", text(&show));
    let show_out = text(&show);
    assert!(
        show_out.contains("2 skills") && show_out.contains("demo") && show_out.contains("other"),
        "mixed-case and /tree/ sources must group together (CE-D5):\n{show_out}"
    );

    let cfg = fixture.mo(&[
        "cap",
        "pack",
        "configure",
        "owner/pack",
        "--manager",
        "skills",
        "--scope",
        "user",
        "--agent",
        "codex",
        "--disable",
        "--preview",
    ])?;
    assert!(
        cfg.status.success(),
        "pack configure must not fail with false ambiguity on mixed-case/tree sources:\n{}",
        text(&cfg)
    );
    let cfg_out = text(&cfg);
    assert!(
        cfg_out.contains("demo") && cfg_out.contains("other"),
        "{cfg_out}"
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
        "cap",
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

#[test]
#[ignore = "native"]
fn pack_menu_reads_installed_members_and_allows_return_without_changes() -> io::Result<()> {
    let fixture = Fixture::new()?;
    fixture.skill("demo")?;
    fixture.lock(r#"{"version":3,"skills":{"demo":{"source":"owner/pack"}}}"#)?;
    // Spec migration (Phase 4 / Opus 5.5 UX): `n` now starts fuzzy search in pickers,
    // so cancel/exit input uses `\x1b` (Esc) instead of `n\r`.
    let output = Command::new("python3")
        .args([
            "-c",
            r#"
import fcntl, os, pty, select, signal, struct, sys, termios, time
program, root = sys.argv[1:]
pid, tty = pty.fork()
if pid == 0:
    env = {"PATH": f"{root}/bin:/usr/bin:/bin", "HOME": f"{root}/home",
           "TMPDIR": root, "TERM": "xterm-256color", "NO_COLOR": "1"}
    if "LLVM_PROFILE_FILE" in os.environ:
        env["LLVM_PROFILE_FILE"] = os.environ["LLVM_PROFILE_FILE"]
    os.chdir(env["HOME"])
    os.execve(program, [program, "cap", "pack", "list", "--manager", "skills"], env)
try:
    fcntl.ioctl(tty, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 180, 0, 0))
    seen = bytearray()
    def expect(label):
        cursor = len(seen)
        deadline = time.monotonic() + 5
        while label.encode() not in seen[cursor:]:
            r, _, _ = select.select([tty], [], [], max(0, deadline - time.monotonic()))
            assert r, seen.decode(errors="replace")
            chunk = os.read(tty, 8192)
            assert chunk, seen.decode(errors="replace")
            seen.extend(chunk)
    expect("owner/pack")
    os.write(tty, b"\x1b")
    deadline = time.monotonic() + 5
    while True:
        child, status = os.waitpid(pid, os.WNOHANG)
        if child:
            pid = 0
            assert status == 0, seen.decode(errors="replace")
            break
        assert time.monotonic() < deadline, seen.decode(errors="replace")
        if select.select([tty], [], [], 0.05)[0]:
            try:
                seen.extend(os.read(tty, 8192))
            except OSError:
                pass
finally:
    os.close(tty)
    if pid:
        os.kill(pid, signal.SIGTERM)
        os.waitpid(pid, 0)
"#,
            env!("CARGO_BIN_EXE_macops"),
        ])
        .arg(&fixture.0)
        .output()?;
    assert!(output.status.success(), "{}", text(&output));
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
        r#"{"skills":{"demo":{"enabled":false,"hosts":["claude"]},"phantom":{"enabled":true}}}"#,
    )?;
    // Seed an unrelated same-name skill in `~/.codex/skills/demo` (a host mo DOES scan, unlike removed ~/.cursor)
    fs::create_dir_all(fixture.home().join(".codex/skills/demo"))?;
    fs::write(
        fixture.home().join(".codex/skills/demo/SKILL.md"),
        "---\nname: demo\n---\n",
    )?;

    // Install into user shared root must succeed without being blocked by `~/.codex/skills/demo` or `skill-profiles.json`
    let preview = fixture.mo(&[
        "cap",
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
        "cap",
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

    // Skill detail shows both records cleanly, excludes self from "其他同名记录", and lists shared discovery hosts
    let show = fixture.mo(&[
        "cap",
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
            "cap",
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
            "cap",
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
            "cap",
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

    // 4. Both `--manager gh-skill` AND `--manager skills` work for `mo cap pack catalog`
    for mgr in ["gh-skill", "skills"] {
        let cat = fixture.mo(&["cap", "pack", "catalog", "owner/pack", "--manager", mgr])?;
        assert!(
            cat.status.success(),
            "catalog --manager {mgr}: {}",
            text(&cat)
        );
        assert!(
            text(&cat).contains("one"),
            "catalog --manager {mgr}: {}",
            text(&cat)
        );
    }
    Ok(())
}

#[test]
fn configure_preview_shows_readonly_six_agent_matrix_and_config_edit_guidance() -> io::Result<()> {
    // Spec migration (Phase 0 decision #4): `skill_invocation` was narrowed from interactive
    // 6-Agent write-plan/chezmoi-editor delivery to read-only 6-Agent matrix discovery +
    // `mo config edit <path> / mo config apply <path> --preview` guidance (also verifies CE-A1:
    // `CODEX_HOME`, `GROK_HOME`, `~/.codex/skills`, and symlinked skill dirs).
    let fixture = Fixture::new()?;
    fixture.skill("demo")?;
    fixture.skill("other")?;
    fixture.lock(
        r#"{"version":3,"skills":{"demo":{"source":"owner/pack"},"other":{"source":"owner/pack"}}}"#,
    )?;
    let before_demo = fs::read(fixture.home().join(".agents/skills/demo/SKILL.md"))?;
    let before_other = fs::read(fixture.home().join(".agents/skills/other/SKILL.md"))?;

    // 1. Single-skill configure shows 6-Agent symbol matrix + Codex config edit guidance
    let single = fixture.mo(&[
        "cap",
        "skill",
        "configure",
        "demo",
        "--manager",
        "skills",
        "--scope",
        "user",
        "--agent",
        "codex",
        "--disable",
        "--preview",
    ])?;
    assert!(single.status.success(), "{}", text(&single));
    let out = text(&single);
    for expected in [
        "Codex",
        "Grok",
        "agy",
        "Kimi",
        "MiMo",
        "ZCode",
        "demo",
        "Legend:",
        ".codex/config.toml",
        "mo config edit",
        "mo config apply",
    ] {
        assert!(out.contains(expected), "missing `{expected}`:\n{out}");
    }
    assert!(!out.contains("other"), "{out}");

    // 2. Whole-pack configure includes all pack members and ZCode config guidance
    let pack = fixture.mo(&[
        "cap",
        "pack",
        "configure",
        "owner/pack",
        "--manager",
        "skills",
        "--scope",
        "user",
        "--agent",
        "zcode",
        "--disable",
        "--preview",
    ])?;
    assert!(pack.status.success(), "{}", text(&pack));
    let out = text(&pack);
    assert!(
        out.contains("demo")
            && out.contains("other")
            && out.contains(".zcode/cli/config.json")
            && out.contains("mo config edit"),
        "{out}"
    );

    // 3. Frontmatter-only agent (Kimi) returns read-only frontmatter note without writing
    let readonly = fixture.mo(&[
        "cap",
        "skill",
        "configure",
        "demo",
        "--manager",
        "skills",
        "--scope",
        "user",
        "--agent",
        "kimi",
        "--disable",
        "--preview",
    ])?;
    assert!(readonly.status.success(), "{}", text(&readonly));
    assert!(
        text(&readonly).contains("Read-only frontmatter"),
        "{}",
        text(&readonly)
    );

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
fn ce_a1_configure_honors_codex_home_grok_home_private_skills_and_symlinks() -> io::Result<()> {
    // Regression for CE-A1: custom `CODEX_HOME`, `GROK_HOME`, private `~/.codex/skills` scope,
    // and symlinked skill directories are accepted in read-only `configure` guidance.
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
    let priv_cfg = fixture
        .command(&[
            "cap",
            "skill",
            "configure",
            "priv",
            "--manager",
            "codex",
            "--scope",
            &codex_scope,
            "--agent",
            "codex",
            "--disable",
            "--preview",
        ])?
        .env("CODEX_HOME", &custom_codex)
        .output()?;
    assert!(
        priv_cfg.status.success(),
        "private CODEX_HOME/skills symlinked skill must be accepted (CE-A1):\n{}",
        text(&priv_cfg)
    );
    let priv_out = text(&priv_cfg);
    assert!(
        priv_out.contains(&custom_codex.join("config.toml").display().to_string())
            && priv_out.contains("mo config edit"),
        "{priv_out}"
    );

    let grok_cfg = fixture
        .command(&[
            "cap",
            "pack",
            "configure",
            "owner/pack",
            "--manager",
            "skills",
            "--scope",
            "user",
            "--agent",
            "grok",
            "--disable",
            "--preview",
        ])?
        .env("GROK_HOME", &custom_grok)
        .output()?;
    assert!(grok_cfg.status.success(), "{}", text(&grok_cfg));
    assert!(
        text(&grok_cfg).contains(&custom_grok.join("config.toml").display().to_string()),
        "{}",
        text(&grok_cfg)
    );
    Ok(())
}

#[test]
fn malformed_configs_and_frontmatter_stay_unverified_without_crashing() -> io::Result<()> {
    // Spec migration (Phase 0 decision #4): read-only `skill_invocation` surfaces invalid
    // TOML/JSON/frontmatter as `?` / `待核验` rather than failing read-only discovery.
    let fixture = Fixture::new()?;
    let skill = fixture.home().join(".agents/skills/demo");
    fs::create_dir_all(&skill)?;
    fixture.lock(r#"{"version":3,"skills":{"demo":{"source":"owner/pack"}}}"#)?;

    // 1. Invalid Codex TOML shows `?` / `TOML 待核验`
    fs::write(skill.join("SKILL.md"), "---\nname: demo\n---\n")?;
    fs::create_dir_all(fixture.home().join(".codex"))?;
    fs::write(fixture.home().join(".codex/config.toml"), "[[broken toml")?;
    let show_bad_toml = fixture.mo(&[
        "cap",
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
        "cap",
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
        "cap",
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
fn zcode_global_switch_and_path_override_are_distinct() -> io::Result<()> {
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
    let preview = fixture.mo(&[
        "cap",
        "pack",
        "configure",
        "owner/pack",
        "--manager",
        "skills",
        "--scope",
        "user",
        "--agent",
        "zcode",
        "--enable",
        "--preview",
    ])?;
    assert!(preview.status.success(), "{}", text(&preview));
    let out = text(&preview);
    assert!(
        out.contains("OFF") && out.contains("OFF global-off") && out.contains("mo config edit"),
        "ZCode global skills.enabled=false must show OFF (global-off):\n{out}"
    );
    let show = fixture.mo(&[
        "cap",
        "skill",
        "show",
        "demo",
        "--manager",
        "skills",
        "--scope",
        "user",
    ])?;
    assert!(show.status.success(), "{}", text(&show));
    assert!(
        text(&show).contains("ZCode · globally disabled"),
        "{}",
        text(&show)
    );
    Ok(())
}

#[test]
fn skill_show_reports_six_agent_config_states_and_paths() -> io::Result<()> {
    // Spec migration (Phase 0 decision #4): verifies read-only 6-Agent config/frontmatter
    // observation lines in `mo cap skill show`.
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
        "cap",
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
        "ZCode · disabled in config · config",
    ] {
        assert!(out.contains(expected), "missing {expected}:\n{out}");
    }
    Ok(())
}

#[test]
fn skill_drift_compares_claude_overrides_and_distinguishes_symlink_vs_physical_copy()
-> io::Result<()> {
    let fixture = Fixture::new()?;
    fixture.skill("demo")?;
    let shared = fixture.home().join(".agents/skills/demo");

    // Codex symlink to shared appears as same-name record; Claude kimi symlink shows `→` + `on`; Claude mi physical copy + `off`
    fs::create_dir_all(fixture.home().join(".codex/skills"))?;
    symlink(&shared, fixture.home().join(".codex/skills/demo"))?;
    let kimi = fixture.home().join(".claude-kimi");
    let mi = fixture.home().join(".claude-mi");
    fs::create_dir_all(kimi.join("skills"))?;
    fs::create_dir_all(mi.join("skills/demo"))?;
    symlink(&shared, kimi.join("skills/demo"))?;
    fs::write(mi.join("skills/demo/SKILL.md"), "---\nname: demo\n---\n")?;
    fs::write(
        kimi.join("settings.json"),
        r#"{"skillOverrides":{"demo":"on"}}"#,
    )?;
    fs::write(
        mi.join("settings.json"),
        r#"{"skillOverrides":{"demo":"off"}}"#,
    )?;

    let show = fixture.mo(&[
        "cap",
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
    assert!(
        out.contains("claude-kimi") && out.contains("claude-mi"),
        "{out}"
    );
    assert!(
        out.contains("Same name · demo · codex"),
        "codex same-name skill should be listed:\n{out}"
    );
    assert!(
        out.contains('→') && out.contains("drift · skillOverrides"),
        "{out}"
    );
    assert!(
        out.contains("off"),
        "drift comparison should show off override:\n{out}"
    );
    Ok(())
}
