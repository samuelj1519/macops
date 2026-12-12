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
pub(crate) fn preview_only(preview: bool) -> bool {
    preview || output_format() == OutputFormat::Json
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
    #[arg(long, global = true, hide = true, allow_hyphen_values = true)]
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
    #[arg(
        long,
        global = true,
        value_enum,
        value_name = "FORMAT",
        help = "Output format"
    )]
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
    /// Inspect and manage terminal agents and Claude Code
    Agent(Sub<AgentCommand>),
    /// Inspect and manage individual skills
    Skill(Sub<SkillCommand>),
    /// Inspect and manage skill packs by source
    Pack(Sub<PackCommand>),
    /// Inspect and manage Claude Code and Codex plugins
    Plugin(Sub<PluginCommand>),
    /// Register, refresh, and remove plugin marketplaces
    Market(Sub<MarketCommand>),
    /// Inspect and manage chezmoi-managed files by home path
    Config(Sub<ConfigCommand>),
    /// Show or save display language (en or zh)
    Lang {
        #[arg(value_name = "LANG", help = "Language to save (en or zh)")]
        value: Option<String>,
        #[arg(long, help = PREVIEW)]
        preview: bool,
    },
}
#[derive(Debug, Default, Clone, PartialEq, Eq, Args)]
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum SkillMode {
    Auto,
    Manual,
}
#[derive(Debug, Subcommand)]
pub(crate) enum SkillCommand {
    /// List installed skills
    #[command(visible_alias = "ls")]
    List {
        #[command(flatten)]
        args: TargetArgs,
        #[arg(long, value_enum, value_name = "MODE")]
        mode: Option<SkillMode>,
    },
    /// Show details, host status, and config paths for a skill
    Show(TargetArgs),
    /// Install a single skill from a source
    #[command(visible_alias = "add")]
    Install {
        #[command(flatten)]
        write: PreviewTarget,
        #[arg(long, value_name = "SOURCE")]
        source: Option<String>,
    },
    /// Upgrade a skill installed via gh-skill
    #[command(visible_alias = "update")]
    Upgrade(PreviewTarget),
    /// Uninstall a skill installed via skills
    #[command(visible_aliases = ["rm", "remove"])]
    Uninstall {
        #[command(flatten)]
        write: PreviewTarget,
        #[arg(long)]
        all_agents: bool,
    },
    /// Check and clean dangling skill symlinks
    Doctor {
        #[arg(long)]
        fix: bool,
        #[arg(long, help = PREVIEW)]
        preview: bool,
    },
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
#[derive(Debug, Args)]
pub(crate) struct PackTarget {
    #[command(flatten)]
    pub(crate) args: TargetArgs,
    #[arg(long, value_enum, value_name = "HOST")]
    pub(crate) host: Option<PackHost>,
}
#[derive(Debug, Args)]
pub(crate) struct PackPreview {
    #[command(flatten)]
    pub(crate) target: PackTarget,
    #[arg(long, help = PREVIEW)]
    pub(crate) preview: bool,
}
#[derive(Debug, Subcommand)]
pub(crate) enum PackCommand {
    /// List installed skill packs
    #[command(visible_alias = "ls")]
    List(PackTarget),
    /// Show details and members for a skill pack
    Show(PackTarget),
    /// List available members in a pack source
    Catalog {
        #[arg(value_name = "SOURCE")]
        source: String,
        #[arg(long, value_name = "MANAGER", default_value = "skills", value_parser = ["gh-skill", "skills"])]
        manager: String,
        #[arg(long, value_name = "SCOPE", default_value = "user")]
        scope: String,
    },
    /// Install a skill pack or selected members
    #[command(visible_alias = "add")]
    Install {
        #[command(flatten)]
        pack: PackPreview,
        #[arg(long, value_name = "SKILL", conflicts_with = "all_members")]
        member: Vec<String>,
        #[arg(long)]
        all_members: bool,
    },
    /// Upgrade installed members of a skill pack
    #[command(visible_alias = "update")]
    Upgrade(PackPreview),
    /// Uninstall installed members of a skill pack
    #[command(visible_aliases = ["rm", "remove"])]
    Uninstall {
        #[command(flatten)]
        pack: PackPreview,
        #[arg(long, conflicts_with = "host")]
        all_agents: bool,
    },
    /// Run native Vercel Skills CLI (may affect multiple host directories)
    Native {
        #[arg(long, global = true, help = PREVIEW)]
        preview: bool,
        #[command(subcommand)]
        command: NativePack,
    },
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
    #[command(visible_alias = "rm")]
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
#[derive(Debug, Subcommand)]
pub(crate) enum AppCommand {
    /// List local apps across managers and mise Node requests
    #[command(visible_alias = "ls")]
    List(TargetArgs),
    /// Show details for an app or mise Node request
    Show(TargetArgs),
    /// Pin the selected app to an exact version
    Pin(PreviewTarget),
    /// Install a package that is not yet installed
    #[command(visible_alias = "add")]
    Install(PreviewTarget),
    /// Upgrade an installed package
    #[command(visible_alias = "update")]
    Upgrade {
        #[arg(long, help = "Upgrade pnpm package to latest")]
        latest: bool,
        #[command(flatten)]
        write: PreviewTarget,
    },
    /// Remove a configured mise request while keeping installed versions
    Unuse(PreviewTarget),
    /// Remove an installed package or version
    #[command(visible_aliases = ["rm", "remove"])]
    Uninstall(PreviewTarget),
}
#[derive(Debug, Args)]
pub(crate) struct NamedSel {
    #[arg(value_name = "AGENT")]
    pub(crate) name: Option<String>,
    #[command(flatten)]
    pub(crate) selector: ObjectArgs,
}
#[derive(Debug, Subcommand)]
pub(crate) enum AgentCommand {
    /// List local terminal agents and versions
    #[command(visible_alias = "ls")]
    List,
    /// Show details for a terminal agent
    Show(NamedSel),
    /// Upgrade the selected terminal agent per global config
    #[command(visible_alias = "update")]
    Upgrade(PreviewTarget),
    /// Uninstall one installed version of the selected terminal agent
    #[command(visible_aliases = ["rm", "remove"])]
    Uninstall(PreviewTarget),
    /// Pin the selected terminal agent to an exact version
    Pin(PreviewTarget),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum PluginHost {
    Claude,
    Codex,
}
#[derive(Debug, Args)]
pub(crate) struct PluginTarget {
    #[arg(value_name = "NAME@MARKET")]
    pub(crate) id: String,
    #[arg(long, value_enum, value_name = "HOST", default_value_t = PluginHost::Claude)]
    pub(crate) host: PluginHost,
    #[arg(long, value_name = "LAYER", default_value = "user", help = LAYER)]
    pub(crate) layer: String,
    #[arg(long, value_name = "DIR", help = "Codex home override (Codex only)")]
    pub(crate) scope: Option<String>,
}
#[derive(Debug, Args)]
pub(crate) struct PluginWrite {
    #[command(flatten)]
    pub(crate) target: PluginTarget,
    #[arg(long, help = PREVIEW)]
    pub(crate) preview: bool,
}
#[derive(Debug, Args)]
pub(crate) struct ClaudePluginWrite {
    #[arg(value_name = "NAME@MARKET")]
    pub(crate) id: String,
    #[arg(long, value_name = "LAYER", default_value = "user", help = LAYER)]
    pub(crate) layer: String,
    #[arg(long, help = PREVIEW)]
    pub(crate) preview: bool,
}
#[derive(Debug, Subcommand)]
pub(crate) enum PluginCommand {
    /// List installed plugins across Claude Code and Codex
    #[command(visible_alias = "ls")]
    List {
        #[arg(long, value_enum, value_name = "HOST")]
        host: Option<PluginHost>,
        #[arg(long, value_name = "LAYER", help = LAYER)]
        layer: Option<String>,
        #[arg(long, value_name = "DIR", help = "Codex home override (Codex only)")]
        scope: Option<String>,
    },
    /// Show details for a plugin
    Show(PluginTarget),
    /// Install a plugin
    #[command(visible_alias = "add")]
    Install(PluginWrite),
    /// Upgrade a Claude Code plugin
    #[command(visible_alias = "update")]
    Upgrade(ClaudePluginWrite),
    /// Uninstall a plugin
    #[command(visible_aliases = ["rm", "remove"])]
    Uninstall(PluginWrite),
    /// Enable a Claude Code plugin
    Enable(ClaudePluginWrite),
    /// Disable a Claude Code plugin
    Disable(ClaudePluginWrite),
}
#[derive(Debug, Args)]
pub(crate) struct MarketScope {
    #[arg(long, value_enum, value_name = "HOST")]
    pub(crate) host: PluginHost,
    #[arg(long, value_name = "DIR", help = "Codex home override (Codex only)")]
    pub(crate) scope: Option<String>,
    #[arg(long, help = PREVIEW)]
    pub(crate) preview: bool,
}
#[derive(Debug, Subcommand)]
pub(crate) enum MarketCommand {
    /// List registered plugin marketplaces across Claude Code and Codex
    #[command(visible_alias = "ls")]
    List {
        #[arg(long, value_enum, value_name = "HOST")]
        host: Option<PluginHost>,
        #[arg(long, value_name = "DIR", help = "Codex home override (Codex only)")]
        scope: Option<String>,
    },
    /// Register a plugin marketplace
    Add {
        #[arg(value_name = "SOURCE")]
        source: String,
        #[command(flatten)]
        target: MarketScope,
    },
    /// Refresh a registered marketplace
    Refresh {
        #[arg(value_name = "MARKETPLACE")]
        name: String,
        #[command(flatten)]
        target: MarketScope,
    },
    /// Remove a registered marketplace
    #[command(visible_alias = "rm")]
    Remove {
        #[arg(value_name = "MARKETPLACE")]
        name: String,
        #[command(flatten)]
        target: MarketScope,
    },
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
    #[command(visible_alias = "ls")]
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
