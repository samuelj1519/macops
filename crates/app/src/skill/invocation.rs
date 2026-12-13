//! Read-only host skill invocation status and configuration paths.
use super::Skill;
use super::vercel::read_frontmatter;
use crate::i18n::{t, tf1};
use crate::terminal::presentation;
use crate::util::{self, disp, shell_arg};
use serde_json::Value as Json;
use std::path::{Path, PathBuf};
use std::{collections::BTreeMap, env};
use toml::Value as Toml;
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
            Some(_) => Err(tf1("skill_inv.err_env_must_be_abs", "var", var)),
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
const MANUAL_KEYS: &str =
    "disable-model-invocation disableModelInvocation disable_model_invocation";
pub(crate) fn frontmatter_mode(skill_dir: &Path) -> &'static str {
    let Ok(f) = read_frontmatter(&skill_dir.join("SKILL.md")) else {
        return "unverified";
    };
    let eq = |k: &str| f.get(k).is_some_and(|x| x.eq_ignore_ascii_case("true"));
    ["auto", "manual"][usize::from(MANUAL_KEYS.split(' ').any(eq))]
}
fn cfg_cmd(p: &Path) -> String {
    let q = shell_arg(&disp(p));
    format!("mo config edit {q} / mo config apply {q} --preview")
}
pub(crate) fn lines(row: &Skill, home: &Path) -> Vec<String> {
    let fm = read_frontmatter(&row.path.join("SKILL.md"));
    let one = |ag: A| {
        let (_, sum, cfg) = observe(ag, row, home, &fm);
        let tail = cfg.map_or(String::new(), |p| {
            format!(
                "{} · {}",
                tf1("skill_inv.config_tail", "path", &disp(&p)),
                cfg_cmd(&p)
            )
        });
        format!("{} · {sum}{tail}", ag.label())
    };
    A::ALL.map(one).into()
}
pub(crate) fn matrix(rows: &[&Skill], home: &Path, budget: usize) -> Vec<String> {
    let one = |row: &&Skill| {
        let fm = read_frontmatter(&row.path.join("SKILL.md"));
        (
            row.name.clone(),
            A::ALL.map(|a| observe(a, row, home, &fm).0.into()).into(),
        )
    };
    let grid: Vec<_> = rows.iter().map(one).collect();
    let hdr = A::ALL.map(A::label);
    let mut out = presentation::matrix_lines(t("skill_inv.col_skill"), &hdr, &grid, budget);
    out.push(t("skill_inv.legend").into());
    out
}
pub(crate) fn guidance(rows: &[&Skill], home: &Path) -> Result<Vec<String>, String> {
    let mut out = matrix(rows, home, presentation::table_width());
    for a in A::ALL {
        let tail = a.roots(home)?.1.map_or_else(
            || t("skill_inv.frontmatter_only").into(),
            |p| format!("{} · {}", disp(&p), cfg_cmd(&p)),
        );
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
#[derive(serde::Deserialize)]
struct CodexRule {
    path: Option<String>,
    name: Option<String>,
    enabled: Option<bool>,
}
fn rules<T: serde::de::DeserializeOwned>(doc: &Toml, key: &str) -> Option<Vec<T>> {
    let Some(sk) = doc.get("skills") else {
        return Some(Vec::new());
    };
    match sk.as_table()?.get(key) {
        None => Some(Vec::new()),
        Some(v) => v.clone().try_into().ok(),
    }
}
fn observe(
    ag: A,
    row: &Skill,
    home: &Path,
    fm: &Fm,
) -> (&'static str, &'static str, Option<PathBuf>) {
    let Ok((pd, cfg)) = ag.roots(home) else {
        return ("?", t("skill_inv.state_env_unverified"), None);
    };
    let eq = pd.exists() && pd.canonicalize().ok() == row.root.canonicalize().ok();
    let sh =
        row.path.starts_with(home.join(".agents/skills")) || row.root.ends_with(".agents/skills");
    if !(sh || row.path.starts_with(&pd) || eq) {
        return ("—", t("skill_inv.state_na"), cfg);
    }
    let mf = row.path.join("SKILL.md");
    let canon = util::canon_or(mf.clone());
    let enabled = (t("skill_inv.glyph_enabled"), t("skill_inv.state_enabled"));
    let disabled = (t("skill_inv.glyph_disabled"), t("skill_inv.state_disabled"));
    let uncfg = ("✓", t("skill_inv.state_unconfigured"));
    let (c, s) = match (ag, cfg.as_deref().and_then(read_opt)) {
        (A::Codex | A::Grok, Some(raw)) => {
            let Ok(doc) = raw.and_then(|t| toml::from_str::<Toml>(&t).map_err(|e| e.to_string()))
            else {
                return ("?", t("skill_inv.state_toml_unverified"), cfg);
            };
            if ag == A::Codex {
                let Some(rules) = rules::<CodexRule>(&doc, "config") else {
                    return ("?", t("skill_inv.state_toml_unverified"), cfg);
                };
                let hit = rules.iter().rev().find(|r| {
                    r.name.as_ref() == Some(&row.name)
                        || r.path.as_deref().is_some_and(|p| same(p, &mf, &canon))
                });
                match hit.and_then(|x| x.enabled) {
                    Some(true) => enabled,
                    Some(false) => disabled,
                    None => uncfg,
                }
            } else {
                let Some(rules) = rules::<String>(&doc, "disabled") else {
                    return ("?", t("skill_inv.state_toml_unverified"), cfg);
                };
                let norm = |s: &str| s.replace([' ', '_'], "-").to_ascii_lowercase();
                if rules.iter().any(|n| norm(n) == norm(&row.name)) {
                    disabled
                } else {
                    fm_state(ag, fm)
                }
            }
        }
        (A::Zcode, Some(raw)) => {
            let invalid = ("?", t("skill_inv.state_json_unverified"), cfg.clone());
            let Ok(Json::Object(doc)) = raw.and_then(|t| util::parse_json_strict(&t)) else {
                return invalid;
            };
            let Some(v) = doc.get("skills") else {
                return (uncfg.0, uncfg.1, cfg);
            };
            let Some(sk) = v.as_object() else {
                return invalid;
            };
            if sk.get("enabled").is_some_and(|v| !v.is_boolean()) {
                return invalid;
            }
            if sk.get("enabled") == Some(&Json::Bool(false)) {
                (
                    t("skill_inv.glyph_global_off"),
                    t("skill_inv.state_global_off"),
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
                        None if !v.is_object() || v.get("enable").is_some() => return invalid,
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
        return ("?", t("skill_inv.state_fm_unverified"));
    };
    let eq = |k, v| f.get(k).is_some_and(|x| x.eq_ignore_ascii_case(v));
    let lim = match ag {
        A::Agy => eq("disable-slash-command", "true") || eq("disable-model-invocation", "true"),
        A::Kimi => eq("type", "flow") || MANUAL_KEYS.split(' ').any(|k| eq(k, "true")),
        A::Grok => eq("disable-model-invocation", "true") || eq("user-invocable", "false"),
        _ => eq("disable-model-invocation", "true") || eq("hidden", "true"),
    };
    let res = (
        t("skill_inv.glyph_restricted"),
        t("skill_inv.state_restricted"),
    );
    [("✓", t("skill_inv.state_auto_manual")), res][usize::from(lim)]
}
