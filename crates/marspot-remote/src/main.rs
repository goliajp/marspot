//! `marspot-remote --dir <remote dir> --control <control.sock> --listen <host:port> [--origin <web origin>]...`
//!
//! Started by the shell; ends with it.  Prints where it listens to
//! `<dir>/listen` once bound.  Listens on loopback only.

use std::io;
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use grpcx_crypto::Ed25519KeyPair;
use grpcx_crypto::e2e::{ResponderConfig, Verified};
use marspot_remote::log_gate::{Line, LogGate};
use marspot_remote::{ANSWER_WITHIN, E2E_VERSIONS, HANDSHAKE_WITHIN, HEARTBEAT, MAX_DEVICES, MAX_UNAUTHENTICATED, WRITE_WITHIN, keys, link, serve, ws};

struct Args {
    dir: PathBuf,
    control: PathBuf,
    listen: String,
    origins: Vec<String>,
}

fn args() -> Option<Args> {
    let mut a = std::env::args().skip(1);
    let (mut dir, mut control, mut listen, mut origins) = (None, None, None, Vec::new());
    while let Some(k) = a.next() {
        let v = a.next()?;
        match k.as_str() {
            "--dir" => dir = Some(PathBuf::from(v)),
            "--control" => control = Some(PathBuf::from(v)),
            "--listen" => listen = Some(v),
            "--origin" => origins.push(v),
            _ => return None,
        }
    }
    Some(Args { dir: dir?, control: control?, listen: listen?, origins })
}

/// Exit when the shell that started this process does: an execv keeps
/// the shell's pid and is no exit, so an update does not end it.
#[cfg(target_os = "linux")]
fn follow_parent() {
    // the protocol code also builds where the relay and its tests run;
    // SAFETY: prctl with an integer signal only
    unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) };
}

#[cfg(not(target_os = "linux"))]
fn follow_parent() {
    // SAFETY: getppid and kqueue take nothing and cannot fail harmfully
    let (ppid, kq) = unsafe { (libc::getppid(), libc::kqueue()) };
    if kq < 0 || ppid <= 1 {
        std::process::exit(0);
    }
    let ev = libc::kevent { ident: ppid as usize, filter: libc::EVFILT_PROC, flags: libc::EV_ADD | libc::EV_ONESHOT, fflags: libc::NOTE_EXIT, data: 0, udata: std::ptr::null_mut() };
    // SAFETY: one change registered on our own kqueue
    if unsafe { libc::kevent(kq, &ev, 1, std::ptr::null_mut(), 0, std::ptr::null()) } < 0 {
        std::process::exit(0);
    }
    let _ = std::thread::Builder::new().name("parent".into()).spawn(move || {
        // SAFETY: all zeroes is a valid kevent
        let mut out: libc::kevent = unsafe { std::mem::zeroed() };
        // SAFETY: room for one event, no timeout
        while unsafe { libc::kevent(kq, std::ptr::null(), 0, &mut out, 1, std::ptr::null()) } < 0 {}
        std::process::exit(0);
    });
}

fn main() {
    let Some(a) = args() else {
        eprintln!("usage: marspot-remote --dir <dir> --control <control.sock> --listen <host:port> [--origin <origin>]...");
        std::process::exit(2);
    };
    follow_parent();
    if let Err(e) = run(a) {
        eprintln!("marspot-remote: {e}");
        std::process::exit(1);
    }
}

fn run(a: Args) -> io::Result<()> {
    let seed = *keys::identity(&a.dir)?.seed();
    let listener = TcpListener::bind(&a.listen)?;
    let at = listener.local_addr()?;
    // devices reach the studio through the relay, which this process
    // dials out to; a listener is for the machine itself
    if !at.ip().is_loopback() {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{at} is not a loopback address")));
    }
    std::fs::write(a.dir.join("listen"), format!("{at}\n"))?;
    eprintln!("marspot-remote: listening on {at}");
    let started = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    let shared = Arc::new(Shared {
        a,
        seed,
        unauthenticated: AtomicUsize::new(0),
        devices: AtomicUsize::new(0),
        next: AtomicU64::new(started),
        gate: Mutex::new(LogGate::new(10, Duration::from_secs(60))),
    });
    for conn in listener.incoming() {
        let Ok(stream) = conn else { continue };
        if shared.unauthenticated.fetch_add(1, Ordering::AcqRel) >= MAX_UNAUTHENTICATED {
            shared.unauthenticated.fetch_sub(1, Ordering::AcqRel);
            shared.log("a connection was closed: too many are in their handshake");
            continue;
        }
        let s = Arc::clone(&shared);
        let spawned = std::thread::Builder::new().name("device".into()).spawn(move || connection(&s, stream));
        if spawned.is_err() {
            shared.unauthenticated.fetch_sub(1, Ordering::AcqRel);
        }
    }
    Ok(())
}

struct Shared {
    a: Args,
    seed: [u8; 32],
    unauthenticated: AtomicUsize,
    devices: AtomicUsize,
    next: AtomicU64,
    gate: Mutex<LogGate>,
}

impl Shared {
    /// A line about a connection that did not get in, within the gate.
    fn log(&self, what: &str) {
        let mut g = self.gate.lock().unwrap_or_else(|p| p.into_inner());
        if let Line::Write { left_out } = g.line(Instant::now()) {
            if left_out > 0 {
                eprintln!("marspot-remote: {left_out} more such lines were left out");
            }
            eprintln!("marspot-remote: {what}");
        }
    }
}

fn connection(s: &Shared, stream: TcpStream) {
    let shaken = handshake(s, stream);
    s.unauthenticated.fetch_sub(1, Ordering::AcqRel);
    let (inp, mut out, device_id, name) = match shaken {
        Ok(d) => d,
        Err(e) => return s.log(&format!("a handshake failed: {e}")),
    };
    if s.devices.fetch_add(1, Ordering::AcqRel) >= MAX_DEVICES {
        s.devices.fetch_sub(1, Ordering::AcqRel);
        out.close();
        return s.log(&format!("device {name:?} was closed on: {MAX_DEVICES} are connected"));
    }
    eprintln!("marspot-remote: device {name:?} ({}) connected", keys::hex(&device_id));
    let epoch = s.next.fetch_add(1, Ordering::Relaxed);
    serve::run(&serve::Device { control: s.a.control.clone(), epoch, name: name.clone(), heartbeat: HEARTBEAT, answer_within: ANSWER_WITHIN }, inp, out);
    s.devices.fetch_sub(1, Ordering::AcqRel);
    eprintln!("marspot-remote: device {name:?} left");
}

/// Upgrade, handshake and check the device, all by one deadline.
fn handshake(s: &Shared, stream: TcpStream) -> io::Result<(link::In, link::Out, Vec<u8>, String)> {
    let at = ws::Accept { deadline: Instant::now() + HANDSHAKE_WITHIN, write_within: WRITE_WITHIN, origins: &s.a.origins };
    let (mut r, mut w) = ws::accept(stream, &at)?;
    let identity = Ed25519KeyPair::from_seed(&s.seed).map_err(|e| io::Error::other(format!("{e:?}")))?;
    let cfg = ResponderConfig { identity, versions: E2E_VERSIONS, pairing: None, relying_party: None };
    let table = keys::Table::read(&s.a.dir);
    // the peer learns nothing of why: a closed connection for every failure
    let done = match link::respond(&mut r, &mut w, &cfg, &table) {
        Ok(d) => d,
        Err(e) => {
            w.close();
            return Err(e);
        }
    };
    let Verified::Device { device_id, .. } = &done.verified else {
        w.close();
        return Err(io::Error::other("only recorded devices connect"));
    };
    let (device_id, name) = (device_id.clone(), table.name(device_id).unwrap_or("").to_string());
    r.set_deadline(None);
    let (inp, out) = link::split(r, w, done.session)?;
    Ok((inp, out, device_id, name))
}
