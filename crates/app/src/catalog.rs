//! Built-in discovery data and optional read-only Agent registrations.
use crate::i18n::{self, t, tf1};
use crate::{dispatch, output, util};
use serde::Deserialize;
use serde_json::Value;
use std::{collections::HashSet, io, sync::OnceLock};
#[derive(Debug, Deserialize)]
pub(crate) struct MiseSource {
    pub(crate) id: String,
    pub(crate) mise_directory: String,
}
#[derive(Debug, Deserialize)]
pub(crate) struct BuiltinAgent {
    pub(crate) name: String,
    pub(crate) id: String,
    pub(crate) executable: String,
    pub(crate) mise_directory: Option<String>,
    #[serde(default)]
    pub(crate) mise_alternates: Vec<MiseSource>,
}
impl BuiltinAgent {
    pub(crate) fn has_mise(&self) -> bool {
        self.mise_directory.is_some()
    }
    pub(crate) fn mise_sources(&self) -> impl Iterator<Item = (&str, &str)> {
        let primary = self
            .mise_directory
            .as_deref()
            .map(|dir| (self.id.as_str(), dir));
        let alts = self
            .mise_alternates
            .iter()
            .map(|s| (s.id.as_str(), s.mise_directory.as_str()));
        primary.into_iter().chain(alts)
    }
    pub(crate) fn find_mise_source(&self, id: &str) -> Option<(&str, &str)> {
        self.mise_sources().find(|(tid, _)| *tid == id)
    }
}
#[derive(Debug)]
pub(crate) struct BuiltinCatalog {
    pub(crate) agents: Vec<BuiltinAgent>,
    pub(crate) skill_discovery: String,
}
#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UserAgent {
    pub(crate) name: String,
    pub(crate) executable: String,
    pub(crate) mise_id: Option<String>,
}
pub(crate) type UserCatalog = (Vec<UserAgent>, Vec<(String, String)>);
pub(crate) fn builtin() -> Result<&'static BuiltinCatalog, &'static str> {
    static EN: OnceLock<Option<BuiltinCatalog>> = OnceLock::new();
    static ZH: OnceLock<Option<BuiltinCatalog>> = OnceLock::new();
    let slot = if i18n::is_zh() { &ZH } else { &EN };
    let init = || parse_builtin(include_str!("../catalog/agents.json"));
    slot.get_or_init(init)
        .as_ref()
        .ok_or_else(|| t("catalog.invalid_builtin"))
}
pub(crate) fn is_mise_id(v: &str) -> bool {
    let ok = |b: u8| b.is_ascii_alphanumeric() || b"-_.:/@+".contains(&b);
    v.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric) && v.bytes().all(ok)
}
fn valid_name(v: &str) -> bool {
    !v.is_empty() && v == v.trim() && !v.chars().any(output::escaped)
}
pub(crate) fn parse_builtin(text: &str) -> Option<BuiltinCatalog> {
    let doc = util::parse_json_depth(text, 32).ok()?;
    (doc.get("schema_version")?.as_u64()? == 1).then_some(())?;
    let mut agents: Vec<BuiltinAgent> = Vec::new();
    let mut seen_ids = HashSet::new();
    let mut seen_dirs = HashSet::new();
    for a in Vec::<BuiltinAgent>::deserialize(doc.get("agents")?).ok()? {
        let dup = agents
            .iter()
            .any(|x| x.id == a.id || x.executable.eq_ignore_ascii_case(&a.executable));
        let bad = dup
            || !valid_name(&a.name)
            || !is_mise_id(&a.id)
            || !dispatch::scalar(&a.executable)
            || !a.mise_directory.as_deref().is_none_or(dispatch::scalar)
            || (!a.mise_alternates.is_empty() && a.mise_directory.is_none())
            || !seen_ids.insert(a.id.to_ascii_lowercase())
            || a.mise_directory
                .as_deref()
                .is_some_and(|dir| !seen_dirs.insert(dir.to_owned()));
        if bad {
            return None;
        }
        for alt in &a.mise_alternates {
            if !is_mise_id(&alt.id)
                || !dispatch::scalar(&alt.mise_directory)
                || !seen_ids.insert(alt.id.to_ascii_lowercase())
                || !seen_dirs.insert(alt.mise_directory.clone())
            {
                return None;
            }
        }
        agents.push(a);
    }
    let hosts = doc.get("skill_hosts")?;
    let by_id = |id: &str| agents.iter().find(|a| a.id == id).map(|a| a.name.as_str());
    let mut names = HashSet::new();
    let mut shared = Vec::new();
    for h in hosts.get("shared")?.as_array()? {
        let id = h.get("agent")?.as_str()?;
        if !names.insert(id) {
            return None;
        }
        shared.push(by_id(id)?);
    }
    let list = shared.join(t("catalog.list_sep"));
    let skill_discovery = tf1("catalog.skill_discovery", "list", &list);
    Some(BuiltinCatalog {
        agents,
        skill_discovery,
    })
}
pub(crate) fn user(builtin: &BuiltinCatalog) -> UserCatalog {
    let abs = |k| util::env_path(k).filter(|p| p.is_absolute());
    let base = abs("XDG_CONFIG_HOME").or_else(|| abs("HOME").map(|h| h.join(".config")));
    let nf = |e: &io::Error| e.kind() == io::ErrorKind::NotFound;
    let found = |p: &std::path::PathBuf| !p.symlink_metadata().is_err_and(|e| nf(&e));
    let Some(path) = base.map(|r| r.join("mo/agents.json")).filter(found) else {
        return Default::default();
    };
    let (key, mut agents, mut notices) = (util::disp(&path), Vec::<UserAgent>::new(), Vec::new());
    let text = match util::read_regular_limited(&path, 1 << 20) {
        Ok(t) => t,
        Err(r) => {
            notices.push((key, r));
            return (agents, notices);
        }
    };
    let v1 = |v: &Value| v.get("schema_version").and_then(Value::as_u64) == Some(1);
    let mut doc = util::parse_json_depth(&text, 32).ok().filter(v1);
    let Some(rows) = doc
        .as_mut()
        .and_then(|v| v.get_mut("agents")?.as_array_mut())
    else {
        notices.push((key, t("catalog.user_invalid_schema").into()));
        return (agents, notices);
    };
    let mut executables = HashSet::with_capacity(rows.len());
    let mut ids = HashSet::new();
    agents.reserve(rows.len());
    for b in &builtin.agents {
        executables.insert(b.executable.to_ascii_lowercase());
        ids.insert(b.id.to_ascii_lowercase());
        for alt in &b.mise_alternates {
            ids.insert(alt.id.to_ascii_lowercase());
        }
    }
    for (i, row) in rows.drain(..).enumerate() {
        let notice = |k| (key.clone(), tf1(k, "index", &(i + 1).to_string()));
        let Ok(a) = UserAgent::deserialize(row) else {
            notices.push(notice("catalog.entry_invalid_fields"));
            continue;
        };
        let exe = a.executable.to_ascii_lowercase();
        let id = a.mise_id.as_deref().map(str::to_ascii_lowercase);
        let clash = executables.contains(&exe) || id.as_ref().is_some_and(|i| ids.contains(i));
        let bad = !valid_name(&a.name)
            || !dispatch::scalar(&a.executable)
            || a.mise_id.as_deref().is_some_and(|m| !is_mise_id(m));
        if bad || clash {
            let k = ["catalog.entry_duplicate", "catalog.entry_invalid_value"][usize::from(bad)];
            notices.push(notice(k));
        } else {
            executables.insert(exe);
            ids.extend(id);
            agents.push(a);
        }
    }
    (agents, notices)
}
