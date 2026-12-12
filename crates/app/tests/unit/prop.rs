#![cfg(test)]
//! Zero-dependency deterministic property-based test suite.
//!
//! Every historical bug fixed in macops, every P1 counterexample, and every
//! implicit invariant across the codebase is expressed as a falsifiable property
//! with generic `ddmin`/structural shrinking.
//! Override the seed via `MO_PROP_SEED=<u64|0xHEX>` to replay or explore.

use crate::plugin::{claude as claude_plugin, codex as codex_plugin, market as marketplace};
use crate::skill::{self, hosted as hosted_pack, invocation as claude_drift, vercel as cap};
use crate::{
    catalog, chezmoi, dispatch, help, mise, native_app, output, terminal::presentation, util,
};
use std::{
    collections::BTreeSet,
    env,
    ffi::OsString,
    fmt::Write as _,
    fs,
    os::unix::{ffi::OsStringExt as _, fs::symlink},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
use unicode_segmentation::UnicodeSegmentation as _;

// ===========================================================================
// Upgraded Zero-Dependency Property Harness (Strict Seed + Generic ddmin Shrink)
// ===========================================================================

/// Strictly parses `MO_PROP_SEED` (supports decimal and `0x`/`0X` hex).
/// Invalid values panic immediately instead of silently falling back.
fn active_seed() -> u64 {
    match env::var("MO_PROP_SEED") {
        Ok(raw) => {
            let trimmed = raw.trim();
            let parsed = trimmed
                .strip_prefix("0x")
                .or_else(|| trimmed.strip_prefix("0X"))
                .map_or_else(
                    || trimmed.parse::<u64>(),
                    |hex| u64::from_str_radix(hex, 16),
                );
            parsed.unwrap_or_else(|e| panic!("invalid MO_PROP_SEED={raw:?}: {e}"))
        }
        Err(_) => 0x5EED_C0DE_2026_1208,
    }
}

/// Fast, deterministic `SplitMix64` PRNG.
struct Rng(u64);

impl Rng {
    fn from_salt(salt: u64) -> Self {
        Self(active_seed() ^ salt.wrapping_mul(0x9E37_79B9_7F4A_7C15))
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn range(&mut self, bound: usize) -> usize {
        if bound == 0 {
            return 0;
        }
        usize::try_from(self.next_u64() % (bound as u64)).unwrap_or(0)
    }

    fn bool(&mut self) -> bool {
        self.next_u64() & 1 == 1
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.range(items.len())]
    }

    /// Stratified length sampling: guarantees high hit rates on 0, 1..=3, 254..=256, and long inputs.
    fn stratified_len(&mut self, max_len: usize) -> usize {
        if max_len == 0 {
            return 0;
        }
        match self.range(10) {
            0 => 0,
            1..=3 => 1 + self.range(3.min(max_len)),
            4 if max_len >= 256 => 254 + self.range(3),
            _ => self.range(max_len + 1),
        }
    }

    fn string_from(&mut self, alphabet: &[char], max_len: usize) -> String {
        let len = self.stratified_len(max_len);
        (0..len).map(|_| *self.pick(alphabet)).collect()
    }
}

trait Shrink: Clone + std::fmt::Debug {
    fn shrink(&self) -> Vec<Self>;
}

impl Shrink for usize {
    fn shrink(&self) -> Vec<Self> {
        if *self == 0 {
            return vec![];
        }
        let mut out = vec![0];
        if *self > 1 {
            out.push(*self / 2);
            out.push(*self - 1);
        }
        out
    }
}

impl Shrink for bool {
    fn shrink(&self) -> Vec<Self> {
        if *self { vec![false] } else { vec![] }
    }
}

impl Shrink for String {
    /// ddmin binary split + endpoint strip + single char deletion + char simplification.
    fn shrink(&self) -> Vec<Self> {
        let chars: Vec<char> = self.chars().collect();
        let n = chars.len();
        if n == 0 {
            return vec![];
        }
        let mut out = Vec::new();
        out.push(String::new());
        if n >= 4 {
            out.push(chars[..n / 2].iter().collect());
            out.push(chars[n / 2..].iter().collect());
        }
        if n >= 2 {
            out.push(chars[1..n - 1].iter().collect());
        }
        for i in 0..n {
            let mut s = String::with_capacity(self.len());
            for (j, &c) in chars.iter().enumerate() {
                if i != j {
                    s.push(c);
                }
            }
            out.push(s);
        }
        for i in 0..n {
            let simplified = match chars[i] {
                c if c.is_control() && c != '\0' => Some('\0'),
                c if !c.is_ascii() => Some('a'),
                c if c.is_ascii_uppercase() => Some(c.to_ascii_lowercase()),
                _ => None,
            };
            if let Some(rep) = simplified {
                let mut cloned = chars.clone();
                cloned[i] = rep;
                out.push(cloned.into_iter().collect());
            }
        }
        out
    }
}

impl<A: Shrink, B: Shrink> Shrink for (A, B) {
    fn shrink(&self) -> Vec<Self> {
        let mut out = Vec::new();
        for a in self.0.shrink() {
            out.push((a, self.1.clone()));
        }
        for b in self.1.shrink() {
            out.push((self.0.clone(), b));
        }
        out
    }
}

impl<T: Shrink> Shrink for Vec<T> {
    fn shrink(&self) -> Vec<Self> {
        let n = self.len();
        if n == 0 {
            return vec![];
        }
        let mut out = vec![vec![]];
        if n >= 4 {
            out.push(self[..n / 2].to_vec());
            out.push(self[n / 2..].to_vec());
        }
        for i in 0..n {
            let mut v = self.clone();
            v.remove(i);
            out.push(v);
        }
        for i in 0..n {
            for s in self[i].shrink() {
                let mut v = self.clone();
                v[i] = s;
                out.push(v);
            }
        }
        out
    }
}

/// Generic property runner with bounded ddmin shrinking and seed-printed replay diagnostics.
fn check_prop<T: Shrink>(
    name: &str,
    salt: u64,
    cases: usize,
    mut make: impl FnMut(&mut Rng) -> T,
    prop: impl Fn(&T) -> Result<(), String>,
) {
    const MAX_SHRINK_STEPS: usize = 2_000;
    let seed = active_seed();
    let mut rng = Rng(seed ^ salt.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    for case in 0..cases {
        let input = make(&mut rng);
        if let Err(mut reason) = prop(&input) {
            let mut minimal = input;
            let mut steps = 0_usize;
            'shrink: while steps < MAX_SHRINK_STEPS {
                for cand in minimal.shrink() {
                    steps += 1;
                    if let Err(new_err) = prop(&cand) {
                        minimal = cand;
                        reason = new_err;
                        continue 'shrink;
                    }
                    if steps >= MAX_SHRINK_STEPS {
                        break 'shrink;
                    }
                }
                break;
            }
            panic!(
                "property `{name}` failed at case {case} (replay: MO_PROP_SEED={seed})\nminimal counterexample: {minimal:?}\nreason: {reason}"
            );
        }
    }
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir()
            .canonicalize()
            .unwrap_or_else(|_| env::temp_dir())
            .join(format!("mo-prop-{tag}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// ===========================================================================
// 1. JSON Strictness (B1.1, B1.2, B1.3 — util::parse_json_strict / depth)
// ===========================================================================

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "self-contained property generator and shrinking suite"
)]
fn prop_json_strict_rfc8259_bounded_depth_and_unique_keys() {
    let mut rng = Rng::from_salt(101);

    // B1.1: Exact boundary around `parse_json_depth` & `DEFAULT_MAX_DEPTH` (129+ fails).
    for depth in [1, 16, 64, 100, 127] {
        let arr = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
        assert!(
            util::parse_json_strict(&arr).is_ok(),
            "depth {depth} array should pass"
        );
    }
    for _ in 0..40 {
        let cap = 2 + rng.range(60);
        let ok_arr = format!("{}{}", "[".repeat(cap), "]".repeat(cap));
        let bad_arr = format!("{}{}", "[".repeat(cap + 1), "]".repeat(cap + 1));
        assert!(util::parse_json_depth(&ok_arr, cap).is_ok());
        assert!(util::parse_json_depth(&bad_arr, cap).is_err());
    }
    for _ in 0..60 {
        let depth = util::DEFAULT_MAX_DEPTH + 1 + rng.range(120);
        let use_obj = rng.bool();
        let payload = if use_obj {
            format!("{}{}", r#"{"a":"#.repeat(depth), "}".repeat(depth))
        } else {
            format!("{}{}", "[".repeat(depth), "]".repeat(depth))
        };
        assert!(
            util::parse_json_strict(&payload).is_err(),
            "depth {depth} (obj={use_obj}) must be rejected"
        );
    }

    // B1.2: Leading-zero integers & floats (incl. `00.5`) and malformed exponents/numbers MUST fail.
    let digits: Vec<char> = "0123456789".chars().collect();
    check_prop(
        "json_leading_zero_and_malformed_numbers",
        102,
        240,
        |r| {
            let neg = if r.bool() { "-" } else { "" };
            let tail: String = (0..=r.range(5)).map(|_| *r.pick(&digits)).collect();
            match r.range(5) {
                0 => format!("{neg}0{tail}"),
                1 => format!("{neg}00.{tail}"),
                2 => format!("{neg}0{tail}.5"),
                3 => format!("{neg}1e+"),
                _ => format!("+{tail}"),
            }
        },
        |raw| {
            if util::parse_json_strict(raw).is_ok() {
                return Err(format!(
                    "RFC 8259 violation: accepted malformed number {raw:?}"
                ));
            }
            Ok(())
        },
    );

    // Valid RFC 8259 numbers always parse.
    for valid in ["0", "-0", "0.0", "-0.5", "42", "1e10", "-3.14e-2"] {
        assert!(util::parse_json_strict(valid).is_ok(), "rejected {valid}");
    }

    // B1.3: Randomized invalid `\uXXXX` escapes (signs, short hex, lone surrogates) MUST fail.
    let hex_bad: Vec<char> = "+-gGzZ !/".chars().collect();
    let hex_ok: Vec<char> = "0123456789abcdefABCDEF".chars().collect();
    for _ in 0..160 {
        let bad = match rng.range(4) {
            0 => format!(
                r#""\u{}{}{}{}""#,
                rng.pick(&hex_bad),
                rng.pick(&hex_ok),
                rng.pick(&hex_ok),
                rng.pick(&hex_ok)
            ),
            1 => format!(r#""\u{}{}""#, rng.pick(&hex_ok), rng.pick(&hex_ok)),
            2 => format!(r#""\ud8{}{}""#, rng.pick(&hex_ok), rng.pick(&hex_ok)),
            _ => format!(r#""\udc{}{}""#, rng.pick(&hex_ok), rng.pick(&hex_ok)),
        };
        assert!(
            util::parse_json_strict(&bad).is_err(),
            "accepted invalid unicode escape {bad}"
        );
    }
    assert_eq!(
        util::parse_json_strict(r#""\ud83d\ude00""#).unwrap(),
        serde_json::Value::String("😀".into())
    );

    // Duplicate keys at randomized nesting depths are always rejected.
    let key_chars: Vec<char> = "abcxyz_01".chars().collect();
    for _ in 0..150 {
        let key = format!("k{}", rng.string_from(&key_chars, 6));
        let depth = rng.range(5);
        let mut doc = format!(r#"{{"{key}":1,"{key}":2}}"#);
        for d in 0..depth {
            doc = if d % 2 == 0 {
                format!("[{doc}]")
            } else {
                format!(r#"{{"wrap":{doc}}}"#)
            };
        }
        assert!(
            util::parse_json_strict(&doc).is_err(),
            "accepted duplicate key {key:?} at depth {depth}: {doc}"
        );
    }
}

// ===========================================================================
// 2. Output Sanitization (B2.1, C1 controls, BiDi, idempotence)
// ===========================================================================

#[test]
fn prop_output_sanitize_neutralizes_controls_c1_bidi_linebreaks_and_is_idempotent() {
    let alphabet: Vec<char> = vec![
        'a', 'Z', '0', ' ', '/', '.', '-', '_', '中', '文', '\n', '\r', '\t', '\0', '\x07', '\x1b',
        '\x7f', '\u{0080}', '\u{0085}', '\u{009b}', '\u{009f}', '\u{061c}', '\u{200e}', '\u{200f}',
        '\u{2028}', '\u{2029}', '\u{202a}', '\u{202b}', '\u{202c}', '\u{202d}', '\u{202e}',
        '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}', '😀',
    ];
    let is_dangerous = |c: char, keep_newlines: bool| {
        if keep_newlines && c == '\n' {
            return false;
        }
        c.is_control()
            || matches!(
                c,
                '\u{061c}'
                    | '\u{200e}'
                    | '\u{200f}'
                    | '\u{2028}'
                    | '\u{2029}'
                    | '\u{202a}'..='\u{202e}'
                    | '\u{2066}'..='\u{2069}'
            )
    };

    check_prop(
        "output_sanitize",
        201,
        300,
        |rng| rng.string_from(&alphabet, 64),
        |input| {
            for keep_newlines in [false, true] {
                let out = output::sanitize(input, keep_newlines);
                if let Some(bad) = out.chars().find(|&c| is_dangerous(c, keep_newlines)) {
                    return Err(format!(
                        "keep_newlines={keep_newlines}: leaked dangerous char {bad:?} in {out:?}"
                    ));
                }
                let again = output::sanitize(&out, keep_newlines);
                if again != out {
                    return Err(format!(
                        "keep_newlines={keep_newlines}: not idempotent: {out:?} -> {again:?}"
                    ));
                }
                if !input.chars().any(|c| is_dangerous(c, keep_newlines)) && out != *input {
                    return Err(format!("mutated clean text {input:?} -> {out:?}"));
                }
            }
            Ok(())
        },
    );
}

// ===========================================================================
// 3. Shell Quoting (A1, B3.1, B4.6 — util::quote)
// ===========================================================================

fn posix_unquote(quoted: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut chars = quoted.chars().peekable();
    let mut in_single = false;
    while let Some(c) = chars.next() {
        if in_single {
            if c == '\'' {
                in_single = false;
            } else {
                out.push(c);
            }
        } else if c == '\'' {
            in_single = true;
        } else if c == '\\' {
            let next = chars.next().ok_or("dangling backslash")?;
            out.push(next);
        } else {
            out.push(c);
        }
    }
    if in_single {
        return Err("unclosed single quote".into());
    }
    Ok(out)
}

#[test]
fn prop_util_quote_handles_empty_spaces_metachars_and_roundtrips() {
    let alphabet: Vec<char> = vec![
        'a', 'Z', '0', '/', '.', '-', '_', '@', ':', '+', ',', '=', ' ', '\t', '\n', '\r', '\0',
        '\'', '"', '\\', '$', '`', ';', '|', '&', '<', '>', '(', ')', '*', '?', '~', '#', '!',
        '中',
    ];
    check_prop(
        "util_quote",
        301,
        300,
        |rng| rng.string_from(&alphabet, 48),
        |arg| {
            let quoted = util::quote(arg);
            if quoted.is_empty() {
                return Err(format!("quoted empty for {arg:?}"));
            }
            let unquoted = posix_unquote(&quoted)?;
            if unquoted != *arg {
                return Err(format!(
                    "POSIX roundtrip mismatch: {arg:?} -> {quoted:?} -> {unquoted:?}"
                ));
            }
            // Any whitespace, control, or shell metacharacter must be quoted (wrapped in `'...'`).
            let needs_quote = arg.is_empty()
                || arg.chars().any(|c| {
                    c.is_whitespace() || c.is_control() || "'\"\\;|&<>`$*?()[]{}!#~".contains(c)
                });
            if needs_quote && !quoted.starts_with('\'') {
                return Err(format!("dangerous arg {arg:?} left unquoted as {quoted:?}"));
            }
            Ok(())
        },
    );
}

// ===========================================================================
// 4. Dispatch Path Chain & Scalar / Valid ID (B12.1, B7.1 — Kills M2!)
// ===========================================================================

#[test]
fn prop_dispatch_path_chain_blocks_traversal_past_missing_ancestors_and_symlinks() {
    let tmp = TempDir::new("path-chain");
    let base = tmp.path().join("base");
    let outside = tmp.path().join("outside");
    fs::create_dir_all(&base).unwrap();
    fs::create_dir_all(&outside).unwrap();
    let link_dir = base.join("linkdir");
    symlink(&outside, &link_dir).unwrap();

    let mut rng = Rng::from_salt(401);
    let segs = ["alpha", "beta", "gamma", "sub1", "sub2"];
    for case in 0..120 {
        let mut p = base.clone();
        // Mix existing dirs, missing intermediate dirs, and `..` in various positions.
        let mode = rng.range(4);
        match mode {
            0 => {
                // Missing ancestor followed by `..` (B12.1)
                let pre = 1 + rng.range(3);
                for i in 0..pre {
                    p.push(format!("missing_{case}_{i}_{}", rng.pick(&segs)));
                }
                p.push("..");
                p.push(rng.pick(&segs));
            }
            1 => {
                // Leading `..` directly after base
                p.push("..");
                p.push(rng.pick(&segs));
            }
            2 => {
                // Traversal through symlinked ancestor
                p = link_dir.clone();
                p.push(rng.pick(&segs));
            }
            _ => {
                // Multiple `..` after existing dir
                let ex = base.join(format!("ex_{case}"));
                fs::create_dir_all(&ex).unwrap();
                p = ex.join("..").join("..").join("outside");
            }
        }
        assert!(
            dispatch::path_chain(&base, &p).is_err(),
            "case {case} (mode {mode}) accepted unsafe path: {}",
            p.display()
        );

        // Positive check: clean normal path inside base (existing or missing) succeeds.
        let clean = base.join(format!("ok_{case}")).join(rng.pick(&segs));
        assert!(
            dispatch::path_chain(&base, &clean).is_ok(),
            "case {case} rejected clean path: {}",
            clean.display()
        );
    }
}

#[test]
fn prop_dispatch_scalar_and_claude_valid_id_reject_adversarial_and_accept_valid() {
    // Kills Mutation M2: tests BOTH positive completeness on valid generated IDs
    // AND rejection of adversarial flags/traversal/multi-at/control chars!
    let safe_first: Vec<char> = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789._"
        .chars()
        .collect();
    let safe_rest: Vec<char> = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789._-"
        .chars()
        .collect();

    // Positive completeness property: every syntactically valid scalar & `name@market` MUST be accepted.
    check_prop(
        "valid_scalar_and_plugin_id_positive",
        402,
        250,
        |rng| {
            let mk_scalar = |r: &mut Rng| -> String {
                let mut s = String::new();
                s.push(*r.pick(&safe_first));
                let extra = r.range(16);
                for _ in 0..extra {
                    s.push(*r.pick(&safe_rest));
                }
                if s == "." || s == ".." {
                    s.push('a');
                }
                s
            };
            (mk_scalar(rng), mk_scalar(rng))
        },
        |(name, market)| {
            if !dispatch::scalar(name) {
                return Err(format!("valid scalar rejected: {name:?}"));
            }
            if !dispatch::scalar(market) {
                return Err(format!("valid market scalar rejected: {market:?}"));
            }
            let id = format!("{name}@{market}");
            if !claude_plugin::valid_id(&id) {
                return Err(format!("M2 violation: valid plugin id rejected: {id:?}"));
            }
            Ok(())
        },
    );

    // Adversarial rejection property.
    let adv_alpha: Vec<char> = vec![
        'a', 'b', '0', '-', '.', '_', '/', '\\', '@', ' ', '\t', '\n', '\0', '中',
    ];
    check_prop(
        "valid_scalar_and_plugin_id_adversarial",
        403,
        250,
        |rng| rng.string_from(&adv_alpha, 24),
        |raw| {
            if dispatch::scalar(raw) {
                if raw.is_empty() || raw.starts_with('-') || matches!(raw.as_str(), "." | "..") {
                    return Err(format!("scalar accepted forbidden {raw:?}"));
                }
                if raw.contains(['/', '\\', '@', ' ', '\t', '\n', '\0']) || !raw.is_ascii() {
                    return Err(format!("scalar accepted unsafe char in {raw:?}"));
                }
            }
            if claude_plugin::valid_id(raw) {
                let parts: Vec<&str> = raw.split('@').collect();
                if parts.len() != 2 || !dispatch::scalar(parts[0]) || !dispatch::scalar(parts[1]) {
                    return Err(format!("valid_id accepted malformed {raw:?}"));
                }
            }
            Ok(())
        },
    );
}

// ===========================================================================
// 5. Chezmoi Lexical, Control Names, Source Scanning & DiffState (Kills M1!)
// ===========================================================================

/// Independent reference specification for lexical path normalization preserving leading `..`.
fn reference_lexical(is_abs: bool, segs: &[String]) -> PathBuf {
    let mut stack: Vec<&str> = Vec::new();
    for seg in segs {
        match seg.as_str() {
            "" | "." => {}
            ".." => {
                if let Some(&last) = stack.last()
                    && last != ".."
                {
                    stack.pop();
                } else if !is_abs {
                    stack.push("..");
                }
            }
            other => stack.push(other),
        }
    }
    let mut out = if is_abs {
        PathBuf::from("/")
    } else {
        PathBuf::new()
    };
    for s in stack {
        out.push(s);
    }
    out
}

#[test]
fn prop_chezmoi_lexical_normalization_preserves_leading_parent_semantics() {
    // Kills Mutation M1: asserts exact leading-`..` semantic equivalence INSIDE the random loop!
    let pool = [".", "..", "a", "b", "dir", "sub", "file.conf"];
    check_prop(
        "chezmoi_lexical",
        501,
        300,
        |rng| {
            let is_abs = rng.bool();
            let len = rng.stratified_len(12);
            let segs: Vec<String> = (0..len).map(|_| (*rng.pick(&pool)).to_owned()).collect();
            (is_abs, segs)
        },
        |(is_abs, segs)| {
            let mut input = if *is_abs {
                PathBuf::from("/")
            } else {
                PathBuf::new()
            };
            for s in segs {
                input.push(s);
            }
            let got = chezmoi::lexical(&input);
            let expected = reference_lexical(*is_abs, segs);
            if got != expected {
                return Err(format!(
                    "M1 violation: lexical({input:?}) = {got:?}, expected {expected:?}"
                ));
            }
            if chezmoi::lexical(&got) != got {
                return Err(format!("lexical not idempotent on {got:?}"));
            }
            if got.components().any(|c| matches!(c, Component::CurDir)) {
                return Err(format!("CurDir leaked in {got:?}"));
            }
            Ok(())
        },
    );
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "self-contained property generator and shrinking suite"
)]
fn prop_chezmoi_path_ok_and_scan_source_invariants() {
    // A2: path_ok rejects `\n`, `\r`, and Unix non-UTF-8 OsStr.
    let alpha: Vec<char> = vec!['/', 'a', 'b', ' ', '.', '\n', '\r', '\t', '中'];
    check_prop(
        "chezmoi_path_ok",
        502,
        200,
        |rng| rng.string_from(&alpha, 32),
        |raw| {
            let ok = chezmoi::path_ok(Path::new(raw));
            let want = !raw.contains(['\n', '\r']);
            if ok != want {
                return Err(format!("path_ok({raw:?}) = {ok}, want {want}"));
            }
            Ok(())
        },
    );
    let non_utf8 = PathBuf::from(OsString::from_vec(vec![b'/', b'a', 0xff, b'b']));
    assert!(!chezmoi::path_ok(&non_utf8));

    // CE-B1, B3.4, B3.5, CE-B10: Randomized scan_source over control files, risky attrs,
    // `.chezmoitemplates`, symlinks, mixed-case `.TMPL`, and `.git` skip.
    let mut rng = Rng::from_salt(503);
    let control_files = [
        ".chezmoiroot",
        ".chezmoiremove.tmpl",
        ".chezmoiignore.tmpl",
        ".chezmoiexternal.toml",
        ".chezmoi.toml.tmpl",
        ".chezmoidata.json.tmpl",
    ];
    let risky_prefixes = [
        "modify_",
        "encrypted_",
        "script_",
        "run_",
        "private_modify_",
    ];
    let tmpl_exts = ["tmpl", "TMPL", "Tmpl", "tMpL"];
    let safe_names = [
        "dot_zshrc",
        "dot_bashrc",
        "private_dot_gitconfig",
        "dot_my_script_doc",
    ];

    for case in 0..80 {
        let tmp = TempDir::new(&format!("chezmoi-scan-{case}"));
        let root = tmp.path();
        // Always plant a `.git` dir with risky-looking contents to verify CE-B10 `.git` skip.
        fs::create_dir_all(root.join(".git/objects")).unwrap();
        fs::write(root.join(".git/modify_hook.tmpl"), "{{ output \"id\" }}").unwrap();
        fs::write(root.join(rng.pick(&safe_names)), "plain=1\n").unwrap();

        match rng.range(5) {
            0 => {
                // Clean source + .git -> Ok(false)
                let res = chezmoi::scan_source(root);
                assert!(
                    matches!(res, Ok(false)),
                    "case {case}: clean source should be Ok(false), got {res:?}"
                );
            }
            1 => {
                // Global control file -> Err
                let ctrl = *rng.pick(&control_files);
                fs::write(root.join(ctrl), "data\n").unwrap();
                assert!(
                    chezmoi::scan_source(root).is_err(),
                    "case {case}: control file {ctrl} must return Err"
                );
            }
            2 => {
                // Active attribute (`modify_`, `encrypted_`, `script_`, `run_`) -> Ok(true) (CE-B1)
                let pre = *rng.pick(&risky_prefixes);
                fs::write(root.join(format!("{pre}dot_cfg")), "#!/bin/sh\n").unwrap();
                assert!(
                    matches!(chezmoi::scan_source(root), Ok(true)),
                    "case {case}: active attr {pre} must be flagged risky"
                );
            }
            3 => {
                // Mixed-case `.TMPL` with `{{` OR `.chezmoitemplates/` with `{{` -> Ok(true) (B3.5 / CE-B1)
                if rng.bool() {
                    let ext = *rng.pick(&tmpl_exts);
                    fs::write(root.join(format!("dot_app.{ext}")), "v={{ .x }}").unwrap();
                } else {
                    fs::create_dir_all(root.join(".chezmoitemplates")).unwrap();
                    fs::write(root.join(".chezmoitemplates/part"), "{{ pass \"x\" }}").unwrap();
                }
                assert!(
                    matches!(chezmoi::scan_source(root), Ok(true)),
                    "case {case}: template must be flagged risky"
                );
            }
            _ => {
                // Symlink inside source -> Ok(true) (CE-B1)
                let outside = root.parent().unwrap().join(format!("ext_{case}"));
                fs::write(&outside, "{{ output \"id\" }}").unwrap();
                symlink(&outside, root.join("dot_sym.tmpl")).unwrap();
                assert!(
                    matches!(chezmoi::scan_source(root), Ok(true)),
                    "case {case}: symlink in source must be flagged risky"
                );
                let _ = fs::remove_file(&outside);
            }
        }
    }

    // DiffState::Known & link_inside randomized check.
    let chars = [' ', 'A', 'D', 'M', 'R', 'X'];
    for _ in 0..100 {
        let a = *rng.pick(&chars);
        let b = *rng.pick(&chars);
        let st = chezmoi::DiffState::Known(a, b);
        assert_eq!(
            st.suggests_apply(),
            a == ' ' && matches!(b, 'A' | 'D' | 'M')
        );
        if a == ' ' && b == ' ' {
            assert_eq!(st.label(), "Clean");
        } else {
            assert!(st.label().starts_with(&format!("{a}{b}")));
        }
    }
    assert!(!chezmoi::DiffState::Pending.suggests_apply());
}

// ===========================================================================
// 6. Mise Dynamic Reason (CE-C3), Node Requests (CE-C6/C10), Resolve & Uninstall
// ===========================================================================

#[test]
fn prop_mise_dynamic_reason_catches_all_toml10_forms_and_resolve_rejects_empty_project() {
    let mut rng = Rng::from_salt(601);
    let dynamic_forms = [
        "[hooks]\nenter = \"echo hi\"",
        "[ hooks ]\nenter = \"echo hi\"",
        "[\"hooks\"]\nenter = \"echo hi\"",
        "['hooks']\nenter = \"echo hi\"",
        "\"hooks\".enter = \"echo hi\"",
        "[hooks.enter]\nscript = \"echo hi\"",
        "[env._]\nfile = \".env\"",
        "[env._]\nsource = \"env.sh\"",
        "[env._]\npath = [\"./bin\"]",
        "[_]\nvenv = { path = \".venv\" }",
        "[env]\nX = \"{{ env.HOME }}\"",
        "[tools]\nnode = \"{% if true %}22{% endif %}\"",
    ];
    let safe_vers = ["20", "22", "22.12.0", "lts"];
    for case in 0..150 {
        let ver = *rng.pick(&safe_vers);
        let safe_prefix = format!("[tools]\nnode = \"{ver}\"\n[env]\nFOO = \"bar_{case}\"\n");
        assert!(
            mise::dynamic_reason(&safe_prefix).is_none(),
            "false positive on clean config:\n{safe_prefix}"
        );
        let dyn_snip = *rng.pick(&dynamic_forms);
        let combined = if dyn_snip.starts_with('"') {
            format!("{dyn_snip}\n{safe_prefix}")
        } else {
            format!("{safe_prefix}\n{dyn_snip}\n")
        };
        assert!(
            mise::dynamic_reason(&combined).is_some(),
            "CE-C3 bypass on:\n{combined}"
        );
    }

    // CE-C10 + INV-C1: resolve rejects empty `--project-dir ""` and `--caller-dir=-` never falls back to CWD.
    let tmp = TempDir::new("mise-resolve");
    assert!(mise::resolve(tmp.path(), None, Some(""), false).is_err());
    assert!(mise::resolve(tmp.path(), None, Some("   "), false).is_err());
    assert_eq!(
        mise::resolve(tmp.path(), Some("-"), None, false).unwrap(),
        None
    );
}

#[test]
fn prop_mise_node_requests_and_uninstall_plan_invariants() {
    let mut rng = Rng::from_salt(602);
    let vers = ["18", "20", "22", "22.12.0", "24.0.0-rc1", "lts"];
    let keys = ["node", "core:node", "nodejs"];
    let toml_path = Path::new("/tmp/mise.toml");
    let tv_path = Path::new("/tmp/.tool-versions");

    for case in 0..120 {
        // TOML multi-version & core:node / nodejs support (CE-C5 / CE-C6).
        let key = *rng.pick(&keys);
        let count = 1 + rng.range(3);
        let chosen: Vec<String> = (0..count).map(|_| (*rng.pick(&vers)).to_owned()).collect();
        let toml_body = if count == 1 && rng.bool() {
            format!("[tools]\n\"{key}\" = \"{}\"\n", chosen[0])
        } else {
            let list = chosen
                .iter()
                .map(|v| format!("\"{v}\""))
                .collect::<Vec<_>>()
                .join(", ");
            format!("[tools]\n\"{key}\" = [{list}]\n")
        };
        let got = mise::node_requests(toml_path, toml_path, &toml_body)
            .unwrap_or_else(|e| panic!("case {case} failed on {toml_body}: {e:?}"));
        assert_eq!(got, chosen, "case {case} mismatch for {toml_body}");

        // CE-C10: invalid chars / controls inside array or scalar must be rejected.
        let bad_val = *rng.pick(&["{version=22}", "22 20", "22\x07", ""]);
        let bad_toml = format!("[tools]\nnode = [\"{bad_val}\"]\n");
        assert!(
            mise::node_requests(toml_path, toml_path, &bad_toml).is_err(),
            "CE-C10 accepted bad TOML array item: {bad_toml}"
        );

        // B4.3 / CE-C6: `.tool-versions` strips `#` comments and extracts all versions for `node`/`nodejs`.
        let tv_key = if rng.bool() { "node" } else { "nodejs" };
        let tv_body = format!(
            "# leading comment\npython 3.12\n{tv_key} {} # trailing comment 99\n",
            chosen.join(" ")
        );
        let tv_got = mise::node_requests(tv_path, tv_path, &tv_body).unwrap();
        assert_eq!(tv_got, chosen, "case {case} .tool-versions mismatch");
    }

    // CE-C10: `uninstall_plan` checks `!install.installed` BEFORE duplicate count.
    let not_inst = mise::Install {
        key: crate::object::ObjectKey::new("mise", "node@22.0.0", "/tmp/a"),
        version: "22.0.0".into(),
        canonical: PathBuf::from("/tmp/a"),
        installed: false,
    };
    let dup_a = mise::Install {
        key: crate::object::ObjectKey::new("mise", "node@22.0.0", "/tmp/b"),
        version: "22.0.0".into(),
        canonical: PathBuf::from("/tmp/b"),
        installed: true,
    };
    let dup_b = mise::Install {
        key: crate::object::ObjectKey::new("mise", "node@22.0.0", "/tmp/c"),
        version: "22.0.0".into(),
        canonical: PathBuf::from("/tmp/c"),
        installed: true,
    };
    let Err(err) = mise::uninstall_plan(Path::new("/tmp"), &not_inst, &[dup_a, dup_b]) else {
        panic!("CE-C10: expected Err for uninstalled version");
    };
    assert!(
        format!("{err:?}").contains("No installed record found"),
        "CE-C10 wrong error priority: {err:?}"
    );
}

// ===========================================================================
// 7. Hosted Pack ISO-8601 UTC Milliseconds (A20 — Kills M3!)
// ===========================================================================

fn is_leap(y: u64) -> bool {
    y.is_multiple_of(4) && (!y.is_multiple_of(100) || y.is_multiple_of(400))
}

fn days_in_month(y: u64, m: u64) -> u64 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => 28 + u64::from(is_leap(y)),
        _ => 0,
    }
}

#[test]
fn prop_hosted_pack_iso_utc_ms_exact_epoch_day_steps_and_strict_calendar() {
    // Kills Mutation M3: exact Unix epoch anchors!
    assert_eq!(hosted_pack::iso_utc_ms("1970-01-01T00:00:00.000Z"), Some(0));
    assert_eq!(
        hosted_pack::iso_utc_ms("1970-01-02T00:00:00.000Z"),
        Some(86_400_000)
    );
    assert_eq!(
        hosted_pack::iso_utc_ms("2000-01-01T00:00:00.000Z"),
        Some(946_684_800_000)
    );
    // Leap-year transition check: 2024-02-28 -> 2024-02-29 -> 2024-03-01 (+86_400_000 ms each).
    let d1 = hosted_pack::iso_utc_ms("2024-02-28T00:00:00.000Z").unwrap();
    let d2 = hosted_pack::iso_utc_ms("2024-02-29T00:00:00.000Z").unwrap();
    let d3 = hosted_pack::iso_utc_ms("2024-03-01T00:00:00.000Z").unwrap();
    assert_eq!(d2 - d1, 86_400_000);
    assert_eq!(d3 - d2, 86_400_000);
    assert_eq!(hosted_pack::iso_utc_ms("2023-02-29T00:00:00.000Z"), None);
    assert_eq!(hosted_pack::iso_utc_ms("2100-02-29T00:00:00.000Z"), None);

    // Randomized valid dates: exact +86_400_000 ms day step, +1 ms step, strict monotonicity.
    let mut rng = Rng::from_salt(701);
    for _ in 0..250 {
        let y = 1970 + u64::try_from(rng.range(160)).unwrap_or(0);
        let m = 1 + u64::try_from(rng.range(12)).unwrap_or(0);
        let dim = days_in_month(y, m);
        let d = 1 + u64::try_from(rng.range(usize::try_from(dim).unwrap_or(28))).unwrap_or(0);
        let hr = u64::try_from(rng.range(24)).unwrap_or(0);
        let mn = u64::try_from(rng.range(60)).unwrap_or(0);
        let sc = u64::try_from(rng.range(60)).unwrap_or(0);
        let ms = u64::try_from(rng.range(999)).unwrap_or(0);

        let cur = format!("{y:04}-{m:02}-{d:02}T{hr:02}:{mn:02}:{sc:02}.{ms:03}Z");
        let cur_ms =
            hosted_pack::iso_utc_ms(&cur).unwrap_or_else(|| panic!("valid date rejected: {cur}"));
        let next_ms_str = format!(
            "{y:04}-{m:02}-{d:02}T{hr:02}:{mn:02}:{sc:02}.{:03}Z",
            ms + 1
        );
        assert_eq!(hosted_pack::iso_utc_ms(&next_ms_str), Some(cur_ms + 1));

        // Next calendar day step must equal EXACTLY +86_400_000 ms (kills any offset/calendar bug).
        let (ny, nm, day2) = if d < dim {
            (y, m, d + 1)
        } else if m < 12 {
            (y, m + 1, 1)
        } else {
            (y + 1, 1, 1)
        };
        let next_day = format!("{ny:04}-{nm:02}-{day2:02}T{hr:02}:{mn:02}:{sc:02}.{ms:03}Z");
        assert_eq!(
            hosted_pack::iso_utc_ms(&next_day),
            Some(cur_ms + 86_400_000),
            "day step mismatch: {cur} -> {next_day}"
        );
    }

    // Randomized invalid dates MUST be rejected.
    for _ in 0..150 {
        let bad = match rng.range(6) {
            0 => format!("196{}-01-01T00:00:00.000Z", rng.range(10)),
            1 => format!("2024-{:02}-01T00:00:00.000Z", 13 + rng.range(20)),
            2 => format!("2024-04-{:02}T00:00:00.000Z", 31 + rng.range(10)),
            3 => format!("2024-01-01T{:02}:00:00.000Z", 24 + rng.range(10)),
            4 => format!("2024-01-01T00:{:02}:00.000Z", 60 + rng.range(10)),
            _ => format!("2024-01-01T00:00:{:02}.000Z", 60 + rng.range(10)),
        };
        assert_eq!(
            hosted_pack::iso_utc_ms(&bad),
            None,
            "accepted invalid {bad}"
        );
    }
}

// ===========================================================================
// 8. Vercel Name & Skill Destination Consistency (B6.3, CE-D1)
// ===========================================================================

#[test]
fn prop_vercel_name_equals_skill_dest_safe_bounded_and_idempotent() {
    let alphabet: Vec<char> = vec![
        'a', 'A', '0', '-', '.', '_', '/', ' ', '@', '中', 'İ', 'ß', '\t', '\n',
    ];
    check_prop(
        "vercel_name_and_dest",
        801,
        280,
        |rng| rng.string_from(&alphabet, 280),
        |raw| {
            let v = cap::vercel_name(raw);
            let d = skill::dest(raw, skill::VERCEL);
            // CE-D1: skill::dest for VERCEL MUST equal cap::vercel_name identically!
            if d != v {
                return Err(format!(
                    "CE-D1 drift: dest({raw:?})={d:?} != vercel_name={v:?}"
                ));
            }
            if v.is_empty() || v.len() > 255 {
                return Err(format!("invalid len for {raw:?} -> {v:?}"));
            }
            if v.starts_with(['.', '-']) || v.ends_with(['.', '-']) {
                return Err(format!("untrimmed edge punctuation: {v:?}"));
            }
            if !v.bytes().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
            }) {
                return Err(format!("unsafe char in vercel_name: {v:?}"));
            }
            if cap::vercel_name(&v) != v {
                return Err(format!("non-idempotent vercel_name: {v:?}"));
            }
            Ok(())
        },
    );
    // Explicit CE-D1 regression anchors
    assert_eq!(skill::dest("foo--bar", skill::VERCEL), "foo-bar");
    assert_eq!(skill::dest("...", skill::VERCEL), "unnamed-skill");
}

// ===========================================================================
// 9. Skill Sources, Flag Injection & `cap::names` (A18, B6.1-B6.6, CE-D10)
// ===========================================================================

#[test]
fn prop_skill_sources_names_and_flag_injection_invariants() {
    // B6.1: native_value & marketplace::valid_source reject leading whitespace + `-` and controls.
    let ws = ["", " ", "  ", "\t"];
    let flag_words = ["-y", "--yes", "--scope", "-f", "--"];
    let safe_words = ["demo", "skills", "v1.0.0", "alpha_beta", "pack-1"];
    let mut rng = Rng::from_salt(901);

    for _ in 0..150 {
        let pad = *rng.pick(&ws);
        let flag = format!("{pad}{}", rng.pick(&flag_words));
        assert!(!cap::native_value(&flag), "native_value accepted {flag:?}");
        assert!(
            !marketplace::valid_source(&flag),
            "valid_source accepted {flag:?}"
        );

        let clean = *rng.pick(&safe_words);
        assert!(cap::native_value(clean), "native_value rejected {clean:?}");
        assert!(
            marketplace::valid_source(clean),
            "valid_source rejected {clean:?}"
        );

        // B6.5: source_id rejects control chars and bare `/`.
        let ctrl = format!("/{clean}\n--evil");
        assert!(!cap::source_id(&ctrl), "source_id accepted {ctrl:?}");
        assert!(!cap::source_id("/"));
        assert!(cap::source_id(&format!("/abs/{clean}")));
        assert!(cap::source_id(&format!("org/{clean}")));
    }

    // A18 & B6.2 & B6.6: exact_pack_source, same_source, display_source, marketplace::source_key.
    let segs = [
        "alpha", "beta", "gamma", "delta", "skills", "pack_1", "my-repo",
    ];
    for _ in 0..180 {
        let a = *rng.pick(&segs);
        let b = *rng.pick(&segs);
        let c = *rng.pick(&segs);
        let parent = format!("/tmp/{a}");
        let child = format!("/tmp/{a}/{b}");
        let file_url = format!("file://{parent}");
        assert!(cap::exact_pack_source(&parent, &parent));
        assert!(cap::exact_pack_source(&file_url, &parent));
        assert!(
            !cap::exact_pack_source(&child, &parent),
            "A18: child {child} matched parent {parent}"
        );
        // B6.2: `..` traversal never matches in same_source.
        let trav = format!("/tmp/{a}/../{c}");
        assert!(
            !cap::same_source(&trav, &parent),
            "B6.2: traversal {trav} matched {parent}"
        );

        // GitHub URL normalization symmetry (B6.6 / CE-D4).
        let mixed_owner = a.to_uppercase();
        let gh_https = format!("https://github.com/{mixed_owner}/{b}.git/");
        let gh_ssh = format!("git@github.com:{mixed_owner}/{b}");
        let gh_tree = format!("https://github.com/{a}/{b}/tree/main/skills/{c}");
        let short = format!("{a}/{b}");
        assert_eq!(cap::display_source(&gh_https), short);
        assert_eq!(cap::display_source(&gh_ssh), short);
        assert_eq!(cap::display_source(&gh_tree), short);
        assert!(cap::same_source(&gh_https, &short));
        assert!(cap::same_source(&gh_tree, &short));
        assert_eq!(
            marketplace::source_key(&gh_https),
            marketplace::source_key(&gh_ssh)
        );
    }

    // CE-D10: cap::names rejects absolute paths, traversal, and whitespace; accepts 1- or 2-segment scalars.
    for _ in 0..120 {
        let a = *rng.pick(&segs);
        let b = *rng.pick(&segs);
        let ok_gh = format!("{a}\tdesc\n{a}/{b}\tdesc2\n");
        let parsed = cap::names(&ok_gh, skill::GH).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0], (a.into(), a.into()));
        assert_eq!(parsed[1], (format!("{a}/{b}"), b.into()));

        for bad_line in [
            format!("/etc/{a}\tEvil\n"),
            format!("../{a}\tEvil\n"),
            format!("{a} {b}\tEvil\n"),
            format!("{a}/{b}/{a}\tEvil\n"),
            format!("--{a}\tEvil\n"),
        ] {
            assert!(
                cap::names(&bad_line, skill::GH).is_err(),
                "CE-D10 accepted adversarial member: {bad_line:?}"
            );
        }
    }
}

// ===========================================================================
// 10. Codex Local Checkouts (B7.2 / Kills M6b / CE-D9) & Corresponds (CE-D7)
// ===========================================================================

#[test]
fn prop_codex_local_checkouts_and_corresponds_skill_md() {
    let comments = [
        "",
        " # comment",
        " # [not_a_section]",
        " # source = \"/evil\"",
    ];
    let manifests = [
        (".agents/plugins/marketplace.json", true),
        (".codex-plugin/marketplace.json", true),
        (".cursor-plugin/marketplace.json", false),
    ];
    let mut rng = Rng::from_salt(1001);

    for case in 0..80 {
        let tmp = TempDir::new(&format!("codex-mkt-{case}"));
        let mkt_dir = tmp.path().join("mkt");
        let (rel, allowed) = *rng.pick(&manifests);
        let manifest_path = mkt_dir.join(rel);
        fs::create_dir_all(manifest_path.parent().unwrap()).unwrap();
        fs::write(&manifest_path, "{}").unwrap();
        let canonical = mkt_dir.canonicalize().unwrap();

        let c1 = *rng.pick(&comments);
        let c2 = *rng.pick(&comments);
        // Exercise multiple valid TOML 1.0 forms (CE-D9): spaced headers, quoted keys, inline tables.
        let cfg = match rng.range(4) {
            0 => format!(
                "[marketplaces.demo]{c1}\nsource = \"{}\"{c2}\n",
                mkt_dir.display()
            ),
            1 => format!(
                "[ marketplaces.spaced ]{c1}\nsource = '{}'{c2}\n",
                mkt_dir.display()
            ),
            2 => format!(
                "[marketplaces.\"a#b\"]{c1}\nsource = \"{}\"{c2}\n",
                mkt_dir.display()
            ),
            _ => format!(
                "[marketplaces]\ndemo = {{ source = \"{}\" }}{c1}\n",
                mkt_dir.display()
            ),
        };
        fs::write(tmp.path().join("config.toml"), &cfg).unwrap();

        let got = codex_plugin::local_checkouts(tmp.path());
        if allowed {
            assert_eq!(
                got,
                vec![canonical],
                "case {case} missed valid TOML:\n{cfg}"
            );
        } else {
            assert!(
                got.is_empty(),
                "M6b violation: accepted .cursor-plugin in case {case}: {got:?}"
            );
        }
    }

    // CE-D7: `codex_plugin::corresponds` handles BOTH `skills/<name>` and `skills/<name>/SKILL.md`.
    let names = ["demo", "review", "tdd-kit", "alpha_1"];
    for case in 0..40 {
        let tmp = TempDir::new(&format!("codex-corr-{case}"));
        let src = tmp.path().join("repo");
        let sk_name = *rng.pick(&names);
        let sk_dir = src.join("skills").join(sk_name);
        fs::create_dir_all(&sk_dir).unwrap();
        fs::write(
            sk_dir.join("SKILL.md"),
            format!("---\nname: {sk_name}\n---\n"),
        )
        .unwrap();
        fs::create_dir_all(src.join(".codex-plugin")).unwrap();
        fs::write(
            src.join(".codex-plugin/plugin.json"),
            r#"{"skills":"skills"}"#,
        )
        .unwrap();
        let plugin = codex_plugin::Plugin(
            format!("p{case}@m"),
            false,
            true,
            Some("1.0".into()),
            src.clone(),
            true,
        );
        assert!(
            codex_plugin::corresponds(&plugin, &src, &format!("skills/{sk_name}/SKILL.md")),
            "CE-D7: exact SKILL.md member path failed"
        );
        assert!(codex_plugin::corresponds(&plugin, &src, sk_name));
        assert!(!codex_plugin::corresponds(&plugin, &src, "nonexistent"));
    }
}

// ===========================================================================
// 11. Claude Plugin Parser, Profile Matching & Drift Lattice (A25, A28, C9)
// ===========================================================================

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "self-contained property generator and shrinking suite"
)]
fn prop_claude_plugin_parser_profile_matching_and_drift_invariants() {
    let mut rng = Rng::from_salt(1101);
    let ids = ["demo@mkt", "review@corp", "a_b@c-d"];
    let scopes = ["user", "project", "local"];

    // A25: parse_plugins rejects malformed JSON or missing/non-bool `enabled`.
    for _ in 0..100 {
        let id = *rng.pick(&ids);
        let scope = *rng.pick(&scopes);
        let enabled = rng.bool();
        let valid = format!(r#"[{{"id":"{id}","scope":"{scope}","enabled":{enabled}}}]"#);
        let parsed = claude_plugin::parse_plugins(&valid).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].enabled, enabled);

        for bad in [
            format!(r#"[{{"id":"{id}","scope":"{scope}"}}]"#),
            format!(r#"[{{"id":"{id}","scope":"{scope}","enabled":"false"}}]"#),
            format!(r#"[{{"id":"{id}","scope":"{scope}","enabled":null}}]"#),
            format!(r#"{{"id":"{id}"}}"#),
        ] {
            assert!(
                claude_plugin::parse_plugins(&bad).is_err(),
                "A25 accepted malformed plugin entry: {bad}"
            );
        }
    }

    // Migrated from multi-profile `profile_name_matches`: official `~/.claude` only.
    // Protected behavior: `config_dir` accepts official aliases and rejects custom `.claude-*` profiles.
    for ok_alias in ["claude", "default", "user"] {
        assert!(
            claude_plugin::config_dir(Some(ok_alias)).is_ok(),
            "official alias {ok_alias} rejected"
        );
    }
    for custom in ["claude-kimi", "claude-mi", "kimi", "/tmp/.claude-glm"] {
        assert!(
            claude_plugin::config_dir(Some(custom)).is_err(),
            "custom profile {custom} must be rejected"
        );
    }

    // C9: claude_drift::overrides (cross-layer override + sticky unknown) on official `~/.claude`.
    let valid_modes = ["on", "name-only", "user-invocable-only", "off"];
    let bad_payloads = [
        "{broken json",
        r#"{"skillOverrides":"not-object"}"#,
        r#"{"skillOverrides":{"demo":"bogus-mode"}}"#,
        r#"{"skillOverrides":{"demo":{"mode":123}}}"#,
    ];
    for case in 0..80 {
        let tmp = TempDir::new(&format!("drift-{case}"));
        let claude_dir = tmp.path().join(".claude");
        let proj_dir = tmp.path().join("proj");
        fs::create_dir_all(&claude_dir).unwrap();
        fs::create_dir_all(proj_dir.join(".claude")).unwrap();
        let layer_paths = [
            claude_dir.join("settings.json"),
            proj_dir.join(".claude/settings.json"),
            proj_dir.join(".claude/settings.local.json"),
        ];
        let mut expected_mode: Option<String> = None;
        let mut expected_unk = false;
        for lp in &layer_paths {
            match rng.range(4) {
                0 => {} // absent layer
                1 => {
                    // Valid override
                    let m = *rng.pick(&valid_modes);
                    let body = if rng.bool() {
                        format!(r#"{{"skillOverrides":{{"demo":"{m}"}}}}"#)
                    } else {
                        format!(r#"{{"skillOverrides":{{"demo":{{"mode":"{m}"}}}}}}"#)
                    };
                    fs::write(lp, body).unwrap();
                    expected_mode = Some(m.into());
                }
                2 => {
                    // Valid settings without this skill
                    fs::write(lp, r#"{"skillOverrides":{"other":"off"}}"#).unwrap();
                }
                _ => {
                    // Broken / unknown layer -> MUST make unk sticky!
                    fs::write(lp, rng.pick(&bad_payloads)).unwrap();
                    expected_unk = true;
                }
            }
        }
        let (mode, _raw, unk) =
            claude_drift::claude_overrides(&claude_dir, Some(&proj_dir), "demo");
        assert_eq!(unk, expected_unk, "C9 sticky-unknown mismatch case {case}");
        if !expected_unk {
            assert_eq!(
                mode, expected_mode,
                "C9 cross-layer override mismatch case {case}"
            );
        }
    }

    // Regression property for frontmatter_mode (`--mode auto|manual` & Issue #5b/#6a):
    let keys = [
        "disable-model-invocation",
        "disableModelInvocation",
        "disable_model_invocation",
    ];
    let vals = ["true", "TRUE", "false", "FALSE"];
    for case in 0..80 {
        let tmp = TempDir::new(&format!("fm-mode-{case}"));
        let key = *rng.pick(&keys);
        let val = *rng.pick(&vals);
        let body = if rng.bool() {
            format!("---\nname: s{case}\n{key}: {val}\n---\nbody\n")
        } else {
            format!("---\nname: s{case}\n---\nbody\n")
        };
        let expect_manual = body.contains(": true") || body.contains(": TRUE");
        fs::write(tmp.path().join("SKILL.md"), &body).unwrap();
        assert_eq!(
            crate::skill::invocation::frontmatter_mode(tmp.path()),
            if expect_manual { "manual" } else { "auto" }
        );
    }
}

// ===========================================================================
// 12. Native App Specs, Settings, Safe Key, npm_names, pnpm_shim & brew.env
//     (Kills M6c; Covers A12, B8.1, B8.3, B8.4, CE-E4, CE-E5, CE-E6, CE-E9)
// ===========================================================================

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "self-contained property generator and shrinking suite"
)]
fn prop_native_app_specs_settings_safe_key_npm_names_pnpm_shim_and_brew_env() {
    let mut rng = Rng::from_salt(1201);
    let scopes = ["scope", "types", "my-org", "v1_2"];
    let pkgs = ["pkg", "cli-tool", "demo_1", "a.b"];
    let vers = ["1.0.0", "^2.3.4", "~0.1.0", "latest"];

    // package_spec positive + adversarial
    for _ in 0..150 {
        let sc = *rng.pick(&scopes);
        let pk = *rng.pick(&pkgs);
        let vr = *rng.pick(&vers);
        assert_eq!(
            native_app::node::package_spec(&format!("@{sc}/{pk}@{vr}")).unwrap(),
            (format!("@{sc}/{pk}").as_str(), Some(vr))
        );
        assert_eq!(native_app::node::package_spec(pk).unwrap(), (pk, None));
        for bad in [
            format!("--{pk}"),
            format!("file:/tmp/{pk}"),
            format!("@{sc}/{pk}@"),
            format!("@{sc}"),
            format!("{pk}@npm:other"),
            pk.to_uppercase(),
        ] {
            assert!(
                native_app::node::package_spec(&bad).is_err(),
                "accepted invalid package_spec {bad:?}"
            );
        }
    }

    // CE-E5 & CE-E9: safe_key & parse_settings
    let hosts = ["registry.npmjs.org/", "npm.pkg.github.com/", "local:4873/"];
    let auth_sufs = [":_authToken", ":_password", ":username"];
    for _ in 0..150 {
        let sc = *rng.pick(&scopes);
        let host = *rng.pick(&hosts);
        let suf = *rng.pick(&auth_sufs);
        let scope_key = format!("@{sc}:registry");
        let auth_key = format!("//{host}{suf}");
        assert!(native_app::node::safe_key(&scope_key, true));
        assert!(native_app::node::safe_key(&auth_key, true));

        let yaml = format!("{scope_key}: https://registry.npmjs.org/\n{auth_key}: tok123\n");
        let parsed = native_app::node::parse_settings(&yaml, ':', true).unwrap();
        assert_eq!(
            parsed.get(&scope_key).map(String::as_str),
            Some("https://registry.npmjs.org/")
        );
        assert_eq!(parsed.get(&auth_key).map(String::as_str), Some("tok123"));

        // CE-E9 adversarial whitespace/controls/empty host/empty scope
        for bad_k in [
            format!("@{sc} x:registry"),
            format!("@{sc}\x00:registry"),
            format!("//{host}\n{suf}"),
            "@:registry".into(),
            format!("//{suf}"),
        ] {
            assert!(
                !native_app::node::safe_key(&bad_k, true),
                "CE-E9 accepted {bad_k:?}"
            );
        }
    }

    // CE-E6 / B8.1: npm_names ignores regular files and dotfiles inside `@scope/`
    for case in 0..40 {
        let tmp = TempDir::new(&format!("npm-names-{case}"));
        let root = tmp.path();
        let mut expected = BTreeSet::new();
        for _ in 0..=rng.range(4) {
            let pk = *rng.pick(&pkgs);
            fs::create_dir_all(root.join(pk)).unwrap();
            expected.insert(pk.to_owned());
        }
        let sc = format!("@{}", rng.pick(&scopes));
        fs::create_dir_all(root.join(&sc)).unwrap();
        let sp = *rng.pick(&pkgs);
        fs::create_dir_all(root.join(&sc).join(sp)).unwrap();
        expected.insert(format!("{sc}/{sp}"));
        // Plant regular files & dotfiles inside `@scope/` — MUST be skipped (CE-E6)!
        fs::write(root.join(&sc).join("README"), "readme").unwrap();
        fs::write(root.join(&sc).join(".DS_Store"), "ds").unwrap();
        assert_eq!(native_app::node::npm_names(root).unwrap(), expected);
    }

    // CE-E4: normalize_script strips leading `./` and pnpm_shim matches normalized target.
    for case in 0..50 {
        let tmp = TempDir::new(&format!("pnpm-shim-{case}"));
        let sub = *rng.pick(&pkgs);
        let dots = "./".repeat(rng.range(4));
        let script = format!("{dots}bin/{sub}.js");
        let norm = native_app::node::normalize_script(&script).unwrap();
        assert_eq!(norm, PathBuf::from(format!("bin/{sub}.js")));
        let entry = tmp.path().join("entry");
        let shim = tmp.path().join("shim");
        let target = entry.join(&norm);
        fs::write(
            &shim,
            format!("#!/bin/sh\n# cmd-shim-target={}\n", target.display()),
        )
        .unwrap();
        assert!(native_app::node::pnpm_shim(&shim, &target));
        assert!(native_app::node::normalize_script("../evil.js").is_err());
        assert!(native_app::node::normalize_script("/abs/evil.js").is_err());
    }

    // B8.3 (Kills M6c!): brew.env key whitespace trimming never bypasses allowlist.
    let safe_keys = [
        "HOMEBREW_NO_INSTALL_CLEANUP",
        "HOMEBREW_NO_AUTO_UPDATE",
        "HOMEBREW_CACHE",
    ];
    let blocked_keys = [
        "HOMEBREW_RUBY_PATH",
        "HOMEBREW_CURL_PATH",
        "HOMEBREW_API_DOMAIN",
    ];
    let pads = ["", " ", "  ", "\t", " \t "];
    for case in 0..80 {
        let tmp = TempDir::new(&format!("brew-env-{case}"));
        let env_file = tmp.path().join("brew.env");
        let pad_l = *rng.pick(&pads);
        let pad_r = *rng.pick(&pads);
        let expect_ok = rng.bool();
        let key = if expect_ok {
            *rng.pick(&safe_keys)
        } else {
            *rng.pick(&blocked_keys)
        };
        fs::write(&env_file, format!("# comment\n{pad_l}{key}{pad_r}=1\n")).unwrap();
        let res = native_app::brew::audit_env(&env_file);
        assert_eq!(
            res.is_ok(),
            expect_ok,
            "M6c violation case {case}: {pad_l:?}+{key}+{pad_r:?} -> {res:?}"
        );
    }
}

// ===========================================================================
// 13. Skill Invocation 6-Agent Read-Only Discovery & Frontmatter (CE-A1, CE-A3, C5-C8)
// ===========================================================================

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "self-contained property generator and shrinking suite"
)]
fn prop_skill_invocation_frontmatter_and_six_agent_configs() {
    let mut rng = Rng::from_salt(1301);
    let fillers = ["", "   ", "# top comment", "- item1", "- item2"];

    // CE-A3 & B6.4: frontmatter accepts blank lines, `#` comments, and zero-indent YAML sequences;
    // rejects unclosed fences, duplicate keys, and unclosed quotes.
    for case in 0..80 {
        let tmp = TempDir::new(&format!("fm-{case}"));
        let p = tmp.path().join("SKILL.md");
        let mut fm = String::from("---\nname: demo\nallowed-tools:\n");
        for _ in 0..=rng.range(4) {
            fm.push_str(rng.pick(&fillers));
            fm.push('\n');
        }
        let disable = rng.bool();
        let _ = writeln!(fm, "disable-model-invocation: {disable}\n---\nbody");
        fs::write(&p, &fm).unwrap();
        let parsed = cap::read_frontmatter(&p)
            .unwrap_or_else(|e| panic!("CE-A3 rejected valid frontmatter:\n{fm}\nerr={e}"));
        assert_eq!(parsed.get("name").map(String::as_str), Some("demo"));
        assert_eq!(
            parsed.get("disable-model-invocation").map(String::as_str),
            Some(if disable { "true" } else { "false" })
        );
        assert_eq!(cap::skill_name(&fm).as_deref(), Some("demo"));

        // Unclosed fence & duplicate keys MUST fail.
        assert!(cap::skill_name("---\nname: demo\nbody without close\n").is_none());
        fs::write(&p, "---\nname: a\nname: b\n---\n").unwrap();
        assert!(cap::read_frontmatter(&p).is_err());
    }

    // C6/C7/C8: Codex last-rule-wins, Grok multiline TOML with `#` comments, ZCode global/per-path,
    // and read-only guidance for all 6 agents.
    let comments = ["", " # note", " # [bracket]", " # \"quoted\""];
    for case in 0..60 {
        let tmp = TempDir::new(&format!("inv-{case}"));
        let home = tmp.path();
        let shared = home.join(".agents/skills");
        let skill_dir = shared.join("demo");
        fs::create_dir_all(&skill_dir).unwrap();
        let mf = skill_dir.join("SKILL.md");
        fs::write(&mf, "---\nname: demo\n---\n").unwrap();

        // 1. Codex config.toml: random sequence of rules -> last matching rule wins!
        fs::create_dir_all(home.join(".codex")).unwrap();
        let mut codex_cfg = String::new();
        let mut last_codex: Option<bool> = None;
        for _ in 0..=rng.range(5) {
            let en = rng.bool();
            if rng.bool() {
                last_codex = Some(en);
                if rng.bool() {
                    let _ = write!(
                        codex_cfg,
                        "[[skills.config]]\nname = \"demo\"\nenabled = {en}\n\n"
                    );
                } else {
                    let _ = write!(
                        codex_cfg,
                        "[[skills.config]]\npath = {:?}\nenabled = {en}\n\n",
                        mf.display().to_string()
                    );
                }
            } else {
                let _ = write!(
                    codex_cfg,
                    "[[skills.config]]\nname = \"other\"\nenabled = {en}\n\n"
                );
            }
        }
        fs::write(home.join(".codex/config.toml"), &codex_cfg).unwrap();

        // 2. Grok config.toml: multiline array with `#` inline comments (C6).
        fs::create_dir_all(home.join(".grok")).unwrap();
        let grok_off = rng.bool();
        let c = *rng.pick(&comments);
        let grok_item = if grok_off { "DEMO" } else { "unrelated" };
        let grok_cfg = format!("[skills]\ndisabled = [\n  \"{grok_item}\",{c}\n]\n");
        fs::write(home.join(".grok/config.toml"), &grok_cfg).unwrap();

        // 3. ZCode config.json: global `enabled: false` vs per-path `enable: true|false`.
        fs::create_dir_all(home.join(".zcode/cli")).unwrap();
        let zcode_global_off = rng.bool();
        let zcode_path_en = rng.bool();
        let zcode_cfg = serde_json::json!({
            "skills": {
                "enabled": !zcode_global_off,
                mf.display().to_string(): { "enable": zcode_path_en }
            }
        });
        fs::write(
            home.join(".zcode/cli/config.json"),
            serde_json::to_string(&zcode_cfg).unwrap(),
        )
        .unwrap();

        let row = skill::Skill::new("demo".into(), "disk", "—".into(), (skill_dir, shared));
        let lines = skill::invocation::lines(&row, home);
        assert_eq!(lines.len(), 6);

        // Verify Codex line
        match last_codex {
            Some(true) => assert!(lines[0].contains("enabled in config"), "{}", lines[0]),
            Some(false) => assert!(lines[0].contains("disabled in config"), "{}", lines[0]),
            None => assert!(lines[0].contains("not configured"), "{}", lines[0]),
        }
        // Verify Grok line
        if grok_off {
            assert!(lines[1].contains("disabled in config"), "{}", lines[1]);
        } else {
            assert!(lines[1].contains("auto + manual"), "{}", lines[1]);
        }
        // Verify ZCode line
        if zcode_global_off {
            assert!(lines[5].contains("globally disabled"), "{}", lines[5]);
        } else if zcode_path_en {
            assert!(lines[5].contains("enabled in config"), "{}", lines[5]);
        } else {
            assert!(lines[5].contains("disabled in config"), "{}", lines[5]);
        }

        // Matrix & read-only guidance include `mo config edit` hints for configurable agents.
        let guide = skill::invocation::guidance(&[&row], home).unwrap();
        assert!(guide.iter().any(|l| l.contains("mo config edit")));
    }
}

// ===========================================================================
// 14. Presentation Wrapping, CE-F1 Control+UTF-8 & Narrow Budgets (Kills M4!)
// ===========================================================================

#[test]
fn prop_presentation_wrap_width_bound_ce_f1_and_narrow_tables() {
    let alpha: Vec<&str> = vec![
        "a",
        " ",
        "/",
        "中",
        "宽",
        "e\u{0301}",
        "🇺🇸",
        "👨‍👩‍👧‍👦",
        "👍🏽",
        "𠀀",
        "❤\u{fe0f}",
        "\t",
        "\x07",
        "\x1b",
    ];
    check_prop(
        "presentation_wrap_and_ce_f1",
        1401,
        280,
        |rng| {
            let len = rng.stratified_len(24);
            let s: String = (0..len).map(|_| *rng.pick(&alpha)).collect();
            let cols = match rng.range(6) {
                0 => 0,
                1 => 1,
                2 => 2,
                3 => 3,
                4 => 4,
                _ => rng.range(24),
            };
            (s, cols)
        },
        |(text, cols)| {
            // CE-F1: fit & fit_middle NEVER panic on control+UTF-8 and always stay within `cols`.
            let fitted = presentation::fit(text, *cols);
            if presentation::width(&fitted) > *cols {
                return Err(format!("fit exceeded budget {cols}: {fitted:?}"));
            }
            let mid = presentation::fit_middle(text, *cols);
            if presentation::width(&mid) > *cols {
                return Err(format!("fit_middle exceeded budget {cols}: {mid:?}"));
            }

            // B9.1 + A30 (Kills Mutation M4!):
            // Every wrapped chunk fits within `wrap_cols` whenever the first grapheme fits,
            // never panics, always advances, and reconstructs `text` with zero byte loss.
            let wrap_cols = (*cols).max(1);
            let mut rest = text.as_str();
            let mut rebuilt = String::new();
            let mut steps = 0_usize;
            while !rest.is_empty() {
                let cut = presentation::wrapped_len(rest, wrap_cols);
                if cut == 0 || cut > rest.len() || !rest.is_char_boundary(cut) {
                    return Err(format!(
                        "invalid cut={cut} for rest={rest:?}, cols={wrap_cols}"
                    ));
                }
                let chunk = &rest[..cut];
                let first_g = rest.graphemes(true).next().unwrap_or("");
                if presentation::width(first_g) <= wrap_cols
                    && presentation::width(chunk) > wrap_cols
                {
                    return Err(format!(
                        "M4 violation: chunk {chunk:?} width {} exceeded cols {wrap_cols}",
                        presentation::width(chunk)
                    ));
                }
                rebuilt.push_str(chunk);
                rest = &rest[cut..];
                steps += 1;
                if steps > text.len() + 1 {
                    return Err("wrapped_len failed to terminate".into());
                }
            }
            if rebuilt != *text {
                return Err(format!("byte loss: {rebuilt:?} != {text:?}"));
            }

            // Narrow/zero-budget table never panics and never emits U+3000.
            let tbl = presentation::wrapped_table(
                &["名称", "值"],
                &[vec!["demo".into(), text.clone()]],
                *cols,
                &[],
                true,
            );
            if tbl.contains('\u{3000}') {
                return Err(format!("U+3000 emitted in table: {tbl:?}"));
            }
            Ok(())
        },
    );
}

// ===========================================================================
// 15. Help Index CJK Display-Width Alignment (B11.2 — Kills M6e!)
// ===========================================================================

#[test]
fn prop_help_index_aligns_cjk_by_display_width() {
    let mut rng = Rng::from_salt(1501);
    let names = [
        "app",
        "配置",
        "技能管理",
        "config",
        "x",
        "能力包",
        "plugin",
        "应用管理",
        "市场",
        "tldr",
    ];
    for _ in 0..60 {
        let mut cmd = clap::Command::new("mo");
        let count = 2 + rng.range(5);
        let mut used = BTreeSet::new();
        for _ in 0..count {
            let name = *rng.pick(&names);
            if used.insert(name) {
                cmd = cmd.subcommand(clap::Command::new(name).about("说明"));
            }
        }
        if used.len() < 2 {
            continue;
        }
        let block = help::index_block(&cmd, false);
        let cols: Vec<usize> = block
            .lines()
            .filter_map(|line| {
                line.find("说明")
                    .map(|idx| presentation::width(&line[..idx]))
            })
            .collect();
        assert!(cols.len() >= 2);
        assert!(
            cols.windows(2).all(|w| w[0] == w[1]),
            "M6e violation: misaligned CJK columns {cols:?}:\n{block}"
        );
    }
}

// ===========================================================================
// 16. Fuzzy Score Prefix ⊆ Fuzzy & Subsequence (with shrinking & MO_PROP_SEED)
// ===========================================================================

#[test]
fn prop_util_fuzzy_score_prefix_subset_and_subsequence() {
    let alphabet: Vec<char> = "abcAB-/_.@: 中文kim".chars().collect();
    check_prop(
        "fuzzy_score_prefix_and_subsequence",
        1601,
        400,
        |rng| {
            let cand = rng.string_from(&alphabet, 16);
            let chars: Vec<char> = cand.chars().collect();
            let query = if rng.bool() && !chars.is_empty() {
                let take = rng.range(chars.len() + 1);
                chars[..take].iter().collect()
            } else {
                rng.string_from(&alphabet, 5)
            };
            (query, cand)
        },
        |(query, cand)| {
            let lowered = query.to_lowercase();
            let cand_low = cand.to_lowercase();
            let hit = util::fuzzy_score(query, cand);
            if cand_low.starts_with(&lowered) && hit.is_none() {
                return Err(format!("prefix {query:?} missed fuzzy hit on {cand:?}"));
            }
            if hit.is_some() {
                let mut rest = cand_low.chars();
                let is_subseq = lowered.chars().all(|w| rest.any(|c| c == w));
                if !is_subseq {
                    return Err(format!(
                        "fuzzy hit {query:?} is not subsequence of {cand:?}"
                    ));
                }
            }
            Ok(())
        },
    );
}

// ===========================================================================
// 17. Builtin Agent Catalog Adversarial Validation (A10)
// ===========================================================================

#[test]
fn prop_builtin_agent_catalog_rejects_traversal_and_collisions() {
    let base = catalog::builtin().expect("builtin catalog must parse");
    assert!(!base.agents.is_empty());
    let mut rng = Rng::from_salt(1701);
    let bad_execs = ["../evil", "a/b", "", "-flag", "tool\x07"];
    let bad_dirs = ["../escape", "/abs", "a/b", ""];

    for case in 0..80 {
        let mut doc: serde_json::Value =
            serde_json::from_str(include_str!("../../catalog/agents.json")).unwrap();
        let arr = doc["agents"].as_array_mut().unwrap();
        let idx = rng.range(arr.len());
        match rng.range(4) {
            0 => {
                // Inject bad executable
                arr[idx]["executable"] = serde_json::Value::String((*rng.pick(&bad_execs)).into());
            }
            1 => {
                // Inject case-colliding duplicate name
                let dup = arr[idx]["name"].as_str().unwrap().to_uppercase();
                let mut clone = arr[idx].clone();
                clone["name"] = serde_json::Value::String(dup);
                arr.push(clone);
            }
            2 => {
                // Inject bad mise_directory
                arr[idx]["mise_directory"] =
                    serde_json::Value::String((*rng.pick(&bad_dirs)).into());
            }
            _ => {
                // Corrupt schema version
                doc["schema_version"] = serde_json::json!(99 + case);
            }
        }
        let mutated = serde_json::to_string(&doc).unwrap();
        assert!(
            catalog::parse_builtin(&mutated).is_none(),
            "case {case}: catalog::parse_builtin accepted mutated catalog: {mutated}"
        );
    }
}

// ===========================================================================
// 18. Agent Launcher Shim Filtering (Regression: uninstalled agent shims)
// ===========================================================================

#[test]
fn prop_agent_launcher_skips_shims_and_resolves_first_real_executable() {
    use std::os::unix::fs::PermissionsExt as _;

    let tmp = TempDir::new("prop-launcher");
    let root = tmp.path();
    let mut rng = Rng::from_salt(1801);
    let shim_kinds = ["shims", "cmux-cli-shims"];
    let prefixes = ["alpha", "beta", "gamma", "nested/dir"];

    for case in 0..48 {
        let case_dir = root.join(format!("c{case}"));
        let shim_count = 1 + rng.range(3);
        let real_count = rng.range(3);
        let mut entries: Vec<(PathBuf, bool)> = Vec::new();

        for i in 0..shim_count {
            let kind = *rng.pick(&shim_kinds);
            let sub = if rng.bool() {
                format!("{kind}/sub-{i}")
            } else {
                kind.to_owned()
            };
            let dir = case_dir.join(format!("s{i}/{sub}"));
            fs::create_dir_all(&dir).unwrap();
            let bin = dir.join("claude");
            fs::write(&bin, "#!/bin/sh\nexit 0\n").unwrap();
            fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
            if rng.bool() {
                // Also test a normal dir containing a symlink pointing into the shim dir
                let alias_dir = case_dir.join(format!("alias-{i}/bin"));
                fs::create_dir_all(&alias_dir).unwrap();
                symlink(&bin, alias_dir.join("claude")).unwrap();
                entries.push((alias_dir, false));
            }
            entries.push((dir, false));
        }

        for i in 0..real_count {
            let dir = case_dir.join(format!("r{i}/{}/bin", rng.pick(&prefixes)));
            fs::create_dir_all(&dir).unwrap();
            let bin = dir.join("claude");
            fs::write(&bin, "#!/bin/sh\nexit 0\n").unwrap();
            fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
            entries.push((dir, true));
        }

        // Fisher-Yates shuffle to randomize relative ordering of shims vs real dirs
        for i in (1..entries.len()).rev() {
            let j = rng.range(i + 1);
            entries.swap(i, j);
        }

        let joined = env::join_paths(entries.iter().map(|(d, _)| d)).unwrap();
        let expected = entries
            .iter()
            .find(|(_, is_real)| *is_real)
            .map(|(d, _)| d.join("claude"));
        let actual = mise::agents::launcher_in(&joined, "claude");
        assert_eq!(
            actual, expected,
            "case {case}: launcher_in mismatch for entries={entries:?}"
        );
    }
}

#[test]
fn prop_printable_shell_args_restore_original_utf8_bytes() {
    let alphabet: Vec<_> = "az01237= '\"$\\\t\n\r!\u{1b}\u{2069}中e\u{301}🐾"
        .chars()
        .collect();
    check_prop(
        "printed_args",
        302,
        48,
        |r| r.string_from(&alphabet, 48),
        |arg| {
            let shown = util::shell_arg(arg);
            if output::sanitize(&shown, false) != shown {
                return Err(format!("terminal replaces bytes in {shown:?}"));
            }
            let script = format!("printf '%s' {shown}");
            for (shell, opts) in [
                ("/bin/zsh", &["-f"][..]),
                ("/bin/bash", &["--noprofile", "--norc"][..]),
            ] {
                let out = std::process::Command::new(shell)
                    .env_clear()
                    .env("LC_ALL", "C")
                    .args(opts)
                    .arg("-c")
                    .arg(&script)
                    .output()
                    .map_err(|e| e.to_string())?;
                if !out.status.success() || out.stdout != arg.as_bytes() {
                    return Err(format!("{shell} {shown:?} -> {out:?}"));
                }
            }
            Ok(())
        },
    );
}
