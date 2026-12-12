//! Official `~/.claude` single-profile plugin detail and evidence report.

use super::Context;
use super::claude::{DEFAULT_NAME, Market, label, plugin_facts, project_root, settings_path};
use crate::dispatch::{self, Identity};
use crate::i18n::{t, tf};
use crate::util::{canon_or, disp};
use serde_json::Value;
use std::path::Path;
use std::{fs, io};

type OptB = Option<bool>;
struct DetailRow(String, OptB, OptB, String, String, Vec<String>);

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
            tf("claude_drift.evidence.settings_file", &[("path", &r.3)]),
            tf("claude_drift.evidence.market_location", &[("path", &r.4)]),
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
        return crate::terminal::operation::emit_json(&serde_json::json!({
            "host": "claude",
            "label": r.0,
            "layer": layer,
            "id": id,
            "installed": r.1,
            "enabled": r.2,
            "settings": r.3,
            "market": r.4,
            "evidence": r.5,
        }));
    }
    let line = tf(
        "claude_drift.plugin_line",
        &[
            ("label", &r.0),
            ("layer", layer),
            ("id", id),
            ("installed", yn(r.1)),
            ("enabled", yn(r.2)),
            ("settings", &r.3),
            ("market", &r.4),
        ],
    );
    dispatch::print(&line)?;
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
        |file| match crate::skill::invocation::read_claude_settings(file) {
            Ok(None) => Some(false),
            Ok(Some(v)) => {
                let map = |o: &Value| {
                    o.as_object()
                        .and_then(|m| m.get(id).map_or(Some(false), Value::as_bool))
                };
                v.get("enabledPlugins").map_or(Some(false), map)
            }
            Err(_) => None,
        },
    );
    let mut ev = Vec::new();
    if let Err(err) = &plug {
        ev.push(tf(
            "claude_drift.plugin_readback_unverified",
            &[("err", err)],
        ));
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
        sf_p.as_deref()
            .map_or_else(|| t("claude_drift.unverified").into(), disp),
        plug.as_ref().ok().map(Option::is_some),
    );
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
    let st = if act.starts_with(od.join("plugins/marketplaces")) {
        t("claude_drift.market.own_status")
    } else {
        t("claude_drift.market.external")
    };
    format!("{} → {} · {st}", reg.display(), act.display())
}
