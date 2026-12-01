//! What becomes of sessions and helpers whose processes went away
//! while the host was not there, and of a session ended while it is
//! being started again.

mod support;

use std::time::Duration;

use support::{Sandbox, kill9};

/// The host and every session process and agent of the sandbox gone,
/// as after a machine restart.
fn lose_everything(sb: &Sandbox, h: &mut support::Host, ids: &[u64]) {
    h.kill9();
    for id in ids {
        kill9(sb.l3_pid(*id));
    }
    for l in sb.logged("start") {
        kill9(l.split('\t').nth(1).unwrap().parse().unwrap());
    }
}

/// A session ended while its restore waits its turn stays ended: the
/// restore does not bring it back.
#[test]
fn embed_a_session_ended_before_its_restore_is_not_brought_back() {
    let sb = Sandbox::new();
    let mut h = sb.host();
    let mark = h.mark();
    let ids = [h.start(&sb, "w1"), h.start(&sb, "w2")];
    for id in ids {
        h.wait_state_from(mark, id, "AwaitingInput", 20);
    }
    lose_everything(&sb, &mut h, &ids);

    let mut h = sb.host();
    // the second restore waits 4 s behind the first
    let a = h.cmd(&format!("end {}", ids[1]));
    assert!(a.starts_with("ok end"), "{a}");
    h.wait_state(ids[1], "Gone", 10);
    h.wait_line(30, |l| l.contains(&format!("SessionRestored {{ s: SessionId({}), how: Resumed }}", ids[0])));
    std::thread::sleep(Duration::from_secs(8));
    let back = format!("SessionRestored {{ s: SessionId({}), how: Resumed }}", ids[1]);
    assert!(!h.seen.iter().any(|l| l.contains(&back)), "{:?}", h.seen);
    let listed = h.cmd("sessions");
    assert!(!listed.contains(&format!("{}:w2", ids[1])), "{listed}");
    assert!(!sb.state().join(format!("embed/sessions/{}.json", ids[1])).exists(), "its record is gone");
    assert_eq!(sb.logged("start").len(), 3, "only the first agent started again");
}
