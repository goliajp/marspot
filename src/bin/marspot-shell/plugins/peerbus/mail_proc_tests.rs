//! The shell's side of the message process, with the real
//! `marspot-mail` built beside this test and this test process as the
//! shell.

use super::*;

fn bin() -> Option<MailBin> {
    Some(MailBin { path: marspot_term::test_env::built_binary("marspot-mail"), peer: false })
}

/// A copy of the binary: the same build seen as another file.
fn copy(d: &Path) -> Option<MailBin> {
    let path = d.join("marspot-mail-copy");
    std::fs::copy(bin().unwrap().path, &path).unwrap();
    Some(MailBin { path, peer: false })
}

fn noted() -> u64 {
    crate::plugins::agents::changes::count()
}

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn dir() -> Dir {
    Dir(PathBuf::from(format!("/tmp/mps-{}", marspot_peer::rand::hex(8))))
}

fn status(dir: &Path) -> Option<json::Value> {
    super::mail_client::ask(dir, r#"{"op":"status"}"#, ANSWER)
}

fn wait_up(dir: &Path) {
    let until = Instant::now() + Duration::from_secs(10);
    while status(dir).is_none() {
        assert!(Instant::now() < until, "the message process never answered");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn the_shell_starts_it_a_new_image_takes_it_over_and_quitting_stops_it() {
    let d = dir();
    let m = start(&d.0, bin()).expect("started");
    wait_up(&d.0);
    let st = status(&d.0).unwrap();
    assert_eq!(st.get("parent").and_then(json::Value::i64), Some(i64::from(std::process::id())));
    assert_eq!(st.get("pid").and_then(json::Value::i64), Some(i64::from(m.pid)));
    // what a new image does at its start: the same process, taken over
    let again = start(&d.0, None).expect("adopted");
    assert_eq!(again.pid, m.pid);
    again.stop();
    assert!(status(&d.0).is_none(), "stopped");
    assert!(!marspot_peer::mail::run::ctl_path(&d.0).exists());
    assert!(!d.0.join("mail.pid").exists());
}

/// A shell of an earlier build starts `marspot-peer mail`: it becomes
/// `marspot-mail` under the same pid, and an image of this build takes
/// it over as its own.
#[test]
fn one_started_the_earlier_way_runs_this_binary_and_is_taken_over() {
    let d = dir();
    let peer = marspot_term::test_env::built_binary("marspot-peer");
    let mut child = std::process::Command::new(peer).arg("mail").arg(&d.0).arg(std::process::id().to_string()).spawn().unwrap();
    wait_up(&d.0);
    let again = start(&d.0, bin()).expect("adopted");
    assert_eq!(again.pid, child.id() as i32, "the same process, not replaced");
    again.stop();
    // reaped by stop already
    let _ = child.wait();
    assert!(status(&d.0).is_none(), "stopped");
}

#[test]
fn one_that_ended_is_started_again_after_a_wait_that_doubles() {
    let d = dir();
    let mut k = Keeper::start(d.0.clone(), bin);
    wait_up(&d.0);
    let first = k.proc.as_ref().unwrap().pid;
    // SAFETY: a signal to the child this test just started.
    assert_eq!(unsafe { libc::kill(first, libc::SIGKILL) }, 0);
    let until = Instant::now() + Duration::from_secs(5);
    while !k.proc.as_mut().unwrap().ended() {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(10));
    }
    k.keep(noted(), || panic!("not again so soon"));
    assert!(k.proc.is_none());
    let wait = k.retry_at().expect("a retry is due") - Instant::now();
    assert!(wait > Duration::from_secs(25) && wait <= RETRY_FIRST, "{wait:?}");
    let note = std::fs::read_to_string(restart_path(&d.0)).unwrap();
    assert!(note.starts_with("1 "), "the monitor reads the wait: {note:?}");
    k.retry_at = Some(Instant::now());
    let broken = d.0.join("gone");
    k.keep(noted(), || Some(MailBin { path: broken, peer: false }));
    assert!(k.proc.is_none(), "it cannot be run: not started");
    let wait = k.retry_at().unwrap() - Instant::now();
    assert!(wait > RETRY_FIRST && wait <= 2 * RETRY_FIRST, "doubled: {wait:?}");
    assert_eq!(backoff(10), RETRY_CAP);
    k.retry_at = Some(Instant::now());
    k.keep(noted(), bin);
    let again = k.proc.as_ref().expect("started again").pid;
    assert_ne!(again, first);
    assert!(!restart_path(&d.0).exists());
    wait_up(&d.0);
    k.stop();
    assert!(status(&d.0).is_none(), "stopped");
}

#[test]
fn an_image_with_another_build_replaces_the_process() {
    let d = dir();
    let m = start(&d.0, bin()).expect("started");
    wait_up(&d.0);
    let again = start(&d.0, copy(&d.0)).expect("its own started");
    assert_ne!(again.pid, m.pid, "replaced");
    let mut old = m;
    assert!(old.ended(), "the old one was stopped and waited for");
    wait_up(&d.0);
    assert_eq!(status(&d.0).unwrap().get("pid").and_then(json::Value::i64), Some(i64::from(again.pid)));
    again.stop();
}

/// A new image whose message process runs another build has it hand its
/// inboxes over: the relay and its path stay, and quitting ends them.
#[test]
fn a_replaced_process_hands_its_inboxes_to_the_new_one() {
    let d = dir();
    let m = start(&d.0, bin()).expect("started");
    wait_up(&d.0);
    let mut agent = std::process::Command::new("/bin/sleep").arg("60").spawn().unwrap();
    let id = marspot_proc::proc_id(agent.id() as i32).unwrap();
    let up = d.0.join("up.sock");
    let opened = mail_client::open_relay(&d.0, id, "t", &d.0, &up).expect("answered").expect("opened");
    assert!(!opened.adopted);
    let again = start(&d.0, copy(&d.0)).expect("its own started");
    assert_ne!(again.pid, m.pid, "replaced");
    assert_eq!(mail_client::relays(&d.0), vec![(opened.id.clone(), opened.relay_pid)], "the inbox was handed over");
    let taken = mail_client::open_relay(&d.0, id, "t", &d.0, &up).unwrap().unwrap();
    assert!(taken.adopted && taken.public == opened.public);
    again.stop();
    assert!(!std::path::Path::new(&opened.public).exists(), "quitting ends the inbox");
    let _ = agent.kill();
    let _ = agent.wait();
}

#[test]
fn what_it_said_is_kept_across_runs_and_bounded() {
    let d = dir();
    std::fs::create_dir_all(&d.0).unwrap();
    let p = d.0.join("mail.err");
    std::fs::write(&p, vec![b'a'; ERR_KEEP as usize + 100]).unwrap();
    let mut f = err_file(&p).unwrap();
    f.write_all(b"next run\n").unwrap();
    let text = std::fs::read(&p).unwrap();
    assert_eq!(text.len() as u64, ERR_KEEP + 9);
    assert!(text.ends_with(b"anext run\n"));
}

/// A message process that took the request and did not answer is not
/// the same as none: the shell must not start a relay of its own beside
/// the one that process may still open.
#[test]
fn a_silent_message_process_is_not_taken_for_none() {
    let d = dir();
    std::fs::create_dir_all(&d.0).unwrap();
    let agent = marspot_proc::proc_id(std::process::id() as i32).unwrap();
    let open = || super::mail_client::open_relay(&d.0, agent, "t", &d.0, &d.0.join("up.sock"));
    assert!(open().is_none(), "nothing listens: no message process");
    let l = std::os::unix::net::UnixListener::bind(marspot_peer::mail::run::ctl_path(&d.0)).unwrap();
    let t = marspot_term::threads::spawn(move || drop(l.accept()));
    let got = open();
    t.join().unwrap();
    assert!(matches!(got, Some(Err(_))), "it took the request: an error, not None");
}

/// After a silent update from a release whose updater staged no
/// marspot-mail, only that release's bundle is there: its marspot-peer
/// runs a relay as `relay` and knows no message process, so none is
/// tried on it.  The process starts once marspot-mail is in place.
#[test]
fn with_only_an_earlier_bundle_its_marspot_peer_runs_relays_until_marspot_mail_is_there() {
    let mut sb = marspot_term::test_env::sandbox_state_dir();
    let bundle = marspot_term::test_env::TempDir::new("old-bundle");
    let peer = bundle.join("marspot-peer");
    let real = bin().unwrap().path;
    let script = format!(
        "#!/bin/sh\ncase \"$1\" in\n  relay) ;;\n  *) echo \"$1\" >> '{}'; exit 64 ;;\nesac\nexec '{}' \"$@\"\n",
        bundle.join("asked").display(),
        real.display()
    );
    std::fs::write(&peer, script).unwrap();
    std::fs::set_permissions(&peer, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    sb.env.set("MARSPOT_BUNDLE_DIR", bundle.path()).remove("MARSPOT_PEER_BIN");
    let found = super::bin().expect("marspot-peer of the bundle");
    assert_eq!((found.path.as_path(), found.peer), (peer.as_path(), true));

    // a relay run by the shell itself: there is no message process yet
    let d = dir();
    std::fs::create_dir_all(&d.0).unwrap();
    let agent = marspot_proc::proc_id(std::process::id() as i32).unwrap();
    let relay = super::super::inbox_relay::start(&d.0, &d.0, agent, "t", 1, &d.0.join("up.sock")).expect("own relay");
    assert!(matches!(relay.runner, super::super::inbox_relay::Runner::Own { .. }));
    assert!(relay.path.exists() && relay.send.exists());
    let public = relay.path.clone();
    relay.end();
    assert!(!public.exists());

    let mut k = Keeper::start(d.0.clone(), super::bin);
    assert!(k.proc.is_none() && k.missing.is_some() && k.failures == 0);
    assert_eq!(k.retry_at(), None, "nothing wakes for it");
    for _ in 0..3 {
        crate::plugins::agents::changes::note();
        k.keep(noted(), super::bin);
        assert!(k.proc.is_none() && k.missing.is_some());
        assert_eq!(k.retry_at(), None, "still nothing wakes for it");
    }
    assert!(!bundle.join("asked").exists(), "marspot-peer was run as a message process");

    let current = sb.path().join("binaries/current");
    std::fs::create_dir_all(&current).unwrap();
    std::fs::copy(&real, current.join("marspot-mail")).unwrap();
    // noted between a tick's reading of the count and its look: that tick
    // has not seen it, the next one does
    let before = k.missing.unwrap();
    crate::plugins::agents::changes::note();
    k.keep(before, || panic!("no change by the count this tick read"));
    k.keep(noted(), super::bin);
    wait_up(&d.0);
    let pid = k.proc.as_ref().expect("started from current/").pid;
    assert_eq!(status(&d.0).unwrap().get("pid").and_then(json::Value::i64), Some(i64::from(pid)));
    k.stop();
    assert!(status(&d.0).is_none(), "stopped");
}

/// The wake a note is: the plugin is due at once until a tick has seen
/// it, not at its next names pass, which a resting clock drops.
#[test]
fn a_noted_change_makes_the_next_tick_due() {
    use crate::plugins::{Plugin, TickDue};
    let (tx, _rx) = marspot_chan::sync_channel(4);
    let names = Instant::now() + Duration::from_secs(10);
    let p = super::super::PeerbusPlugin { tx: Some(tx), names_at: Some(names), config_seen: noted(), ..Default::default() };
    assert_eq!(p.tick_due(), TickDue::At(names));
    crate::plugins::agents::changes::note();
    assert_eq!(p.tick_due(), TickDue::Cadence);
}
