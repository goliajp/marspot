//! What an update by an earlier updater left out, fetched from the
//! release of the running version (`place::left_out`).

use super::stage_tests::{ASSET, Release, tarball};
use super::verify::testkey::sign;
use super::*;

/// Sign `body` with the trusted key and serve it as the asset.
fn serve_signed(r: &Release, body: Vec<u8>) {
    let file = r.sandbox.path().join("keys/served.tar.gz");
    std::fs::write(&file, &body).unwrap();
    let sig = r.sandbox.path().join("keys/served.sig");
    sign(&r.sec, &file, &sig);
    r.server.put(ASSET, body);
    r.server.put(&format!("{ASSET}.sig"), std::fs::read(&sig).unwrap());
}

/// The tree an updater that knew three binaries left: no marspot-mail,
/// no marspot-remote, no marspot-peer.
fn updated_by_three(r: &Release, version: &str) -> PathBuf {
    let current = r.sandbox.path().join("binaries/current");
    std::fs::create_dir_all(&current).unwrap();
    std::fs::write(current.join("marspot-shell"), format!("MARSPOT_PRODUCT={version}|END")).unwrap();
    for b in ["marspot-core", "marspot-session"] {
        std::fs::write(current.join(b), b"from the update").unwrap();
    }
    current
}

/// What the update left out comes from the running version's own
/// release, under the same signature check, straight into `current/`;
/// nothing that is there is touched, and once all is there the release
/// is not fetched again.
#[test]
fn what_the_update_left_out_comes_from_the_same_release() {
    let r = Release::new("v0.24.0");
    assert_eq!(check_and_stage("0.24.0"), Ok(false), "no update installed anything: the app runs from its bundle");
    let current = updated_by_three(&r, "0.24.0");

    r.server.put(&format!("{ASSET}.sig"), b"not a signature".to_vec());
    assert!(check_and_stage("0.24.0").unwrap_err().contains("signature verification failed"));
    r.assert_nothing_staged("bad signature");
    assert!(!current.join("marspot-mail").exists() && !current.join("marspot-remote").exists());

    r.offer("v0.24.0", r.tarball.clone(), true);
    assert_eq!(check_and_stage("0.24.0"), Ok(true));
    r.assert_nothing_staged("placed, not staged: nothing is to be swapped");
    for b in ["marspot-mail", "marspot-remote", "marspot-peer"] {
        use std::os::unix::fs::PermissionsExt;
        let p = current.join(b);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), format!("#!/bin/sh\n# {b}\n"));
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o755);
    }
    for b in ["marspot-core", "marspot-session"] {
        assert_eq!(std::fs::read(current.join(b)).unwrap(), b"from the update");
    }
    let asked = r.server.times_asked(ASSET);
    assert_eq!(check_and_stage("0.24.0"), Ok(false), "nothing is missing");
    assert_eq!(r.server.times_asked(ASSET), asked);
}

/// One of them is there (an install put it there): it stays as it is and
/// the other one comes.
#[test]
fn only_the_missing_one_is_placed() {
    let r = Release::new("v0.24.0");
    let current = updated_by_three(&r, "0.24.0");
    std::fs::write(current.join("marspot-mail"), b"an install's own").unwrap();
    assert_eq!(check_and_stage("0.24.0"), Ok(true));
    assert_eq!(std::fs::read(current.join("marspot-mail")).unwrap(), b"an install's own");
    assert!(current.join("marspot-remote").exists());
}

/// A file that appears between the look and the placing is kept.
#[test]
fn placing_never_replaces_a_file() {
    let r = Release::new("v0.24.0");
    let current = updated_by_three(&r, "0.24.0");
    let part = r.sandbox.path().join("marspot-mail.part");
    std::fs::write(&part, b"unpacked").unwrap();
    std::fs::write(current.join("marspot-mail"), b"an install's own").unwrap();
    assert_eq!(place_new(&part, &current.join("marspot-mail")), Ok(false));
    assert_eq!(std::fs::read(current.join("marspot-mail")).unwrap(), b"an install's own");
    assert!(!part.exists());
}

/// The archive cannot be unpacked just now: an error, and not a release
/// that has nothing, so the next poll tries it again.
#[test]
fn a_failure_to_unpack_is_tried_again() {
    let r = Release::new("v0.24.9");
    let current = updated_by_three(&r, "0.24.9");
    let blocked = r.sandbox.path().join("download/marspot.tar.d");
    std::fs::create_dir_all(blocked.parent().unwrap()).unwrap();
    std::fs::write(&blocked, b"in the way").unwrap();
    assert!(check_and_stage("0.24.9").unwrap_err().contains("mkdir extract"));
    assert!(!r.sandbox.path().join("download/marspot.tar.gz").exists());
    std::fs::remove_file(&blocked).unwrap();
    assert_eq!(check_and_stage("0.24.9"), Ok(true));
    assert!(current.join("marspot-mail").exists() && current.join("marspot-remote").exists());
}

/// An older release is no source for this version's missing binaries, a
/// newer one is the ordinary update, and a bundle that has them serves.
#[test]
fn left_out_binaries_come_from_this_versions_release_only() {
    let mut r = Release::new("v0.24.0");
    let current = updated_by_three(&r, "0.24.1");
    assert_eq!(check_and_stage("0.24.1"), Ok(false), "an older release");
    assert_eq!(r.server.times_asked(ASSET), 0);

    r.offer("v0.24.2", r.tarball.clone(), true);
    assert_eq!(check_and_stage("0.24.1"), Ok(true), "a newer release");
    assert_eq!(r.pending().len(), 2 * STAGED_BINARIES.len(), "staged whole");
    assert!(!current.join("marspot-mail").exists());
    std::fs::remove_dir_all(r.sandbox.path().join("binaries/pending")).unwrap();

    let bundle = r.sandbox.path().join("bundle");
    std::fs::create_dir_all(&bundle).unwrap();
    for b in ["marspot-mail", "marspot-remote"] {
        std::fs::write(bundle.join(b), b"the bundle's").unwrap();
    }
    std::fs::write(current.join("marspot-peer"), b"an install's own").unwrap();
    r.sandbox.env.set("MARSPOT_BUNDLE_DIR", &bundle);
    let asked = r.server.times_asked(ASSET);
    r.offer("v0.24.1", r.tarball.clone(), true);
    assert_eq!(check_and_stage("0.24.1"), Ok(false), "the bundle has them");
    assert_eq!(r.server.times_asked(ASSET), asked);
}

/// The bundle's marspot-peer is the one of the disk image it came from,
/// so it is no reason to leave the release's out: it comes into
/// `current/`, and the bundle's other binaries still serve.
#[test]
fn the_bundles_marspot_peer_does_not_count() {
    let mut r = Release::new("v0.25.0");
    let current = updated_by_three(&r, "0.25.0");
    let bundle = r.sandbox.path().join("bundle");
    std::fs::create_dir_all(&bundle).unwrap();
    for b in ["marspot-mail", "marspot-remote", "marspot-peer"] {
        std::fs::write(bundle.join(b), b"the bundle's").unwrap();
    }
    r.sandbox.env.set("MARSPOT_BUNDLE_DIR", &bundle);
    assert_eq!(left_out(r.sandbox.path()), vec!["marspot-peer"]);
    assert_eq!(check_and_stage("0.25.0"), Ok(true));
    r.assert_nothing_staged("placed, not staged");
    assert_eq!(std::fs::read_to_string(current.join("marspot-peer")).unwrap(), "#!/bin/sh\n# marspot-peer\n");
    assert!(!current.join("marspot-mail").exists() && !current.join("marspot-remote").exists());
    assert_eq!(std::fs::read(bundle.join("marspot-peer")).unwrap(), b"the bundle's");
    assert!(left_out(r.sandbox.path()).is_empty());

    // one staged by an update counts as well
    std::fs::remove_file(current.join("marspot-peer")).unwrap();
    let pending = r.sandbox.path().join("binaries/pending");
    std::fs::create_dir_all(&pending).unwrap();
    std::fs::write(pending.join("marspot-peer"), b"staged").unwrap();
    assert!(left_out(r.sandbox.path()).is_empty());
}

/// A staged marspot-peer goes into `current/` like the other binaries
/// the shell takes as it starts.
#[test]
fn a_staged_marspot_peer_is_promoted_into_current() {
    let r = Release::new("v0.25.0");
    let tree = r.sandbox.path().join("binaries");
    std::fs::create_dir_all(tree.join("pending")).unwrap();
    std::fs::write(tree.join("pending/marspot-peer"), b"the release's").unwrap();
    assert!(promote_pending_peer().unwrap());
    assert_eq!(std::fs::read(tree.join("current/marspot-peer")).unwrap(), b"the release's");
    assert!(!tree.join("pending/marspot-peer").exists());
    assert!(!promote_pending_peer().unwrap());
}

/// Without the network the look fails and the next poll finds them.
#[test]
fn a_look_without_the_network_is_made_again_by_the_next_poll() {
    let mut r = Release::new("v0.24.0");
    let current = updated_by_three(&r, "0.24.0");
    let up = r.server.url("feed.json");
    r.sandbox.env.set("MARSPOT_UPDATE_FEED", "http://127.0.0.1:1/feed.json");
    assert!(check_and_stage("0.24.0").is_err());
    assert!(!current.join("marspot-mail").exists());
    r.sandbox.env.set("MARSPOT_UPDATE_FEED", up);
    assert_eq!(check_and_stage("0.24.0"), Ok(true));
    assert!(current.join("marspot-mail").exists() && current.join("marspot-remote").exists());
}

/// A release that lacks them is downloaded once, not on every poll.
#[test]
fn a_release_without_the_left_out_binaries_is_not_fetched_again() {
    let r = Release::new("v0.24.7");
    updated_by_three(&r, "0.24.7");
    serve_signed(&r, tarball(&r.sandbox.path().join("keys"), &["marspot-core"], ""));
    assert!(check_and_stage("0.24.7").unwrap_err().contains("none of the expected binaries"));
    assert_eq!(check_and_stage("0.24.7"), Ok(false));
    assert_eq!(r.server.times_asked(ASSET), 1);
    r.assert_nothing_staged("nothing in it was missing");
}
