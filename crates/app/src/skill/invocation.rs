//! Read-only host skill invocation status, config paths, and official Claude skillOverrides inspection.

use super::Skill;
use super::vercel::read_frontmatter;
use crate::plugin::claude::{self as claude_plugin, DEFAULT_NAME};
use crate::{dispatch, i18n, terminal::presentation, util};
use serde_json::Value as Json;
use std::path::{Path, PathBuf};
use std::{collections::BTreeMap, env, io};
use toml::Value as Toml;

const CLAUDE_MANAGED: &str = "/Library/Application Support/ClaudeCode/managed-settings.json";
type Fm = Result<BTreeMap<String, String>, String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SkillAgent {
    Codex,
    Grok,
    Agy,
    Kimi,
    Mimo,
    Zcode,
}
use SkillAgent as A;
impl SkillAgent {
    pub(crate) const ALL: [Self; 6] = [A::Codex, A::Grok, A::Agy, A::Kimi, A::Mimo, A::Zcode];
    pub(crate) fn label(self) -> &'static str {
        ["Codex", "Grok", "agy", "Kimi", "MiMo", "ZCode"][self as usize]
    }
    fn roots(self, home: &Path) -> Result<(PathBuf, Option<PathBuf>), String> {
        let env_dir = |var, fb| match env::var_os(var) {
            None => Ok(home.join(fb)),
            Some(v) if Path::new(&v).is_absolute() => Ok(PathBuf::from(v)),
            Some(_) => Err(i18n::tf("skill_inv.err_env_must_be_abs", &[("var", var)])),
        };
        let (r, cfg) = match self {
            A::Codex => (env_dir("CODEX_HOME", ".codex")?, Some("config.toml")),
            A::Grok => (env_dir("GROK_HOME", ".grok")?, Some("config.toml")),
            A::Zcode => (home.join(".zcode"), Some("cli/config.json")),
            A::Agy => (home.join(".gemini/config"), None),
            A::Kimi => (home.join(".kimi-code"), None),
            A::Mimo => (home.join(".config/mimocode"), None),
        };
        Ok((r.join("skills"), cfg.map(|c| r.join(c))))
    }
}
pub(crate) fn codex_skills_dir(home: &Path) -> PathBuf {
    A::Codex
        .roots(home)
        .map_or_else(|_| home.join(".codex/skills"), |r| r.0)
}
pub(crate) fn frontmatter_mode(skill_dir: &Path) -> &'static str {
    let Ok(f) = read_frontmatter(&skill_dir.join("SKILL.md")) else {
        return "unverified";
    };
    let eq = |k: &str, v| f.get(k).is_some_and(|x| x.eq_ignore_ascii_case(v));
    let manual_keys = [
        "disable-model-invocation",
        "disableModelInvocation",
        "disable_model_invocation",
    ];
    if manual_keys.iter().any(|&k| eq(k, "true")) {
        "manual"
    } else {
        "auto"
    }
}
pub(crate) fn lines(row: &Skill, home: &Path) -> Vec<String> {
    let fm = read_frontmatter(&row.4.join("SKILL.md"));
    let one = |ag: A| {
        let (_, sum, cfg) = observe(ag, row, home, &fm);
        let tail = cfg.map_or(String::new(), |p| {
            let ps = util::disp(&p);
            let q = util::quote(&ps);
            let path_part = i18n::tf("skill_inv.config_tail", &[("path", &ps)]);
            format!("{path_part} · mo config edit {q} / mo config apply {q} --preview")
        });
        format!("{} · {sum}{tail}", ag.label())
    };
    A::ALL.map(one).into()
}
pub(crate) fn matrix(rows: &[&Skill], home: &Path, budget: usize) -> Vec<String> {
    let one = |row: &&Skill| {
        let fm = read_frontmatter(&row.4.join("SKILL.md"));
        (
            row.0.clone(),
            A::ALL.map(|a| observe(a, row, home, &fm).0.into()).into(),
        )
    };
    let grid: Vec<_> = rows.iter().map(one).collect();
    let mut out = presentation::matrix_lines(
        i18n::t("skill_inv.col_skill"),
        &A::ALL.map(A::label),
        &grid,
        budget,
    );
    out.push(i18n::t("skill_inv.legend").into());
    out
}
pub(crate) fn guidance(rows: &[&Skill], home: &Path) -> Result<Vec<String>, String> {
    let mut out = matrix(rows, home, presentation::table_width());
    for a in A::ALL {
        let tail = match a.roots(home)?.1 {
            Some(p) => {
                let s = util::disp(&p);
                let q = util::quote(&s);
                format!("{s} · mo config edit {q} / mo config apply {q} --preview")
            }
            None => i18n::t("skill_inv.frontmatter_only").into(),
        };
        out.push(format!("{} · {tail}", a.label()));
    }
    Ok(out)
}
fn read_opt(p: &Path) -> Option<Result<String, String>> {
    if util::present(p) == Ok(false) {
        return None;
    }
    let fb = |_| util::read_regular_limited(&p.canonicalize().map_err(|e| e.to_string())?, 1 << 20);
    Some(util::read_regular_limited(p, 1 << 20).or_else(fb))
}
fn same(cfg: &str, mf: &Path, canon: &Path) -> bool {
    let p = Path::new(cfg);
    p == mf || p == canon || p.canonicalize().is_ok_and(|r| r == canon)
}
fn tarr<'a>(v: Option<&'a Toml>, k: &str) -> &'a [Toml] {
    v.and_then(|s| s.get(k))
        .and_then(Toml::as_array)
        .map_or(&[], Vec::as_slice)
}
fn observe(
    ag: A,
    row: &Skill,
    home: &Path,
    fm: &Fm,
) -> (&'static str, &'static str, Option<PathBuf>) {
    let Ok((pd, cfg)) = ag.roots(home) else {
        return ("?", i18n::t("skill_inv.state_env_unverified"), None);
    };
    let eq = pd.exists() && pd.canonicalize().ok() == row.5.canonicalize().ok();
    let sh = row.4.starts_with(home.join(".agents/skills")) || row.5.ends_with(".agents/skills");
    if !(sh || row.4.starts_with(&pd) || eq) {
        return ("—", i18n::t("skill_inv.state_na"), cfg);
    }
    let mf = row.4.join("SKILL.md");
    let canon = util::canon_or(mf.clone());
    let enabled = (
        i18n::t("skill_inv.glyph_enabled"),
        i18n::t("skill_inv.state_enabled"),
    );
    let disabled = (
        i18n::t("skill_inv.glyph_disabled"),
        i18n::t("skill_inv.state_disabled"),
    );
    let uncfg = ("✓", i18n::t("skill_inv.state_unconfigured"));
    let (c, s) = match (ag, cfg.as_deref().and_then(read_opt)) {
        (A::Codex | A::Grok, Some(raw)) => {
            let Ok(doc) = raw.and_then(|t| toml::from_str::<Toml>(&t).map_err(|e| e.to_string()))
            else {
                return ("?", i18n::t("skill_inv.state_toml_unverified"), cfg);
            };
            let sk = doc.get("skills");
            if ag == A::Codex {
                let hit = tarr(sk, "config").iter().rev().find(|i| {
                    let by_p = i
                        .get("path")
                        .and_then(Toml::as_str)
                        .is_some_and(|p| same(p, &mf, &canon));
                    i.get("name").and_then(Toml::as_str) == Some(&row.0) || by_p
                });
                match hit.and_then(|x| x.get("enabled")).and_then(Toml::as_bool) {
                    Some(true) => enabled,
                    Some(false) => disabled,
                    None => uncfg,
                }
            } else {
                let norm = |s: &str| s.replace([' ', '_'], "-").to_ascii_lowercase();
                let dis = tarr(sk, "disabled")
                    .iter()
                    .filter_map(Toml::as_str)
                    .any(|n| norm(n) == norm(&row.0));
                if dis { disabled } else { fm_state(ag, fm) }
            }
        }
        (A::Zcode, Some(raw)) => {
            let Ok(doc) = raw.and_then(|t| util::parse_json_strict(&t)) else {
                return ("?", i18n::t("skill_inv.state_json_unverified"), cfg);
            };
            let Some(sk) = doc.get("skills").and_then(Json::as_object) else {
                return (uncfg.0, uncfg.1, cfg);
            };
            if sk.get("enabled") == Some(&Json::Bool(false)) {
                (
                    i18n::t("skill_inv.glyph_global_off"),
                    i18n::t("skill_inv.state_global_off"),
                )
            } else {
                let mut cur = uncfg;
                for (_, v) in sk
                    .iter()
                    .filter(|(k, _)| *k != "enabled" && same(k, &mf, &canon))
                {
                    match v.get("enable").and_then(Json::as_bool) {
                        Some(false) => return (disabled.0, disabled.1, cfg),
                        Some(true) => cur = enabled,
                        None => {}
                    }
                }
                cur
            }
        }
        (A::Codex | A::Zcode, None) => uncfg,
        _ => fm_state(ag, fm),
    };
    (c, s, cfg)
}
fn fm_state(ag: A, fm: &Fm) -> (&'static str, &'static str) {
    let Ok(f) = fm else {
        return ("?", i18n::t("skill_inv.state_fm_unverified"));
    };
    let eq = |k, v| f.get(k).is_some_and(|x| x.eq_ignore_ascii_case(v));
    let kk = [
        "disableModelInvocation",
        "disable-model-invocation",
        "disable_model_invocation",
    ];
    let lim = match ag {
        A::Agy => eq("disable-slash-command", "true") || eq("disable-model-invocation", "true"),
        A::Kimi => eq("type", "flow") || kk.iter().any(|k| eq(k, "true")),
        A::Grok => eq("disable-model-invocation", "true") || eq("user-invocable", "false"),
        _ => eq("disable-model-invocation", "true") || eq("hidden", "true"),
    };
    [
        ("✓", i18n::t("skill_inv.state_auto_manual")),
        (
            i18n::t("skill_inv.glyph_restricted"),
            i18n::t("skill_inv.state_restricted"),
        ),
    ][usize::from(lim)]
}
pub(crate) fn read_claude_settings(path: &Path) -> Result<Option<Json>, String> {
    if let Some(par) = path.parent()
        && par.symlink_metadata().is_ok_and(|m| !m.is_dir())
    {
        return Err(i18n::tf(
            "claude_drift.err.unverified_path",
            &[("path", &par.display().to_string())],
        ));
    }
    match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
        Ok(m) if !m.is_file() => Err(i18n::tf(
            "claude_drift.err.unverified_path",
            &[("path", &path.display().to_string())],
        )),
        Ok(_) => {
            let val = util::read_json(path, 1 << 20)?;
            if val.is_object() {
                Ok(Some(val))
            } else {
                Err(i18n::t("claude_drift.err.invalid_settings").into())
            }
        }
    }
}
pub(crate) fn claude_overrides(
    dir: &Path,
    proj: Option<&Path>,
    name: &str,
) -> (Option<String>, String, bool) {
    let mut paths = vec![claude_plugin::settings_path(dir)];
    if let Some(r) = proj {
        paths.extend([
            r.join(".claude/settings.json"),
            r.join(".claude/settings.local.json"),
        ]);
    }
    paths.push(CLAUDE_MANAGED.into());
    let (mut mode, mut ev, mut unk) = (None, Vec::new(), false);
    let unk_lbl = i18n::t("claude_drift.unverified");
    for path in &paths {
        let dp = path.display().to_string();
        let data = match read_claude_settings(path) {
            Ok(Some(v)) => v,
            Ok(None) => continue,
            Err(why) => {
                ev.push(format!("{dp} · {unk_lbl} · {why}"));
                unk = true;
                continue;
            }
        };
        let Some(obj) = data.get("skillOverrides") else {
            continue;
        };
        let Some(fields) = obj.as_object() else {
            unk = true;
            ev.push(i18n::tf(
                "claude_drift.override_raw_unverified",
                &[("path", &dp)],
            ));
            continue;
        };
        let Some(raw) = fields.get(name) else {
            continue;
        };
        let val = raw.as_str().or_else(|| raw["mode"].as_str());
        ev.push(format!("{dp} · {name} = {}", val.unwrap_or(unk_lbl)));
        let valid = |v: &&str| matches!(*v, "on" | "name-only" | "user-invocable-only" | "off");
        if let Some(f) = val.filter(valid) {
            mode = Some(f.to_owned());
        } else {
            unk = true;
        }
    }
    let raw = if ev.is_empty() {
        i18n::t("claude_drift.not_configured").into()
    } else {
        ev.join(" / ")
    };
    (mode, raw, unk)
}
pub(crate) fn claude_skill_lines(
    name: &str,
    caller: Option<&str>,
    project: Option<&str>,
) -> Vec<String> {
    if !dispatch::scalar(name) {
        return vec![i18n::t("claude_drift.skill_id_unverified").into()];
    }
    let Ok(dir) = claude_plugin::config_dir(None) else {
        return Vec::new();
    };
    if !dir.is_dir() {
        return Vec::new();
    }
    let root = claude_plugin::project_root((caller, project)).ok();
    let unk_lbl = i18n::t("claude_drift.unverified");
    let is_lnk = |p: &Path| p.symlink_metadata().is_ok_and(|m| m.is_symlink());
    let lnk = |p: &Path| {
        let to = p
            .read_link()
            .ok()
            .map_or_else(|| unk_lbl.into(), |d| util::disp(&d));
        if p.metadata().is_err() {
            i18n::tf(
                "claude_drift.dangling_link",
                &[("path", &util::disp(p)), ("target", &to)],
            )
        } else {
            format!("{} → {to}", p.display())
        }
    };
    let mut places = Vec::new();
    let ps = [
        Some(dir.join("skills").join(name)),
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
            places.push(util::disp(&p));
        }
    }
    let (mode, raw, unk) = claude_overrides(&dir, root.as_deref(), name);
    let eff = if unk {
        unk_lbl
    } else {
        mode.as_deref().unwrap_or("on")
    };
    let loc = if places.is_empty() {
        i18n::t("claude_drift.no_local_record").into()
    } else {
        places.join(" / ")
    };
    let dstr = dir.display().to_string();
    let line = i18n::tf(
        "claude_drift.skill_line",
        &[
            ("name", DEFAULT_NAME),
            ("dir", &dstr),
            ("loc", &loc),
            ("raw", &raw),
            ("eff", eff),
        ],
    );
    vec![line, i18n::t("claude_drift.native_skills_hint").into()]
}
