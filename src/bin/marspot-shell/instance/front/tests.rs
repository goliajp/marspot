use super::*;
use std::io::Write;

#[test]
fn a_launch_that_stands_aside_passes_on_its_pid_and_its_seams_only() {
    let env = [("MARSPOT_DEV_CLOSE_SEQUENCE", "2,1"), ("HOME", "/Users/x"), ("MARSPOT_STATE_DIR", "/tmp/s")];
    let text = request(77, env.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    assert_eq!(text, "77\nMARSPOT_DEV_CLOSE_SEQUENCE=2,1\n");
    assert_eq!(parse_request(&text), Some((77, vec![("MARSPOT_DEV_CLOSE_SEQUENCE".into(), "2,1".into())])));
    // a shell from before the seams were sent
    assert_eq!(parse_request("77"), Some((77, vec![])));
    assert_eq!(parse_request("HOME=/x\n"), None);
}

/// A launch that asks while the holder is still starting -- the
/// lock taken, nothing served yet -- is answered once it serves.
/// The launch has exited by then.
#[test]
fn a_request_made_before_the_holder_serves_is_answered_when_it_does() {
    let dir = std::env::temp_dir().join(format!("marspot-front-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("front.sock");
    let listener = bind_at(&path).unwrap();
    {
        let mut launch = marspot_term::uds_path::connect(&path).expect("the socket is there as soon as the lock is");
        launch.write_all(request(4242, std::iter::empty()).as_bytes()).unwrap();
    }
    let (tx, rx) = marspot_chan::channel();
    marspot_term::threads::spawn(move || serve_on(&listener, |pid, _| tx.send(pid).unwrap()));
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(4242));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A socket bound at `path` that never listened, as `bind` without
/// `listen` leaves it.
fn bound_only(path: &Path) -> RawFd {
    use std::os::unix::ffi::OsStrExt;
    let bytes = path.as_os_str().as_bytes();
    // SAFETY: a zeroed sockaddr_un is valid; the path fits, and the
    // length passed covers the family header, the path and its NUL
    unsafe {
        let fd = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0);
        let mut addr: libc::sockaddr_un = std::mem::zeroed();
        addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
        for (d, s) in addr.sun_path.iter_mut().zip(bytes) {
            *d = *s as libc::c_char;
        }
        let len = (std::mem::offset_of!(libc::sockaddr_un, sun_path) + bytes.len() + 1) as libc::socklen_t;
        assert_eq!(libc::bind(fd, (&raw const addr).cast(), len), 0);
        fd
    }
}

/// A handed descriptor is taken only as a socket at the path that
/// listens; one that was only bound is made to, and what is not
/// ours is left open.
#[test]
fn a_handed_descriptor_is_taken_only_as_the_listener_at_the_path() {
    let dir = std::env::temp_dir().join(format!("marspot-front-handed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("front.sock");
    let elsewhere = bind_at(&dir.join("other.sock")).unwrap();
    assert!(inherited(elsewhere.as_raw_fd(), &path).is_none(), "a listener at another path");
    assert!(elsewhere.local_addr().is_ok(), "closed a descriptor not ours");
    let (connected, _peer) = std::os::unix::net::UnixStream::pair().unwrap();
    assert!(inherited(connected.as_raw_fd(), &path).is_none(), "a connected socket");
    let fd = bound_only(&path);
    assert!(marspot_term::uds_path::connect(&path).is_err(), "a socket that never listened took a connect");
    let taken = inherited(fd, &path).expect("the socket at the path");
    let mut launch = marspot_term::uds_path::connect(&path).expect("it listens once taken");
    launch.write_all(request(7, std::iter::empty()).as_bytes()).unwrap();
    drop(launch);
    // handed on once more: listening again keeps what is queued
    let again = inherited(taken.into_raw_fd(), &path).expect("the listener at the path");
    let (tx, rx) = marspot_chan::channel();
    marspot_term::threads::spawn(move || serve_on(&again, |pid, _| tx.send(pid).unwrap()));
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(7));
    let _ = std::fs::remove_dir_all(&dir);
}
