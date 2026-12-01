//! The shell's side of the message process, with the real
//! `marspot-peer` built beside this test and this test process as the
//! shell.

use super::*;

fn bin() -> Option<PathBuf> {
    Some(marspot_term::test_env::built_binary("marspot-peer"))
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
    ask(dir, r#"{"op":"status"}"#)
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

#[test]
fn one_that_ended_is_started_again_but_not_in_a_loop() {
    let d = dir();
    let mut m = start(&d.0, bin()).expect("started");
    wait_up(&d.0);
    let first = m.pid;
    // SAFETY: a signal to the child this test just started.
    assert_eq!(unsafe { libc::kill(first, libc::SIGKILL) }, 0);
    let until = Instant::now() + Duration::from_secs(5);
    while !m.ended() {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(10));
    }
    let m = m.keep(|| panic!("not again so soon"));
    assert_eq!(m.as_ref().map(|m| m.pid), Some(first), "kept as it is within the restart interval");
    let mut m = m.unwrap();
    m.started -= RESTART_EVERY;
    let m = m.keep(bin).expect("started again");
    assert_ne!(m.pid, first);
    wait_up(&d.0);
    m.stop();
}
