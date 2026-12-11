//! Codex 的已配置本地市场。账号市场保留给原生入口。

use crate::claude_plugin::{Context, valid_id};
use crate::cli::{self, ObjectArgs};
use crate::dispatch::{self, Identity, Operation};
use crate::marketplace::{self, Action as MarketAction, Market as Mkt};
use crate::native_app::execution::{Launch, Workspace, environment};
use crate::terminal::picker::{self, ActionItem};
use crate::terminal::{operation, presentation::tty};
use crate::util::{self, canon_or, disp, jarr, jbool, jstr, ok_or};
use crate::{app, object::ObjectKey, output};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{ExitCode, Stdio};
use std::{collections::BTreeSet, io};

const PATH_ALIAS_NOTICE: &str = "WARNING: proceeding, even though we could not create PATH aliases: Operation not permitted (os error 1)";
pub(crate) const MANAGER: &str = "codex-plugin";
type Res<T = ()> = Result<T, String>;
type Io = io::Result<ExitCode>;
type Row = ((String, PathBuf), Plugin);

struct Codex(
    Identity,
    #[allow(
        dead_code,
        reason = "keeps workspace ownership alongside command launch"
    )]
    Workspace,
    PathBuf,
    Launch,
);
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Plugin(
    pub(crate) String,
    pub(crate) bool,
    pub(crate) bool,
    pub(crate) Option<String>,
    pub(crate) PathBuf,
    pub(crate) bool,
);
impl Plugin {
    fn state(&self) -> &'static str {
        ["可安装", ["已停用", "已启用"][usize::from(self.2)]][usize::from(self.1)]
    }
}
pub(crate) fn marketplace(
    sc: Option<&str>,
    act: MarketAction<'_>,
    pv: bool,
    ctx: Context<'_>,
) -> Io {
    let run = || -> Res<Io> {
        let cx = Codex::open(sc)?;
        let valid = |m: &Mkt| match m.kind.as_str() {
            "git" => Ok(()),
            "local" | "path" if !matches!(act, MarketAction::Refresh(_)) => Ok(()),
            "local" | "path" => Err("Codex 只支持刷新 Git 市场。".into()),
            _ => Err("不属于可定点的 Codex 本地或 Git 市场。".into()),
        };
        let tgt = (false, cx.0.path.as_path(), cx.2.as_path(), &cx.3);
        let notes = "交给 Codex 管理市场登记。";
        marketplace::exec(tgt, act, pv, ctx, notes, || cx.raw_markets(), valid)
    };
    run().unwrap_or_else(|r| app::stop(&r))
}
impl Codex {
    fn open(selected: Option<&str>) -> Res<Self> {
        let fb = || dispatch::home().map_or_else(|_| PathBuf::new(), |h| h.path.join(".codex"));
        let env_h = || util::env_path("CODEX_HOME");
        let dir = selected
            .map(PathBuf::from)
            .or_else(env_h)
            .unwrap_or_else(fb);
        let home = Identity::directory(&dir)?;
        let prog = dispatch::executable("codex", &["shims"])?;
        let scratch = Workspace::open()?;
        let cwd = scratch.scratch_dir("codex-cwd")?;
        let mut env = environment(&cwd)?;
        env.insert("CODEX_HOME".into(), home.path.as_os_str().to_owned());
        Ok(Self(home, scratch, cwd, Launch::with_env(prog.path, env)))
    }
    fn query(&self, args: &[&str]) -> Res<Value> {
        dispatch::path_chain(&self.0.path, &self.0.path.join("config.toml"))?;
        let cmd: Vec<_> = args.iter().map(|s| (*s).to_owned()).collect();
        let mut proc = self.3.command(&self.2, &cmd);
        let err_s = |e| format!("查询启动失败 · {e}");
        let res = proc.stdin(Stdio::null()).output().map_err(err_s)?;
        let err = String::from_utf8_lossy(&res.stderr);
        let keep = |l: &&str| !l.trim().is_empty() && *l != PATH_ALIAS_NOTICE;
        let sig: Vec<_> = err.lines().filter(keep).collect();
        let clean = output::sanitize(&sig.join(" | "), false);
        let msg = format!("{} · {} · {clean}", args.join(" "), res.status);
        ok_or(res.status.success() && sig.is_empty(), &msg)?;
        let raw = String::from_utf8(res.stdout).map_err(|_| "Codex 查询未返回 UTF-8")?;
        util::parse_json_strict(&raw).map_err(|_| "Codex 查询未返回完整 JSON".into())
    }
    fn raw_markets(&self) -> Res<Vec<Mkt>> {
        let doc = self.query(&["plugin", "marketplace", "list", "--json"])?;
        let mut out = Vec::new();
        for r in jarr(&doc, "marketplaces").ok_or("Codex 市场清单待核验")? {
            let s = r.get("marketplaceSource");
            let name = jstr(r, "name").ok_or("Codex 市场缺少名称")?.into();
            let kind = s
                .and_then(|x| jstr(x, "sourceType"))
                .unwrap_or("原生默认")
                .into();
            let source = s.and_then(|x| jstr(x, "source")).map(str::to_owned);
            let root = jstr(r, "root").map(|v| canon_or(PathBuf::from(v)));
            out.push(Mkt {
                name,
                kind,
                source,
                root,
            });
        }
        Ok(out)
    }
    fn markets(&self) -> Res<Vec<(String, PathBuf)>> {
        let mut out = Vec::new();
        for m in self.raw_markets()? {
            let ok = dispatch::scalar(&m.name)
                && m.name != "remote-global"
                && matches!(m.kind.as_str(), "local" | "path");
            if let Some(root) = m.root.filter(|r| ok && r.is_dir()) {
                out.push((m.name, root));
            }
        }
        Ok(out)
    }
    fn plugins(&self, mname: &str) -> Res<Vec<Plugin>> {
        let args = [
            "plugin",
            "list",
            "--marketplace",
            mname,
            "--available",
            "--json",
        ];
        let doc = self.query(&args)?;
        let mut out = Vec::new();
        for key in ["installed", "available"] {
            for r in jarr(&doc, key).unwrap_or_default() {
                let id = jstr(r, "pluginId").ok_or("缺少 ID")?;
                let ok = valid_id(id)
                    && id.split_once('@').map(|(_, n)| n) == Some(mname)
                    && jstr(r, "marketplaceName") == Some(mname);
                ok_or(ok, "ID 或市场范围不一致")?;
                let is_l = |s: &&Value| jstr(s, "source") == Some("local");
                let src = r.get("source").filter(is_l).ok_or("非本地来源")?;
                let p = Path::new(jstr(src, "path").ok_or("源路径待核验")?);
                let source = p.canonicalize().map_err(|e| e.to_string())?;
                ok_or(source.is_dir(), "源目录缺失")?;
                let inst = jbool(r, "installed").ok_or("安装状态待核验")?;
                let en = jbool(r, "enabled").ok_or("启用状态待核验")?;
                let ver = jstr(r, "version").map(str::to_owned);
                let def = jstr(r, "installPolicy") == Some("INSTALLED_BY_DEFAULT");
                out.push(Plugin(id.into(), inst, en, ver, source, def));
            }
        }
        Ok(out)
    }
    fn by_id(&self, id: &str) -> Res<Row> {
        let (_, m) = id
            .split_once('@')
            .filter(|_| valid_id(id))
            .ok_or("请指定 NAME@MARKET")?;
        let ms: Vec<_> = self
            .markets()?
            .into_iter()
            .filter(|(n, _)| n == m)
            .collect();
        let [mkt] = ms.as_slice() else {
            return Err("市场未配置或不唯一".into());
        };
        let ps: Vec<_> = self
            .plugins(&mkt.0)?
            .into_iter()
            .filter(|r| r.0 == id)
            .collect();
        let [p] = ps.as_slice() else {
            return Err("插件在该市场缺失或不唯一".into());
        };
        Ok((mkt.clone(), p.clone()))
    }
    fn rows(&self, id: Option<&str>) -> Res<Vec<Row>> {
        if let Some(id) = id {
            return self.by_id(id).map(|r| vec![r]);
        }
        let mut out = Vec::new();
        for m in self.markets()? {
            for p in self.plugins(&m.0)? {
                out.push((m.clone(), p));
            }
        }
        Ok(out)
    }
}
#[cfg(test)]
pub(crate) fn local_checkouts(home: &Path) -> Vec<PathBuf> {
    let raw = util::read_regular_limited(&home.join("config.toml"), 1 << 20).ok();
    let cfg = raw.and_then(|s| toml::from_str::<toml::Value>(&s).ok());
    let has = |d: &Path| {
        d.join(".agents/plugins/marketplace.json").is_file()
            || d.join(".codex-plugin/marketplace.json").is_file()
    };
    let mut out = Vec::new();
    let tbl = cfg.as_ref().and_then(|c| c.get("marketplaces")?.as_table());
    for (_, val) in tbl.into_iter().flatten() {
        let src = val
            .get("source")
            .and_then(toml::Value::as_str)
            .map(PathBuf::from);
        if let Some(p) = src.filter(|p| p.is_absolute())
            && let Ok(d) = p.canonicalize()
            && has(&d)
        {
            out.push(d);
        }
    }
    out
}
fn facts((mn, mr): &(String, PathBuf), p: &Plugin, cx: &Codex) -> String {
    let leaf = p.0.split_once('@').map_or("", |(n, _)| n);
    let cache = cx.0.path.join("plugins/cache").join(mn).join(leaf);
    let (id, st, ver) = (&p.0, p.state(), p.3.as_deref().unwrap_or("待核验"));
    let (md, pd, cd) = (mr.display(), p.4.display(), cache.display());
    format!("{id} · {st} · 市场 {md} · 来源 {pd} · 版本 {ver} · 缓存 {cd}")
}
pub(crate) fn view(selector: &ObjectArgs, details: bool) -> Io {
    let inter = tty();
    let cx = match Codex::open(selector.scope.as_deref()) {
        Ok(c) => c,
        Err(r) if inter => {
            return picker::message("Codex 本地市场", &[r]).map(|()| ExitCode::FAILURE);
        }
        Err(r) => return app::stop(&format!("Codex 本地市场 · {r}")),
    };
    let cols = ["插件", "版本", "状态", "市场"];
    let cell = |((mn, _), p): &Row| {
        let ver = p.3.clone().unwrap_or_else(|| "—".into());
        vec![p.0.clone(), ver, p.state().into(), mn.clone()]
    };
    if inter {
        let mut had = false;
        let load = || match cx.rows(selector.id.as_deref()) {
            Ok(r) => {
                had |= !r.is_empty();
                Ok(r)
            }
            Err(r) => {
                picker::message("Codex 本地市场", &[r])?;
                had = true;
                Ok(Vec::new())
            }
        };
        let open = |((mn, _), p): &Row| {
            let ver = p.3.clone().unwrap_or_else(|| "—".into());
            let fs = [
                ("版本", ver),
                ("状态", p.state().into()),
                ("市场", mn.clone()),
                ("来源", disp(&p.4)),
            ];
            let notes = picker::field_notes(&fs);
            let act = if p.1 {
                ActionItem::new("移除").key('d').danger()
            } else {
                ActionItem::new("安装").key('i')
            };
            if picker::dock(&notes, &[act, ActionItem::new("返回")], &p.0)? == Some(0) {
                let sel = ObjectArgs::of(MANAGER, &p.0, &disp(&cx.0.path));
                let ok = mutate(&sel, p.1, false)? == ExitCode::SUCCESS;
                operation::return_if_needed(ok)?;
                return Ok(picker::Flow::Reload);
            }
            Ok(picker::Flow::Stay)
        };
        picker::browse_table("Codex 插件", &cols, false, load, cell, open)?;
        if !had {
            picker::message("Codex 本地市场", &["没有匹配的本地插件。".into()])?;
            return Ok(ExitCode::from(u8::from(details)));
        }
        return Ok(ExitCode::SUCCESS);
    }
    let rows = match cx.rows(selector.id.as_deref()) {
        Ok(r) => r,
        Err(r) => return app::stop(&format!("Codex 本地市场 · {r}")),
    };
    if !details {
        let cells: Vec<_> = rows.iter().map(cell).collect();
        if cli::output_format().emit(&cols, &cells)? {
            return Ok(ExitCode::SUCCESS);
        }
    }
    dispatch::print(&format!("Codex 插件 · {}", cx.0.path.display()))?;
    rows.iter()
        .try_for_each(|(m, p)| dispatch::print(&facts(m, p, &cx)))?;
    if details && rows.len() != 1 {
        app::stop("请指定唯一的 --id NAME@MARKET。")
    } else {
        Ok(ExitCode::SUCCESS)
    }
}
pub(crate) fn mutate(sel: &ObjectArgs, remove: bool, pv: bool) -> Io {
    let run = || -> Res<Io> {
        let (Some(id), Some(scope)) = (&sel.id, &sel.scope) else {
            return Err("请指定 NAME@MARKET 与绝对 --scope。".into());
        };
        let cx = Codex::open(Some(scope))?;
        let (mkt, before) = cx.by_id(id)?;
        ok_or(before.1 == remove, "所选插件状态与动作不匹配。")?;
        let leaf = id.split_once('@').ok_or("缺少市场")?.0;
        let cache = format!("plugins/cache/{}/{leaf}", mkt.0);
        let check_paths = || {
            dispatch::path_chain(&cx.0.path, &cx.0.path.join("config.toml"))?;
            dispatch::path_chain(&cx.0.path, &cx.0.path.join(&cache)).map(|_| ())
        };
        check_paths()?;
        let key = ObjectKey::new(MANAGER, id, scope);
        let verb = ["add", "remove"][usize::from(remove)];
        let args = ["plugin", verb, id].map(str::to_owned);
        let imp = format!("{} · 影响本地配置与插件缓存。", facts(&mkt, &before, &cx));
        let act = ["安装插件", "移除插件"][usize::from(remove)];
        let head = (act, &key, imp.as_str());
        let op = Operation::new(head, (&cx.3, &cx.2, &args), (false, &["CODEX_HOME"]));
        let read = || {
            let (now, obs) = cx.by_id(id)?;
            ok_or(mkt == now && obs.4 == before.4, "原市场或来源已失效")?;
            Ok((obs.1 != before.1, facts(&now, &obs, &cx)))
        };
        let check = || {
            check_paths()?;
            let same = cx.by_id(id)? == (mkt.clone(), before.clone());
            ok_or(same, "原市场或插件记录已变化")
        };
        Ok(op.exec(pv, check, read))
    };
    run().unwrap_or_else(|r| app::stop(&r))
}
pub(crate) fn corresponds(plugin: &Plugin, source: &Path, member: &str) -> bool {
    let Ok(cfg) = util::read_json(&plugin.4.join(".codex-plugin/plugin.json"), 1 << 20) else {
        return false;
    };
    let can = jstr(&cfg, "skills").and_then(|d| plugin.4.join(d).canonicalize().ok());
    let Some(root) = can.filter(|r| r.starts_with(&plugin.4) && r.starts_with(source)) else {
        return false;
    };
    let strip = |p: PathBuf| {
        if p.file_name().is_some_and(|n| n == "SKILL.md") {
            p.parent().unwrap_or(&p).into()
        } else {
            p
        }
    };
    let direct = strip(source.join(member));
    let sel = if direct.is_dir() {
        direct
    } else {
        strip(source.join("skills").join(member))
    };
    let Some(dest) = sel
        .file_name()
        .and_then(|n| root.join(n).canonicalize().ok())
    else {
        return false;
    };
    dest.starts_with(&root)
        && dest.join("SKILL.md").is_file()
        && sel.canonicalize().is_ok_and(|s| s == dest)
}
pub(crate) fn hint(source: &Path, members: &[&str]) -> io::Result<()> {
    let has = source.join(".codex-plugin").is_dir()
        || source.join(".agents/plugins/marketplace.json").is_file();
    if !has {
        return Ok(());
    }
    let (Ok(cx), mut shown) = (Codex::open(None), BTreeSet::new()) else {
        return Ok(());
    };
    let Ok(ms) = cx.markets() else {
        return Ok(());
    };
    let plugins: Vec<_> = ms
        .iter()
        .flat_map(|(n, _)| cx.plugins(n).unwrap_or_default())
        .collect();
    for m in members {
        let hits: Vec<_> = plugins
            .iter()
            .filter(|p| corresponds(p, source, m))
            .collect();
        let [p] = hits.as_slice() else { continue };
        if p.5 && !p.1 && shown.insert(p.0.clone()) {
            let (home, id) = (util::quote(&disp(&cx.0.path)), util::quote(&p.0));
            let prog = util::quote(&disp(&cx.3.program));
            let mo =
                format!("mo agent plugin install --manager codex-plugin --id {id} --scope {home}");
            let nat = format!("CODEX_HOME={home} {prog} plugin add {id}");
            operation::suggestion("下一步 · 安装对应插件", None, &mo, &nat, || {
                dispatch::print(&format!("下一步 · {mo}"))?;
                dispatch::print(&format!("原生命令 · {nat}"))
            })?;
        }
    }
    Ok(())
}
