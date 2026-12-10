//! The approval policy and sandbox a codex `--profile <name>` sets.
//!
//! codex layers `<CODEX_HOME>/<name>.config.toml` over its config, and
//! still reads the older `[profiles.<name>]` table of `config.toml`.
//! Which of the two wins when both name a key is not ours to tell, so
//! the stricter is taken.  The files are the user's and are read by
//! line: a key this cannot read as one of codex's words (a table, an
//! inline table, a permission profile) counts as the strictest value,
//! and so does a profile whose files cannot be read at all.  A key the
//! profile leaves out is not set by it.

use std::path::Path;

use super::{APPROVALS, SANDBOXES, rank};

/// What a profile sets, as ranks in [`APPROVALS`] and [`SANDBOXES`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Profile {
    pub approval: Option<usize>,
    pub sandbox: Option<usize>,
}

/// A profile whose settings are not known.
const UNREAD: Profile = Profile { approval: Some(0), sandbox: Some(0) };

/// A name codex could have made a file name of.
fn plain(name: &str) -> bool {
    !name.is_empty() && name.len() <= 64 && !name.starts_with('.') && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

/// Profile `name` of a codex that ran under `home` (None: not known).
pub(super) fn of(home: Option<&Path>, name: &str) -> Profile {
    let Some(home) = home.filter(|_| plain(name)) else { return UNREAD };
    let file = std::fs::read_to_string(home.join(format!("{name}.config.toml")));
    let config = std::fs::read_to_string(home.join("config.toml"));
    let missing = |r: &std::io::Result<String>| r.as_ref().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
    if (file.is_err() && !missing(&file)) || (config.is_err() && !missing(&config)) {
        return UNREAD;
    }
    let own = file.ok().and_then(|t| read(&t, &[]));
    let table = [format!("profiles.{name}"), format!("profiles.\"{name}\"")];
    let old = config.ok().and_then(|t| read(&t, &table));
    match (own, old) {
        (None, None) => UNREAD,
        (a, b) => {
            let (a, b) = (a.unwrap_or_default(), b.unwrap_or_default());
            Profile { approval: a.approval.into_iter().chain(b.approval).min(), sandbox: a.sandbox.into_iter().chain(b.sandbox).min() }
        }
    }
}

/// The rank of a value written `v`, the strictest unless it is one of
/// `list` quoted.
fn value(v: &str, list: &[&str]) -> usize {
    let v = v.trim();
    let quoted = v.chars().next().filter(|c| matches!(c, '"' | '\'')).and_then(|q| v[1..].split(q).next());
    quoted.map_or(0, |w| rank(list, w))
}

/// The keys of `text` in the tables named `at`, or at its top level
/// when `at` is empty.  None when there is no such table.
pub(super) fn read(text: &str, at: &[String]) -> Option<Profile> {
    let (mut inside, mut found) = (at.is_empty(), at.is_empty());
    let mut p = Profile::default();
    let key = |p: &mut Profile, k: &str, v: Option<&str>| match k {
        "approval_policy" => p.approval = Some(v.map_or(0, |v| value(v, &APPROVALS))),
        "sandbox_mode" => p.sandbox = Some(v.map_or(0, |v| value(v, &SANDBOXES))),
        // a permission profile, or a key or table under one of these
        k if k.starts_with("approval_policy.") => p.approval = Some(0),
        k if ["sandbox_mode.", "permissions", "default_permissions"].iter().any(|s| k.starts_with(s)) => p.sandbox = Some(0),
        _ => {}
    };
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            let h = line.trim_start_matches('[').trim_end_matches(']').trim();
            inside = at.iter().any(|a| h == a);
            found |= inside;
            let sub = if at.is_empty() { Some(h) } else { at.iter().find_map(|a| h.strip_prefix(a.as_str())?.strip_prefix('.')) };
            if let Some(sub) = sub {
                key(&mut p, &format!("{sub}."), None);
            }
            continue;
        }
        if let Some((k, v)) = line.split_once('=').filter(|_| inside) {
            key(&mut p, k.trim().trim_matches(['"', '\'']), Some(v));
        }
    }
    found.then_some(p)
}
