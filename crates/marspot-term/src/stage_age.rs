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
//!
//! Only a stage the release updater made is judged: it says so in a
//! sidecar beside it (`pending/<bin>.origin`).  Anything else in
//! `pending/` was put there by the owner (an install of a build they
//! chose, older or not), and it is applied as given.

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
        // marspot-peer carries the shell's build number it was built with
        "marspot-shell" | "marspot-peer" => Some("shell"),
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

/// `YYYY-MM-DDTHH:MM:SS`, with a trailing `Z` when the build wrote it
/// in UTC.  Builds before that wrote local time without one.
fn timestamp(s: &str) -> bool {
    let t = s.strip_suffix('Z').unwrap_or(s);
    t.len() == 19 && t.as_bytes()[4] == b'-' && t.as_bytes()[10] == b'T' && t[..4].bytes().all(|b| b.is_ascii_digit())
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
    // local times from two machines (or two time zones) do not order,
    // so only two UTC stamps are compared
    matches!((&staged.built, &running.built), (Some(a), Some(b)) if a.ends_with('Z') && b.ends_with('Z') && a < b)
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

/// The sidecar that marks `pending` as the release updater's stage.
fn origin_path(pending: &Path) -> std::path::PathBuf {
    let mut p = pending.as_os_str().to_owned();
    p.push(".origin");
    p.into()
}

/// Mark `pending` as staged by the release updater from `tag`.  Written
/// before the binary itself, so a promote never sees the binary unmarked.
pub fn mark_updater_stage(pending: &Path, tag: &str) -> std::io::Result<()> {
    std::fs::write(origin_path(pending), format!("updater {tag}\n"))
}

/// Drop the mark of a stage that left `pending/` (promoted, quarantined
/// or never written).
pub fn forget_origin(pending: &Path) {
    let _ = std::fs::remove_file(origin_path(pending));
}

/// The promote's check: refuse an older updater stage (deleting it),
/// otherwise consume the mark of the stage about to be promoted.
pub fn admit(pending: &Path, current: &Path, bin: &str) -> std::io::Result<()> {
    if refuse_older_pending(pending, current, bin) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "the release updater staged a build older than current/; discarded",
        ));
    }
    forget_origin(pending);
    Ok(())
}

/// Delete `pending` when the release updater staged it and it is an
/// older build of `bin` than `current`, and log it.  Returns whether it
/// was refused.
pub fn refuse_older_pending(pending: &Path, current: &Path, bin: &str) -> bool {
    if !pending.exists() {
        return false;
    }
    let Ok(origin) = std::fs::read_to_string(origin_path(pending)) else {
        return false;
    };
    let (Some(staged), Some(running)) = (identity_of(pending, bin), identity_of(current, bin)) else {
        return false;
    };
    if !older(&staged, &running) {
        return false;
    }
    let removed = std::fs::remove_file(pending);
    forget_origin(pending);
    crate::lx_event!(
        "UPDATE_PENDING_REFUSED",
        "a staged binary older than the installed one was discarded, not promoted",
        bin = bin,
        origin = origin.trim(),
        staged = describe(&staged).as_str(),
        installed = describe(&running).as_str(),
        removed = removed.is_ok()
    );
    true
}

#[cfg(test)]
#[path = "stage_age_tests.rs"]
mod tests;
