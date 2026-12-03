//! What the installed marspot-peer can do, told by its build.
//!
//! A silent update replaces the shell and the message process, not the
//! marspot-peer in the app bundle, so the agents' hooks can run one of an
//! earlier release.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::SystemTime;

/// The shell number of 0.23.0, the last release whose hooks say nothing
/// of their session's turns.
const LAST_SILENT: [u64; 3] = [0, 7, 1187];

/// Whether the hooks of the installed marspot-peer report no turns;
/// true as well with none installed, when there are no hooks.
pub(super) fn silent_hooks() -> bool {
    type Seen = (PathBuf, Option<SystemTime>, bool);
    static SEEN: Mutex<Option<Seen>> = Mutex::new(None);
    let Some(bin) = super::inbox::peer_bin() else { return true };
    let at = std::fs::metadata(&bin).and_then(|m| m.modified()).ok();
    let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
    match &*seen {
        Some((b, t, silent)) if *b == bin && *t == at => *silent,
        _ => {
            let silent = is_silent(&bin);
            *seen = Some((bin, at, silent));
            silent
        }
    }
}

/// A build whose number cannot be read is taken for an old one: a
/// message called over too early is better than one read twice.
fn is_silent(bin: &Path) -> bool {
    let built_with = marspot_term::stage_age::identity_of(bin, "marspot-shell").and_then(|i| i.layer);
    built_with.is_none_or(|v| v.as_slice() <= LAST_SILENT.as_slice())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_up_to_0_23_0_and_an_unreadable_one_are_silent_and_a_later_one_is_not() {
        let f = std::env::temp_dir().join(format!("peer-age-{}", marspot_peer::rand::hex(6)));
        for (shell, silent) in [("0.7.1187", true), ("0.6.900", true), ("0.7.1188", false), ("0.8.1", false), ("unknown", true)] {
            std::fs::write(&f, format!("\0MARSPOT_LAYER_VERS=shell:{shell}|core:0.12.900|session:0.11.525|END\0")).unwrap();
            assert_eq!(is_silent(&f), silent, "{shell}");
        }
        std::fs::write(&f, "a test's stand-in").unwrap();
        assert!(is_silent(&f), "no number in it");
        std::fs::remove_file(&f).unwrap();
        assert!(is_silent(&f), "no file");
    }
}
