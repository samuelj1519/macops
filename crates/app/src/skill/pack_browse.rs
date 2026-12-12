//! Skill pack listing, detail output, and interactive TTY browser (`mo pack`).
use super::pack::{change, check_vercel_unique, observed, pack_groups, vercel_lock_path};
use super::vercel::{Npx, VERCEL_PACKAGE, exact_pack_source, native_value, read_head};
use super::vercel::{skill_name, source_id, vercel_lock_at, vercel_name};
use super::{Ctx, GH, Io, Res, Scope, Skill, VERCEL, invocation, mutation_paths, open_skill};
use crate::cli::{self, ObjectArgs};
use crate::i18n::{t, tf, tf1};
use crate::terminal::picker::{self, ActionItem, Flow};
use crate::terminal::{operation, presentation, presentation::tty};
use crate::util::{self, disp, ok_or, ok_t};
use crate::{app, dispatch, help, object::ObjectKey};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
pub(super) fn vercel_update(
    sc: &Scope,
    rows: &[Skill],
    id: &str,
    (pack, pv): (bool, bool),
) -> Res<Io> {
    ok_or(
        pack || rows.len() == 1,
        &tf1("cap_skills.err_vercel_clash", "id", id),
    )?;
    let (row, proj) = (&rows[0], sc.3.is_some());
    let src = [row.2.as_str(), id][usize::from(pack && !Path::new(id).is_absolute())];
    let chk_up = |cur: &[Skill]| -> Res {
        check_vercel_unique(sc, rows, Some(src))?;
        let mut ns: Vec<_> = rows.iter().map(|r| r.0.clone()).collect();
        for r in cur {
            if exact_pack_source(&r.2, src) && !ns.contains(&r.0) {
                ns.push(r.0.clone());
            }
        }
        mutation_paths(sc, &ns, VERCEL)
    };
    if let Err(e) = chk_up(rows) {
        return Ok(app::stop_code(4, &e));
    }
    let sl = crate::i18n::pick(proj, "cap_skills.scope_user", "cap_skills.scope_project");
    let flag = ["--global", "--project"][usize::from(proj)];
    let target = [row.0.as_str(), src][usize::from(pack)];
    let mut args = vec!["update".into()];
    if !pack {
        ok_t(native_value(&row.0), "cap_skills.err_invalid_skill_name")?;
        args.push(row.0.clone());
    }
    ok_t(native_value(src), "cap_skills.err_invalid_source")?;
    args.extend([flag.into(), "--source".into(), src.into()]);
    if !pv && !tty() {
        let q = util::shell_arg(&sc.2.path.to_string_lossy());
        let cwd = if proj {
            format!("cd -- {q} && ")
        } else {
            String::new()
        };
        let qa: Vec<_> = args.iter().map(|a| util::shell_arg(a)).collect();
        let note = help::vercel_update_scope();
        let msg = tf1("cap_skills.vercel_update_not_started", "note", note);
        let cmd = format!("{cwd}npx {VERCEL_PACKAGE} {}", qa.join(" "));
        return Ok(operation::native_required(&msg, &cmd).map(|()| ExitCode::FAILURE));
    }
    if !pv {
        let pg = [
            format!("{target} · {sl} · {}", sc.1.display()),
            help::vercel_update_scope().into(),
        ];
        let act = [ActionItem::new(t("cap_skills.act_vercel_native_upgrade"))];
        let picked = picker::dock(&pg, &act, t("cap_skills.title_upgrade_mode"));
        if picked.map_err(|e| e.to_string())?.is_none() {
            return Ok(Ok(ExitCode::SUCCESS));
        }
    }
    let npx = Npx::open(&sc.2.path)?;
    let key = ObjectKey::new(VERCEL, target, &format!("{sl} · {}", sc.2.path.display()));
    let hd = (
        t("cap_skills.native_op_title"),
        &key,
        t("cap_skills.native_op_impact"),
    );
    Ok(npx.op(hd, &args, true).run_native(pv, || {
        npx.check()?;
        let cur = observed(sc, VERCEL)?;
        chk_up(&cur)?;
        let ok = rows.iter().all(|r| cur.contains(r));
        ok_t(ok, "cap_skills.err_install_record_changed")
    }))
}
pub(super) fn check_vercel_collisions(
    sc: &Scope,
    src: Option<&str>,
    names: &[String],
    req: bool,
) -> Res {
    let (base, lock) = vercel_lock_path(sc)?;
    let recs = vercel_lock_at(&base, &lock)?;
    let mut targets: Vec<_> = names.iter().map(|n| vercel_name(n)).collect();
    if let Some(s) = src {
        for (k, v) in &recs {
            if util::jstr(v, "source").is_some_and(|vs| exact_pack_source(vs, s)) {
                targets.push(vercel_name(k));
            }
        }
    }
    for name in targets {
        let n = recs.keys().filter(|k| vercel_name(k) == name).count();
        let bad = if req {
            vercel_name(&name) != name || n != 1
        } else {
            n > 1
        };
        ok_or(
            !bad,
            &tf1("cap_skills.err_vercel_name_collision", "name", &name),
        )?;
    }
    Ok(())
}
pub(super) fn scan_disk_blocking(
    sc: &Scope,
    wanted: &[String],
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
        let hit = |txt: &str| {
            let sn = skill_name(txt);
            wanted
                .iter()
                .any(|w| fname.eq_ignore_ascii_case(w) || sn.as_deref() == Some(w))
        };
        match mf.metadata() {
            Err(err) if super::doctor::is_dangling_err(&err) => {}
            Err(err) => out.push(format!("{} · {err}", disp(&mf))),
            Ok(m) if m.is_file() && !rows.iter().any(|r| r.4 == p) => match read_head(&mf) {
                Err(err) => out.push(format!("{} · {err}", disp(&mf))),
                Ok(txt) if hit(&txt) => {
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
        if names.iter().any(|n| {
            matches!(
                super::doctor::symlink_status(&claude_sk.join(n)),
                Some(Ok(_))
            )
        }) {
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
                let row =
                    |r: &Skill| serde_json::json!({"name":r.0,"version":r.3,"path":disp(&r.4)});
                let mems: Vec<_> = ms.iter().map(row).collect();
                serde_json::json!({"source":s,"manager":m,"scope":disp(d),"members":mems})
            };
            let doc = serde_json::Value::Array(groups.iter().map(one).collect());
            return operation::emit_json(&doc).map(|()| ExitCode::SUCCESS);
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
        let meta = crate::i18n::tf2("cap_skills.pack_meta", "manager", mgr, "count", &cnt);
        let notes = presentation::aligned_members(&disp(dir), &meta, &pairs, w);
        let qm: Vec<_> = ms.iter().map(|r| util::shell_arg(&r.0)).collect();
        let (qsrc, qdir) = (util::shell_arg(src), util::shell_arg(&disp(dir)));
        let (is_u, joined) = (*dir == home.join(".agents/skills"), qm.join(" "));
        let up_cmd = if *mgr == GH {
            format!("gh skill update {joined} --dir {qdir}")
        } else {
            let f = ["--project", "--global"][usize::from(is_u)];
            format!("npx skills update {f} --source {qsrc}")
        };
        let mk = |k, ch| ActionItem::new(t(k)).key(ch);
        let mut rm = mk("cap_skills.act_uninstall_pack", 'd').danger();
        if *mgr != GH {
            let g = ["", " --global"][usize::from(is_u)];
            rm = rm.preview(format!("npx skills remove {joined} --agent codex{g}"));
        }
        let acts = [
            mk("cap_skills.act_upgrade_pack", 'u').preview(up_cmd),
            rm,
            mk("cap_skills.act_agent_matrix", 'i'),
            mk("cap_skills.act_view_members", 'm'),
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
