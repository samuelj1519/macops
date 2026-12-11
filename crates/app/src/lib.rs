mod agent;
mod app;
mod catalog;
mod chezmoi;
mod cli;
mod config;
mod dispatch;
mod help;
pub(crate) mod i18n;
mod mise;
mod native_app;
mod object;
mod output;
mod plugin;
mod skill;
pub mod terminal;
pub(crate) mod util;

use cli::{Cli, Section};
use std::{io, process::ExitCode};

pub fn main_entry() -> ExitCode {
    i18n::init();
    let req = match help::parse() {
        Ok(r) => r,
        Err(c) => return c,
    };
    if let Some(raw) = req.lang.as_deref()
        && i18n::Lang::parse(raw).is_none()
    {
        let msg = i18n::tf(
            "lang.err.invalid",
            &[("value", &output::sanitize(raw, false))],
        );
        let _ = terminal::operation::error(&msg);
        return ExitCode::from(2);
    }
    cli::set_output_format(&req);
    show(&req).unwrap_or_else(|e| {
        let msg = format!("mo · {}", output::sanitize(&e.to_string(), false));
        let _ = terminal::operation::error(&msg);
        ExitCode::FAILURE
    })
}
fn show(req: &Cli) -> io::Result<ExitCode> {
    let (c, p) = (req.caller_dir.as_deref(), req.project_dir.as_deref());
    match &req.section {
        Some(Section::Config(s)) => config::run(s.c.as_ref()),
        Some(Section::App(s)) => app::run(s.c.as_ref(), c, p),
        Some(Section::Agent(s)) => agent::run(s.c.as_ref(), c, p),
        Some(Section::Skill(s)) => skill::run(s.c.as_ref(), c, p),
        Some(Section::Pack(s)) => skill::pack::run(s.c.as_ref(), c, p),
        Some(Section::Plugin(s)) => plugin::run(s.c.as_ref(), c, p),
        Some(Section::Market(s)) => plugin::run_markets(s.c.as_ref(), c, p),
        Some(Section::Lang { value, preview }) => i18n::run(value.as_deref(), *preview),
        None if terminal::presentation::tty() => browse(c, p),
        None => help::stamped().print_help().map(|()| ExitCode::SUCCESS),
    }
}
fn browse(c: Option<&str>, p: Option<&str>) -> io::Result<ExitCode> {
    let cmd = help::localized_root();
    let row = |s: &clap::Command| {
        vec![
            s.get_name().into(),
            s.get_about().map_or_default(ToString::to_string),
        ]
    };
    let rows: Vec<_> = cmd
        .get_subcommands()
        .filter(|s| !s.is_hide_set())
        .map(row)
        .collect();
    let run = |r: &Vec<String>| {
        let _ = match r[0].as_str() {
            "config" => config::run(None)?,
            "app" => app::run(None, c, p)?,
            "agent" => agent::run(None, c, p)?,
            "skill" => skill::run(None, c, p)?,
            "pack" => skill::pack::run(None, c, p)?,
            "plugin" => plugin::run(None, c, p)?,
            "market" => plugin::run_markets(None, c, p)?,
            "lang" => i18n::run(None, false)?,
            _ => ExitCode::SUCCESS,
        };
        Ok(terminal::picker::Flow::Stay)
    };
    let hdr = &[i18n::t("common.entry"), i18n::t("common.description")];
    terminal::picker::browse_table("mo", hdr, true, || Ok(rows.clone()), Clone::clone, run)?;
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
#[path = "../tests/unit/help.rs"]
mod help_tests;
#[cfg(test)]
#[path = "../tests/unit/i18n.rs"]
mod i18n_tests;
#[cfg(test)]
#[path = "../tests/unit/invariants.rs"]
mod invariant_tests;
#[cfg(test)]
#[path = "../tests/unit/prop.rs"]
mod prop_tests;
