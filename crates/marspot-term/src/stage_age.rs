//! Whether a staged binary is older than the one it would replace.
//!
//! Every start of the app promotes whatever sits in `binaries/pending/`.
//! When that is an older build than `binaries/current/` holds, the
//! promote moves the app backwards with nobody asking: an updater that
//! judged a release "newer" against an old running image staged it, and
//! the next start took it.  So a staged binary is refused when it is
//! known to be older: its layer build number (`MARSPOT_LAYER_VERS`) is
//! lower, or equal with an earlier build time (`MARSPOT_FP`).  The same
//! build again is not refused (re-staging it is harmless), nor is a
//! binary whose age cannot be read (the start probe judges those).

use std::cmp::Ordering;
use std::path::Path;

/// What a binary says about its age.
#[derive(Debug, Default, PartialEq)]
pub struct Identity {
    /// The layer build number, e.g. `[0, 7, 863]`.
    pub layer: Option<Vec<u64>>,
    /// The build time, `YYYY-MM-DDTHH:MM:SS`.
    pub built: Option<String>,
    /// The commit the binary names, for the log.
    pub sha: Option<String>,
}

/// The layer a binary belongs to, for its build number.
fn layer_of(bin: &str) -> Option<&'static str> {
    match bin {
        "marspot-shell" => Some("shell"),
        "marspot-core" => Some("core"),
        "marspot-session" => Some("session"),
        _ => None,
    }
}

/// The first `<needle><body>|END` whose body `ok` accepts.  The needle
/// itself sits in the rodata of every binary that holds this reader, so
/// a bare one is passed over.
pub(crate) fn marker<'a>(buf: &'a [u8], needle: &[u8], ok: impl Fn(&str) -> bool) -> Option<&'a str> {
    let mut from = 0;
    while let Some(at) = buf[from..].windows(needle.len()).position(|w| w == needle) {
        let start = from + at + needle.len();
        let tail = &buf[start..buf.len().min(start + 256)];
        let body = tail
            .windows(4)
            .position(|w| w == b"|END")
            .and_then(|end| std::str::from_utf8(&tail[..end]).ok())
            .filter(|s| ok(s));
        if body.is_some() {
            return body;
        }
        from = start;
    }
    None
}

fn dotted(s: &str) -> Option<Vec<u64>> {
    s.split('.').map(|p| p.parse().ok()).collect()
}

fn timestamp(s: &str) -> bool {
    s.len() == 19 && s.as_bytes()[4] == b'-' && s.as_bytes()[10] == b'T' && s[..4].bytes().all(|b| b.is_ascii_digit())
}

/// Read the age of the binary at `path`, built as `bin`.
pub fn identity_of(path: &Path, bin: &str) -> Option<Identity> {
    let buf = std::fs::read(path).ok()?;
    let fp = marker(&buf, b"MARSPOT_FP=", |s| {
        s.split_once('|').is_some_and(|(sha, ts)| !sha.is_empty() && timestamp(ts))
    });
    let layer = layer_of(bin).and_then(|layer| {
        let key = format!("{layer}:");
        let vers = marker(&buf, b"MARSPOT_LAYER_VERS=", |s| s.starts_with("shell:"))?;
        vers.split('|').find_map(|kv| kv.strip_prefix(key.as_str())).and_then(dotted)
    });
    let (sha, built) = fp
        .and_then(|s| s.split_once('|'))
        .map(|(sha, ts)| (Some(sha.to_string()), Some(ts.to_string())))
        .unwrap_or_default();
    Some(Identity { layer, built, sha })
}

/// Whether `staged` is known to be an older build than `running`.
pub fn older(staged: &Identity, running: &Identity) -> bool {
    if let (Some(a), Some(b)) = (&staged.layer, &running.layer) {
        match a.cmp(b) {
            Ordering::Less => return true,
            Ordering::Greater => return false,
            Ordering::Equal => {}
        }
    }
    matches!((&staged.built, &running.built), (Some(a), Some(b)) if a < b)
}

fn describe(id: &Identity) -> String {
    let layer = id
        .layer
        .as_ref()
        .map(|v| v.iter().map(u64::to_string).collect::<Vec<_>>().join("."))
        .unwrap_or_else(|| "-".into());
    format!(
        "{} build {layer} built {}",
        id.sha.as_deref().unwrap_or("-"),
        id.built.as_deref().unwrap_or("-")
    )
}

/// Delete `pending` when it is an older build of `bin` than `current`,
/// and log it.  Returns whether it was refused.
pub fn refuse_older_pending(pending: &Path, current: &Path, bin: &str) -> bool {
    if !pending.exists() {
        return false;
    }
    let (Some(staged), Some(running)) = (identity_of(pending, bin), identity_of(current, bin)) else {
        return false;
    };
    if !older(&staged, &running) {
        return false;
    }
    let removed = std::fs::remove_file(pending);
    crate::lx_event!(
        "UPDATE_PENDING_REFUSED",
        "a staged binary older than the installed one was discarded, not promoted",
        bin = bin,
        staged = describe(&staged).as_str(),
        installed = describe(&running).as_str(),
        removed = removed.is_ok()
    );
    true
}

#[cfg(test)]
#[path = "stage_age_tests.rs"]
mod tests;
