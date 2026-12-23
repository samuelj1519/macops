//! Terminal agent discovery, selection, and application details.
pub(crate) mod resolve;

use crate::catalog::{self, BuiltinAgent, UserAgent};
use crate::cli::{self, AgentCommand as AC, ObjectArgs};
use crate::i18n::{t, tf1};
use crate::mise::{self, agents as inst, agents::Action};
use crate::terminal::operation::{stop, stop_code};
use crate::terminal::picker::{self, ActionItem};
use crate::terminal::{operation as op, presentation::tty};
use crate::{dispatch, output, plugin, util};
use resolve::{Choice, Domain, Intent};
use std::io::{self, Write as _};
use std::path::PathBuf;
use std::process::ExitCode;

type IoCode = io::Result<ExitCode>;
pub(crate) fn run(cmd: Option<&AC>) -> IoCode {
    let (raw, intent, preview) = match cmd {
        None | Some(AC::List) => return show_agents(cmd.is_none() && tty()),
        Some(AC::Show(s)) => (
            s.selector.with_target(s.name.as_deref()),
            Intent::Show,
            false,
        ),
        Some(AC::Upgrade { bump, write: w }) => (
            w.args.resolve(),
            Intent::Write(Action::Upgrade { bump: *bump }),
            w.preview,
        ),
        Some(AC::Uninstall(w)) => (
            w.args.resolve(),
            Intent::Write(Action::Uninstall),
            w.preview,
        ),
    };
    if raw.manager.as_deref().is_some_and(|m| m != "mise")
        || raw.scope.as_deref().is_some_and(|s| s != "global")
    {
        return stop(t("agent.err.agent_scope"));
    }
    let explicit_id = matches!(cmd, Some(AC::Show(s)) if s.selector.id.is_some());
    let args = match resolve::recognize(raw, Domain::Agent { explicit_id }, intent) {
        Ok(Choice::Builtin(spec)) => return show_application(spec, tty()),
        Ok(Choice::Target(s)) => s,
        Ok(Choice::Registered { user, version }) => {
            return show_user(&user, version.as_deref(), tty());
        }
        Ok(Choice::Cancel) => return Ok(ExitCode::SUCCESS),
        Ok(Choice::Native(..)) => return stop(t("mise_agents.err.not_managed")),
        Err((code, reason)) => return stop_code(code, &reason),
    };
    let Some(id) = args.id.as_deref() else {
        return stop_code(2, t("mise_agents.err.need_tool_id"));
    };
    match intent {
        Intent::Show => stop(&tf1("agent.err.not_found", "name", id)),
        Intent::Write(Action::Upgrade { .. }) if inst::managed(id).is_none() => {
            stop(t("agent.err.upgrade_target"))
        }
        Intent::Write(Action::Uninstall) if args.manager.is_none() => {
            stop(t("agent.err.uninstall_target"))
        }
        Intent::Write(action) => inst::deliver(&args, action, preview),
    }
}

#[derive(Clone, Copy)]
struct Entry<'a> {
    name: &'a str,
    executable: &'a str,
    id: Option<&'a str>,
    builtin: Option<&'static BuiltinAgent>,
}

impl<'a> Entry<'a> {
    fn builtin(spec: &'static BuiltinAgent) -> Self {
        Self {
            name: &spec.name,
            executable: &spec.executable,
            id: Some(&spec.id),
            builtin: Some(spec),
        }
    }
    fn registered(spec: &'a UserAgent) -> Self {
        Self {
            name: &spec.name,
            executable: &spec.executable,
            id: spec.mise_id.as_deref(),
            builtin: None,
        }
    }
    fn discover(self, inventory: &'a inst::Inventory) -> Option<Tool<'a>> {
        let installs = self
            .id
            .and_then(|id| inventory.get(id))
            .map_or_default(Vec::as_slice);
        let launcher = inst::launcher(self.executable);
        (!installs.is_empty() || launcher.is_some()).then_some(Tool {
            entry: self,
            installs,
            launcher,
        })
    }
}

struct Tool<'a> {
    entry: Entry<'a>,
    installs: &'a [inst::Installed],
    launcher: Option<PathBuf>,
}

impl Tool<'_> {
    fn cells(&self) -> [String; 4] {
        let real = self.launcher.as_ref().and_then(|p| p.canonicalize().ok());
        let active = self
            .installs
            .iter()
            .find(|i| Some(&i.program.path) == real.as_ref());
        let (version, status) = if let Some(i) = active {
            (i.version.clone(), t("agent.status.active"))
        } else if self.installs.is_empty() {
            ("—".into(), t("agent.status.entry_visible"))
        } else {
            let all: Vec<_> = self.installs.iter().map(|i| i.version.as_str()).collect();
            (all.join(t("agent.list_sep")), t("agent.status.installed"))
        };
        let source = if self.installs.is_empty() {
            self.launcher
                .as_deref()
                .map_or_else(|| "—".into(), util::disp)
        } else {
            "mise".into()
        };
        [self.entry.name.into(), version, status.into(), source]
    }
    fn print(&self) -> io::Result<()> {
        let distinct = distinct_tool_ids(self.installs);
        let active_id = self
            .launcher
            .as_ref()
            .and_then(|p| p.canonicalize().ok())
            .and_then(|real| {
                self.installs
                    .iter()
                    .find(|i| i.program.path == real)
                    .map(|i| i.tool_id.as_str())
            });
        let display_id = active_id
            .or_else(|| {
                if distinct.len() == 1 {
                    distinct.first().copied()
                } else {
                    None
                }
            })
            .or(self.entry.id);
        let show_tid = distinct.len() > 1
            || self
                .installs
                .iter()
                .any(|i| i.tool_id != self.entry.id.unwrap_or(""));
        if cli::output_format() != op::OutputFormat::Text {
            let [agent, version, status, source] = self.cells();
            let installs: Vec<_> = self
                .installs
                .iter()
                .map(|i| {
                    serde_json::json!({
                        "tool_id": i.tool_id,
                        "version": i.version,
                        "path": util::disp(&i.program.path)
                    })
                })
                .collect();
            return op::emit_structured(&serde_json::json!({
                "agent":agent,"id":display_id,"executable":self.entry.executable,
                "version":version,"status":status,"source":source,
                "launcher":self.launcher.as_deref().map(util::disp),"installs":installs,
            }));
        }
        dispatch::print(&self.cells().join(" · "))?;
        for i in self.installs {
            if show_tid {
                dispatch::print(&format!(
                    "{} · {} · {}",
                    i.tool_id,
                    i.version,
                    i.program.path.display()
                ))?;
            } else {
                dispatch::print(&format!("{} · {}", i.version, i.program.path.display()))?;
            }
        }
        Ok(())
    }
}
fn mise_notice(why: &str) -> io::Result<()> {
    let msg = tf1("agent.notice.mise_unverified", "reason", why);
    writeln!(io::stderr(), "{msg}")
}
fn show_agents(interactive: bool) -> IoCode {
    let builtin = catalog::builtin().map_err(io::Error::other)?;
    let (users, notices) = catalog::user(builtin);
    let mut focus = None::<String>;
    let hdr_keys = [
        "agent.col.agent",
        "agent.col.version",
        "agent.col.status",
        "agent.col.source",
    ];
    loop {
        let session = mise::open(None);
        let (inv, errors) = inst::agent_inventory(session.as_ref().ok(), &builtin.agents, &users);
        let tools: Vec<_> = builtin
            .agents
            .iter()
            .map(Entry::builtin)
            .chain(users.iter().map(Entry::registered))
            .filter_map(|entry| entry.discover(&inv))
            .collect();
        let rows: Vec<Vec<String>> = tools.iter().map(|tool| tool.cells().into()).collect();
        if interactive {
            if rows.is_empty() && notices.is_empty() {
                return dispatch::print(t("agent.empty.agents")).map(|()| ExitCode::SUCCESS);
            }
            let title = if session.is_ok() && errors.is_empty() {
                t("agent.title.agents")
            } else {
                t("agent.title.agents_unverified")
            };
            let pos = tools
                .iter()
                .position(|tool| Some(tool.entry.executable) == focus.as_deref())
                .unwrap_or(0);
            let Some(i) = picker::rows_with_notices(&hdr_keys.map(t), &rows, &notices, title, pos)?
            else {
                return Ok(ExitCode::SUCCESS);
            };
            focus = Some(tools[i].entry.executable.to_owned());
            let entry = tools[i].entry;
            if let Some(banner) = application_detail(&tools[i], None)? {
                detail_loop(entry, &users, None, banner)?;
            }
            continue;
        }
        for (src, reason) in &notices {
            let clean = output::sanitize(&format!("{src} · {reason}"), false);
            writeln!(
                io::stderr(),
                "{}",
                tf1("agent.notice.config", "msg", &clean)
            )?;
        }
        let query_error = session.as_ref().err().map(mise::reason);
        for why in query_error.iter().chain(&errors) {
            mise_notice(why)?;
        }
        if !cli::output_format().emit_keys(&hdr_keys, &rows)? {
            rows.iter()
                .try_for_each(|r| dispatch::print(&r.join(" · ")))?;
        }
        return Ok(ExitCode::SUCCESS);
    }
}
pub(crate) fn show_user(user: &UserAgent, version: Option<&str>, interactive: bool) -> IoCode {
    show_tool(
        Entry::registered(user),
        std::slice::from_ref(user),
        version,
        interactive,
    )
}
pub(crate) fn show_application(spec: &'static BuiltinAgent, interactive: bool) -> IoCode {
    show_tool(Entry::builtin(spec), &[], None, interactive)
}
fn show_tool(
    entry: Entry<'_>,
    users: &[UserAgent],
    version: Option<&str>,
    interactive: bool,
) -> IoCode {
    let needs_mise = entry.builtin.is_some_and(BuiltinAgent::has_mise)
        || users.iter().any(|u| u.mise_id.is_some());
    let session = needs_mise.then(|| mise::open(None));
    let specs = entry.builtin.map_or(&[][..], std::slice::from_ref);
    let sess_ok = session.as_ref().and_then(|r| r.as_ref().ok());
    let (mut inv, errors) = inst::agent_inventory(sess_ok, specs, users);
    if let Some(Err(ref e)) = session
        && users.iter().any(|u| u.mise_id.is_some())
    {
        mise_notice(&mise::reason(e))?;
    }
    for why in errors {
        mise_notice(&why)?;
    }
    if let Some(version) = version {
        let Some(installs) = entry.id.and_then(|id| inv.get_mut(id)) else {
            return stop(t("app.err.no_match"));
        };
        installs.retain(|i| i.version == version);
        if installs.is_empty() {
            return stop(t("app.err.no_match"));
        }
    }
    let Some(tool) = entry.discover(&inv) else {
        if entry.builtin.is_some_and(BuiltinAgent::has_mise)
            && let Some(Err(e)) = session
        {
            return crate::mise::report_error(e);
        }
        return stop(&tf1("agent.err.not_found", "name", entry.name));
    };
    if interactive {
        if let Some(banner) = application_detail(&tool, None)? {
            detail_loop(entry, users, version, banner)?;
        }
    } else {
        tool.print()?;
    }
    Ok(ExitCode::SUCCESS)
}

fn format_global_config(state: &inst::GlobalConfigState, show_tid: bool) -> String {
    match state {
        inst::GlobalConfigState::Declared(entries) => {
            let sep = t("agent.list_sep");
            if entries.len() == 1 && !show_tid {
                entries[0].1.join(sep)
            } else {
                entries
                    .iter()
                    .map(|(id, vs)| format!("{id}: {}", vs.join(sep)))
                    .collect::<Vec<_>>()
                    .join(" · ")
            }
        }
        inst::GlobalConfigState::Undeclared => t("agent.config.undeclared").to_owned(),
        inst::GlobalConfigState::Unverified => t("agent.config.unverified").to_owned(),
    }
}
fn agent_fields(tool: &Tool<'_>, tool_ids: &[&str]) -> Vec<(String, String)> {
    let [_, ver, st, src] = tool.cells();
    let show_tid = tool_ids.len() > 1
        || tool
            .installs
            .iter()
            .any(|i| i.tool_id != tool.entry.id.unwrap_or(""));
    let mut fields = vec![(t("agent.col.version").to_owned(), ver)];
    if tool.entry.builtin.is_some_and(BuiltinAgent::has_mise) || !tool_ids.is_empty() {
        let query_ids: Vec<&str> = if !tool_ids.is_empty() {
            tool_ids.to_vec()
        } else if let Some(spec) = tool.entry.builtin {
            spec.mise_sources().map(|(id, _)| id).collect()
        } else {
            Vec::new()
        };
        if !query_ids.is_empty() {
            let cfg = format_global_config(&inst::global_config_requests(&query_ids), show_tid);
            fields.push((t("agent.col.global_config").to_owned(), cfg));
        }
    }
    fields.push((t("agent.col.status").to_owned(), st));
    fields.push((t("agent.col.source").to_owned(), src));
    if let Some(path) = tool.launcher.as_deref() {
        fields.push((t("agent.col.launcher").to_owned(), util::disp(path)));
    }
    fields.extend(tool.installs.iter().map(|i| {
        let lbl = if show_tid {
            format!("{} · {}", i.tool_id, i.version)
        } else {
            i.version.clone()
        };
        (lbl, util::disp(&i.program.path))
    }));
    fields
}
fn distinct_tool_ids(installs: &[inst::Installed]) -> Vec<&str> {
    let mut ids = Vec::new();
    for item in installs {
        if !ids.contains(&item.tool_id.as_str()) {
            ids.push(item.tool_id.as_str());
        }
    }
    ids
}

#[derive(Clone, Copy)]
enum DetailAction {
    Plugins,
    Markets,
    Manage(Action),
}
fn choose_manage_id(
    tool: &Tool<'_>,
    tool_ids: &[&str],
    action: Action,
) -> io::Result<Option<String>> {
    if action == Action::Uninstall {
        let rows: Vec<_> = tool
            .installs
            .iter()
            .map(|v| {
                let label = if tool_ids.len() > 1 {
                    format!("{}@{}", v.tool_id, v.version)
                } else {
                    v.version.clone()
                };
                vec![label, util::disp(&v.program.path)]
            })
            .collect();
        let hdr = [t("agent.col.version"), t("agent.col.path")];
        let ttl = t("agent.title.choose_uninstall");
        let Some(vi) = picker::choose_row(&hdr, &rows, ttl)? else {
            return Ok(None);
        };
        return Ok(Some(format!(
            "{}@{}",
            tool.installs[vi].tool_id, tool.installs[vi].version
        )));
    }
    if tool_ids.len() == 1 {
        return Ok(Some(tool_ids[0].to_owned()));
    }
    let rows: Vec<_> = tool_ids
        .iter()
        .map(|tid| {
            let vers = tool
                .installs
                .iter()
                .filter(|v| v.tool_id == *tid)
                .map(|v| v.version.as_str())
                .collect::<Vec<_>>()
                .join(t("agent.list_sep"));
            vec![(*tid).to_owned(), vers]
        })
        .collect();
    let hdr = [t("agent.col.source"), t("agent.col.version")];
    let ttl = t("agent.title.choose_upgrade");
    let Some(ti) = picker::choose_row(&hdr, &rows, ttl)? else {
        return Ok(None);
    };
    Ok(Some(tool_ids[ti].to_owned()))
}
fn detail_loop(
    entry: Entry<'_>,
    users: &[UserAgent],
    version: Option<&str>,
    mut banner: String,
) -> io::Result<()> {
    loop {
        let needs_mise = entry.builtin.is_some_and(BuiltinAgent::has_mise)
            || users.iter().any(|u| u.mise_id.is_some());
        let session = needs_mise.then(|| mise::open(None));
        let specs = entry.builtin.map_or(&[][..], std::slice::from_ref);
        let sess_ok = session.as_ref().and_then(|r| r.as_ref().ok());
        let (mut inv, _) = inst::agent_inventory(sess_ok, specs, users);
        if let Some(ver) = version
            && let Some(installs) = entry.id.and_then(|id| inv.get_mut(id))
        {
            installs.retain(|i| i.version == ver);
        }
        let Some(tool) = entry.discover(&inv) else {
            return Ok(());
        };
        let Some(next) = application_detail(&tool, Some(&banner))? else {
            return Ok(());
        };
        banner = next;
    }
}
fn application_detail(tool: &Tool<'_>, banner: Option<&str>) -> io::Result<Option<String>> {
    let mut actions = Vec::new();
    let act = |k, ch| ActionItem::new(t(k)).key(ch);
    let tool_ids = distinct_tool_ids(tool.installs);
    if tool
        .entry
        .builtin
        .is_some_and(|s| s.executable.eq_ignore_ascii_case("codex"))
    {
        actions.push((DetailAction::Plugins, act("agent.action.view_plugins", 'l')));
        actions.push((DetailAction::Markets, act("agent.action.view_markets", 'm')));
    }
    if let Some(spec) = tool
        .entry
        .builtin
        .filter(|s| s.has_mise() && !tool.installs.is_empty())
    {
        let up_target = if tool_ids.len() == 1 {
            tool_ids[0]
        } else {
            "<tool>"
        };
        let rm_target = if tool_ids.len() > 1 {
            "<tool>@<version>".to_owned()
        } else {
            let rm_base = if tool_ids.len() == 1 {
                tool_ids[0]
            } else {
                spec.id.as_str()
            };
            format!("{rm_base}@<version>")
        };
        let upgrade = Action::Upgrade { bump: false }.command_line(up_target);
        let upgrade_bump = Action::Upgrade { bump: true }.command_line(up_target);
        let remove = Action::Uninstall.command_line(&rm_target);
        actions.push((
            DetailAction::Manage(Action::Upgrade { bump: false }),
            act("agent.action.upgrade_global", 'u').preview(upgrade),
        ));
        actions.push((
            DetailAction::Manage(Action::Upgrade { bump: true }),
            act("agent.action.upgrade_global_bump", 'b').preview(upgrade_bump),
        ));
        actions.push((
            DetailAction::Manage(Action::Uninstall),
            act("agent.action.uninstall_version", 'x')
                .danger()
                .preview(remove),
        ));
    }
    let (keys, items): (Vec<_>, Vec<_>) = actions.into_iter().unzip();
    let fields = agent_fields(tool, &tool_ids);
    let field_refs: Vec<(&str, String)> = fields
        .iter()
        .map(|(k, v)| (k.as_str(), v.clone()))
        .collect();
    let mut notes = Vec::new();
    notes.extend(banner.map(dispatch::banner_line));
    notes.extend(picker::field_notes(&field_refs));
    if items.is_empty() {
        picker::message(tool.entry.name, &notes)?;
        return Ok(None);
    }
    while let Some(i) = picker::dock(&notes, &items, tool.entry.name)? {
        match keys[i] {
            DetailAction::Plugins => _ = plugin::codex::view(None, None)?,
            DetailAction::Markets => _ = plugin::market::view(None)?,
            DetailAction::Manage(action) => {
                let Some(id) = choose_manage_id(tool, &tool_ids, action)? else {
                    continue;
                };
                let sel = ObjectArgs::of("mise", &id, "global");
                let report = inst::deliver_report(&sel, action, false)?;
                op::return_if_needed(report.verified_changed.unwrap_or(false))?;
                return Ok(report.banner);
            }
        }
    }
    Ok(None)
}
