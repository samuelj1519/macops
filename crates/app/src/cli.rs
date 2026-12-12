use crate::terminal::operation::OutputFormat;
use clap::{Args, Parser, Subcommand, ValueEnum};
use std::sync::atomic::{AtomicU8, Ordering};
static FMT: AtomicU8 = AtomicU8::new(0);
const PREVIEW: &str = "Print the native command and scope without executing";
const LAYER: &str = "Claude plugin scope layer: user, project, or local";
const CX_SC: &str = "Codex home override (Codex only)";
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
    App(Sub<AppCommand>),
    Agent(Sub<AgentCommand>),
    Skill(Sub<SkillCommand>),
    Pack(Sub<PackCommand>),
    Plugin(Sub<PluginCommand>),
    Market(Sub<MarketCommand>),
    Config(Sub<ConfigCommand>),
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
    #[command(visible_alias = "ls")]
    List {
        #[command(flatten)]
        args: TargetArgs,
        #[arg(long, value_enum, value_name = "MODE")]
        mode: Option<SkillMode>,
    },
    Show(TargetArgs),
    #[command(visible_alias = "add")]
    Install {
        #[command(flatten)]
        write: PreviewTarget,
        #[arg(long, value_name = "SOURCE")]
        source: Option<String>,
    },
    #[command(visible_alias = "update")]
    Upgrade(PreviewTarget),
    #[command(visible_aliases = ["rm", "remove"])]
    Uninstall {
        #[command(flatten)]
        write: PreviewTarget,
        #[arg(long)]
        all_agents: bool,
    },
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
    #[command(visible_alias = "ls")]
    List(PackTarget),
    Show(PackTarget),
    Catalog {
        #[arg(value_name = "SOURCE")]
        source: String,
        #[arg(long, value_name = "MANAGER", default_value = "skills", value_parser = ["gh-skill", "skills"])]
        manager: String,
        #[arg(long, value_name = "SCOPE", default_value = "user")]
        scope: String,
    },
    #[command(visible_alias = "add")]
    Install {
        #[command(flatten)]
        pack: PackPreview,
        #[arg(long, value_name = "SKILL", conflicts_with = "all_members")]
        member: Vec<String>,
        #[arg(long)]
        all_members: bool,
    },
    #[command(visible_alias = "update")]
    Upgrade(PackPreview),
    #[command(visible_aliases = ["rm", "remove"])]
    Uninstall {
        #[command(flatten)]
        pack: PackPreview,
        #[arg(long, conflicts_with = "host")]
        all_agents: bool,
    },
    Native {
        #[arg(long, global = true, help = PREVIEW)]
        preview: bool,
        #[command(subcommand)]
        command: NativePack,
    },
}
#[derive(Debug, Subcommand)]
pub(crate) enum NativePack {
    Add {
        #[arg(value_name = "SOURCE")]
        source: Option<String>,
        #[arg(long, value_name = "SKILL")]
        skill: Vec<String>,
        #[command(flatten)]
        options: NativePackOptions,
    },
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
    #[command(visible_alias = "ls")]
    List(TargetArgs),
    Show(TargetArgs),
    Pin(PreviewTarget),
    #[command(visible_alias = "add")]
    Install(PreviewTarget),
    #[command(visible_alias = "update")]
    Upgrade {
        #[arg(long, help = "Upgrade pnpm package to latest")]
        latest: bool,
        #[command(flatten)]
        write: PreviewTarget,
    },
    Unuse(PreviewTarget),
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
    #[command(visible_alias = "ls")]
    List,
    Show(NamedSel),
    #[command(visible_alias = "update")]
    Upgrade(PreviewTarget),
    #[command(visible_aliases = ["rm", "remove"])]
    Uninstall(PreviewTarget),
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
    #[arg(long, value_name = "DIR", help = CX_SC)]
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
    #[command(visible_alias = "ls")]
    List {
        #[arg(long, value_enum, value_name = "HOST")]
        host: Option<PluginHost>,
        #[arg(long, value_name = "LAYER", help = LAYER)]
        layer: Option<String>,
        #[arg(long, value_name = "DIR", help = CX_SC)]
        scope: Option<String>,
    },
    Show(PluginTarget),
    #[command(visible_alias = "add")]
    Install(PluginWrite),
    #[command(visible_alias = "update")]
    Upgrade(ClaudePluginWrite),
    #[command(visible_aliases = ["rm", "remove"])]
    Uninstall(PluginWrite),
    Enable(ClaudePluginWrite),
    Disable(ClaudePluginWrite),
}
#[derive(Debug, Args)]
pub(crate) struct MarketScope {
    #[arg(long, value_enum, value_name = "HOST")]
    pub(crate) host: PluginHost,
    #[arg(long, value_name = "DIR", help = CX_SC)]
    pub(crate) scope: Option<String>,
    #[arg(long, help = PREVIEW)]
    pub(crate) preview: bool,
}
#[derive(Debug, Subcommand)]
pub(crate) enum MarketCommand {
    #[command(visible_alias = "ls")]
    List {
        #[arg(long, value_enum, value_name = "HOST")]
        host: Option<PluginHost>,
        #[arg(long, value_name = "DIR", help = CX_SC)]
        scope: Option<String>,
    },
    Add {
        #[arg(value_name = "SOURCE")]
        source: String,
        #[command(flatten)]
        target: MarketScope,
    },
    Refresh {
        #[arg(value_name = "MARKETPLACE")]
        name: String,
        #[command(flatten)]
        target: MarketScope,
    },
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
    #[command(visible_alias = "ls")]
    List,
    Show(PathArg),
    Diff(PathArg),
    Edit(PathWrite),
    Apply {
        #[arg(long, help = PREVIEW)]
        preview: bool,
        #[arg(value_name = "HOME_PATH", required = true)]
        path: Option<String>,
    },
    #[command(name = "re-add")]
    ReAdd(PathWrite),
    Add(PathWrite),
    Forget(PathWrite),
}
