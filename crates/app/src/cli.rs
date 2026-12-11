use crate::terminal::operation::OutputFormat;
use clap::{Args, Parser, Subcommand, ValueEnum};
use std::sync::atomic::{AtomicU8, Ordering};

static FMT: AtomicU8 = AtomicU8::new(0);
const PREVIEW: &str = "Print the native command and scope without executing";
const LAYER: &str = "Claude plugin scope layer: user, project, or local";

pub(crate) fn set_output_format(cli: &Cli) {
    let f = cli.format.unwrap_or(OutputFormat::Text) as u8;
    FMT.store([f, 1][usize::from(cli.json)], Ordering::Relaxed);
}
pub(crate) fn output_format() -> OutputFormat {
    [OutputFormat::Text, OutputFormat::Json, OutputFormat::Tsv]
        [FMT.load(Ordering::Relaxed).min(2) as usize]
}
#[derive(Debug, Args)]
pub(crate) struct Sub<T: Subcommand> {
    #[command(subcommand)]
    pub(crate) c: Option<T>,
}
/// Manage local apps, terminal agents, skills, plugins, and config
#[derive(Debug, Parser)]
#[command(name = "macops", bin_name = "mo", version)]
pub(crate) struct Cli {
    #[arg(
        long,
        global = true,
        value_name = "DIR",
        help = "Original caller directory"
    )]
    #[arg(allow_hyphen_values = true)]
    pub(crate) caller_dir: Option<String>,
    #[arg(long, global = true, value_name = "DIR", help = "Project directory")]
    pub(crate) project_dir: Option<String>,
    #[arg(
        long,
        global = true,
        conflicts_with = "format",
        help = "Emit JSON output"
    )]
    pub(crate) json: bool,
    #[arg(long, global = true, value_enum, value_name = "FORMAT")]
    #[arg(help = "Output format")]
    pub(crate) format: Option<OutputFormat>,
    #[arg(
        long,
        global = true,
        value_name = "LANG",
        help = "Display language (en or zh)"
    )]
    pub(crate) lang: Option<String>,
    #[command(subcommand)]
    pub(crate) section: Option<Section>,
}
#[derive(Debug, Subcommand)]
pub(crate) enum Section {
    /// Inspect and manage local CLI apps and runtimes
    App(Sub<AppCommand>),
    /// Inspect and manage terminal agents and Claude Code profiles
    Agent(Sub<AgentCommand>),
    /// Inspect and manage individual skills (alias for `mo cap skill`)
    Skill(Sub<CapSkills>),
    /// Inspect and manage skill packs by source (alias for `mo cap pack`)
    Pack(Sub<CapPacks>),
    /// Inspect and manage terminal agent plugins (alias for `mo agent plugin`)
    Plugin(Sub<AgentPlugins>),
    /// Register, refresh, and remove plugin marketplaces (alias for `mo agent marketplace`)
    Market(Sub<AgentMarkets>),
    /// Inspect and manage chezmoi-managed files by home path
    Config(Sub<ConfigCommand>),
    /// Inspect and manage skills and skill packs
    Cap(Sub<CapCommand>),
    /// Show or configure display language
    Lang(Sub<LangCommand>),
    /// Show offline usage for any command
    #[command(name = "tldr")]
    Tldr {
        #[arg(value_name = "COMMAND", num_args = 0..)]
        path: Vec<String>,
    },
}
#[derive(Debug, Subcommand)]
pub(crate) enum LangCommand {
    /// Show active language, source, and config path
    Show,
    /// Save default language to config (en or zh-CN)
    Set {
        #[arg(value_name = "LANG")]
        lang: String,
        #[arg(long, help = PREVIEW)]
        preview: bool,
    },
}
#[derive(Debug, Default, Clone, Args)]
pub(crate) struct ObjectArgs {
    #[arg(long, value_name = "MANAGER", help = "Native tool manager")]
    pub(crate) manager: Option<String>,
    #[arg(long, value_name = "ID", help = "Native identifier")]
    pub(crate) id: Option<String>,
    #[arg(long, value_name = "SCOPE", help = "Target scope")]
    pub(crate) scope: Option<String>,
}
impl ObjectArgs {
    pub(crate) fn of(m: &str, id: &str, sc: &str) -> Self {
        let (manager, id, scope) = (Some(m.into()), Some(id.into()), Some(sc.into()));
        Self { manager, id, scope }
    }
    pub(crate) fn parts(&self) -> (Option<&str>, Option<&str>, Option<&str>) {
        (
            self.manager.as_deref(),
            self.id.as_deref(),
            self.scope.as_deref(),
        )
    }
    pub(crate) fn with_target(&self, target: Option<&str>) -> Self {
        let mut s = self.clone();
        s.id = s.id.or_else(|| target.map(str::to_owned));
        s
    }
}
#[derive(Debug, Args)]
pub(crate) struct TargetArgs {
    #[arg(value_name = "TARGET", conflicts_with = "id")]
    pub(crate) target: Option<String>,
    #[command(flatten)]
    pub(crate) selector: ObjectArgs,
}
impl TargetArgs {
    pub(crate) fn resolve(&self) -> ObjectArgs {
        self.selector.with_target(self.target.as_deref())
    }
}
#[derive(Debug, Args)]
pub(crate) struct PreviewTarget {
    #[arg(long, help = PREVIEW)]
    pub(crate) preview: bool,
    #[command(flatten)]
    pub(crate) args: TargetArgs,
}
#[derive(Debug, Subcommand)]
pub(crate) enum CapCommand {
    /// Inspect and manage individual skills
    Skill(Sub<CapSkills>),
    /// Inspect and manage skill packs by source
    Pack(Sub<CapPacks>),
}
#[derive(Debug, Subcommand)]
pub(crate) enum CapPacks {
    /// Run native Vercel Skills CLI (may affect multiple host directories)
    Native {
        #[arg(long, global = true, help = PREVIEW)]
        preview: bool,
        #[command(subcommand)]
        command: NativePack,
    },
    /// List available members in a pack source
    Catalog {
        #[arg(value_name = "SOURCE")]
        source: String,
        #[arg(long, value_name = "MANAGER", value_parser = ["gh-skill", "skills"])]
        manager: String,
        #[arg(long, value_name = "SCOPE", default_value = "user")]
        scope: String,
    },
    #[command(flatten)]
    Skills(CapSkills),
}
#[derive(Debug, Subcommand)]
pub(crate) enum NativePack {
    /// Install skills from a source
    Add {
        #[arg(value_name = "SOURCE")]
        source: Option<String>,
        #[arg(long, value_name = "SKILL")]
        skill: Vec<String>,
        #[command(flatten)]
        options: NativePackOptions,
    },
    /// Upgrade installed skills
    Update {
        #[arg(long, value_name = "SOURCE")]
        source: Option<String>,
        #[arg(long, conflicts_with = "project")]
        global: bool,
        #[arg(long)]
        project: bool,
        #[arg(long)]
        yes: bool,
    },
    /// Remove installed skills
    Remove {
        #[arg(value_name = "TARGET")]
        targets: Vec<String>,
        #[command(flatten)]
        options: NativePackOptions,
    },
}
#[derive(Debug, Args)]
pub(crate) struct NativePackOptions {
    #[arg(long, value_name = "HOST")]
    pub(crate) agent: Vec<String>,
    #[arg(long)]
    pub(crate) global: bool,
    #[arg(long)]
    pub(crate) yes: bool,
}
#[derive(Debug, Args)]
pub(crate) struct CapSkillTarget {
    #[arg(value_name = "TARGET", conflicts_with = "id")]
    pub(crate) target: Option<String>,
    #[command(flatten)]
    pub(crate) selector: ObjectArgs,
    #[arg(long, value_enum, value_name = "HOST")]
    pub(crate) host: Option<PackHost>,
    #[arg(long, value_name = "PROFILE")]
    pub(crate) profile: Option<String>,
}
#[derive(Debug, Args)]
pub(crate) struct CapPreview {
    #[command(flatten)]
    pub(crate) target: CapSkillTarget,
    #[arg(long, help = PREVIEW)]
    pub(crate) preview: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum PackHost {
    #[value(alias = "claude-code")]
    Claude,
    #[value(alias = "antigravity-cli")]
    Agy,
    Continue,
    Windsurf,
}
#[derive(Debug, Subcommand)]
pub(crate) enum CapSkills {
    /// List installed skills or skill packs
    List(CapSkillTarget),
    /// Show details and origin for a skill or pack
    Show(CapSkillTarget),
    /// Install a skill or selected members from a pack
    Install {
        #[command(flatten)]
        cap: CapPreview,
        #[arg(long, value_name = "SOURCE")]
        source: Option<String>,
        #[arg(long, value_name = "SKILL", conflicts_with = "all_members")]
        member: Vec<String>,
        #[arg(long)]
        all_members: bool,
    },
    /// Show host skill configuration paths and editing guidance
    Configure {
        #[command(flatten)]
        cap: CapPreview,
        #[arg(long, value_enum, value_name = "HOST")]
        agent: crate::skill::invocation::SkillAgent,
        #[arg(long, conflicts_with = "disable", required_unless_present = "disable")]
        enable: bool,
        #[arg(long)]
        disable: bool,
    },
    /// Upgrade selected skill or pack members
    #[command(visible_alias = "update")]
    Upgrade(CapPreview),
    /// Uninstall selected skill or pack members
    #[command(visible_alias = "remove")]
    Uninstall(CapPreview),
}
#[derive(Debug, Subcommand)]
pub(crate) enum AppCommand {
    /// List local apps across managers and mise Node requests
    List(TargetArgs),
    /// Show details for an app or mise Node request
    Show(TargetArgs),
    /// Pin the selected app to an exact version
    Pin(PreviewTarget),
    /// Install a package that is not yet installed
    Install(PreviewTarget),
    /// Upgrade an installed package
    Upgrade {
        #[arg(long, help = "Upgrade pnpm package to latest")]
        latest: bool,
        #[command(flatten)]
        write: PreviewTarget,
    },
    /// Remove a configured mise request while keeping installed versions
    Unuse(PreviewTarget),
    /// Remove an installed package or version
    Uninstall(PreviewTarget),
}
#[derive(Debug, Args)]
pub(crate) struct NamedSel {
    #[arg(value_name = "PROFILE")]
    pub(crate) name: Option<String>,
    #[command(flatten)]
    pub(crate) selector: ObjectArgs,
}
#[derive(Debug, Subcommand)]
pub(crate) enum AgentCommand {
    /// List local terminal agents, versions, and Claude Code profiles
    List,
    /// Show details for a terminal agent or Claude Code profile
    Show(NamedSel),
    /// Upgrade the selected terminal agent per global config
    Upgrade(PreviewTarget),
    /// Uninstall one installed version of the selected terminal agent
    Uninstall(PreviewTarget),
    /// Pin the selected terminal agent to an exact version
    Pin(PreviewTarget),
    /// Inspect and manage plugins for the selected terminal agent
    Plugin(Sub<AgentPlugins>),
    /// Register, refresh, and remove plugin marketplaces for the selected agent
    Marketplace(Sub<AgentMarkets>),
}
#[derive(Debug, Args)]
pub(crate) struct PluginTarget {
    #[arg(long, value_name = "LAYER", help = LAYER)]
    pub(crate) plugin_scope: Option<String>,
    #[command(flatten)]
    pub(crate) args: TargetArgs,
}
#[derive(Debug, Subcommand)]
pub(crate) enum AgentPlugins {
    /// List installed plugins for the selected terminal agent
    List {
        #[arg(long, value_name = "LAYER", help = LAYER)]
        plugin_scope: Option<String>,
        #[command(flatten)]
        sel: NamedSel,
    },
    /// Show details and cross-profile comparison for a plugin
    Show(PluginTarget),
    /// Install a plugin
    Install(PluginArgs),
    /// Upgrade a plugin
    #[command(visible_alias = "update")]
    Upgrade(PluginArgs),
    /// Uninstall a plugin
    #[command(visible_alias = "remove")]
    Uninstall(PluginArgs),
    /// Enable a plugin
    Enable(PluginArgs),
    /// Disable a plugin
    Disable(PluginArgs),
}
#[derive(Debug, Args)]
pub(crate) struct PluginArgs {
    #[arg(long, help = PREVIEW)]
    pub(crate) preview: bool,
    #[command(flatten)]
    pub(crate) target: PluginTarget,
}
#[derive(Debug, Args)]
pub(crate) struct MarketWrite {
    #[command(flatten)]
    pub(crate) selector: ObjectArgs,
    #[arg(long, help = PREVIEW)]
    pub(crate) preview: bool,
}
#[derive(Debug, Args)]
pub(crate) struct NamedMarket {
    #[arg(value_name = "MARKETPLACE")]
    pub(crate) name: String,
    #[command(flatten)]
    pub(crate) write: MarketWrite,
}
#[derive(Debug, Subcommand)]
pub(crate) enum AgentMarkets {
    /// List registered marketplaces
    List(ObjectArgs),
    /// Register a plugin marketplace
    Add {
        #[arg(value_name = "SOURCE")]
        source: String,
        #[command(flatten)]
        write: MarketWrite,
    },
    /// Refresh a registered marketplace
    Refresh(NamedMarket),
    /// Remove a registered marketplace
    Remove(NamedMarket),
}
#[derive(Debug, Args)]
pub(crate) struct PathArg {
    #[arg(value_name = "HOME_PATH")]
    pub(crate) path: Option<String>,
}
#[derive(Debug, Args)]
pub(crate) struct PathWrite {
    #[arg(long, help = PREVIEW)]
    pub(crate) preview: bool,
    #[arg(value_name = "HOME_PATH")]
    pub(crate) path: Option<String>,
}
#[derive(Debug, Subcommand)]
pub(crate) enum ConfigCommand {
    /// List managed home paths and current drift
    List,
    /// Show details and diff for a managed home path
    Show(PathArg),
    /// Show diff between local file and managed source
    Diff(PathArg),
    /// Edit a managed file via `chezmoi edit`
    Edit(PathWrite),
    /// Apply a single managed config file
    Apply {
        #[arg(long, help = PREVIEW)]
        preview: bool,
        #[arg(value_name = "HOME_PATH", required = true)]
        path: Option<String>,
    },
    /// Re-add local changes back to chezmoi source
    #[command(name = "re-add")]
    ReAdd(PathWrite),
    /// Add a home path to chezmoi management
    Add(PathWrite),
    /// Stop managing a path in chezmoi (`forget`)
    Forget(PathWrite),
}
