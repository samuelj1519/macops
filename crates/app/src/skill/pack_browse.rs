//! Skill pack listing, detail output, and interactive TTY browser (`mo pack`).

use super::pack::{change, pack_groups, res_scopes};
use super::vercel::source_id;
use super::{Ctx, Io, Res, Scope, Skill, invocation, open_skill};
use crate::cli::{self, ObjectArgs};
use crate::terminal::{
    operation,
    picker::{self, ActionItem, Flow},
    presentation::{self, tty},
};
use crate::util::{disp, ok_or};
use crate::{app, dispatch, i18n};
use std::path::PathBuf;
use std::process::ExitCode;

pub(super) fn finish_remove(
    sc: &Scope,
    names: &[String],
    all_ag: bool,
    still_present: bool,
    code: ExitCode,
) -> ExitCode {
    if still_present {
        if !all_ag {
            let _ = operation::warning(i18n::t("cap_skills.hint_still_present_all_agents"));
        }
        return if code == ExitCode::SUCCESS {
            ExitCode::FAILURE
        } else {
            code
        };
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
            let _ = operation::warning(i18n::t("cap_skills.hint_dangling_symlinks"));
        }
    }
    code
}
pub(super) fn read_packs(target: Option<&ObjectArgs>, show: bool, ctx: Ctx<'_>) -> Res<Io> {
    let empty = ObjectArgs::default();
    let tgt = target.unwrap_or(&empty);
    let ok = (!show || tgt.id.is_some()) && tgt.id.as_deref().is_none_or(source_id);
    ok_or(ok, i18n::t("cap_skills.err_pack_source_format"))?;
    let scopes = res_scopes(tgt.scope.as_deref(), ctx)?;
    if !show && tty() {
        return Ok(browse_packs(tgt, &scopes, ctx));
    }
    let (groups, notices) = pack_groups(&scopes, tgt.manager.as_deref(), tgt.id.as_deref())?;
    Ok((|| {
        if !show && !tty() {
            let one = |((s, m, d), v): (&(String, &str, PathBuf), &Vec<Skill>)| {
                vec![s.clone(), (*m).into(), disp(d), v.len().to_string()]
            };
            let tbl: Vec<_> = groups.iter().map(one).collect();
            let hdr = [
                "cap_skills.col_source",
                "cap_skills.col_manager",
                "cap_skills.col_scope",
                "cap_skills.col_skill_count",
            ];
            if cli::output_format().emit_keys(&hdr, &tbl)? {
                return Ok(ExitCode::SUCCESS);
            }
        }
        if groups.is_empty() {
            notices.iter().try_for_each(|n| dispatch::print(n))?;
            dispatch::print(i18n::t("cap_skills.empty_packs"))?;
            return Ok(ExitCode::from(u8::from(show)));
        }
        if show && cli::output_format() == operation::OutputFormat::Json {
            let items: Vec<_> = groups
                .iter()
                .map(|((s, m, d), ms)| {
                    serde_json::json!({
                        "source": s, "manager": m, "scope": disp(d),
                        "members": ms.iter().map(|r| serde_json::json!({
                            "name": r.0, "version": r.3, "path": disp(&r.4)
                        })).collect::<Vec<_>>(),
                    })
                })
                .collect();
            return operation::emit_json(&serde_json::Value::Array(items))
                .map(|()| ExitCode::SUCCESS);
        }
        for ((s, m, d), ms) in &groups {
            let line = i18n::tf(
                "cap_skills.pack_summary_line",
                &[
                    ("source", s),
                    ("manager", m),
                    ("dir", &d.display().to_string()),
                    ("count", &ms.len().to_string()),
                ],
            );
            dispatch::print(&line)?;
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
        let pairs: Vec<_> = ms
            .iter()
            .map(|r| {
                (
                    r.0.clone(),
                    if r.3 == "—" {
                        String::new()
                    } else {
                        r.3.clone()
                    },
                )
            })
            .collect();
        let (meta, w) = (
            i18n::tf(
                "cap_skills.pack_meta",
                &[("manager", mgr), ("count", &ms.len().to_string())],
            ),
            presentation::table_width(),
        );
        let notes = presentation::aligned_members(&disp(dir), &meta, &pairs, w);
        let acts = [
            ActionItem::new(i18n::t("cap_skills.act_upgrade_pack")).key('u'),
            ActionItem::new(i18n::t("cap_skills.act_uninstall_pack"))
                .key('d')
                .danger(),
            ActionItem::new(i18n::t("cap_skills.act_agent_matrix")).key('i'),
            ActionItem::new(i18n::t("cap_skills.act_view_members")).key('m'),
            ActionItem::new(i18n::t("cap_skills.act_back")),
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
                    picker::message(
                        i18n::t("cap_skills.title_agent_matrix"),
                        &invocation::matrix(&rs, &home, w),
                    )?;
                }
                3 => {
                    let rs: Vec<_> = ms.iter().map(|r| vec![r.0.clone(), r.3.clone()]).collect();
                    let mhdr = [
                        i18n::t("cap_skills.col_skill"),
                        i18n::t("cap_skills.col_version"),
                    ];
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
    let hdr = [
        i18n::t("cap_skills.col_source"),
        i18n::t("cap_skills.col_manager"),
        i18n::t("cap_skills.col_scope"),
        i18n::t("cap_skills.col_skill_count"),
    ];
    picker::browse_table(
        i18n::t("cap_skills.title_packs"),
        &hdr,
        false,
        load,
        cell,
        open,
    )?;
    Ok(ExitCode::SUCCESS)
}
