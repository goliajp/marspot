//! `marspot-relay-soak <wt addr> <ws addr> <cert pem> <devices> <seconds> [<new sources per second>]`
//!
//! Load for the relay's soak.  One studio registers and echoes every
//! message of every device it joins; `devices` devices keep sending
//! messages of 64 bytes to 16 KiB and check each echo, and every device
//! ends its call after a few hundred messages and opens a new one, so
//! sessions come and go all the time.  Next to that load, `edges` keeps
//! taking the relay's other paths: refusals, waits that end without a
//! join, the size cap's cut and a device that does not read.  With a
//! rate of new sources, `sources` makes device calls from that many new
//! addresses a second, past the relay's source cap; they must be local
//! to this machine, as `bin/soak-relay.sh` makes them.  Prints a
//! progress line every 30 seconds and exits non-zero on the first wrong
//! echo or answer.

#[path = "soak/edges.rs"]
mod edges;
#[path = "soak/sources.rs"]
mod sources;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use grpcx::Metadata;
use grpcx_crypto::{Ed25519KeyPair, TlsConfig};
use marspot_relay::wt_client::{DeviceCall, Event};
use marspot_remote::studio_link::{StudioLink, recv_within, send_within};
use marspot_remote_proto::relay as rp;

fn fail(e: impl std::fmt::Display) -> ! {
    eprintln!("soak: {e}");
    std::process::exit(1);
}

fn studio(link: Arc<StudioLink>) {
    while let Ok(Some((session, token))) = link.next_arrival() {
        let Ok((tx, rx)) = link.accept(session, &token) else {
            continue;
        };
        std::thread::spawn(move || {
            while let Ok(Some(m)) = recv_within(&rx, Duration::from_secs(60)) {
                if send_within(&tx, &m, Duration::from_secs(10)).is_err() {
                    break;
                }
            }
        });
    }
    fail("the relay ended the studio's call");
}

fn device(addr: &str, tls: &TlsConfig, route: &str, seed: u64, until: Instant, sent: &AtomicU64) {
    let md = Metadata { headers: vec![(rp::ROUTE.into(), route.as_bytes().to_vec())] };
    let mut x = seed;
    while Instant::now() < until {
        let call = DeviceCall::open(addr, tls, "localhost", rp::SERVICE, rp::DEVICE, &md).unwrap_or_else(|e| fail(e));
        for _ in 0..300 {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let len = 64 + (x >> 33) as usize % (16 * 1024);
            // a link message: the relay reads the kind byte of what the
            // studio sends, and a refusal kind would end the session
            let m: Vec<u8> = std::iter::once(rp::LINK_DATA).chain((1..len).map(|i| (x >> (i % 56)) as u8)).collect();
            call.send(&m).unwrap_or_else(|e| fail(e));
            match call.recv(Duration::from_secs(30)) {
                Ok(Event::Message(back)) if back == m => {}
                Ok(Event::Message(_)) => fail(format!("device {seed}: an echo that differs")),
                Ok(Event::End(st)) => fail(format!("device {seed}: the call ended: {:?} {}", st.code, st.message)),
                Err(e) => fail(format!("device {seed}: no echo: {e}")),
            }
            sent.fetch_add(len as u64, Ordering::Relaxed);
            if Instant::now() >= until {
                break;
            }
        }
        call.close();
    }
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let (a, rate) = match a.as_slice() {
        [head @ .., rate] if a.len() == 6 => (head, rate.parse::<u32>().unwrap_or_else(|e| fail(e))),
        _ => (a.as_slice(), 0),
    };
    let [wt, ws, cert, devices, seconds] = a else { fail("usage: marspot-relay-soak <wt addr> <ws addr> <cert pem> <devices> <seconds> [<new sources per second>]") };
    let devices: u64 = devices.parse().unwrap_or_else(|e| fail(e));
    let until = Instant::now() + Duration::from_secs(seconds.parse().unwrap_or_else(|e| fail(e)));
    let pem = std::fs::read(cert).unwrap_or_else(|e| fail(e));
    let mut tls = TlsConfig::client();
    let der = grpcx_crypto::pem::certificates(&pem).unwrap_or_else(|e| fail(format!("{e:?}")));
    tls.add_root_cert(&der[0]).unwrap_or_else(|e| fail(format!("{e:?}")));
    tls.set_alpn(&[b"h3"]);
    let key = Ed25519KeyPair::generate().unwrap_or_else(|e| fail(format!("{e:?}")));
    let link = Arc::new(StudioLink::connect(ws, &key, Duration::from_secs(240)).unwrap_or_else(|e| fail(e)));
    let route = rp::hex(&link.route());
    std::thread::spawn(move || studio(link));
    let lazy_key = Ed25519KeyPair::generate().unwrap_or_else(|e| fail(format!("{e:?}")));
    let lazy = StudioLink::connect(ws, &lazy_key, Duration::from_secs(240)).unwrap_or_else(|e| fail(e));
    let lazy_route = rp::hex(&lazy.route());
    std::thread::spawn(move || edges::lazy_studio(lazy));
    let seen = Arc::new(edges::Seen::default());
    let edge_worker = {
        let (wt, tls, echo, seen) = (wt.clone(), tls.clone(), route.clone(), Arc::clone(&seen));
        std::thread::spawn(move || edges::run(&edges::Edges { wt: &wt, tls: &tls, echo: &echo, lazy: &lazy_route, seen: &seen }, until))
    };
    let new_sources = Arc::new(AtomicU64::new(0));
    let source_worker = (rate > 0).then(|| {
        let (wt, tls, calls) = (wt.clone(), tls.clone(), Arc::clone(&new_sources));
        std::thread::spawn(move || sources::run(&wt, &tls, rate, until, &calls))
    });
    let sent = Arc::new(AtomicU64::new(0));
    let started = Instant::now();
    let workers: Vec<_> = (0..devices)
        .map(|i| {
            let (wt, tls, route, sent) = (wt.clone(), tls.clone(), route.clone(), Arc::clone(&sent));
            std::thread::spawn(move || device(&wt, &tls, &route, i + 1, until, &sent))
        })
        .collect();
    while Instant::now() < until {
        std::thread::sleep(Duration::from_secs(30).min(until.saturating_duration_since(Instant::now())));
        let (t, echoed, from_new) = (started.elapsed().as_secs(), sent.load(Ordering::Relaxed), new_sources.load(Ordering::Relaxed));
        println!("soak t={t}s echoed_bytes={echoed} {} new_source_calls={from_new}", seen.line());
    }
    for w in workers {
        let _ = w.join();
    }
    let _ = edge_worker.join();
    if let Some(w) = source_worker {
        let _ = w.join();
    }
    let (echoed, from_new) = (sent.load(Ordering::Relaxed), new_sources.load(Ordering::Relaxed));
    println!("soak done echoed_bytes={echoed} {} new_source_calls={from_new}", seen.line());
}
