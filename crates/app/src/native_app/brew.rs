use super::execution::{
    Environment, Launch, Workspace, absolute, entries, environment, physical, present,
};
use super::{Action, Issue, Kind, Manager, Record, Result, Scope, Snapshot, ensure, is_exec, leaf};
use super::{path_text, plain_component, read_json, strict_child};
use crate::{object::ObjectKey, util};
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::{env, ffi::OsStr};

const ALLOWED: &str = "HOMEBREW_NO_AUTO_UPDATE HOMEBREW_NO_ANALYTICS HOMEBREW_NO_INSTALL_FROM_API \
    HOMEBREW_CACHE HOMEBREW_LOGS HOMEBREW_TEMP HOMEBREW_XDG_CONFIG_HOME HOMEBREW_CASK_OPTS \
    HOMEBREW_NO_AUTOREMOVE HOMEBREW_NO_INSTALL_CLEANUP HOMEBREW_NO_INSTALLED_DEPENDENTS_CHECK";

fn is_allowed(k: &str) -> bool {
    ALLOWED.split_whitespace().any(|x| x == k)
}
fn brew_root(p: &Path) -> Result<&Path> {
    let dir = p.parent().filter(|d| d.ends_with("bin"));
    dir.and_then(Path::parent)
        .ok_or_else(|| "未核实 brew 布局".into())
}
pub(super) fn inspect(entry: &Path, ws: &Workspace) -> Result<Snapshot> {
    let prog = entry.canonicalize().map_err(|e| e.to_string())?;
    is_exec(&prog).map_err(|_| "brew 不可执行".to_owned())?;
    let (repo, prefix, env_map) = (
        brew_root(&prog)?,
        physical(brew_root(entry)?)?,
        brew_env(&ws.cwd)?,
    );
    audit_configs(&prefix, &env_map)?;
    let alt = repo.join("Cellar");
    let cellar = resolve_root("HOMEBREW_CELLAR", &prefix.join("Cellar"), Some(&alt))?;
    let caskroom = resolve_root("HOMEBREW_CASKROOM", &prefix.join("Caskroom"), None)?;
    ensure(cellar != caskroom, "Homebrew 安装根超出已核实布局")?;
    let scopes = vec![Scope(cellar, Kind::Formula), Scope(caskroom, Kind::Cask)];
    let (mut records, mut issues) = (Vec::new(), Vec::new());
    for sc in &scopes {
        match scan_scope(sc) {
            Ok((r, i)) => (records.extend(r), issues.extend(i)),
            Err(r) => ((), issues.push((sc.0.clone(), None, r))),
        };
    }
    let head = (
        Manager::Brew,
        entry.into(),
        Launch::with_env(entry, env_map),
    );
    Ok(Snapshot::new(head, (scopes, records, issues), None))
}
fn resolve_root(key: &str, def: &Path, alt: Option<&Path>) -> Result<PathBuf> {
    if let Some(raw) = util::env_path(key) {
        return physical(&raw);
    }
    if !present(def)?
        && let Some(a) = alt
        && present(a)?
    {
        return physical(a);
    }
    physical(def)
}
fn brew_env(cwd: &Path) -> Result<Environment> {
    let mut out = environment(cwd)?;
    if let Some(p) = env::var_os("PATH") {
        out.insert("PATH".into(), p);
    }
    for (k, v) in env::vars_os() {
        let Some(name) = k.to_str() else { continue };
        if name == "HOMEBREW_PREFIX" || !name.starts_with("HOMEBREW_") {
            continue;
        } // CE-E1
        if matches!(name, "HOMEBREW_CELLAR" | "HOMEBREW_CASKROOM") {
            if !v.is_empty() {
                absolute(Path::new(&v))?;
                out.insert(k, v);
            }
        } else if is_allowed(name) {
            out.insert(k, v);
        } else {
            return Err(format!("Homebrew 环境设置 {name} 未核实"));
        }
    }
    Ok(out)
}
/// Audit `/etc` and `<prefix>` `brew.env` before user `brew.env` (CE-E1).
fn audit_configs(prefix: &Path, env: &Environment) -> Result<()> {
    let mut xdg = None;
    for p in [
        PathBuf::from("/etc/homebrew/brew.env"),
        prefix.join("etc/homebrew/brew.env"),
    ] {
        if let Some(found) = audit_env(&p)? {
            xdg = Some(found);
        }
    }
    let get = |k| env.get(OsStr::new(k));
    let fb = get("HOMEBREW_XDG_CONFIG_HOME").or_else(|| get("XDG_CONFIG_HOME"));
    let user = if let Some(d) = xdg.or_else(|| fb.map(PathBuf::from)) {
        d.join("homebrew/brew.env")
    } else {
        PathBuf::from(get("HOME").ok_or("无法定位 Homebrew 用户配置")?).join(".homebrew/brew.env")
    };
    audit_env(&user).map(|_| ())
}
pub(crate) fn audit_env(path: &Path) -> Result<Option<PathBuf>> {
    let real = physical(path)?;
    if !present(&real)? {
        return Ok(None);
    }
    let (raw, mut xdg) = (util::read_regular_limited(&real, 256 * 1024)?, None);
    let keep = |l: &&str| !l.is_empty() && !l.starts_with('#');
    for line in raw.lines().map(str::trim).filter(keep) {
        let (k, v) = line
            .split_once('=')
            .ok_or("Homebrew brew.env 格式无法核实")?;
        let (k, v) = (k.trim(), v.trim().trim_matches(['"', '\'']));
        ensure(is_allowed(k), &format!("brew.env 设置 {k} 无法核验"))?;
        if k == "HOMEBREW_XDG_CONFIG_HOME" && !v.is_empty() {
            xdg = Some(absolute(Path::new(v))?.into());
        }
    }
    Ok(xdg)
}
fn scan_scope(sc: &Scope) -> Result<(Vec<Record>, Vec<Issue>)> {
    let (mut recs, mut issues) = (Vec::new(), Vec::new());
    if !present(&sc.0)? {
        return Ok((recs, issues));
    }
    let mut seen = BTreeSet::new(); // CE-E10
    for root in visible_dirs(&sc.0)? {
        let name = leaf(&root)?.to_owned();
        if !plain_component(&name) || !seen.insert(name.to_ascii_lowercase()) {
            issues.push((
                sc.0.clone(),
                Some(name),
                "存在无效或仅大小写不同的目录".into(),
            ));
            continue;
        }
        let found = if sc.1 == Kind::Formula {
            scan_formula(&sc.0, &root, &name)
        } else {
            scan_cask(&sc.0, &root, &name)
        };
        match found {
            Ok(rows) => recs.extend(rows),
            Err(r) => issues.push((sc.0.clone(), Some(name), r)),
        }
    }
    Ok((recs, issues))
}
fn scan_formula(scope: &Path, root: &Path, name: &str) -> Result<Vec<Record>> {
    ensure(
        strict_child(root, scope)? == root,
        "Homebrew 目录含非定点链接",
    )?;
    let paths = visible_dirs(root)?;
    ensure(!paths.is_empty(), &format!("formula {name} 缺少版本目录"))?;
    let (sc, mut out) = (path_text(scope)?, Vec::with_capacity(paths.len()));
    for path in paths {
        let ver = leaf(&path)?.to_owned();
        let ok = plain_component(&ver) && strict_child(&path, root)? == path;
        ensure(ok, "formula keg 无效")?;
        let id = brew_id(&read_json(&path.join("INSTALL_RECEIPT.json"))?, name)?;
        let key = ObjectKey::new("homebrew", &id, sc);
        out.push(Record::new(Kind::Formula, key, name, &ver, path));
    }
    Ok(out)
}
fn scan_cask(scope: &Path, root: &Path, name: &str) -> Result<Vec<Record>> {
    let meta = root.join(".metadata");
    let ok = strict_child(root, scope)? == root && strict_child(&meta, root)? == meta;
    ensure(ok, "cask 目录无法核实")?;
    let tab = read_json(&meta.join("INSTALL_RECEIPT.json"))?;
    let (id, vpaths) = (brew_id(&tab, name)?, visible_dirs(&meta)?);
    let ver_s = tab.pointer("/source/version").and_then(Value::as_str);
    let tv = ver_s
        .filter(|v| plain_component(v))
        .ok_or("cask 收据缺少有效版本")?;
    let has_v = vpaths.iter().any(|p| leaf(p).ok() == Some(tv));
    ensure(has_v, "cask 收据版本不一致")?;
    let (sc, mut rows) = (path_text(scope)?, Vec::new());
    for vp in &vpaths {
        let ver = leaf(vp)?;
        ensure(plain_component(ver), "Homebrew 版本无效")?;
        for ts in visible_dirs(vp)? {
            let dir = ts.join("Casks");
            let ok = strict_child(&dir, &meta)? == dir && entries(&dir)?.len() == 1;
            ensure(ok, "cask 记录不完整")?;
            let key = ObjectKey::new("homebrew", &id, sc);
            rows.push(Record::new(Kind::Cask, key, name, ver, ts));
        }
    }
    ensure(!rows.is_empty(), &format!("cask {name} 缺少安装记录"))?;
    Ok(rows)
}
fn visible_dirs(root: &Path) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for p in entries(root)? {
        let m = p.symlink_metadata().map_err(|e| e.to_string())?;
        if !leaf(&p)?.starts_with('.') && (m.is_dir() || m.is_symlink()) {
            out.push(p);
        }
    }
    Ok(out)
}
fn brew_id(tab: &Value, name: &str) -> Result<String> {
    let raw = tab.pointer("/source/tap").and_then(Value::as_str);
    let ok = |t: &&str| !t.is_empty() && !t.chars().any(char::is_control);
    let id = format!("{}/{name}", raw.filter(ok).ok_or("收据缺少来源")?);
    qualified_name(&id)?;
    Ok(id)
}
pub(super) fn qualified_name(spec: &str) -> Result<&str> {
    let mut it = spec.split('/');
    match (it.next(), it.next(), it.next(), it.next()) {
        (Some(a), Some(b), Some(n), None) if [a, b, n].into_iter().all(plain_component) => Ok(n),
        _ => Err("Homebrew 需要完整的 owner/tap/name".into()),
    }
}
pub(super) fn command(sc: &Scope, act: Action, id: &str) -> Result<Vec<String>> {
    qualified_name(id)?;
    let verb = match act {
        Action::Install => "install",
        Action::Upgrade { .. } => "upgrade",
        Action::Uninstall => "uninstall",
    };
    let flag = ["--cask", "--formula"][usize::from(sc.1 == Kind::Formula)];
    Ok(vec![verb.into(), flag.into(), id.into()])
}
