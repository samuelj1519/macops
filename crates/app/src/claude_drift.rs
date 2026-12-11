//! Local fact comparison and drift checks across Claude profiles (read-only; does not follow skill symlink targets).

use crate::claude_plugin::{self, Context, Market};
use crate::claude_ranges::{DEFAULT_PROFILE_NAME, Range, Ranges};
use crate::dispatch::{self, Identity};
use crate::i18n::{t, tf};
use crate::util::{self, canon_or, disp};
use serde_json::Value;
use std::{fs, io, path::Path};

const MANAGED: &str = "/Library/Application Support/ClaudeCode/managed-settings.json";

fn unverified() -> &'static str {
    t("claude_drift.unverified")
}
fn yn(v: Option<bool>) -> &'static str {
    match v {
        None => unverified(),
        Some(false) => t("claude_drift.no"),
        Some(true) => t("claude_drift.yes"),
    }
}
fn read_settings(path: &Path) -> Result<Option<Value>, String> {
    if let Some(par) = path.parent()
        && par.symlink_metadata().is_ok_and(|m| !m.is_dir())
    {
        return Err(tf(
            "claude_drift.err.unverified_path",
            &[("path", &par.display().to_string())],
        ));
    }
    match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
        Ok(m) if !m.is_file() => Err(tf(
            "claude_drift.err.unverified_path",
            &[("path", &path.display().to_string())],
        )),
        Ok(_) => {
            let val = util::read_json(path, 1 << 20)?;
            if val.is_object() {
                Ok(Some(val))
            } else {
                Err(t("claude_drift.err.invalid_settings").into())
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
        let dp = path.display().to_string();
        let data = match read_settings(path) {
            Ok(Some(v)) => v,
            Ok(None) => continue,
            Err(why) => {
                ev.push(format!("{dp} · {} · {why}", unverified()));
                unk = true;
                continue;
            }
        };
        let Some(obj) = data.get("skillOverrides") else {
            continue;
        };
        let Some(fields) = obj.as_object() else {
            unk = true;
            ev.push(tf("claude_drift.override_raw_unverified", &[("path", &dp)]));
            continue;
        };
        let Some(raw) = fields.get(name) else {
            continue;
        };
        let val = raw.as_str().or_else(|| raw["mode"].as_str());
        let unk_lbl = unverified();
        ev.push(format!("{dp} · {name} = {}", val.unwrap_or(unk_lbl)));
        let valid = |v: &&str| matches!(*v, "on" | "name-only" | "user-invocable-only" | "off");
        if let Some(f) = val.filter(valid) {
            mode = Some(f.to_owned());
        } else {
            unk = true;
        }
    }
    let raw = if ev.is_empty() {
        t("claude_drift.not_configured").into()
    } else {
        ev.join(" / ")
    };
    (mode, raw, unk)
}
pub(crate) fn ordinary(name: &str, caller: Option<&str>, project: Option<&str>) -> Vec<String> {
    if !dispatch::scalar(name) {
        return vec![t("claude_drift.skill_id_unverified").into()];
    }
    let root = claude_plugin::project_root((caller, project)).ok();
    let (mut modes, mut out) = (Vec::new(), Vec::new());
    let is_lnk = |p: &Path| p.symlink_metadata().is_ok_and(|m| m.is_symlink());
    let lnk = |p: &Path| {
        let to = p
            .read_link()
            .ok()
            .map_or_else(|| unverified().into(), |d| disp(&d));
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
        let eff = if unk {
            unverified()
        } else {
            mode.as_deref().unwrap_or("on")
        };
        let loc = if places.is_empty() {
            t("claude_drift.no_local_record").into()
        } else {
            places.join(" / ")
        };
        let dir = range.dir.display().to_string();
        let line = tf(
            "claude_drift.skill_line",
            &[
                ("name", &range.name),
                ("dir", &dir),
                ("loc", &loc),
                ("raw", &raw),
                ("eff", eff),
            ],
        );
        out.push(line);
        modes.push((range.label(), (!unk).then(|| mode.unwrap_or_default())));
    }
    out.extend(diff_pairs("skillOverrides", &modes));
    if !modes.is_empty() {
        out.push(t("claude_drift.native_skills_hint").into());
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
                tf("claude_drift.evidence.settings_file", &[("path", &r.5)]),
                tf("claude_drift.evidence.market_location", &[("path", &r.6)]),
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
        let line = tf(
            "claude_drift.plugin_line",
            &[
                ("label", &r.0),
                ("layer", layer),
                ("id", id),
                ("installed", yn(r.2)),
                ("enabled", yn(r.3)),
                ("settings", &r.5),
                ("market", &r.6),
            ],
        );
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
    let mut notes = diff_pairs(
        t("claude_drift.field.installed"),
        &pair(|r| r.2.map(|b| yn(Some(b)).into())),
    );
    let en = pair(|r| r.3.map(|b| yn(Some(b)).into()));
    notes.extend(diff_pairs(t("claude_drift.field.enabled"), &en));
    notes.extend(diff_pairs(
        t("claude_drift.field.market_owner"),
        &pair(|r| r.4.clone()),
    ));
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
        ev.push(tf(
            "claude_drift.plugin_readback_unverified",
            &[("err", err)],
        ));
    }
    if let Ok(Some(val)) = &plug {
        let unk_lbl = unverified();
        let (ver, loc) = (
            val["version"].as_str().unwrap_or(unk_lbl),
            val["installPath"].as_str().unwrap_or(unk_lbl),
        );
        ev.push(tf(
            "claude_drift.installed_record",
            &[("version", ver), ("loc", loc)],
        ));
        let (inst, dir) = (Path::new(loc), canon_or(r.dir.clone()));
        let ok = inst.starts_with(dir.join("plugins"))
            && dispatch::path_chain(&dir, inst).is_ok()
            && Identity::directory(inst).is_ok();
        if !ok {
            ev.push(t("claude_drift.member_location_unverified").into());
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
                    let sk_disp = sk.display().to_string();
                    ev.push(tf(
                        "claude_drift.plugin_skill_line",
                        &[
                            ("label", &lbl),
                            ("layer", lay),
                            ("host", host),
                            ("member", &mem),
                            ("path", &sk_disp),
                        ],
                    ));
                }
            }
        }
    }
    let (sf, ins) = (
        sf_p.as_deref().map_or_else(|| unverified().into(), disp),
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
        Ok(None) => return (t("claude_drift.market.no_record").into(), None),
        Err(why) => return (format!("{} · {why}", unverified()), None),
    };
    let (Some(reg), Some(act)) = (&row.registered, &row.actual) else {
        return (t("claude_drift.market.checkout_unverified").into(), None);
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
        (
            tf("claude_drift.market.points_other", &[("label", lbl)]),
            tf("claude_drift.market.misdirected", &[("label", lbl)]),
        )
    } else if act.starts_with(od.join("plugins/marketplaces")) {
        (
            t("claude_drift.market.own_status").into(),
            t("claude_drift.market.own_flag").into(),
        )
    } else {
        (t("claude_drift.market.external").into(), disp(act))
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
            out.extend(dif.map(|(rn, _)| {
                tf(
                    "claude_drift.drift_pair",
                    &[("field", field), ("left", ln), ("right", rn)],
                )
            }));
        }
    }
    out
}
