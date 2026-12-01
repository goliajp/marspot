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
fn one_that_ended_is_started_again_after_a_wait_that_doubles() {
    let d = dir();
    let mut k = Keeper::start(d.0.clone(), bin());
    wait_up(&d.0);
    let first = k.proc.as_ref().unwrap().pid;
    // SAFETY: a signal to the child this test just started.
    assert_eq!(unsafe { libc::kill(first, libc::SIGKILL) }, 0);
    let until = Instant::now() + Duration::from_secs(5);
    while !k.proc.as_mut().unwrap().ended() {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(10));
    }
    k.keep(|| panic!("not again so soon"));
    assert!(k.proc.is_none());
    let wait = k.retry_at().expect("a retry is due") - Instant::now();
    assert!(wait > Duration::from_secs(25) && wait <= RETRY_FIRST, "{wait:?}");
    let note = std::fs::read_to_string(restart_path(&d.0)).unwrap();
    assert!(note.starts_with("1 "), "the monitor reads the wait: {note:?}");
    k.retry_at = Some(Instant::now());
    k.keep(|| None);
    assert!(k.proc.is_none(), "no binary: not started");
    let wait = k.retry_at().unwrap() - Instant::now();
    assert!(wait > RETRY_FIRST && wait <= 2 * RETRY_FIRST, "doubled: {wait:?}");
    assert_eq!(backoff(10), RETRY_CAP);
    k.retry_at = Some(Instant::now());
    k.keep(bin);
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
    // the same file seen as another: a copy of the binary
    let other = d.0.join("marspot-peer-copy");
    std::fs::copy(bin().unwrap(), &other).unwrap();
    let again = start(&d.0, Some(other)).expect("its own started");
    assert_ne!(again.pid, m.pid, "replaced");
    let mut old = m;
    assert!(old.ended(), "the old one was stopped and waited for");
    wait_up(&d.0);
    assert_eq!(status(&d.0).unwrap().get("pid").and_then(json::Value::i64), Some(i64::from(again.pid)));
    again.stop();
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
