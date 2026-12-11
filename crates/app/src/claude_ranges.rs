//! 以规范配置目录路径汇总 Claude 配置范围的 chezmoi 与本机证据。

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
    pub(crate) const HEADERS: &[&str] =
        &["配置", "受管成员", "settings.json", "本机文件", "配置目录"];
    pub(crate) fn label(&self) -> String {
        format!("{} · {}", self.name, self.dir.display())
    }
    pub(crate) fn settings_path(&self) -> PathBuf {
        self.dir.join("settings.json")
    }
    pub(crate) fn cells(&self) -> Vec<String> {
        let (m, s, d) = (
            ev(self.managed, "有", "无"),
            ev(self.settings, "已托管", "未托管"),
            ev(self.disk, "已有", "未落地"),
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
            ev(self.managed, "有", "无"),
            ev(self.settings, "已托管", "文件未托管"),
            ev(self.disk, "本机已有", "尚未落地"),
        );
        format!(
            "{} · 受管目录或成员 {m} · settings.json {s}、{d}",
            self.label()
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
                    .push(format!("chezmoi 与本机文件待核验 · {e}"));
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
        for (kind, list) in [("文件", &files), ("目录", &dirs)] {
            match list {
                Ok(ps) => {
                    for p in ps {
                        let top = p.strip_prefix(&home).ok().and_then(|r| r.iter().next());
                        if let Some(d) = top.map(|s| home.join(s))
                            && rname(&d).is_some()
                            && (kind == "目录" || d != *p)
                        {
                            cands.insert(d);
                        }
                    }
                }
                Err(r) => out.diagnostics.push(format!("chezmoi {kind}待核验 · {r}")),
            }
        }
        match fs::read_dir(&home) {
            Ok(es) => {
                for entry in es {
                    match entry {
                        Ok(e) if rname(&e.path()).is_some() => _ = cands.insert(e.path()),
                        Err(e) => out.diagnostics.push(format!("本机范围待核验 · {e}")),
                        _ => {}
                    }
                }
            }
            Err(e) => out
                .diagnostics
                .push(format!("本机范围待核验 · {} · {e}", home.display())),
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
                        .push(format!("本机文件待核验 · {} · {e}", file.display()));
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
fn ev(fact: Option<bool>, y: &'static str, n: &'static str) -> &'static str {
    fact.map_or("待核验", |b| [n, y][usize::from(b)])
}
