//! `projects[<dir>].hasTrustDialogAccepted` in the text of a
//! `.claude.json`, set to true with every other byte of the file left
//! as it was.  The file is claude's, rewritten by it at any time, and
//! holds far more than this one key; re-serialising it would reorder
//! nothing but still rewrite all of it.

use marspot_json::{Value, write_str};

const KEY: &str = "hasTrustDialogAccepted";

/// Whether `v`, a parsed `.claude.json`, has the dialog accepted for
/// exactly `dir`.
pub(super) fn accepted(v: &Value, dir: &str) -> bool {
    v.get("projects").and_then(|p| p.get(dir)).and_then(|e| e.get(KEY)).and_then(Value::bool) == Some(true)
}

/// Whether `v` has it accepted for `dir` or a directory above it,
/// which claude takes as covering `dir` too.
pub(super) fn covered(v: &Value, dir: &std::path::Path) -> bool {
    dir.ancestors().filter_map(|d| d.to_str()).any(|d| accepted(v, d))
}

/// `text` with the key set to true for `dir`; None when the text is
/// not shaped as claude writes it (no top-level object, or `projects`
/// or the directory's entry is not an object).
pub(super) fn with_accepted(text: &str, dir: &str) -> Option<String> {
    let b = text.as_bytes();
    let top = object_at(b, ws(b, 0))?;
    let Some(&(_, ps, _)) = top.find("projects") else {
        return Some(insert(text, &top, &format!("\"projects\":{{{}}}", entry(dir))));
    };
    let projects = object_at(b, ps)?;
    let Some(&(_, es, _)) = projects.find(dir) else {
        return Some(insert(text, &projects, &entry(dir)));
    };
    let e = object_at(b, es)?;
    match e.find(KEY) {
        Some(&(_, s, end)) => Some(format!("{}true{}", &text[..s], &text[end..])),
        None => Some(insert(text, &e, &format!("\"{KEY}\":true"))),
    }
}

fn entry(dir: &str) -> String {
    let mut s = String::new();
    write_str(&mut s, dir);
    s.push_str(&format!(":{{\"{KEY}\":true}}"));
    s
}

/// `member` as the first member of `obj`.
fn insert(text: &str, obj: &Obj, member: &str) -> String {
    let at = obj.open + 1;
    let sep = if obj.members.is_empty() { "" } else { "," };
    format!("{}{member}{sep}{}", &text[..at], &text[at..])
}

/// An object's opening brace and its members: key, value start, value end.
struct Obj {
    open: usize,
    members: Vec<(String, usize, usize)>,
}

impl Obj {
    fn find(&self, key: &str) -> Option<&(String, usize, usize)> {
        self.members.iter().find(|(k, _, _)| k == key)
    }
}

fn ws(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && matches!(b[i], b' ' | b'\t' | b'\n' | b'\r') {
        i += 1;
    }
    i
}

/// Past the string starting at `i`.
fn str_end(b: &[u8], i: usize) -> Option<usize> {
    if b.get(i) != Some(&b'"') {
        return None;
    }
    let mut j = i + 1;
    while j < b.len() {
        match b[j] {
            b'\\' => j += 2,
            b'"' => return Some(j + 1),
            _ => j += 1,
        }
    }
    None
}

/// Past the value starting at `i`.
fn value_end(b: &[u8], i: usize) -> Option<usize> {
    match *b.get(i)? {
        b'"' => str_end(b, i),
        b'{' | b'[' => {
            let (mut depth, mut j) = (0usize, i);
            while j < b.len() {
                match b[j] {
                    b'"' => {
                        j = str_end(b, j)?;
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(j + 1);
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
            None
        }
        _ => {
            let end = b[i..].iter().position(|c| matches!(c, b',' | b'}' | b']' | b' ' | b'\t' | b'\n' | b'\r'));
            Some(end.map_or(b.len(), |n| i + n))
        }
    }
}

fn object_at(b: &[u8], open: usize) -> Option<Obj> {
    if b.get(open) != Some(&b'{') {
        return None;
    }
    let mut obj = Obj { open, members: Vec::new() };
    let mut j = ws(b, open + 1);
    if b.get(j) == Some(&b'}') {
        return Some(obj);
    }
    loop {
        let key_end = str_end(b, j)?;
        let key = marspot_json::parse(std::str::from_utf8(&b[j..key_end]).ok()?).ok()?.str()?.to_string();
        j = ws(b, key_end);
        if b.get(j) != Some(&b':') {
            return None;
        }
        let vs = ws(b, j + 1);
        let ve = value_end(b, vs)?;
        obj.members.push((key, vs, ve));
        j = ws(b, ve);
        match b.get(j)? {
            b',' => j = ws(b, j + 1),
            b'}' => return Some(obj),
            _ => return None,
        }
    }
}

#[cfg(test)]
#[path = "trust_json_tests.rs"]
mod tests;
