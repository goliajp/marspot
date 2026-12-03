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
//! TLS handshake; `--per-source` sets other numbers, for a load test
//! that runs every party from one address.  With `--stats` it prints
//! its counters and memory to stdout every that many seconds; without
//! it, it keeps no clock of its own.  `--capture` appends every message
//! it forwards to a file: what the relay can see, for tests.
//!
//! The TLS front end on `--ws` must limit how many connections each of
//! its clients holds; 128, as on the relay's own ports, is plenty.  In
//! nginx that is `limit_conn_zone $binary_remote_addr zone=relay:1m;`
//! and `limit_conn relay 128;`.  Caddy has no such limit built in, so
//! the firewall in front of it does it, in nftables with a set filled
//! by `ip saddr ct count over 128`.  The relay knows only the front
//! end's address when a connection opens: it holds 4096 from there,
//! half of its 8192, and closes one that starts no call within 10
//! seconds, but a single client that fills those 4096 shuts out the
//! front end's other clients (not devices on `--wt`, of which it holds
//! 3072, or studios on `--ws-tls`).
//!
//! The relay needs 8448 open files, one for each connection it may hold
//! and 256 of its own.  It raises its soft limit to that itself, and
//! does not start when the hard limit is lower: a service file must
//! then allow it (systemd: `LimitNOFILE=8448`; launchd:
//! `HardResourceLimits` with `NumberOfFiles`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use grpcx::Server;
use grpcx_crypto::TlsConfig;
use marspot_relay::gate::{Gate, MAX_CONNECTIONS, Shares, Via, WEB_ORIGIN};
use marspot_relay::hub::Hub;
use marspot_relay::service::{Relay, admitting};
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

/// Open files the relay needs: one for each connection the gate lets
/// in, and room for its own sockets, logs and runtime.  The number is
/// in the module notes.
const FILES: libc::rlim_t = MAX_CONNECTIONS as libc::rlim_t + 256;

/// Raise the soft limit on open files to `FILES`.  The usual one (1024
/// on Linux, 256 on macOS) is far below the connection cap, and past it
/// the relay accepts nobody until a connection closes.
fn allow_open_files() {
    let mut l = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: `l` is a valid rlimit to fill
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut l) } != 0 {
        fail(format!("open files limit: {}", std::io::Error::last_os_error()));
    }
    if l.rlim_cur >= FILES {
        return;
    }
    l.rlim_cur = FILES;
    // SAFETY: `l` is a valid rlimit; past the hard limit the call fails
    if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &l) } != 0 {
        fail(format!("the relay needs {FILES} open files (hard limit {}): {}", l.rlim_max, std::io::Error::last_os_error()));
    }
}

fn main() {
    let Some(a) = args() else {
        eprintln!("usage: marspot-relay --wt <udp addr> --cert <pem> --key <pem> --ws <tcp addr> [--ws-tls <tcp addr>] [--origin <origin>]... [--per-source <c:r:w[:n:h]>] [--stats <seconds>] [--capture <file>]");
        std::process::exit(2);
    };
    allow_open_files();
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
    // a studio that vanished without a word holds a connection until
    // this; a live one pings well within it
    server.set_max_connection_idle(Some(STUDIO_IDLE));
    let (tcp, quic) = (admitting(&server, Via::Tcp, &hub), admitting(&server, Via::Quic, &hub));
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
        s.spawn(|| tcp.listen_ws_mux(&a.ws).unwrap_or_else(|e| fail(format!("ws-mux: {e:?}"))));
        if let Some(at) = &a.ws_tls {
            println!("marspot-relay: Macs on {at} (ws-mux over TLS)");
            s.spawn(|| tcp.listen_ws_mux_tls(at, &ws_tls).unwrap_or_else(|e| fail(format!("ws-mux over TLS: {e:?}"))));
        }
        s.spawn(|| quic.listen_wt(&a.wt, &tls).unwrap_or_else(|e| fail(format!("webtransport: {e:?}"))));
    });
}
