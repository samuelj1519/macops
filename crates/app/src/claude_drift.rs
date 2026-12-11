//! Claude 多配置范围的本地事实对照与漂移检查（只读，不跟随技能链接目标）。

use crate::claude_plugin::{self, Context, Market};
use crate::claude_ranges::{DEFAULT_PROFILE_NAME, Range, Ranges};
use crate::dispatch::{self, Identity};
use crate::util::{self, canon_or, disp};
use serde_json::Value;
use std::{fs, io, path::Path};

const UNK: &str = "待核验";
const MANAGED: &str = "/Library/Application Support/ClaudeCode/managed-settings.json";

fn yn(v: Option<bool>) -> &'static str {
    v.map_or(UNK, |b| ["否", "是"][usize::from(b)])
}
fn read_settings(path: &Path) -> Result<Option<Value>, String> {
    if let Some(par) = path.parent()
        && par.symlink_metadata().is_ok_and(|m| !m.is_dir())
    {
        return Err(format!("无法核实路径 · {}", par.display()));
    }
    match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
        Ok(m) if !m.is_file() => Err(format!("无法核实路径 · {}", path.display())),
        Ok(_) => {
            let val = util::read_json(path, 1 << 20)?;
            if val.is_object() {
                Ok(Some(val))
            } else {
                Err("不是完整的设置对象".into())
            }
        }
    }
}
pub(crate) fn overrides(
    range: &Range,
    proj: Option<&Path>,
    name: &str,
) -> (Option<String>, String, bool) {
    let mut paths = vec![range.settings_path()];
    if let Some(r) = proj {
        paths.extend([
            r.join(".claude/settings.json"),
            r.join(".claude/settings.local.json"),
        ]);
    }
    paths.push(MANAGED.into());
    let (mut mode, mut ev, mut unk) = (None, Vec::new(), false);
    for path in &paths {
        let dp = path.display();
        let data = match read_settings(path) {
            Ok(Some(v)) => v,
            Ok(None) => continue,
            Err(why) => {
                ev.push(format!("{dp} · {UNK} · {why}"));
                unk = true;
                continue;
            }
        };
        let Some(obj) = data.get("skillOverrides") else {
            continue;
        };
        let Some(fields) = obj.as_object() else {
            unk = true;
            ev.push(format!("{dp} · 原值待核验"));
            continue;
        };
        let Some(raw) = fields.get(name) else {
            continue;
        };
        let val = raw.as_str().or_else(|| raw["mode"].as_str());
        ev.push(format!("{dp} · {name} = {}", val.unwrap_or(UNK)));
        let valid = |v: &&str| matches!(*v, "on" | "name-only" | "user-invocable-only" | "off");
        if let Some(f) = val.filter(valid) {
            mode = Some(f.to_owned());
        } else {
            unk = true;
        }
    }
    let raw = if ev.is_empty() {
        "未配置".into()
    } else {
        ev.join(" / ")
    };
    (mode, raw, unk)
}
pub(crate) fn ordinary(name: &str, caller: Option<&str>, project: Option<&str>) -> Vec<String> {
    if !dispatch::scalar(name) {
        return vec!["Claude 技能标识待核验".into()];
    }
    let root = claude_plugin::project_root((caller, project)).ok();
    let (mut modes, mut out) = (Vec::new(), Vec::new());
    let is_lnk = |p: &Path| p.symlink_metadata().is_ok_and(|m| m.is_symlink());
    let lnk = |p: &Path| {
        let to = p.read_link().ok().map_or_else(|| UNK.into(), |d| disp(&d));
        format!("{} → {to}", p.display())
    };
    for range in Ranges::discover().rows {
        let mut places = Vec::new();
        let ps = [
            Some(range.dir.join("skills").join(name)),
            root.as_ref().map(|d| d.join(".claude/skills").join(name)),
        ];
        for p in ps.into_iter().flatten() {
            let Some(par) = p.parent() else { continue };
            if is_lnk(par) {
                places.push(lnk(par));
            } else if is_lnk(&p) {
                places.push(lnk(&p));
            } else if p
                .join("SKILL.md")
                .symlink_metadata()
                .is_ok_and(|m| m.is_file())
            {
                places.push(disp(&p));
            }
        }
        let (mode, raw, unk) = overrides(&range, root.as_deref(), name);
        let eff = [mode.as_deref().unwrap_or("on"), UNK][usize::from(unk)];
        let loc = if places.is_empty() {
            "本地位置无记录".into()
        } else {
            places.join(" / ")
        };
        let (nm, dir) = (&range.name, range.dir.display());
        let line = format!(
            "Claude 技能 · {nm} · {dir} · {loc} · skillOverrides 原值 {raw} · 有效调用方式 {eff}"
        );
        out.push(line);
        modes.push((range.label(), (!unk).then(|| mode.unwrap_or_default())));
    }
    out.extend(diff_pairs("skillOverrides", &modes));
    if !modes.is_empty() {
        out.push("Claude 原生入口 /skills · 可写入项目 local 层，其他层在此只读。".into());
    }
    out
}
type OptB = Option<bool>;
struct Row(
    String,
    String,
    OptB,
    OptB,
    Option<String>,
    String,
    String,
    Vec<String>,
);
pub(crate) struct PluginReport(Vec<Row>, Vec<String>);
impl PluginReport {
    pub(crate) fn status_rows(&self) -> Vec<Vec<String>> {
        let one = |r: &Row| vec![r.1.clone(), yn(r.2).into(), yn(r.3).into()];
        self.0.iter().map(one).collect()
    }
    pub(crate) fn evidence(&self) -> Vec<String> {
        let mut out = self.1.clone();
        for r in &self.0 {
            let fs = [
                String::new(),
                r.0.clone(),
                format!("设置文件　{}", r.5),
                format!("市场落点　{}", r.6),
            ];
            out.extend(fs);
            out.extend(r.7.iter().cloned());
        }
        out
    }
}
pub(crate) fn plugin(selected: &Range, layer: &str, id: &str, ctx: Context<'_>) -> io::Result<()> {
    let rep = plugin_report(selected, layer, id, ctx);
    for r in rep.0 {
        let (ins, en, lbl, sf, mp) = (yn(r.2), yn(r.3), &r.0, &r.5, &r.6);
        let line =
            format!("{lbl} · {layer} · {id} · 安装 {ins} · 启用声明 {en} · 出处 {sf} · 市场 {mp}");
        dispatch::print(&line)?;
        r.7.iter().try_for_each(|ev| dispatch::print(ev))?;
    }
    rep.1.iter().try_for_each(|n| dispatch::print(n))
}
pub(crate) fn plugin_report(sel: &Range, lay: &str, id: &str, ctx: Context<'_>) -> PluginReport {
    let mut ranges = Ranges::discover().rows;
    if !ranges.iter().any(|r| r.dir == sel.dir) {
        ranges.push(sel.clone());
    }
    let proj = claude_plugin::project_root(ctx).ok();
    let one = |r: &Range| row(r, &ranges, lay, id, ctx, proj.as_deref());
    let rows: Vec<_> = ranges.iter().map(one).collect();
    let pair = |f: fn(&Row) -> Option<String>| {
        rows.iter().map(|r| (r.0.clone(), f(r))).collect::<Vec<_>>()
    };
    let mut notes = diff_pairs("安装", &pair(|r| r.2.map(|b| yn(Some(b)).into())));
    let en = pair(|r| r.3.map(|b| yn(Some(b)).into()));
    notes.extend(diff_pairs("启用", &en));
    notes.extend(diff_pairs("市场落点归属", &pair(|r| r.4.clone())));
    PluginReport(rows, notes)
}
fn row(r: &Range, all: &[Range], lay: &str, id: &str, ctx: Context<'_>, prj: Option<&Path>) -> Row {
    let (plug, mkt) = claude_plugin::plugin_facts(r, ctx, lay, id);
    let (mp, market) = market_path(&mkt, all, r);
    let sf_p = match lay {
        "user" => Some(r.settings_path()),
        "project" => prj.map(|p| p.join(".claude/settings.json")),
        _ => prj.map(|p| p.join(".claude/settings.local.json")),
    };
    let enabled = sf_p.as_ref().and_then(|file| match read_settings(file) {
        Ok(None) => Some(false),
        Ok(Some(v)) => {
            let map = |o: &Value| {
                o.as_object()
                    .and_then(|m| m.get(id).map_or(Some(false), Value::as_bool))
            };
            v.get("enabledPlugins").map_or(Some(false), map)
        }
        Err(_) => None,
    });
    let mut ev = Vec::new();
    if let Err(err) = &plug {
        ev.push(format!("插件读回待核验 · {err}"));
    }
    if let Ok(Some(val)) = &plug {
        let (ver, loc) = (
            val["version"].as_str().unwrap_or(UNK),
            val["installPath"].as_str().unwrap_or(UNK),
        );
        ev.push(format!("已装记录 · 版本 {ver} · {loc}"));
        let (inst, dir) = (Path::new(loc), canon_or(r.dir.clone()));
        let ok = inst.starts_with(dir.join("plugins"))
            && dispatch::path_chain(&dir, inst).is_ok()
            && Identity::directory(inst).is_ok();
        if !ok {
            ev.push("插件成员位置待核验".into());
        } else if Identity::directory(&inst.join("skills")).is_ok() {
            let host = id.split_once('@').map_or("", |(h, _)| h);
            let lbl = r.label();
            for e in fs::read_dir(inst.join("skills"))
                .into_iter()
                .flatten()
                .flatten()
            {
                let sk = e.path().join("SKILL.md");
                if sk.symlink_metadata().is_ok_and(|m| m.is_file())
                    && Identity::at(&sk).is_ok()
                    && let Ok(mem) = e.file_name().into_string()
                {
                    ev.push(format!(
                        "插件技能 · {lbl} · {lay} · {host}:{mem} · {}",
                        sk.display()
                    ));
                }
            }
        }
    }
    let (sf, ins) = (
        sf_p.as_deref().map_or_else(|| UNK.into(), disp),
        plug.as_ref().ok().map(Option::is_some),
    );
    Row(r.label(), r.name.clone(), ins, enabled, market, sf, mp, ev)
}
fn market_path(
    mkt: &Result<Option<Market>, String>,
    all: &[Range],
    owner: &Range,
) -> (String, Option<String>) {
    let row = match mkt {
        Ok(Some(rec)) => rec,
        Ok(None) => return ("没有可核实的市场登记 · 待核验".into(), None),
        Err(why) => return (format!("{UNK} · {why}"), None),
    };
    let (Some(reg), Some(act)) = (&row.registered, &row.actual) else {
        return ("本地 checkout 待核验".into(), None);
    };
    let od = canon_or(owner.dir.clone());
    let mk = |r: &Range| {
        let dir = canon_or(r.dir.clone());
        (dir != od).then(|| (r.label(), dir))
    };
    let mut others: Vec<_> = all.iter().filter_map(mk).collect();
    if let Ok(home) = util::home_dir() {
        let def = home.join(".claude");
        if def != od && !others.iter().any(|(_, d)| *d == def) {
            others.push((format!("{DEFAULT_PROFILE_NAME} · {}", def.display()), def));
        }
    }
    let hit = others
        .iter()
        .find(|(_, d)| act.starts_with(d.join("plugins/marketplaces")));
    let (st, fl) = if let Some((lbl, _)) = hit {
        (format!("指向另一套 {lbl}"), format!("错向 {lbl}"))
    } else if act.starts_with(od.join("plugins/marketplaces")) {
        ("本套市场".into(), "本套".into())
    } else {
        ("外部自定义路径".into(), disp(act))
    };
    (
        format!("{} → {} · {st}", reg.display(), act.display()),
        Some(fl),
    )
}
pub(crate) fn diff_pairs(field: &str, rows: &[(String, Option<String>)]) -> Vec<String> {
    let mut out = Vec::new();
    for (i, (ln, la)) in rows.iter().enumerate() {
        if let Some(left) = la {
            let dif = rows[i + 1..]
                .iter()
                .filter(|(_, rb)| rb.as_ref().is_some_and(|r| left != r));
            out.extend(dif.map(|(rn, _)| format!("漂移 · {field} · {ln} / {rn}")));
        }
    }
    out
}
