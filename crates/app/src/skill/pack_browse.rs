//! Skill pack listing, detail output, and interactive TTY browser (`mo pack`).

use super::pack::{change, pack_groups, vercel_lock_path};
use super::vercel::{read_head, skill_name, source_id, vercel_lock_at, vercel_name};
use super::{Ctx, Io, Res, Scope, Skill, invocation, open_skill};
use crate::cli::{self, ObjectArgs};
use crate::i18n::{t, tf, tf1};
use crate::terminal::{
    operation,
    picker::{self, ActionItem, Flow},
    presentation::{self, tty},
};
use crate::util::{self, disp, ok_or};
use crate::{app, dispatch};
use std::path::PathBuf;
use std::process::ExitCode;

pub(super) fn scan_disk_blocking(
    sc: &Scope,
    id: Option<&str>,
    rows: &[Skill],
    out: &mut Vec<String>,
) {
    let entries = match util::read_dir_checked(&sc.1) {
        Ok(Some(es)) => es,
        Ok(None) => return,
        Err(e) => return out.push(format!("{} · {e}", disp(&sc.1))),
    };
    for e in entries {
        let (p, fname) = (e.path(), e.file_name().to_string_lossy().into_owned());
        if let Err(err) = p.symlink_metadata() {
            out.push(format!("{} · {err}", disp(&p)));
            continue;
        }
        let mf = p.join("SKILL.md");
        match mf.metadata() {
            Err(err) if super::doctor::is_dangling_err(&err) => {}
            Err(err) => out.push(format!("{} · {err}", disp(&mf))),
            Ok(m) if m.is_file() && !rows.iter().any(|r| r.4 == p) => match read_head(&mf) {
                Err(err) => out.push(format!("{} · {err}", disp(&mf))),
                Ok(txt)
                    if id.is_some_and(|w| {
                        fname.eq_ignore_ascii_case(w) || skill_name(&txt).as_deref() == Some(w)
                    }) =>
                {
                    out.push(format!("{} · {}", disp(&p), t("skill.unverified")));
                }
                Ok(_) => {}
            },
            Ok(_) => {}
        }
    }
}
pub(super) fn read_removed_group(sc: &Scope, first: &[Skill]) -> Res<(bool, bool, String)> {
    let (base, lock) = vercel_lock_path(sc)?;
    let (tr, mut rem) = (vercel_lock_at(&base, &lock)?, Vec::new());
    for r in first {
        if util::present(&r.4)? {
            rem.push(r.0.as_str());
        } else {
            let gone = !tr.keys().any(|n| vercel_name(n) == r.0);
            ok_or(gone, t("cap_skills.err_native_record_remains"))?;
        }
    }
    let msg = if rem.is_empty() {
        t("cap_skills.all_removed").into()
    } else {
        let ns = rem.join(t("cap_skills.list_sep"));
        tf1("cap_skills.still_present", "names", &ns)
    };
    Ok((rem.len() != first.len(), !rem.is_empty(), msg))
}

pub(super) fn finish_remove(
    sc: &Scope,
    names: &[String],
    all_ag: bool,
    still_present: bool,
    code: ExitCode,
) -> ExitCode {
    if still_present {
        if !all_ag {
            let _ = operation::warning(t("cap_skills.hint_still_present_all_agents"));
        }
        return [code, ExitCode::FAILURE][usize::from(code == ExitCode::SUCCESS)];
    }
    if code == ExitCode::SUCCESS {
        let claude_sk = sc.0.path.join(".claude/skills");
        let has_dangling = names.iter().any(|n| {
            let p = claude_sk.join(n);
            p.symlink_metadata().is_ok_and(|m| m.is_symlink())
                && p.metadata()
                    .is_err_and(|e| super::doctor::is_dangling_err(&e))
        });
        if has_dangling {
            let _ = operation::warning(t("cap_skills.hint_dangling_symlinks"));
        }
    }
    code
}
const PACK_COLS: [&str; 4] = [
    "cap_skills.col_source",
    "cap_skills.col_manager",
    "cap_skills.col_scope",
    "cap_skills.col_skill_count",
];
pub(super) fn read_packs(target: Option<&ObjectArgs>, show: bool, ctx: Ctx<'_>) -> Res<Io> {
    let empty = ObjectArgs::default();
    let tgt = target.unwrap_or(&empty);
    let ok = (!show || tgt.id.is_some()) && tgt.id.as_deref().is_none_or(source_id);
    ok_or(ok, t("cap_skills.err_pack_source_format"))?;
    let (scopes, scope_notices) = super::pack::res_scopes_checked(tgt.scope.as_deref(), ctx)?;
    if !show && tty() {
        return Ok(browse_packs(tgt, &scopes, ctx));
    }
    let (groups, mut notices) = pack_groups(&scopes, tgt.manager.as_deref(), tgt.id.as_deref())?;
    notices.extend(scope_notices);
    Ok((|| {
        for n in &notices {
            operation::warning(n)?;
        }
        if !show && !tty() {
            let one = |((s, m, d), v): (&(String, &str, PathBuf), &Vec<Skill>)| {
                vec![s.clone(), (*m).into(), disp(d), v.len().to_string()]
            };
            let tbl: Vec<_> = groups.iter().map(one).collect();
            if cli::output_format().emit_keys(&PACK_COLS, &tbl)? {
                return Ok(ExitCode::SUCCESS);
            }
        }
        if groups.is_empty() {
            if cli::output_format() == operation::OutputFormat::Json {
                return if show {
                    app::stop_code(4, t("cap_skills.empty_packs"))
                } else {
                    Ok(ExitCode::SUCCESS)
                };
            }
            notices.iter().try_for_each(|n| dispatch::print(n))?;
            dispatch::print(t("cap_skills.empty_packs"))?;
            return Ok(ExitCode::from(u8::from(show)));
        }
        if show && cli::output_format() == operation::OutputFormat::Json {
            let one = |((s, m, d), ms): (&(String, &str, PathBuf), &Vec<Skill>)| {
                let mems: Vec<_> = ms
                    .iter()
                    .map(|r| serde_json::json!({"name": r.0, "version": r.3, "path": disp(&r.4)}))
                    .collect();
                serde_json::json!({"source": s, "manager": m, "scope": disp(d), "members": mems})
            };
            let items: Vec<_> = groups.iter().map(one).collect();
            return operation::emit_json(&serde_json::Value::Array(items))
                .map(|()| ExitCode::SUCCESS);
        }
        for ((s, m, d), ms) in &groups {
            let (ds, cnt) = (disp(d), ms.len().to_string());
            let vs = [
                ("source", s.as_str()),
                ("manager", *m),
                ("dir", &ds),
                ("count", &cnt),
            ];
            dispatch::print(&tf("cap_skills.pack_summary_line", &vs))?;
            if show {
                ms.iter().try_for_each(|r| dispatch::print(&r.line()))?;
            }
        }
        Ok(ExitCode::SUCCESS)
    })())
}
fn browse_packs(tgt: &ObjectArgs, scopes: &[Scope], ctx: Ctx<'_>) -> Io {
    let home = match dispatch::home() {
        Ok(h) => h.path,
        Err(r) => return app::stop(&r),
    };
    let load = || {
        let gs = pack_groups(scopes, tgt.manager.as_deref(), tgt.id.as_deref());
        Ok(gs.map_or_else(|_| Vec::new(), |(g, _)| g.into_iter().collect()))
    };
    let cell = |((s, m, d), v): &((String, &str, PathBuf), Vec<Skill>)| {
        vec![s.clone(), (*m).into(), disp(d), v.len().to_string()]
    };
    let open = |((src, mgr, dir), ms): &((String, &str, PathBuf), Vec<Skill>)| {
        let pair = |r: &Skill| {
            (
                r.0.clone(),
                if r.3 == "—" {
                    String::new()
                } else {
                    r.3.clone()
                },
            )
        };
        let pairs: Vec<_> = ms.iter().map(pair).collect();
        let (cnt, w) = (ms.len().to_string(), presentation::table_width());
        let meta = tf("cap_skills.pack_meta", &[("manager", mgr), ("count", &cnt)]);
        let notes = presentation::aligned_members(&disp(dir), &meta, &pairs, w);
        let acts = [
            ActionItem::new(t("cap_skills.act_upgrade_pack")).key('u'),
            ActionItem::new(t("cap_skills.act_uninstall_pack"))
                .key('d')
                .danger(),
            ActionItem::new(t("cap_skills.act_agent_matrix")).key('i'),
            ActionItem::new(t("cap_skills.act_view_members")).key('m'),
            ActionItem::new(t("cap_skills.act_back")),
        ];
        while let Some(i) = picker::dock(&notes, &acts, src)? {
            match i {
                0 | 1 => {
                    let s = ObjectArgs::of(mgr, src, &disp(dir));
                    let c = change(&s, (true, i == 1, false, false), ctx)
                        .unwrap_or_else(|e| app::stop(&e))?;
                    operation::return_if_needed(c == ExitCode::SUCCESS)?;
                    return Ok(Flow::Reload);
                }
                2 => {
                    let rs: Vec<_> = ms.iter().collect();
                    let ls = invocation::matrix(&rs, &home, w);
                    picker::message(t("cap_skills.title_agent_matrix"), &ls)?;
                }
                3 => {
                    let rs: Vec<_> = ms.iter().map(|r| vec![r.0.clone(), r.3.clone()]).collect();
                    let mhdr = [t("cap_skills.col_skill"), t("cap_skills.col_version")];
                    if let Some(j) = picker::choose_one(&mhdr, &rs, src, 0)?
                        && open_skill(&ms[j], &home, ctx)? == Flow::Reload
                    {
                        return Ok(Flow::Reload);
                    }
                }
                _ => break,
            }
        }
        Ok(Flow::Stay)
    };
    let hdr = PACK_COLS.map(t);
    picker::browse_table(t("cap_skills.title_packs"), &hdr, false, load, cell, open)?;
    Ok(ExitCode::SUCCESS)
}
