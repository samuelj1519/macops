#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "shared integration test harness helpers"
)]

use std::{
    env, fs,
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

pub struct TestEnv {
    pub root: PathBuf,
    pub home: PathBuf,
    pub bin: PathBuf,
    pub work: PathBuf,
    pub tmp: PathBuf,
}

impl TestEnv {
    pub fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let raw = env::temp_dir().join(format!(
            "mo-it-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&raw).unwrap();
        let root = fs::canonicalize(&raw).unwrap_or(raw);
        let home = root.join("home");
        let bin = root.join("bin");
        let work = root.join("work");
        let tmp = root.join("tmp");
        for dir in [
            &home,
            &bin,
            &work,
            &tmp,
            &root.join("xdg/config"),
            &root.join("xdg/data"),
            &root.join("xdg/cache"),
            &root.join("xdg/state"),
        ] {
            fs::create_dir_all(dir).unwrap();
        }
        Self {
            root,
            home,
            bin,
            work,
            tmp,
        }
    }

    pub fn write(&self, rel: &str, body: &str) -> PathBuf {
        let path = self.root.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, body).unwrap();
        path
    }

    pub fn write_exec(&self, rel: &str, body: &str) -> PathBuf {
        let path = self.write(rel, body);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    pub fn mo(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_macops"));
        cmd.env_clear()
            .current_dir(&self.work)
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", self.root.join("xdg/config"))
            .env("XDG_DATA_HOME", self.root.join("xdg/data"))
            .env("XDG_CACHE_HOME", self.root.join("xdg/cache"))
            .env("XDG_STATE_HOME", self.root.join("xdg/state"))
            .env("TMPDIR", &self.tmp)
            .env("PATH", format!("{}:/usr/bin:/bin", self.bin.display()))
            .env("NO_COLOR", "1");
        if let Some(profile) = env::var_os("LLVM_PROFILE_FILE") {
            cmd.env("LLVM_PROFILE_FILE", profile);
        }
        cmd
    }

    pub fn run(&self, args: &[&str]) -> Output {
        self.mo().args(args).output().unwrap()
    }

    pub fn run_in(&self, dir: &Path, args: &[&str]) -> Output {
        self.mo().current_dir(dir).args(args).output().unwrap()
    }
}

impl Drop for TestEnv {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

pub fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

pub fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

pub fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn manifest_dir() -> PathBuf {
    env::var_os("CARGO_MANIFEST_DIR")
        .map_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")), PathBuf::from)
}

/// Compiles `tests/fixtures/step6-plugin.c` ONCE per test binary and caches it.
pub fn step6_plugin_binary() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let out = env::temp_dir().join(format!("mo-cached-step6-plugin-{}", std::process::id()));
        let src = manifest_dir().join("tests/fixtures/step6-plugin.c");
        let status = Command::new("/usr/bin/clang")
            .args(["-O1", "-o"])
            .arg(&out)
            .arg(&src)
            .status()
            .expect("compile step6-plugin.c");
        assert!(status.success(), "failed to compile step6-plugin.c");
        out
    })
}

pub fn install_step6_plugin(dest: &Path) {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::copy(step6_plugin_binary(), dest).unwrap();
    fs::set_permissions(dest, fs::Permissions::from_mode(0o755)).unwrap();
}

/// Dynamically resolves an installed host binary for `#[ignore = "native"]` tests.
pub fn find_native_tool(name: &str) -> PathBuf {
    for dir in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"] {
        let candidate = Path::new(dir).join(name);
        if candidate.is_file() {
            return candidate;
        }
    }
    if let Some(paths) = env::var_os("PATH") {
        for dir in env::split_paths(&paths) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    panic!("native host tool `{name}` not found on PATH or /opt/homebrew/bin");
}

pub fn init_git_repo(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    let status = Command::new("/usr/bin/git")
        .args(["init", "-q"])
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(status.success(), "git init failed in {}", dir.display());
}

pub fn lose_native_exit_status(env: &TestEnv, command: &mut Command) {
    let source = env.write("lost-wait.c", include_str!("../fixtures/lost-wait.c"));
    let shim = env.root.join("lost-wait.dylib");
    let result = Command::new("/usr/bin/clang")
        .arg("-dynamiclib")
        .arg(source)
        .arg("-o")
        .arg(&shim)
        .env("TMPDIR", &env.tmp)
        .output()
        .unwrap();
    assert!(result.status.success(), "{}", text(&result));
    command
        .env("DYLD_INSERT_LIBRARIES", shim)
        .env("MO_WAIT_PID", env.root.join("written.pid"));
}

#[derive(Clone, Copy)]
pub enum InterruptAt<'a> {
    Running(&'a str),
    Prompt(&'a str),
}

pub fn interrupt_foreground(command: &Command, at: InterruptAt<'_>, exit_code: i32) -> Output {
    let (mode, ready) = match at {
        InterruptAt::Running(ready) => ("running", ready),
        InterruptAt::Prompt(ready) => ("prompt", ready),
    };
    let script = manifest_dir().join("tests/fixtures/native-interrupt.py");
    let mut driver = Command::new("/usr/bin/python3");
    driver.env_clear();
    for (key, value) in command.get_envs() {
        if let Some(value) = value {
            driver.env(key, value);
        }
    }
    if let Some(cwd) = command.get_current_dir() {
        driver.current_dir(cwd);
    }
    driver
        .env("TERM", "xterm-256color")
        .arg(script)
        .arg(mode)
        .arg(ready)
        .arg(exit_code.to_string())
        .arg(command.get_program())
        .args(command.get_args())
        .output()
        .unwrap()
}
