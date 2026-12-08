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

/// Whether the hooks of some installed marspot-peer report no turns;
/// true as well with none installed, when there are no hooks.  Every
/// copy counts, not only the one new configs name: a session started
/// before an update re-pointed its hooks keeps running the copy it was
/// given (the app bundle's, say) until it restarts.
pub(super) fn silent_hooks() -> bool {
    type Seen = Vec<(PathBuf, Option<SystemTime>)>;
    static SEEN: Mutex<Option<(Seen, bool)>> = Mutex::new(None);
    let bins = super::inbox::peer_bins();
    if bins.is_empty() {
        return true;
    }
    let now: Seen = bins.into_iter().map(|b| {
        let at = std::fs::metadata(&b).and_then(|m| m.modified()).ok();
        (b, at)
    }).collect();
    let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
    match &*seen {
        Some((s, silent)) if *s == now => *silent,
        _ => {
            let silent = now.iter().any(|(b, _)| is_silent(b));
            *seen = Some((now, silent));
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

    /// After an update from 0.23.0 the tree holds the release's peer and
    /// the bundle still the disk image's: sessions started before the
    /// update run the bundle's hooks, so the hooks stay silent.
    #[test]
    fn an_old_copy_beside_a_new_one_keeps_the_hooks_silent() {
        let mut sb = marspot_term::test_env::sandbox_state_dir();
        let (bundle, home) = (marspot_term::test_env::TempDir::new("bundle"), marspot_term::test_env::TempDir::new("home"));
        sb.env.set("MARSPOT_BUNDLE_DIR", bundle.path()).set("HOME", home.path()).set("PATH", "/usr/bin:/bin").remove("MARSPOT_PEER_BIN");
        let vers = |shell: &str| format!("\0MARSPOT_LAYER_VERS=shell:{shell}|core:0.12.900|session:0.11.525|END\0");
        let current = sb.path().join("binaries/current");
        std::fs::create_dir_all(&current).unwrap();
        std::fs::write(current.join("marspot-peer"), vers("0.7.1429")).unwrap();
        std::fs::write(bundle.join("marspot-peer"), vers("0.7.1187")).unwrap();
        assert!(silent_hooks(), "the bundle's old copy");
        std::fs::remove_file(bundle.join("marspot-peer")).unwrap();
        assert!(!silent_hooks(), "only the release's copy");
    }
}
