//! Explicit user-level packs installed by Skills CLI into one host's skill directory.
use super::vercel::{Npx, ask_source, display_source, exact_pack_source, source_id};
use super::vercel::{vercel_lock_at, vercel_name};
use super::{Io, Res, Skill, VERCEL, invocation};
use crate::cli::{self, PackCommand, PackHost, PackTarget};
use crate::dispatch::{self, Identity, Operation};
use crate::i18n::{t, tf, tf1};
use crate::terminal::picker::{self, ActionItem};
use crate::terminal::{operation, presentation};
use crate::util::{disp, jstr, ok_or, present};
use crate::{app, object::ObjectKey};
use serde_json::Value;
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::{fs, process::ExitCode, time::UNIX_EPOCH};
const HOSTS: [PackHost; 4] = [
    PackHost::Claude,
    PackHost::Agy,
    PackHost::Continue,
    PackHost::Windsurf,
];
#[derive(Clone, Copy, PartialEq, Eq)]
enum Act {
    Install,
    Refresh,
    Remove,
}
struct Host(PackHost, Identity, PathBuf);
type SMap = BTreeMap<String, String>;
#[derive(PartialEq, Eq)]
struct Snap(BTreeMap<String, Value>, SMap, BTreeSet<String>);
fn meta(k: PackHost) -> (&'static str, &'static str, &'static str) {
    match k {
        PackHost::Claude => ("Claude Code", "claude-code", ".claude"),
        PackHost::Agy => ("Antigravity", "antigravity-cli", ".gemini/config"),
        PackHost::Continue => ("Continue", "continue", ".continue"),
        PackHost::Windsurf => ("Windsurf", "windsurf", ".codeium/windsurf"),
    }
}
impl Host {
    fn select(kind: PackHost) -> Res<Self> {
        let home = dispatch::home()?;
        let config = home.path.join(meta(kind).2);
        let ok_s = config.to_str().is_some_and(|v| v == v.trim());
        ok_or(ok_s, t("hosted_pack.err_host_dir_whitespace"))?;
        let host = Self(kind, home, config);
        host.boundary()?;
        Ok(host)
    }
    fn skills(&self) -> PathBuf {
        self.2.join("skills")
    }
    fn boundary(&self) -> Res {
        for d in [self.skills(), self.2.join(".local/state")] {
            dispatch::path_chain(&self.1.path, &d)?;
            if present(&d)? {
                Identity::directory(&d)?;
            }
        }
        Ok(())
    }
    fn snap(&self, src: Option<&str>) -> Res<Snap> {
        self.boundary()?;
        let lock = self.2.join(".local/state/skills/.skill-lock.json");
        let recs = vercel_lock_at(&self.1.path, &lock)?;
        let (mut inst, mut unv) = (BTreeMap::new(), BTreeSet::new());
        for (rec, row) in &recs {
            let Some(s) = jstr(row, "source") else {
                unv.insert(vercel_name(rec));
                continue;
            };
            if !src.is_none_or(|w| exact_pack_source(s, w)) {
                continue;
            }
            let name = vercel_name(rec);
            let dir = self.skills().join(&name);
            let mf = dir.join("SKILL.md");
            dispatch::path_chain(&self.1.path, &mf)?;
            if present(&mf)? && mf.is_file() {
                if !belongs(&dir, row) {
                    unv.insert(name);
                } else if inst.insert(name.clone(), display_source(s)).is_some() {
                    return Err(tf1("hosted_pack.err_dir_collision", "name", &name));
                }
            }
        }
        for n in &unv {
            inst.remove(n);
        }
        Ok(Snap(recs, inst, unv))
    }
    fn check_remove(&self, names: &[String]) -> Res {
        for n in names {
            let sh = self.1.path.join(".agents/skills").join(n);
            dispatch::path_chain(&self.1.path, &sh)?;
            let msg = tf1("hosted_pack.err_shared_skill_exists", "path", &disp(&sh));
            ok_or(!present(&sh)?, &msg)?;
        }
        Ok(())
    }
    fn md_map(&self, s: &Snap) -> Res<BTreeMap<String, Vec<u8>>> {
        s.1.keys()
            .map(|n| {
                let p = self.skills().join(n).join("SKILL.md");
                fs::read(&p)
                    .map(|b| (n.clone(), b))
                    .map_err(|e| format!("{} · {e}", disp(&p)))
            })
            .collect()
    }
    fn read_removed(&self, ms: &[String]) -> Res<(bool, bool, String)> {
        let mut rem = Vec::new();
        for n in ms {
            let p = self.skills().join(n);
            dispatch::path_chain(&self.1.path, &p)?;
            if present(&p)? {
                rem.push(n.as_str());
            }
        }
        let msg = if rem.is_empty() {
            t("hosted_pack.all_removed").into()
        } else {
            let ns = rem.join(t("hosted_pack.list_sep"));
            tf1("hosted_pack.still_kept", "names", &ns)
        };
        Ok((rem.len() != ms.len(), !rem.is_empty(), msg))
    }
    fn check_unique(s: &Snap) -> Res {
        for n in s.1.keys() {
            let cnt = s.0.keys().filter(|k| vercel_name(k) == *n).count();
            let msg = tf1("hosted_pack.err_skill_not_unique", "name", n);
            ok_or(dispatch::scalar(n) && cnt == 1, &msg)?;
        }
        Ok(())
    }
    fn prepare(&self, act: Act, src: &str, pv: bool) -> Res<Io> {
        let pv = cli::preview_only(pv);
        ok_or(source_id(src), t("hosted_pack.err_pack_source_format"))?;
        let before = self.snap(Some(src))?;
        let ok = act == Act::Install || (before.2.is_empty() && !before.1.is_empty());
        ok_or(ok, t("hosted_pack.err_unverified_members"))?;
        Self::check_unique(&before)?;
        let mut ms = Vec::new();
        if act == Act::Remove {
            ms.extend(before.1.keys().cloned());
            self.check_remove(&ms)?;
        }
        let mut npx = Npx::open(&self.1.path)?;
        if self.0 == PackHost::Claude {
            npx.0
                .env
                .insert("CLAUDE_CONFIG_DIR".into(), self.2.clone().into_os_string());
        }
        let state_dir = self.2.join(".local/state").into_os_string();
        npx.0.env.insert("XDG_STATE_HOME".into(), state_dir);
        let (lbl, agent, _) = meta(self.0);
        let mut args = match act {
            Act::Remove => [vec!["remove".into()], ms.clone()].concat(),
            _ => vec!["add".into(), src.into()],
        };
        args.extend(["--global", "--agent", agent].map(str::to_owned));
        if act != Act::Remove {
            args.extend(["--skill", "*", "--copy"].map(str::to_owned));
        }
        let key = ObjectKey::new("skills", src, &disp(&self.skills()));
        let ks = [
            "hosted_pack.act_install_pack",
            "hosted_pack.act_refresh_pack",
            "hosted_pack.act_uninstall_pack",
        ];
        let action = t(ks[act as usize]);
        let imp = format!("{lbl} · {action}");
        let env: &[&str] = &["PATH", "CLAUDE_CONFIG_DIR", "XDG_STATE_HOME"];
        let op = Operation::new(
            (action, &key, &imp),
            (&npx.0, &npx.2.cwd, &args),
            (false, env),
        );
        let before_md = if pv || act == Act::Remove {
            BTreeMap::new()
        } else {
            self.md_map(&before)?
        };
        let still_kept = Cell::new(false);
        let read = || {
            let after = self.snap(Some(src))?;
            if act == Act::Remove {
                let (chg, kept, msg) = self.read_removed(&ms)?;
                still_kept.set(kept);
                return Ok((chg, msg));
            }
            let lost = before.1.keys().any(|n| !after.1.contains_key(n));
            if !after.2.is_empty() || (act == Act::Refresh && lost) {
                return Err(t("hosted_pack.err_unverified_members").into());
            }
            Self::check_unique(&after)?;
            let after_md = self.md_map(&after)?;
            let ks: Vec<_> = after.1.keys().cloned().collect();
            let msg = if ks.is_empty() {
                t("hosted_pack.no_host_skills_read").into()
            } else {
                let ns = ks.join(t("hosted_pack.list_sep"));
                tf1("hosted_pack.current_skills", "names", &ns)
            };
            Ok((after.1 != before.1 || after_md != before_md, msg))
        };
        let check = || {
            npx.check()?;
            ok_or(
                self.snap(Some(src))? == before,
                t("hosted_pack.err_host_changed"),
            )?;
            self.check_remove(&ms)
        };
        Ok(op.exec(pv, check, read).map(|code| {
            let fail = !pv && act == Act::Remove && still_kept.get() && code == ExitCode::SUCCESS;
            if fail { ExitCode::FAILURE } else { code }
        }))
    }
    fn groups(&self, src: Option<&str>) -> Res<BTreeMap<String, Vec<String>>> {
        let snap = self.snap(src)?;
        let mut out = BTreeMap::<String, Vec<String>>::new();
        for (n, v) in snap.1.into_iter().filter(|(n, _)| !snap.2.contains(n)) {
            out.entry(v).or_default().push(n);
        }
        Ok(out)
    }
}
fn belongs(dir: &Path, row: &Value) -> bool {
    let upd = jstr(row, "updatedAt").and_then(iso_utc_ms);
    let cr = fs::symlink_metadata(dir).and_then(|m| m.created()).ok();
    let born = cr
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis());
    born.zip(upd).is_some_and(|(b, u)| b <= u + 1)
}
pub(crate) fn iso_utc_ms(date: &str) -> Option<u128> {
    let b = date.as_bytes();
    if b.len() != 24 || [4, 7, 10, 13, 16, 19, 23].map(|i| b[i]) != *b"--T::.Z" {
        return None;
    }
    let n = |lo, hi| {
        b[lo..hi].iter().try_fold(0_u64, |acc, d| {
            d.is_ascii_digit().then(|| acc * 10 + u64::from(d - b'0'))
        })
    };
    let (yr, mo, dy) = (n(0, 4)?, n(5, 7)?, n(8, 10)?);
    let (hr, mn, sc) = (n(11, 13)?, n(14, 16)?, n(17, 19)?);
    let leap = yr.is_multiple_of(4) && (!yr.is_multiple_of(100) || yr.is_multiple_of(400));
    let feb = 28 + u64::from(leap);
    let md = [31, feb, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let idx = usize::try_from(mo.checked_sub(1)?).ok()?;
    if yr < 1970 || dy == 0 || dy > *md.get(idx)? || hr > 23 || mn > 59 || sc > 59 {
        return None;
    }
    let lp = |x: u64| x / 4 - x / 100 + x / 400;
    let days = (yr - 1970) * 365 + lp(yr - 1) - lp(1969) + md[..idx].iter().sum::<u64>() + dy - 1;
    let ms = (((days * 24 + hr) * 60 + mn) * 60 + sc) * 1000 + n(20, 23)?;
    Some(u128::from(ms))
}
fn show(host: &Host, src: Option<&str>, detail: bool) -> Io {
    let groups = match host.groups(src) {
        Ok(g) => g,
        Err(r) => return app::stop(&r),
    };
    let sdir = disp(&host.skills());
    let hdr = [
        "hosted_pack.col_source",
        "hosted_pack.col_host_dir",
        "hosted_pack.col_skill_count",
    ];
    if !detail && !presentation::tty() {
        let rows: Vec<_> = groups
            .iter()
            .map(|(s, m)| vec![s.clone(), sdir.clone(), m.len().to_string()])
            .collect();
        if cli::output_format().emit_keys(&hdr, &rows)? {
            return Ok(ExitCode::SUCCESS);
        }
    }
    if groups.is_empty() {
        if detail {
            return app::stop(t("hosted_pack.err_pack_not_found"));
        }
        return dispatch::print(t("hosted_pack.empty_packs")).map(|()| ExitCode::SUCCESS);
    }
    if detail && cli::output_format() == operation::OutputFormat::Json {
        let one = |(src, ms): (&String, &Vec<String>)| serde_json::json!({"source": src, "host_dir": sdir, "members": ms});
        let items: Vec<_> = groups.iter().map(one).collect();
        return operation::emit_json(&serde_json::Value::Array(items)).map(|()| ExitCode::SUCCESS);
    }
    for (src, ms) in groups {
        let c = ms.len().to_string();
        let vs = [("source", src.as_str()), ("dir", &sdir), ("count", &c)];
        dispatch::print(&tf("hosted_pack.pack_summary_line", &vs))?;
        if detail {
            ms.iter()
                .try_for_each(|n| dispatch::print(&tf1("hosted_pack.member_line", "member", n)))?;
        }
    }
    Ok(ExitCode::SUCCESS)
}
pub(super) fn run(cmd: &PackCommand, target: &PackTarget) -> Io {
    let sel = target.args.resolve();
    let err = t("hosted_pack.err_host_pack_scope");
    if sel.manager.as_deref().is_some_and(|m| m != "skills") {
        return app::stop(err);
    }
    let kind = target.host.unwrap_or(PackHost::Claude);
    let host = match Host::select(kind) {
        Ok(h) => h,
        Err(r) => return app::stop(&r),
    };
    let sc_ok = |s: &str| matches!(s, "user" | "global") || s == disp(&host.skills());
    if sel.scope.as_deref().is_some_and(|s| !sc_ok(s)) {
        return app::stop(err);
    }
    if matches!(cmd, PackCommand::List(_)) {
        return show(&host, sel.id.as_deref(), false);
    }
    let Some(src) = sel.id.as_deref().filter(|s| source_id(s)) else {
        return app::stop(t("hosted_pack.err_need_pack_source"));
    };
    let go = |act, pv| host.prepare(act, src, pv).unwrap_or_else(|r| app::stop(&r));
    match cmd {
        PackCommand::Install { pack, member, .. } if member.is_empty() => {
            go(Act::Install, pack.preview)
        }
        PackCommand::Install { .. } => app::stop(t("hosted_pack.err_host_install_full_pack")),
        PackCommand::Upgrade(w) => go(Act::Refresh, w.preview),
        PackCommand::Uninstall { pack, .. } => go(Act::Remove, pack.preview),
        PackCommand::Show(_) | PackCommand::List(_) => show(&host, Some(src), true),
        PackCommand::Catalog { .. } | PackCommand::Native { .. } => Ok(ExitCode::SUCCESS),
    }
}
pub(super) fn browse() -> Io {
    let tbl: Vec<_> = HOSTS.iter().map(|&k| vec![meta(k).0.into()]).collect();
    let host_hdr = [t("hosted_pack.col_host")];
    let Some(idx) = picker::choose_one(&host_hdr, &tbl, t("hosted_pack.title_select_host"), 0)?
    else {
        return Ok(ExitCode::SUCCESS);
    };
    let host = match Host::select(HOSTS[idx]) {
        Ok(h) => h,
        Err(r) => return app::stop(&r),
    };
    let go = |act, src: &str| {
        let code = host
            .prepare(act, src, false)
            .unwrap_or_else(|r| app::stop(&r))?;
        operation::return_if_needed(code == ExitCode::SUCCESS)
    };
    loop {
        let gs: Vec<_> = match host.groups(None) {
            Ok(g) => g.into_iter().collect(),
            Err(r) => return app::stop(&r),
        };
        let one = |(s, m): &(String, Vec<String>)| {
            vec![
                s.clone(),
                tf1("hosted_pack.skill_count", "count", &m.len().to_string()),
            ]
        };
        let mut rows: Vec<_> = gs.iter().map(one).collect();
        rows.push(vec![
            t("hosted_pack.row_install_pack").into(),
            disp(&host.skills()),
        ]);
        let pack_hdr = [t("hosted_pack.col_source"), t("hosted_pack.col_members")];
        let Some(pick) = picker::choose_one(&pack_hdr, &rows, meta(host.0).0, 0)? else {
            return Ok(ExitCode::SUCCESS);
        };
        if pick == gs.len() {
            if let Some(src) = ask_source(true)? {
                go(Act::Install, &src)?;
            }
            continue;
        }
        let ((src, ms), sd) = (&gs[pick], host.skills());
        let pairs: Vec<_> = ms.iter().map(|m| (m.clone(), String::new())).collect();
        let ml = tf1("hosted_pack.pack_meta", "count", &ms.len().to_string());
        let w = presentation::table_width();
        let notes = presentation::aligned_members(&disp(&sd), &ml, &pairs, w);
        let (agent, qsrc) = (meta(host.0).1, crate::util::shell_arg(src));
        let qm: Vec<_> = ms.iter().map(|m| crate::util::shell_arg(m)).collect();
        let ref_cmd = format!("npx skills add {qsrc} --global --agent {agent} --skill '*' --copy");
        let rm_cmd = format!(
            "npx skills remove {} --global --agent {agent}",
            qm.join(" ")
        );
        let mk = |k, ch| ActionItem::new(t(k)).key(ch);
        let mut acts = vec![
            mk("hosted_pack.act_refresh_pack", 'u').preview(ref_cmd),
            mk("hosted_pack.act_uninstall_pack", 'd')
                .danger()
                .preview(rm_cmd),
        ];
        let agy = (host.0 == PackHost::Agy).then(|| {
            acts.push(mk("hosted_pack.act_agy_status", 'i'));
            acts.len() - 1
        });
        acts.push(ActionItem::new(t("hosted_pack.act_back")));
        match picker::dock(&notes, &acts, src)? {
            Some(0) => go(Act::Refresh, src)?,
            Some(1) => go(Act::Remove, src)?,
            Some(j) if Some(j) == agy => {
                let s = display_source(src);
                let sk: Vec<_> = ms
                    .iter()
                    .map(|n| Skill::new(n.clone(), VERCEL, s.clone(), (sd.join(n), sd.clone())))
                    .collect();
                let refs: Vec<_> = sk.iter().collect();
                picker::message(
                    t("hosted_pack.title_agy_status"),
                    &invocation::matrix(&refs, &host.1.path, w),
                )?;
            }
            _ => {}
        }
    }
}
