//! Skill pack commands (`mo pack`), shared skill and pack installation.
use super::change::{Change, Target, change};
use super::pack_browse::read_packs;
use super::shared::{Selection, check_mgr, resolve_scopes, vercel_rows};
use super::vercel::{Npx, ask_source, exact_pack_source, source_id, vercel_name};
use super::{Context, GH, Io, Res, Scope, Skill, VERCEL, hosted, install_gh, package};
use crate::cli::{ObjectArgs, PackCommand};
use crate::dispatch;
use crate::i18n::{t, tf1};
use crate::object::ObjectKey;
use crate::terminal::operation::{stop, stop_code};
use crate::terminal::{picker, presentation::tty};
use crate::util::{disp, need, ok_or, ok_t};
use std::collections::HashSet;
use std::process::ExitCode;
type Opt<'a> = Option<&'a str>;
#[derive(Clone, Copy)]
pub(super) enum Request<'a> {
    List,
    Show,
    Install {
        members: &'a [String],
        all: bool,
        preview: bool,
    },
    Change {
        action: Change,
        preview: bool,
    },
}
#[derive(Clone, Copy)]
pub(super) enum Install<'a> {
    Skill(Opt<'a>),
    Pack { members: &'a [String], all: bool },
}

pub(crate) fn run(cmd: Option<&PackCommand>, ctx: Context<'_>) -> Io {
    let Some(inner) = cmd else {
        let opts = [
            vec![t("cap_skills.scope_shared").into()],
            vec![t("cap_skills.scope_host").into()],
        ];
        let hdr = [t("cap_skills.col_scope")];
        if tty() {
            match picker::choose_one(&hdr, &opts, t("cap_skills.title_packs"), 0)? {
                Some(0) => {}
                Some(_) => return hosted::browse(),
                None => return Ok(ExitCode::SUCCESS),
            }
        }
        return read_packs(&ObjectArgs::default(), false, ctx).unwrap_or_else(|e| stop(&e));
    };
    let (tgt, request) = match inner {
        PackCommand::Native { preview, command } => {
            return super::vercel::run_native(command, *preview, ctx).unwrap_or_else(|r| stop(&r));
        }
        PackCommand::Catalog {
            source,
            manager,
            scope,
        } => {
            let go = || {
                ok_or(source_id(source), t("cap_skills.err_need_source_id"))?;
                package(manager, source, &Scope::resolve(scope, ctx)?)
            };
            return go().unwrap_or_else(|e| stop(&e));
        }
        PackCommand::List(t) => (t, Request::List),
        PackCommand::Show(t) => (t, Request::Show),
        PackCommand::Install {
            pack,
            member,
            all_members,
        } => (
            &pack.target,
            Request::Install {
                members: member,
                all: *all_members,
                preview: pack.preview,
            },
        ),
        PackCommand::Upgrade(pack) => (
            &pack.target,
            Request::Change {
                action: Change::Upgrade,
                preview: pack.preview,
            },
        ),
        PackCommand::Uninstall { pack, all_agents } => (
            &pack.target,
            Request::Change {
                action: Change::Uninstall {
                    all_agents: *all_agents,
                },
                preview: pack.preview,
            },
        ),
    };
    let sel = tgt.args.resolve();
    if let Some(host) = tgt.host {
        return hosted::run(request, host, &sel);
    }
    let res = match request {
        Request::List => read_packs(&sel, false, ctx),
        Request::Show => read_packs(&sel, true, ctx),
        Request::Install {
            members,
            all,
            preview,
        } => install_cap(&sel, Install::Pack { members, all }, preview, ctx),
        Request::Change { action, preview } => change(&sel, Target::Pack, action, preview, ctx),
    };
    res.unwrap_or_else(|e| stop(&e))
}
pub(super) fn install_cap(
    tgt: &ObjectArgs,
    request: Install<'_>,
    pv: bool,
    ctx: Context<'_>,
) -> Res<Io> {
    let prompted;
    let (src, mems, all) = match request {
        Install::Skill(source) => {
            let id = need(tgt.id.as_ref(), "cap_skills.err_need_skill_and_source")?;
            ok_t(dispatch::scalar(id), "cap_skills.err_single_skill_args")?;
            (
                need(source, "cap_skills.err_single_skill_source")?,
                std::slice::from_ref(id),
                false,
            )
        }
        Install::Pack { members, all } => {
            let src = if let Some(id) = tgt.id.as_deref() {
                id
            } else {
                prompted = ask_source(tty()).map_err(|e| e.to_string())?;
                let Some(v) = prompted.as_deref() else {
                    return Ok(Ok(ExitCode::SUCCESS));
                };
                v
            };
            (src, members, all)
        }
    };
    ok_t(source_id(src), "cap_skills.err_source_format")?;
    let chosen = tgt
        .scope
        .as_deref()
        .map(|v| Scope::resolve(v, ctx))
        .transpose()?;
    let is_proj = chosen.as_ref().is_some_and(|v| v.worktree.is_some());
    let def_m = if is_proj { GH } else { VERCEL };
    if check_mgr(tgt.manager.as_deref())?.unwrap_or(def_m) == GH {
        let sc = match chosen {
            Some(sc) => sc,
            None => Scope::resolve("user", ctx)?,
        };
        return install_gh(src, &sc, mems, all, pv);
    }
    ok_t(!is_proj, "cap_skills.err_vercel_add_user_only")?;
    ok_t(
        mems.iter().all(|n| dispatch::scalar(n)),
        "cap_skills.err_member_needs_name",
    )?;
    let pv = crate::cli::preview_only(pv);
    let ok = pv || tty() || ((!mems.is_empty() || all) && chosen.is_some());
    ok_t(ok, "cap_skills.err_non_tty_install")?;
    let scopes = match chosen {
        Some(v) => vec![v],
        None => resolve_scopes(None, ctx)?.0,
    };
    install_vercel(&scopes, src, mems, all, pv)
}
fn install_vercel(scopes: &[Scope], src: &str, mems: &[String], all: bool, pv: bool) -> Res<Io> {
    let primary = need(scopes.last(), "cap_skills.err_no_shared_scope")?;
    let npx = Npx::open(&primary.cwd.path)?;
    let mut args = ["add", src, "--agent", "codex"].map(str::to_owned).to_vec();
    args.extend(primary.worktree.is_none().then(|| "--global".into()));
    if all {
        args.extend(["--skill".into(), "*".into()]);
    } else if !mems.is_empty() {
        args.push("--skill".into());
        args.extend_from_slice(mems);
    }
    let obs = || -> Res<Vec<Skill>> {
        let mut out = Vec::new();
        let source = mems.is_empty().then_some(src);
        for sc in scopes {
            out.extend(vercel_rows(sc, Selection::Write(mems, source))?);
        }
        out.retain(|r| exact_pack_source(&r.source, src));
        Ok(out)
    };
    let before = match obs() {
        Ok(v) => v,
        Err(e) => return Ok(stop_code(4, &e)),
    };
    let dirs: Vec<_> = scopes.iter().map(|s| disp(&s.skills)).collect();
    let key = ObjectKey::new(VERCEL, src, &dirs.join(" / "));
    let hd = (
        t("cap_skills.op_install_skill"),
        &key,
        t("cap_skills.impact_shared_only"),
    );
    let op = npx.op(hd, &args, primary.worktree.is_some());
    let read = || {
        let a = obs()?;
        let names: HashSet<_> = a.iter().map(|r| &r.name).collect();
        let complete = mems.iter().all(|m| names.contains(&vercel_name(m)));
        ok_t(complete, "cap_skills.err_readback_incomplete")?;
        let c = a.len().to_string();
        Ok((a != before, tf1("cap_skills.verified_count", "count", &c)))
    };
    Ok(op.exec(pv, || npx.check().and_then(|()| obs().map(drop)), read))
}
