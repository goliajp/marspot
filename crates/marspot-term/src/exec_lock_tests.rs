use super::*;
use crate::fd_window::{Seen, child_inside_window};
use std::io::{Read, Write};

fn listener(tag: &str) -> (crate::test_env::TempDir, UnixListener, std::path::PathBuf) {
    let dir = crate::test_env::TempDir::new(tag);
    let path = dir.join("l.sock");
    let l = UnixListener::bind(&path).unwrap();
    (dir, l, path)
}

/// The session's accept: a child another thread starts while the
/// connection is not yet marked close-on-exec does not take it along.
#[test]
fn a_child_started_while_a_connection_is_accepted_takes_nothing() {
    let (_dir, l, path) = listener("accept-window");
    let client = std::thread::spawn(move || UnixStream::connect(path).unwrap());
    let mut got = None;
    let seen = child_inside_window(|between| got = Some(accept_with(&l, between).unwrap()));
    drop(client.join().unwrap());
    drop(got);
    // plain: the window is real and std's own child lands in it
    assert_eq!(seen, Seen { plain: true, launched: false });
}

#[test]
fn an_accepted_connection_is_blocking_and_close_on_exec() {
    let (_dir, l, path) = listener("accept-flags");
    let client = std::thread::spawn(move || {
        let mut c = UnixStream::connect(path).unwrap();
        c.write_all(b"hi").unwrap();
        c
    });
    let mut s = accept(&l).unwrap();
    let fd = s.as_raw_fd();
    let fd_flags = unsafe { marspot_sys::fcntl(fd, marspot_sys::F_GETFD) };
    let fl_flags = unsafe { marspot_sys::fcntl(fd, marspot_sys::F_GETFL) };
    assert_ne!(fd_flags & marspot_sys::FD_CLOEXEC, 0);
    assert_eq!(fl_flags & marspot_sys::O_NONBLOCK, 0, "the connection blocks, as std's accept gives it");
    let l_flags = unsafe { marspot_sys::fcntl(l.as_raw_fd(), marspot_sys::F_GETFL) };
    assert_eq!(l_flags & marspot_sys::O_NONBLOCK, 0, "the listener an exec carries on stays blocking");
    let mut buf = [0; 2];
    s.read_exact(&mut buf).unwrap();
    assert_eq!(&buf, b"hi");
    drop(client.join().unwrap());
}

#[test]
fn incoming_yields_each_connection() {
    let (_dir, l, path) = listener("incoming");
    let client = std::thread::spawn(move || [UnixStream::connect(&path).unwrap(), UnixStream::connect(&path).unwrap()]);
    let got: Vec<UnixStream> = incoming(&l).take(2).map(Result::unwrap).collect();
    assert_eq!(got.len(), 2);
    drop(client.join().unwrap());
}
