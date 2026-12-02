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

#[test]
fn identity_reads_the_layer_number_and_build_time() {
    let dir = TempDir::new("stage-age");
    let p = binary(&dir, "b", "efb0b9c6", "2026-12-02T20:45:58", "0.7.900", "0.12.926");
    let id = identity_of(&p, "marspot-core").unwrap();
    assert_eq!(id.layer, Some(vec![0, 12, 926]));
    assert_eq!(id.built.as_deref(), Some("2026-12-02T20:45:58"));
    assert_eq!(id.sha.as_deref(), Some("efb0b9c6"));
    assert_eq!(identity_of(&p, "marspot-mail").unwrap().layer, None);
}

/// The release a stale updater staged: same shell build number as the
/// installed develop build, built nine hours earlier.  It is discarded.
#[test]
fn an_older_staged_build_is_discarded() {
    let dir = TempDir::new("stage-age");
    let current = binary(&dir, "current", "efb0b9c6", "2026-12-02T20:45:58", "0.7.900", "0.12.926");
    let pending = binary(&dir, "pending", "b3386d60", "2026-12-02T11:29:48", "0.7.900", "0.12.920");
    assert!(refuse_older_pending(&pending, &current, "marspot-shell"));
    assert!(!pending.exists(), "the stale stage is gone");
    assert!(current.exists());
}

#[test]
fn a_lower_build_number_is_older_whatever_its_build_time() {
    let dir = TempDir::new("stage-age");
    let current = binary(&dir, "current", "aaaa0001", "2026-12-01T00:00:00", "0.7.900", "0.12.926");
    let pending = binary(&dir, "pending", "aaaa0002", "2026-12-03T00:00:00", "0.7.899", "0.12.926");
    assert!(refuse_older_pending(&pending, &current, "marspot-shell"));
}

#[test]
fn a_newer_or_the_same_build_is_kept() {
    let dir = TempDir::new("stage-age");
    let current = binary(&dir, "current", "aaaa0001", "2026-12-02T10:00:00", "0.7.900", "0.12.926");
    // a dirty rebuild: same build number, later build time
    let later = binary(&dir, "later", "aaaa0001-dirty", "2026-12-02T10:05:00", "0.7.900", "0.12.926");
    assert!(!refuse_older_pending(&later, &current, "marspot-shell"));
    assert!(later.exists());
    // a higher build number built earlier (another machine's clock)
    let higher = binary(&dir, "higher", "aaaa0002", "2026-12-01T10:00:00", "0.7.901", "0.12.926");
    assert!(!refuse_older_pending(&higher, &current, "marspot-shell"));
    // the very same build
    let same = binary(&dir, "same", "aaaa0001", "2026-12-02T10:00:00", "0.7.900", "0.12.926");
    assert!(!refuse_older_pending(&same, &current, "marspot-shell"));
}

/// A stage whose age cannot be read is left to the start probe.
#[test]
fn an_unreadable_age_is_not_refused() {
    let dir = TempDir::new("stage-age");
    let current = binary(&dir, "current", "aaaa0001", "2026-12-02T10:00:00", "0.7.900", "0.12.926");
    let script = dir.join("script");
    std::fs::write(&script, "#!/bin/bash\nexit 1\n").unwrap();
    assert!(!refuse_older_pending(&script, &current, "marspot-core"));
    assert!(script.exists());
    let nothing_installed = dir.join("absent");
    assert!(!refuse_older_pending(&current, &nothing_installed, "marspot-core"));
}

/// Every promote path goes through `BinaryTree::promote_pending` or
/// `updater::promote_pending_session`: an older stage is refused there,
/// and `current/` keeps what it had.
#[test]
fn promotes_refuse_an_older_stage() {
    let sandbox = crate::test_env::sandbox_state_dir();
    let root = crate::paths::binaries_root();
    assert!(root.starts_with(sandbox.path()), "the tree is the sandbox's");
    std::fs::create_dir_all(root.join("current")).unwrap();
    std::fs::create_dir_all(root.join("pending")).unwrap();
    let dir = TempDir::new("stage-age");
    for bin in ["marspot-core", "marspot-session"] {
        let newer = binary(&dir, "newer", "efb0b9c6", "2026-12-02T20:45:58", "0.7.900", "0.12.926");
        let older = binary(&dir, "older", "b3386d60", "2026-12-02T11:29:48", "0.7.900", "0.12.926");
        std::fs::copy(&newer, root.join("current").join(bin)).unwrap();
        std::fs::copy(&older, root.join("pending").join(bin)).unwrap();
    }
    let core = crate::binary_tree::BinaryTree::for_core().unwrap();
    assert!(core.promote_pending().is_err());
    assert!(!core.has_pending());
    assert_eq!(identity_of(&core.current(), "marspot-core").unwrap().sha.as_deref(), Some("efb0b9c6"));
    assert!(!root.join("prev/marspot-core").exists(), "current/ was not moved aside");
    assert!(!crate::updater::promote_pending_session().unwrap());
    assert!(!root.join("pending/marspot-session").exists());
}

#[test]
fn mail_is_judged_by_build_time() {
    let dir = TempDir::new("stage-age");
    let current = binary(&dir, "current", "aaaa0001", "2026-12-02T10:00:00", "0.7.900", "0.12.926");
    let pending = binary(&dir, "pending", "aaaa0000", "2026-12-01T10:00:00", "0.7.999", "0.12.999");
    assert!(refuse_older_pending(&pending, &current, "marspot-mail"));
}
