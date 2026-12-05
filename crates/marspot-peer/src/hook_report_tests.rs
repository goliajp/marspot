use super::*;
use std::os::unix::net::UnixListener;

/// A test runs on a thread of the harness's, so its process has more
/// than one: a request the message process answers late is carried on
/// in this process, never by a fork, and its answer comes back.
#[test]
fn a_process_of_more_threads_carries_a_late_request_on_itself() {
    assert!(threads().is_some_and(|n| n > 1), "{:?}", threads());
    let dir = std::env::temp_dir().join(format!("hook-threads-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let listener = UnixListener::bind(run::ctl_path(&dir)).unwrap();
    let server = std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let mut b = [0u8; 1];
        while s.read(&mut b).unwrap() == 1 && b[0] != b'\n' {}
        std::thread::sleep(Duration::from_millis(300));
        s.write_all(b"{\"ok\":true,\"late\":1}\n").unwrap();
    });
    let t = Instant::now();
    let handed = hand_then(&dir, r#"{"op":"probe"}"#, t + Duration::from_millis(50), |_| panic!("not refused"));
    let took = t.elapsed();
    server.join().unwrap();
    let mut st = 0;
    // SAFETY: a non-blocking wait for any child of this process
    let child = unsafe { marspot_sys::waitpid(-1, &mut st, marspot_sys::WNOHANG) };
    let left = run::outbox_path(&dir).exists();
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(matches!(&handed, Handed::Answer(v) if v.get("late").is_some()), "{handed:?}");
    assert!(took >= Duration::from_millis(300) && took < report::WAIT, "{took:?}");
    assert_eq!(child, -1, "no child was forked");
    assert!(!left, "nothing left in the outbox");
}
