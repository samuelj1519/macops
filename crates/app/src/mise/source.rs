//! Classify native config entries separately from their resolved targets.
use super::{
    Class, Res, Session, dynamic_reason_in, err, is_system, is_toml, node_requests_meta,
    read_config,
};
use crate::{
    i18n::{t, tf1, tf2},
    util::disp as d,
};
use serde::Deserialize;
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};
#[derive(Deserialize)]
pub(super) struct Listed {
    #[serde(rename = "path")]
    pub(super) entry: PathBuf,
    pub(super) tools: Vec<String>,
    #[serde(rename = "override")]
    pub(super) override_flag: bool,
}
impl Listed {
    pub(super) fn requests(&self, canon: &Path) -> Res<(Vec<String>, bool)> {
        let text = read_config(canon)?;
        let path = d(&self.entry);
        let doc = toml::from_str(&text).ok();
        if let Some(r) = dynamic_reason_in(&text, doc.as_ref()) {
            return Err(err(tf2(
                "mise.err.dynamic_config",
                "reason",
                r,
                "path",
                &path,
            )));
        }
        let result = node_requests_meta(canon, &self.entry, &text, doc.as_ref())?;
        for v in &result.0 {
            if v.contains("://") || matches!(v.as_str(), "latest" | "lts") || v.starts_with("lts-")
            {
                return Err(err(tf1("mise.err.network_node_version", "path", &path)));
            }
        }
        Ok(result)
    }
}
impl Session {
    pub(super) fn classify(
        &self,
        l: &Listed,
        canon: &Path,
        cs: &[PathBuf],
        global: bool,
        target_global: bool,
        late_global: bool,
    ) -> (Class, Option<&'static str>) {
        if l.override_flag {
            return (Class::Override, None);
        }
        if is_system(&l.entry) || is_system(canon) {
            return (Class::System, Some(t("mise.note.no_remove")));
        }
        if global {
            let bad = !is_toml(&l.entry) || !is_toml(canon) || !target_global;
            return (Class::Global, bad.then(|| t("mise.note.no_remove")));
        }
        if late_global {
            return (Class::Unknown, None);
        }
        let fname = l.entry.file_name().and_then(OsStr::to_str);
        if matches!(fname, Some(".tool-versions" | ".node-version" | ".nvmrc")) {
            return (Class::VersionFile, None);
        }
        if let Some(p) = &self.project {
            let mut parents = p.ancestors().take_while(|a| !cs.iter().any(|c| c == a));
            if parents.any(|a| l.entry.starts_with(a) && canon.starts_with(a)) {
                let same_layer =
                    l.entry.parent() == canon.parent() && is_toml(&l.entry) && is_toml(canon);
                let blk =
                    (l.entry != canon && !same_layer).then(|| t("mise.note.symlink_mismatch"));
                return (Class::Project, blk);
            }
        }
        (Class::Unknown, None)
    }
}
