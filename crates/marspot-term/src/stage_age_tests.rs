use super::*;
use crate::test_env::TempDir;

/// A file laid out like a binary's rodata: the bare needles first (the
/// reader's own literals), then the real markers.
fn binary(dir: &TempDir, name: &str, sha: &str, built: &str, shell: &str, core: &str) -> std::path::PathBuf {
    let p = dir.join(name);
    let mut body = b"MARSPOT_FP=MARSPOT_LAYER_VERS=\x00\xff".to_vec();
    body.extend(std::iter::repeat_n(0u8, 512));
    body.extend_from_slice(format!("MARSPOT_FP={sha}|{built}|END").as_bytes());
    body.extend_from_slice(format!("MARSPOT_LAYER_VERS=shell:{shell}|core:{core}|session:0.11.600|END").as_bytes());
    std::fs::write(&p, body).unwrap();
    p
}

/// The same, marked as the release updater's stage.
fn staged(dir: &TempDir, name: &str, sha: &str, built: &str, shell: &str, core: &str) -> std::path::PathBuf {
    let p = binary(dir, name, sha, built, shell, core);
    mark_updater_stage(&p, "v9.9.9").unwrap();
    p
}

#[test]
fn identity_reads_the_layer_number_and_build_time() {
    let dir = TempDir::new("stage-age");
    let p = binary(&dir, "b", "efb0b9c6", "2026-12-02T11:45:58Z", "0.7.900", "0.12.926");
    let id = identity_of(&p, "marspot-core").unwrap();
    assert_eq!(id.layer, Some(vec![0, 12, 926]));
    assert_eq!(id.built.as_deref(), Some("2026-12-02T11:45:58Z"));
    assert_eq!(id.sha.as_deref(), Some("efb0b9c6"));
    assert_eq!(identity_of(&p, "marspot-mail").unwrap().layer, None);
    assert_eq!(identity_of(&p, "marspot-peer").unwrap().layer, Some(vec![0, 7, 900]));
    let local = binary(&dir, "local", "efb0b9c6", "2026-12-02T20:45:58", "0.7.900", "0.12.926");
    assert_eq!(identity_of(&local, "marspot-core").unwrap().built.as_deref(), Some("2026-12-02T20:45:58"));
}

/// The release a stale updater staged: same shell build number as the
/// installed develop build, built nine hours earlier.  It is discarded,
/// and its mark with it.
#[test]
fn an_older_updater_stage_is_discarded() {
    let dir = TempDir::new("stage-age");
    let current = binary(&dir, "current", "efb0b9c6", "2026-12-02T11:45:58Z", "0.7.900", "0.12.926");
    let pending = staged(&dir, "pending", "b3386d60", "2026-12-02T02:29:48Z", "0.7.900", "0.12.920");
    assert!(refuse_older_pending(&pending, &current, "marspot-shell"));
    assert!(!pending.exists(), "the stale stage is gone");
    assert!(!origin_path(&pending).exists(), "its mark is gone");
    assert!(current.exists());
}

/// An install stages a build the owner chose; older or not, it is
/// applied as given.
#[test]
fn an_older_stage_without_the_updater_mark_is_applied() {
    let dir = TempDir::new("stage-age");
    let current = binary(&dir, "current", "efb0b9c6", "2026-12-02T11:45:58Z", "0.7.900", "0.12.926");
    let pending = binary(&dir, "pending", "b3386d60", "2026-12-02T02:29:48Z", "0.7.899", "0.12.920");
    assert!(!refuse_older_pending(&pending, &current, "marspot-shell"));
    assert!(pending.exists());
    assert!(admit(&pending, &current, "marspot-shell").is_ok());
}

#[test]
fn a_lower_build_number_is_older_whatever_its_build_time() {
    let dir = TempDir::new("stage-age");
    let current = binary(&dir, "current", "aaaa0001", "2026-12-01T00:00:00Z", "0.7.900", "0.12.926");
    let pending = staged(&dir, "pending", "aaaa0002", "2026-12-03T00:00:00Z", "0.7.899", "0.12.926");
    assert!(refuse_older_pending(&pending, &current, "marspot-shell"));
}

#[test]
fn a_newer_or_the_same_build_is_kept() {
    let dir = TempDir::new("stage-age");
    let current = binary(&dir, "current", "aaaa0001", "2026-12-02T10:00:00Z", "0.7.900", "0.12.926");
    // a dirty rebuild: same build number, later build time
    let later = staged(&dir, "later", "aaaa0001-dirty", "2026-12-02T10:05:00Z", "0.7.900", "0.12.926");
    assert!(!refuse_older_pending(&later, &current, "marspot-shell"));
    assert!(later.exists());
    // a higher build number built earlier
    let higher = staged(&dir, "higher", "aaaa0002", "2026-12-01T10:00:00Z", "0.7.901", "0.12.926");
    assert!(!refuse_older_pending(&higher, &current, "marspot-shell"));
    // the very same build
    let same = staged(&dir, "same", "aaaa0001", "2026-12-02T10:00:00Z", "0.7.900", "0.12.926");
    assert!(!refuse_older_pending(&same, &current, "marspot-shell"));
    // promoting one consumes its mark
    assert!(admit(&same, &current, "marspot-shell").is_ok());
    assert!(!origin_path(&same).exists());
}

/// A build time without the UTC `Z` is local time of whichever machine
/// built it, and does not order against another: the age is unknown.
#[test]
fn only_two_utc_build_times_are_compared() {
    let dir = TempDir::new("stage-age");
    let utc = binary(&dir, "utc", "aaaa0001", "2026-12-02T10:00:00Z", "0.7.900", "0.12.926");
    let local = binary(&dir, "local", "aaaa0001", "2026-12-02T19:00:00", "0.7.900", "0.12.926");
    let old_local = staged(&dir, "old-local", "aaaa0000", "2026-12-01T00:00:00", "0.7.900", "0.12.926");
    assert!(!refuse_older_pending(&old_local, &utc, "marspot-shell"), "local against UTC");
    assert!(!refuse_older_pending(&old_local, &local, "marspot-shell"), "local against local");
    let old_utc = staged(&dir, "old-utc", "aaaa0000", "2026-12-01T00:00:00Z", "0.7.900", "0.12.926");
    assert!(!refuse_older_pending(&old_utc, &local, "marspot-shell"), "UTC against local");
    assert!(refuse_older_pending(&old_utc, &utc, "marspot-shell"), "UTC against UTC");
}

/// A stage whose age cannot be read is left to the start probe.
#[test]
fn an_unreadable_age_is_not_refused() {
    let dir = TempDir::new("stage-age");
    let current = binary(&dir, "current", "aaaa0001", "2026-12-02T10:00:00Z", "0.7.900", "0.12.926");
    let script = dir.join("script");
    std::fs::write(&script, "#!/bin/bash\nexit 1\n").unwrap();
    mark_updater_stage(&script, "v9.9.9").unwrap();
    assert!(!refuse_older_pending(&script, &current, "marspot-core"));
    assert!(script.exists());
    let nothing_installed = dir.join("absent");
    mark_updater_stage(&current, "v9.9.9").unwrap();
    assert!(!refuse_older_pending(&current, &nothing_installed, "marspot-core"));
}

/// Every promote path goes through `BinaryTree::promote_pending` or
/// `updater::promote_pending_session`: an older updater stage is
/// refused there and `current/` keeps what it had, while an unmarked
/// one (an install's) is promoted.
#[test]
fn promotes_refuse_an_older_updater_stage_only() {
    let sandbox = crate::test_env::sandbox_state_dir();
    let root = crate::paths::binaries_root();
    assert!(root.starts_with(sandbox.path()), "the tree is the sandbox's");
    std::fs::create_dir_all(root.join("current")).unwrap();
    std::fs::create_dir_all(root.join("pending")).unwrap();
    let dir = TempDir::new("stage-age");
    let newer = binary(&dir, "newer", "efb0b9c6", "2026-12-02T11:45:58Z", "0.7.900", "0.12.926");
    let older = binary(&dir, "older", "b3386d60", "2026-12-02T02:29:48Z", "0.7.900", "0.12.926");
    for bin in ["marspot-core", "marspot-session"] {
        std::fs::copy(&newer, root.join("current").join(bin)).unwrap();
        std::fs::copy(&older, root.join("pending").join(bin)).unwrap();
        mark_updater_stage(&root.join("pending").join(bin), "v0.23.0").unwrap();
    }
    let core = crate::binary_tree::BinaryTree::for_core().unwrap();
    assert!(core.promote_pending().is_err());
    assert!(!core.has_pending());
    assert_eq!(identity_of(&core.current(), "marspot-core").unwrap().sha.as_deref(), Some("efb0b9c6"));
    assert!(!root.join("prev/marspot-core").exists(), "current/ was not moved aside");
    assert!(!crate::updater::promote_pending_session().unwrap());
    assert!(!root.join("pending/marspot-session").exists());

    // the same older build staged by an install is the owner's choice
    std::fs::copy(&older, root.join("pending/marspot-core")).unwrap();
    core.promote_pending().unwrap();
    assert_eq!(identity_of(&core.current(), "marspot-core").unwrap().sha.as_deref(), Some("b3386d60"));
    std::fs::copy(&older, root.join("pending/marspot-session")).unwrap();
    assert!(crate::updater::promote_pending_session().unwrap());
    let names: Vec<_> = std::fs::read_dir(root.join("pending")).unwrap().flatten().map(|e| e.file_name()).collect();
    assert!(names.is_empty(), "pending/ holds {names:?}");
}

#[test]
fn mail_is_judged_by_build_time() {
    let dir = TempDir::new("stage-age");
    let current = binary(&dir, "current", "aaaa0001", "2026-12-02T10:00:00Z", "0.7.900", "0.12.926");
    let pending = staged(&dir, "pending", "aaaa0000", "2026-12-01T10:00:00Z", "0.7.999", "0.12.999");
    assert!(refuse_older_pending(&pending, &current, "marspot-mail"));
}
