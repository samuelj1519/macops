//! A Codex session owns the selected home and scratch directory through readback.
pub(crate) mod codex;
pub(crate) mod market;

use crate::cli::{MarketCommand, PluginCommand, PluginScope, PluginWriteScope};
use crate::dispatch::{self, Identity};
use crate::i18n::{t, tf1};
use crate::native_app::execution::{Launch, Workspace, environment};
use crate::terminal::operation::stop_code;
use crate::{output, util};
use serde_json::Value;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{ExitCode, Stdio};

const PATH_ALIAS_NOTICE: &str = "WARNING: proceeding, even though we could not create PATH aliases: Operation not permitted (os error 1)";
const MANAGER: &str = "codex-plugin";
type Res<T = ()> = Result<T, String>;
type Io = io::Result<ExitCode>;
type CommandResult<T> = Result<T, (u8, String)>;

fn invalid(message: String) -> (u8, String) {
    (4, message)
}

fn report((code, message): (u8, String)) -> Io {
    stop_code(code, &message)
}

// The original script output has a host column when --host is omitted.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Columns {
    WithHost,
    Codex,
}

fn columns(target: &PluginScope) -> Columns {
    match target.host {
        Some(_) => Columns::Codex,
        None => Columns::WithHost,
    }
}

pub(crate) fn run(cmd: Option<&PluginCommand>) -> Io {
    use PluginCommand::{Install, List, Show, Uninstall};
    match cmd {
        None => codex::list(None, Columns::WithHost),
        Some(List(target)) => codex::list(target.scope.as_deref(), columns(target)),
        Some(Show { id, target }) => codex::view(Some(id), target.scope.as_deref()),
        Some(Install(write)) => codex::mutate(write, codex::Action::Install),
        Some(Uninstall(write)) => codex::mutate(write, codex::Action::Remove),
    }
}

pub(crate) fn run_markets(cmd: Option<&MarketCommand>, ctx: crate::cli::Context<'_>) -> Io {
    use MarketCommand::{Add, List, Refresh, Remove};
    let run = |target: &PluginWriteScope, action| {
        market::run(target.scope.as_deref(), action, target.preview, ctx)
    };
    match cmd {
        None => market::list(None, Columns::WithHost),
        Some(List(target)) => market::list(target.scope.as_deref(), columns(target)),
        Some(Add { source, target }) => run(target, market::Action::Add(source)),
        Some(Refresh { name, target }) => run(target, market::Action::Refresh(name)),
        Some(Remove { name, target }) => run(target, market::Action::Remove(name)),
    }
}

struct Codex {
    home: Identity,
    _workspace: Workspace,
    cwd: PathBuf,
    launch: Res<Launch>,
}

impl Codex {
    fn open(selected: Option<&str>) -> Res<Self> {
        let dir = match selected {
            Some(s) => PathBuf::from(s),
            None => match std::env::var("CODEX_HOME") {
                Ok(s) => PathBuf::from(s),
                Err(std::env::VarError::NotPresent) => dispatch::home()?.path.join(".codex"),
                Err(_) => return Err(t("agent.err.codex_home_invalid").into()),
            },
        };
        let (home, scratch) = (Identity::directory(&dir)?, Workspace::open()?);
        let cwd = scratch.scratch_dir("codex-cwd")?;
        let mut env = environment(&cwd)?;
        env.insert("CODEX_HOME".into(), home.path.as_os_str().to_owned());
        let launch =
            dispatch::executable("codex", &["shims"]).map(|p| Launch::with_env(p.path, env));
        Ok(Self {
            home,
            _workspace: scratch,
            cwd,
            launch,
        })
    }
    fn query(&self, args: &[&str]) -> Res<Value> {
        let launch = self.launch.as_ref().map_err(Clone::clone)?;
        self.check_home()?;
        let cmd: Vec<_> = args.iter().map(|s| (*s).to_owned()).collect();
        let sp_e = |e: io::Error| tf1("codex_plugin.err.query_spawn", "err", &e.to_string());
        let res = launch
            .command(&self.cwd, &cmd)
            .stdin(Stdio::null())
            .output()
            .map_err(sp_e)?;
        let err = String::from_utf8_lossy(&res.stderr);
        let keep = |l: &&str| !l.trim().is_empty() && *l != PATH_ALIAS_NOTICE;
        let sig: Vec<_> = err.lines().filter(keep).collect();
        if !res.status.success() || !sig.is_empty() {
            let clean = output::sanitize(&sig.join(" | "), false);
            return Err(format!("{} · {} · {clean}", args.join(" "), res.status));
        }
        let raw = String::from_utf8(res.stdout).map_err(|_| t("codex_plugin.err.non_utf8"))?;
        util::parse_json_strict(&raw).map_err(|_| t("codex_plugin.err.invalid_json").into())
    }
    fn check_home(&self) -> Res {
        self.home.check()?;
        dispatch::check_leaf(&self.home.path, &self.home.path.join("config.toml"), false)
    }
    fn program(&self) -> CommandResult<&Launch> {
        self.launch.as_ref().map_err(|e| (6, e.clone()))
    }
}

fn read_cfg(home: &Path) -> Option<toml::Value> {
    let cfg = home.join("config.toml");
    dispatch::path_chain(home, &cfg).ok()?;
    let raw = util::read_regular_limited(&cfg, 1 << 20).ok()?;
    toml::from_str::<toml::Value>(&raw).ok()
}
