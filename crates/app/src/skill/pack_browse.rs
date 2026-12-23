//! Skill pack listing, detail output, and interactive TTY browser (`mo pack`).
use super::change::{
    Change, Target, change_report, remove_args, update_source, upgrade_args, vercel_update_args,
};
use super::shared::{records, resolve_scopes};
use super::vercel::{display_source, exact_pack_source, source_id};
use super::{Context, GH, Io, Res, Scope, Skill, VERCEL, command, invocation, open_skill};
use crate::cli::{self, ObjectArgs};
use crate::dispatch;
use crate::i18n::{t, tf};
use crate::terminal::operation::{stop, stop_code};
use crate::terminal::picker::{self, ActionItem, Flow};
use crate::terminal::{operation, presentation, presentation::tty};
use crate::util::{disp, ok_or};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;
#[derive(Clone)]
struct Pack {
    source: String,
    manager: &'static str,
    root: PathBuf,
    members: Vec<Skill>,
}
impl Pack {
    fn cells(&self) -> Vec<String> {
        vec![
            self.source.clone(),
            self.manager.into(),
            disp(&self.root),
            self.members.len().to_string(),
        ]
    }
    fn details(&self) -> serde_json::Value {
        let row =
            |r: &Skill| serde_json::json!({"name":r.name,"version":r.version,"path":disp(&r.path)});
        let members: Vec<_> = self.members.iter().map(row).collect();
        serde_json::json!({"source":self.source,"manager":self.manager,"scope":disp(&self.root),"members":members})
    }
}
fn pack_groups(scopes: &[Scope], sel: &ObjectArgs) -> Res<(Vec<Pack>, Vec<String>)> {
    let records = records(scopes, sel.manager.as_deref(), None)?;
    let mut groups = BTreeMap::<_, Vec<Skill>>::new();
    for r in records.rows {
        if sel
            .id
            .as_deref()
            .is_none_or(|s| exact_pack_source(&r.source, s))
        {
            let key = (display_source(&r.source), r.manager, r.root.clone());
            groups.entry(key).or_default().push(r);
        }
    }
    let packs = groups
        .into_iter()
        .map(|((source, manager, root), members)| Pack {
            source,
            manager,
            root,
            members,
        })
        .collect();
    Ok((packs, records.notices))
}
const PACK_COLS: [&str; 4] = [
    "cap_skills.col_source",
    "cap_skills.col_manager",
    "cap_skills.col_scope",
    "cap_skills.col_skill_count",
];
pub(super) fn read_packs(tgt: &ObjectArgs, show: bool, ctx: Context<'_>) -> Res<Io> {
    let ok = (!show || tgt.id.is_some()) && tgt.id.as_deref().is_none_or(source_id);
    ok_or(ok, t("cap_skills.err_pack_source_format"))?;
    let (scopes, scope_notices) = resolve_scopes(tgt.scope.as_deref(), ctx)?;
    let (groups, mut notices) = pack_groups(&scopes, tgt)?;
    notices.extend(scope_notices);
    Ok((|| {
        for n in &notices {
            operation::warning(n)?;
        }
        if !show && tty() && !groups.is_empty() {
            return browse_packs(tgt, &scopes, groups, ctx);
        }
        if !show && cli::output_format() != operation::OutputFormat::Text {
            let tbl: Vec<_> = groups.iter().map(Pack::cells).collect();
            cli::output_format().emit_keys(&PACK_COLS, &tbl)?;
            return Ok(ExitCode::SUCCESS);
        }
        if groups.is_empty() {
            if cli::output_format() != operation::OutputFormat::Text {
                return stop_code(4, t("cap_skills.empty_packs"));
            }
            if !tty() {
                notices.iter().try_for_each(|n| dispatch::print(n))?;
            }
            dispatch::print(t("cap_skills.empty_packs"))?;
            return Ok(ExitCode::from(u8::from(show)));
        }
        if show && cli::output_format() != operation::OutputFormat::Text {
            let doc = serde_json::Value::Array(groups.iter().map(Pack::details).collect());
            return operation::emit_structured(&doc).map(|()| ExitCode::SUCCESS);
        }
        for Pack {
            source: s,
            manager: m,
            root: d,
            members: ms,
        } in &groups
        {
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
fn open_pack(
    pack: &Pack,
    scopes: &[Scope],
    tgt: &ObjectArgs,
    home: &std::path::Path,
    ctx: Context<'_>,
) -> std::io::Result<Flow> {
    let mut current = pack.clone();
    let mut banner = None::<String>;
    let mut reloaded = false;
    loop {
        let Pack {
            source: src,
            manager: mgr,
            root: dir,
            members: ms,
        } = &current;
        let pair = |r: &Skill| {
            let version = if r.version == "—" { "" } else { &r.version };
            (r.name.clone(), version.to_string())
        };
        let pairs: Vec<_> = ms.iter().map(pair).collect();
        let (cnt, w) = (ms.len().to_string(), presentation::table_width());
        let meta = crate::i18n::tf2("cap_skills.pack_meta", "manager", mgr, "count", &cnt);
        let mut notes = Vec::new();
        notes.extend(banner.as_deref().map(dispatch::banner_line));
        notes.extend(presentation::aligned_members(&disp(dir), &meta, &pairs, w));
        let mut names: Vec<_> = ms.iter().map(|r| r.name.clone()).collect();
        names.sort();
        let global = *dir == home.join(".agents/skills");
        let up_cmd = if *mgr == GH {
            command("gh", &upgrade_args(&names, dir))
        } else {
            command(
                "npx skills",
                &vercel_update_args(None, update_source(src, ms), !global),
            )
        };
        let mk = |k, ch| ActionItem::new(t(k)).key(ch);
        let mut acts = vec![mk("cap_skills.act_upgrade_pack", 'u').preview(up_cmd)];
        if *mgr == VERCEL {
            let args = remove_args(&names, false, global);
            acts.push(
                mk("cap_skills.act_uninstall_pack", 'd')
                    .danger()
                    .preview(command("npx skills", &args)),
            );
        }
        acts.extend([
            mk("cap_skills.act_agent_matrix", 'i'),
            mk("cap_skills.act_view_members", 'm'),
            ActionItem::new(t("cap_skills.act_back")),
        ]);
        let mut did_reload = false;
        while let Some(i) = picker::dock(&notes, &acts, src)? {
            match acts[i].key {
                Some(key @ ('u' | 'd')) => {
                    let s = ObjectArgs::of(mgr, src, &disp(dir));
                    let action = if key == 'u' {
                        Change::Upgrade
                    } else {
                        Change::Uninstall { all_agents: false }
                    };
                    let report = change_report(&s, Target::Pack, action, false, ctx)
                        .unwrap_or_else(|e| dispatch::stop_report(&e))?;
                    operation::return_if_needed(report.verified_changed.unwrap_or(false))?;
                    banner = report.banner;
                    reloaded = true;
                    did_reload = true;
                    break;
                }
                Some('i') => {
                    let rs: Vec<_> = ms.iter().collect();
                    let ls = invocation::matrix(&rs, home, w);
                    picker::message(t("cap_skills.title_agent_matrix"), &ls)?;
                }
                Some('m') => {
                    let rs: Vec<_> = ms
                        .iter()
                        .map(|r| vec![r.name.clone(), r.version.clone()])
                        .collect();
                    let mhdr = [t("cap_skills.col_skill"), t("cap_skills.col_version")];
                    if let Some(j) = picker::choose_one(&mhdr, &rs, src, 0)?
                        && open_skill(&ms[j], scopes, home, ctx)? == Flow::Reload
                    {
                        reloaded = true;
                        did_reload = true;
                        break;
                    }
                }
                _ => break,
            }
        }
        if !did_reload {
            return Ok(if reloaded { Flow::Reload } else { Flow::Stay });
        }
        let Some(fresh) = reload_pack(&current, scopes, tgt)? else {
            return Ok(Flow::Reload);
        };
        current = fresh;
    }
}
fn reload_pack(cur: &Pack, scopes: &[Scope], tgt: &ObjectArgs) -> std::io::Result<Option<Pack>> {
    let (groups, notices) = pack_groups(scopes, tgt).map_err(std::io::Error::other)?;
    for notice in notices {
        operation::warning(&notice)?;
    }
    Ok(groups
        .into_iter()
        .find(|p| p.source == cur.source && p.manager == cur.manager && p.root == cur.root))
}
fn browse_packs(tgt: &ObjectArgs, scopes: &[Scope], groups: Vec<Pack>, ctx: Context<'_>) -> Io {
    let home = match dispatch::home() {
        Ok(h) => h.path,
        Err(r) => return stop(&r),
    };
    let mut initial = Some(groups);
    let load = || {
        if let Some(groups) = initial.take() {
            return Ok(groups);
        }
        let (groups, notices) = pack_groups(scopes, tgt).map_err(std::io::Error::other)?;
        for notice in notices {
            operation::warning(&notice)?;
        }
        Ok(groups)
    };
    let open = |pack: &Pack| open_pack(pack, scopes, tgt, &home, ctx);
    let hdr = PACK_COLS.map(t);
    picker::browse_table(
        t("cap_skills.title_packs"),
        &hdr,
        false,
        load,
        Pack::cells,
        open,
    )?;
    Ok(ExitCode::SUCCESS)
}
