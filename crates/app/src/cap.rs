use crate::cli::{CapCommand, CapSkillTarget, NativePack, ObjectArgs};
use crate::dispatch::{self, Identity, Operation};
use crate::native_app::execution::{Launch, Workspace, environment};
use crate::terminal::{picker, presentation::tty};
use crate::{cap_skills, help, i18n, object::ObjectKey, util, util::ok_or};
use serde_json::Value;
use std::io::{self, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Component, Path, PathBuf};
use std::{collections::BTreeMap, env, ffi::OsString, fs, process::ExitCode};

pub(crate) const VERCEL_PACKAGE: &str = "skills@1.10.1";
pub(crate) type Member = (String, String);
type Res<T = ()> = Result<T, String>;
type Io = io::Result<ExitCode>;

pub(crate) fn run(c: Option<&CapCommand>, caller: Option<&str>, proj: Option<&str>) -> Io {
    match c {
        Some(CapCommand::Skill(s)) => cap_skills::run(s.c.as_ref(), false, caller, proj),
        Some(CapCommand::Pack(p)) => cap_skills::run_pack(p.c.as_ref(), caller, proj),
        None if tty() => {
            let opts = [
                vec![i18n::t("cap.entry_skill").into()],
                vec![i18n::t("cap.entry_pack").into()],
            ];
            let hdr = [i18n::t("cap.col_entry")];
            while let Some(i) = picker::choose_one(&hdr, &opts, i18n::t("cap.title"), 0)? {
                let _ = cap_skills::run(None, i == 1, caller, proj)?;
            }
            Ok(ExitCode::SUCCESS)
        }
        None => help::show(&["cap".into()]),
    }
}
pub(crate) fn selector(t: &CapSkillTarget) -> ObjectArgs {
    t.selector.with_target(t.target.as_deref())
}
pub(crate) fn ask_source(inter: bool) -> io::Result<Option<String>> {
    if !inter {
        let msg = i18n::t("cap.err_need_pack_source");
        return Err(io::Error::other(msg));
    }
    writeln!(io::stderr(), "{}", i18n::t("cap.prompt_pack_source"))?;
    let mut buf = String::new();
    io::stdin().read_line(&mut buf)?;
    let t = buf.trim();
    Ok((!t.is_empty()).then(|| t.into()))
}
pub(crate) fn native_value(val: &str) -> bool {
    let t = val.trim();
    !t.is_empty() && !t.starts_with('-') && !val.chars().any(char::is_control)
}
pub(crate) fn source_id(v: &str) -> bool {
    let abs = Path::new(v).is_absolute() && v.len() > 1;
    let gh = v
        .split_once('/')
        .is_some_and(|(a, b)| dispatch::scalar(a) && dispatch::scalar(b));
    !v.chars().any(char::is_control) && (abs || gh)
}
pub(crate) fn display_source(src: &str) -> String {
    let plain = src.strip_prefix("file://").unwrap_or(src);
    if Path::new(plain).is_absolute() {
        return plain.trim_end_matches('/').into();
    }
    let gh = src.strip_prefix("https://github.com/");
    let gh = gh.or_else(|| src.strip_prefix("git@github.com:"));
    let bare = gh.unwrap_or(src).trim_end_matches('/');
    let h = bare.split_once("/tree/").map_or(bare, |(h, _)| h);
    let repo = h.trim_end_matches(".git");
    if source_id(repo) {
        repo.to_ascii_lowercase()
    } else {
        plain.into()
    }
}
pub(crate) fn exact_pack_source(actual: &str, req: &str) -> bool {
    if Path::new(req).is_absolute() {
        Path::new(actual.strip_prefix("file://").unwrap_or(actual)) == Path::new(req)
    } else {
        same_source(actual, req)
    }
}
pub(crate) fn same_source(actual: &str, req: &str) -> bool {
    fn strip(s: &str) -> &str {
        s.strip_prefix("https://github.com/")
            .unwrap_or(s)
            .trim_end_matches('/')
    }
    if Path::new(req).is_absolute() {
        let a = Path::new(actual.strip_prefix("file://").unwrap_or(actual));
        let dd = |p: &Path| p.components().any(|c| matches!(c, Component::ParentDir));
        return !dd(a)
            && !dd(Path::new(req))
            && (a == Path::new(req) || (a.is_absolute() && a.starts_with(req)));
    }
    let (clean, r) = (strip(actual), strip(req));
    let cr = clean.strip_suffix(".git").unwrap_or(clean);
    let rr = r.strip_suffix(".git").unwrap_or(r);
    let head = clean
        .get(..rr.len())
        .is_some_and(|h| h.eq_ignore_ascii_case(rr));
    let tree = clean
        .get(rr.len()..)
        .is_some_and(|t| t.starts_with("/tree/"));
    cr.eq_ignore_ascii_case(rr) || (head && tree)
}
pub(crate) fn read_head(p: &Path) -> Res<String> {
    let fb = |_| util::read_head_bytes(&p.canonicalize().map_err(|e| e.to_string())?, 4096);
    util::read_head_bytes(p, 4096).or_else(fb)
}
pub(crate) fn read_frontmatter(p: &Path) -> Res<BTreeMap<String, String>> {
    frontmatter(&read_head(p)?).map_err(|e| format!("{} · {e}", p.display()))
}
fn frontmatter(text: &str) -> Result<BTreeMap<String, String>, &'static str> {
    let (mut lines, mut map) = (text.lines(), BTreeMap::new());
    if lines.next().map(|l| l.trim_end_matches('\r')) != Some("---") {
        return Ok(map);
    }
    for l in lines.map(|r| r.trim_end_matches('\r')) {
        if l == "---" {
            return Ok(map);
        }
        let skip = l.trim().is_empty()
            || l.starts_with(char::is_whitespace)
            || l.starts_with('#')
            || l == "-"
            || l.starts_with("- ");
        if skip {
            continue;
        }
        let (k, v) = l
            .split_once(':')
            .ok_or_else(|| i18n::t("cap.err_fm_not_mapping"))?;
        let k = k.trim();
        let ok = !k.is_empty()
            && k.chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'));
        if !ok {
            return Err(i18n::t("cap.err_fm_not_mapping"));
        }
        if map.insert(k.into(), yaml_scalar(v)?).is_some() {
            return Err(i18n::t("cap.err_fm_duplicate_field"));
        }
    }
    Err(i18n::t("cap.err_fm_unclosed"))
}
fn yaml_scalar(raw: &str) -> Result<String, &'static str> {
    let t = raw.trim_start();
    if let Some(q) = t.chars().next().filter(|c| matches!(c, '"' | '\'')) {
        let mut esc = false;
        for (i, ch) in t.char_indices().skip(1) {
            if esc {
                esc = false;
            } else if q == '"' && ch == '\\' {
                esc = true;
            } else if ch == q {
                return Ok(t[1..i].into());
            }
        }
        return Err(i18n::t("cap.err_fm_unclosed_quote"));
    }
    let mut ws = true;
    for (i, ch) in raw.char_indices() {
        if ch == '#' && ws {
            return Ok(raw[..i].trim().into());
        }
        ws = ch.is_whitespace();
    }
    Ok(raw.trim().into())
}
pub(crate) fn skill_name(text: &str) -> Option<String> {
    frontmatter(text)
        .ok()?
        .remove("name")
        .filter(|n| dispatch::scalar(n))
}
pub(crate) fn names(text: &str, mgr: &str) -> Res<Vec<Member>> {
    let items: Vec<_> = if mgr == crate::skill::GH {
        text.lines()
            .filter_map(|l| l.split_once('\t').map(|(n, _)| n))
            .collect()
    } else {
        let body = text
            .lines()
            .skip_while(|l| !l.ends_with("Available Skills"))
            .skip(1);
        let rows = body.take_while(|l| !l.starts_with('└'));
        rows.filter_map(|l| l.strip_prefix("│    ").filter(|s| !s.starts_with(' ')))
            .collect()
    };
    let pair = |v: &str| {
        v.split_once('/')
            .is_some_and(|(a, b)| dispatch::scalar(a) && dispatch::scalar(b))
    };
    let ok = !items.is_empty() && items.iter().all(|v| dispatch::scalar(v) || pair(v));
    ok_or(ok, i18n::t("cap.err_unverified_members"))?;
    let mk = |s: &str| (s.into(), s.rsplit('/').next().unwrap_or(s).into());
    Ok(items.into_iter().map(mk).collect())
}
pub(crate) fn vercel_name(value: &str) -> String {
    let (mut out, mut sep) = (String::new(), false);
    for ch in value.to_lowercase().chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_') {
            out.push(ch);
            sep = false;
        } else if !sep {
            out.push('-');
            sep = true;
        }
    }
    let trim = out.trim_matches(['.', '-']);
    let fin = trim[..trim.len().min(255)].trim_matches(['.', '-']);
    [fin, "unnamed-skill"][usize::from(fin.is_empty())].into()
}
pub(crate) fn read_json(base: &Path, path: &Path, depth: usize) -> Res<Option<Value>> {
    if !util::present(path)? {
        return Ok(None);
    }
    dispatch::path_chain(base, path)?;
    let raw = util::read_regular_limited(path, 4 << 20)?;
    let lim = [depth, util::DEFAULT_MAX_DEPTH][usize::from(depth == 0)];
    util::parse_json_depth(&raw, lim).map(Some)
}
pub(crate) fn vercel_lock_at(anchor: &Path, path: &Path) -> Res<BTreeMap<String, Value>> {
    let err = |e: String| i18n::tf("cap.err_read_vercel_lock", &[("err", &e)]);
    let Some(v) = read_json(anchor, path, 128).map_err(err)? else {
        return Ok(BTreeMap::new());
    };
    let o = v
        .get("skills")
        .and_then(Value::as_object)
        .ok_or_else(|| i18n::t("cap.err_vercel_lock_format"))?;
    Ok(o.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
}
pub(crate) struct Npx(pub(crate) Launch, Identity, pub(crate) Workspace, Identity);
fn npx_on_path() -> Res<(PathBuf, OsString)> {
    let raw = env::var_os("PATH").unwrap_or_default();
    let keep = |d: &PathBuf| d.is_absolute() && !d.ends_with("node_modules/.bin");
    let dirs: Vec<_> = env::split_paths(&raw).filter(keep).collect();
    let exec = |m: fs::Metadata| m.is_file() && m.permissions().mode() & 0o111 != 0;
    let bin = dirs
        .iter()
        .map(|d| d.join("npx"))
        .find(|p| p.metadata().is_ok_and(exec));
    let jp = env::join_paths(dirs).map_err(|e| e.to_string())?;
    Ok((bin.ok_or_else(|| i18n::t("cap.err_npx_not_found"))?, jp))
}
impl Npx {
    pub(crate) fn open(cwd: &Path) -> Res<Self> {
        let (path, child_path) = npx_on_path()?;
        let prog = Identity::at(&path.canonicalize().map_err(|e| e.to_string())?)?;
        let ws = Workspace::open()?;
        let prefix = ws.scratch_dir("npm-prefix")?;
        let id = Identity::directory(&prefix)?;
        let mut env = environment(&ws.cwd)?;
        env.insert("PATH".into(), child_path);
        let p_s = prefix
            .to_str()
            .ok_or_else(|| i18n::t("cap.err_npm_prefix_utf8"))?;
        let c_s = cwd.to_str().ok_or_else(|| i18n::t("cap.err_dir_utf8"))?;
        let pkg = format!("--package={VERCEL_PACKAGE}");
        let lead = [
            "--prefix",
            p_s,
            &pkg,
            "--",
            "/usr/bin/env",
            "-C",
            c_s,
            "skills",
        ];
        let mut launch = Launch::with_env(path, env);
        launch.leading = lead.map(str::to_owned).into();
        Ok(Self(launch, prog, ws, id))
    }
    pub(crate) fn check(&self) -> Res {
        let (sel, path) = npx_on_path()?;
        let ok = sel == self.0.program && self.0.env.get(&OsString::from("PATH")) == Some(&path);
        ok_or(ok, i18n::t("cap.err_npx_path_changed"))?;
        self.3.check()?;
        let mut rd = fs::read_dir(&self.3.path).map_err(|e| e.to_string())?;
        ok_or(rd.next().is_none(), i18n::t("cap.err_npm_prefix_changed"))?;
        self.1.check()
    }
    pub(crate) fn op<'a>(
        &'a self,
        a: (&'a str, &'a ObjectKey, &'a str),
        args: &'a [String],
        proj: bool,
    ) -> Operation<'a> {
        Operation::new(a, (&self.0, &self.2.cwd, args), (proj, &["PATH"]))
    }
}
fn push_native(args: &mut Vec<String>, flag: Option<&str>, vals: &[String], msg: &str) -> Res {
    ok_or(vals.iter().all(|v| native_value(v)), msg)?;
    if !vals.is_empty() {
        args.extend(flag.map(str::to_owned));
        args.extend_from_slice(vals);
    }
    Ok(())
}
pub(crate) fn run_native(
    cmd: &NativePack,
    pv: bool,
    (cal, proj): (Option<&str>, Option<&str>),
) -> Res<Io> {
    let (inter, mut args) = (tty(), Vec::<String>::new());
    let add_opts = |args: &mut Vec<String>, g: bool, ag: &[String]| -> Res<bool> {
        push_native(args, Some("--agent"), ag, i18n::t("cap.err_invalid_agent"))?;
        if g {
            args.push("--global".into());
        }
        Ok(g && !ag.is_empty())
    };
    let (target, yes, ok) = match cmd {
        NativePack::Add {
            source,
            skill,
            options: o,
        } => {
            let src = match source.as_deref() {
                Some(v) => v.into(),
                None => match ask_source(inter).map_err(|e| e.to_string())? {
                    Some(v) => v,
                    None => return Ok(Ok(ExitCode::SUCCESS)),
                },
            };
            ok_or(native_value(&src), i18n::t("cap.err_invalid_arg"))?;
            args.extend(["add".into(), src.clone()]);
            push_native(
                &mut args,
                Some("--skill"),
                skill,
                i18n::t("cap.err_invalid_arg"),
            )?;
            let ok = add_opts(&mut args, o.global, &o.agent)? && !skill.is_empty();
            (src, o.yes, ok)
        }
        NativePack::Update {
            source,
            global,
            project: p,
            yes,
        } => {
            args.push("update".into());
            if let Some(v) = source {
                ok_or(native_value(v), i18n::t("cap.err_invalid_source"))?;
                args.extend(["--source".into(), v.clone()]);
            }
            if *global || *p {
                args.push(["--project", "--global"][usize::from(*global)].into());
            }
            let lbl = source
                .as_deref()
                .unwrap_or_else(|| i18n::t("cap.installed_skills"))
                .into();
            (lbl, *yes, source.is_some() && (*global || *p))
        }
        NativePack::Remove {
            targets,
            options: o,
        } => {
            args.push("remove".into());
            push_native(&mut args, None, targets, i18n::t("cap.err_invalid_arg"))?;
            let lbl = if targets.is_empty() {
                i18n::t("cap.skills_label").into()
            } else {
                targets.join(i18n::t("cap.list_sep"))
            };
            let ok = add_opts(&mut args, o.global, &o.agent)? && !targets.is_empty();
            (lbl, o.yes, ok)
        }
    };
    let ready = pv || [inter, ok][usize::from(yes)];
    ok_or(ready, i18n::t("cap.err_non_tty_target_scope"))?;
    if yes {
        args.push("--yes".into());
    }
    let cwd = dispatch::cwd(cal, proj)?;
    let npx = Npx::open(&cwd.path)?;
    let key = ObjectKey::new("skills", &target, &util::disp(&cwd.path));
    let head = (
        i18n::t("cap.native_op_title"),
        &key,
        i18n::t("cap.native_op_impact"),
    );
    Ok(npx.op(head, &args, true).run_native(pv, || npx.check()))
}
