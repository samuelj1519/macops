#![cfg(test)]
//! Replayable `SplitMix64` cases shared by unit and compiled CLI tests.
use std::env;

/// Strictly parses `MO_PROP_SEED` (supports decimal and `0x`/`0X` hex).
/// Invalid values panic immediately instead of silently falling back.
#[must_use]
pub fn active_seed() -> u64 {
    seed_or(0x5EED_C0DE_2026_1208)
}

#[must_use]
pub fn seed_or(default: u64) -> u64 {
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
        Err(_) => default,
    }
}

/// Fast, deterministic `SplitMix64` PRNG.
#[derive(Debug)]
pub struct Rng(u64);

impl Rng {
    #[must_use]
    pub fn from_salt(salt: u64) -> Self {
        Self(active_seed() ^ salt.wrapping_mul(0x9E37_79B9_7F4A_7C15))
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn range(&mut self, bound: usize) -> usize {
        if bound == 0 {
            return 0;
        }
        usize::try_from(self.next_u64() % (bound as u64)).unwrap_or(0)
    }

    pub fn bool(&mut self) -> bool {
        self.next_u64() & 1 == 1
    }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.range(items.len())]
    }

    /// Stratified length sampling: guarantees high hit rates on 0, 1..=3, 254..=256, and long inputs.
    pub fn stratified_len(&mut self, max_len: usize) -> usize {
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

    pub fn string_from(&mut self, alphabet: &[char], max_len: usize) -> String {
        let len = self.stratified_len(max_len);
        (0..len).map(|_| *self.pick(alphabet)).collect()
    }
}

pub trait Shrink: Clone + std::fmt::Debug {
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
pub fn check_prop<T: Shrink>(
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
