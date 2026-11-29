use super::{native_skills, public_skill};
use crate::{
    Execution,
    agent::{plugin_install, resource_agents},
    cli::{Command, SkillAgents, SkillCmd},
    context::Context,
    domain::resource::{CapabilityAction as Operation, Data, Resource, State},
    error::{Error, Result},
    terminal::picker,
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path};

impl Operation {
    fn label(self) -> &'static str {
        match self {
            Self::Install => "安装",
            Self::Upgrade => "升级",
            Self::Uninstall => "卸载",
            Self::Enable => "启用",
            Self::Disable => "停用",
        }
    }
}

pub(crate) fn recommend(ctx: &Context, source: &str, kind: Operation) -> Result<Option<Value>> {
    if supported_profiles(ctx)?.is_empty() {
        return Ok(None);
    }
    let agents = SkillAgents::default();
    let report = execute(
        ctx,
        Request::for_target(source, kind, &agents),
        true,
        false,
        false,
    )?;
    if let Some(rows) = report["results"].as_array() {
        crate::terminal::presentation::panel(
            "操作结果",
            &batch_text(rows, crate::terminal::presentation::table_width(), false),
        );
    }
    Ok(Some(report))
}

#[derive(Clone, Copy)]
struct Request<'a> {
    name: &'a str,
    display_name: &'a str,
    kind: Operation,
    agents: &'a SkillAgents,
    revision: Option<&'a str>,
    switch_source: bool,
    shared_approved: bool,
}

impl<'a> Request<'a> {
    fn for_target(name: &'a str, kind: Operation, agents: &'a SkillAgents) -> Self {
        Self {
            name,
            display_name: name,
            kind,
            agents,
            revision: None,
            switch_source: false,
            shared_approved: agents.shared,
        }
    }
}

fn supported_profiles(ctx: &Context) -> Result<Vec<Resource>> {
    resource_agents::profile_roots_matching(ctx, |client, _| {
        matches!(client, "claude" | "codex" | "cursor")
    })
}

fn scoped(agents: &SkillAgents) -> bool {
    agents.shared || !agents.names.is_empty()
}

fn interactive_selection(cli: &Execution<'_>) -> bool {
    !cli.json && !cli.yes && !cli.dry_run && crate::browser::interactive_terminal()
}

fn member_maintenance(selection: &crate::cli::SkillSelection) -> bool {
    selection.all || !selection.only.is_empty() || selection.change_id.is_some()
}

fn targets_agents(request: &Request<'_>, interactive: bool) -> bool {
    scoped(request.agents)
        || request.switch_source
        || interactive
        || matches!(request.kind, Operation::Enable | Operation::Disable)
}

pub(crate) fn routed(cli: &Execution<'_>) -> bool {
    let Command::Skill {
        command: Some(command),
        ..
    } = cli.command
    else {
        return false;
    };
    command_request(command).is_some_and(|request| {
        targets_agents(&request, interactive_selection(cli))
            && !matches!(command, SkillCmd::Upgrade(selection) if member_maintenance(selection))
    })
}

fn command_request(command: &SkillCmd) -> Option<Request<'_>> {
    Some(match command {
        SkillCmd::Install {
            source: Some(name),
            agents,
            ..
        } => Request::for_target(name, Operation::Install, agents),
        SkillCmd::Upgrade(selection) => Request {
            revision: selection.revision.as_deref(),
            switch_source: selection.switch_source,
            ..Request::for_target(
                selection.name.as_deref()?,
                Operation::Upgrade,
                &selection.agents,
            )
        },
        SkillCmd::Remove { id, agents } => Request::for_target(id, Operation::Uninstall, agents),
        SkillCmd::Enable { id, agents } => Request::for_target(id, Operation::Enable, agents),
        SkillCmd::Disable { id, agents } => Request::for_target(id, Operation::Disable, agents),
        _ => return None,
    })
}

pub(crate) fn run(cli: &Execution<'_>, ctx: &Context) -> Result<Option<Value>> {
    let Command::Skill {
        project,
        command: Some(command),
        ..
    } = cli.command
    else {
        return Ok(None);
    };
    let interactive = interactive_selection(cli);
    let Some(request) = command_request(command) else {
        return match command {
            SkillCmd::Install { agents, .. } if scoped(agents) => Err(selector_error()),
            SkillCmd::Upgrade(selection)
            | SkillCmd::Refresh(selection)
            | SkillCmd::Sync(selection)
                if scoped(&selection.agents) || selection.switch_source =>
            {
                Err(selector_error())
            }
            _ => Ok(None),
        };
    };
    if !targets_agents(&request, interactive) {
        if cli.yes && crate::browser::interactive_terminal() {
            return Err(Error::attention(
                "skill_agent_required",
                "使用 --yes 时请同时加 --agent 指定本次操作的位置。",
            ));
        }
        return Ok(None);
    }
    if interactive
        && !scoped(request.agents)
        && !matches!(request.kind, Operation::Enable | Operation::Disable)
        && !supported_profiles(ctx).is_ok_and(|profiles| !profiles.is_empty())
    {
        return Ok(None);
    }
    if let SkillCmd::Upgrade(selection) = command
        && member_maintenance(selection)
    {
        if !scoped(request.agents) && !request.switch_source {
            return Ok(None);
        }
        return Err(selector_error());
    }
    if project.is_some()
        || ctx.chezmoi.source.is_some()
        || ctx.chezmoi.destination.is_some()
        || ctx.chezmoi.config.is_some()
    {
        return Err(Error::attention(
            "agent_skill_scope_unsupported",
            "按 Agent 操作时，请使用对应的用户配置目录。",
        ));
    }
    execute(ctx, request, interactive, cli.dry_run, cli.yes).map(Some)
}

fn selector_error() -> Error {
    Error::attention(
        "skill_agent_selection",
        "按 Agent 操作时，请指定一个能力名或 GitHub 仓库。",
    )
    .with_guidance(
        "尚未开始操作。",
        "例如 mo skill upgrade owner/repo --agent claude-mi --agent claude-glm",
    )
}

struct Agent<'a> {
    profile: &'a Resource,
    name: String,
    client: &'a str,
    path: &'a Path,
}

fn agents(profiles: &[Resource]) -> Vec<Agent<'_>> {
    profiles
        .iter()
        .filter_map(|profile| {
            let Data::Agent {
                client,
                config_dir,
                profile: label,
                runtime,
                ..
            } = &profile.data
            else {
                return None;
            };
            let name = runtime
                .binary
                .as_ref()
                .and_then(|path| path.file_name()?.to_str())
                .map_or_else(
                    || resource_agents::command_name(client, label),
                    str::to_owned,
                );
            Some(Agent {
                profile,
                name,
                client,
                path: config_dir,
            })
        })
        .collect()
}

fn selected(
    agents: &[Agent<'_>],
    request: &Request<'_>,
    interactive: bool,
    dry: bool,
) -> Result<Vec<usize>> {
    let all = request.agents.names.as_slice() == ["all"];
    if all || (dry && request.agents.names.is_empty()) {
        return Ok((0..agents.len()).collect());
    }
    if request.agents.names.is_empty() {
        if !interactive {
            return Err(Error::attention(
                "skill_agent_required",
                "请加 --agent NAME 指定 Agent，或用 --agent all 选择全部。",
            ));
        }
        let has_all = agents.len() > 1;
        let rows = has_all
            .then(|| vec!["全部 Agent".into(), "—".into()])
            .into_iter()
            .chain(
                agents
                    .iter()
                    .map(|agent| vec![agent.name.clone(), agent.path.display().to_string()]),
            )
            .collect::<Vec<_>>();
        let offset = usize::from(has_all);
        let selected = picker::select_table(
            &["Agent", "配置目录"],
            &rows,
            offset,
            true,
            "选择 Agent",
            |_| None,
        )?;
        return if has_all && selected.contains(&0) {
            Ok((0..agents.len()).collect())
        } else {
            Ok(selected.into_iter().map(|index| index - offset).collect())
        };
    }
    let mut indices = BTreeSet::new();
    for name in &request.agents.names {
        let found = agents
            .iter()
            .enumerate()
            .filter(|(_, candidate)| candidate.name == *name || candidate.profile.name == *name)
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        if let [i] = found.as_slice() {
            indices.insert(*i);
        } else {
            return Err(Error::attention(
                "skill_agent_not_unique",
                format!("无法确定 Agent {name}。"),
            )
            .with_guidance(
                "尚未开始操作。",
                "运行 mo agent 核对命令名和配置目录，再指定目标。",
            ));
        }
    }
    Ok(indices.into_iter().collect())
}

struct Site<'a> {
    agent: &'a Agent<'a>,
    work: Option<Work>,
    status: &'static str,
    reason: String,
    version: Option<String>,
    revision: Option<String>,
    target: Option<(String, String)>,
}

enum Work {
    Shared,
    Install(usize, Box<resource_agents::InstallTarget>),
    Native(Box<crate::agent::plugin_lifecycle::Intent>),
    Switch(Box<crate::agent::plugin_lifecycle::SourceSwitch>),
}

fn source_change(work: &Work) -> Option<&crate::agent::plugin_lifecycle::SourceSwitch> {
    match work {
        Work::Switch(plan) if plan.changes_source() => Some(plan),
        _ => None,
    }
}

struct PluginSite<'a> {
    id: &'a str,
    revision: &'a crate::domain::resource::Revision,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shared {
    Missing,
    Present,
    Unverified,
}
struct Evidence<'a> {
    shared: Shared,
    source_conflict: Option<&'a crate::domain::resource::Revision>,
    unsupported: bool,
    plugins: Vec<PluginSite<'a>>,
}

fn evidence<'a>(
    ctx: &Context,
    request: &Request<'_>,
    agent: &Agent<'_>,
    installs: &[plugin_install::Offer],
    local: &'a [Resource],
    repository: Option<&str>,
) -> Evidence<'a> {
    let mut shared = Shared::Missing;
    let mut source_conflict = None;
    let mut unsupported = false;
    let mut plugins = vec![];
    for resource in local {
        let Data::Capability {
            origin,
            deployments,
            revision,
            native_id,
            contents,
            ..
        } = &resource.data
        else {
            continue;
        };
        let is_shared = origin.manager.starts_with("skills-cli:")
            && contents
                .iter()
                .any(|content| content.path.starts_with(ctx.home.join(".agents/skills")));
        let belongs = deployments
            .iter()
            .any(|item| item.harness == agent.profile.id && item.scope == "user");
        if !is_shared && !belongs {
            continue;
        }
        let matches = if let Some(repository) = repository {
            let actual = if origin.repository.is_some() {
                origin.repository.clone()
            } else if belongs && matches!(origin.manager.as_str(), "claude-plugin" | "codex-config")
            {
                crate::agent::plugin_marketplaces::registered_github_repository(
                    ctx,
                    &origin.manager,
                    &origin.record,
                    native_id,
                )
                .unwrap_or_default()
            } else {
                None
            };
            actual.is_some_and(|source| source.key().eq_ignore_ascii_case(repository))
        } else {
            resource.id == request.name
                || resource.name.eq_ignore_ascii_case(request.name)
                || resource
                    .aliases
                    .iter()
                    .any(|alias| alias.eq_ignore_ascii_case(request.name))
        };
        if !matches {
            if belongs
                && installs.iter().any(|offer| {
                    offer.client() == agent.client
                        && offer.plugin_info().is_ok_and(|(id, ..)| id == *native_id)
                })
            {
                source_conflict = Some(revision);
            }
            continue;
        }
        if is_shared {
            if belongs || matches!(agent.client, "codex" | "cursor") {
                if resource.status != State::Present {
                    shared = Shared::Unverified;
                } else if shared == Shared::Missing {
                    shared = Shared::Present;
                }
            }
        } else if matches!(origin.manager.as_str(), "claude-plugin" | "codex-config") {
            plugins.push(PluginSite {
                id: native_id,
                revision,
            });
        } else {
            unsupported = true;
        }
    }
    Evidence {
        shared,
        source_conflict,
        unsupported,
        plugins,
    }
}

fn plan_plugin(
    ctx: &Context,
    operation: Operation,
    site: &mut Site<'_>,
    plugin: &PluginSite<'_>,
    installs: &[plugin_install::Offer],
    require_offer: bool,
) {
    let PluginSite { id, revision } = *plugin;
    let agent = site.agent;
    site.version.clone_from(&revision.recorded);
    site.revision = revision.source.as_deref().and_then(verified_revision);
    if operation == Operation::Install {
        match installs.iter().enumerate().find(|(_, offer)| {
            offer.client() == agent.client && offer.plugin_info().is_ok_and(|(name, ..)| name == id)
        }) {
            Some((index, offer)) => {
                match resource_agents::InstallTarget::capture(ctx, agent.profile) {
                    Ok(target) => {
                        let known = offer.plugin_info().ok();
                        let done = known.as_ref().is_some_and(|(_, version, _, commit)| {
                            crate::agent::plugin_lifecycle::matches_install(
                                ctx, &target, id, version, commit,
                            )
                            .unwrap_or_default()
                        });
                        site.target = known
                            .map(|(_, version, _, commit)| (version.to_owned(), commit.to_owned()));
                        if done {
                            site.status = "current";
                            site.revision = site.target.as_ref().map(|(_, commit)| commit.clone());
                        } else {
                            site.status = "planned";
                            site.work = Some(Work::Install(index, Box::new(target)));
                        }
                    }
                    Err(error) => site.reason = error.message,
                }
            }
            None => site.reason = "已有同来源插件。请用 upgrade 检查目标版本。".into(),
        }
    } else {
        let version = installs
            .iter()
            .filter(|offer| offer.client() == agent.client)
            .find_map(|offer| {
                offer
                    .plugin_info()
                    .ok()
                    .filter(|(candidate, ..)| candidate == id)
            })
            .map(|(_, version, _, commit)| (version, commit));
        site.target = version.map(|(version, commit)| (version.to_owned(), commit.to_owned()));
        match resource_agents::InstallTarget::capture(ctx, agent.profile).and_then(|target| {
            crate::agent::plugin_lifecycle::Intent::plan(
                ctx,
                target,
                id,
                operation,
                version,
                require_offer,
            )
        }) {
            Ok(Some(intent)) => {
                site.work = Some(Work::Native(Box::new(intent)));
                site.status = "planned";
            }
            Ok(None) => {
                site.status = "current";
                if operation == Operation::Upgrade
                    && let Some((_, commit)) = &site.target
                {
                    site.revision = Some(commit.clone());
                }
            }
            Err(error) => site.reason = error.message,
        }
    }
}

fn classify<'a>(
    ctx: &Context,
    request: &Request<'_>,
    agent: &'a Agent<'a>,
    installs: &[plugin_install::Offer],
    local: &[Resource],
    repository: Option<&str>,
) -> Site<'a> {
    let mut site = Site {
        agent,
        work: None,
        status: "blocked",
        reason: String::new(),
        version: None,
        revision: None,
        target: None,
    };
    let Evidence {
        shared,
        source_conflict,
        unsupported,
        plugins,
    } = evidence(ctx, request, agent, installs, local, repository);
    let share = shared == Shared::Present;
    if let Some(revision) = source_conflict {
        site.version.clone_from(&revision.recorded);
        site.revision = revision.source.as_deref().and_then(verified_revision);
        site.reason =
            "发现同名插件，但当前来源无法核实。请在这个 Agent 的插件菜单检查市场。".into();
    } else if plugins.len() > 1 || (share && !plugins.is_empty()) {
        site.reason = "找到多份安装。请用插件 ID 选定一份。".into();
    } else if let Some(plugin) = plugins.first() {
        plan_plugin(
            ctx,
            request.kind,
            &mut site,
            plugin,
            installs,
            repository.is_some(),
        );
    } else if shared == Shared::Unverified {
        site.reason = "共享安装记录存在，但无法确认实际技能文件。".into();
    } else if request.kind == Operation::Install {
        if share {
            site.status = "planned";
            site.work = Some(Work::Shared);
            return site;
        }
        if let Some((index, _)) = installs
            .iter()
            .enumerate()
            .find(|(_, offer)| offer.client() == agent.client)
        {
            match resource_agents::InstallTarget::capture(ctx, agent.profile) {
                Ok(target) => {
                    site.status = "planned";
                    site.work = Some(Work::Install(index, Box::new(target)));
                }
                Err(error) => site.reason = error.message,
            }
        } else if matches!(agent.client, "codex" | "cursor") {
            site.status = "planned";
            site.work = Some(Work::Shared);
        } else {
            site.reason = "这个仓库没有可核验的 Claude Code 插件安装方式。".into();
        }
    } else if share && matches!(request.kind, Operation::Upgrade | Operation::Uninstall) {
        site.status = "planned";
        site.work = Some(Work::Shared);
    } else if share {
        site.reason = "共享技能没有独立的启停开关。".into();
    } else if unsupported {
        site.reason = "在这个 Agent 中找到了该能力。请用这个 Agent 的原生入口维护。".into();
    } else {
        site.status = "not-installed";
    }
    site
}

fn verified_offers(
    ctx: &Context,
    request: &Request<'_>,
    repo: Option<&public_skill::Request>,
    agents: &[Agent<'_>],
    picked: &[usize],
    local: &[Resource],
    sources: &PluginSources,
) -> Result<RepositoryPlan> {
    let repository = repo.map(|parsed| parsed.repository.key());
    let query = request.name;
    let needs_offer = request.kind == Operation::Install
        || local.iter().any(|resource| {
            let Data::Capability {
                origin,
                deployments,
                ..
            } = &resource.data
            else {
                return false;
            };
            matches!(origin.manager.as_str(), "claude-plugin" | "codex-config")
                && picked.iter().any(|&index| {
                    deployments
                        .iter()
                        .any(|deployment| deployment.harness == agents[index].profile.id)
                })
        });
    let target = if request.kind == Operation::Upgrade
        && repository.is_some()
        && (needs_offer
            || request.shared_approved
            || (query.contains('@') && request.revision.is_some()))
    {
        Some(public_skill::Request::upgrade_target(
            request.name,
            request.revision,
            sources.resolve,
        )?)
    } else {
        None
    };
    let offers = if let Some(repository) = repository
        && matches!(request.kind, Operation::Install | Operation::Upgrade)
        && needs_offer
        && picked
            .iter()
            .any(|&i| agents[i].client == "claude" || agents[i].client == "codex")
    {
        let mut offers = (sources.initial)(ctx, repository)?;
        if target.is_some() || query.contains('@') || request.revision.is_some() {
            let commit = if let Some(target) = &target {
                target.clone()
            } else if let Some(revision) = request.revision {
                if query.contains('@') {
                    return Err(selector_error());
                }
                crate::policy::source_git::ObjectId::parse(revision)?
            } else {
                (sources.resolve)(repo.ok_or_else(selector_error)?)?
            };
            offers.retain(|offer| {
                offer
                    .plugin_info()
                    .is_ok_and(|(_, _, _, actual)| actual == commit.as_str())
            });
            if picked.iter().any(|&i| agents[i].client == "claude")
                && !offers.iter().any(|offer| offer.client() == "claude")
                && let Some(parsed) = repo
                && let Some(offer) = (sources.claude_at)(ctx, parsed, &commit)?
            {
                offers.push(offer);
            }
        }
        offers
    } else {
        vec![]
    };
    Ok(RepositoryPlan { target, offers })
}

type ObjectId = crate::policy::source_git::ObjectId;

struct RepositoryPlan {
    target: Option<ObjectId>,
    offers: Vec<plugin_install::Offer>,
}

impl RepositoryPlan {
    fn request<'a>(&'a self, request: Request<'a>, repository: Option<&'a str>) -> Request<'a> {
        if let Some(target) = &self.target {
            Request {
                name: repository.unwrap_or(request.name),
                revision: Some(target.as_str()),
                ..request
            }
        } else {
            request
        }
    }
}

struct PluginSources {
    initial: fn(&Context, &str) -> Result<Vec<plugin_install::Offer>>,
    resolve: fn(&public_skill::Request) -> Result<ObjectId>,
    claude_at:
        fn(&Context, &public_skill::Request, &ObjectId) -> Result<Option<plugin_install::Offer>>,
}

const PUBLIC_PLUGIN_SOURCES: PluginSources = PluginSources {
    initial: |ctx, repository| {
        let evidence = crate::recommend::public_repository(ctx, repository)?;
        Ok(plugin_install::offers(ctx, &evidence))
    },
    resolve: public_skill::Request::resolve,
    claude_at: |ctx, request, commit| {
        let Ok(binary) = crate::agent::claude_install::binary(ctx) else {
            return Ok(None);
        };
        Ok(request
            .claude_offer_at(commit)?
            .map(|offer| plugin_install::Offer::Claude(Box::new(offer), binary)))
    },
};

#[derive(Clone, Copy)]
struct SwitchRequest<'a> {
    repository: &'a str,
    allow_change: bool,
}

fn plan_source_switches(
    ctx: &Context,
    request: &Request<'_>,
    sites: &mut [Site<'_>],
    offers: &[plugin_install::Offer],
    local: &[Resource],
    selection: SwitchRequest<'_>,
    mut prepare: impl FnMut(
        &crate::agent::claude_install_source::Offer,
        &Path,
    ) -> Result<crate::agent::plugin_lifecycle::SwitchOffer>,
) {
    let Some((offer, binary)) = offers.iter().find_map(|offer| match offer {
        plugin_install::Offer::Claude(offer, binary) => Some((offer.as_ref(), binary)),
        plugin_install::Offer::Codex(..) => None,
    }) else {
        return;
    };
    let id = offer.native_id();
    let mut basis = None;
    for site in sites {
        if site.agent.client != "claude" || (site.status != "blocked" && !request.switch_source) {
            continue;
        }
        let installed = local.iter().any(|resource| {
            matches!(&resource.data, Data::Capability { native_id, origin, deployments, .. }
                if *native_id == id && origin.manager == "claude-plugin"
                    && deployments.iter().any(|site_at| site_at.scope == "user" && site_at.harness == site.agent.profile.id))
        });
        if !installed
            || evidence(
                ctx,
                request,
                site.agent,
                offers,
                local,
                Some(selection.repository),
            )
            .shared
                != Shared::Missing
        {
            continue;
        }
        let target = match resource_agents::InstallTarget::capture(ctx, site.agent.profile) {
            Ok(target) => target,
            Err(error) => {
                if selection.allow_change {
                    site.work = None;
                    site.status = "blocked";
                    site.reason = error.message;
                }
                continue;
            }
        };
        if !selection.allow_change
            && !crate::agent::plugin_lifecycle::SourceSwitch::is_bound(&target, offer)
                .unwrap_or_default()
        {
            continue;
        }
        let prepared = basis.get_or_insert_with(|| {
            crate::terminal::progress::during("核验新市场与插件", || prepare(offer, binary))
        });
        let result = match prepared {
            Ok(prepared) => crate::agent::plugin_lifecycle::SourceSwitch::plan(
                target,
                prepared,
                selection.allow_change,
            ),
            Err(error) => {
                site.work = None;
                site.status = "blocked";
                site.reason.clone_from(&error.message);
                continue;
            }
        };
        match result {
            Ok(Some(plan)) => {
                site.target = Some((offer.version.clone(), offer.commit.clone()));
                site.status = "planned";
                site.reason = plan.detail();
                site.work = Some(Work::Switch(Box::new(plan)));
            }
            Ok(None) => {
                site.target = Some((offer.version.clone(), offer.commit.clone()));
                // The switch planner verified the installed tree against the
                // fixed commit even when the native registry has no SHA.
                site.revision = Some(offer.commit.clone());
                site.work = None;
                site.status = "current";
                site.reason.clear();
            }
            Err(error) => {
                site.work = None;
                site.status = "blocked";
                site.reason = error.message;
            }
        }
    }
}

fn execute(
    ctx: &Context,
    request: Request<'_>,
    interactive: bool,
    dry: bool,
    yes: bool,
) -> Result<Value> {
    let request = Request {
        shared_approved: request.agents.shared || interactive,
        ..request
    };
    let profiles = supported_profiles(ctx)?;
    let agents = agents(&profiles);
    let picked = selected(&agents, &request, interactive, dry)?;
    if picked.is_empty() {
        return if interactive {
            Ok(json!({"mode":"cancelled","persistentWrites":false}))
        } else {
            Err(Error::attention(
                "skill_agents_missing",
                "本机找不到适用的 Agent 配置。运行 mo agent 查看配置。",
            ))
        };
    }
    let query = request.name.strip_prefix("source:").unwrap_or(request.name);
    let subject = query.split_once('@').map_or(query, |(head, _)| head);
    let github = subject.strip_prefix("github.com/").unwrap_or(subject);
    let repo = crate::policy::public_source::repository_subject(github)
        .map(|_| public_skill::Request::parse(query))
        .transpose()?;
    let repository = repo.as_ref().map(|value| value.repository.key());
    if (request.kind == Operation::Install || request.revision.is_some() || request.switch_source)
        && repository.is_none()
    {
        return Err(selector_error());
    }
    let (local, _) =
        crate::capability::resource_capabilities::collect_observed(ctx, &profiles, None, false)?;
    let fetch_offers = || {
        verified_offers(
            ctx,
            &request,
            repo.as_ref(),
            &agents,
            &picked,
            &local,
            &PUBLIC_PLUGIN_SOURCES,
        )
    };
    let repository_plan = if dry {
        fetch_offers()?
    } else {
        crate::terminal::progress::during("核对来源和安装版本", fetch_offers)?
    };
    let request = repository_plan.request(request, repository);
    let offers = &repository_plan.offers;
    let mut sites = picked
        .iter()
        .map(|&index| classify(ctx, &request, &agents[index], offers, &local, repository))
        .collect::<Vec<_>>();
    if request.kind == Operation::Upgrade
        && let Some(repo) = repository
    {
        plan_source_switches(
            ctx,
            &request,
            &mut sites,
            offers,
            &local,
            SwitchRequest {
                repository: repo,
                allow_change: interactive || request.switch_source,
            },
            crate::agent::plugin_lifecycle::SwitchOffer::prepare,
        );
    }
    check_target_scope(&mut sites, &agents, request.shared_approved);
    apply_sites(ctx, &request, sites, offers, &agents, dry, yes)
}

pub(crate) fn maintain_from_inventory(ctx: &Context, id: &str, kind: Operation) -> Result<Value> {
    maintain_inventory_using(
        ctx,
        id,
        kind,
        PUBLIC_PLUGIN_SOURCES.initial,
        crate::agent::plugin_lifecycle::SwitchOffer::prepare,
    )
}

fn maintain_inventory_using(
    ctx: &Context,
    id: &str,
    kind: Operation,
    initial: impl FnOnce(&Context, &str) -> Result<Vec<plugin_install::Offer>>,
    prepare: impl FnMut(
        &crate::agent::claude_install_source::Offer,
        &Path,
    ) -> Result<crate::agent::plugin_lifecycle::SwitchOffer>,
) -> Result<Value> {
    if ctx.chezmoi.source.is_some()
        || ctx.chezmoi.destination.is_some()
        || ctx.chezmoi.config.is_some()
    {
        return Err(Error::attention(
            "agent_skill_scope_unsupported",
            "请用对应的用户配置目录维护插件",
        ));
    }
    if crate::migration::migration_tx::pending(ctx)? {
        return Err(crate::migration::migration_tx::recovery_required(ctx));
    }
    let profiles = supported_profiles(ctx)?;
    let agents = agents(&profiles);
    let (local, _) =
        crate::capability::resource_capabilities::collect_observed(ctx, &profiles, None, false)?;
    let unavailable =
        || Error::attention("plan_stale", "所选插件或用户级安装位置已变化，请刷新清单");
    let resource = local
        .iter()
        .find(|item| item.id == id)
        .ok_or_else(unavailable)?;
    let Data::Capability {
        native_id,
        origin,
        deployments,
        ..
    } = &resource.data
    else {
        return Err(unavailable());
    };
    if !matches!(origin.manager.as_str(), "claude-plugin" | "codex-config")
        || !(resource.status == State::Present
            || (origin.manager == "codex-config" && resource.status == State::Declared))
        || kind == Operation::Install
        || (origin.manager == "codex-config" && kind != Operation::Uninstall)
    {
        return Err(unavailable());
    }
    let selection = SkillAgents::default();
    let request = Request {
        display_name: &resource.name,
        ..Request::for_target(id, kind, &selection)
    };
    let (repository, offers) = if kind == Operation::Upgrade && origin.manager == "claude-plugin" {
        inventory_plugin_offers(ctx, origin, native_id, initial)?
    } else {
        (None, vec![])
    };
    let mut sites = agents
        .iter()
        .filter(|agent| {
            deployments
                .iter()
                .any(|site| site.scope == "user" && site.harness == agent.profile.id)
        })
        .map(|agent| {
            classify(
                ctx,
                &request,
                agent,
                &offers,
                std::slice::from_ref(resource),
                repository
                    .as_ref()
                    .map(crate::policy::source_git::Repository::key),
            )
        })
        .collect::<Vec<_>>();
    if sites.is_empty() {
        return Err(unavailable());
    }
    if let Some(repo) = repository.as_ref() {
        plan_source_switches(
            ctx,
            &request,
            &mut sites,
            &offers,
            std::slice::from_ref(resource),
            SwitchRequest {
                repository: repo.key(),
                allow_change: true,
            },
            prepare,
        );
    }
    check_target_scope(&mut sites, &agents, false);
    apply_sites(ctx, &request, sites, &offers, &agents, false, false)
}

fn inventory_plugin_offers(
    ctx: &Context,
    origin: &crate::domain::resource::Origin,
    native_id: &str,
    initial: impl FnOnce(&Context, &str) -> Result<Vec<plugin_install::Offer>>,
) -> Result<(
    Option<crate::policy::source_git::Repository>,
    Vec<plugin_install::Offer>,
)> {
    let repository = match &origin.repository {
        Some(repo) => Some(repo.clone()),
        None => crate::agent::plugin_marketplaces::registered_github_repository(
            ctx,
            &origin.manager,
            &origin.record,
            native_id,
        )?,
    };
    let Some(repo) = repository else {
        return Ok((None, vec![]));
    };
    let mut offers = crate::terminal::progress::during("核对选中插件的来源", || {
        initial(ctx, repo.key())
    })?;
    offers.retain(|choice| matches!(choice, plugin_install::Offer::Claude(offer, _)
        if offer.native_id() == native_id && crate::policy::source_git::Repository::parse(&offer.repository).is_ok_and(|source| source == repo)));
    Ok(((!offers.is_empty()).then_some(repo), offers))
}

fn apply_sites(
    ctx: &Context,
    request: &Request<'_>,
    mut sites: Vec<Site<'_>>,
    offers: &[plugin_install::Offer],
    agents: &[Agent<'_>],
    dry: bool,
    yes: bool,
) -> Result<Value> {
    let shared = plan_shared_work(ctx, request, &mut sites);
    let summary = shared.as_ref().and_then(native_skills::SharedPlan::preview);
    if let Some(summary) = summary {
        for site in &mut sites {
            if matches!(site.work, Some(Work::Shared)) {
                site.status = if summary.changes {
                    "planned"
                } else {
                    "current"
                };
            }
        }
    }
    let mut planned = preview(ctx, request, &sites, offers, agents, summary);
    if dry {
        return Ok(
            json!({"agentBatch":true,"mode":"dry-run","verb":request.kind.label(),"results":planned,"persistentWrites":false}),
        );
    }
    if sites
        .iter()
        .any(|site| site.work.is_some() && site.status == "planned")
    {
        let mut text = batch_text(&planned, crate::terminal::presentation::table_width(), true);
        if let Some(summary) = shared.as_ref().and_then(native_skills::SharedPlan::preview) {
            for command in &summary.commands {
                text.push_str("\n原生命令 · ");
                text.push_str(&crate::terminal::plan::native_command(command, None));
            }
        }
        let review_sources = !yes
            && sites
                .iter()
                .filter_map(|site| site.work.as_ref())
                .any(|work| source_change(work).is_some());
        let name = crate::output::sanitize(request.display_name, false);
        if review_sources {
            if sites
                .iter()
                .filter_map(|site| site.work.as_ref())
                .any(|work| source_change(work).is_none())
            {
                crate::operations::confirm(
                    &format!(
                        "{} {name}\n需更新市场的配置会另行确认。\n{text}",
                        request.kind.label()
                    ),
                    false,
                )?;
            } else {
                crate::terminal::presentation::panel("升级计划", &text);
            }
            review_source_changes(&mut sites, &mut planned, confirm_source_change)?;
        } else {
            let action = request.kind.label();
            crate::operations::confirm(&format!("{action} {name}\n{text}"), yes)?;
        }
    }
    if sites
        .iter()
        .any(|site| site.work.is_some() && site.status == "planned")
    {
        crate::operations::recover_before_write(ctx, None)?;
    }
    perform(ctx, request, sites, offers, planned, shared)
}

fn review_source_changes(
    sites: &mut [Site<'_>],
    planned: &mut [Value],
    mut confirm: impl FnMut(&crate::agent::plugin_lifecycle::SourceSwitch) -> Result<bool>,
) -> Result<()> {
    for (site, row) in sites.iter_mut().zip(planned) {
        if let Some(plan) = site.work.as_ref().and_then(source_change)
            && !confirm(plan)?
        {
            site.work = None;
            row["status"] = json!("skipped");
            row["reason"] = json!("已选择跳过此配置。");
        }
    }
    Ok(())
}

fn confirm_source_change(plan: &crate::agent::plugin_lifecycle::SourceSwitch) -> Result<bool> {
    use crate::terminal::presentation::{PanelLine, section_panel};
    let (summary, commands) = plan.confirmation();
    let mut lines = summary
        .lines()
        .map(|line| PanelLine::Text(line.into()))
        .collect::<Vec<_>>();
    lines.push(PanelLine::Section("将执行的原命令"));
    lines.extend(commands.into_iter().map(PanelLine::Command));
    section_panel("确认更新市场并升级", &lines, false);
    let selected = picker::select(
        &["跳过此配置".into(), "确认更新并升级".into()],
        0,
        false,
        "只作用于这套配置",
        |_| None,
    )?;
    Ok(selected == [1])
}

fn plan_shared_work(
    ctx: &Context,
    request: &Request<'_>,
    sites: &mut [Site<'_>],
) -> Option<native_skills::SharedPlan> {
    if sites
        .iter()
        .any(|site| matches!(site.work, Some(Work::Shared)))
    {
        match crate::terminal::progress::during("核对共享安装和目标版本", || {
            native_skills::plan_shared(ctx, request.name, request.kind, request.revision)
        }) {
            Ok(plan) => Some(plan),
            Err(error) => {
                for site in sites {
                    if matches!(site.work, Some(Work::Shared)) {
                        site.work = None;
                        site.status = "blocked";
                        site.reason.clone_from(&error.message);
                    }
                }
                None
            }
        }
    } else {
        None
    }
}

fn check_target_scope(sites: &mut [Site<'_>], agents: &[Agent<'_>], shared_approved: bool) {
    if !shared_approved {
        for site in &mut *sites {
            if matches!(site.work, Some(Work::Shared)) {
                site.work = None;
                site.status = "blocked";
                site.reason = "需要修改共享技能目录。确认影响范围后，加 --shared 重试。".into();
            }
        }
    }
    for site in &mut *sites {
        if matches!(
            site.work,
            Some(Work::Install(..) | Work::Native(_) | Work::Switch(_))
        ) && agents.iter().any(|other| {
            other.path != site.agent.path
                && (other.path.starts_with(site.agent.path)
                    || site.agent.path.starts_with(other.path))
        }) {
            site.work = None;
            site.status = "blocked";
            site.reason = "配置目录和另一套 Agent 的目录重叠。请先核对配置位置。".into();
        }
    }
}

fn verified_revision(value: &str) -> Option<String> {
    ObjectId::parse(value).ok().map(|id| id.as_str().to_owned())
}

fn preview(
    ctx: &Context,
    request: &Request<'_>,
    sites: &[Site<'_>],
    offers: &[plugin_install::Offer],
    agents: &[Agent<'_>],
    summary: Option<&native_skills::SharedPreview>,
) -> Vec<Value> {
    let sharing = agents
        .iter()
        .filter(|agent| matches!(agent.client, "codex" | "cursor"))
        .map(|agent| agent.name.as_str())
        .collect::<Vec<_>>()
        .join("、");
    let shared_reason = if sharing.is_empty() {
        "共享目录会影响所有读取它的 Agent".into()
    } else {
        format!("共享目录会影响 {sharing} 及其他读取它的 Agent")
    };
    sites.iter().map(|site| {
        let shared = matches!(site.work, Some(Work::Shared));
        let version = match &site.work {
            Some(Work::Install(index, _)) => offers[*index].plugin_info().ok().map(|(_,v,_,_)| v),
            Some(Work::Native(intent)) => intent.target_version(),
            Some(Work::Switch(plan)) => Some(plan.version()),
            Some(Work::Shared) => request.revision.or_else(|| request.name.rsplit_once('@').map(|(_,reference)| reference)),
            None if site.status == "blocked" && site.version.is_some() => offers.iter()
                .filter(|offer| offer.client() == site.agent.client)
                .find_map(|offer| offer.plugin_info().ok().map(|(_, version, _, _)| version)),
            None => None,
        };
        let summary = summary.filter(|_| shared);
        let reason = match summary {
            Some(summary) if !summary.changes => "共享技能已经符合目标，无需启动 Skills CLI。",
            _ if shared => &shared_reason,
            _ => &site.reason,
        };
        json!({
            "agent":site.agent.name,
            "directory":if shared {ctx.home.join(".agents/skills")} else {site.agent.path.to_path_buf()},
            "status":site.status,
            "currentVersion":summary.map_or(site.version.as_deref(), |value| value.current_version.as_deref()),
            "currentRevision":summary.map_or(site.revision.as_deref(), |value| value.current_revision.as_deref()),
            "targetVersion":summary.map_or_else(
                || site.target.as_ref().map(|(version, _)| version.as_str()).or(version),
                |value| value.target_version.as_deref()
            ),
            "targetRevision":summary.map_or_else(|| {
                site.target.as_ref().map(|(_, commit)| commit.as_str()).or_else(|| match &site.work {
                    Some(Work::Install(index, _)) => offers[*index].plugin_info().ok().map(|(_, _, _, commit)| commit),
                    _ => request.revision,
                })
            }, |value| value.target_revision.as_deref()),
            "reason":reason,
        })
    }).collect()
}

fn perform(
    ctx: &Context,
    request: &Request<'_>,
    sites: Vec<Site<'_>>,
    offers: &[plugin_install::Offer],
    rows: Vec<Value>,
    mut shared_plan: Option<native_skills::SharedPlan>,
) -> Result<Value> {
    perform_with(ctx, request, sites, offers, rows, |work| match work {
        Work::Shared => shared_plan.take().ok_or_else(selector_error)?.run(ctx),
        Work::Install(index, target) => target.open().and_then(|_| {
            crate::terminal::progress::with_install_progress(|| {
                plugin_install::install_at_profile_in_batch(ctx, &offers[index], *target)
            })
        }),
        Work::Native(intent) => intent.run(ctx),
        Work::Switch(plan) => plan.run(ctx),
    })
}

fn perform_with(
    ctx: &Context,
    request: &Request<'_>,
    sites: Vec<Site<'_>>,
    offers: &[plugin_install::Offer],
    mut rows: Vec<Value>,
    mut execute: impl FnMut(Work) -> Result<Value>,
) -> Result<Value> {
    let mut physical = std::collections::BTreeMap::new();
    let mut stopped = false;
    for (site, row) in sites.into_iter().zip(&mut rows) {
        let Some(work) = site.work else { continue };
        let physical_key = match &work {
            Work::Shared => None,
            Work::Install(index, target) => {
                let (id, _, _, commit) = offers[*index].plugin_info()?;
                let identity = &target.directory.identity;
                Some((
                    identity.device,
                    identity.inode,
                    format!("install:{}:{id}:{commit}", target.client),
                ))
            }
            Work::Native(intent) => Some(intent.key()),
            Work::Switch(plan) => Some(plan.key()),
        };
        if let Some((status, reason, version, revision)) = physical.get(&physical_key) {
            row["status"] = json!(status);
            row["reason"] = json!(reason);
            row["currentVersion"] = json!(version);
            row["currentRevision"] = json!(revision);
            continue;
        }
        if stopped {
            row["status"] = json!("unattempted");
            continue;
        }
        let is_shared = matches!(work, Work::Shared);
        let outcome = execute(work);
        let revision = outcome
            .as_ref()
            .ok()
            .and_then(|value| value["currentRevision"].as_str().map(str::to_owned));
        let version = outcome.as_ref().ok().and_then(|value| {
            if is_shared && value["incomplete"] != true {
                value["currentVersion"].as_str().map(str::to_owned)
            } else {
                crate::operations::result_version(ctx, value)
            }
        });
        let (status, mut reason) = result_status(ctx, outcome)?;
        let version = version.or_else(|| {
            (status == "current")
                .then(|| row["currentVersion"].as_str().map(str::to_owned))
                .flatten()
        });
        if is_shared && status == "current" {
            reason = "共享技能已经符合目标，未启动 Skills CLI。".into();
        }
        row["status"] = json!(status);
        row["reason"] = json!(reason);
        row["currentVersion"] = json!(version);
        row["currentRevision"] = json!(revision);
        physical.insert(physical_key, (status, reason, version, revision));
        stopped = status == "unknown";
    }
    let incomplete = rows.iter().any(|row| {
        matches!(
            row["status"].as_str(),
            Some("unknown" | "blocked" | "failed" | "unattempted")
        )
    });
    Ok(
        json!({"agentBatch":true,"verb":request.kind.label(),"results":rows,"incomplete":incomplete}),
    )
}

#[cfg(test)]
#[path = "../../tests/unit/portfolio.rs"]
mod tests;

fn result_status(ctx: &Context, result: Result<Value>) -> Result<(&'static str, String)> {
    Ok(match result {
        Ok(value) if value["skipped"] == true => (
            "blocked",
            value["message"]
                .as_str()
                .unwrap_or("已有安装，请核对来源。")
                .into(),
        ),
        Ok(value)
            if value["journal"]["phase"] == "unknown" || value["continuationRequired"] == true =>
        {
            (
                "unknown",
                "尚未确认结果。再次执行时会先检查这次操作。".into(),
            )
        }
        Ok(value) if value["incomplete"] == true => {
            let pending = crate::operations::store::active(ctx)?
                .is_some_and(|journal| crate::policy::operation::state::pending(journal.phase));
            if pending {
                (
                    "unknown",
                    "尚未确认结果。再次执行时会先检查这次操作。".into(),
                )
            } else {
                (
                    "failed",
                    "这一份共享安装有未完成的技能。请核对 mo skill --details。".into(),
                )
            }
        }
        Ok(value) if value["journal"]["phase"] == "failed" => (
            "failed",
            value["journal"]["message"]
                .as_str()
                .unwrap_or("未达到目标状态。")
                .into(),
        ),
        Ok(value) if value["status"] == "current" => ("current", String::new()),
        Ok(_) => ("changed", String::new()),
        Err(error)
            if crate::operations::store::active(ctx)?
                .is_some_and(|journal| crate::policy::operation::state::pending(journal.phase)) =>
        {
            ("unknown", error.message)
        }
        Err(error) => ("failed", error.message),
    })
}

pub(crate) fn batch_text(rows: &[Value], columns: usize, preview: bool) -> String {
    use crate::terminal::presentation::table;
    use std::fmt::Write as _;

    let mut headers = vec!["Agent", "状态"];
    let mut versions = Vec::new();
    for (key, revision, label) in [
        ("currentVersion", "currentRevision", "当前版本"),
        ("targetVersion", "targetRevision", "目标版本"),
    ] {
        if preview
            || (key == "currentVersion"
                && rows
                    .iter()
                    .any(|row| row[key].is_string() || row[revision].is_string()))
        {
            headers.push(label);
            versions.push((key, revision));
        }
    }
    headers.push("安装位置");
    let data = rows
        .iter()
        .map(|row| {
            let status = match row["status"].as_str() {
                Some("planned") => "将执行",
                Some("changed") => "已完成",
                Some("current") => "已达到目标",
                Some("not-installed") => "未安装",
                Some("skipped") => "已跳过",
                Some("unattempted") => "尚未开始",
                Some("unknown") => "结果待核对",
                Some("blocked") => "暂不能操作",
                _ => "未完成",
            };
            let field = |key: &str| row[key].as_str().unwrap_or("—").to_owned();
            let mut cells = vec![field("agent"), status.into()];
            cells.extend(versions.iter().map(|(key, revision)| {
                let version = row[*key].as_str();
                let sha = row[*revision]
                    .as_str()
                    .and_then(|revision| revision.get(..7));
                match (version, sha) {
                    (Some(version), Some(sha))
                        if version != row[*revision].as_str().unwrap_or_default() =>
                    {
                        format!("{version} · {sha}")
                    }
                    (_, Some(sha)) => format!("提交 {sha}"),
                    (Some(version), None) => version.to_owned(),
                    (None, None) => "未知".into(),
                }
            }));
            cells.push(field("directory"));
            cells
        })
        .collect::<Vec<_>>();
    let mut text = table(&headers, &data, columns);
    let mut notes: Vec<(&str, Vec<&str>)> = Vec::new();
    for row in rows {
        if let Some(reason) = row["reason"].as_str().filter(|reason| !reason.is_empty()) {
            let agent = row["agent"].as_str().unwrap_or("—");
            if let Some((_, agents)) = notes.iter_mut().find(|(note, _)| *note == reason) {
                agents.push(agent);
            } else {
                notes.push((reason, vec![agent]));
            }
        }
    }
    for (reason, agents) in notes {
        let _ = writeln!(
            text,
            "说明 · {}　{}",
            crate::output::sanitize(&agents.join("、"), false),
            crate::output::sanitize(reason, false)
        );
    }
    text.trim_end().into()
}
