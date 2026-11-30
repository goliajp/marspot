//! The words of a fact line, and the rule that keeps text out of the
//! trace: a key is kept only when its kind lists it, and a value only
//! when it is short and made of the characters of numbers, ids, model
//! names and the scheduler's own words.

use std::collections::BTreeMap;

pub const DAY: i64 = 86_400;
pub const HOUR: i64 = 3_600;

/// The longest value kept; ids are 36, model names shorter.
const VALUE_MAX: usize = 48;

/// Whether `v` may go into the trace as a value.  No `/`: no model name
/// has one, and a value with one may be a path.
pub fn safe(v: &str) -> bool {
    !v.is_empty() && v.len() <= VALUE_MAX && v.bytes().all(|b| b.is_ascii_alphanumeric() || b"._:-+,#".contains(&b))
}

/// A value the source writes as `a/b` (a hit ratio, a usage window), as
/// `a:b`; a second `/` still keeps it out.
pub fn ratio(v: &str) -> String {
    v.replacen('/', ":", 1)
}

/// `k=v` words of a detail; a word without `=` is skipped.
pub fn pairs(detail: &str) -> impl Iterator<Item = (&str, &str)> {
    detail.split(' ').filter_map(|w| w.split_once('='))
}

pub fn get<'a>(detail: &'a str, key: &str) -> Option<&'a str> {
    pairs(detail).find(|(k, _)| *k == key).map(|(_, v)| v)
}

/// A value written as one word by the shell, decoded: `%25`, `%20`,
/// `%09`, `%0A`.
pub fn unword(v: &str) -> String {
    v.replace("%20", " ").replace("%09", "\t").replace("%0A", "\n").replace("%25", "%")
}

/// One trace line being built: `kind` and `k=v` words, values checked.
pub struct Line {
    pub at: i64,
    pub kind: &'static str,
    words: String,
}

impl Line {
    pub fn new(at: i64, kind: &'static str) -> Line {
        Line { at, kind, words: String::new() }
    }

    /// Adds `k=v` when `v` is safe; anything else is dropped.
    pub fn kv(mut self, k: &str, v: impl AsRef<str>) -> Line {
        let v = v.as_ref();
        if safe(v) {
            if !self.words.is_empty() {
                self.words.push(' ');
            }
            self.words.push_str(k);
            self.words.push('=');
            self.words.push_str(v);
        }
        self
    }

    /// The listed keys of `detail`, each when safe.
    pub fn keep(self, detail: &str, keys: &[&str]) -> Line {
        keys.iter().fold(self, |l, k| match get(detail, k) {
            Some(v) => l.kv(k, v),
            None => l,
        })
    }

    pub fn text(&self) -> String {
        format!("{}\t{}\t{}\n", self.at, self.kind, self.words)
    }
}

/// `YYYYMMDD` of unix seconds, UTC.
pub fn ymd(secs: i64) -> String {
    let z = secs.div_euclid(DAY) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}{m:02}{d:02}")
}

/// Unix seconds at the start of a `YYYYMMDD` day, UTC.
pub fn day_start(ymd: &str) -> Option<i64> {
    let n = |r: std::ops::Range<usize>| ymd.get(r)?.parse::<i64>().ok();
    let iso = format!("{:04}-{:02}-{:02}T00:00:00", n(0..4)?, n(4..6)?, n(6..8)?);
    marspot_adapters::claude::text::unix_of_iso(&iso)
}

/// The trace by day: each day's lines, in the order they are added.
#[derive(Default)]
pub struct Trace {
    pub days: BTreeMap<String, Vec<(i64, String)>>,
}

impl Trace {
    pub fn add(&mut self, l: Line) {
        self.days.entry(ymd(l.at)).or_default().push((l.at, l.text()));
    }

    /// Each day's lines sorted by time, ties kept in the order added.
    pub fn sorted(mut self) -> BTreeMap<String, Vec<(i64, String)>> {
        for lines in self.days.values_mut() {
            marspot_sort::by_key(lines, |(at, _)| *at);
        }
        self.days
    }
}
