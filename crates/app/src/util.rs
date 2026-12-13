//! Shared helpers: shell quoting, command formatting, source keys, bounded file reads, strict JSON, exit codes, fuzzy matching, and home directory resolution.
use crate::i18n::{t, tf1, tf2};
use nix::libc::{O_NOFOLLOW, O_NONBLOCK};
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};
use std::os::unix::{fs::OpenOptionsExt as _, process::ExitStatusExt as _};
use std::path::{Path, PathBuf};
use std::process::{ExitCode, ExitStatus};
use std::{env, fmt, fs::OpenOptions, io, io::Read as _};
type Res<T> = Result<T, String>;
pub(crate) fn ok_or(ok: bool, msg: &str) -> Res<()> {
    if ok { Ok(()) } else { Err(msg.into()) }
}
pub(crate) fn ok_t(ok: bool, key: &'static str) -> Res<()> {
    if ok { Ok(()) } else { Err(t(key).into()) }
}
pub(crate) fn need<T>(val: Option<T>, key: &'static str) -> Res<T> {
    val.ok_or_else(|| t(key).into())
}
pub(crate) fn is_dangling_err(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}
pub(crate) fn disp(p: &Path) -> String {
    p.display().to_string()
}
pub(crate) fn canon_or(p: PathBuf) -> PathBuf {
    p.canonicalize().unwrap_or(p)
}
pub(crate) fn env_path(k: &str) -> Option<PathBuf> {
    env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from)
}
pub(crate) fn present(p: &Path) -> Res<bool> {
    match p.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}
pub(crate) fn read_dir_checked(dir: &Path) -> io::Result<Option<Vec<std::fs::DirEntry>>> {
    match std::fs::read_dir(dir) {
        Ok(rd) => rd.collect::<io::Result<Vec<_>>>().map(Some),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
pub(crate) fn jstr<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str).filter(|s| !s.is_empty())
}
pub(crate) fn jarr<'a>(v: &'a Value, k: &str) -> Option<&'a [Value]> {
    v.get(k).and_then(Value::as_array).map(Vec::as_slice)
}
pub(crate) fn jbool(v: &Value, k: &str) -> Option<bool> {
    v.get(k).and_then(Value::as_bool)
}
pub(crate) fn quote(arg: &str) -> String {
    const SPECIAL: &str = "'\"\\;|&<>`$*?()[]{}!#~";
    let need = |c: char| c.is_whitespace() || c.is_control() || SPECIAL.contains(c);
    if arg.is_empty() {
        "''".into()
    } else if arg.starts_with('=') || arg.chars().any(need) {
        format!("'{}'", arg.replace('\'', r"'\''"))
    } else {
        arg.into()
    }
}
/// Keep terminal escaping from changing the bytes of a copied command.
pub(crate) fn shell_arg(arg: &str) -> String {
    use std::fmt::Write as _;
    if !arg.chars().any(crate::output::escaped) {
        return quote(arg);
    }
    let mut out = String::from("$'");
    for byte in arg.bytes() {
        let _ = write!(out, "\\{byte:03o}");
    }
    out.push('\'');
    out
}
pub(crate) fn command_line(program: &Path, args: &[String]) -> String {
    let mut head = program.to_string_lossy().into_owned();
    if let (Some(name), Ok(target)) = (program.file_name(), program.canonicalize()) {
        let paths = env::var_os("PATH").unwrap_or_default();
        let abs = env::split_paths(&paths).filter(|d| d.is_absolute());
        let hit = abs.flat_map(|d| d.join(name).canonicalize()).next();
        if hit.as_deref() == Some(target.as_path()) {
            head = name.to_string_lossy().into_owned();
        }
    }
    let mut parts = vec![shell_arg(&head)];
    parts.extend(args.iter().map(|a| shell_arg(a)));
    parts.join(" ")
}
pub(crate) fn source_key(raw: &str) -> Option<String> {
    if Path::new(raw).is_absolute() {
        if raw.chars().any(char::is_control) || raw.split('/').any(|s| s == "..") {
            return None;
        }
        let t = raw.trim_end_matches('/');
        return (!t.is_empty()).then(|| t.into());
    }
    let raw = raw.trim();
    let b = raw
        .strip_prefix("https://github.com/")
        .or_else(|| raw.strip_prefix("git@github.com:"))
        .unwrap_or(raw);
    if raw.is_empty() || raw.chars().any(char::is_control) || b.split('/').any(|s| s == "..") {
        return None;
    }
    let t = b.trim_end_matches('/');
    if Path::new(t).is_absolute() {
        return Some(t.into());
    }
    let k = t.strip_suffix(".git").unwrap_or(t);
    (!k.is_empty()).then(|| k.to_ascii_lowercase())
}
fn read_regular(path: &Path, limit: usize, exact: bool) -> Res<String> {
    let (dp, mut opt) = (disp(path), OpenOptions::new());
    let err = |e: io::Error| format!("{dp} · {e}");
    let flg = O_NONBLOCK | O_NOFOLLOW;
    let file = opt.read(true).custom_flags(flg).open(path).map_err(err)?;
    if !file.metadata().map_err(err)?.is_file() {
        return Err(tf1("util.must_be_regular_file", "path", &dp));
    }
    let cap = u64::try_from(limit)
        .unwrap_or(u64::MAX)
        .saturating_add(u64::from(exact));
    let mut bytes = Vec::new();
    file.take(cap).read_to_end(&mut bytes).map_err(err)?;
    if exact && bytes.len() > limit {
        let lim = limit.to_string();
        return Err(tf2("util.file_too_large", "limit", &lim, "path", &dp));
    }
    match String::from_utf8(bytes) {
        Ok(text) => Ok(text),
        Err(u) if !exact && u.utf8_error().error_len().is_none() => {
            let n = u.utf8_error().valid_up_to();
            Ok(String::from_utf8_lossy(&u.into_bytes()[..n]).into_owned())
        }
        Err(_) => Err(tf1("util.file_not_utf8", "path", &dp)),
    }
}
pub(crate) fn read_regular_limited(path: &Path, limit: usize) -> Res<String> {
    read_regular(path, limit, true)
}
pub(crate) fn read_head_bytes(path: &Path, limit: usize) -> Res<String> {
    read_regular(path, limit, false)
}
pub(crate) fn read_json(path: &Path, limit: usize) -> Res<Value> {
    parse_json_strict(&read_regular_limited(path, limit)?)
}
pub(crate) const DEFAULT_MAX_DEPTH: usize = 128;
pub(crate) fn parse_json_strict(raw: &str) -> Res<Value> {
    parse_json_depth(raw, DEFAULT_MAX_DEPTH)
}
pub(crate) fn parse_json_depth(raw: &str, max_depth: usize) -> Res<Value> {
    let err = |e: serde_json::Error| tf1("util.json_invalid", "err", &e.to_string());
    let mut de = serde_json::Deserializer::from_str(raw);
    let val = Strict(max_depth).deserialize(&mut de).map_err(err)?;
    de.end().map_err(err)?;
    Ok(val)
}
#[derive(Clone, Copy)]
struct Strict(usize);
impl Strict {
    fn sub<E: de::Error>(self) -> Result<Self, E> {
        let e = || E::custom(t("util.json_too_deep"));
        self.0.checked_sub(1).map(Self).ok_or_else(e)
    }
}
impl<'de> DeserializeSeed<'de> for Strict {
    type Value = Value;
    fn deserialize<D: de::Deserializer<'de>>(self, de: D) -> Result<Value, D::Error> {
        de.deserialize_any(self)
    }
}
macro_rules! json_leaf {
    ($($name:ident($($arg:ident: $ty:ty)?) => $body:expr;)*) => {
        $(fn $name<E>(self $(, $arg: $ty)?) -> Result<Value, E> { Ok($body) })*
    };
}
impl<'de> Visitor<'de> for Strict {
    type Value = Value;
    fn expecting(&self, fmt: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt.write_str("JSON value")
    }
    fn visit_f64<E: de::Error>(self, val: f64) -> Result<Value, E> {
        let e = || E::custom(t("util.json_number_out_of_range"));
        Number::from_f64(val).map(Value::Number).ok_or_else(e)
    }
    json_leaf!(visit_unit() => Value::Null; visit_bool(v: bool) => Value::Bool(v); visit_i64(v: i64) => Value::from(v); visit_u64(v: u64) => Value::from(v); visit_str(v: &str) => Value::String(v.into()););
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let (next, mut items) = (self.sub()?, Vec::new());
        while let Some(item) = seq.next_element_seed(next)? {
            items.push(item);
        }
        Ok(Value::Array(items))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let (next, mut obj) = (self.sub()?, Map::new());
        while let Some(k) = map.next_key::<String>()? {
            if obj.contains_key(&k) {
                return Err(de::Error::custom(tf1("util.json_duplicate_key", "key", &k)));
            }
            obj.insert(k, map.next_value_seed(next)?);
        }
        Ok(Value::Object(obj))
    }
}
pub(crate) fn interrupted(status: ExitStatus) -> bool {
    status.code() == Some(130) || status.signal() == Some(2)
}
pub(crate) fn exit_code(status: ExitStatus) -> ExitCode {
    let code = status.code().or_else(|| status.signal().map(|n| 128 + n));
    let byte = code.and_then(|v| u8::try_from(v).ok());
    byte.map_or(ExitCode::FAILURE, ExitCode::from)
}
pub(crate) fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    let qry: Vec<char> = query.to_lowercase().chars().collect();
    let txt: Vec<char> = candidate.to_lowercase().chars().take(1024).collect();
    if qry.is_empty() || qry.len() > txt.len() {
        return qry.is_empty().then_some(0);
    }
    let cjk = |ch| matches!(ch, '\u{2e80}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}' | '\u{f900}'..='\u{faff}' | '\u{ff00}'..='\u{ffef}' | '\u{20000}'..='\u{3134f}');
    let mut prev = vec![None; txt.len()];
    for (row, &want) in qry.iter().enumerate() {
        let (mut cur, mut best) = (vec![None; txt.len()], None::<i32>);
        for (col, &seen) in txt.iter().enumerate() {
            let prior = col.checked_sub(1).and_then(|i| prev[i]);
            if seen == want {
                let bon = match col.checked_sub(1).map(|i| txt[i]) {
                    None => 48,
                    Some('/' | '-' | '_' | '.' | '@' | ':' | ' ' | '\t') => 30,
                    Some(p) if cjk(p) != cjk(seen) => 20,
                    Some(_) => 0,
                };
                let (add, lead) = (16 + bon, i32::try_from(col.min(16)).unwrap_or(16));
                let run = prior.map(|v| v + 24).max(best).map(|v| v + add);
                cur[col] = if row == 0 { Some(add - lead) } else { run };
            }
            best = (row > 0).then(|| best.max(prior).map(|v| v - 1)).flatten();
        }
        prev = cur;
    }
    prev.into_iter().flatten().max()
}
pub(crate) fn home_dir() -> Res<PathBuf> {
    let home = PathBuf::from(need(env::var_os("HOME"), "util.home_unset")?);
    ok_t(home.is_absolute(), "util.home_not_absolute")?;
    let err = |e: io::Error| tf1("util.home_invalid", "err", &e.to_string());
    home.canonicalize().map_err(err)
}
#[cfg(test)]
#[path = "../tests/unit/util.rs"]
mod tests;
