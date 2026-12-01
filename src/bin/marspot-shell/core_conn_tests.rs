//! A core that stops reading cannot hold the shell: a write gives up
//! after `CONTROL_WRITE_TIMEOUT`, and a hung core is not pinged before
//! its kill.

use super::*;
use std::io::Read;
use std::process::Stdio;

/// A conn to a real child that never touches the socket, the far end
/// of that socket, which the test reads or leaves unread, and the
/// sender of the conn's inbox, held so a wait for a pong runs its time.
fn conn_to_silent_core() -> (CoreConn, UnixStream, Sender<ShellInbox>) {
    let (ours, theirs) = UnixStream::pair().unwrap();
    bound_writes(&ours).unwrap();
    // macOS refuses socket options once the other end is closed
    theirs.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let (inbox, control_rx) = mpsc::channel();
    let child = Command::new("/bin/sleep").arg("30").stdin(Stdio::null()).spawn().unwrap();
    let now = Instant::now();
    let conn = CoreConn {
        child: Some(child),
        control_tx: Mutex::new(ours),
        control_rx,
        hello_acked: true,
        paced: true,
        early_ready: Vec::new(),
        spawned_at: now,
        next_ping_at: now,
        last_ping_nonce: 0,
        last_pong_at: now,
        stalled: Default::default(),
    };
    (conn, theirs, inbox)
}

/// Everything the far end got, up to the EOF the shutdown leaves.
fn all_sent(mut theirs: UnixStream) -> Vec<u8> {
    let mut got = Vec::new();
    theirs.read_to_end(&mut got).unwrap();
    got
}

#[test]
fn a_core_that_never_reads_holds_a_send_no_longer_than_the_write_timeout() {
    let (conn, _theirs, _inbox) = conn_to_silent_core();
    let payload = vec![0u8; marspot::shell_proto::MAX_PAYLOAD_LEN];
    let slack = Duration::from_millis(500);
    let mut sends = 0;
    while !conn.is_stalled() {
        let t = Instant::now();
        conn.send(MsgType::Paste, &payload);
        assert!(t.elapsed() < CONTROL_WRITE_TIMEOUT + slack, "a send took {:?}", t.elapsed());
        sends += 1;
        assert!(sends < 1000, "the socket never filled");
    }
    let t = Instant::now();
    assert!(!conn.send(MsgType::Ping, &marspot::shell_proto::encode_ping(1)));
    assert!(t.elapsed() < Duration::from_millis(50), "a send to a stalled core waited {:?}", t.elapsed());
    conn.shutdown(Retire::Hung);
}

#[test]
fn a_hung_core_is_killed_without_a_last_ping() {
    let (conn, theirs, _inbox) = conn_to_silent_core();
    let t = Instant::now();
    conn.shutdown(Retire::Hung);
    assert!(t.elapsed() < RETIRE_PONG_WAIT, "the shutdown waited {:?}", t.elapsed());
    assert!(all_sent(theirs).is_empty(), "a hung core was sent a frame");
}

#[test]
fn a_stalled_core_is_not_pinged_even_when_retired_as_live() {
    let (conn, theirs, _inbox) = conn_to_silent_core();
    conn.stalled.store(true, Ordering::Relaxed);
    let t = Instant::now();
    conn.shutdown(Retire::Live);
    assert!(t.elapsed() < RETIRE_PONG_WAIT, "the shutdown waited {:?}", t.elapsed());
    assert!(all_sent(theirs).is_empty());
}

#[test]
fn a_live_core_gets_its_last_ping_and_the_wait_for_the_pong() {
    let (conn, theirs, _inbox) = conn_to_silent_core();
    let t = Instant::now();
    conn.shutdown(Retire::Live);
    assert!(t.elapsed() >= RETIRE_PONG_WAIT);
    let sent = all_sent(theirs);
    let frame = marspot::shell_proto::Frame::read_from(&mut &sent[..]).unwrap().unwrap();
    assert_eq!(frame.msg_type, MsgType::Ping);
    let (_, retire) = marspot::shell_proto::decode_any_ping(&frame.payload).unwrap();
    assert!(retire, "the last ping asks the core to write down what it keeps");
}
