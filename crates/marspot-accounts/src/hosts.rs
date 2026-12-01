//! The highest permission class each host may run its sessions at:
//! `hosts.toml` in the accounts directory.
//!
//! Written by the host's side, only read here.  One line per host:
//!
//! ```text
//! # comments and blank lines are skipped
//! [hosts]
//! my-host = "bypass"
//! other-host = "prompting"
//! ```
//!
//! Invariants, checked on every read: a name is `[a-z0-9-]{1,32}`, a
//! value is `"bypass"` or `"prompting"`, and lines outside `[hosts]` (or
//! before any table, which counts as `[hosts]`) are not caps.  A line
//! that breaks one is as if it were not written.  A host named twice
//! gets the lower of its classes.  A host with no line, a missing file
//! or one over `MAX_BYTES` is `Prompting`: marspot sets no cap for
//! anyone.  This guards against mistakes, not against a liar: the host,
//! its agents and this file share one system account.

use crate::Dir;

/// The two classes a session can run at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Class {
    /// Every tool call asks first.
    Prompting,
    /// Tool calls run without asking.
    Bypass,
}

const MAX_BYTES: u64 = 64 * 1024;

/// Whether `name` has the shape of a host name.
pub fn name_ok(name: &str) -> bool {
    (1..=32).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// The caps `text` sets, in the order first named.
pub fn parse(text: &str) -> Vec<(String, Class)> {
    let mut out: Vec<(String, Class)> = Vec::new();
    let mut in_hosts = true;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            in_hosts = line == "[hosts]";
            continue;
        }
        let Some((name, class)) = in_hosts.then(|| cap_line(line)).flatten() else { continue };
        match out.iter_mut().find(|(n, _)| *n == name) {
            Some((_, c)) => *c = (*c).min(class),
            None => out.push((name, class)),
        }
    }
    out
}

/// `name = "class"`, with an optional trailing comment.
fn cap_line(line: &str) -> Option<(String, Class)> {
    let (name, value) = line.split_once('=')?;
    let name = name.trim();
    let value = value.trim();
    let value = match value.find('#') {
        Some(i) => value[..i].trim_end(),
        None => value,
    };
    let class = match value {
        "\"bypass\"" => Class::Bypass,
        "\"prompting\"" => Class::Prompting,
        _ => return None,
    };
    name_ok(name).then(|| (name.to_string(), class))
}

/// The cap of `host` as `dir`'s `hosts.toml` sets it.
pub fn cap_for(dir: &Dir, host: &str) -> Class {
    let path = dir.hosts();
    let fits = std::fs::metadata(&path).is_ok_and(|m| m.len() <= MAX_BYTES);
    let text = if fits { std::fs::read_to_string(&path).unwrap_or_default() } else { String::new() };
    parse(&text).into_iter().find(|(n, _)| n == host).map_or(Class::Prompting, |(_, c)| c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_written_cap_is_read_and_a_missing_one_is_prompting() {
        let caps = parse("[hosts]\nalpha = \"bypass\"\nbeta = \"prompting\" # why\n");
        assert_eq!(caps, vec![("alpha".into(), Class::Bypass), ("beta".into(), Class::Prompting)]);
        assert!(parse("").is_empty());
    }

    #[test]
    fn a_line_that_breaks_an_invariant_is_not_written() {
        let text = "Alpha = \"bypass\"\nbad name = \"bypass\"\nx = bypass\ny = \"Bypass\"\nz = \"root\"\n\
                    toolongtoolongtoolongtoolongtoolong = \"bypass\"\n= \"bypass\"\nno equals\n\
                    [other]\nhidden = \"bypass\"\n[hosts]\nok = \"bypass\"\n";
        assert_eq!(parse(text), vec![("ok".into(), Class::Bypass)]);
    }

    #[test]
    fn a_host_named_twice_gets_the_lower_class() {
        assert_eq!(parse("a = \"bypass\"\na = \"prompting\"\na = \"bypass\"\n"), vec![("a".into(), Class::Prompting)]);
    }

    #[test]
    fn hostile_input_never_panics() {
        for t in ["\u{0}=\"bypass\"", "=\n=\n", "[", "[hosts", "a=\"", "é = \"bypass\"", "a = \"bypass\" \"x\""] {
            let _ = parse(t);
        }
        let big = "a = \"bypass\"\n".repeat(10_000);
        assert_eq!(parse(&big).len(), 1);
    }

    #[test]
    fn the_file_decides_and_a_large_one_counts_as_unwritten() {
        let d = Dir::at(std::env::temp_dir().join(format!("marspot-accounts-hosts-{}", std::process::id())));
        d.create().unwrap();
        assert_eq!(cap_for(&d, "alpha"), Class::Prompting);
        std::fs::write(d.hosts(), "alpha = \"bypass\"\n").unwrap();
        assert_eq!(cap_for(&d, "alpha"), Class::Bypass);
        assert_eq!(cap_for(&d, "beta"), Class::Prompting);
        let mut big = "alpha = \"bypass\"\n".to_string();
        big.push_str(&"#".repeat(MAX_BYTES as usize));
        std::fs::write(d.hosts(), big).unwrap();
        assert_eq!(cap_for(&d, "alpha"), Class::Prompting);
        let _ = std::fs::remove_dir_all(d.root());
    }
}
