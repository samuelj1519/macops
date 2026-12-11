//! Aggregate chezmoi and local evidence for Claude Code profiles by canonical config directory path.

use crate::i18n::{t, tf};
use crate::{chezmoi, output, util};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::{collections::BTreeSet, fs};

pub(crate) const DEFAULT_PROFILE_NAME: &str = "claude";
pub(crate) fn profile_name_matches(name: &str, input: &str) -> bool {
    name == input
        || name.strip_prefix("claude-") == Some(input)
        || (name == DEFAULT_PROFILE_NAME && input == "default")
}
#[derive(Default)]
pub(crate) struct Ranges {
    pub(crate) rows: Vec<Range>,
    diagnostics: Vec<String>,
}
#[derive(Debug, Clone)]
pub(crate) struct Range {
    pub(crate) name: String,
    pub(crate) dir: PathBuf,
    pub(crate) managed: Option<bool>,
    pub(crate) settings: Option<bool>,
    pub(crate) disk: Option<bool>,
}
impl Range {
    pub(crate) fn headers() -> [&'static str; 5] {
        [
            t("claude_ranges.col.profile"),
            t("claude_ranges.col.managed"),
            "settings.json",
            t("claude_ranges.col.local_file"),
            t("claude_ranges.col.dir"),
        ]
    }
    pub(crate) fn label(&self) -> String {
        format!("{} · {}", self.name, self.dir.display())
    }
    pub(crate) fn settings_path(&self) -> PathBuf {
        self.dir.join("settings.json")
    }
    pub(crate) fn cells(&self) -> Vec<String> {
        let (m, s, d) = (
            ev(
                self.managed,
                t("claude_ranges.state.present"),
                t("claude_ranges.state.absent"),
            ),
            ev(
                self.settings,
                t("claude_ranges.state.managed"),
                t("claude_ranges.state.unmanaged"),
            ),
            ev(
                self.disk,
                t("claude_ranges.state.on_disk"),
                t("claude_ranges.state.not_materialized"),
            ),
        );
        vec![
            self.name.clone(),
            m.into(),
            s.into(),
            d.into(),
            util::disp(&self.dir),
        ]
    }
    pub(crate) fn line(&self) -> String {
        let (m, s, d) = (
            ev(
                self.managed,
                t("claude_ranges.state.present"),
                t("claude_ranges.state.absent"),
            ),
            ev(
                self.settings,
                t("claude_ranges.state.managed"),
                t("claude_ranges.state.file_unmanaged"),
            ),
            ev(
                self.disk,
                t("claude_ranges.state.local_present"),
                t("claude_ranges.state.not_yet_materialized"),
            ),
        );
        tf(
            "claude_ranges.line",
            &[
                ("label", &self.label()),
                ("managed", m),
                ("settings", s),
                ("disk", d),
            ],
        )
    }
}
impl Ranges {
    pub(crate) fn discover() -> Self {
        let mut out = Self::default();
        let home = match util::home_dir() {
            Ok(h) => h,
            Err(e) => {
                out.diagnostics
                    .push(diag_err("claude_ranges.diag.home_unverified", &e));
                return out;
            }
        };
        let raw_h = chezmoi::user_home().ok();
        let norm = |p: &Path| {
            let rel = raw_h.as_deref().and_then(|h| p.strip_prefix(h).ok());
            rel.map_or_else(|| p.to_path_buf(), |r| home.join(r))
        };
        let [files, dirs] = match chezmoi::scope_members() {
            Ok(ms) => ms.map(|r| {
                r.map(|ps| ps.iter().map(|p| norm(p)).collect::<Vec<_>>())
                    .map_err(|e| chezmoi::error_reason(&e))
            }),
            Err(e) => {
                let why = chezmoi::error_reason(&e);
                [Err(why.clone()), Err(why)]
            }
        };
        let mut cands = BTreeSet::new();
        for (is_dir, list) in [(false, &files), (true, &dirs)] {
            match list {
                Ok(ps) => {
                    for p in ps {
                        let top = p.strip_prefix(&home).ok().and_then(|r| r.iter().next());
                        if let Some(d) = top.map(|s| home.join(s))
                            && rname(&d).is_some()
                            && (is_dir || d != *p)
                        {
                            cands.insert(d);
                        }
                    }
                }
                Err(r) => {
                    let k = if is_dir {
                        "claude_ranges.diag.chezmoi_dirs"
                    } else {
                        "claude_ranges.diag.chezmoi_files"
                    };
                    out.diagnostics.push(tf(k, &[("reason", r)]));
                }
            }
        }
        match fs::read_dir(&home) {
            Ok(es) => {
                for entry in es {
                    match entry {
                        Ok(e) if rname(&e.path()).is_some() => _ = cands.insert(e.path()),
                        Err(e) => out
                            .diagnostics
                            .push(diag_err("claude_ranges.diag.local_scope", &e)),
                        _ => {}
                    }
                }
            }
            Err(e) => {
                out.diagnostics
                    .push(diag_path("claude_ranges.diag.local_scope_dir", &home, &e));
            }
        }
        for dir in cands {
            let file = dir.join("settings.json");
            let settings = files.as_ref().ok().map(|ps| ps.contains(&file));
            let managed = match (&files, &dirs) {
                (Ok(fs), _) if fs.iter().any(|p| p != &dir && p.starts_with(&dir)) => Some(true),
                (_, Ok(ds)) if ds.iter().any(|p| p.starts_with(&dir)) => Some(true),
                (Ok(_), Ok(_)) => Some(false),
                _ => None,
            };
            let disk = match has_settings(&dir, &file) {
                Ok(ok) => Some(ok),
                Err(e) => {
                    out.diagnostics
                        .push(diag_path("claude_ranges.diag.local_file", &file, &e));
                    None
                }
            };
            if managed == Some(true) || disk == Some(true) {
                let name = rname(&dir).unwrap_or_default().into();
                out.rows.push(Range {
                    name,
                    dir,
                    managed,
                    settings,
                    disk,
                });
            }
        }
        out
    }
    pub(crate) fn print_diagnostics(&self) -> io::Result<()> {
        let one = |d: &String| writeln!(io::stderr(), "mo · {}", output::sanitize(d, false));
        self.diagnostics.iter().try_for_each(one)
    }
    pub(crate) fn print(&self) -> io::Result<()> {
        let one = |r: &Range| writeln!(io::stdout(), "{}", output::sanitize(&r.line(), false));
        self.rows.iter().try_for_each(one)?;
        self.print_diagnostics()
    }
}
fn rname(d: &Path) -> Option<&str> {
    let n = d.file_name()?.to_str()?.strip_prefix('.')?;
    (!n.strip_prefix("claude-")?.is_empty()).then_some(n)
}
fn has_settings(dir: &Path, path: &Path) -> io::Result<bool> {
    let ft = |p: &Path| match p.symlink_metadata() {
        Ok(m) => Ok(Some(m.file_type())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    };
    Ok(ft(dir)?.is_some_and(|k| k.is_dir()) && ft(path)?.is_some_and(|k| k.is_file()))
}
fn diag_err(key: &'static str, err: &dyn std::fmt::Display) -> String {
    tf(key, &[("err", &err.to_string())])
}
fn diag_path(key: &'static str, path: &Path, err: &dyn std::fmt::Display) -> String {
    tf(
        key,
        &[
            ("path", &path.display().to_string()),
            ("err", &err.to_string()),
        ],
    )
}
fn ev(fact: Option<bool>, y: &'static str, n: &'static str) -> &'static str {
    fact.map_or_else(
        || t("claude_ranges.state.unverified"),
        |b| [n, y][usize::from(b)],
    )
}
