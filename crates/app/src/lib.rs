mod agent;
mod app;
mod cap;
mod catalog;
mod chezmoi;
mod claude_drift;
mod claude_install;
mod claude_plugin;
mod claude_ranges;
mod cli;
mod codex_plugin;
mod config;
mod dispatch;
mod help;
pub(crate) mod i18n;
mod marketplace;
mod mise;
mod native_app;
mod object;
mod output;
mod skill;
pub mod terminal;
pub(crate) mod util;

pub(crate) use skill::cap_skills;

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
        Some(Section::Cap(s)) => cap::run(s.c.as_ref(), c, p),
        Some(Section::Skill(s)) => cap_skills::run(s.c.as_ref(), false, c, p),
        Some(Section::Pack(s)) => cap_skills::run_pack(s.c.as_ref(), c, p),
        Some(Section::Plugin(s)) => agent::run_plugins(s.c.as_ref(), c, p),
        Some(Section::Market(s)) => agent::run_markets(s.c.as_ref(), c, p),
        Some(Section::Lang(s)) => i18n::run(s.c.as_ref()),
        Some(Section::Tldr { path }) => help::show(path),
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
            "cap" => cap::run(None, c, p)?,
            "skill" => cap_skills::run(None, false, c, p)?,
            "pack" => cap_skills::run_pack(None, c, p)?,
            "plugin" => agent::run_plugins(None, c, p)?,
            "market" => agent::run_markets(None, c, p)?,
            "lang" => i18n::run(None)?,
            "tldr" => help::show(&[])?,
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
