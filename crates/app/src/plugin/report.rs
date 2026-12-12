//! Official `~/.claude` single-profile plugin detail and evidence report.

use super::Context;
use super::claude::{
    DEFAULT_NAME, Market, Plugin, Target, check_paths, label, layer_cwd, project_root,
    read_installed, read_markets, select_market, select_plugin, settings_path, valid_id,
    valid_layer,
};
use crate::dispatch::{self, Identity};
use crate::i18n::{t, tf, tf1};
use crate::util::{canon_or, disp, jbool, jstr, need};
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;
use std::{fs, io};

type OptB = Option<bool>;
type Facts = (
    Result<Option<Value>, String>,
    Result<Option<Market>, String>,
);
struct DetailRow(String, OptB, OptB, String, String, Vec<String>);

fn plugin_facts(dir: &Path, ctx: Context<'_>, lay: &str, id: &str) -> Facts {
    let prep = || -> Result<_, String> {
        let (cwd, dir_id) = (layer_cwd(lay, ctx)?, Identity::directory(dir)?);
        check_paths(&dir_id.path, &cwd.path, lay)?;
        Ok((cwd, dir_id))
    };
    let (cwd, dir_id) = match prep() {
        Ok(v) => v,
        Err(e) => return (Err(e.clone()), Err(e)),
    };
    let mname = id.split_once('@').map_or("", |(_, m)| m);
    let (fp, fm) = (
        read_installed(&dir_id.path).transpose(),
        read_markets(&dir_id.path).transpose(),
    );
    if let (Some(pr), Some(mr)) = (&fp, &fm) {
        let p = pr
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|rs| select_plugin(rs, &cwd.path, lay, id).map_err(|(_, e)| e));
        let m = mr
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|rs| select_market(rs, mname).map_err(|(_, e)| e));
        return (p, m);
    }
    match Target::open(&dir_id.path, cwd, true) {
        Ok(t) => (
            t.selected(lay, id).map_err(|(_, e)| e),
            t.market(mname).map_err(|(_, e)| e),
        ),
        Err((_, e)) => (Err(e.clone()), Err(e)),
    }
}

pub(crate) struct PluginReport(DetailRow);
impl PluginReport {
    pub(crate) fn status_rows(&self) -> Vec<Vec<String>> {
        let r = &self.0;
        vec![vec![DEFAULT_NAME.into(), yn(r.1).into(), yn(r.2).into()]]
    }
    pub(crate) fn evidence(&self) -> Vec<String> {
        let r = &self.0;
        let mut out = vec![
            String::new(),
            r.0.clone(),
            tf1("claude_drift.evidence.settings_file", "path", &r.3),
            tf1("claude_drift.evidence.market_location", "path", &r.4),
        ];
        out.extend(r.5.iter().cloned());
        out
    }
}
fn yn(v: Option<bool>) -> &'static str {
    match v {
        None => t("claude_drift.unverified"),
        Some(false) => t("claude_drift.no"),
        Some(true) => t("claude_drift.yes"),
    }
}
pub(crate) fn print_detail(dir: &Path, layer: &str, id: &str, ctx: Context<'_>) -> io::Result<()> {
    let r = detail_report(dir, layer, id, ctx).0;
    if crate::cli::output_format() == crate::terminal::operation::OutputFormat::Json {
        let doc = serde_json::json!({
            "host": "claude", "label": r.0, "layer": layer, "id": id,
            "installed": r.1, "enabled": r.2, "settings": r.3, "market": r.4, "evidence": r.5,
        });
        return crate::terminal::operation::emit_json(&doc);
    }
    let vars = [
        ("label", r.0.as_str()),
        ("layer", layer),
        ("id", id),
        ("installed", yn(r.1)),
        ("enabled", yn(r.2)),
        ("settings", &r.3),
        ("market", &r.4),
    ];
    dispatch::print(&tf("claude_drift.plugin_line", &vars))?;
    r.5.iter().try_for_each(|ev| dispatch::print(ev))
}
pub(crate) fn detail_report(dir: &Path, lay: &str, id: &str, ctx: Context<'_>) -> PluginReport {
    let prj = project_root(ctx).ok();
    let (plug, mkt) = plugin_facts(dir, ctx, lay, id);
    let mp = detail_market_path(&mkt, dir);
    let sf_p = match lay {
        "user" => Some(settings_path(dir)),
        "project" => prj.as_ref().map(|p| p.join(".claude/settings.json")),
        _ => prj.as_ref().map(|p| p.join(".claude/settings.local.json")),
    };
    let enabled = sf_p.as_ref().and_then(
        |f| match crate::skill::invocation::read_claude_settings(f) {
            Ok(None) => Some(false),
            Ok(Some(v)) => v
                .as_object()?
                .get("enabledPlugins")
                .map_or(Some(false), |x| {
                    x.as_object()?.get(id).map_or(Some(false), Value::as_bool)
                }),
            Err(_) => None,
        },
    );
    let mut ev = Vec::new();
    if let Err(err) = &plug {
        ev.push(tf1("claude_drift.plugin_readback_unverified", "err", err));
    }
    let lbl = label(dir);
    if let Ok(Some(val)) = &plug {
        let unk = t("claude_drift.unverified");
        let (ver, loc) = (
            val["version"].as_str().unwrap_or(unk),
            val["installPath"].as_str().unwrap_or(unk),
        );
        ev.push(tf(
            "claude_drift.installed_record",
            &[("version", ver), ("loc", loc)],
        ));
        let (inst, cdir) = (Path::new(loc), canon_or(dir.to_path_buf()));
        let ok = inst.starts_with(cdir.join("plugins"))
            && dispatch::path_chain(&cdir, inst).is_ok()
            && Identity::directory(inst).is_ok();
        if !ok {
            ev.push(t("claude_drift.member_location_unverified").into());
        } else if Identity::directory(&inst.join("skills")).is_ok() {
            let host = id.split_once('@').map_or("", |(h, _)| h);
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
                    let sk_d = disp(&sk);
                    let vs = [
                        ("label", lbl.as_str()),
                        ("layer", lay),
                        ("host", host),
                        ("member", &mem),
                        ("path", &sk_d),
                    ];
                    ev.push(tf("claude_drift.plugin_skill_line", &vs));
                }
            }
        }
    }
    let sf = sf_p
        .as_deref()
        .map_or_else(|| t("claude_drift.unverified").into(), disp);
    let ins = plug.as_ref().ok().map(Option::is_some);
    PluginReport(DetailRow(lbl, ins, enabled, sf, mp, ev))
}
fn detail_market_path(mkt: &Result<Option<Market>, String>, owner: &Path) -> String {
    let row = match mkt {
        Ok(Some(rec)) => rec,
        Ok(None) => return t("claude_drift.market.no_record").into(),
        Err(why) => return format!("{} · {why}", t("claude_drift.unverified")),
    };
    let (Some(reg), Some(act)) = (&row.registered, &row.actual) else {
        return t("claude_drift.market.checkout_unverified").into();
    };
    let od = canon_or(owner.to_path_buf());
    let st = [
        t("claude_drift.market.external"),
        t("claude_drift.market.own_status"),
    ][usize::from(act.starts_with(od.join("plugins/marketplaces")))];
    format!("{} → {} · {st}", reg.display(), act.display())
}
#[cfg(test)]
pub(crate) fn parse_plugins(raw: &str) -> Result<Vec<Plugin>, String> {
    let err = || t("claude_plugin.err.plugins_not_json_array").to_owned();
    let val = crate::util::parse_json_strict(raw).map_err(|_| err())?;
    let (rows, _, warns) = parse_lenient(val.as_array().ok_or_else(err)?, None);
    if let Some(e) = warns.into_iter().next() {
        return Err(e);
    }
    Ok(rows)
}
pub(super) fn parse_lenient(
    items: &[Value],
    filter: Option<(&str, &Path)>,
) -> (Vec<Plugin>, BTreeSet<String>, Vec<String>) {
    let (mut out, mut bad, mut warns) = (Vec::new(), BTreeSet::new(), Vec::new());
    for i in items {
        let sc = jstr(i, "scope");
        if let Some((l, cwd)) = filter
            && sc.is_some_and(valid_layer)
            && (sc != Some(l)
                || (l != "user" && jstr(i, "projectPath").map(Path::new) != Some(cwd)))
        {
            continue;
        }
        let one = (|| -> Result<Option<Plugin>, String> {
            let id = need(
                jstr(i, "id").filter(|x| valid_id(x)),
                "claude_plugin.err.missing_full_id",
            )?;
            let sc = need(
                sc.filter(|s| valid_layer(s)),
                "claude_plugin.err.missing_scope",
            )?;
            let en = need(jbool(i, "enabled"), "claude_plugin.err.missing_enabled")?;
            Ok((!id.ends_with("@builtin")).then(|| Plugin::new(id.into(), sc, en, false)))
        })();
        match one {
            Ok(Some(p)) => out.push(p),
            Ok(None) => {}
            Err(e) => {
                if let Some(id) = jstr(i, "id") {
                    bad.insert(id.to_owned());
                    warns.push(format!("{id} · {e}"));
                } else {
                    warns.push(e);
                }
            }
        }
    }
    (out, bad, warns)
}
