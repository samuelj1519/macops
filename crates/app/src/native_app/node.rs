use super::execution::{
    Environment, Launch, Workspace, absolute, entries, environment, physical, present,
};
use super::{Action, Kind, Manager, Record, Result, Scope, Snapshot, ensure, is_exec, leaf};
use super::{path_text, plain_component, read_json, strict_child};
use crate::i18n::{t, tf1};
use crate::{object::ObjectKey, util};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::{env, ffi::OsStr};
const SAFE_KEYS: &str = "registry cache loglevel logs-dir logs-max update-notifier userconfig \
    ignore-scripts strict-ssl fund audit color progress offline prefix globalconfig";
const PNPM_KEYS: &str = "global-dir global-bin-dir store-dir globalDir globalBinDir storeDir";
pub(super) fn npm(entry: &Path, ws: &Workspace) -> Result<Snapshot> {
    let cli = entry.canonicalize().map_err(|e| e.to_string())?;
    let vendor = util::need(cli.parent().and_then(Path::parent), "node.err.npm_cli")?;
    let from_path = || {
        let path = env::var_os("PATH")?;
        let dirs = env::split_paths(&path).filter(|d| d.is_absolute());
        dirs.flat_map(|d| d.join("node").canonicalize()).next()
    };
    let sib = entry.with_file_name("node").canonicalize().ok();
    let node = util::need(sib.or_else(from_path), "node.err.npm_node")?;
    is_exec(&node)?;
    let npre = util::need(node.parent().and_then(Path::parent), "node.err.node_prefix")?;
    let env_map = node_env(&ws.cwd, false)?;
    let prefix = npm_prefix(&env_map, vendor, npre)?;
    let root = physical(&prefix.join("lib/node_modules"))?;
    let bin = physical(&prefix.join("bin"))?;
    let mut records = Vec::new();
    for name in npm_names(&root)? {
        let dir = root.join(&name);
        let canon = dir.canonicalize().map_err(|e| e.to_string())?;
        let (mut row, real) = package((Kind::Npm, &prefix, &bin), &name, canon, None)?;
        if row.path != dir || real != name {
            row.blocked = Some(t("node.err.npm_member_link").into());
        }
        records.push(row);
    }
    let mut launch = Launch::with_env(node, env_map);
    launch.leading = vec![path_text(&cli)?.into()];
    let head = (Manager::Npm, entry.into(), launch);
    let body = (vec![Scope(prefix, Kind::Npm)], records, vec![]);
    Ok(Snapshot::new(head, body, None))
}
fn npm_prefix(env: &Environment, vendor: &Path, npre: &Path) -> Result<PathBuf> {
    let home = util::need(env_path(env, "HOME")?, "node.err.user_config_dir")?;
    let up = env_path(env, "npm_config_userconfig")?.unwrap_or_else(|| home.join(".npmrc"));
    let bi = read_cfg(&vendor.join("npmrc"), '=', false)?;
    let us = read_cfg(&up, '=', false)?;
    let ep = env_path(env, "npm_config_prefix")?;
    let cfg_g = us
        .get("globalconfig")
        .or_else(|| bi.get("globalconfig"))
        .map(PathBuf::from);
    let gp = env_path(env, "npm_config_globalconfig")?
        .or(cfg_g)
        .unwrap_or_else(|| npre.join("etc/npmrc"));
    let gl = read_cfg(&gp, '=', false)?;
    let from = [&us, &gl, &bi]
        .into_iter()
        .find_map(|m| m.get("prefix").map(Path::new));
    physical(&first_path(&[ep.as_deref(), from])?.unwrap_or_else(|| npre.to_path_buf()))
}
pub(crate) fn npm_names(root: &Path) -> Result<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    if !present(root)? {
        return Ok(out);
    }
    for p in entries(root)? {
        let name = leaf(&p)?;
        if name.starts_with('.') {
            continue;
        }
        let meta = p.symlink_metadata().map_err(|e| e.to_string())?;
        if name.starts_with('@') {
            ensure(!meta.is_symlink(), t("node.err.npm_scope_link"))?;
            for m in entries(&p)? {
                let mn = leaf(&m)?;
                let mm = m.symlink_metadata().map_err(|e| e.to_string())?;
                if mn.starts_with('.') || !(mm.is_dir() || mm.is_symlink()) {
                    continue;
                } // CE-E6
                let alias = format!("{name}/{mn}");
                ensure(package_name(&alias), t("node.err.npm_scope_member"))?;
                out.insert(alias);
            }
        } else if package_name(name) && (meta.is_dir() || meta.is_symlink()) {
            out.insert(name.into());
        }
    }
    Ok(out)
}
pub(super) fn pnpm(entry: &Path, ws: &Workspace) -> Result<Snapshot> {
    let prog = entry.canonicalize().map_err(|e| e.to_string())?;
    is_exec(&prog)?;
    let env_map = node_env(&ws.cwd, true)?;
    let (root, bin, store) = pnpm_paths(&env_map)?;
    let records = pnpm_scan(&root, &bin, store.as_deref())?;
    let launch = Launch::with_env(prog, env_map);
    let blk = (!bin.is_dir()).then(|| t("node.err.pnpm_bin_dir_missing").into());
    let head = (Manager::Pnpm, entry.into(), launch);
    let body = (vec![Scope(root, Kind::Pnpm)], records, vec![]);
    Ok(Snapshot::new(head, body, blk))
}
fn pnpm_paths(env: &Environment) -> Result<(PathBuf, PathBuf, Option<PathBuf>)> {
    let home = env_path(env, "HOME")?.ok_or_else(|| t("node.err.user_config_dir"))?;
    let xdg_d = env_path(env, "XDG_DATA_HOME")
        .ok()
        .flatten()
        .map(|p| p.join("pnpm"));
    let ph = env_path(env, "PNPM_HOME")?
        .or(xdg_d)
        .unwrap_or_else(|| home.join("Library/pnpm"));
    let xdg_c = env_path(env, "XDG_CONFIG_HOME")?;
    let cdir = xdg_c.map_or_else(|| home.join("Library/Preferences/pnpm"), |r| r.join("pnpm"));
    let up = env_path(env, "npm_config_userconfig")?.unwrap_or_else(|| home.join(".npmrc"));
    let user = read_cfg(&up, '=', true)?;
    let auth = read_cfg(&cdir.join("auth.ini"), '=', true)?;
    let yaml = read_cfg(&cdir.join("config.yaml"), ':', true)?;
    let get = |yk, ik: &str| -> Result<Option<PathBuf>> {
        let pk = format!("pnpm_{ik}").replace('-', "_");
        let nk = format!("npm_config_{ik}").replace('-', "_");
        let (pe, ne) = (env_path(env, &pk)?, env_path(env, &nk)?);
        let cfg = [(yk, &yaml), (ik, &auth), (ik, &user)]
            .into_iter()
            .find_map(|(k, m)| m.get(k).map(Path::new));
        first_path(&[pe.as_deref(), ne.as_deref(), cfg])
    };
    let gdir = get("globalDir", "global-dir")?.unwrap_or_else(|| ph.join("global"));
    let root = physical(&gdir.join("v11"))?;
    let gbin = get("globalBinDir", "global-bin-dir")?.unwrap_or_else(|| ph.join("bin"));
    let bin = physical(&gbin)?;
    let store = get("storeDir", "store-dir")?
        .map(|p| {
            physical(&p).and_then(|q| {
                if q.ends_with("v11") {
                    Ok(q)
                } else {
                    physical(&q.join("v11"))
                }
            })
        })
        .transpose()?;
    Ok((root, bin, store))
}
fn pnpm_scan(root: &Path, bin: &Path, store: Option<&Path>) -> Result<Vec<Record>> {
    let mut recs = Vec::new();
    if !present(root)? {
        return Ok(recs);
    }
    for link in entries(root)? {
        let meta = link.symlink_metadata().map_err(|e| e.to_string())?;
        if !meta.is_symlink() {
            continue;
        }
        let group = strict_child(&link, root).map_err(|_| t("node.err.pnpm_group_link"))?;
        let ok_g = group.is_dir() && group.parent() == Some(root);
        ensure(ok_g, t("node.err.pnpm_group_invalid"))?;
        let doc = read_json(&group.join("package.json"))?;
        let deps = doc.get("dependencies").and_then(Value::as_object);
        let ms = util::need(deps.filter(|m| !m.is_empty()), "node.err.pnpm_group_empty")?;
        for (alias, req) in ms {
            ensure(
                package_name(alias) && req.is_string(),
                t("node.err.pnpm_member_invalid"),
            )?;
            let entry = group.join("node_modules").join(alias);
            let target = entry.canonicalize().map_err(|e| e.to_string())?; // CE-E10
            let ok = store.is_none_or(|st| target.starts_with(&group) || target.starts_with(st));
            ensure(ok, t("node.err.pnpm_member_link"))?;
            let (mut row, _) = package((Kind::Pnpm, root, bin), alias, target, Some(&entry))?;
            row.request = req.as_str().map(str::to_owned);
            (row.group, row.members) = (Some(group.clone()), ms.len());
            recs.push(row);
        }
    }
    Ok(recs)
}
type PkgCtx<'a> = (Kind, &'a Path, &'a Path);
fn package(
    (kind, sc, bin): PkgCtx<'_>,
    alias: &str,
    path: PathBuf,
    pe: Option<&Path>,
) -> Result<(Record, String)> {
    let data = read_json(&path.join("package.json"))?;
    let v = util::jstr(&data, "version").filter(|v| !v.chars().any(char::is_control));
    let ver = util::need(v, "node.err.invalid_version")?;
    let rn = util::jstr(&data, "name").filter(|n| package_name(n));
    let real = util::need(rn, "node.err.invalid_pkg_name")?;
    ensure(package_name(alias), t("node.err.invalid_pkg_id"))?;
    let mgr = ["pnpm", "npm"][usize::from(kind == Kind::Npm)];
    let key = ObjectKey::new(mgr, alias, path_text(sc)?);
    let mut row = Record::new(kind, key, alias, ver, path);
    let bins: Vec<(&str, &str)> = match data.get("bin") {
        Some(Value::String(s)) => vec![(real.rsplit('/').next().unwrap_or(real), s.as_str())],
        Some(Value::Object(m)) => m
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str().unwrap_or("")))
            .collect(),
        None | Some(Value::Null) => Vec::new(),
        _ => return Err(t("node.err.invalid_bin_decl").into()),
    };
    for (name, script) in bins {
        let norm = normalize_script(script)?; // CE-E4
        ensure(plain_component(name), t("node.err.invalid_bin_path"))?;
        let entry = bin.join(name);
        let exp = strict_child(&row.path.join(&norm), &row.path);
        if present(&entry)? {
            let linked = exp
                .as_ref()
                .is_ok_and(|e| entry.canonicalize().ok().as_ref() == Some(e));
            if !linked && !pe.is_some_and(|dir| pnpm_shim(&entry, &dir.join(&norm))) {
                row.blocked = Some(tf1("node.err.bin_owner_pending", "name", name));
            }
        } else if pe.is_some() {
            row.blocked = Some(tf1("node.err.pnpm_bin_missing", "name", name));
        }
    }
    Ok((row, real.to_owned()))
}
pub(crate) fn normalize_script(script: &str) -> Result<PathBuf> {
    let ok = !script.is_empty() && !script.contains('\\') && !Path::new(script).is_absolute();
    ensure(ok, t("node.err.invalid_bin_path"))?;
    let mut out = PathBuf::new();
    for part in Path::new(script).components() {
        match part {
            Component::CurDir => {}
            Component::Normal(s) => out.push(s),
            _ => return Err(t("node.err.invalid_bin_path").into()),
        }
    }
    ensure(!out.as_os_str().is_empty(), t("node.err.invalid_bin_path"))?;
    Ok(out)
}
pub(crate) fn owns_launcher(rec: &Record, launcher: &Path) -> bool {
    let Ok(data) = read_json(&rec.path.join("package.json")) else {
        return false;
    };
    let Some(real) = util::jstr(&data, "name").filter(|n| package_name(n)) else {
        return false;
    };
    let bins: Vec<&str> = match data.get("bin") {
        Some(Value::String(s)) => vec![s.as_str()],
        Some(Value::Object(m)) => m.values().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    let real_launcher = launcher.canonicalize().ok();
    for script in bins {
        let Ok(norm) = normalize_script(script) else {
            continue;
        };
        if let Ok(exp) = strict_child(&rec.path.join(&norm), &rec.path)
            && real_launcher.as_ref() == Some(&exp)
        {
            return true;
        }
        if let Some(group) = &rec.group
            && pnpm_shim(
                launcher,
                &group.join("node_modules").join(&rec.name).join(&norm),
            )
        {
            return true;
        }
    }
    let _ = real;
    false
}
pub(crate) fn pnpm_shim(bin: &Path, target: &Path) -> bool {
    let Ok(t) = path_text(target) else {
        return false;
    };
    let ok_m = bin
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() < 4096);
    let tail = format!("# cmd-shim-target={t}\n");
    let body = |s: String| s.starts_with("#!/bin/sh\n") && s.ends_with(&tail);
    !t.contains('\\') && ok_m && std::fs::read_to_string(bin).is_ok_and(body)
}
fn package_name(name: &str) -> bool {
    let comp = |s: &str| plain_component(s) && !s.bytes().any(|b| matches!(b, b'@' | b',' | b'+'));
    match name.strip_prefix('@') {
        None => comp(name),
        Some(r) => r.split_once('/').is_some_and(|(s, n)| comp(s) && comp(n)),
    }
}
pub(crate) fn package_spec(spec: &str) -> Result<(&str, Option<&str>)> {
    let off = usize::from(spec.starts_with('@'));
    let at = spec.get(off..).and_then(|t| t.find('@'));
    let (name, ver) = at.map_or((spec, None), |i| {
        (&spec[..i + off], Some(&spec[i + off + 1..]))
    });
    let v0 = |b: &u8| b.is_ascii_alphanumeric() || b"^~*".contains(b);
    let vb = |b: u8| b.is_ascii_alphanumeric() || b".+-_^~*".contains(&b);
    let bad = ver.is_some_and(|v| !v.as_bytes().first().is_some_and(v0) || !v.bytes().all(vb));
    let ok = package_name(name) && !name.bytes().any(|b| b.is_ascii_uppercase()) && !bad;
    ensure(ok, t("node.err.invalid_spec"))?;
    Ok((name, ver))
}
pub(crate) fn exact_version(spec: &str) -> Option<&str> {
    let ver = package_spec(spec).ok()?.1?;
    let s = ver.strip_prefix('v').unwrap_or(ver);
    let core = s.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let dig = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
    let ok = (0..3).all(|_| parts.next().is_some_and(dig)) && parts.next().is_none();
    ok.then_some(s)
}
pub(super) fn command(sc: &Scope, act: Action, id: &str) -> Vec<String> {
    let npm = sc.1 == Kind::Npm;
    let verb = match (npm, act) {
        (true, Action::Install) => "install",
        (false, Action::Install) => "add",
        (_, Action::Upgrade { .. }) => "update",
        (true, Action::Uninstall) => "uninstall",
        (false, Action::Uninstall) => "remove",
    };
    let mut args = vec![verb.into(), "-g".into()];
    if npm {
        args.extend(["--prefix".into(), util::disp(&sc.0)]);
    }
    if act == (Action::Upgrade { latest: true }) {
        args.push("--latest".into());
    }
    args.push(id.into());
    args
}
fn node_env(cwd: &Path, pnpm: bool) -> Result<Environment> {
    let mut out = environment(cwd)?;
    if let Some(p) = env::var_os("PATH") {
        out.insert("PATH".into(), p);
    }
    let mut seen = BTreeSet::new();
    for (key, val) in env::vars_os() {
        let Some(k) = key.to_str() else { continue };
        let low = k.to_ascii_lowercase();
        let inj = matches!(
            low.as_str(),
            "node_options" | "node_path" | "node_compile_cache" | "bash_env" | "env"
        ) || low.starts_with("dyld_")
            || low.starts_with("ld_");
        ensure(
            !inj || val.is_empty(),
            &tf1("node.err.preload_env", "key", k),
        )?;
        let pre = low
            .strip_prefix("npm_config_")
            .or_else(|| low.strip_prefix("pnpm_"));
        let Some(name) = pre else { continue };
        if low == "pnpm_home" && pnpm {
            out.insert(k.into(), val);
        } else if !low.starts_with("pnpm_") || pnpm {
            let ok = safe_key(&name.replace('_', "-"), pnpm) && seen.insert(low.clone());
            ensure(ok, &tf1("node.err.env_var", "key", k))?;
            out.insert(low.into(), val);
        }
    }
    Ok(out)
}
type Settings = BTreeMap<String, String>;
fn env_path(env: &Environment, key: &str) -> Result<Option<PathBuf>> {
    let f = |p| absolute(Path::new(p)).map(Path::to_path_buf);
    env.get(OsStr::new(key)).map(f).transpose()
}
fn first_path(cands: &[Option<&Path>]) -> Result<Option<PathBuf>> {
    let f = |p| absolute(p).map(Path::to_path_buf);
    cands.iter().copied().flatten().next().map(f).transpose()
}
fn read_cfg(path: &Path, sep: char, pnpm: bool) -> Result<Settings> {
    let real = physical(path)?;
    if !present(&real)? {
        return Ok(BTreeMap::new());
    }
    parse_settings(&util::read_regular_limited(&real, 256 * 1024)?, sep, pnpm)
}
pub(crate) fn parse_settings(text: &str, sep: char, pnpm: bool) -> Result<Settings> {
    let mut out = BTreeMap::new();
    let keep = |l: &&str| !l.is_empty() && !l.starts_with(['#', ';']);
    for line in text.lines().map(str::trim).filter(keep) {
        let split = if sep == ':' {
            line.char_indices().find_map(|(i, c)| {
                (c == ':' && line[i + 1..].chars().next().is_none_or(char::is_whitespace))
                    .then(|| (&line[..i], &line[i + 1..]))
            })
        } else {
            line.split_once(sep)
        };
        let (k, v) = split.ok_or_else(|| t("node.err.setting_format"))?;
        let (k, v) = (k.trim(), v.trim());
        let bad = v.contains(['$', '\\', '"', '\'', '#', ';', '{', '}', '[', ']'])
            || v.starts_with(['&', '*', '!', '>', '|']);
        let ok = safe_key(k, pnpm) && !out.contains_key(k) && !bad;
        ensure(ok, &tf1("node.err.setting_key", "key", k))?;
        out.insert(k.into(), v.into());
    }
    Ok(out)
}
pub(crate) fn safe_key(key: &str, pnpm: bool) -> bool {
    if key.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    } // CE-E9
    let reg = key
        .strip_prefix('@')
        .and_then(|r| r.strip_suffix(":registry"));
    let scope_reg = reg.is_some_and(|s| plain_component(s) && !s.contains(':'));
    let sufs = [":_authToken", ":_password", ":username"];
    let auth = key.strip_prefix("//").is_some_and(|r| {
        sufs.iter()
            .any(|s| r.strip_suffix(s).is_some_and(|h| !h.is_empty()))
    });
    SAFE_KEYS.split_whitespace().any(|k| k == key)
        || (pnpm && PNPM_KEYS.split_whitespace().any(|k| k == key))
        || scope_reg
        || auth
}
