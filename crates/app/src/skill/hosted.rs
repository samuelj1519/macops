//! Explicit user-level packs installed by Skills CLI into one host's skill directory.
use super::vercel::{Lock, vercel_lock_at, vercel_name};
use super::vercel::{Npx, ask_source, display_source, exact_pack_source, source_id};
use super::{Io, Res, Skill, VERCEL, invocation};
use super::{change::Change, pack::Request};
use crate::cli::{self, ObjectArgs, PackHost};
use crate::dispatch::{self, ExecutionReport, Identity, Operation, ReadbackOutcome, stop_report};
use crate::i18n::{self, t, tf, tf1};
use crate::object::ObjectKey;
use crate::terminal::operation::stop;
use crate::terminal::picker::{self, ActionItem};
use crate::terminal::{operation, presentation};
use crate::util::{disp, jstr, ok_or, present};
use clap::ValueEnum as _;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::{fs, process::ExitCode, time::UNIX_EPOCH};
#[derive(Clone, Copy, PartialEq, Eq)]
enum Act {
    Install,
    Refresh,
    Remove,
}
impl Act {
    fn args(self, source: &str, agent: &str, members: &[String]) -> Vec<String> {
        let mut args = match self {
            Self::Remove => [vec!["remove".into()], members.to_vec()].concat(),
            Self::Install | Self::Refresh => vec!["add".into(), source.into()],
        };
        args.extend(["--global", "--agent", agent].map(str::to_owned));
        if self != Self::Remove {
            args.extend(["--skill", "*", "--copy"].map(str::to_owned));
        }
        args
    }
    fn label(self) -> &'static str {
        match self {
            Self::Install => t("hosted_pack.act_install_pack"),
            Self::Refresh => t("hosted_pack.act_refresh_pack"),
            Self::Remove => t("hosted_pack.act_uninstall_pack"),
        }
    }
    fn canonical_id(self) -> &'static str {
        match self {
            Self::Install => i18n::t_en("hosted_pack.act_install_pack"),
            Self::Refresh => i18n::t_en("hosted_pack.act_refresh_pack"),
            Self::Remove => i18n::t_en("hosted_pack.act_uninstall_pack"),
        }
    }
}
struct Host {
    kind: PackHost,
    home: Identity,
    config: PathBuf,
}
#[derive(PartialEq, Eq)]
struct Snapshot {
    lock: Lock,
    installed: BTreeMap<String, String>,
    unverified: BTreeSet<String>,
}
struct HostSpec {
    label: &'static str,
    agent: &'static str,
    config: &'static str,
}
impl PackHost {
    fn spec(self) -> HostSpec {
        match self {
            Self::Agy => HostSpec {
                label: "Antigravity",
                agent: "antigravity-cli",
                config: ".gemini/config",
            },
            Self::Continue => HostSpec {
                label: "Continue",
                agent: "continue",
                config: ".continue",
            },
            Self::Windsurf => HostSpec {
                label: "Windsurf",
                agent: "windsurf",
                config: ".codeium/windsurf",
            },
        }
    }
}
impl Host {
    fn select(kind: PackHost) -> Res<Self> {
        let home = dispatch::home()?;
        let config = home.path.join(kind.spec().config);
        let ok_s = config.to_str().is_some_and(|v| v == v.trim());
        ok_or(ok_s, t("hosted_pack.err_host_dir_whitespace"))?;
        let host = Self { kind, home, config };
        host.boundary()?;
        Ok(host)
    }
    fn skills(&self) -> PathBuf {
        self.config.join("skills")
    }
    fn boundary(&self) -> Res {
        for d in [self.skills(), self.config.join(".local/state")] {
            dispatch::check_leaf(&self.home.path, &d, true)?;
        }
        Ok(())
    }
    fn snap(&self, src: Option<&str>) -> Res<Snapshot> {
        self.boundary()?;
        let lock = self.config.join(".local/state/skills/.skill-lock.json");
        let recs = vercel_lock_at(&self.home.path, &lock)?;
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
            dispatch::check_leaf(&self.home.path, &mf, false)?;
            if present(&mf)? {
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
        Ok(Snapshot {
            lock: recs,
            installed: inst,
            unverified: unv,
        })
    }
    fn check_remove(&self, names: &[String]) -> Res {
        for n in names {
            let sh = self.home.path.join(".agents/skills").join(n);
            dispatch::path_chain(&self.home.path, &sh)?;
            if present(&sh)? {
                return Err(tf1(
                    "hosted_pack.err_shared_skill_exists",
                    "path",
                    &disp(&sh),
                ));
            }
        }
        Ok(())
    }
    fn manifests(&self, s: &Snapshot) -> Res<BTreeMap<String, Vec<u8>>> {
        let root = self.skills();
        s.installed
            .keys()
            .map(|name| super::manifest(&root.join(name)).map(|bytes| (name.clone(), bytes)))
            .collect()
    }
    fn read_removed(&self, ms: &[String]) -> Res<(bool, bool, String)> {
        let mut rem = Vec::new();
        for n in ms {
            let p = self.skills().join(n);
            dispatch::path_chain(&self.home.path, &p)?;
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
    fn check_unique(s: &Snapshot) -> Res {
        let names = super::unique_by(s.lock.keys(), |k| vercel_name(k));
        for n in s.installed.keys() {
            if !dispatch::scalar(n) || !matches!(names.get(n), Some(Some(_))) {
                return Err(tf1("hosted_pack.err_skill_not_unique", "name", n));
            }
        }
        Ok(())
    }
    fn prepare(&self, act: Act, src: &str, pv: bool) -> Res<Io> {
        self.prepare_report(act, src, pv)
            .map(|r| r.map(|rep| rep.exit_code))
    }
    fn read_after(
        &self,
        act: Act,
        src: &str,
        ms: &[String],
        before: &Snapshot,
        before_md: &BTreeMap<String, Vec<u8>>,
    ) -> ReadbackOutcome {
        let after = match self.snap(Some(src)) {
            Ok(v) => v,
            Err(e) => return ReadbackOutcome::Unverified(e),
        };
        if act == Act::Remove {
            return match self.read_removed(ms) {
                Ok((chg, true, msg)) => ReadbackOutcome::ConfirmedFailure {
                    exit_code: 1,
                    changed: chg,
                    facts: msg,
                },
                Ok((chg, false, msg)) => ReadbackOutcome::Verified {
                    changed: chg,
                    facts: msg,
                },
                Err(e) => ReadbackOutcome::Unverified(e),
            };
        }
        if !after.unverified.is_empty() {
            return ReadbackOutcome::Unverified(t("hosted_pack.err_unverified_members").into());
        }
        if let Err(e) = Self::check_unique(&after) {
            return ReadbackOutcome::Unverified(e);
        }
        let lost = before
            .installed
            .keys()
            .any(|n| !after.installed.contains_key(n));
        if act == Act::Refresh && lost {
            return ReadbackOutcome::ConfirmedFailure {
                exit_code: 5,
                changed: true,
                facts: t("hosted_pack.err_unverified_members").into(),
            };
        }
        let after_md = match self.manifests(&after) {
            Ok(v) => v,
            Err(e) => return ReadbackOutcome::Unverified(e),
        };
        if act == Act::Refresh {
            let changed_names: Vec<&str> = after
                .installed
                .keys()
                .filter(|n| {
                    before.installed.get(*n) != after.installed.get(*n)
                        || before_md.get(*n) != after_md.get(*n)
                })
                .map(String::as_str)
                .collect();
            let changed = !changed_names.is_empty();
            let facts = if changed {
                let names = changed_names.join(t("hosted_pack.list_sep"));
                let upd_s = changed_names.len().to_string();
                let tot_s = after.installed.len().to_string();
                tf(
                    "hosted_pack.refresh_updated",
                    &[("updated", &upd_s), ("total", &tot_s), ("names", &names)],
                )
            } else {
                let cnt = after.installed.len().to_string();
                tf1("hosted_pack.refresh_unchanged", "count", &cnt)
            };
            return ReadbackOutcome::Verified { changed, facts };
        }
        let ks: Vec<_> = after.installed.keys().cloned().collect();
        let msg = if ks.is_empty() {
            t("hosted_pack.no_host_skills_read").into()
        } else {
            let ns = ks.join(t("hosted_pack.list_sep"));
            tf1("hosted_pack.current_skills", "names", &ns)
        };
        ReadbackOutcome::Verified {
            changed: after.installed != before.installed || after_md != *before_md,
            facts: msg,
        }
    }
    fn prepare_report(
        &self,
        act: Act,
        src: &str,
        pv: bool,
    ) -> Res<std::io::Result<ExecutionReport>> {
        let pv = cli::preview_only(pv);
        ok_or(source_id(src), t("hosted_pack.err_pack_source_format"))?;
        let before = self.snap(Some(src))?;
        let ok =
            act == Act::Install || (before.unverified.is_empty() && !before.installed.is_empty());
        ok_or(ok, t("hosted_pack.err_unverified_members"))?;
        Self::check_unique(&before)?;
        let mut ms = Vec::new();
        if act == Act::Remove {
            ms.extend(before.installed.keys().cloned());
            self.check_remove(&ms)?;
        }
        let mut npx = Npx::open(&self.home.path)?;
        let state_dir = self.config.join(".local/state").into_os_string();
        npx.launch.env.insert("XDG_STATE_HOME".into(), state_dir);
        let spec = self.kind.spec();
        let args = act.args(src, spec.agent, &ms);
        let key = ObjectKey::new(VERCEL, src, &disp(&self.skills()));
        let action = act.label();
        let imp = format!("{} · {action}", spec.label);
        let env: &[&str] = &["PATH", "XDG_STATE_HOME"];
        let mut op = Operation::new(
            (action, &key, &imp),
            (&npx.launch, &npx.workspace.cwd, &args),
            (false, env),
        )
        .with_action_id(act.canonical_id());
        if act == Act::Refresh {
            op = op.with_upgrade(None);
        }
        let before_md = if pv || act == Act::Remove {
            BTreeMap::new()
        } else {
            self.manifests(&before)?
        };
        let read = || self.read_after(act, src, &ms, &before, &before_md);
        let check = || {
            npx.check()?;
            ok_or(
                self.snap(Some(src))? == before,
                t("hosted_pack.err_host_changed"),
            )?;
            self.check_remove(&ms)
        };
        Ok(op.exec_report(pv, check, read))
    }
    fn groups(&self, src: Option<&str>) -> Res<BTreeMap<String, Vec<String>>> {
        let snap = self.snap(src)?;
        let mut out = BTreeMap::<String, Vec<String>>::new();
        for (n, v) in snap.installed {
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
        Err(r) => return stop(&r),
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
            return stop(t("hosted_pack.err_pack_not_found"));
        }
        return dispatch::print(t("hosted_pack.empty_packs")).map(|()| ExitCode::SUCCESS);
    }
    if detail && cli::output_format() != operation::OutputFormat::Text {
        let one = |(src, ms): (&String, &Vec<String>)| serde_json::json!({"source": src, "host_dir": sdir, "members": ms});
        let items: Vec<_> = groups.iter().map(one).collect();
        return operation::emit_structured(&serde_json::Value::Array(items))
            .map(|()| ExitCode::SUCCESS);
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
pub(super) fn run(cmd: Request<'_>, kind: PackHost, sel: &ObjectArgs) -> Io {
    let err = t("hosted_pack.err_host_pack_scope");
    if sel.manager.as_deref().is_some_and(|m| m != "skills") {
        return stop(err);
    }
    let host = match Host::select(kind) {
        Ok(h) => h,
        Err(r) => return stop(&r),
    };
    let sc_ok = |s: &str| matches!(s, "user" | "global") || s == disp(&host.skills());
    if sel.scope.as_deref().is_some_and(|s| !sc_ok(s)) {
        return stop(err);
    }
    if matches!(cmd, Request::List) {
        return show(&host, sel.id.as_deref(), false);
    }
    let Some(src) = sel.id.as_deref().filter(|s| source_id(s)) else {
        return stop(t("hosted_pack.err_need_pack_source"));
    };
    let go = |act, pv| host.prepare(act, src, pv).unwrap_or_else(|r| stop(&r));
    match cmd {
        Request::Install {
            members: [],
            preview,
            ..
        } => go(Act::Install, preview),
        Request::Install { .. } => stop(t("hosted_pack.err_host_install_full_pack")),
        Request::Change {
            action: Change::Upgrade,
            preview,
        } => go(Act::Refresh, preview),
        Request::Change {
            action: Change::Uninstall { .. },
            preview,
        } => go(Act::Remove, preview),
        Request::Show | Request::List => show(&host, Some(src), true),
    }
}
pub(super) fn browse() -> Io {
    let hosts = PackHost::value_variants();
    let tbl: Vec<_> = hosts.iter().map(|k| vec![k.spec().label.into()]).collect();
    let host_hdr = [t("hosted_pack.col_host")];
    let Some(idx) = picker::choose_one(&host_hdr, &tbl, t("hosted_pack.title_select_host"), 0)?
    else {
        return Ok(ExitCode::SUCCESS);
    };
    let host = match Host::select(hosts[idx]) {
        Ok(h) => h,
        Err(r) => return stop(&r),
    };
    let go = |act, src: &str| -> std::io::Result<Option<String>> {
        let report = host
            .prepare_report(act, src, false)
            .unwrap_or_else(|r| stop_report(&r))?;
        operation::return_if_needed(report.verified_changed.unwrap_or(false))?;
        Ok(report.banner)
    };
    loop {
        let gs: Vec<_> = match host.groups(None) {
            Ok(g) => g.into_iter().collect(),
            Err(r) => return stop(&r),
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
        let Some(pick) = picker::choose_one(&pack_hdr, &rows, host.kind.spec().label, 0)? else {
            return Ok(ExitCode::SUCCESS);
        };
        if pick == gs.len() {
            if let Some(src) = ask_source(true)? {
                let _ = go(Act::Install, &src)?;
            }
            continue;
        }
        let (src, ms) = gs[pick].clone();
        browse_pack(&host, &src, ms)?;
    }
}
fn browse_pack(host: &Host, src: &str, mut ms: Vec<String>) -> std::io::Result<()> {
    let sd = host.skills();
    let mut banner = None::<String>;
    loop {
        let pairs: Vec<_> = ms.iter().map(|m| (m.clone(), String::new())).collect();
        let ml = tf1("hosted_pack.pack_meta", "count", &ms.len().to_string());
        let w = presentation::table_width();
        let mut notes = Vec::new();
        notes.extend(banner.as_deref().map(dispatch::banner_line));
        notes.extend(presentation::aligned_members(&disp(&sd), &ml, &pairs, w));
        let pack_action = |act: Act, key| {
            let args = act.args(src, host.kind.spec().agent, &ms);
            ActionItem::new(act.label())
                .key(key)
                .preview(super::command("npx skills", &args))
        };
        let mut acts = vec![
            pack_action(Act::Refresh, 'u'),
            pack_action(Act::Remove, 'd').danger(),
        ];
        let agy = (host.kind == PackHost::Agy).then(|| {
            acts.push(ActionItem::new(t("hosted_pack.act_agy_status")).key('i'));
            acts.len() - 1
        });
        acts.push(ActionItem::new(t("hosted_pack.act_back")));
        let act = match picker::dock(&notes, &acts, src)? {
            Some(0) => Act::Refresh,
            Some(1) => Act::Remove,
            Some(j) if Some(j) == agy => {
                let s = display_source(src);
                let sk: Vec<_> = ms
                    .iter()
                    .map(|n| Skill::new(n.clone(), VERCEL, s.clone(), (sd.join(n), sd.clone())))
                    .collect();
                let refs: Vec<_> = sk.iter().collect();
                picker::message(
                    t("hosted_pack.title_agy_status"),
                    &invocation::matrix(&refs, &host.home.path, w),
                )?;
                continue;
            }
            _ => return Ok(()),
        };
        let report = host
            .prepare_report(act, src, false)
            .unwrap_or_else(|r| stop_report(&r))?;
        operation::return_if_needed(report.verified_changed.unwrap_or(false))?;
        banner = report.banner;
        let updated = host.groups(None).map_err(std::io::Error::other)?;
        let Some(fresh_ms) = updated.get(src) else {
            return Ok(());
        };
        ms.clone_from(fresh_ms);
    }
}
