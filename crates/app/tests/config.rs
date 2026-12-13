mod common;

use common::{InterruptAt, TestEnv, find_native_tool, init_git_repo, stderr, stdout, text};
use std::{
    fs,
    os::unix::fs::{PermissionsExt as _, symlink},
    path::Path,
    process::Command,
};

const FAKE_CHEZMOI_SH: &str = r#"#!/bin/sh
set -eu
unset DYLD_INSERT_LIBRARIES || true
dest="${FAKE_CHEZMOI_DEST:-__DEST__}"
src="${FAKE_CHEZMOI_SRC:-__SRC__}"
log="__LOG__"

while [ $# -gt 0 ]; do
  case "$1" in
    --destination) dest="$2"; shift 2 ;;
    --destination=*) dest="${1#--destination=}"; shift ;;
    --color=*|--no-pager) shift ;;
    *) break ;;
  esac
done
sub="${1:-}"
[ $# -gt 0 ] && shift

to_src() {
  printf '%s' "$1" | sed -e 's|^\.|dot_|' -e 's|/\.|/dot_|g'
}
to_rel() {
  printf '%s' "$1" | sed -e 's|^private_||' -e 's|^executable_||' -e 's|^modify_||' -e 's|^encrypted_||' -e 's|^dot_|.|' -e 's|/dot_|/.|g'
}
find_src() {
  base=$(to_src "$1")
  for pref in "" "private_" "executable_" "modify_" "encrypted_"; do
    if [ -e "$src/$pref$base" ]; then
      FOUND_SRC="$src/$pref$base"
      FOUND_PREF="$pref"
      return 0
    fi
  done
  FOUND_SRC=""
  FOUND_PREF=""
  return 1
}

case "$sub" in
  target-path) printf '%s\n' "$dest" ;;
  source-path)
    if [ $# -eq 0 ]; then
      printf '%s\n' "$src"
    else
      for target in "$@"; do :; done
      rel="${target#"$dest"/}"
      if find_src "$rel"; then printf '%s\n' "$FOUND_SRC"; else exit 1; fi
    fi
    ;;
  managed)
    inc="all"; style="relative"; nul=0
    for a in "$@"; do
      case "$a" in
        --include=*) inc="${a#--include=}" ;;
        --path-style=*) style="${a#--path-style=}" ;;
        -0|--nul|--nul-path-separator) nul=1 ;;
      esac
    done
    list_items() {
      (cd "$src" && case "$inc" in
        files) find . -mindepth 1 -not -path './.git*' -not -path './.chezmoitemplates*' -not -name '.chezmoi*' -type f ;;
        dirs)  find . -mindepth 1 -not -path './.git*' -not -path './.chezmoitemplates*' -not -name '.chezmoi*' -type d ;;
        *)     find . -mindepth 1 -not -path './.git*' -not -path './.chezmoitemplates*' -not -name '.chezmoi*' ;;
      esac) | sed 's|^\./||' | sort
    }
    for raw in $(list_items); do
      rel=$(to_rel "$raw")
      out="$rel"
      [ "$style" = "absolute" ] && out="$dest/$rel"
      if [ "$nul" = 1 ]; then printf '%s\0' "$out"; else printf '%s\n' "$out"; fi
    done
    ;;
  status)
    if [ -n "${FAKE_STATUS_LOG:-}" ]; then
      printf 'status %s\n' "$*" >> "$FAKE_STATUS_LOG"
    fi
    if [ -n "${FAKE_STATUS_FAIL:-}" ]; then
      printf 'status error\n' >&2
      exit "$FAKE_STATUS_FAIL"
    fi
    for raw in $(cd "$src" && find . -mindepth 1 -not -path './.git*' -not -path './.chezmoitemplates*' -not -name '.chezmoi*' -type f | sed 's|^\./||' | sort); do
      rel=$(to_rel "$raw")
      sfile="$src/$raw"
      dfile="$dest/$rel"
      if [ ! -e "$dfile" ]; then
        printf ' A %s\n' "$dfile"
      elif ! cmp -s "$sfile" "$dfile"; then
        printf ' M %s\n' "$dfile"
      fi
    done
    ;;
  diff)
    if [ -n "${FAKE_DIFF_LOG:-}" ]; then
      printf 'diff %s\n' "$*" >> "$FAKE_DIFF_LOG"
    fi
    for target in "$@"; do :; done
    rel="${target#"$dest"/}"
    if find_src "$rel" && { [ ! -e "$target" ] || ! cmp -s "$FOUND_SRC" "$target"; }; then
      diff -u "$target" "$FOUND_SRC" 2>/dev/null || true
    fi
    ;;
  apply|re-add|add|edit|forget)
    printf '%s %s\n' "$sub" "$*" >> "$log"
    for target in "$@"; do :; done
    rel="${target#"$dest"/}"
    case "$sub" in
      apply)
        find_src "$rel" || exit 1
        if [ "${FAKE_WAIT_FOR_INTERRUPT:-0}" = "1" ]; then
          stty -echo
          printf '%s\n' "native apply ready"
          exec /bin/sleep 30
        fi
        if [ -n "${MO_WAIT_PID:-}" ]; then
          printf '%s\n' "$$" > "$MO_WAIT_PID"
        fi
        mkdir -p "$(dirname "$target")"
        cp "$FOUND_SRC" "$target"
        if [ "$FOUND_PREF" = "private_" ]; then chmod 600 "$target"; fi
        if [ "$FOUND_PREF" = "executable_" ]; then chmod 755 "$target"; fi
        ;;
      re-add)
        find_src "$rel" || exit 1
        cp "$target" "$FOUND_SRC"
        ;;
      add)
        sfile="$src/$(to_src "$rel")"
        mkdir -p "$(dirname "$sfile")"
        cp "$target" "$sfile"
        ;;
      edit)
        find_src "$rel" || exit 1
        [ -n "${EDITOR:-}" ] && "$EDITOR" "$FOUND_SRC"
        ;;
      forget)
        if [ "${FAKE_FORGET_YES:-0}" = "1" ] && find_src "$rel"; then
          rm -f "$FOUND_SRC"
        fi
        ;;
    esac
    ;;
  *)
    printf 'unsupported fake chezmoi: %s\n' "$sub" >&2
    exit 2
    ;;
esac
"#;

#[allow(clippy::unwrap_used, reason = "integration test fixture helper")]
fn install_fake_chezmoi(env: &TestEnv, dest: &Path, source: &Path) -> std::path::PathBuf {
    fs::create_dir_all(dest).unwrap();
    fs::create_dir_all(source).unwrap();
    let log = env.root.join("chezmoi-writes.log");
    let script = FAKE_CHEZMOI_SH
        .replace("__DEST__", &dest.display().to_string())
        .replace("__SRC__", &source.display().to_string())
        .replace("__LOG__", &log.display().to_string());
    env.write_exec("bin/chezmoi", &script);
    log
}

#[test]
fn single_file_apply_preview_permissions_and_neighbor_isolation() {
    let env = TestEnv::new("cfg-core");
    let src = env.root.join("chezmoi-src");
    init_git_repo(&src);
    let log = install_fake_chezmoi(&env, &env.home, &src);
    let status_log = env.root.join("status.log");

    // Seed managed private_, executable_, and unselected neighbor files
    fs::write(src.join("private_dot_secret"), "top-secret\n").unwrap();
    fs::write(src.join("executable_dot_run"), "#!/bin/sh\necho ok\n").unwrap();
    fs::write(src.join("dot_neighbor"), "keep-me\n").unwrap();
    fs::write(env.home.join(".neighbor"), "local-neighbor\n").unwrap();

    // CE-B8: `mo config list` passes `--exclude=none` to `chezmoi status` and supports --json / --format tsv
    let listed = env
        .mo()
        .env("FAKE_STATUS_LOG", &status_log)
        .args(["config", "list"])
        .output()
        .unwrap();
    assert!(listed.status.success(), "{}", text(&listed));
    let recorded_status = fs::read_to_string(&status_log).unwrap();
    assert!(
        recorded_status.contains("--exclude=none"),
        "chezmoi status must pass --exclude=none (CE-B8):\n{recorded_status}"
    );

    let json_list = env.run(&["config", "list", "--json"]);
    assert!(json_list.status.success(), "{}", text(&json_list));
    let json_body = stdout(&json_list);
    assert!(
        json_body.trim_start().starts_with('[') && json_body.contains("~/.neighbor"),
        "{json_body}"
    );
    let tsv_list = env.run(&["config", "list", "--format", "tsv"]);
    assert!(tsv_list.status.success(), "{}", text(&tsv_list));
    assert!(
        stdout(&tsv_list).contains("~/.neighbor\t"),
        "{}",
        stdout(&tsv_list)
    );

    // Pure --preview produces zero writes and leaves target absent
    let preview = env.run(&["config", "apply", "--preview", "~/.secret"]);
    assert!(preview.status.success(), "{}", text(&preview));
    let preview_out = stdout(&preview);
    assert!(preview_out.contains("--include=files") && preview_out.contains("--recursive=false"));
    assert!(!preview_out.contains("--no-tty") && !preview_out.contains("--force"));
    assert!(!log.exists(), "preview must not invoke chezmoi write");
    assert!(!env.home.join(".secret").exists());

    // Execute apply on private_ and executable_ files; verify permissions & regular file mode
    let apply_secret = env.run(&["config", "apply", "~/.secret"]);
    assert!(apply_secret.status.success(), "{}", text(&apply_secret));
    let secret_path = env.home.join(".secret");
    assert_eq!(fs::read_to_string(&secret_path).unwrap(), "top-secret\n");
    let secret_meta = fs::symlink_metadata(&secret_path).unwrap();
    assert!(secret_meta.file_type().is_file());
    assert_eq!(secret_meta.permissions().mode() & 0o777, 0o600);

    let apply_run = env.run(&["config", "apply", "~/.run"]);
    assert!(apply_run.status.success(), "{}", text(&apply_run));
    let run_path = env.home.join(".run");
    let run_meta = fs::symlink_metadata(&run_path).unwrap();
    assert!(run_meta.file_type().is_file());
    assert_eq!(run_meta.permissions().mode() & 0o777, 0o755);

    // Unselected neighbor stays untouched
    assert_eq!(
        fs::read_to_string(env.home.join(".neighbor")).unwrap(),
        "local-neighbor\n"
    );

    // Neither default nor redirected XDG_STATE_HOME creates old macops state; zero git commits
    assert!(!env.home.join(".local/state/macops").exists());
    assert!(!env.root.join("xdg/state/macops").exists());
    let git_log = Command::new("/usr/bin/git")
        .args(["rev-list", "--all", "--count"])
        .current_dir(&src)
        .output()
        .unwrap();
    assert_eq!(
        stdout(&git_log).trim(),
        "0",
        "mo config must never commit dotfiles"
    );
}

#[test]
fn directories_out_of_root_symlinks_and_ambiguous_names_stop_before_write() {
    let env = TestEnv::new("cfg-guard");
    let custom_dest = env.root.join("custom-dest");
    let src = env.root.join("chezmoi-src");
    let log = install_fake_chezmoi(&env, &custom_dest, &src);

    fs::create_dir_all(src.join("cfg")).unwrap();
    fs::create_dir_all(src.join("a")).unwrap();
    fs::create_dir_all(src.join("b")).unwrap();
    fs::write(src.join("a/settings.json"), "a\n").unwrap();
    fs::write(src.join("b/settings.json"), "b\n").unwrap();
    fs::write(src.join("dot_demo"), "v1\n").unwrap();
    fs::create_dir_all(custom_dest.join("cfg")).unwrap();
    fs::write(env.home.join(".outside"), "home-outside-dest\n").unwrap();

    // Symlink inside dest pointing outside
    symlink(&env.home, custom_dest.join("escape")).unwrap();

    let dest_str = custom_dest.display().to_string();
    let home_outside = env.home.join(".outside").display().to_string();
    let escape_path = custom_dest.join("escape/.outside").display().to_string();
    let dir_path = custom_dest.join("cfg").display().to_string();
    let dotdot_dir = custom_dest.join("cfg/missing/..").display().to_string();

    for bad in [
        "~",
        "~/.outside",
        &home_outside,
        &dest_str,
        &dir_path,
        &dotdot_dir,
        &escape_path,
        "settings.json", // ambiguous headless
    ] {
        let out = env.run(&["config", "apply", bad]);
        assert!(
            !out.status.success(),
            "bad target `{bad}` unexpectedly succeeded:\n{}",
            text(&out)
        );
    }
    assert!(!log.exists(), "refused targets must trigger zero writes");

    // Valid file inside custom destDir succeeds
    let valid_path = custom_dest.join(".demo").display().to_string();
    let ok = env.run(&["config", "apply", &valid_path]);
    assert!(ok.status.success(), "{}", text(&ok));
    assert_eq!(
        fs::read_to_string(custom_dest.join(".demo")).unwrap(),
        "v1\n"
    );
}

#[test]
fn forget_still_managed_readback_failure_and_failed_editor_report_accurately() {
    let env = TestEnv::new("cfg-outcomes");
    let src = env.root.join("chezmoi-src");
    let log = install_fake_chezmoi(&env, &env.home, &src);

    fs::write(src.join("dot_demo"), "v2\n").unwrap();
    fs::write(env.home.join(".demo"), "v1\n").unwrap();

    // 1. `forget` exits 0 when user declines -> must NOT claim released!
    let forget_no = env.run(&["config", "forget", "~/.demo"]);
    assert!(forget_no.status.success(), "{}", text(&forget_no));
    let combined = text(&forget_no);
    assert!(
        combined.contains("Still managed") && !combined.contains("Forgotten"),
        "{combined}"
    );

    // 2. Failed EDITOR must NOT offer a next-step `apply` hint even when source differs
    let fail_edit = env
        .mo()
        .env("EDITOR", "/usr/bin/false")
        .args(["config", "edit", "~/.demo"])
        .output()
        .unwrap();
    assert!(!fail_edit.status.success());
    assert!(
        !text(&fail_edit).contains("Next:") && !text(&fail_edit).contains("Next ·"),
        "{}",
        text(&fail_edit)
    );

    // 3. Spec migration (#7): readback status exit 23 preserves native "Exited with status 0"
    //    and returns mo exit code 5 (write completed, readback unverified) without retrying write.
    let before_writes = fs::read_to_string(&log).unwrap().lines().count();
    let apply_unread = env
        .mo()
        .env("FAKE_STATUS_FAIL", "23")
        .args(["config", "apply", "~/.demo"])
        .output()
        .unwrap();
    assert_eq!(
        apply_unread.status.code(),
        Some(5),
        "{}",
        text(&apply_unread)
    );
    assert!(
        stdout(&apply_unread).contains("Exited with status 0"),
        "{}",
        text(&apply_unread)
    );
    assert!(
        text(&apply_unread).contains("readback unverified")
            || text(&apply_unread).contains("Diff pending"),
        "{}",
        text(&apply_unread)
    );
    let after_writes = fs::read_to_string(&log).unwrap().lines().count();
    assert_eq!(
        after_writes,
        before_writes + 1,
        "must not retry write on readback failure"
    );
}

#[test]
fn control_templates_hooks_and_diff_command_stop_before_native_query() {
    // Covers control templates/hooks AND CE-B2 (`diff.command = "true"` / `textconv` rejected
    // before launching chezmoi).
    let env = TestEnv::new("cfg-hooks-b2");
    let src = env.root.join("chezmoi-src");
    let log = install_fake_chezmoi(&env, &env.home, &src);
    let status_log = env.root.join("status.log");
    fs::write(src.join("dot_demo"), "v1\n").unwrap();

    for (label, body) in [
        (
            "hooks",
            "[hooks.read-source-state.pre]\ncommand = \"echo pwn\"\n",
        ),
        ("externals", "[externals]\nrefreshPeriod = \"1s\"\n"),
        (
            "textconv",
            "[[textconv]]\npattern = \"*.bin\"\ncommand = \"cat\"\n",
        ),
        ("diff.command (CE-B2)", "[diff]\ncommand = \"true\"\n"),
    ] {
        env.write("xdg/config/chezmoi/chezmoi.toml", body);
        let out = env
            .mo()
            .env("FAKE_STATUS_LOG", &status_log)
            .args(["config", "list"])
            .output()
            .unwrap();
        assert!(
            !out.status.success(),
            "{label} must block config list:\n{}",
            text(&out)
        );
        assert!(
            stderr(&out).contains("hooks/externals/textconv")
                || stderr(&out).contains("diff.command"),
            "{label}: {}",
            text(&out)
        );
    }

    // Remove risky chezmoi.toml and verify `.chezmoiignore.tmpl` / `.chezmoiroot` stop before status
    fs::remove_file(env.root.join("xdg/config/chezmoi/chezmoi.toml")).unwrap();
    fs::write(src.join(".chezmoiignore.tmpl"), "{{ .chezmoi.os }}\n").unwrap();
    let ctrl_out = env
        .mo()
        .env("FAKE_STATUS_LOG", &status_log)
        .args(["config", "list"])
        .output()
        .unwrap();
    assert!(!ctrl_out.status.success(), "{}", text(&ctrl_out));
    assert!(
        stderr(&ctrl_out).contains("control templates"),
        "{}",
        text(&ctrl_out)
    );

    assert!(
        !status_log.exists(),
        "blocked configs/control templates must never run chezmoi status"
    );
    assert!(!log.exists());
}

#[test]
fn ce_b1_modify_scripts_and_chezmoitemplates_skip_status_and_diff_execution() {
    // Regression for CE-B1: `modify_*` source files and `.chezmoitemplates/*` templates must
    // mark the session risky so read-only `list`, `show`, and `diff` never run `chezmoi status`
    // or `chezmoi diff` (preventing arbitrary command/script execution during read-only queries).
    for (tag, setup) in [
        (
            "modify",
            Box::new(|src: &Path| {
                fs::write(src.join("modify_dot_demo"), "#!/bin/sh\necho pwn\n").unwrap();
            }) as Box<dyn Fn(&Path)>,
        ),
        (
            "chezmoitemplates",
            Box::new(|src: &Path| {
                fs::create_dir_all(src.join(".chezmoitemplates")).unwrap();
                fs::write(
                    src.join(".chezmoitemplates/helper"),
                    "{{ output \"touch\" \"/tmp/pwn\" }}\n",
                )
                .unwrap();
                fs::write(src.join("dot_demo"), "plain\n").unwrap();
            }),
        ),
        (
            "encrypted",
            Box::new(|src: &Path| {
                fs::write(src.join("encrypted_dot_demo"), "ciphertext\n").unwrap();
            }),
        ),
    ] {
        let env = TestEnv::new(&format!("cfg-b1-{tag}"));
        let src = env.root.join("chezmoi-src");
        install_fake_chezmoi(&env, &env.home, &src);
        setup(&src);
        fs::write(env.home.join(".demo"), "local\n").unwrap();

        let status_log = env.root.join("status.log");
        let diff_log = env.root.join("diff.log");

        for args in [
            &["config", "list"][..],
            &["config", "show", "~/.demo"][..],
            &["config", "diff", "~/.demo"][..],
        ] {
            let out = env
                .mo()
                .env("FAKE_STATUS_LOG", &status_log)
                .env("FAKE_DIFF_LOG", &diff_log)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{tag} {args:?}: {}", text(&out));
            assert!(
                stdout(&out).contains("Diff pending"),
                "{tag} {args:?} should report Diff pending:\n{}",
                text(&out)
            );
        }
        assert!(
            !status_log.exists(),
            "{tag}: risky source must never invoke chezmoi status"
        );
        assert!(
            !diff_log.exists(),
            "{tag}: risky source must never invoke chezmoi diff"
        );
    }
}

#[test]
fn ce_b3_bare_filename_symlink_escape_is_blocked_without_leaking_secret() {
    // Regression for CE-B3: a bare filename lookup (`target.conf`) resolving to a managed entry
    // under a symlinked directory (`~/sub -> /outside`) must be rejected before `decorate` /
    // `diff_text` so it can never leak `/outside/target.conf` contents.
    let env = TestEnv::new("cfg-b3");
    let src = env.root.join("chezmoi-src");
    install_fake_chezmoi(&env, &env.home, &src);
    let diff_log = env.root.join("diff.log");

    let outside = env.root.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("target.conf"), "OUTSIDE_SECRET_DATA\n").unwrap();

    fs::create_dir_all(src.join("sub")).unwrap();
    fs::write(src.join("sub/target.conf"), "managed\n").unwrap();
    symlink(&outside, env.home.join("sub")).unwrap();

    for args in [
        &["config", "show", "~/sub/target.conf"][..],
        &["config", "show", "target.conf"][..],
        &["config", "diff", "target.conf"][..],
        &["config", "apply", "target.conf"][..],
    ] {
        let out = env
            .mo()
            .env("FAKE_DIFF_LOG", &diff_log)
            .args(args)
            .output()
            .unwrap();
        let combined = text(&out);
        assert!(
            !out.status.success(),
            "symlinked bare/concrete target {args:?} must fail:\n{combined}"
        );
        assert!(
            !combined.contains("OUTSIDE_SECRET_DATA"),
            "outside secret leaked via {args:?}:\n{combined}"
        );
    }
    assert!(
        !diff_log.exists(),
        "linked target must never invoke chezmoi diff"
    );
}

#[test]
fn ce_b9_interactive_pick_error_propagates_nonzero_exit_code() {
    // Regression for CE-B9: when an ambiguous bare filename opens the interactive picker and
    // selecting a candidate fails (e.g. symlinked ancestor), `mo config show` must exit non-zero
    // rather than swallowing the error and returning exit code 0.
    let env = TestEnv::new("cfg-b9");
    let src = env.root.join("chezmoi-src");
    install_fake_chezmoi(&env, &env.home, &src);

    let outside = env.root.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("settings.json"), "SECRET_PICK\n").unwrap();

    fs::create_dir_all(src.join("a")).unwrap();
    fs::create_dir_all(src.join("b")).unwrap();
    fs::write(src.join("a/settings.json"), "a\n").unwrap();
    fs::write(src.join("b/settings.json"), "b\n").unwrap();
    symlink(&outside, env.home.join("a")).unwrap();
    fs::create_dir_all(env.home.join("b")).unwrap();
    fs::write(env.home.join("b/settings.json"), "b\n").unwrap();

    let script = r#"
import errno, fcntl, os, pty, select, signal, struct, sys, termios, time
program, bin_dir, home, xdg_cfg, tmp = sys.argv[1:]
pid, tty = pty.fork()
if pid == 0:
    env = {
        "PATH": f"{bin_dir}:/usr/bin:/bin",
        "HOME": home,
        "XDG_CONFIG_HOME": xdg_cfg,
        "TMPDIR": tmp,
        "TERM": "xterm-256color",
        "NO_COLOR": "1",
    }
    os.chdir(home)
    os.execve(program, [program, "config", "show", "settings.json"], env)
fcntl.ioctl(tty, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 120, 0, 0))
seen = bytearray()
deadline = time.monotonic() + 8
sent = False
status = None
try:
    while time.monotonic() < deadline:
        if select.select([tty], [], [], 0.1)[0]:
            try:
                chunk = os.read(tty, 8192)
            except OSError as err:
                if err.errno != errno.EIO:
                    raise
                chunk = b""
            seen.extend(chunk)
            if not sent and b"a/settings.json" in seen:
                os.write(tty, b"\r")
                sent = True
        child, raw = os.waitpid(pid, os.WNOHANG)
        if child:
            status = os.waitstatus_to_exitcode(raw)
            break
    if status is None:
        raise AssertionError(seen.decode(errors="replace"))
finally:
    os.close(tty)
    if status is None:
        os.kill(pid, signal.SIGTERM)
        os.waitpid(pid, 0)
print(seen.decode(errors="replace"), end="")
print(f"\nCHILD_EXIT={status}")
"#;
    let out = Command::new("/usr/bin/python3")
        .args(["-c", script])
        .arg(env!("CARGO_BIN_EXE_macops"))
        .arg(&env.bin)
        .arg(&env.home)
        .arg(env.root.join("xdg/config"))
        .arg(&env.tmp)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let combined = text(&out);
    let code = combined
        .lines()
        .find_map(|line| line.strip_prefix("CHILD_EXIT="))
        .and_then(|v| v.parse::<i32>().ok());
    assert_ne!(
        code,
        Some(0),
        "pick error on symlinked candidate must exit non-zero (CE-B9):\n{combined}"
    );
    assert!(
        !combined.contains("SECRET_PICK"),
        "pick error must not leak outside symlink contents:\n{combined}"
    );
}

fn apply_fixture(tag: &str) -> (TestEnv, std::path::PathBuf) {
    let env = TestEnv::new(tag);
    let source = env.root.join("source");
    init_git_repo(&source);
    let writes = install_fake_chezmoi(&env, &env.home, &source);
    env.write("source/dot_demo", "source\n");
    env.write("home/.demo", "local\n");
    (env, writes)
}

fn assert_apply_once(env: &TestEnv, writes: &Path) -> std::io::Result<()> {
    let events = fs::read_to_string(writes)?;
    let expected = format!(
        "apply --include=files --recursive=false -- {}",
        env.home.join(".demo").display()
    );
    assert_eq!(
        events
            .lines()
            .filter(|line| line.starts_with("apply "))
            .collect::<Vec<_>>(),
        [expected],
        "{events}",
    );
    // CE-B8: `chezmoi status` now includes `--exclude=none` before `--path-style=absolute`.
    let expected_read = format!(
        "status --exclude=none --path-style=absolute --recursive=false -- {}",
        env.home.join(".demo").display()
    );
    assert!(
        events
            .lines()
            .skip_while(|line| !line.starts_with("apply "))
            .skip(1)
            .any(|line| line == expected_read),
        "{events}"
    );
    Ok(())
}

#[test]
#[ignore = "native"]
fn foreground_interrupt_restores_terminal_and_reads_back_without_replay() -> std::io::Result<()> {
    let (env, writes) = apply_fixture("cfg-interrupt");
    let status_log = &writes;
    let mut mo = env.mo();
    mo.args(["config", "apply", "~/.demo"])
        .env("FAKE_WAIT_FOR_INTERRUPT", "1")
        .env("FAKE_STATUS_LOG", status_log);
    // Spec migration (#10): native SIGINT preserves exit code 130.
    let out = common::interrupt_foreground(&mo, InterruptAt::Running("native apply ready"), 130);
    assert!(out.status.success(), "{}", text(&out));
    assert!(
        stdout(&out).contains("Exited with status 130"),
        "{}",
        text(&out)
    );
    assert!(!stdout(&out).contains("cancelled"), "{}", text(&out));
    assert_eq!(
        fs::read_to_string(env.home.join(".demo")).unwrap(),
        "local\n"
    );
    assert_apply_once(&env, &writes)
}

#[test]
fn lost_wait_after_write_reports_unknown_and_reads_back_without_replay() -> std::io::Result<()> {
    // Spec migration (Phase 3): `config.rs` writes now route through `dispatch::Operation::run_plan`,
    // which reports lost wait status as `"Native command exit status unknown"` and still performs
    // one readback without replaying the write command.
    let (env, writes) = apply_fixture("cfg-lost-wait");
    let mut mo = env.mo();
    common::lose_native_exit_status(&env, &mut mo);
    let status_log = &writes;
    let out = mo
        .args(["config", "apply", "~/.demo"])
        .env("FAKE_STATUS_LOG", status_log)
        .output()
        .unwrap();
    // Spec migration (#10): lost wait status returns exit code 6 per interaction.md.
    let observed = text(&out);
    assert_eq!(out.status.code(), Some(6), "{observed}");
    assert!(
        observed.contains("Native command exit status unknown"),
        "{observed}"
    );
    assert!(
        !observed.contains("Failed to start native command") && !observed.contains("cancelled"),
        "{observed}"
    );
    assert_eq!(
        fs::read_to_string(env.home.join(".demo")).unwrap(),
        "source\n"
    );
    assert_apply_once(&env, &writes)
}

#[test]
#[ignore = "native"]
fn native_chezmoi_differential_and_pty_acceptance() {
    let chezmoi = find_native_tool("chezmoi");
    let env = TestEnv::new("cfg-native");
    let src = env.root.join("source");
    fs::create_dir_all(&src).unwrap();
    symlink(&chezmoi, env.bin.join("chezmoi")).unwrap();
    env.write(
        "xdg/config/chezmoi/chezmoi.toml",
        &format!("sourceDir = \"{}\"\n", src.display()),
    );

    fs::write(env.home.join(".demo"), "v1\n").unwrap();
    let add = env.run(&["config", "add", "~/.demo"]);
    assert!(add.status.success(), "{}", text(&add));
    fs::write(src.join("dot_demo"), "v2\n").unwrap();

    // `mo config diff` must match real `chezmoi diff`
    let mo_diff = env.run(&["config", "diff", "~/.demo"]);
    assert!(mo_diff.status.success(), "{}", text(&mo_diff));
    assert!(stdout(&mo_diff).contains("-v1") && stdout(&mo_diff).contains("+v2"));

    // Clean apply updates target to v2
    let apply = env.run(&["config", "apply", "~/.demo"]);
    assert!(apply.status.success(), "{}", text(&apply));
    assert_eq!(fs::read_to_string(env.home.join(".demo")).unwrap(), "v2\n");

    // Prompt-level Ctrl+C (`\x03`) on drifted file: chezmoi exits 0, direct mo exits 0, target retains drift
    fs::write(env.home.join(".demo"), "local-drift\n").unwrap();
    fs::write(src.join("dot_demo"), "source-v3\n").unwrap();
    let mut mo = env.mo();
    mo.args(["config", "apply", "~/.demo"]);
    let ctrl_c_out = common::interrupt_foreground(&mo, InterruptAt::Prompt("has changed"), 0);
    assert!(ctrl_c_out.status.success(), "{}", text(&ctrl_c_out));
    assert_eq!(
        fs::read_to_string(env.home.join(".demo")).unwrap(),
        "local-drift\n"
    );
}

#[test]
fn review_regressions_json_preview_locale_keys_effect_and_exit_codes() {
    let env = TestEnv::new("cfg-review-regs");
    let src = env.root.join("chezmoi-src");
    let log = install_fake_chezmoi(&env, &env.home, &src);
    fs::write(src.join("dot_demo"), "v1\n").unwrap();
    fs::write(env.home.join(".demo"), "initial\n").unwrap();
    fs::create_dir_all(src.join("dot_dir")).unwrap();
    fs::create_dir_all(env.home.join(".dir")).unwrap();

    // #1 + #11: `config apply --json` performs zero writes and emits preview JSON with argv/cwd/env_diff/scope.
    let json_apply = env.run(&["config", "apply", "~/.demo", "--json"]);
    assert!(json_apply.status.success(), "{}", text(&json_apply));
    assert_eq!(
        fs::read_to_string(env.home.join(".demo")).unwrap(),
        "initial\n"
    );
    assert!(!log.exists(), "--json must never launch native write");
    let pv: serde_json::Value = serde_json::from_str(&stdout(&json_apply)).unwrap();
    assert_eq!(pv["preview"], true);
    assert!(pv["argv"].as_array().is_some_and(|a| !a.is_empty()));
    assert!(pv["cwd"].is_string() && pv["scope"].is_string() && pv["env_diff"].is_object());

    // #11: `config ls --json` keeps identical English keys across `--lang en` and `--lang zh`;
    // `config show --json` emits valid JSON.
    let ls_en: serde_json::Value = serde_json::from_str(&stdout(
        &env.run(&["config", "ls", "--json", "--lang", "en"]),
    ))
    .unwrap();
    let ls_zh: serde_json::Value = serde_json::from_str(&stdout(
        &env.run(&["config", "ls", "--json", "--lang", "zh"]),
    ))
    .unwrap();
    assert_eq!(
        ls_en[0].as_object().unwrap().keys().collect::<Vec<_>>(),
        ls_zh[0].as_object().unwrap().keys().collect::<Vec<_>>(),
        "JSON keys must not vary with locale"
    );
    assert!(ls_zh[0].get("Home path").is_some() && ls_zh[0].get("Diff").is_some());
    let show_json = env.run(&["config", "show", "~/.demo", "--json"]);
    assert!(show_json.status.success(), "{}", text(&show_json));
    let show_val: serde_json::Value = serde_json::from_str(&stdout(&show_json)).unwrap();
    assert_eq!(show_val["path"], "~/.demo");

    // #10: directory apply exits 4.
    let dir_apply = env.run(&["config", "apply", "~/.dir"]);
    assert_eq!(dir_apply.status.code(), Some(4), "{}", text(&dir_apply));
    assert!(!log.exists());

    // #9: applying changed file reports `· change observed ·`, re-applying clean file reports `no change observed`,
    // and applying modified file alongside an unrelated template still reports `· change observed ·`.
    let first = env.run(&["config", "apply", "~/.demo"]);
    assert!(first.status.success(), "{}", text(&first));
    assert!(
        text(&first).contains("· change observed ·")
            && !text(&first).contains("no change observed"),
        "{}",
        text(&first)
    );
    assert_eq!(fs::read_to_string(env.home.join(".demo")).unwrap(), "v1\n");
    let second = env.run(&["config", "apply", "~/.demo"]);
    assert!(second.status.success(), "{}", text(&second));
    assert!(
        text(&second).contains("no change observed"),
        "{}",
        text(&second)
    );
    fs::write(src.join("dot_other.tmpl"), "{{ .chezmoi.os }}\n").unwrap();
    fs::write(src.join("dot_demo"), "v2\n").unwrap();
    let third = env.run(&["config", "apply", "~/.demo"]);
    assert!(third.status.success(), "{}", text(&third));
    assert!(
        text(&third).contains("· change observed ·")
            && !text(&third).contains("no change observed"),
        "{}",
        text(&third)
    );
    assert_eq!(fs::read_to_string(env.home.join(".demo")).unwrap(), "v2\n");
}

const R2_CHEZMOI_SH: &str = r#"#!/bin/sh
dest=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    --destination) dest="$2"; shift 2 ;;
    --color=*|--no-pager|--exclude=*|--path-style=*|--nul-path-separator|--use-builtin-diff|--recursive=*|--include=*) shift ;;
    *) break ;;
  esac
done
case "$1" in
  source-path)
    shift; [ "$1" = "--" ] && shift
    if [ -z "$1" ]; then printf '%s\n' "$HOME/src"
    elif [ "$1" = "$HOME/.demo" ]; then printf '%s\n' "$HOME/src/dot_demo"
    elif [ "$1" = "$HOME/.dir/a.txt" ]; then printf '%s\n' "$HOME/src/dot_dir/a.txt"
    elif [ "$1" = "$HOME/.dir/b.txt" ]; then printf '%s\n' "$HOME/src/dot_dir/b.txt"
    fi ;;
  target-path) printf '%s\n' "$HOME" ;;
  managed)
    if printf '%s' "$*" | grep -q dirs; then printf '%s\0' "$HOME/.dir"
    else printf '%s\0%s\0%s\0' "$HOME/.demo" "$HOME/.dir/a.txt" "$HOME/.dir/b.txt"
    fi ;;
  status) printf ' M %s\n' "$HOME/.demo" ;;
  apply) chmod 0600 "$HOME/.demo" ;;
  re-add)
    cp "$HOME/.dir/a.txt" "$HOME/src/dot_dir/a.txt"
    cp "$HOME/.dir/b.txt" "$HOME/src/dot_dir/b.txt" ;;
esac
"#;

#[test]
fn round2_regressions_dir_readd_mode_change_missing_chezmoi_and_json_action() {
    let env = TestEnv::new("round2");
    let src = env.home.join("src");
    fs::create_dir_all(src.join("dot_dir")).unwrap();
    fs::write(src.join("dot_demo"), "same\n").unwrap();
    fs::write(src.join("dot_dir/a.txt"), "a1\n").unwrap();
    fs::write(src.join("dot_dir/b.txt"), "b1\n").unwrap();
    fs::write(env.home.join(".demo"), "same\n").unwrap();
    fs::set_permissions(env.home.join(".demo"), fs::Permissions::from_mode(0o644)).unwrap();
    fs::create_dir_all(env.home.join(".dir")).unwrap();
    fs::write(env.home.join(".dir/a.txt"), "a2\n").unwrap();
    fs::write(env.home.join(".dir/b.txt"), "b2\n").unwrap();
    env.write_exec("bin/chezmoi", R2_CHEZMOI_SH);

    // P1 #6: directory `re-add` preview shows directory scope (not single-file) and readback detects source updates.
    let pv = env.run(&["config", "re-add", "~/.dir", "--preview"]);
    assert!(pv.status.success(), "{}", text(&pv));
    assert!(
        !stdout(&pv).contains("single-file scope"),
        "directory re-add must not claim single-file scope:\n{}",
        text(&pv)
    );
    let ra = env.run(&["config", "re-add", "~/.dir"]);
    assert!(ra.status.success(), "{}", text(&ra));
    assert!(
        text(&ra).contains("· change observed ·") && !text(&ra).contains("no change observed"),
        "directory re-add must detect updated source files:\n{}",
        text(&ra)
    );

    // P2 #15: apply that changes only file permissions (0644 -> 0600) reports `· change observed ·`.
    let ap = env.run(&["config", "apply", "~/.demo"]);
    assert!(ap.status.success(), "{}", text(&ap));
    assert!(
        text(&ap).contains("· change observed ·") && !text(&ap).contains("no change observed"),
        "permission-only apply must report change observed:\n{}",
        text(&ap)
    );

    // P2 #12: JSON preview `action` stays stable English under `--lang zh` (matches `--lang en`).
    let jp_en = env.run(&[
        "config",
        "apply",
        "~/.demo",
        "--preview",
        "--json",
        "--lang",
        "en",
    ]);
    let jp_zh = env.run(&[
        "config",
        "apply",
        "~/.demo",
        "--preview",
        "--json",
        "--lang",
        "zh",
    ]);
    assert!(
        jp_en.status.success() && jp_zh.status.success(),
        "{}{}",
        text(&jp_en),
        text(&jp_zh)
    );
    let je: serde_json::Value = serde_json::from_str(&stdout(&jp_en)).unwrap();
    let jz: serde_json::Value = serde_json::from_str(&stdout(&jp_zh)).unwrap();
    assert_eq!(
        jz["action"], "Apply",
        "JSON action must be stable English: {jz}"
    );
    assert_eq!(
        jz["action"], je["action"],
        "JSON action must not vary with locale"
    );

    // P2 #14: missing `chezmoi` in PATH exits 6.
    let miss = Command::new(env!("CARGO_BIN_EXE_macops"))
        .args(["config", "ls"])
        .env("HOME", &env.home)
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap();
    assert_eq!(
        miss.status.code(),
        Some(6),
        "missing chezmoi must exit 6:\n{}",
        text(&miss)
    );
}

const R3_CHEZMOI_SH: &str = r#"#!/bin/sh
set -eu
dest=$(cat "$R3_DEST_FILE")
src="$HOME/src"
printf '%s\n' "$*" >> "$R3_CALL_LOG"
while [ "$#" -gt 0 ]; do
  case "$1" in
    --destination) shift 2 ;;
    --color=*|--no-pager|--exclude=*|--path-style=*|--nul-path-separator|--use-builtin-diff|--recursive=*|--include=*) shift ;;
    *) break ;;
  esac
done
sub="$1"; shift
[ "${1:-}" = "--" ] && shift
case "$sub" in
  source-path)
    if [ "$#" -eq 0 ]; then printf '%s\n' "$src"; exit 0; fi
    for p in "$@"; do
      if [ "$p" = "$HOME/.demo" ]; then
        if [ -f "$src/executable_dot_demo" ]; then printf '%s\n' "$src/executable_dot_demo"
        else printf '%s\n' "$src/private_dot_demo"; fi
      else
        b=$(basename "$p")
        if [ "$b" = "f00.txt" ] && [ -f "$src/dot_dir/executable_f00.txt" ]; then
          printf '%s\n' "$src/dot_dir/executable_f00.txt"
        else printf '%s\n' "$src/dot_dir/$b"; fi
      fi
    done ;;
  target-path) printf '%s\n' "$dest" ;;
  managed)
    if printf '%s' "$*" | grep -q "dirs" || [ "${1:-}" = "$HOME/.dir" ]; then
      if [ "${1:-}" = "$HOME/.dir" ]; then
        for i in $(seq -w 0 19); do printf '%s\0' "$HOME/.dir/f$i.txt"; done
      else printf '%s\0' "$HOME/.dir"; fi
    else
      printf '%s\0' "$HOME/.demo"
      for i in $(seq -w 0 19); do printf '%s\0' "$HOME/.dir/f$i.txt"; done
    fi ;;
  status) true ;;
  re-add)
    if [ "$1" = "$HOME/.demo" ]; then mv "$src/private_dot_demo" "$src/executable_dot_demo"
    else mv "$src/dot_dir/f00.txt" "$src/dot_dir/executable_f00.txt"; fi ;;
  forget) printf '%s\n' "$R3_ALT_DEST" > "$R3_DEST_FILE" ;;
esac
"#;

#[test]
fn round3_p1_12_p2_14_destdir_change_attr_rename_and_batched_dir_readd() {
    let env = TestEnv::new("cfg-r3");
    let src = env.home.join("src");
    let alt_dest = env.root.join("alt-dest");
    fs::create_dir_all(src.join("dot_dir")).unwrap();
    fs::create_dir_all(env.home.join(".dir")).unwrap();
    fs::create_dir_all(&alt_dest).unwrap();
    fs::write(src.join("private_dot_demo"), "same\n").unwrap();
    fs::write(env.home.join(".demo"), "same\n").unwrap();
    for i in 0..20 {
        fs::write(src.join(format!("dot_dir/f{i:02}.txt")), "x\n").unwrap();
        fs::write(env.home.join(format!(".dir/f{i:02}.txt")), "x\n").unwrap();
    }
    let dest_file = env.root.join("dest.txt");
    let call_log = env.root.join("cz-calls.log");
    fs::write(&dest_file, format!("{}\n", env.home.display())).unwrap();
    env.write_exec("bin/chezmoi", R3_CHEZMOI_SH);
    let run_cz = |args: &[&str]| {
        env.mo()
            .env("R3_DEST_FILE", &dest_file)
            .env("R3_CALL_LOG", &call_log)
            .env("R3_ALT_DEST", &alt_dest)
            .args(args)
            .output()
            .unwrap()
    };

    // P2 #14a: single-file `re-add` attribute filename rename (`private_dot_demo` -> `executable_dot_demo`) reports change.
    let r1 = run_cz(&["config", "re-add", "~/.demo"]);
    assert!(r1.status.success(), "{}", text(&r1));
    assert!(
        text(&r1).contains("· change observed ·") && !text(&r1).contains("no change observed"),
        "{}",
        text(&r1)
    );

    // P2 #14b + Perf: dir `re-add` with 20 files detects attribute rename AND uses batched `source-path` (constant calls).
    let _ = fs::remove_file(&call_log);
    let r2 = run_cz(&["config", "re-add", "~/.dir"]);
    assert!(r2.status.success(), "{}", text(&r2));
    assert!(
        text(&r2).contains("· change observed ·") && !text(&r2).contains("no change observed"),
        "{}",
        text(&r2)
    );
    let calls = fs::read_to_string(&call_log).unwrap().lines().count();
    assert!(
        calls <= 22,
        "20-file dir re-add must batch source-path (got {calls} chezmoi calls)"
    );

    // P1 #12: `forget` exits 0 while `destDir` changes -> readback MUST exit 5 (`readback unverified`), NOT `Forgotten`.
    let fg = run_cz(&["config", "forget", "~/.demo"]);
    assert_eq!(fg.status.code(), Some(5), "{}", text(&fg));
    assert!(
        text(&fg).contains("readback unverified") && !text(&fg).contains("Forgotten"),
        "{}",
        text(&fg)
    );
}

#[test]
fn round4_p1_14_destdir_child_to_parent_on_no_and_yes_kills_mutation4() {
    let env = TestEnv::new("cfg-r4-dest");
    let sub = env.home.join("sub");
    let src = env.home.join("src");
    fs::create_dir_all(&sub).unwrap();
    fs::create_dir_all(&src).unwrap();
    let target = sub.join(".demo");
    fs::write(&target, "same\n").unwrap();
    fs::write(src.join("dot_demo"), "same\n").unwrap();
    let dest_file = env.root.join("dest.txt");
    let mode_file = env.root.join("mode.txt");
    env.write_exec(
        "bin/chezmoi",
        &format!(
            r#"#!/bin/sh
set -eu
dest=$(cat '{df}')
src="$HOME/src"
while [ "$#" -gt 0 ]; do
  case "$1" in
    --destination) shift 2 ;;
    --color=*|--no-pager|--exclude=*|--path-style=*|--nul-path-separator|--use-builtin-diff|--recursive=*|--include=*) shift ;;
    *) break ;;
  esac
done
sub="$1"; shift
[ "${{1:-}}" = "--" ] && shift
case "$sub" in
  source-path)
    if [ "$#" -eq 0 ]; then printf '%s\n' "$src"
    elif [ -f "$src/dot_demo" ]; then printf '%s\n' "$src/dot_demo"
    else exit 1; fi ;;
  target-path) printf '%s\n' "$dest" ;;
  managed) [ -f "$src/dot_demo" ] && printf '%s\0' '{tgt}' || true ;;
  status) true ;;
  forget)
    printf '%s\n' "$HOME" > '{df}'
    if [ "$(cat '{mf}')" = "yes" ]; then rm -f "$src/dot_demo"; fi ;;
esac
"#,
            df = dest_file.display(),
            mf = mode_file.display(),
            tgt = target.display(),
        ),
    );
    let tgt_s = target.to_str().unwrap();

    // Case 1 (kills Mutation 4): `destDir` moves from child `~/sub` to parent `~` (target stays under new root)
    // and user answers `no` (source still exists) -> MUST exit 5 (`readback unverified`), NOT exit 0!
    fs::write(&dest_file, format!("{}\n", sub.display())).unwrap();
    fs::write(&mode_file, "no").unwrap();
    let no = env.mo().args(["config", "forget", tgt_s]).output().unwrap();
    assert_eq!(no.status.code(), Some(5), "{}", text(&no));
    assert!(
        text(&no).contains("readback unverified") && !text(&no).contains("nothing was written"),
        "{}",
        text(&no)
    );

    // Case 2 (#14): `destDir` moves from child `~/sub` to parent `~` and user answers `yes` (source removed)
    // -> MUST exit 5 and MUST NOT claim `nothing was written`!
    fs::write(&dest_file, format!("{}\n", sub.display())).unwrap();
    fs::write(&mode_file, "yes").unwrap();
    let yes = env.mo().args(["config", "forget", tgt_s]).output().unwrap();
    assert_eq!(yes.status.code(), Some(5), "{}", text(&yes));
    let out = text(&yes);
    assert!(
        out.contains("readback unverified")
            && !out.contains("nothing was written")
            && !out.contains("未执行写入"),
        "{out}"
    );
}

#[test]
fn failed_queries_do_not_write_native_fragments_to_json() {
    let env = TestEnv::new("config-json");
    env.write_exec(
        "bin/chezmoi",
        r#"#!/bin/sh
case "$*" in *" apply "*) echo write >> "$HOME/log";; esac
printf 'catalog partial'
echo 'read failed' >&2
exit 17
"#,
    );
    for args in [&["ls"][..], &["show", "~/.demo"], &["apply", "~/.demo"]] {
        for fmt in [&["--json"][..], &["--format", "json"]] {
            let out = env
                .mo()
                .arg("config")
                .args(args)
                .args(fmt)
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(17), "{}", text(&out));
            assert!(out.stdout.is_empty(), "{}", text(&out));
            assert!(
                stderr(&out).contains("catalog partial") && stderr(&out).contains("read failed")
            );
        }
    }
    assert!(!env.home.join("log").exists());
    let plain = env.run(&["config", "ls"]);
    assert_eq!(plain.status.code(), Some(17));
    assert_eq!(stdout(&plain), "catalog partial");
    assert!(stderr(&plain).contains("read failed"));
}

#[test]
fn final_printed_command_roundtrips_the_same_argv_as_json_and_handoff() {
    let env = TestEnv::new("config-quote");
    env.write("source/input", "chosen");
    env.write_exec(
        "bin/chezmoi",
        r#"#!/bin/sh
set -eu
case " $* " in
 *" apply "*) printf '%s\0' "$@" >> "$HOME/log";;
 *" source-path -- "*) echo "$HOME/../source/input";;
 *" source-path "*) echo "$HOME/../source";;
 *" target-path "*) echo "$HOME";;
 *" managed --include=files "*) printf '%s\0' "$FILE";;
 *" managed --include=dirs "*|*" status "*) ;;
 *) echo "Unexpected $*" >&2; exit 93;;
esac
"#,
    );
    let log = env.home.join("log");
    for name in [
        "demo\tfile",
        r"demo\tfile",
        "demo\nfile",
        r"demo\nfile",
        "a\u{202e}b",
        "-quoted 'tab\t中e\u{301}",
        "trailing ' ",
    ] {
        let file = env.home.join(name);
        let path = file.to_str().unwrap();
        let run = |mode: &[&str]| {
            env.mo()
                .env("FILE", path)
                .args(["config", "apply", path])
                .args(mode)
                .output()
                .unwrap()
        };
        let pv = run(&["--preview"]);
        assert!(pv.status.success(), "{}", text(&pv));
        let rendered = stdout(&pv);
        let cmd = rendered
            .lines()
            .find(|l| l.starts_with("chezmoi "))
            .unwrap();
        assert!(!cmd.contains(['\t', '\r', '\u{202e}']));
        let json = run(&["--json"]);
        let doc: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
        let argv = doc["argv"].as_array().unwrap();
        assert_eq!(argv.last().unwrap(), path);
        let bytes: Vec<_> = argv[1..]
            .iter()
            .flat_map(|v| v.as_str().unwrap().bytes().chain([0]))
            .collect();
        assert!(!log.exists());
        for (shell, flags) in [
            ("/bin/zsh", &["-f"][..]),
            ("/bin/bash", &["--noprofile", "--norc"][..]),
        ] {
            let out = Command::new(shell)
                .env_clear()
                .env("PATH", &env.bin)
                .env("HOME", &env.home)
                .args(flags)
                .arg("-c")
                .arg(cmd)
                .output()
                .unwrap();
            assert!(out.status.success(), "{shell} {cmd} {}", text(&out));
            assert_eq!(fs::read(&log).unwrap(), bytes, "{shell} {cmd}");
            fs::remove_file(&log).unwrap();
        }
        let out = run(&[]);
        assert!(out.status.success(), "{}", text(&out));
        assert_eq!(fs::read(&log).unwrap(), bytes);
        fs::remove_file(&log).unwrap();
    }
}

#[test]
#[ignore = "native"]
fn native_chezmoi_copied_preview_applies_only_the_selected_control_character_path() {
    let chezmoi = find_native_tool("chezmoi");
    for (a, b) in [("demo\tfile", r"demo\tfile"), ("demo\nfile", r"demo\nfile")] {
        let env = TestEnv::new("config-native-quote");
        let src = env.root.join("src");
        fs::create_dir(&src).unwrap();
        fs::write(src.join(a), "chosen\n").unwrap();
        fs::write(src.join(b), "neighbor\n").unwrap();
        symlink(&chezmoi, env.bin.join("chezmoi")).unwrap();
        env.write(
            "xdg/config/chezmoi/chezmoi.toml",
            &format!("sourceDir = \"{}\"\n", src.display()),
        );
        let file = env.home.join(a);
        let pv = env.run(&["config", "apply", file.to_str().unwrap(), "--preview"]);
        assert!(pv.status.success(), "{}", text(&pv));
        assert!(!file.exists() && !env.home.join(b).exists());
        let rendered = stdout(&pv);
        let cmd = rendered
            .lines()
            .find(|l| l.starts_with("chezmoi "))
            .unwrap();
        let mut sh = Command::new("/bin/zsh");
        sh.env_clear();
        for (k, v) in env.mo().get_envs() {
            if let Some(v) = v {
                sh.env(k, v);
            }
        }
        let out = sh
            .current_dir(&env.home)
            .args(["-f", "-c", cmd])
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out));
        assert_eq!(fs::read_to_string(&file).unwrap(), "chosen\n");
        assert!(!env.home.join(b).exists());
    }
}

#[path = "common/property.rs"]
pub mod property;

#[test]
fn prop_config_list_and_basename_use_the_same_unique_scoped_paths() {
    use std::fmt::Write as _;
    property::check_prop(
        "managed path index",
        1004,
        14,
        |r| (r.range(10000), (r.range(8), r.bool())),
        |(id, (count, zh))| {
            let env = TestEnv::new("index");
            env.write("source/data", "source");
            env.write_exec(
                "bin/chezmoi",
                r#"#!/bin/sh
case " $* " in
 *" source-path -- "*) echo "$HOME/../source/data";;
 *" source-path "*) echo "$HOME/../source";;
 *" target-path "*) echo "$HOME";;
 *" managed --include=files "*) cat "$HOME/../files";;
 *" managed --include=dirs "*) printf '%s\0' "$HOME/a" "$HOME";;
 *" status "*) ;;
 *) echo "$*" >> "$HOME/log"; exit 97;;
esac
"#,
            );
            let name = format!("文 件-{id}");
            let mut expected = vec!["a".to_string(), "a.b".into(), "a/b".into()];
            expected.extend((0..*count).map(|n| format!("d{n}/{name}")));
            let mut paths = String::from("/outside\0");
            for rel in expected.iter().rev() {
                let h = env.home.display();
                write!(paths, "{h}/{rel}\0{h}/./tmp/../{rel}\0").unwrap();
            }
            env.write("files", &paths);
            let lang = if *zh { "zh" } else { "en" };
            let list = env.run(&["config", "ls", "--json", "--lang", lang]);
            let rows: Vec<serde_json::Value> =
                serde_json::from_slice(&list.stdout).map_err(|_| text(&list))?;
            let matches = rows
                .iter()
                .zip(&expected)
                .all(|(row, p)| row["Home path"] == format!("~/{p}") && row["Diff"].is_string());
            let out = env.run(&["config", "apply", &name, "--json", "--lang", lang]);
            let ok = match count {
                0 => out.status.code() == Some(4),
                1 => {
                    let v: serde_json::Value =
                        serde_json::from_slice(&out.stdout).map_err(|_| text(&out))?;
                    out.status.success() && v["id"] == format!("d0/{name}") && v["preview"] == true
                }
                _ => out.status.code() == Some(3),
            };
            if !list.status.success()
                || rows.len() != expected.len()
                || !matches
                || !ok
                || env.home.join("log").exists()
            {
                return Err(format!("{} {}", text(&list), text(&out)));
            }
            Ok(())
        },
    );
}

#[test]
fn prop_config_readback_is_scoped_to_the_written_file_and_original_root() {
    property::check_prop(
        "file effect and readback",
        1005,
        12,
        |r| (r.range(9999), (r.range(4), r.range(80))),
        |(id, (effect, failure))| {
            let env = TestEnv::new("cfg-effect");
            let name = format!("item {id}'{{scope}}");
            let target = env.write(&format!("home/sub/{name}"), "v1");
            fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
            let src = env.write("source/record", "v1");
            let neighbor = env.write("home/sub/other", "unchanged");
            env.write_exec("bin/chezmoi", r#"#!/bin/sh
set -eu
case " $* " in
 *" source-path -- "*) if [ -f "$SRC" ]; then echo "$SRC"; else echo "$SRC.new"; fi;;
 *" source-path "*) echo "$HOME/../source";;
 *" target-path "*) if [ "$E" = 3 ] && [ -f "$HOME/log" ]; then echo "$HOME"; else echo "$HOME/sub"; fi;;
 *" managed --include=files "*) printf '%s\0' "$FILE";;
 *" managed --include=dirs "*) ;;
 *" status "*) if [ -n "${FAIL:-}" ]; then printf 'partial-%s' "$FAIL"; echo failed >&2; exit "$FAIL"; fi;;
 *" apply "*|*" forget "*|*" re-add "*)
    printf '%s\0' "$@" >> "$HOME/log"
    case "$E" in 1) chmod 0600 "$FILE";; 2) mv "$SRC" "$SRC.new";; esac;;
 *) exit 93;;
esac
"#);
            let run = |args: &[&str]| {
                env.mo()
                    .env("SRC", &src)
                    .env("FILE", &target)
                    .env("E", effect.to_string())
                    .arg("config")
                    .args(args)
                    .output()
                    .unwrap()
            };
            let fail = failure + 7;
            let bad = env
                .mo()
                .env("E", "0")
                .env("FILE", &target)
                .env("FAIL", fail.to_string())
                .args(["config", "ls", "--format=json"])
                .output()
                .unwrap();
            if bad.status.code() != i32::try_from(fail).ok()
                || !bad.stdout.is_empty()
                || !stderr(&bad).contains(&format!("partial-{fail}"))
            {
                return Err(text(&bad));
            }
            let verb = ["apply", "apply", "re-add", "forget"][*effect];
            let path = target.to_str().unwrap();
            let log = env.home.join("log");
            let preview = run(&[verb, path, "--json"]);
            let json: serde_json::Value =
                serde_json::from_slice(&preview.stdout).map_err(|_| text(&preview))?;
            if log.exists()
                || json["id"] != name.as_str()
                || json["argv"].as_array().unwrap().last().unwrap() != path
            {
                return Err(text(&preview));
            }
            let out = run(&[verb, path]);
            let expected: Vec<_> = json["argv"].as_array().unwrap()[1..]
                .iter()
                .flat_map(|x| x.as_str().unwrap().bytes().chain([0]))
                .collect();
            let msg = text(&out);
            let ok = match effect {
                0 => msg.contains("no change observed"),
                1 | 2 => msg.contains("· change observed ·"),
                _ => msg.contains("readback unverified") && !msg.contains("nothing was written"),
            };
            if !ok
                || !msg.contains(&name)
                || out.status.code() != Some(if *effect == 3 { 5 } else { 0 })
                || fs::read(log).unwrap_or_default() != expected
                || fs::read(neighbor).unwrap() != b"unchanged"
            {
                return Err(msg);
            }
            Ok(())
        },
    );
}

#[test]
fn prop_directory_readd_tracks_any_renamed_member_and_scope() {
    property::check_prop(
        "re-add directory",
        1018,
        6,
        |r| (r.range(20), r.range(1000)),
        |(idx, payload)| {
            let env = TestEnv::new("readd-dir");
            let file = format!("f{idx:02}.txt");
            let dest = env.write("dest", env.home.to_str().unwrap());
            let log = env.root.join("log");
            for i in 0..20 {
                let body = format!("{i}={payload}");
                env.write(&format!("home/.dir/f{i:02}.txt"), &body);
                env.write(&format!("home/src/dot_dir/f{i:02}.txt"), &body);
            }
            env.write_exec("bin/chezmoi", &R3_CHEZMOI_SH.replace("f00.txt", &file));
            let run = |json: bool| {
                let mut cmd = env.mo();
                cmd.env("R3_DEST_FILE", &dest)
                    .env("R3_CALL_LOG", &log)
                    .args(["config", "re-add", "~/.dir"]);
                if json {
                    cmd.arg("--json");
                }
                cmd.output().unwrap()
            };
            let pv = run(true);
            let doc: serde_json::Value =
                serde_json::from_slice(&pv.stdout).map_err(|_| text(&pv))?;
            let changed = env.home.join(format!("src/dot_dir/executable_{file}"));
            if !pv.status.success()
                || !doc["impact"]
                    .as_str()
                    .is_some_and(|s| s.contains("directory"))
                || changed.exists()
            {
                return Err(text(&pv));
            }
            fs::write(&log, "").unwrap();
            let out = run(false);
            let calls = fs::read_to_string(&log).unwrap();
            if !out.status.success()
                || !stdout(&out).contains("· change observed ·")
                || !changed.is_file()
                || calls.lines().count() > 22
            {
                return Err(format!("{}\n{calls}", text(&out)));
            }
            Ok(())
        },
    );
}

#[test]
fn prop_config_rejects_directories_and_preserves_signal_and_detail_path() {
    property::check_prop(
        "config target and signal",
        1024,
        4,
        |r| (r.range(9876), r.bool()),
        |(n, zh)| {
            let (env, writes) = apply_fixture("cfg-signal");
            let name = format!("file-{n}");
            let folder = format!("dir-{n}");
            let path = format!("~/{name}");
            let dir_path = format!("~/{folder}");
            env.write(&format!("source/{name}"), "source");
            env.write(&format!("source/{folder}/other"), "neighbor");
            env.write(&format!("home/{name}"), "old");
            let lang = if *zh { "zh" } else { "en" };
            let detail = env.run(&["config", "show", &path, "--lang", lang, "--json"]);
            let doc: serde_json::Value =
                serde_json::from_slice(&detail.stdout).map_err(|_| text(&detail))?;
            if !detail.status.success() || doc["path"] != path {
                return Err(text(&detail));
            }
            for args in [vec!["config", "apply", &dir_path], vec!["config", "apply"]] {
                let denied = env.run(&args);
                if denied.status.code() != Some(4) || writes.exists() {
                    return Err(text(&denied));
                }
            }
            let missing = env
                .mo()
                .env("PATH", "/usr/bin:/bin")
                .args(["config", "apply", &path])
                .output()
                .unwrap();
            if missing.status.code() != Some(6) || writes.exists() {
                return Err(text(&missing));
            }
            let mut mo = env.mo();
            mo.args(["config", "apply", &path])
                .env("FAKE_WAIT_FOR_INTERRUPT", "1")
                .env("FAKE_STATUS_LOG", &writes);
            let out =
                common::interrupt_foreground(&mo, InterruptAt::Running("native apply ready"), 130);
            let log = fs::read_to_string(writes).map_err(|_| text(&out))?;
            let applied = format!(
                "apply --include=files --recursive=false -- {}/{}",
                env.home.display(),
                name
            );
            if !out.status.success()
                || log
                    .lines()
                    .filter(|l| l.starts_with("apply "))
                    .ne([&applied[..]])
                || !log
                    .lines()
                    .skip_while(|l| *l != applied)
                    .any(|l| l.starts_with("status ") && l.ends_with(&name))
            {
                return Err(format!("{} {log}", text(&out)));
            }
            Ok(())
        },
    );
}

#[test]
fn prop_config_directory_actions_match_direct_previews_and_require_membership() {
    property::check_prop(
        "config directory actions",
        1025,
        4,
        |r| (r.range(9999), r.bool()),
        |(n, zh)| {
            let (env, writes) = apply_fixture("directory-actions");
            let path = format!("~/dir-{n}");
            env.write(&format!("home/dir-{n}/local"), "keep");
            let lang = if *zh { "zh" } else { "en" };
            for managed in [false, true] {
                if managed {
                    env.write(&format!("source/dir-{n}/local"), "source");
                }
                let out = env.run(&["--lang", lang, "config", "show", &path, "--json"]);
                let doc: serde_json::Value =
                    serde_json::from_slice(&out.stdout).map_err(|_| text(&out))?;
                let actions = doc["actions"].as_array().ok_or_else(|| text(&out))?;
                if !out.status.success() || doc["managed"] != managed || doc["kind"] != "dir" {
                    return Err(text(&out));
                }
                for verb in ["apply", "add", "edit", "re-add", "forget"] {
                    let allowed = managed && matches!(verb, "re-add" | "forget");
                    let preview = env.run(&["--lang", lang, "config", verb, &path, "--preview"]);
                    if actions.iter().any(|v| v == verb) != allowed
                        || preview.status.code() != Some(if allowed { 0 } else { 4 })
                        || writes.exists()
                    {
                        return Err(format!("{verb} · {doc} · {}", text(&preview)));
                    }
                }
            }
            Ok(())
        },
    );
}

#[test]
fn s4c_home_alias_to_canonical_dest_supports_all_ops_and_rejects_escapes() {
    let env = TestEnv::new("s4c-home-alias");
    let real_home = env.root.join("real-home");
    let alias_home = env.root.join("alias-home");
    let src = env.root.join("chezmoi-src");
    fs::create_dir_all(&real_home).unwrap();
    symlink(&real_home, &alias_home).unwrap();
    init_git_repo(&src);
    let log = install_fake_chezmoi(&env, &real_home, &src);

    fs::write(src.join("dot_zshrc"), "export MO_S4C=1\n").unwrap();
    fs::create_dir_all(src.join("mydir")).unwrap();
    fs::write(src.join("mydir/file"), "inside\n").unwrap();
    fs::create_dir_all(real_home.join("mydir")).unwrap();
    fs::write(real_home.join("mydir/file"), "inside\n").unwrap();

    let run = |args: &[&str]| {
        env.mo()
            .env("HOME", &alias_home)
            .args(args)
            .output()
            .unwrap()
    };

    let show = run(&["config", "show", "~/.zshrc"]);
    assert!(show.status.success(), "show ~/.zshrc:\n{}", text(&show));
    let show_abs = run(&[
        "config",
        "show",
        alias_home.join(".zshrc").to_str().unwrap(),
    ]);
    assert!(
        show_abs.status.success(),
        "show $HOME/.zshrc:\n{}",
        text(&show_abs)
    );

    for verb in ["apply", "edit", "re-add", "forget"] {
        let prev = run(&["config", verb, "~/.zshrc", "--preview"]);
        assert!(
            prev.status.success(),
            "preview {verb} ~/.zshrc:\n{}",
            text(&prev)
        );
    }
    assert!(!log.exists(), "previews must do 0 writes");

    // Out-of-root and directory apply/edit must be rejected with exit 4 and 0 writes
    for args in [
        &["config", "apply", "~/../escape"][..],
        &["config", "apply", "/etc/hosts"][..],
        &["config", "apply", "~/mydir"][..],
        &["config", "edit", "~/mydir"][..],
    ] {
        let bad = run(args);
        assert_eq!(
            bad.status.code(),
            Some(4),
            "{args:?} must exit 4:\n{}",
            text(&bad)
        );
    }
    assert!(!log.exists(), "refused targets must do 0 writes");

    // Real single-file apply via ~/ alias succeeds and creates file in real_home
    let applied = run(&["config", "apply", "~/.zshrc"]);
    assert!(
        applied.status.success(),
        "apply ~/.zshrc:\n{}",
        text(&applied)
    );
    assert_eq!(
        fs::read_to_string(real_home.join(".zshrc")).unwrap(),
        "export MO_S4C=1\n"
    );

    // Custom non-HOME destDir accessed via a symlink alias to destDir also works
    let custom_real = env.root.join("custom-dest-real");
    let custom_alias = env.root.join("custom-dest-alias");
    fs::create_dir_all(&custom_real).unwrap();
    symlink(&custom_real, &custom_alias).unwrap();
    let show_custom = env
        .mo()
        .env("FAKE_CHEZMOI_DEST", custom_real.canonicalize().unwrap())
        .args([
            "config",
            "show",
            custom_alias.join(".zshrc").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        show_custom.status.success(),
        "custom destDir alias must work:\n{}",
        text(&show_custom)
    );
}

fn install_s4c_forget_chezmoi(env: &TestEnv, src: &Path, flag_file: &Path, count_file: &Path) {
    let script = format!(
        r#"#!/bin/sh
set -eu
dest="{dest}"
src="{src}"
while [ $# -gt 0 ]; do
  case "$1" in
    --destination) dest="$2"; shift 2 ;;
    --destination=*) dest="${{1#--destination=}}"; shift ;;
    --color=*|--no-pager) shift ;;
    *) break ;;
  esac
done
sub="${{1:-}}"
[ $# -gt 0 ] && shift
case "$sub" in
  target-path)
    if [ -f "{flag}" ]; then
      printf '1\n' >> "{cnt}"
      if [ "${{FAIL_AFTER:-0}}" = "1" ]; then
        printf 'dest unreadable\n' >&2
        exit 1
      fi
    fi
    printf '%s\n' "$dest"
    ;;
  source-path)
    if [ $# -eq 0 ]; then printf '%s\n' "$src"; else printf '%s/dot_keep\n' "$src"; fi
    ;;
  managed)
    for a in "$@"; do
      case "$a" in --include=dirs) exit 0 ;; esac
    done
    printf '%s/.keep\0' "$dest"
    ;;
  status) exit 0 ;;
  forget)
    touch "{flag}"
    exit "${{FAKE_FORGET_EXIT:-0}}"
    ;;
  *) exit 2 ;;
esac
"#,
        dest = env.home.display(),
        src = src.display(),
        flag = flag_file.display(),
        cnt = count_file.display(),
    );
    env.write_exec("bin/chezmoi", &script);
}

#[test]
fn s4c_forget_readback_still_managed_vs_unreadable_and_native_exit() {
    let env = TestEnv::new("s4c-forget-readback");
    let src = env.root.join("chezmoi-src");
    init_git_repo(&src);
    fs::write(src.join("dot_keep"), "v1\n").unwrap();
    fs::write(env.home.join(".keep"), "v1\n").unwrap();

    let count_file = env.root.join("read-count");
    let flag_file = env.root.join("did-forget");
    install_s4c_forget_chezmoi(&env, &src, &flag_file, &count_file);

    // 1. Native 0, target still managed -> exit 0, 1 post-write read, never says "Forgotten"
    let still = env.run(&["config", "forget", "~/.keep"]);
    assert_eq!(still.status.code(), Some(0), "{}", text(&still));
    assert_eq!(fs::read_to_string(&count_file).unwrap().lines().count(), 1);
    assert!(
        text(&still).contains("Still managed") && !text(&still).contains("Forgotten"),
        "{}",
        text(&still)
    );
    assert!(env.home.join(".keep").is_file());

    // 2. Native 0, post-write root unreadable -> exit 5, 2 post-write reads, never says "Forgotten"
    let _ = fs::remove_file(&count_file);
    let _ = fs::remove_file(&flag_file);
    let unreadable = env
        .mo()
        .env("FAIL_AFTER", "1")
        .args(["config", "forget", "~/.keep"])
        .output()
        .unwrap();
    assert_eq!(unreadable.status.code(), Some(5), "{}", text(&unreadable));
    assert_eq!(fs::read_to_string(&count_file).unwrap().lines().count(), 2);
    assert!(
        !text(&unreadable).contains("Forgotten"),
        "{}",
        text(&unreadable)
    );

    // 3. Native exit 23 -> exit 23 preserved
    let _ = fs::remove_file(&count_file);
    let _ = fs::remove_file(&flag_file);
    let exit23 = env
        .mo()
        .env("FAKE_FORGET_EXIT", "23")
        .args(["config", "forget", "~/.keep"])
        .output()
        .unwrap();
    assert_eq!(exit23.status.code(), Some(23), "{}", text(&exit23));
}
