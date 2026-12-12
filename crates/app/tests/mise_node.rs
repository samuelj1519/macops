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

struct PinFixture {
    env: TestEnv,
    data_dir: std::path::PathBuf,
    cfg_dir: std::path::PathBuf,
    global_cfg: std::path::PathBuf,
    src_cfg: std::path::PathBuf,
    write_log: std::path::PathBuf,
}

#[allow(clippy::unwrap_used, reason = "integration test fixture helper")]
impl PinFixture {
    fn new(tag: &str) -> Self {
        use std::os::unix::fs::PermissionsExt as _;
        let env = TestEnv::new(tag);
        let data_dir = env.root.join("xdg/data/mise");
        let cfg_dir = env.home.join(".config/mise");
        let global_cfg = cfg_dir.join("config.toml");
        let chezmoi_src = env.root.join("chezmoi-src");
        let src_cfg = chezmoi_src.join("dot_config/mise/config.toml");

        fs::create_dir_all(&cfg_dir).unwrap();
        fs::create_dir_all(src_cfg.parent().unwrap()).unwrap();
        let claude_dir = data_dir.join("installs/aqua-anthropics-claude-code/2.1.332");
        fs::create_dir_all(&claude_dir).unwrap();
        let claude_bin = claude_dir.join("claude");
        fs::write(&claude_bin, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&claude_bin, fs::Permissions::from_mode(0o755)).unwrap();

        let write_log = env.root.join("mise-pin.log");
        env.write_exec(
            "bin/mise",
            &format!(
                r#"#!/bin/sh
set -eu
cfg="{cfg}"
inst="{inst}"
log="{log}"
req=$(sed -n 's/.*"aqua:anthropics\/claude-code" = "\([^"]*\)".*/\1/p' "$cfg" | head -n 1)
case "$*" in
  *"config ls --json"*) printf '[{{"path":"%s","tools":["aqua:anthropics/claude-code"],"override":false}}]\n' "$cfg" ;;
  *"ls --global --json aqua:anthropics/claude-code"*)
    printf '[{{"source":{{"path":"%s"}},"requested_version":"%s","version":"2.1.332","installed":true,"active":true,"install_path":"%s"}}]\n' "$cfg" "$req" "$inst" ;;
  *"use --global --pin aqua:anthropics/claude-code@"*)
    printf '%s\n' "$*" >> "$log"
    ver=$(printf '%s' "$*" | sed 's/.*@//')
    printf '[tools]\n"aqua:anthropics/claude-code" = "%s"\n' "$ver" > "$cfg" ;;
  *) printf 'unexpected fake mise: %s\n' "$*" >&2; exit 2 ;;
esac
"#,
                cfg = global_cfg.display(),
                inst = claude_dir.display(),
                log = write_log.display(),
            ),
        );
        env.write_exec(
            "bin/chezmoi",
            &format!(
                r#"#!/bin/sh
set -eu
dest="{dest}"
src="{src}"
cfg="{cfg}"
scfg="{scfg}"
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
  source-path)
    if [ $# -eq 0 ]; then printf '%s\n' "$src"
    elif [ -f "$scfg" ]; then printf '%s\n' "$scfg"
    else exit 1; fi ;;
  target-path) printf '%s\n' "$dest" ;;
  managed) case "$*" in *--include=dirs*) ;; *) [ -f "$scfg" ] && printf '%s\0' "$cfg" ;; esac ;;
  diff) [ -f "$scfg" ] && ! cmp -s "$scfg" "$cfg" && diff -u "$cfg" "$scfg" 2>/dev/null || true ;;
  status) [ -f "$scfg" ] && ! cmp -s "$scfg" "$cfg" && printf ' M %s\n' "$cfg" || true ;;
  *) printf 'unexpected fake chezmoi: %s\n' "$sub" >&2; exit 2 ;;
esac
"#,
                dest = env.home.display(),
                src = chezmoi_src.display(),
                cfg = global_cfg.display(),
                scfg = src_cfg.display(),
            ),
        );
        Self {
            env,
            data_dir,
            cfg_dir,
            global_cfg,
            src_cfg,
            write_log,
        }
    }

    fn run_pin(&self) -> std::process::Output {
        self.env
            .mo()
            .env("MISE_DATA_DIR", &self.data_dir)
            .env("MISE_CONFIG_DIR", &self.cfg_dir)
            .env("MISE_GLOBAL_CONFIG_FILE", &self.global_cfg)
            .args([
                "app",
                "pin",
                "--manager",
                "mise",
                "--id",
                "aqua:anthropics/claude-code@2.1.332",
                "--scope",
                "global",
            ])
            .output()
            .unwrap()
    }
}

#[test]
fn a26_claude_global_pin_enforces_clean_chezmoi_diff_and_scoped_readd_hint() {
    // Restored A26 contract test (`mise/claude.rs` + `claude_install.rs`):
    // 1. Dirty `chezmoi` diff on global `config.toml` refuses `pin` with zero mise writes.
    // 2. Clean `chezmoi` diff allows `pin`, invokes `mise ... use --global --pin`, and emits
    //    `mo config re-add` hint ONLY when the file is still managed and newly drifted.
    // 3. Re-pinning to the already-requested version (no new drift) omits the `re-add` hint.
    // 4. Unmanaged `config.toml` refuses `pin` with zero mise writes.
    let fix = PinFixture::new("mise-a26-pin");
    let latest = "[tools]\n\"aqua:anthropics/claude-code\" = \"latest\"\n";
    let pinned = "[tools]\n\"aqua:anthropics/claude-code\" = \"2.1.332\"\n";

    // 1. Dirty chezmoi diff MUST refuse pin with zero writes
    fs::write(&fix.global_cfg, latest).unwrap();
    fs::write(
        &fix.src_cfg,
        "[tools]\n\"aqua:anthropics/claude-code\" = \"2.1.000\"\n",
    )
    .unwrap();
    let dirty = fix.run_pin();
    assert!(!dirty.status.success(), "{}", text(&dirty));
    assert!(
        stderr(&dirty).contains("Targeted chezmoi diff is non-empty"),
        "{}",
        text(&dirty)
    );
    assert!(
        !fix.write_log.exists(),
        "dirty pin must not launch mise use"
    );

    // 2. Clean chezmoi diff succeeds, writes once, and emits `mo config re-add` hint
    fs::write(&fix.src_cfg, latest).unwrap();
    let clean = fix.run_pin();
    assert!(clean.status.success(), "{}", text(&clean));
    let clean_out = stdout(&clean);
    assert!(
        clean_out.contains("use --global --pin aqua:anthropics/claude-code@2.1.332"),
        "{clean_out}"
    );
    assert!(clean_out.contains("mo config re-add"), "{clean_out}");
    assert_eq!(
        fs::read_to_string(&fix.write_log).unwrap().lines().count(),
        1
    );

    // 3. Re-pinning when already at 2.1.332 (clean diff, no new drift) omits `re-add` hint
    fs::write(&fix.src_cfg, pinned).unwrap();
    let same = fix.run_pin();
    assert!(same.status.success(), "{}", text(&same));
    assert!(
        !stdout(&same).contains("mo config re-add"),
        "{}",
        stdout(&same)
    );

    // 4. Unmanaged global config refuses pin with zero additional writes
    fs::remove_file(&fix.src_cfg).unwrap();
    let unmanaged = fix.run_pin();
    assert!(!unmanaged.status.success(), "{}", text(&unmanaged));
    assert_eq!(
        fs::read_to_string(&fix.write_log).unwrap().lines().count(),
        2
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
fn prop_pin_requires_clean_managed_declaration_and_only_hints_on_drift() {
    for mode in ["dirty", "unmanaged", "clean", "pinned"] {
        check_prop(
            mode,
            0xA026,
            2,
            |r| (r.range(100), r.bool()),
            |&(patch, latest)| {
                let fix = PinFixture::new("pin-clean");
                let version = format!("1.0.{patch}");
                let request = match mode {
                    "pinned" => "2.1.332",
                    _ if latest => "latest",
                    _ => &version,
                };
                let declaration =
                    |v: &str| format!("[tools]\n\"aqua:anthropics/claude-code\" = \"{v}\"\n");
                let before = declaration(request);
                fs::write(&fix.global_cfg, &before).unwrap();
                if mode != "unmanaged" {
                    let source = if mode == "dirty" {
                        declaration("0.9.0")
                    } else {
                        before.clone()
                    };
                    fs::write(&fix.src_cfg, source).unwrap();
                }
                let out = fix.run_pin();
                let allowed = matches!(mode, "clean" | "pinned");
                let log = fs::read_to_string(&fix.write_log).unwrap_or_default();
                let after = fs::read_to_string(&fix.global_cfg).unwrap();
                let expected = if allowed {
                    declaration("2.1.332")
                } else {
                    before
                };
                if out.status.success() != allowed
                    || log.lines().count() != usize::from(allowed)
                    || after != expected
                    || stdout(&out).contains("mo config re-add") != (mode == "clean")
                {
                    return Err(format!(
                        "{mode} expected {expected:?}, got {after:?}, log {log:?} {out:?}"
                    ));
                }
                Ok(())
            },
        );
    }
}
