//! Acceptance 10: the session binary a host follows is replaced; an
//! idle hosted session moves to the new image in the same process, and
//! its agent is not started again.

mod support;

use std::path::{Path, PathBuf};

use support::Sandbox;

/// Copy the built session binary to `dir/marspot-session`, with one
/// byte of its build fingerprint changed when `differ`, re-signed
/// (a changed byte voids the signature) and renamed into place.
fn stage(dir: &Path, differ: bool) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let mut bytes = std::fs::read(support::session_bin()).unwrap();
    if differ {
        let needle = marspot_term::MARSPOT_FP_TERM.as_bytes();
        let at = bytes.windows(needle.len()).position(|w| w == needle).expect("the build's fingerprint is in the binary");
        let i = at + "MARSPOT_FP=".len();
        bytes[i] = if bytes[i] == b'0' { b'1' } else { b'0' };
    }
    let tmp = dir.join("marspot-session.tmp");
    std::fs::write(&tmp, &bytes).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).unwrap();
    let ok = |args: &[&str]| {
        std::process::Command::new("/usr/bin/codesign").args(args).arg(&tmp).output().is_ok_and(|o| o.status.success())
    };
    assert!(ok(&["--force", "--sign", "-"]), "re-sign the staged copy");
    assert!(ok(&["-v"]), "the staged copy verifies");
    let dst = dir.join("marspot-session");
    std::fs::rename(&tmp, &dst).unwrap();
    dst
}

#[test]
fn embed_an_idle_session_moves_to_a_replaced_image_without_restarting_its_agent() {
    let mut sb = Sandbox::new();
    let app = sb.dir.join("app/binaries/current");
    sb.bin = stage(&app, false);
    sb.extra_env.push(("MARSPOT_TEST_SWAP_QUIET_MS".into(), "500".into()));
    let mut h = sb.host();
    let id = h.start(&sb, "w1");
    h.wait_state(id, "AwaitingInput", 20);
    let pid = sb.l3_pid(id);
    let build = |sb: &Sandbox| {
        let t = std::fs::read_to_string(sb.state().join(format!("sessions/{id}/entry.toml"))).unwrap();
        t.lines().find_map(|l| l.strip_prefix("build = ")).unwrap().to_string()
    };
    let before = build(&sb);

    stage(&app, true);
    h.wait_line(30, |l| l.contains(&format!("SwappedImage {{ s: SessionId({id})")));
    assert_eq!(sb.l3_pid(id), pid, "the same process, a new image");
    assert_ne!(build(&sb), before, "the entry names the new build");
    assert_eq!(sb.logged("start").len(), 1, "the agent was not started again");
    assert!(h.cmd(&format!("say {id} next t1 after the move")).starts_with("ok say"));
    h.wait_line(20, |l| l.contains("state: AwaitingInput, tag: Some(\"t1\")"));
}
