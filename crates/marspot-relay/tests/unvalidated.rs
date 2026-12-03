//! Client Initials nobody answers for, as from forged source addresses:
//! they start QUIC handshakes at the relay but never reach its gate, so
//! they take no connection, make no source and spend no handshakes, and
//! a studio over TCP and a device over QUIC get in next to them.

mod common;

use std::net::UdpSocket;
use std::time::Duration;

use common::{device, dir, eventually, serve};
use grpcx_crypto::{Ed25519KeyPair, TlsConfig};
use grpcx_quic::{QuicConnection, TransportParams};
use marspot_relay::hub::Hub;
use marspot_remote::studio_link::StudioLink;
use marspot_remote_proto::relay as rp;

/// More than the unvalidated connections grpcx keeps per listener.
const FLOOD: usize = 1200;

/// What a client first sends: a real ClientHello.
fn initial(tls: &TlsConfig) -> Vec<Vec<u8>> {
    let mut c = QuicConnection::new_client(tls, "localhost", TransportParams::default().encode()).unwrap();
    c.pump(None).unwrap()
}

#[test]
fn initials_from_addresses_that_never_answer_take_nothing_from_the_gate() {
    let r = serve(dir("unvalidated"), Hub::default());
    let junk = UdpSocket::bind("127.0.0.1:0").unwrap();
    junk.set_read_timeout(Some(Duration::from_millis(1))).unwrap();
    let mut answered = 0;
    let mut buf = [0u8; 2048];
    for i in 0..FLOOD {
        for dg in initial(&r.client_tls) {
            junk.send_to(&dg, &r.wt).unwrap();
        }
        // let the relay keep up, and see that it does start handshakes
        if i % 20 == 0 && junk.recv(&mut buf).is_ok() {
            answered += 1;
        }
    }
    assert!(answered > 0, "the relay answered none of the Initials");
    let gate = &r.hub.gate;
    assert_eq!((gate.connections(), gate.sources()), (0, 0), "none reached the gate");
    let link = StudioLink::connect(&r.ws, &Ed25519KeyPair::generate().unwrap(), Duration::from_secs(240)).unwrap();
    eventually("the studio's connection is counted", || gate.connections() == 1);
    let call = device(&r, &rp::hex(&link.route()));
    eventually("the device's connection is counted", || gate.connections() == 2);
    assert!(link.next_arrival().unwrap().is_some());
    assert_eq!(r.hub.stats.connection_refused.load(std::sync::atomic::Ordering::Relaxed), 0);
    drop(call);
}
