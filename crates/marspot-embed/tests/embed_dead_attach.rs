//! A resident session resumes when its process dies during or after reattachment.

mod support;

use std::time::{Duration, Instant};

use support::{Sandbox, kill9, kill9_gone};

/// One resident session started and idle, then its host killed; the
/// session's process and its agent are left running.  Its id.
fn orphaned_session(sb: &Sandbox) -> u64 {
    let mut h = sb.host();
    let id = h.start(sb, "w1");
    h.wait_state(id, "AwaitingInput", 20);
    h.kill9();
    id
}

fn agent_pids(sb: &Sandbox) -> Vec<i32> {
    sb.logged("start").iter().map(|l| l.split('\t').nth(1).unwrap().parse().unwrap()).collect()
}

/// The handshakes session processes of the sandbox logged so far.
fn hellos(sb: &Sandbox) -> usize {
    let log = std::fs::read_to_string(sb.state().join("logs/marspot.log")).unwrap_or_default();
    log.lines().filter(|l| l.contains("L3_UDS_HELLO")).count()
}

fn wait_resumed(h: &mut support::Host, id: u64) {
    let resumed = format!("SessionRestored {{ s: SessionId({id}), how: Resumed }}");
    h.wait_line(30, |l| l.contains(&resumed));
    h.wait_state(id, "AwaitingInput", 20);
}

/// The host attached to a running session process, which is then
/// killed: the host sees the exit and starts the session again on its
/// conversation.
#[test]
fn embed_a_session_whose_process_dies_after_the_attach_comes_back() {
    let sb = Sandbox::new();
    let id = orphaned_session(&sb);
    let l3 = sb.l3_pid(id);
    let agents = agent_pids(&sb);
    let mut h = sb.host();
    h.wait_line(10, |l| l.contains(&format!("SessionRestored {{ s: SessionId({id}), how: Reattached }}")));
    kill9_gone(l3);
    for pid in agents {
        kill9(pid);
    }
    wait_resumed(&mut h, id);
    assert_ne!(sb.l3_pid(id), l3, "a new session process");
}

/// The order of a crash the host restarts into: the session process
/// answers the new host's handshake and exits while reattachment is
/// held open by the lock protecting the session's account lease.
#[test]
fn embed_a_session_whose_process_dies_inside_the_attach_is_not_left_live() {
    let sb = Sandbox::new();
    let id = orphaned_session(&sb);
    let l3 = sb.l3_pid(id);
    let agents = agent_pids(&sb);
    let before = hellos(&sb);
    let lock = marspot_accounts::FileLock::pick(&marspot_accounts::Dir::at(sb.dir.join("accounts"))).unwrap();
    // the host answers `ok open` only once its attach is through, so it
    // is started while another thread waits on the session's side
    let mut h = std::thread::scope(|s| {
        s.spawn(|| {
            // the new host's handshake answered: it now waits on the lock
            let deadline = Instant::now() + Duration::from_secs(20);
            while hellos(&sb) == before {
                assert!(Instant::now() < deadline, "the new host never shook hands with the session process");
                std::thread::sleep(Duration::from_millis(10));
            }
            kill9_gone(l3);
            for pid in &agents {
                kill9(*pid);
            }
            drop(lock);
        });
        sb.host()
    });
    let events = std::fs::read_to_string(sb.state().join("events.log")).unwrap_or_default();
    assert!(!events.contains("another process held the accounts pick lock"), "the host waited out the pick lock, so the window closed early: {events}");
    assert!(marspot_term::platform::pid_start_us(l3).is_none(), "the session process is gone");
    wait_resumed(&mut h, id);
    assert_ne!(sb.l3_pid(id), l3, "a new session process");
}
