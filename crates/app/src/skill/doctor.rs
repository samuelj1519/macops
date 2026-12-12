//! Scan and clean dangling skill symlinks under official `~/.claude/skills`, `~/.agents/skills`, and project roots.

use super::{Ctx, Io, Res};
use crate::i18n::{t, tf, tf1};
use crate::terminal::operation;
use crate::util::disp;
use crate::{chezmoi, cli, dispatch};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::{fs, io, process::ExitCode};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Managed {
    Local,
    Chezmoi,
    Unverified,
}
type Entry = (PathBuf, PathBuf, PathBuf, Managed);
type Scan = (Vec<Entry>, Vec<(PathBuf, String)>, Option<String>);

pub(crate) fn is_dangling_err(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}
fn symlink_status(p: &Path) -> Option<Result<(), io::Error>> {
    match p.symlink_metadata() {
        Ok(m) if !m.is_symlink() => return None,
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
        Err(e) => return Some(Err(e)),
    }
    match p.metadata() {
        Ok(_) => None,
        Err(e) if is_dangling_err(&e) => Some(Ok(())),
        Err(e) => Some(Err(e)),
    }
}
fn scan_dangling(ctx: Ctx<'_>) -> Res<Scan> {
    let home = dispatch::home()?;
    let mut roots = vec![
        (home.path.clone(), home.path.join(".claude/skills")),
        (home.path.clone(), home.path.join(".agents/skills")),
    ];
    if let Ok(cwd) = dispatch::cwd(ctx.0, ctx.1)
        && let Ok(wt) = dispatch::worktree(&cwd.path, &home.path)
    {
        roots.push((wt.root.path.clone(), wt.root.path.join(".claude/skills")));
        roots.push((wt.root.path.clone(), wt.root.path.join(".agents/skills")));
    }
    let (managed, cz_err): (Option<BTreeSet<PathBuf>>, Option<String>) =
        match chezmoi::managed_symlinks() {
            Ok(Some(ps)) => (Some(ps.into_iter().collect()), None),
            Ok(None) => (Some(BTreeSet::new()), None),
            Err(e) => (None, Some(e)),
        };
    let (mut found, mut unverified) = (Vec::new(), Vec::new());
    for (anchor, dir) in roots {
        let entries = match crate::util::read_dir_checked(&dir) {
            Ok(Some(es)) => es,
            Ok(None) => continue,
            Err(e) => {
                unverified.push((dir, e.to_string()));
                continue;
            }
        };
        for entry in entries {
            let p = entry.path();
            match symlink_status(&p) {
                Some(Ok(())) => {
                    let target = p.read_link().unwrap_or_default();
                    let state = match &managed {
                        None => Managed::Unverified,
                        Some(set) if set.contains(&chezmoi::lexical(&p)) => Managed::Chezmoi,
                        Some(_) => Managed::Local,
                    };
                    found.push((anchor.clone(), p, target, state));
                }
                Some(Err(e)) => unverified.push((p, e.to_string())),
                None => {}
            }
        }
    }
    found.sort_by(|a, b| a.1.cmp(&b.1));
    unverified.sort_by(|a, b| a.0.cmp(&b.0));
    Ok((found, unverified, cz_err))
}
fn warn_unverified(unverified: &[(PathBuf, String)]) -> io::Result<()> {
    for (p, err) in unverified {
        let m = tf(
            "cap_skills.doctor.unverified_link",
            &[("path", &disp(p)), ("err", err)],
        );
        operation::warning(&m)?;
    }
    Ok(())
}
pub(crate) fn run(fix: bool, preview: bool, ctx: Ctx<'_>) -> Res<Io> {
    let (items, unverified, cz_err) = scan_dangling(ctx)?;
    if fix {
        return Ok(run_fix(&items, &unverified, cz_err.as_deref(), preview));
    }
    Ok((|| {
        let hdr = [
            "cap_skills.doctor.col_path",
            "cap_skills.doctor.col_target",
            "cap_skills.doctor.col_managed",
        ];
        let lbls = [
            "cap_skills.doctor.managed_no",
            "cap_skills.doctor.managed_yes",
            "cap_skills.doctor.managed_unverified",
        ];
        let cell = |(_, p, tgt, m): &Entry| vec![disp(p), disp(tgt), t(lbls[*m as usize]).into()];
        let cells: Vec<_> = items.iter().map(cell).collect();
        warn_unverified(&unverified)?;
        if cli::output_format().emit_keys(&hdr, &cells)? {
            return Ok(ExitCode::SUCCESS);
        }
        if let Some(err) = &cz_err {
            operation::warning(&tf1("cap_skills.doctor.err_chezmoi_unverified", "err", err))?;
        }
        if items.is_empty() {
            if unverified.is_empty() {
                dispatch::print(t("cap_skills.doctor.clean"))?;
            }
            return Ok(ExitCode::SUCCESS);
        }
        for (_, p, tgt, m) in &items {
            let k = ["cap_skills.doctor.line", "cap_skills.doctor.line_managed"]
                [usize::from(*m == Managed::Chezmoi)];
            dispatch::print(&tf(k, &[("path", &disp(p)), ("target", &disp(tgt))]))?;
        }
        dispatch::print(t("cap_skills.doctor.hint_fix"))?;
        Ok(ExitCode::SUCCESS)
    })())
}
fn run_fix(
    items: &[Entry],
    unverified: &[(PathBuf, String)],
    cz_err: Option<&str>,
    preview: bool,
) -> Io {
    let preview = cli::preview_only(preview);
    let is_json = cli::output_format() == operation::OutputFormat::Json;
    warn_unverified(unverified)?;
    if let Some(err) = cz_err {
        operation::error(&tf1("cap_skills.doctor.err_chezmoi_unverified", "err", err))?;
        return Ok(ExitCode::from(4));
    }
    let mut removable = Vec::new();
    for (anchor, p, tgt, m) in items {
        if *m == Managed::Chezmoi {
            operation::warning(&tf1("cap_skills.doctor.skip_managed", "path", &disp(p)))?;
        } else {
            if !is_json {
                let m = tf(
                    "cap_skills.doctor.preview_remove",
                    &[("path", &disp(p)), ("target", &disp(tgt))],
                );
                dispatch::print(&m)?;
            }
            removable.push((anchor, p, tgt));
        }
    }
    if preview {
        if is_json {
            let rem: Vec<_> = removable
                .iter()
                .map(|(_, p, tgt)| serde_json::json!({"path":disp(p),"target":disp(tgt)}))
                .collect();
            let unv: Vec<_> = unverified
                .iter()
                .map(|(p, e)| serde_json::json!({"path":disp(p),"error":e}))
                .collect();
            let doc = serde_json::json!({"action":"skill_doctor_fix","preview":true,"removable":rem,"unverified":unv});
            operation::emit_json(&doc)?;
        } else if items.is_empty() && unverified.is_empty() {
            dispatch::print(t("cap_skills.doctor.clean"))?;
        }
        return Ok(ExitCode::SUCCESS);
    }
    if removable.is_empty() {
        if items.is_empty() && unverified.is_empty() {
            dispatch::print(t("cap_skills.doctor.clean"))?;
        }
        return Ok([ExitCode::SUCCESS, ExitCode::from(5)][usize::from(!unverified.is_empty())]);
    }
    let (mut failed, mut removed) = (!unverified.is_empty(), 0usize);
    for (anchor, p, _) in &removable {
        let par_ok = p
            .parent()
            .is_some_and(|par| dispatch::path_chain(anchor, par).is_ok());
        if !(par_ok && matches!(symlink_status(p), Some(Ok(())))) {
            let m = tf1("cap_skills.doctor.changed_before_remove", "path", &disp(p));
            operation::warning(&m)?;
            failed = true;
            continue;
        }
        if let Err(e) = fs::remove_file(p) {
            let m = tf(
                "cap_skills.doctor.remove_failed",
                &[("path", &disp(p)), ("err", &e.to_string())],
            );
            operation::error(&m)?;
            failed = true;
        } else if p.symlink_metadata().is_ok() {
            failed = true;
        } else {
            removed += 1;
        }
    }
    let msg = tf1(
        "cap_skills.doctor.removed_count",
        "count",
        &removed.to_string(),
    );
    dispatch::print(&msg)?;
    Ok([ExitCode::SUCCESS, ExitCode::from(5)][usize::from(failed)])
}
