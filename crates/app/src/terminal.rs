//! Reusable terminal rendering and input components.

pub(crate) mod operation;
pub mod picker;
pub mod presentation;

use nix::sys::signal::{SigSet, Signal as S};
use nix::sys::termios::{SetArg, Termios, tcgetattr, tcsetattr};
use signal_hook::flag::register_conditional_default as reg_def;
use std::io::{self, IsTerminal as _};
use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

#[derive(Debug)]
struct SignalHold(SigSet);
impl SignalHold {
    fn enter() -> io::Result<Self> {
        let prev = SigSet::thread_get_mask().map_err(io::Error::other)?;
        let sigs = [S::SIGINT, S::SIGTERM, S::SIGHUP, S::SIGQUIT];
        SigSet::from_iter(sigs)
            .thread_block()
            .map_err(io::Error::other)?;
        Ok(Self(prev))
    }
}
impl Drop for SignalHold {
    fn drop(&mut self) {
        let _ = self.0.thread_set_mask();
    }
}
/// Keeps mo alive while the native child handles Ctrl-C.
pub(crate) struct NativeInterrupt(&'static AtomicBool);
impl NativeInterrupt {
    pub(crate) fn enter() -> io::Result<Self> {
        static DEF: OnceLock<io::Result<Arc<AtomicBool>>> = OnceLock::new();
        let init = || {
            let f = Arc::new(AtomicBool::new(true));
            reg_def(signal_hook::consts::SIGINT, Arc::clone(&f))?;
            Ok(f)
        };
        let err = |e: &io::Error| io::Error::new(e.kind(), e.to_string());
        let act = DEF.get_or_init(init).as_ref().map_err(err)?;
        act.store(false, Ordering::SeqCst);
        Ok(Self(act))
    }
}
impl Drop for NativeInterrupt {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}
#[derive(Debug)]
pub(crate) enum HandoffError {
    Start(io::Error),
    Wait(io::Error),
}
struct TermiosGuard(Option<Termios>);
impl Drop for TermiosGuard {
    fn drop(&mut self) {
        if let Some(s) = &self.0 {
            let _ = tcsetattr(io::stdin(), SetArg::TCSANOW, s);
        }
    }
}
/// Hands the terminal to a native child, waits, and restores termios before Ctrl-C default.
pub(crate) fn handoff(cmd: &mut Command, hold_int: bool) -> Result<ExitStatus, HandoffError> {
    let stdin = io::stdin();
    let termios = TermiosGuard(
        stdin
            .is_terminal()
            .then(|| tcgetattr(&stdin).ok())
            .flatten(),
    );
    let need = termios.0.is_some() || hold_int;
    let _int = need
        .then(NativeInterrupt::enter)
        .transpose()
        .map_err(HandoffError::Start)?;
    let _termios = termios;
    match cmd.spawn() {
        Ok(mut child) => child.wait().map_err(HandoffError::Wait),
        Err(e) => Err(HandoffError::Start(e)),
    }
}
