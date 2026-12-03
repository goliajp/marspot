//! `marspot-relay --wt <udp host:port> --cert <pem> --key <pem> --ws <tcp host:port> [--ws-tls <tcp host:port>] [--origin <web origin>]... [--per-source <calls/min>:<routes>:<waiting>[:<connections>:<handshakes/min>]] [--stats <seconds>] [--capture <file>]`
//!
//! Serves devices over WebTransport (`--wt`, at grpcx's WebTransport
//! path) and studios over the grpcx WebSocket mux: plain on `--ws`,
//! for a TLS front end on the same machine to forward to (its
//! `X-Forwarded-For` names the source), and over TLS with the same
//! certificate on `--ws-tls`.  A call from a web page is let in only
//! from an `--origin` (default `https://app.marspot.com`).  One source
//! address opens 30 calls a minute, holds 64 routes and 16 waiting
//! devices, and holds 128 connections and opens 60 a minute, each a
//! TLS handshake (a local front end's connections count only toward
//! the relay's 8192); `--per-source` sets other numbers, for a load
//! test that runs every party from one address.  With `--stats` it
//! prints its counters and memory to stdout every that many seconds;
//! without it, it keeps no clock of its own.  `--capture` appends every
//! message it forwards to a file: what the relay can see, for tests.

use std::sync::Arc;
use std::time::{Duration, Instant};

use grpcx::Server;
use grpcx_crypto::TlsConfig;
use marspot_relay::gate::{Gate, Shares, WEB_ORIGIN};
use marspot_relay::hub::Hub;
use marspot_relay::service::{Relay, admit_connections};
use marspot_relay::STUDIO_IDLE;

struct Args {
    wt: String,
    ws: String,
    ws_tls: Option<String>,
    origins: Vec<String>,
    shares: Option<Shares>,
    cert: String,
    key: String,
    stats: Option<u64>,
    capture: Option<String>,
}

fn args() -> Option<Args> {
    let mut a = std::env::args().skip(1);
    let (mut wt, mut ws, mut cert, mut key, mut stats, mut capture) = (None, None, None, None, None, None);
    let (mut ws_tls, mut origins, mut shares) = (None, Vec::new(), None);
    while let Some(k) = a.next() {
        let v = a.next()?;
        match k.as_str() {
            "--wt" => wt = Some(v),
            "--ws" => ws = Some(v),
            "--ws-tls" => ws_tls = Some(v),
            "--origin" => origins.push(v),
            "--per-source" => shares = Some(Shares::parse(&v)?),
            "--cert" => cert = Some(v),
            "--key" => key = Some(v),
            "--stats" => stats = Some(v.parse().ok()?),
            "--capture" => capture = Some(v),
            _ => return None,
        }
    }
    Some(Args { wt: wt?, ws: ws?, ws_tls, origins, shares, cert: cert?, key: key?, stats, capture })
}

fn fail(e: impl std::fmt::Display) -> ! {
    eprintln!("marspot-relay: {e}");
    std::process::exit(1);
}

fn main() {
    let Some(a) = args() else {
        eprintln!("usage: marspot-relay --wt <udp addr> --cert <pem> --key <pem> --ws <tcp addr> [--ws-tls <tcp addr>] [--origin <origin>]... [--per-source <c:r:w[:n:h]>] [--stats <seconds>] [--capture <file>]");
        std::process::exit(2);
    };
    let read = |p: &str| std::fs::read(p).unwrap_or_else(|e| fail(format!("{p}: {e}")));
    let mut tls = TlsConfig::server_from_pem(&read(&a.cert), &read(&a.key)).unwrap_or_else(|e| fail(e));
    let mut ws_tls = tls.clone();
    tls.set_alpn(&[b"h3"]);
    ws_tls.set_alpn(&[b"http/1.1"]);
    let mut hub = Hub::default();
    let origins = if a.origins.is_empty() { vec![WEB_ORIGIN.to_string()] } else { a.origins.clone() };
    hub.gate = Gate::new(origins, a.shares.unwrap_or_default());
    if let Some(p) = &a.capture {
        let f = std::fs::OpenOptions::new().create(true).append(true).open(p).unwrap_or_else(|e| fail(format!("{p}: {e}")));
        hub.capture = Some(std::sync::Mutex::new(f));
    }
    let hub = Arc::new(hub);
    let mut server = Server::new();
    server.register_streaming(Box::new(Relay(Arc::clone(&hub))));
    admit_connections(&mut server, &hub);
    // a studio that vanished without a word holds a connection until
    // this; a live one pings well within it
    server.set_max_connection_idle(Some(STUDIO_IDLE));
    let started = Instant::now();
    if let Some(every) = a.stats.filter(|s| *s > 0) {
        let h = Arc::clone(&hub);
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(every));
                println!("{}", h.stats_line(started.elapsed().as_secs()));
            }
        });
    }
    println!("marspot-relay: devices on {} (webtransport), Macs on {} (ws-mux)", a.wt, a.ws);
    std::thread::scope(|s| {
        s.spawn(|| server.listen_ws_mux(&a.ws).unwrap_or_else(|e| fail(format!("ws-mux: {e:?}"))));
        if let Some(at) = &a.ws_tls {
            println!("marspot-relay: Macs on {at} (ws-mux over TLS)");
            s.spawn(|| server.listen_ws_mux_tls(at, &ws_tls).unwrap_or_else(|e| fail(format!("ws-mux over TLS: {e:?}"))));
        }
        s.spawn(|| server.listen_wt(&a.wt, &tls).unwrap_or_else(|e| fail(format!("webtransport: {e:?}"))));
    });
}
