//! A session whose state root names a host process (owner kind
//! `embed`) as its owner: the real binary, a real shell, a real
//! process standing in for the host.  It starts nothing when the host
//! goes, and a host that comes back attaches to it as a core does.

use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::Command;

use marspot_term::owner::{self, Kind, Record};
use marspot_term::session_registry::session_socket_path;
use marspot_term::test_env::ChildGuard;

use crate::self_execv::{Sandbox, count_in_log, id, start, wait_for};
use crate::support::{self, COLS, ROWS, Session};

/// A process standing in for the host: what it runs is only a name the
/// record must match.
fn host() -> ChildGuard {
    ChildGuard::new(Command::new("/bin/sleep").arg("60").spawn().unwrap())
}

fn said_owner(state: &Path, who: &str) -> bool {
    count_in_log(state, &format!("\towner_pid={who}")) > 0
}

/// Type a word on `link` and wait for the session's screen to show it.
fn typed(s: &Session, link: &UnixStream, word: &str) {
    for c in word.chars() {
        support::send_char_on(link, c);
    }
    wait_for(10, &format!("{word} on the screen"), || {
        s.try_screen(COLS, ROWS)?.iter().any(|r| r.contains(word)).then_some(())
    });
}

/// The record names the session's own coalition (written by hand: a
/// host's record as encoded never names one), so only its kind keeps
/// a session from starting a shell when the host is gone.
#[test]
fn owner_embed_a_host_that_is_gone_gets_no_shell_started() {
    let mut sandbox = Sandbox::new();
    let state = sandbox.path().to_path_buf();
    let mut h = host();
    let pid = h.id() as i32;
    let record = Record::embed(pid, Path::new("/bin/sleep"));
    assert_eq!(record.kind, Kind::Embed);
    let coalition = marspot_term::platform::coalition_of(std::process::id() as i32);
    let text = record.encode().replace("\ncoalition=\n", &format!("\ncoalition={}\n", coalition.map_or(String::new(), |c| c.to_string())));
    std::fs::create_dir_all(owner::path().parent().unwrap()).unwrap();
    std::fs::write(owner::path(), &text).unwrap();
    assert_eq!(Record::read().unwrap().coalition, coalition);

    let mut s = start(&mut sandbox);
    wait_for(10, "the host to be said to answer", || said_owner(&state, &pid.to_string()).then_some(()));

    h.kill().unwrap();
    h.wait().unwrap();
    wait_for(10, "the host's exit to be seen", || said_owner(&state, "none").then_some(()));
    // a session that would start a shell does so on the same look
    std::thread::sleep(std::time::Duration::from_millis(500));
    for tag in ["OWNER_GONE", "OWNER_STARTED", "OWNER_START_FAILED"] {
        assert_eq!(count_in_log(&state, tag), 0, "{tag}");
    }
    assert!(!owner::spawn_lock_path().exists(), "no session took a turn to start a shell");
    assert_eq!(s.child.try_wait().unwrap(), None, "the session lives on without its host");
    s.kill();
}

/// The host goes and a new one comes: the session waits, and the new
/// host attaches with the handshake a core uses and is typed through.
#[test]
fn owner_embed_a_host_attaches_again_after_it_was_gone() {
    let mut sandbox = Sandbox::new();
    let state = sandbox.path().to_path_buf();
    let mut first = host();
    Record::embed(first.id() as i32, Path::new("/bin/sleep")).write().unwrap();
    let mut s = start(&mut sandbox);
    wait_for(10, "the first host to be said to answer", || said_owner(&state, &first.id().to_string()).then_some(()));
    typed(&s, &s.control, "one");

    // the host dies: its connection closes with it
    s.control.shutdown(std::net::Shutdown::Both).unwrap();
    first.kill().unwrap();
    first.wait().unwrap();
    wait_for(10, "the session to wait for a reattach", || (count_in_log(&state, "L3_UDS_CLIENT_GONE") > 0).then_some(()));

    let mut second = host();
    let pid = second.id() as i32;
    Record::embed(pid, Path::new("/bin/sleep")).write().unwrap();
    wait_for(10, "the new host to be said to answer", || said_owner(&state, &pid.to_string()).then_some(()));
    let link = support::reattach(&session_socket_path(id()), 10).expect("the new host attaches");
    typed(&s, &link, "two");
    assert_eq!(count_in_log(&state, "OWNER_STARTED"), 0);
    second.kill().unwrap();
    second.wait().unwrap();
    s.kill();
}
