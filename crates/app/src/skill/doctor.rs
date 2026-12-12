//! Scan and clean dangling skill symlinks under official `~/.claude/skills`, `~/.agents/skills`, and project roots.
use super::{Ctx, Io, Res};
use crate::i18n::{t, tf1, tf2};
use crate::terminal::operation;
use crate::{chezmoi, cli, dispatch, util::disp};
use std::collections::BTreeSet;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::{fs, io, process::ExitCode};
#[derive(Clone, Copy, PartialEq, Eq)]
enum Managed {
    Local,
    Chezmoi,
    Unverified,
}
type LinkId = (u64, u64);
type Entry = (PathBuf, PathBuf, PathBuf, Managed, LinkId);
type Scan = (Vec<Entry>, Vec<(PathBuf, String)>, Option<String>);
pub(crate) fn is_dangling_err(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}
pub(super) fn symlink_status(p: &Path) -> Option<Result<LinkId, io::Error>> {
    let id = match p.symlink_metadata() {
        Ok(m) if !m.is_symlink() => return None,
        Ok(m) => (m.dev(), m.ino()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
        Err(e) => return Some(Err(e)),
    };
    match p.metadata() {
        Ok(_) => None,
        Err(e) if is_dangling_err(&e) => Some(Ok(id)),
        Err(e) => Some(Err(e)),
    }
}
fn scan_dangling(ctx: Ctx<'_>) -> Res<Scan> {
    let (home, mut found, mut unv) = (dispatch::home()?, Vec::new(), Vec::new());
    let mut bases = vec![home.path.clone()];
    match dispatch::cwd(ctx.0, ctx.1) {
        Ok(cwd) => match dispatch::worktree(&cwd.path, &home.path) {
            Ok(wt) => bases.push(wt.root.path),
            Err(e) if ctx.1.is_some() || dispatch::has_git_marker(&cwd.path, &home.path) => {
                unv.push((cwd.path, e));
            }
            Err(_) => {}
        },
        Err(e) if ctx.1.is_some() => unv.push((ctx.1.unwrap_or_default().into(), e)),
        Err(_) => {}
    }
    if ctx.1.is_some() && !unv.is_empty() {
        return Ok((found, unv, None));
    }
    let mut cz_err: Option<String> = None;
    let managed = match chezmoi::managed_symlinks() {
        Ok(ps) => {
            let (mut paths, mut ids) = (BTreeSet::new(), BTreeSet::new());
            for mp in ps.into_iter().flatten() {
                match mp.symlink_metadata() {
                    Ok(m) => _ = ids.insert((m.dev(), m.ino())),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => _ = cz_err.get_or_insert_with(|| format!("{} · {e}", disp(&mp))),
                }
                paths.insert(chezmoi::lexical(&mp));
            }
            cz_err.is_none().then_some((paths, ids))
        }
        Err(e) => {
            cz_err = Some(e);
            None
        }
    };
    for anchor in bases {
        for sub in [".claude/skills", ".agents/skills"] {
            let dir = anchor.join(sub);
            let entries = match crate::util::read_dir_checked(&dir) {
                Ok(Some(es)) => es,
                Ok(None) => continue,
                Err(e) => {
                    unv.push((dir, e.to_string()));
                    continue;
                }
            };
            for entry in entries {
                let p = entry.path();
                match symlink_status(&p) {
                    Some(Ok(id)) => {
                        let tgt = p.read_link().unwrap_or_default();
                        let st = match &managed {
                            None => Managed::Unverified,
                            Some((ps, ids))
                                if ps.contains(&chezmoi::lexical(&p)) || ids.contains(&id) =>
                            {
                                Managed::Chezmoi
                            }
                            Some(_) => Managed::Local,
                        };
                        found.push((anchor.clone(), p, tgt, st, id));
                    }
                    Some(Err(e)) => unv.push((p, e.to_string())),
                    None => {}
                }
            }
        }
    }
    found.sort_by(|a, b| a.1.cmp(&b.1));
    unv.sort_by(|a, b| a.0.cmp(&b.0));
    Ok((found, unv, cz_err))
}
fn warn_unverified(unverified: &[(PathBuf, String)]) -> io::Result<()> {
    for (p, err) in unverified {
        let a = disp(p);
        let m = tf2("cap_skills.doctor.unverified_link", "path", &a, "err", err);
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
        let cell =
            |(_, p, tgt, m, _): &Entry| vec![disp(p), disp(tgt), t(lbls[*m as usize]).into()];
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
        for (_, p, tgt, m, _) in &items {
            let k = ["cap_skills.doctor.line", "cap_skills.doctor.line_managed"]
                [usize::from(*m == Managed::Chezmoi)];
            dispatch::print(&tf2(k, "path", &disp(p), "target", &disp(tgt)))?;
        }
        dispatch::print(t("cap_skills.doctor.hint_fix"))?;
        Ok(ExitCode::SUCCESS)
    })())
}
fn run_fix(items: &[Entry], unv: &[(PathBuf, String)], cz_err: Option<&str>, pv: bool) -> Io {
    let preview = cli::preview_only(pv);
    let is_json = cli::output_format() == operation::OutputFormat::Json;
    warn_unverified(unv)?;
    if let Some(err) = cz_err {
        operation::error(&tf1("cap_skills.doctor.err_chezmoi_unverified", "err", err))?;
        return Ok(ExitCode::from(4));
    }
    let mut removable = Vec::new();
    for (anchor, p, tgt, m, id) in items {
        let a = disp(p);
        if *m == Managed::Chezmoi {
            operation::warning(&tf1("cap_skills.doctor.skip_managed", "path", &a))?;
        } else {
            if !is_json {
                let b = disp(tgt);
                let m = tf2("cap_skills.doctor.preview_remove", "path", &a, "target", &b);
                dispatch::print(&m)?;
            }
            removable.push((anchor, p, tgt, *id));
        }
    }
    if preview || removable.is_empty() {
        if preview && is_json {
            let rem: Vec<_> = removable
                .iter()
                .map(|(_, p, t, _)| serde_json::json!({"path":disp(p),"target":disp(t)}))
                .collect();
            let us: Vec<_> = unv
                .iter()
                .map(|(p, e)| serde_json::json!({"path":disp(p),"error":e}))
                .collect();
            let doc = serde_json::json!({"action":"skill_doctor_fix","preview":true,"removable":rem,"unverified":us});
            operation::emit_json(&doc)?;
        } else if items.is_empty() && unv.is_empty() {
            dispatch::print(t("cap_skills.doctor.clean"))?;
        }
        return Ok(ExitCode::from(
            [0, 5][usize::from(!preview && !unv.is_empty())],
        ));
    }
    let (mut failed, mut removed) = (!unv.is_empty(), 0usize);
    for (anchor, p, _, id) in &removable {
        let a = disp(p);
        let par_ok = p
            .parent()
            .is_some_and(|par| dispatch::path_chain(anchor, par).is_ok());
        if !(par_ok && matches!(symlink_status(p), Some(Ok(cur)) if cur == *id)) {
            let m = tf1("cap_skills.doctor.changed_before_remove", "path", &a);
            operation::warning(&m)?;
            failed = true;
            continue;
        }
        if let Err(e) = fs::remove_file(p) {
            let es = e.to_string();
            let m = tf2("cap_skills.doctor.remove_failed", "path", &a, "err", &es);
            operation::error(&m)?;
            failed = true;
        } else if p.symlink_metadata().is_ok() {
            failed = true;
        } else {
            removed += 1;
        }
    }
    let cnt = removed.to_string();
    dispatch::print(&tf1("cap_skills.doctor.removed_count", "count", &cnt))?;
    Ok([ExitCode::SUCCESS, ExitCode::from(5)][usize::from(failed)])
}
