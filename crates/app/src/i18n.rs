use crate::terminal::operation::{self as op, OutputFormat};
use crate::{cli::output_format, output};
use serde_json::json;
#[cfg(test)]
use std::cell::Cell;
use std::collections::BTreeMap;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};
use std::{ffi::OsStr, fs, process::ExitCode};
#[cfg(test)]
thread_local! {
    static TEST_LANG: Cell<Option<Lang>> = const { Cell::new(None) };
}
const EN_RAW: &str = include_str!("../locales/en.toml");
const ZH_RAW: &str = include_str!("../locales/zh-CN.toml");
static ACTIVE: AtomicU8 = AtomicU8::new(0);
static SOURCE: AtomicU8 = AtomicU8::new(0);
static EN_MAP: OnceLock<BTreeMap<String, String>> = OnceLock::new();
static ZH_MAP: OnceLock<BTreeMap<String, String>> = OnceLock::new();
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lang {
    En = 0,
    ZhCn = 1,
}
impl Lang {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "en" | "en-us" | "en_us" | "en-gb" | "en_gb" | "english" => Some(Self::En),
            "zh" | "zh-cn" | "zh_cn" | "zh-hans" | "zh_hans" | "chinese" => Some(Self::ZhCn),
            _ => None,
        }
    }
    pub(crate) const fn code(self) -> &'static str {
        ["en", "zh-CN"][self as usize]
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Default = 0,
    Config = 1,
    Env = 2,
    Flag = 3,
}
impl Source {
    pub(crate) const fn id(self) -> &'static str {
        ["default", "config", "env", "flag"][self as usize]
    }
}
pub(crate) fn init() {
    let flag = scan_lang_flag(std::env::args_os().skip(1));
    let env = std::env::var("MO_LANG").ok();
    let cfg = config_path().and_then(|p| fs::read_to_string(p).ok());
    let (lang, src) = resolve_with(flag.as_deref(), env.as_deref(), cfg.as_deref());
    ACTIVE.store(lang as u8, Ordering::Relaxed);
    SOURCE.store(src as u8, Ordering::Relaxed);
}
pub(crate) fn resolve_with(
    flag: Option<&str>,
    env: Option<&str>,
    cfg: Option<&str>,
) -> (Lang, Source) {
    for (v, s) in [(flag, Source::Flag), (env, Source::Env)] {
        if let Some(l) = v.and_then(Lang::parse) {
            return (l, s);
        }
    }
    cfg.and_then(parse_config_lang)
        .map_or((Lang::En, Source::Default), |l| (l, Source::Config))
}
pub(crate) fn parse_config_lang(raw: &str) -> Option<Lang> {
    let doc = toml::from_str::<toml::Table>(raw).ok()?;
    doc.get("lang")?.as_str().and_then(Lang::parse)
}
fn scan_lang_flag(args: impl IntoIterator<Item = std::ffi::OsString>) -> Option<String> {
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        if arg == OsStr::new("--") {
            break;
        }
        let Some(s) = arg.to_str() else { continue };
        if s == "--lang" {
            return it.next().and_then(|v| v.to_str().map(str::to_owned));
        }
        if let Some(val) = s.strip_prefix("--lang=") {
            return Some(val.to_owned());
        }
    }
    None
}
pub(crate) fn current() -> Lang {
    #[cfg(test)]
    if let Some(l) = TEST_LANG.with(Cell::get) {
        return l;
    }
    [Lang::En, Lang::ZhCn][ACTIVE.load(Ordering::Relaxed).min(1) as usize]
}
#[cfg(test)]
pub(crate) fn with_test_lang<T>(lang: Lang, f: impl FnOnce() -> T) -> T {
    struct Reset(Option<Lang>);
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_LANG.with(|c| c.set(self.0));
        }
    }
    let _guard = Reset(TEST_LANG.with(|c| c.replace(Some(lang))));
    f()
}
pub(crate) fn source() -> Source {
    [Source::Default, Source::Config, Source::Env, Source::Flag]
        [SOURCE.load(Ordering::Relaxed).min(3) as usize]
}
pub(crate) fn set(lang: Lang) {
    ACTIVE.store(lang as u8, Ordering::Relaxed);
}
pub(crate) fn is_zh() -> bool {
    current() == Lang::ZhCn
}
pub(crate) fn config_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from)
        && p.is_absolute()
    {
        return Some(p.join("macops/config.toml"));
    }
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(|h| PathBuf::from(h).join(".config/macops/config.toml"))
}
fn flatten_table(prefix: &str, table: &toml::Table, out: &mut BTreeMap<String, String>) {
    for (k, v) in table {
        let sep = [".", ""][usize::from(prefix.is_empty())];
        let full = format!("{prefix}{sep}{k}");
        match v {
            toml::Value::String(s) => {
                out.insert(full, s.clone());
            }
            toml::Value::Table(sub) => flatten_table(&full, sub, out),
            _ => {}
        }
    }
}
pub(crate) fn parse_catalog(raw: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if let Ok(table) = toml::from_str::<toml::Table>(raw) {
        flatten_table("", &table, &mut out);
    }
    out
}
fn en_map() -> &'static BTreeMap<String, String> {
    EN_MAP.get_or_init(|| parse_catalog(EN_RAW))
}
fn zh_map() -> &'static BTreeMap<String, String> {
    ZH_MAP.get_or_init(|| parse_catalog(ZH_RAW))
}
pub(crate) fn t_en(key: &'static str) -> &'static str {
    en_map().get(key).map_or(key, String::as_str)
}
pub(crate) fn canonical_label(val: &str) -> &str {
    if !is_zh() {
        return val;
    }
    zh_map()
        .iter()
        .find(|(_, v)| v.as_str() == val)
        .and_then(|(k, _)| en_map().get(k))
        .map_or(val, String::as_str)
}
pub(crate) fn t(key: &'static str) -> &'static str {
    t_dyn(key).unwrap_or(key)
}
pub(crate) fn t_dyn(key: &str) -> Option<&'static str> {
    let primary = [en_map(), zh_map()][usize::from(current() != Lang::En)];
    primary
        .get(key)
        .or_else(|| en_map().get(key))
        .map(String::as_str)
}
pub(crate) fn tf(key: &'static str, vars: &[(&str, &str)]) -> String {
    vars.iter().fold(t(key).to_owned(), |s, (n, v)| {
        s.replace(&format!("{{{n}}}"), v)
    })
}
pub(crate) fn tf1(key: &'static str, name: &str, val: &str) -> String {
    t(key).replace(&format!("{{{name}}}"), val)
}
pub(crate) fn tf2(k: &'static str, a: &str, av: &str, b: &str, bv: &str) -> String {
    tf(k, &[(a, av), (b, bv)])
}
pub(crate) fn pick(cond: bool, a: &'static str, b: &'static str) -> &'static str {
    t([a, b][usize::from(cond)])
}
#[cfg(test)]
pub(crate) fn raw_catalogs() -> (&'static str, &'static str) {
    (EN_RAW, ZH_RAW)
}
pub(crate) fn run(lang: Option<&str>, preview: bool) -> io::Result<ExitCode> {
    lang.map_or_else(show, |raw| set_config(raw, preview))
}
fn show() -> io::Result<ExitCode> {
    let (lang, src, path) = (current(), source(), config_path());
    let path_str = path.as_deref().map_or_else(String::new, crate::util::disp);
    let exists = path.as_deref().is_some_and(Path::is_file);
    match output_format() {
        OutputFormat::Json => {
            let doc = json!({"lang": lang.code(), "source": src.id(), "config_path": path_str, "config_exists": exists});
            op::emit_json(&doc)?;
        }
        OutputFormat::Tsv => {
            let clean = output::sanitize(&path_str, false);
            writeln!(io::stdout(), "{}\t{}\t{clean}", lang.code(), src.id())?;
        }
        OutputFormat::Text => {
            let ks = [
                "lang.src.default",
                "lang.src.config",
                "lang.src.env",
                "lang.src.flag",
            ];
            let (src_lbl, state) = (
                t(ks[src as usize]),
                pick(exists, "lang.state.missing", "lang.state.exists"),
            );
            let (mut out, clean) = (io::stdout(), output::sanitize(&path_str, false));
            writeln!(out, "{}  {}", t("lang.field.current"), lang.code())?;
            writeln!(out, "{}  {src_lbl}", t("lang.field.source"))?;
            writeln!(out, "{}  {clean} ({state})", t("lang.field.config"))?;
            writeln!(out, "{}", t("lang.hint.switch"))?;
        }
    }
    Ok(ExitCode::SUCCESS)
}
fn check_no_symlink(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => {
            let p = output::sanitize(&crate::util::disp(path), false);
            Err(tf1("lang.err.symlink", "path", &p))
        }
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}
fn check_config_chain() -> Result<(PathBuf, PathBuf), String> {
    let no_h = || t("lang.err.no_home").to_owned();
    let xdg = crate::util::env_path("XDG_CONFIG_HOME").filter(|p| p.is_absolute());
    let target = if let Some(xdg) = xdg {
        let mut cur = PathBuf::new();
        for comp in xdg.components() {
            match comp {
                std::path::Component::ParentDir => {
                    let p = output::sanitize(&crate::util::disp(&xdg), false);
                    return Err(tf1("lang.err.symlink", "path", &p));
                }
                std::path::Component::CurDir => continue,
                _ => cur.push(comp),
            }
            if cur != Path::new("/") && !matches!(cur.to_str(), Some("/var" | "/tmp" | "/etc")) {
                check_no_symlink(&cur)?;
            }
        }
        let anc = xdg
            .ancestors()
            .find(|a| a.symlink_metadata().is_ok())
            .ok_or_else(no_h)?;
        let base = anc.canonicalize().map_err(|e| e.to_string())?;
        let rel = xdg.strip_prefix(anc).unwrap_or(Path::new(""));
        let path = base.join(rel).join("macops/config.toml");
        crate::dispatch::path_chain(&base, &path)?;
        path
    } else {
        let home = crate::dispatch::home()?;
        let path = home.path.join(".config/macops/config.toml");
        crate::dispatch::path_chain(&home.path, &path)?;
        path
    };
    let par = target.parent().map(Path::to_path_buf).ok_or_else(no_h)?;
    Ok((target, par))
}
fn build_config_content(path: &Path, lang: Lang) -> Result<String, String> {
    let entry = format!("lang = \"{}\"", lang.code());
    if !path.exists() {
        return Ok(format!("{entry}\n"));
    }
    let raw = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let pe = |e: toml::de::Error| tf1("lang.err.parse", "err", &e.to_string());
    let _: toml::Table = toml::from_str(&raw).map_err(pe)?;
    let is_lang = |s: &str| {
        let Some((lhs, _)) = s.split_once('=') else {
            return false;
        };
        let lhs = lhs.trim();
        !lhs.is_empty()
            && toml::from_str::<toml::Table>(&format!("{lhs} = 0"))
                .is_ok_and(|t| t.len() == 1 && t.contains_key("lang"))
    };
    let (mut out, mut replaced, mut in_section, mut skip_delim) = (Vec::new(), false, false, None);
    for line in raw.lines() {
        if let Some(d) = skip_delim {
            if line.contains(d) {
                skip_delim = None;
            }
            continue;
        }
        let trimmed = line.trim_start();
        if trimmed.starts_with('[') {
            in_section = true;
        }
        if !in_section && !replaced && is_lang(trimmed) {
            let rhs = trimmed.split_once('=').map_or("", |(_, r)| r.trim_start());
            skip_delim = ["\"\"\"", "'''"]
                .into_iter()
                .find(|&d| rhs.strip_prefix(d).is_some_and(|r| !r.contains(d)));
            out.push(entry.clone());
            replaced = true;
        } else {
            out.push(line.to_owned());
        }
    }
    if !replaced {
        out.insert(0, entry);
    }
    let candidate = format!("{}\n", out.join("\n"));
    let parsed: toml::Table = toml::from_str(&candidate).map_err(pe)?;
    if parsed.get("lang").and_then(toml::Value::as_str) != Some(lang.code()) {
        return Err(tf1("lang.err.parse", "err", "lang verification failed"));
    }
    Ok(candidate)
}
fn set_config(raw: &str, preview: bool) -> io::Result<ExitCode> {
    let fail = |c: u8, m: &str| {
        op::error(m)?;
        Ok(ExitCode::from(c))
    };
    let Some(lang) = Lang::parse(raw) else {
        let s = output::sanitize(raw, false);
        return fail(2, &tf1("lang.err.invalid", "value", &s));
    };
    let (path, parent) = match check_config_chain() {
        Ok(v) => v,
        Err(m) => return fail(4, &m),
    };
    let content = match build_config_content(&path, lang) {
        Ok(c) => c,
        Err(m) => return fail(4, &m),
    };
    let disp = output::sanitize(&crate::util::disp(&path), false);
    if crate::cli::preview_only(preview) {
        if output_format() == OutputFormat::Json {
            let doc = json!({"action": "lang_set", "preview": true, "path": disp, "lang": lang.code(), "content": content});
            return op::emit_json(&doc).map(|()| ExitCode::SUCCESS);
        }
        let msg = tf("lang.preview", &[("path", &disp), ("lang", lang.code())]);
        writeln!(io::stdout(), "{msg}")?;
        write!(io::stdout(), "{content}")?;
        return Ok(ExitCode::SUCCESS);
    }
    fs::create_dir_all(&parent)?;
    let tmp = parent.join(format!(".config.toml.{}.tmp", std::process::id()));
    fs::write(&tmp, &content)?;
    fs::rename(&tmp, &path)?;
    if !matches!(source(), Source::Flag | Source::Env) {
        set(lang);
        SOURCE.store(Source::Config as u8, Ordering::Relaxed);
    }
    let msg = tf("lang.updated", &[("lang", lang.code()), ("path", &disp)]);
    writeln!(io::stdout(), "{msg}")?;
    Ok(ExitCode::SUCCESS)
}
