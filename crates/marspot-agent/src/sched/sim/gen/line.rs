//! Trace lines, read and written: `unix\tkind\tk=v k=v…`, the format
//! the collector writes and the replay reads, so a generated world is
//! read the same way as a recorded one.

use std::fmt::Write as _;

/// One trace line, borrowed.
#[derive(Clone, Copy, Debug)]
pub struct Rec<'a> {
    pub at: i64,
    pub kind: &'a str,
    pub words: &'a str,
}

impl<'a> Rec<'a> {
    pub fn parse(line: &'a str) -> Option<Rec<'a>> {
        let mut f = line.splitn(3, '\t');
        let at = f.next()?.parse().ok()?;
        Some(Rec { at, kind: f.next()?, words: f.next().unwrap_or("").trim_end_matches('\n') })
    }

    pub fn get(&self, key: &str) -> Option<&'a str> {
        self.words.split(' ').filter_map(|w| w.split_once('=')).find(|(k, _)| *k == key).map(|(_, v)| v)
    }

    pub fn num(&self, key: &str) -> Option<f64> {
        self.get(key)?.parse().ok()
    }

    pub fn int(&self, key: &str) -> Option<i64> {
        self.get(key)?.parse().ok()
    }
}

/// Every line of `text` that parses, sorted by time (ties in order).
pub fn records(text: &str) -> Vec<Rec<'_>> {
    let mut v: Vec<Rec<'_>> = text.lines().filter_map(Rec::parse).collect();
    marspot_sort::by_key(&mut v, |r| r.at);
    v
}

/// A line being written.
pub struct Out {
    at: i64,
    text: String,
}

impl Out {
    pub fn new(at: i64, kind: &str) -> Out {
        Out { at, text: format!("{at}\t{kind}\t") }
    }

    pub fn kv(mut self, k: &str, v: impl std::fmt::Display) -> Out {
        if !self.text.ends_with('\t') {
            self.text.push(' ');
        }
        let _ = write!(self.text, "{k}={v}");
        self
    }

    pub fn done(mut self) -> (i64, String) {
        self.text.push('\n');
        (self.at, self.text)
    }
}
