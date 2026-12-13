//! Shared object key across all entry points (config, app, and plugin); no entry-specific keys.
use crate::util::shell_arg;
use std::fmt;
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
pub(crate) struct ObjectKey {
    pub(crate) manager: String,
    pub(crate) id: String,
    pub(crate) scope: String,
}
impl ObjectKey {
    pub(crate) fn new(m: &str, id: &str, sc: &str) -> Self {
        let (manager, id, scope) = (m.into(), id.into(), sc.into());
        Self { manager, id, scope }
    }
    pub(crate) fn flags(&self) -> String {
        let (m, i, s) = (
            shell_arg(&self.manager),
            shell_arg(&self.id),
            shell_arg(&self.scope),
        );
        format!("--manager {m} --id {i} --scope {s}")
    }
}
impl fmt::Display for ObjectKey {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "{} · {} · {}", self.manager, self.id, self.scope)
    }
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Selector<'a> {
    pub(crate) manager: Option<&'a str>,
    pub(crate) id: Option<&'a str>,
    pub(crate) scope: Option<&'a str>,
}
impl<'a> Selector<'a> {
    pub(crate) fn new(
        manager: Option<&'a str>,
        id: Option<&'a str>,
        scope: Option<&'a str>,
    ) -> Self {
        Self { manager, id, scope }
    }
    pub(crate) fn matches(&self, key: &ObjectKey) -> bool {
        self.matches_named(key, &key.id)
    }

    pub(crate) fn matches_named(&self, key: &ObjectKey, name: &str) -> bool {
        self.manager.is_none_or(|m| key.manager == m)
            && self.scope.is_none_or(|s| key.scope == s)
            && self.id.is_none_or(|id| key.id == id || name == id)
    }
}
#[cfg(test)]
#[path = "../tests/unit/object.rs"]
mod tests;
