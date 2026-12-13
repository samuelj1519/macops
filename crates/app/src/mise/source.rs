//! Classify native config entries separately from their resolved targets.
use super::{
    Class, Res, Session, dynamic_reason_in, err, is_system, is_toml, node_requests_meta,
    read_config,
};
use crate::{
    i18n::{t, tf1, tf2},
    util::{canon_or, disp as d},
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
    pub(super) fn declares_node(&self) -> bool {
        self.tools
            .iter()
            .any(|s| matches!(s.as_str(), "node" | "core:node" | "nodejs"))
    }
    pub(super) fn check_dynamic(&self, canon: &Path) -> Res<()> {
        if !is_toml(canon) {
            return Ok(());
        }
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
        Ok(())
    }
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
            let entry_dir = l.entry.parent().map(|d| canon_or(d.into()));
            let mut parents = p.ancestors().take_while(|a| !cs.iter().any(|c| c == a));
            if parents.any(|a| {
                entry_dir.as_deref().is_some_and(|d| d.starts_with(a)) && canon.starts_with(a)
            }) {
                let same_file = entry_dir
                    .as_ref()
                    .zip(l.entry.file_name())
                    .map(|(d, f)| d.join(f))
                    .as_deref()
                    == Some(canon);
                let same_layer =
                    entry_dir.as_deref() == canon.parent() && is_toml(&l.entry) && is_toml(canon);
                let blk = (!same_file && !same_layer).then(|| t("mise.note.symlink_mismatch"));
                return (Class::Project, blk);
            }
        }
        (Class::Unknown, None)
    }
}
