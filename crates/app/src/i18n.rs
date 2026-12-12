use crate::cli::output_format;
use crate::output;
use crate::terminal::operation::{self as op, OutputFormat};
use serde_json::json;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

#[cfg(test)]
use std::cell::Cell;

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
        match self {
            Self::En => "en",
            Self::ZhCn => "zh-CN",
        }
    }

    const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::ZhCn,
            _ => Self::En,
        }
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
        match self {
            Self::Default => "default",
            Self::Config => "config",
            Self::Env => "env",
            Self::Flag => "flag",
        }
    }

    const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Config,
            2 => Self::Env,
            3 => Self::Flag,
            _ => Self::Default,
        }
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
    cfg_text: Option<&str>,
) -> (Lang, Source) {
    if let Some(l) = flag.and_then(Lang::parse) {
        return (l, Source::Flag);
    }
    if let Some(l) = env.and_then(Lang::parse) {
        return (l, Source::Env);
    }
    if let Some(l) = cfg_text.and_then(parse_config_lang) {
        return (l, Source::Config);
    }
    (Lang::En, Source::Default)
}

pub(crate) fn parse_config_lang(raw: &str) -> Option<Lang> {
    let table: toml::Table = toml::from_str(raw).ok()?;
    table
        .get("lang")
        .and_then(toml::Value::as_str)
        .and_then(Lang::parse)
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
    Lang::from_u8(ACTIVE.load(Ordering::Relaxed))
}

#[cfg(test)]
pub(crate) fn with_test_lang<T>(lang: Lang, f: impl FnOnce() -> T) -> T {
    struct Reset(Option<Lang>);
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_LANG.with(|c| c.set(self.0));
        }
    }
    let prev = TEST_LANG.with(|c| c.replace(Some(lang)));
    let _guard = Reset(prev);
    f()
}

pub(crate) fn source() -> Source {
    Source::from_u8(SOURCE.load(Ordering::Relaxed))
}

pub(crate) fn set(lang: Lang) {
    ACTIVE.store(lang as u8, Ordering::Relaxed);
}

pub(crate) fn is_zh() -> bool {
    current() == Lang::ZhCn
}

pub(crate) fn config_path() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        let p = PathBuf::from(xdg);
        if p.is_absolute() {
            return Some(p.join("macops").join("config.toml"));
        }
    }
    std::env::var_os("HOME").filter(|h| !h.is_empty()).map(|h| {
        PathBuf::from(h)
            .join(".config")
            .join("macops")
            .join("config.toml")
    })
}

fn flatten_table(prefix: &str, table: &toml::Table, out: &mut BTreeMap<String, String>) {
    for (k, v) in table {
        let full = if prefix.is_empty() {
            k.clone()
        } else {
            format!("{prefix}.{k}")
        };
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

pub(crate) fn t(key: &'static str) -> &'static str {
    let primary = match current() {
        Lang::En => en_map(),
        Lang::ZhCn => zh_map(),
    };
    primary
        .get(key)
        .or_else(|| en_map().get(key))
        .map_or(key, String::as_str)
}

pub(crate) fn t_dyn(key: &str) -> Option<&'static str> {
    let primary = match current() {
        Lang::En => en_map(),
        Lang::ZhCn => zh_map(),
    };
    primary
        .get(key)
        .or_else(|| en_map().get(key))
        .map(String::as_str)
}

pub(crate) fn tf(key: &'static str, vars: &[(&str, &str)]) -> String {
    let mut s = t(key).to_owned();
    for (name, val) in vars {
        let pat = format!("{{{name}}}");
        s = s.replace(&pat, val);
    }
    s
}

#[cfg(test)]
pub(crate) fn raw_catalogs() -> (&'static str, &'static str) {
    (EN_RAW, ZH_RAW)
}

pub(crate) fn run(lang: Option<&str>, preview: bool) -> io::Result<ExitCode> {
    match lang {
        None => show(),
        Some(raw) => set_config(raw, preview),
    }
}

fn show() -> io::Result<ExitCode> {
    let lang = current();
    let src = source();
    let path = config_path();
    let path_str = path
        .as_deref()
        .map_or_else(String::new, |p| p.display().to_string());
    let exists = path.as_deref().is_some_and(Path::is_file);
    match output_format() {
        OutputFormat::Json => {
            let v = json!({
                "lang": lang.code(),
                "source": src.id(),
                "config_path": path_str,
                "config_exists": exists,
            });
            writeln!(io::stdout(), "{v}")?;
        }
        OutputFormat::Tsv => {
            writeln!(
                io::stdout(),
                "{}\t{}\t{}",
                lang.code(),
                src.id(),
                output::sanitize(&path_str, false)
            )?;
        }
        OutputFormat::Text => {
            let src_lbl = match src {
                Source::Default => t("lang.src.default"),
                Source::Config => t("lang.src.config"),
                Source::Env => t("lang.src.env"),
                Source::Flag => t("lang.src.flag"),
            };
            let state = if exists {
                t("lang.state.exists")
            } else {
                t("lang.state.missing")
            };
            let mut out = io::stdout();
            writeln!(out, "{}  {}", t("lang.field.current"), lang.code())?;
            writeln!(out, "{}  {src_lbl}", t("lang.field.source"))?;
            writeln!(
                out,
                "{}  {} ({state})",
                t("lang.field.config"),
                output::sanitize(&path_str, false)
            )?;
            writeln!(out, "{}", t("lang.hint.switch"))?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn check_no_symlink(path: &Path) -> Result<(), String> {
    if let Ok(meta) = fs::symlink_metadata(path)
        && meta.file_type().is_symlink()
    {
        return Err(tf(
            "lang.err.symlink",
            &[(
                "path",
                &output::sanitize(&path.display().to_string(), false),
            )],
        ));
    }
    Ok(())
}

fn is_lang_key_line(trimmed: &str) -> bool {
    let Some((lhs, _)) = trimmed.split_once('=') else {
        return false;
    };
    let lhs = lhs.trim();
    !lhs.is_empty()
        && toml::from_str::<toml::Table>(&format!("{lhs} = 0"))
            .is_ok_and(|t| t.len() == 1 && t.contains_key("lang"))
}

fn multiline_delim(val: &str) -> Option<&'static str> {
    let v = val.trim_start();
    for d in ["\"\"\"", "'''"] {
        if let Some(rest) = v.strip_prefix(d)
            && !rest.contains(d)
        {
            return Some(d);
        }
    }
    None
}

fn build_config_content(path: &Path, lang: Lang) -> Result<String, String> {
    let entry = format!("lang = \"{}\"", lang.code());
    if !path.exists() {
        return Ok(format!("{entry}\n"));
    }
    let raw = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let _: toml::Table =
        toml::from_str(&raw).map_err(|e| tf("lang.err.parse", &[("err", &e.to_string())]))?;
    let (mut out, mut replaced, mut in_section, mut skip_delim) =
        (Vec::new(), false, false, None::<&'static str>);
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
        if !in_section && !replaced && is_lang_key_line(trimmed) {
            if let Some((_, rhs)) = trimmed.split_once('=') {
                skip_delim = multiline_delim(rhs);
            }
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
    let parsed: toml::Table =
        toml::from_str(&candidate).map_err(|e| tf("lang.err.parse", &[("err", &e.to_string())]))?;
    if parsed.get("lang").and_then(toml::Value::as_str) != Some(lang.code()) {
        return Err(tf("lang.err.parse", &[("err", "lang verification failed")]));
    }
    Ok(candidate)
}

fn set_config(raw: &str, preview: bool) -> io::Result<ExitCode> {
    let Some(lang) = Lang::parse(raw) else {
        op::error(&tf(
            "lang.err.invalid",
            &[("value", &output::sanitize(raw, false))],
        ))?;
        return Ok(ExitCode::from(2));
    };
    let Some(path) = config_path() else {
        op::error(t("lang.err.no_home"))?;
        return Ok(ExitCode::from(4));
    };
    let Some(parent) = path.parent() else {
        op::error(t("lang.err.no_home"))?;
        return Ok(ExitCode::from(4));
    };
    if let Err(m) = check_no_symlink(parent).and_then(|()| check_no_symlink(&path)) {
        op::error(&m)?;
        return Ok(ExitCode::from(4));
    }
    let content = match build_config_content(&path, lang) {
        Ok(c) => c,
        Err(m) => {
            op::error(&m)?;
            return Ok(ExitCode::from(4));
        }
    };
    let preview = crate::cli::preview_only(preview);
    let disp = output::sanitize(&path.display().to_string(), false);
    if preview {
        if output_format() == OutputFormat::Json {
            let doc = json!({ "action": "lang_set", "preview": true, "path": disp, "lang": lang.code(), "content": content });
            return op::emit_json(&doc).map(|()| ExitCode::SUCCESS);
        }
        writeln!(
            io::stdout(),
            "{}",
            tf("lang.preview", &[("path", &disp), ("lang", lang.code())])
        )?;
        write!(io::stdout(), "{content}")?;
        return Ok(ExitCode::SUCCESS);
    }
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(".config.toml.{}.tmp", std::process::id()));
    fs::write(&tmp, &content)?;
    fs::rename(&tmp, &path)?;
    set(lang);
    SOURCE.store(Source::Config as u8, Ordering::Relaxed);
    writeln!(
        io::stdout(),
        "{}",
        tf("lang.updated", &[("lang", lang.code()), ("path", &disp)])
    )?;
    Ok(ExitCode::SUCCESS)
}
