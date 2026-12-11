use crate::terminal::operation::OutputFormat;
use clap::{Args, Parser, Subcommand, ValueEnum};
use std::sync::atomic::{AtomicU8, Ordering};

static FMT: AtomicU8 = AtomicU8::new(0);
const PREVIEW: &str = "只打印原生命令和范围，不执行";
const LAYER: &str = "Claude 插件作用层：user、project 或 local";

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
/// 管理本机应用、终端 Agent、能力和配置
#[derive(Debug, Parser)]
#[command(name = "macops", bin_name = "mo", version)]
pub(crate) struct Cli {
    #[arg(long, global = true, value_name = "目录", help = "原调用目录")]
    #[arg(allow_hyphen_values = true)]
    pub(crate) caller_dir: Option<String>,
    #[arg(long, global = true, value_name = "目录", help = "项目目录")]
    pub(crate) project_dir: Option<String>,
    #[arg(long, global = true, conflicts_with = "format", help = "JSON 输出")]
    pub(crate) json: bool,
    #[arg(long, global = true, value_enum, value_name = "格式")]
    #[arg(help = "输出格式")]
    pub(crate) format: Option<OutputFormat>,
    #[command(subcommand)]
    pub(crate) section: Option<Section>,
}
#[derive(Debug, Subcommand)]
pub(crate) enum Section {
    /// 查看和管理本机应用
    App(Sub<AppCommand>),
    /// 查看和管理终端 Agent
    Agent(Sub<AgentCommand>),
    /// 查看和管理单个技能（等同 mo cap skill）
    Skill(Sub<CapSkills>),
    /// 按来源查看和管理能力包（等同 mo cap pack）
    Pack(Sub<CapPacks>),
    /// 查看和管理终端 Agent 插件（等同 mo agent plugin）
    Plugin(Sub<AgentPlugins>),
    /// 登记、刷新和移除插件市场（等同 mo agent marketplace）
    Market(Sub<AgentMarkets>),
    /// 用家目录路径查看和管理 chezmoi 配置
    Config(Sub<ConfigCommand>),
    /// 查看和管理技能与能力包
    Cap(Sub<CapCommand>),
    /// 查看任意命令的用法
    #[command(name = "tldr")]
    Tldr {
        #[arg(value_name = "命令", num_args = 0..)]
        path: Vec<String>,
    },
}
#[derive(Debug, Default, Clone, Args)]
pub(crate) struct ObjectArgs {
    #[arg(long, value_name = "管理器", help = "原生工具")]
    pub(crate) manager: Option<String>,
    #[arg(long, value_name = "标识", help = "原生标识")]
    pub(crate) id: Option<String>,
    #[arg(long, value_name = "范围", help = "作用范围")]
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
    #[arg(value_name = "目标", conflicts_with = "id")]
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
    /// 查看和管理单个技能
    Skill(Sub<CapSkills>),
    /// 按来源查看和管理能力包
    Pack(Sub<CapPacks>),
}
#[derive(Debug, Subcommand)]
pub(crate) enum CapPacks {
    /// 使用 Vercel Skills 原生交互，可能影响多个宿主目录
    Native {
        #[arg(long, global = true, help = PREVIEW)]
        preview: bool,
        #[command(subcommand)]
        command: NativePack,
    },
    /// 查看指定来源的成员清单
    Catalog {
        #[arg(value_name = "来源")]
        source: String,
        #[arg(long, value_name = "管理器", value_parser = ["gh-skill", "skills"])]
        manager: String,
        #[arg(long, value_name = "范围", default_value = "user")]
        scope: String,
    },
    #[command(flatten)]
    Skills(CapSkills),
}
#[derive(Debug, Subcommand)]
pub(crate) enum NativePack {
    /// 从来源安装技能
    Add {
        #[arg(value_name = "来源")]
        source: Option<String>,
        #[arg(long, value_name = "技能名")]
        skill: Vec<String>,
        #[command(flatten)]
        options: NativePackOptions,
    },
    /// 升级已安装技能
    Update {
        #[arg(long, value_name = "来源")]
        source: Option<String>,
        #[arg(long, conflicts_with = "project")]
        global: bool,
        #[arg(long)]
        project: bool,
        #[arg(long)]
        yes: bool,
    },
    /// 卸载已安装技能
    Remove {
        #[arg(value_name = "技能名或来源")]
        targets: Vec<String>,
        #[command(flatten)]
        options: NativePackOptions,
    },
}
#[derive(Debug, Args)]
pub(crate) struct NativePackOptions {
    #[arg(long, value_name = "宿主")]
    pub(crate) agent: Vec<String>,
    #[arg(long)]
    pub(crate) global: bool,
    #[arg(long)]
    pub(crate) yes: bool,
}
#[derive(Debug, Args)]
pub(crate) struct CapSkillTarget {
    #[arg(value_name = "目标", conflicts_with = "id")]
    pub(crate) target: Option<String>,
    #[command(flatten)]
    pub(crate) selector: ObjectArgs,
    #[arg(long, value_enum, value_name = "宿主")]
    pub(crate) host: Option<PackHost>,
    #[arg(long, value_name = "配置")]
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
    /// 列出本机已装技能或能力包
    List(CapSkillTarget),
    /// 查看一个技能或能力包及其来源
    Show(CapSkillTarget),
    /// 安装技能或从能力包中选择成员
    Install {
        #[command(flatten)]
        cap: CapPreview,
        #[arg(long, value_name = "来源")]
        source: Option<String>,
        #[arg(long, value_name = "技能名", conflicts_with = "all_members")]
        member: Vec<String>,
        #[arg(long)]
        all_members: bool,
    },
    /// 查看技能调用配置路径及编辑指引
    Configure {
        #[command(flatten)]
        cap: CapPreview,
        #[arg(long, value_enum, value_name = "宿主")]
        agent: crate::skill::invocation::SkillAgent,
        #[arg(long, conflicts_with = "disable", required_unless_present = "disable")]
        enable: bool,
        #[arg(long)]
        disable: bool,
    },
    /// 升级所选技能或来源成员
    #[command(visible_alias = "update")]
    Upgrade(CapPreview),
    /// 卸载所选技能或来源成员
    #[command(visible_alias = "remove")]
    Uninstall(CapPreview),
}
#[derive(Debug, Subcommand)]
pub(crate) enum AppCommand {
    /// 列出各管理器的本地应用和 mise Node 请求
    List(TargetArgs),
    /// 查看一个应用或 mise Node 请求
    Show(TargetArgs),
    /// 把所选应用固定到一个完整版本
    Pin(PreviewTarget),
    /// 安装一个尚未安装的包
    Install(PreviewTarget),
    /// 升级一个已安装的包
    Upgrade {
        #[arg(long, help = "pnpm 按 latest 升级")]
        latest: bool,
        #[command(flatten)]
        write: PreviewTarget,
    },
    /// 去掉配置请求，保留 mise 已安装版本
    Unuse(PreviewTarget),
    /// 删除已安装的包或版本
    Uninstall(PreviewTarget),
}
#[derive(Debug, Args)]
pub(crate) struct NamedSel {
    #[arg(value_name = "配置名")]
    pub(crate) name: Option<String>,
    #[command(flatten)]
    pub(crate) selector: ObjectArgs,
}
#[derive(Debug, Subcommand)]
pub(crate) enum AgentCommand {
    /// 列出本机终端 Agent、版本和 Claude Code 配置目录
    List,
    /// 查看一个终端 Agent 或 Claude Code 配置目录
    Show(NamedSel),
    /// 按全局配置升级所选终端 Agent
    Upgrade(PreviewTarget),
    /// 卸载所选终端 Agent 的一个已安装版本
    Uninstall(PreviewTarget),
    /// 把所选终端 Agent 固定到一个完整版本
    Pin(PreviewTarget),
    /// 查看和管理所选终端 Agent 的插件
    Plugin(Sub<AgentPlugins>),
    /// 登记、刷新和移除所选终端 Agent 的插件市场
    Marketplace(Sub<AgentMarkets>),
}
#[derive(Debug, Args)]
pub(crate) struct PluginTarget {
    #[arg(long, value_name = "作用层", help = LAYER)]
    pub(crate) plugin_scope: Option<String>,
    #[command(flatten)]
    pub(crate) args: TargetArgs,
}
#[derive(Debug, Subcommand)]
pub(crate) enum AgentPlugins {
    /// 列出所选终端 Agent 的本地插件
    List {
        #[arg(long, value_name = "作用层", help = LAYER)]
        plugin_scope: Option<String>,
        #[command(flatten)]
        sel: NamedSel,
    },
    /// 查看所选终端 Agent 的一个插件及对照
    Show(PluginTarget),
    /// 安装一个插件
    Install(PluginArgs),
    /// 升级一个插件
    #[command(visible_alias = "update")]
    Upgrade(PluginArgs),
    /// 卸载一个插件
    #[command(visible_alias = "remove")]
    Uninstall(PluginArgs),
    /// 启用一个插件
    Enable(PluginArgs),
    /// 停用一个插件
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
    #[arg(value_name = "市场名")]
    pub(crate) name: String,
    #[command(flatten)]
    pub(crate) write: MarketWrite,
}
#[derive(Debug, Subcommand)]
pub(crate) enum AgentMarkets {
    /// 查看登记的市场
    List(ObjectArgs),
    /// 登记一个插件市场
    Add {
        #[arg(value_name = "来源")]
        source: String,
        #[command(flatten)]
        write: MarketWrite,
    },
    /// 刷新一个已登记的市场
    Refresh(NamedMarket),
    /// 移除一个已登记的市场
    Remove(NamedMarket),
}
#[derive(Debug, Args)]
pub(crate) struct PathArg {
    #[arg(value_name = "家目录路径")]
    pub(crate) path: Option<String>,
}
#[derive(Debug, Args)]
pub(crate) struct PathWrite {
    #[arg(long, help = PREVIEW)]
    pub(crate) preview: bool,
    #[arg(value_name = "家目录路径")]
    pub(crate) path: Option<String>,
}
#[derive(Debug, Subcommand)]
pub(crate) enum ConfigCommand {
    /// 列出已纳入文件的家目录路径和当次差异
    List,
    /// 查看一个家目录路径的详情和差异
    Show(PathArg),
    /// 查看本机配置与托管版本的差异
    Diff(PathArg),
    /// 编辑：把终端交给 chezmoi edit
    Edit(PathWrite),
    /// 应用单个已托管配置文件
    Apply {
        #[arg(long, help = PREVIEW)]
        preview: bool,
        #[arg(value_name = "家目录路径", required = true)]
        path: Option<String>,
    },
    /// 收回 re-add：把本机改动写回源码
    #[command(name = "re-add")]
    ReAdd(PathWrite),
    /// 纳入 add：把家目录路径交给 chezmoi
    Add(PathWrite),
    /// 放弃 forget：不再由 chezmoi 管理这个路径
    Forget(PathWrite),
}
