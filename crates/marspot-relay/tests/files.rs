//! The relay binary started with a low limit on open files takes more
//! connections than that limit.

mod common;

use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use common::{cert, dir, eventually, free_port};
use grpcx_crypto::Ed25519KeyPair;
use marspot_remote::studio_link::StudioLink;

const SOFT: usize = 256;

struct Relay(Child);

impl Drop for Relay {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn the_relay_takes_more_connections_than_the_soft_limit_it_was_started_with() {
    // this process holds the other ends
    let mut l = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: a valid rlimit, filled and then raised within its hard limit
    unsafe {
        assert_eq!(libc::getrlimit(libc::RLIMIT_NOFILE, &mut l), 0);
        l.rlim_cur = l.rlim_cur.max(4 * SOFT as libc::rlim_t);
        assert_eq!(libc::setrlimit(libc::RLIMIT_NOFILE, &l), 0);
    }
    let d = dir("files");
    cert(&d);
    let at = format!("127.0.0.1:{}", free_port());
    let child = Command::new("sh")
        .args(["-c", &format!("ulimit -S -n {SOFT}; exec \"$0\" \"$@\""), env!("CARGO_BIN_EXE_marspot-relay"), "--wt", &at, "--ws", &at, "--cert"])
        .arg(d.join("cert.pem"))
        .arg("--key")
        .arg(d.join("key.pem"))
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let mut relay = Relay(child);
    eventually("the relay listens", || TcpStream::connect(&at).is_ok());
    let open: Vec<_> = (0..SOFT + 100).map(|i| TcpStream::connect(&at).unwrap_or_else(|e| panic!("connection {i}: {e}"))).collect();
    StudioLink::connect(&at, &Ed25519KeyPair::generate().unwrap(), Duration::from_secs(240)).unwrap();
    assert!(relay.0.try_wait().unwrap().is_none(), "the relay ended");
    drop(open);
    let _ = std::fs::remove_dir_all(&d);
}
