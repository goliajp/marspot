//! A relay on loopback sockets for the integration tests: the studio
//! side over the WebSocket mux, devices over WebTransport.  The
//! certificate is made by openssl.

#![allow(dead_code)] // each test file uses a part

use std::net::{TcpListener, UdpSocket};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use grpcx::{Metadata, Server};
use grpcx_crypto::TlsConfig;
use marspot_relay::hub::Hub;
use marspot_relay::gate::Via;
use marspot_relay::service::{Relay, admitting};
use marspot_relay::wt_client::{DeviceCall, Event};
use marspot_remote_proto::relay as rp;

pub const T: Duration = Duration::from_secs(10);

pub struct Fixture {
    pub wt: String,
    pub ws: String,
    pub client_tls: TlsConfig,
    pub hub: Arc<Hub>,
    stop: Arc<AtomicBool>,
    pub dir: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub fn cert(dir: &std::path::Path) -> (Vec<u8>, Vec<u8>) {
    // the helper makes a key again when macOS's LibreSSL writes it a byte
    // short, which the TLS refuses
    let ok = std::process::Command::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../bin/_relay-cert.sh")).arg(dir).output().unwrap();
    assert!(ok.status.success(), "no certificate: {}", String::from_utf8_lossy(&ok.stderr));
    let (c, k) = (dir.join("cert.pem"), dir.join("key.pem"));
    (std::fs::read(c).unwrap(), std::fs::read(k).unwrap())
}

pub fn free_port() -> u16 {
    // the same number free for TCP too, for the mux listener next to it;
    // a port free for UDP can be held over TCP by a test in another
    // process, so the next one is tried
    loop {
        let u = UdpSocket::bind("127.0.0.1:0").unwrap();
        let p = u.local_addr().unwrap().port();
        match TcpListener::bind(("127.0.0.1", p)) {
            Ok(_) => return p,
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => continue,
            Err(e) => panic!("binding {p} over TCP: {e}"),
        }
    }
}

pub fn dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("marspot-relay-t-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A relay with the default hub, capturing what passes when asked.
pub fn relay(name: &str, capture: bool) -> Fixture {
    let d = dir(name);
    let mut hub = Hub::default();
    if capture {
        hub.capture = Some(std::sync::Mutex::new(std::fs::File::create(d.join("capture")).unwrap()));
    }
    serve(d, hub)
}

/// A relay serving `hub`, made in `dir`.
pub fn serve(dir: PathBuf, hub: Hub) -> Fixture {
    let (c, k) = cert(&dir);
    let mut tls = TlsConfig::server_from_pem(&c, &k).unwrap();
    tls.set_alpn(&[b"h3"]);
    let mut client_tls = TlsConfig::client();
    client_tls.add_root_cert(&grpcx_crypto::pem::certificates(&c).unwrap()[0]).unwrap();
    client_tls.set_alpn(&[b"h3"]);
    let hub = Arc::new(hub);
    let mut server = Server::new();
    server.register_streaming(Box::new(Relay(Arc::clone(&hub))));
    let (tcp, quic) = (admitting(&server, Via::Tcp, &hub), admitting(&server, Via::Quic, &hub));
    let p = free_port();
    let (wt, ws) = (format!("127.0.0.1:{p}"), format!("127.0.0.1:{p}"));
    let stop = Arc::new(AtomicBool::new(false));
    // bound here: a studio that connects before the thread runs waits
    // in the backlog, and no other test takes the port in between
    let (st1, listener) = (Arc::clone(&stop), TcpListener::bind(&ws).unwrap());
    std::thread::spawn(move || tcp.listen_ws_mux_on_until(listener, &st1));
    let (st2, a2) = (Arc::clone(&stop), wt.clone());
    std::thread::spawn(move || quic.listen_wt_until(&a2, &tls, &st2));
    std::thread::sleep(Duration::from_millis(200));
    Fixture { wt, ws, client_tls, hub, stop, dir }
}

pub fn device(r: &Fixture, route: &str) -> DeviceCall {
    let md = Metadata { headers: vec![(rp::ROUTE.into(), route.as_bytes().to_vec())] };
    DeviceCall::open(&r.wt, &r.client_tls, "localhost", rp::SERVICE, rp::DEVICE, &md).unwrap()
}

pub fn end_of(call: &DeviceCall) -> grpcx::Status {
    loop {
        match call.recv(T).unwrap() {
            Event::End(s) => return s,
            Event::Message(_) => {}
        }
    }
}

/// Wait up to `T` for `f` to hold.
pub fn eventually(what: &str, f: impl Fn() -> bool) {
    let until = std::time::Instant::now() + T;
    while !f() {
        assert!(std::time::Instant::now() < until, "not in time: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}
