//! `marspot-relay --wt <udp host:port> --cert <pem> --key <pem> --ws <tcp host:port> [--stats <seconds>] [--capture <file>]`
//!
//! Serves devices over WebTransport (`--wt`, at grpcx's WebTransport
//! path) and studios over the grpcx WebSocket mux (`--ws`; in a
//! deployment a TLS front end forwards to it).  With `--stats` it
//! prints its counters and memory to stdout every that many seconds;
//! without it, it keeps no clock of its own.  `--capture` appends every
//! message it forwards to a file: what the relay can see, for tests.

use std::sync::Arc;
use std::time::{Duration, Instant};

use grpcx::Server;
use grpcx_crypto::TlsConfig;
use marspot_relay::hub::Hub;
use marspot_relay::service::Relay;
use marspot_relay::STUDIO_IDLE;

struct Args {
    wt: String,
    ws: String,
    cert: String,
    key: String,
    stats: Option<u64>,
    capture: Option<String>,
}

fn args() -> Option<Args> {
    let mut a = std::env::args().skip(1);
    let (mut wt, mut ws, mut cert, mut key, mut stats, mut capture) = (None, None, None, None, None, None);
    while let Some(k) = a.next() {
        let v = a.next()?;
        match k.as_str() {
            "--wt" => wt = Some(v),
            "--ws" => ws = Some(v),
            "--cert" => cert = Some(v),
            "--key" => key = Some(v),
            "--stats" => stats = Some(v.parse().ok()?),
            "--capture" => capture = Some(v),
            _ => return None,
        }
    }
    Some(Args { wt: wt?, ws: ws?, cert: cert?, key: key?, stats, capture })
}

fn fail(e: impl std::fmt::Display) -> ! {
    eprintln!("marspot-relay: {e}");
    std::process::exit(1);
}

fn main() {
    let Some(a) = args() else {
        eprintln!("usage: marspot-relay --wt <udp addr> --cert <pem> --key <pem> --ws <tcp addr> [--stats <seconds>] [--capture <file>]");
        std::process::exit(2);
    };
    let read = |p: &str| std::fs::read(p).unwrap_or_else(|e| fail(format!("{p}: {e}")));
    let mut tls = TlsConfig::server_from_pem(&read(&a.cert), &read(&a.key)).unwrap_or_else(|e| fail(e));
    tls.set_alpn(&[b"h3"]);
    let mut hub = Hub::default();
    if let Some(p) = &a.capture {
        let f = std::fs::OpenOptions::new().create(true).append(true).open(p).unwrap_or_else(|e| fail(format!("{p}: {e}")));
        hub.capture = Some(std::sync::Mutex::new(f));
    }
    let hub = Arc::new(hub);
    let mut server = Server::new();
    server.register_streaming(Box::new(Relay(Arc::clone(&hub))));
    // a studio that vanished without a word holds a connection until
    // this; a live one pings well within it
    server.set_max_connection_idle(Some(STUDIO_IDLE));
    let started = Instant::now();
    if let Some(every) = a.stats.filter(|s| *s > 0) {
        let h = Arc::clone(&hub);
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(every));
                println!("{}", h.stats.line(started.elapsed().as_secs()));
            }
        });
    }
    println!("marspot-relay: devices on {} (webtransport), studios on {} (ws-mux)", a.wt, a.ws);
    std::thread::scope(|s| {
        s.spawn(|| server.listen_ws_mux(&a.ws).unwrap_or_else(|e| fail(format!("ws-mux: {e:?}"))));
        s.spawn(|| server.listen_wt(&a.wt, &tls).unwrap_or_else(|e| fail(format!("webtransport: {e:?}"))));
    });
}
