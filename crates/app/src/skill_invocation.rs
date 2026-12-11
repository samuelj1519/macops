//! Read-only discovery and config path display for the six shared `.agents` agents (edits go through `mo config edit`).

use super::Skill;
use crate::{cap::read_frontmatter, i18n, terminal::presentation, util};
use clap::ValueEnum;
use serde_json::Value as Json;
use std::path::{Path, PathBuf};
use std::{collections::BTreeMap, env};
use toml::Value as Toml;

type Fm = Result<BTreeMap<String, String>, String>;
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum SkillAgent {
    Codex,
    Grok,
    Agy,
    Kimi,
    Mimo,
    #[value(name = "zcode")]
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
pub(crate) fn lines(row: &Skill, home: &Path) -> Vec<String> {
    let fm = read_frontmatter(&row.4.join("SKILL.md"));
    let one = |ag: A| {
        let (_, sum, cfg) = observe(ag, row, home, &fm);
        let tail = cfg.map_or(String::new(), |p| {
            i18n::tf(
                "skill_inv.config_tail",
                &[("path", &p.display().to_string())],
            )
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
pub(crate) fn guidance(ag: Option<A>, rows: &[&Skill], home: &Path) -> Result<Vec<String>, String> {
    let mut out = matrix(rows, home, presentation::table_width());
    for &a in ag.as_ref().map_or(&A::ALL[..], std::slice::from_ref) {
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
        A::Agy => eq("disable-slash-command", "true"),
        A::Kimi => eq("type", "flow") || kk.iter().any(|k| eq(k, "true")),
        A::Grok => eq("disable-model-invocation", "true") || eq("user-invocable", "false"),
        _ => f.contains_key("disable-model-invocation") || f.contains_key("hidden"),
    };
    [
        ("✓", i18n::t("skill_inv.state_auto_manual")),
        (
            i18n::t("skill_inv.glyph_restricted"),
            i18n::t("skill_inv.state_restricted"),
        ),
    ][usize::from(lim)]
}
