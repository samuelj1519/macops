//! Verify Claude Code global requests and resolved executables via mise.

use super::{FileId, Res, Session, ceilings, dynamic_reason, file_id, find_mise, is_system};
use super::{is_toml, read_config, unverified, verified};
use crate::i18n::t;
use crate::{dispatch, native_app::execution::Launch, object::ObjectKey};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::{collections::BTreeMap, ffi::OsString, fs};

pub(crate) const ID: &str = "aqua:anthropics/claude-code";
// 0: key, 1: config, 2: request, 3: version, 4: program, 5: source, 6: config_text
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ClaudeInstall(
    pub(crate) ObjectKey,
    pub(crate) PathBuf,
    pub(crate) String,
    pub(crate) String,
    pub(crate) Option<Program>,
    FileId,
    String,
);
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Program {
    pub(crate) path: PathBuf,
    sig: FileId,
}
impl Program {
    pub(crate) fn at(path: &Path) -> Res<Self> {
        let m = path.symlink_metadata().map_err(unverified)?;
        let ok = m.is_file() && m.mode() & 0o111 != 0 && m.nlink() == 1;
        verified(ok, t("mise_claude.err.not_regular_exec"))?;
        Ok(Self {
            path: path.to_path_buf(),
            sig: (m.dev(), m.ino()),
        })
    }
}
#[derive(Debug, Clone, Copy)]
pub(crate) enum Action<'a> {
    Pin(&'a str),
    Upgrade,
}
// 0: facts, 1: cd, 2: ceiling, 3: binary, 4: args
pub(crate) struct Plan(
    pub(crate) ClaudeInstall,
    pub(crate) PathBuf,
    PathBuf,
    Program,
    pub(crate) Vec<String>,
);
impl Session {
    pub(crate) fn claude(&self) -> Res<Option<ClaudeInstall>> {
        ceilings()?;
        let configs = self.config_ls()?;
        let has = |r: &&super::Listed| {
            r.tools
                .iter()
                .any(|t| matches!(t.as_str(), ID | "claude" | "claude-code"))
        };
        let mut srcs = configs.iter().filter(has);
        let Some(src) = srcs.next() else {
            return Ok(None);
        };
        let bad = srcs.next().is_some()
            || src.override_flag
            || src.tools.iter().filter(|t| t.as_str() == ID).count() != 1
            || src
                .tools
                .iter()
                .any(|t| matches!(t.as_str(), "claude" | "claude-code"))
            || is_system(&src.entry)
            || !is_toml(&src.entry);
        verified(!bad, t("mise_claude.err.global_source_invalid"))?;
        let cfg = fs::canonicalize(&src.entry).map_err(unverified)?;
        let ok_c = cfg == src.entry && cfg.is_file() && !is_system(&cfg);
        verified(ok_c, t("mise_claude.err.global_file_invalid"))?;
        let source =
            file_id(&cfg).ok_or_else(|| unverified(t("mise_claude.err.global_file_id")))?;
        let text = read_config(&cfg)?;
        if let Some(r) = dynamic_reason(&text) {
            return Err(unverified(r));
        }
        let raw = self.json(&["ls", "--global", "--json", ID])?;
        let Some([row]) = raw.as_array().map(Vec::as_slice) else {
            return Err(unverified(t("mise_claude.err.active_request_ambiguous")));
        };
        let sp = row["source"]["path"]
            .as_str()
            .map(|p| crate::util::canon_or(p.into()));
        let (req, ver) = (
            row["requested_version"].as_str().unwrap_or(""),
            row["version"].as_str().unwrap_or(""),
        );
        let ok_r = sp.as_deref() == Some(cfg.as_path()) && !req.is_empty() && !ver.is_empty();
        verified(ok_r, t("mise_claude.err.active_request_mismatch"))?;
        let prog = match (row["installed"].as_bool(), row["active"].as_bool()) {
            (Some(false), Some(false)) => None,
            (Some(true), Some(true)) => {
                let p = PathBuf::from(row["install_path"].as_str().unwrap_or(""));
                let ok = exact_ver(ver)
                    && p.starts_with(self.4.join("installs"))
                    && p.canonicalize().map_err(unverified)? == p;
                verified(ok, t("mise_claude.err.install_path_invalid"))?;
                Some(Program::at(&p.join("claude"))?)
            }
            _ => return Err(unverified(t("mise_claude.err.install_state_invalid"))),
        };
        let key = ObjectKey::new("mise", ID, "global");
        Ok(Some(ClaudeInstall(
            key,
            cfg,
            req.into(),
            ver.into(),
            prog,
            source,
            text,
        )))
    }
    pub(crate) fn installed_claude_program(&self) -> Res<Program> {
        let mut progs = Vec::new();
        let dir = self.4.join("installs/aqua-anthropics-claude-code");
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            let ok = e.file_name().to_str().is_some_and(exact_ver)
                && p.symlink_metadata().is_ok_and(|m| m.is_dir())
                && p.canonicalize().ok().as_deref() == Some(p.as_path());
            if ok
                && let Ok(prog) = Program::at(&p.join("claude"))
                && !progs.contains(&prog)
            {
                progs.push(prog);
            }
        }
        if let [prog] = progs.as_slice() {
            return Ok(prog.clone());
        }
        let actual =
            dispatch::executable("claude", &["shims", "cmux-cli-shims"]).map_err(unverified)?;
        progs
            .into_iter()
            .find(|p| p.path == actual.path)
            .ok_or_else(|| unverified(t("mise_claude.err.unique_program")))
    }
    pub(crate) fn claude_plan(&self, action: Action<'_>, facts: ClaudeInstall) -> Res<Plan> {
        verified(facts.4.is_some(), t("mise_claude.err.no_verified_install"))?;
        let mut args = vec!["--cd".into(), crate::util::disp(&self.1)];
        match action {
            Action::Pin(ver) => {
                verified(exact_ver(ver), t("mise_claude.err.pin_exact_ver"))?;
                let doc = toml::from_str::<toml::Value>(&facts.6).ok();
                let lit = doc.and_then(|v| v.get("tools")?.get(ID)?.as_str().map(str::to_owned));
                verified(
                    lit.as_deref() == Some(facts.2.as_str()),
                    t("mise_claude.err.literal_decl"),
                )?;
                args.extend(["use", "--global", "--pin"].map(str::to_owned));
                args.push(format!("{ID}@{ver}"));
            }
            Action::Upgrade => args.extend(["upgrade", "--global", ID].map(str::to_owned)),
        }
        let (cd, ceil, bin) = (self.1.clone(), self.0.clone(), Program::at(&self.2)?);
        Ok(Plan(facts, cd, ceil, bin, args))
    }
    pub(crate) fn recheck_claude(&self, plan: &Plan) -> Res<()> {
        let ok = plan.source_intact() && self.claude()?.as_ref() == Some(&plan.0);
        verified(ok, t("mise_claude.err.changed_after_preview"))
    }
}
impl Plan {
    pub(crate) fn launch(&self) -> Launch {
        let pair = (OsString::from("MISE_CEILING_PATHS"), self.2.clone().into());
        Launch::with_env(self.3.path.clone(), BTreeMap::from([pair]))
    }
    pub(crate) fn source_intact(&self) -> bool {
        let same_p = |p: &Program| Program::at(&p.path).is_ok_and(|c| c == *p);
        let cfg_ok = file_id(&self.0.1) == Some(self.0.5)
            && read_config(&self.0.1).is_ok_and(|t| t == self.0.6);
        same_p(&self.3)
            && find_mise().is_ok_and(|p| p == self.3.path)
            && cfg_ok
            && self.0.4.as_ref().is_some_and(same_p)
    }
}
fn exact_ver(v: &str) -> bool {
    let ok = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
    v.split('.').count() == 3 && v.split('.').all(ok)
}
