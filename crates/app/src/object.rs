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
#[allow(dead_code, reason = "shared selector helpers tested by unit/object.rs")]
impl<'a> Selector<'a> {
    pub(crate) fn new(
        manager: Option<&'a str>,
        id: Option<&'a str>,
        scope: Option<&'a str>,
    ) -> Self {
        Self { manager, id, scope }
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.manager.is_none() && self.id.is_none() && self.scope.is_none()
    }
    pub(crate) fn matches(&self, k: &ObjectKey) -> bool {
        self.manager.is_none_or(|m| k.manager == m)
            && self.id.is_none_or(|i| k.id == i)
            && self.scope.is_none_or(|s| k.scope == s)
    }
    pub(crate) fn matches_named(&self, k: &ObjectKey, name: &str) -> bool {
        let hit =
            |i: &str| k.id == i || name == i || k.id.split_once('@').is_some_and(|(b, _)| b == i);
        self.manager.is_none_or(|m| k.manager == m)
            && self.scope.is_none_or(|s| k.scope == s)
            && self.id.is_none_or(hit)
    }
    pub(crate) fn filter<'k, T>(
        &self,
        xs: &'k [T],
        key: impl Fn(&T) -> &ObjectKey,
    ) -> impl Iterator<Item = &'k T> {
        let s = *self;
        xs.iter().filter(move |x| s.matches(key(x)))
    }
}
#[cfg(test)]
#[path = "../tests/unit/object.rs"]
mod tests;
