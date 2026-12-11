//! Explicit user-level packs installed by Skills CLI into one host's skill directory.

use super::{Io, Res, Skill, VERCEL};
use crate::cap::{
    Npx, ask_source, display_source, exact_pack_source, selector, vercel_lock_at, vercel_name,
};
use crate::claude_ranges::{DEFAULT_PROFILE_NAME, Ranges, profile_name_matches};
use crate::cli::{self, CapSkillTarget, CapSkills, PackHost};
use crate::dispatch::{self, Identity, Operation};
use crate::skill::{invocation, source_id};
use crate::terminal::picker::{self, ActionItem};
use crate::terminal::{operation, presentation};
use crate::util::{canon_or, disp, jstr, ok_or, present};
use crate::{app, object::ObjectKey};
use serde_json::Value;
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
    fn select(kind: PackHost, prof: Option<&str>) -> Res<Option<Self>> {
        let home = dispatch::home()?;
        let ok_p = kind == PackHost::Claude || prof.is_none();
        ok_or(ok_p, "--profile 用于选择 Claude 配置。")?;
        let config = if kind == PackHost::Claude {
            let Some(c) = claude_config(&home.path, prof)? else {
                return Ok(None);
            };
            c
        } else {
            home.path.join(meta(kind).2)
        };
        let ok_s = config.to_str().is_some_and(|v| v == v.trim());
        ok_or(ok_s, "宿主目录含首尾空白。")?;
        let host = Self(kind, home, config);
        host.boundary()?;
        Ok(Some(host))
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
            let Some(s) =
                jstr(row, "source").filter(|s| src.is_none_or(|w| exact_pack_source(s, w)))
            else {
                continue;
            };
            let name = vercel_name(rec);
            let dir = self.skills().join(&name);
            let mf = dir.join("SKILL.md");
            dispatch::path_chain(&self.1.path, &mf)?;
            if present(&mf)? && mf.is_file() {
                if !belongs(&dir, row) {
                    unv.insert(name);
                } else if inst.insert(name.clone(), display_source(s)).is_some() {
                    return Err(format!("多个技能指向同一目录 · {name}"));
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
            let msg = format!("同名共享技能位于 {}。", sh.display());
            ok_or(!present(&sh)?, &msg)?;
        }
        Ok(())
    }
    fn prepare(&self, act: Act, src: &str, pv: bool) -> Res<Io> {
        ok_or(source_id(src), "能力包用 OWNER/REPO 或本地绝对目录指定。")?;
        let before = self.snap(Some(src))?;
        let ok = act == Act::Install || (before.2.is_empty() && !before.1.is_empty());
        ok_or(ok, "无法确认该来源的已安装成员。")?;
        let mut ms = Vec::new();
        if act == Act::Remove {
            for n in before.1.keys() {
                let cnt = before.0.keys().filter(|k| vercel_name(k) == *n).count();
                let msg = format!("无法唯一指定技能 · {n}");
                ok_or(dispatch::scalar(n) && cnt == 1, &msg)?;
                ms.push(n.clone());
            }
            self.check_remove(&ms)?;
        }
        let mut npx = Npx::open(&self.1.path)?;
        if self.0 == PackHost::Claude {
            let dir = self.2.clone().into_os_string();
            npx.0.env.insert("CLAUDE_CONFIG_DIR".into(), dir);
        }
        let st = self.2.join(".local/state").into_os_string();
        npx.0.env.insert("XDG_STATE_HOME".into(), st);
        let (lbl, agent, _) = meta(self.0);
        let mut args = if act == Act::Remove {
            let mut a = vec!["remove".into()];
            a.extend_from_slice(&ms);
            a
        } else {
            vec!["add".into(), src.into()]
        };
        args.extend(["--global", "--agent", agent].map(str::to_owned));
        if act != Act::Remove {
            args.extend(["--skill", "*", "--copy"].map(str::to_owned));
        }
        let key = ObjectKey::new("skills", src, &disp(&self.skills()));
        let action = ["安装整包", "刷新整包", "卸载整包"][act as usize];
        let imp = format!("{lbl} · {action}");
        let env: &[&str] = &["PATH", "CLAUDE_CONFIG_DIR", "XDG_STATE_HOME"];
        let head = (action, &key, imp.as_str());
        let op = Operation::new(head, (&npx.0, &npx.2.cwd, &args), (false, env));
        let read = || {
            let after = self.snap(Some(src))?;
            if act == Act::Remove {
                let mut rem = Vec::new();
                for n in &ms {
                    let p = self.skills().join(n);
                    dispatch::path_chain(&self.1.path, &p)?;
                    if present(&p)? {
                        rem.push(n.as_str());
                    }
                }
                let msg = if rem.is_empty() {
                    "均已移除".into()
                } else {
                    format!("仍保留 · {}", rem.join("、"))
                };
                return Ok((rem.len() != ms.len(), msg));
            }
            let ks: Vec<_> = after.1.keys().map(String::as_str).collect();
            let msg = if ks.is_empty() {
                "未读到宿主技能".into()
            } else {
                format!("当前 · {}", ks.join("、"))
            };
            Ok((after.1 != before.1, msg))
        };
        let check = || {
            npx.check()?;
            ok_or(self.snap(Some(src))? == before, "宿主目录或记录已变化。")?;
            self.check_remove(&ms)
        };
        Ok(op.exec(pv, check, read))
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
fn claude_config(home: &Path, prof: Option<&str>) -> Res<Option<PathBuf>> {
    let canon = prof.and_then(|v| Path::new(v).canonicalize().ok());
    let mut cands = Vec::new();
    if home.join(".claude").is_dir() {
        cands.push((DEFAULT_PROFILE_NAME.into(), home.join(".claude")));
    }
    for r in Ranges::discover().rows {
        let d = canon_or(r.dir);
        if d.is_dir() {
            cands.push((r.name, d));
        }
    }
    let keep = |(n, p): &(String, PathBuf)| {
        prof.is_none_or(|v| {
            profile_name_matches(n, v) || Path::new(v) == p || canon.as_ref() == Some(p)
        })
    };
    cands.retain(keep);
    if cands.len() == 1 {
        return Ok(cands.pop().map(|(_, c)| c));
    }
    ok_or(!cands.is_empty(), "找不到选定的 Claude 配置。")?;
    let fmt = |(n, c): &(String, PathBuf)| format!("{n} · {}", c.display());
    let ch: Vec<_> = cands.iter().map(fmt).collect();
    let msg = format!("Claude 配置不唯一。\n{}", ch.join("\n"));
    ok_or(presentation::tty(), &msg)?;
    let tbl: Vec<_> = ch.into_iter().map(|c| vec![c]).collect();
    let idx =
        picker::choose_one(&["配置"], &tbl, "Claude Code 配置", 0).map_err(|e| e.to_string())?;
    Ok(idx.map(|i| cands.swap_remove(i).1))
}
fn show(host: &Host, src: Option<&str>, detail: bool) -> Io {
    let groups = match host.groups(src) {
        Ok(g) => g,
        Err(r) => return app::stop(&r),
    };
    let sdir = disp(&host.skills());
    if !detail && !presentation::tty() {
        let one =
            |(s, m): (&String, &Vec<String>)| vec![s.clone(), sdir.clone(), m.len().to_string()];
        let rows: Vec<_> = groups.iter().map(one).collect();
        if cli::output_format().emit(&["来源", "宿主目录", "技能数"], &rows)? {
            return Ok(ExitCode::SUCCESS);
        }
    }
    if groups.is_empty() {
        return if detail {
            app::stop("未找到已安装能力包。")
        } else {
            dispatch::print("没有读到已安装能力包。").map(|()| ExitCode::SUCCESS)
        };
    }
    for (src, ms) in groups {
        dispatch::print(&format!("{src} · {sdir} · {} 个技能", ms.len()))?;
        if detail {
            ms.iter()
                .try_for_each(|n| dispatch::print(&format!("成员 · {n}")))?;
        }
    }
    Ok(ExitCode::SUCCESS)
}
pub(super) fn run(cmd: &CapSkills, target: &CapSkillTarget) -> Io {
    let sel = selector(target);
    let err = "宿主私有包使用 Vercel Skills CLI 用户级目录。";
    if sel.manager.as_deref().is_some_and(|m| m != "skills") {
        return app::stop(err);
    }
    let kind = target.host.unwrap_or(PackHost::Claude);
    let host = match Host::select(kind, target.profile.as_deref()) {
        Ok(Some(h)) => h,
        Ok(None) => return Ok(ExitCode::SUCCESS),
        Err(r) => return app::stop(&r),
    };
    let sc_ok = |s: &str| matches!(s, "user" | "global") || s == disp(&host.skills());
    if sel.scope.as_deref().is_some_and(|s| !sc_ok(s)) {
        return app::stop(err);
    }
    if matches!(cmd, CapSkills::List(_)) {
        return show(&host, sel.id.as_deref(), false);
    }
    let Some(src) = sel.id.as_deref().filter(|s| source_id(s)) else {
        return app::stop("请指定能力包来源。");
    };
    let go = |act, pv| host.prepare(act, src, pv).unwrap_or_else(|r| app::stop(&r));
    match cmd {
        CapSkills::Install {
            cap,
            source: None,
            member,
            ..
        } if member.is_empty() => go(Act::Install, cap.preview),
        CapSkills::Install { .. } => app::stop("宿主私有安装按整包执行，请在位置参数指定来源。"),
        CapSkills::Configure { .. } => app::stop("宿主能力包仅提供只读状态。"),
        CapSkills::Upgrade(w) => go(Act::Refresh, w.preview),
        CapSkills::Uninstall(w) => go(Act::Remove, w.preview),
        CapSkills::Show(_) | CapSkills::List(_) => show(&host, Some(src), true),
    }
}
pub(super) fn browse() -> Io {
    let tbl: Vec<_> = HOSTS.iter().map(|&k| vec![meta(k).0.into()]).collect();
    let Some(idx) = picker::choose_one(&["宿主"], &tbl, "选择技能包宿主", 0)? else {
        return Ok(ExitCode::SUCCESS);
    };
    let host = match Host::select(HOSTS[idx], None) {
        Ok(Some(h)) => h,
        Ok(None) => return Ok(ExitCode::SUCCESS),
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
        let one = |(s, m): &(String, Vec<String>)| vec![s.clone(), format!("{} 个技能", m.len())];
        let mut rows: Vec<_> = gs.iter().map(one).collect();
        rows.push(vec!["+ 安装整包".into(), disp(&host.skills())]);
        let Some(pick) = picker::choose_one(&["来源", "成员"], &rows, meta(host.0).0, 0)?
        else {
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
        let (ml, w) = (
            format!("skills · {} 个技能", ms.len()),
            presentation::table_width(),
        );
        let notes = presentation::aligned_members(&disp(&sd), &ml, &pairs, w);
        let mut acts = vec![
            ActionItem::new("刷新整包").key('u'),
            ActionItem::new("卸载整包").key('d').danger(),
        ];
        let agy = (host.0 == PackHost::Agy).then(|| {
            acts.push(ActionItem::new("agy 调用状态").key('i'));
            acts.len() - 1
        });
        acts.push(ActionItem::new("返回"));
        match picker::dock(&notes, &acts, src)? {
            Some(0) => go(Act::Refresh, src)?,
            Some(1) => go(Act::Remove, src)?,
            Some(j) if Some(j) == agy => {
                let s = display_source(src);
                let mk =
                    |n: &String| Skill::new(n.clone(), VERCEL, s.clone(), (sd.join(n), sd.clone()));
                let sk: Vec<_> = ms.iter().map(mk).collect();
                let refs: Vec<_> = sk.iter().collect();
                let ls = invocation::matrix(&refs, &host.1.path, presentation::table_width());
                picker::message("agy 调用状态（只读）", &ls)?;
            }
            _ => {}
        }
    }
}
