//! Scan and clean dangling skill symlinks under official `~/.claude/skills`, `~/.agents/skills`, and project roots.

use super::{Ctx, Io, Res};
use crate::terminal::operation;
use crate::util::disp;
use crate::{chezmoi, cli, dispatch, i18n};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::{fs, process::ExitCode};

fn scan_dangling(ctx: Ctx<'_>) -> Res<Vec<(PathBuf, PathBuf, PathBuf, bool)>> {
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
    let managed: BTreeSet<PathBuf> = chezmoi::scope_members()
        .ok()
        .and_then(|[fs_res, _]| fs_res.ok())
        .into_iter()
        .flatten()
        .collect();
    let mut found = Vec::new();
    for (anchor, dir) in roots {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.symlink_metadata().is_ok_and(|m| m.is_symlink()) && p.metadata().is_err() {
                let target = p.read_link().unwrap_or_default();
                let is_mgd = managed.contains(&p);
                found.push((anchor.clone(), p, target, is_mgd));
            }
        }
    }
    found.sort_by(|a, b| a.1.cmp(&b.1));
    Ok(found)
}
pub(crate) fn run(fix: bool, preview: bool, ctx: Ctx<'_>) -> Res<Io> {
    let items = scan_dangling(ctx)?;
    if fix {
        return Ok(run_fix(&items, preview));
    }
    Ok((|| {
        let hdr = [
            i18n::t("cap_skills.doctor.col_path"),
            i18n::t("cap_skills.doctor.col_target"),
            i18n::t("cap_skills.doctor.col_managed"),
        ];
        let cells: Vec<_> = items
            .iter()
            .map(|(_, p, t, m)| {
                vec![
                    disp(p),
                    disp(t),
                    i18n::t(if *m {
                        "cap_skills.doctor.managed_yes"
                    } else {
                        "cap_skills.doctor.managed_no"
                    })
                    .into(),
                ]
            })
            .collect();
        if cli::output_format().emit(&hdr, &cells)? {
            return Ok(ExitCode::SUCCESS);
        }
        if items.is_empty() {
            dispatch::print(i18n::t("cap_skills.doctor.clean"))?;
            return Ok(ExitCode::SUCCESS);
        }
        for (_, p, t, m) in &items {
            let key = if *m {
                "cap_skills.doctor.line_managed"
            } else {
                "cap_skills.doctor.line"
            };
            dispatch::print(&i18n::tf(key, &[("path", &disp(p)), ("target", &disp(t))]))?;
        }
        dispatch::print(i18n::t("cap_skills.doctor.hint_fix"))?;
        Ok(ExitCode::SUCCESS)
    })())
}
fn run_fix(items: &[(PathBuf, PathBuf, PathBuf, bool)], preview: bool) -> Io {
    if items.is_empty() {
        dispatch::print(i18n::t("cap_skills.doctor.clean"))?;
        return Ok(ExitCode::SUCCESS);
    }
    let mut removable = Vec::new();
    for (anchor, p, t, m) in items {
        if *m {
            operation::warning(&i18n::tf(
                "cap_skills.doctor.skip_managed",
                &[("path", &disp(p))],
            ))?;
        } else {
            dispatch::print(&i18n::tf(
                "cap_skills.doctor.preview_remove",
                &[("path", &disp(p)), ("target", &disp(t))],
            ))?;
            removable.push((anchor, p));
        }
    }
    if preview || removable.is_empty() {
        return Ok(ExitCode::SUCCESS);
    }
    let (mut failed, mut removed) = (false, 0usize);
    for (anchor, p) in &removable {
        let par_ok = p
            .parent()
            .is_some_and(|par| dispatch::path_chain(anchor, par).is_ok());
        let still_dangling =
            p.symlink_metadata().is_ok_and(|m| m.is_symlink()) && p.metadata().is_err();
        if !(par_ok && still_dangling) {
            operation::warning(&i18n::tf(
                "cap_skills.doctor.changed_before_remove",
                &[("path", &disp(p))],
            ))?;
            failed = true;
            continue;
        }
        if let Err(e) = fs::remove_file(p) {
            operation::error(&i18n::tf(
                "cap_skills.doctor.remove_failed",
                &[("path", &disp(p)), ("err", &e.to_string())],
            ))?;
            failed = true;
        } else if p.symlink_metadata().is_ok() {
            failed = true;
        } else {
            removed += 1;
        }
    }
    dispatch::print(&i18n::tf(
        "cap_skills.doctor.removed_count",
        &[("count", &removed.to_string())],
    ))?;
    Ok(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}
