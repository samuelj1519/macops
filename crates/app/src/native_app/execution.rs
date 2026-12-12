use super::{Result, path_text};
use crate::i18n::t;
use crate::util;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{collections::BTreeMap, env, ffi::OsString, fs, process::Command};
pub(super) type Environment = BTreeMap<OsString, OsString>;
pub(super) use crate::util::present;
const PASS: &str = "USER LOGNAME TERM LANG LC_ALL LC_CTYPE \
    XDG_CONFIG_HOME XDG_DATA_HOME XDG_CACHE_HOME XDG_STATE_HOME";
pub(super) fn entries(p: &Path) -> Result<Vec<PathBuf>> {
    let dir = fs::read_dir(p).map_err(|e| e.to_string())?;
    let mut rows: Vec<_> = dir
        .map(|r| r.map(|e| e.path()).map_err(|e| e.to_string()))
        .collect::<Result<_>>()?;
    rows.sort();
    Ok(rows)
}
pub(super) fn absolute(p: &Path) -> Result<&Path> {
    let ok = p.is_absolute() && !p.components().any(|c| c == Component::ParentDir);
    util::ok_or(ok, t("exec.err.abs_no_parent"))?;
    path_text(p).map(|_| p)
}
pub(super) fn physical(p: &Path) -> Result<PathBuf> {
    absolute(p)?;
    if !present(p)? {
        let up = p.parent().ok_or_else(|| t("exec.err.no_parent"))?;
        return Ok(physical(up)?.join(p.file_name().ok_or_else(|| t("exec.err.no_dir_name"))?));
    }
    p.canonicalize().map_err(|e| e.to_string())
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Launch {
    pub(crate) program: PathBuf,
    pub(crate) leading: Vec<String>,
    pub(crate) env: Environment,
}
impl Launch {
    pub(crate) fn direct(program: impl Into<PathBuf>) -> Self {
        Self::with_env(program, Environment::new())
    }
    pub(crate) fn with_env(program: impl Into<PathBuf>, env: Environment) -> Self {
        Self {
            program: program.into(),
            leading: Vec::new(),
            env,
        }
    }
    pub(crate) fn command(&self, cwd: &Path, args: &[String]) -> Command {
        let mut c = Command::new(&self.program);
        c.current_dir(cwd)
            .env_clear()
            .envs(&self.env)
            .args(&self.leading)
            .args(args);
        c
    }
    pub(crate) fn preview(&self, args: &[String]) -> String {
        if self.leading.is_empty() {
            return util::command_line(&self.program, args);
        }
        let parts: Vec<_> = self.leading.iter().chain(args).cloned().collect();
        util::command_line(&self.program, &parts)
    }
}
#[derive(Debug)]
pub(crate) struct Workspace {
    root: PathBuf,
    pub(crate) cwd: PathBuf,
}
impl Workspace {
    pub(crate) fn scratch_dir(&self, name: &str) -> Result<PathBuf> {
        let p = self.root.join("query").join(name);
        fs::create_dir_all(&p).map_err(|e| e.to_string())?;
        Ok(p)
    }
    pub(crate) fn open() -> Result<Self> {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let root = physical(&env::temp_dir())?.join(format!("mo-app.{}-{n}", std::process::id()));
        let mut b = fs::DirBuilder::new();
        b.mode(0o700).create(&root).map_err(|e| e.to_string())?;
        let cwd = root.join("cwd");
        fs::create_dir(&cwd).map_err(|e| e.to_string())?;
        Ok(Self { root, cwd })
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
pub(crate) fn environment(cwd: &Path) -> Result<Environment> {
    let home = env::var_os("HOME").ok_or_else(|| t("exec.err.no_home"))?;
    let ok_h = physical(Path::new(&home))?.is_dir();
    util::ok_or(ok_h, t("exec.err.home_missing"))?;
    let mut out = Environment::from([("HOME".into(), home), ("PWD".into(), cwd.into())]);
    for k in PASS.split_whitespace() {
        if let Some(v) = env::var_os(k) {
            if k.starts_with("XDG_") {
                absolute(Path::new(&v))?;
            }
            out.insert(k.into(), v);
        }
    }
    Ok(out)
}
#[cfg(test)]
#[path = "../../tests/unit/launch.rs"]
mod tests;
