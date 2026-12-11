//! Built-in discovery data and optional read-only Agent registrations.

use crate::{dispatch, i18n, output, util};
use serde::Deserialize;
use serde_json::Value;
use std::{io, sync::OnceLock};

#[derive(Debug, Deserialize)]
pub(crate) struct BuiltinAgent {
    pub(crate) name: String,
    pub(crate) id: String,
    pub(crate) executable: String,
    pub(crate) mise_directory: Option<String>,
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
        .ok_or_else(|| i18n::t("catalog.invalid_builtin"))
}
fn mise_id(v: &str) -> bool {
    let ok = |b: u8| b.is_ascii_alphanumeric() || b"-_.:/@+".contains(&b);
    v.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric) && v.bytes().all(ok)
}
fn valid_name(v: &str) -> bool {
    !v.is_empty() && v == v.trim() && output::sanitize(v, false) == v
}
pub(crate) fn parse_builtin(text: &str) -> Option<BuiltinCatalog> {
    let doc = util::parse_json_depth(text, 32).ok()?;
    (doc.get("schema_version")?.as_u64()? == 1).then_some(())?;
    let mut agents: Vec<BuiltinAgent> = Vec::new();
    for a in serde_json::from_value::<Vec<BuiltinAgent>>(doc.get("agents")?.clone()).ok()? {
        let dup = agents
            .iter()
            .any(|x| x.id == a.id || x.executable.eq_ignore_ascii_case(&a.executable));
        if dup
            || !valid_name(&a.name)
            || !mise_id(&a.id)
            || !dispatch::scalar(&a.executable)
            || !a.mise_directory.as_deref().is_none_or(dispatch::scalar)
        {
            return None;
        }
        agents.push(a);
    }
    let hosts = doc.get("skill_hosts")?;
    let by_id = |id: &str| agents.iter().find(|a| a.id == id).map(|a| a.name.as_str());
    let sep = by_id(hosts.get("separate")?.as_str()?)?;
    let mut shared = Vec::new();
    for h in hosts.get("shared")?.as_array()? {
        let own = h.get("name").and_then(Value::as_str);
        let name = match h.get("agent").and_then(Value::as_str) {
            Some(id) => own.unwrap_or(by_id(id).filter(|k| *k != sep)?),
            None => own?,
        };
        if !valid_name(name) {
            return None;
        }
        shared.push(name);
    }
    let list = shared.join(i18n::t("catalog.list_sep"));
    let skill_discovery = i18n::tf(
        "catalog.skill_discovery",
        &[("list", &list), ("separate", sep)],
    );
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
    let doc = util::parse_json_depth(&text, 32).ok().filter(v1);
    let Some(rows) = doc.as_ref().and_then(|v| v.get("agents")?.as_array()) else {
        notices.push((key, i18n::t("catalog.user_invalid_schema").into()));
        return (agents, notices);
    };
    for (i, row) in rows.iter().enumerate() {
        let Ok(a) = serde_json::from_value::<UserAgent>(row.clone()) else {
            let idx = (i + 1).to_string();
            notices.push((
                key.clone(),
                i18n::tf("catalog.entry_invalid_fields", &[("index", &idx)]),
            ));
            continue;
        };
        let same = |e: &str, id: Option<&str>| {
            let eq_m = a
                .mise_id
                .as_deref()
                .zip(id)
                .is_some_and(|(x, y)| x.eq_ignore_ascii_case(y));
            a.executable.eq_ignore_ascii_case(e) || eq_m
        };
        let clash = builtin
            .agents
            .iter()
            .any(|r| same(&r.executable, Some(&r.id)))
            || agents
                .iter()
                .any(|r| same(&r.executable, r.mise_id.as_deref()));
        let bad = !valid_name(&a.name)
            || !dispatch::scalar(&a.executable)
            || a.mise_id.as_deref().is_some_and(|m| !mise_id(m));
        if bad || clash {
            let idx = (i + 1).to_string();
            let msg_key = if bad {
                "catalog.entry_invalid_value"
            } else {
                "catalog.entry_duplicate"
            };
            notices.push((key.clone(), i18n::tf(msg_key, &[("index", &idx)])));
        } else {
            agents.push(a);
        }
    }
    (agents, notices)
}
