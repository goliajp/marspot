//! `marspot-remote --dir <remote dir> --control <control.sock> [--relay <wss://name[:port] | host:port>] [--relay-ca <pem>] [--listen <host:port>] [--origin <web origin>]...`
//!
//! Started by the shell; ends with it.  Devices reach it through the
//! relay at `--relay`, which it dials out to: over TLS to a `wss://`
//! relay, checked against the system's roots or the one certificate in
//! `--relay-ca`; plain only to a relay on this machine
//! (`relay_target`).  `--listen` serves devices
//! directly on a loopback address as well, for tests, and writes where
//! it listens to `<dir>/listen` once bound.
//!
//! `marspot-remote pair --dir <remote dir> --relay <host:port>` opens a
//! pairing offer and prints its pairing string; `--relay` there is where
//! devices reach the relay.

use std::io;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use marspot_remote::admit::Admission;
use marspot_remote::link::{self, Sink, Source};
use marspot_remote::log_gate::{Line, LogGate};
use marspot_remote::relay_target::Target;
use marspot_remote::{ANSWER_WITHIN, HANDSHAKE_WITHIN, HEARTBEAT, MAX_DEVICES, MAX_UNAUTHENTICATED, WRITE_WITHIN, keys, pairing, relay, serve, ws};

/// The build this binary is, as in the other binaries: the updater
/// refuses a release older than the one in place by it.
#[used]
#[unsafe(no_mangle)]
pub static MARSPOT_FP_REMOTE: &str = concat!("MARSPOT_FP=", env!("MARSPOT_GIT_SHA"), "|", env!("MARSPOT_BUILD_TS"), "|END");

struct Args {
    dir: PathBuf,
    control: PathBuf,
    listen: Option<String>,
    relay: Option<String>,
    relay_ca: Option<PathBuf>,
    origins: Vec<String>,
}

fn args(argv: &[String]) -> Option<Args> {
    let mut a = argv.iter().cloned();
    let (mut dir, mut control, mut listen, mut relay, mut relay_ca, mut origins) = (None, None, None, None, None, Vec::new());
    while let Some(k) = a.next() {
        let v = a.next()?;
        match k.as_str() {
            "--dir" => dir = Some(PathBuf::from(v)),
            "--control" => control = Some(PathBuf::from(v)),
            "--listen" => listen = Some(v),
            "--relay" => relay = Some(v),
            "--relay-ca" => relay_ca = Some(PathBuf::from(v)),
            "--origin" => origins.push(v),
            _ => return None,
        }
    }
    Some(Args { dir: dir?, control: control?, listen, relay, relay_ca, origins })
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
    let ev = libc::kevent {
        ident: ppid as usize,
        filter: libc::EVFILT_PROC,
        flags: libc::EV_ADD | libc::EV_ONESHOT,
        fflags: libc::NOTE_EXIT,
        data: 0,
        udata: std::ptr::null_mut(),
    };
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

fn fail(e: impl std::fmt::Display, code: i32) -> ! {
    eprintln!("marspot-remote: {e}");
    std::process::exit(code);
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.first().map(String::as_str) == Some("pair") {
        return pair(&argv[1..]);
    }
    let Some(a) = args(&argv) else {
        fail("usage: marspot-remote --dir <dir> --control <control.sock> [--relay <wss://name[:port] | host:port>] [--relay-ca <pem>] [--listen <host:port>] [--origin <origin>]...", 2)
    };
    follow_parent();
    if let Err(e) = run(a) {
        fail(e, 1);
    }
}

fn pair(argv: &[String]) {
    let flag = |name: &str| argv.iter().position(|a| a == name).and_then(|i| argv.get(i + 1));
    let (Some(dir), Some(relay)) = (flag("--dir"), flag("--relay")) else { fail("usage: marspot-remote pair --dir <dir> --relay <host:port>", 2) };
    match pairing::offer(Path::new(dir), relay) {
        Ok(s) => println!("{s}"),
        Err(e) => fail(e, 1),
    }
}

fn run(a: Args) -> io::Result<()> {
    let seed = *keys::identity(&a.dir)?.seed();
    let started = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    let shared = Arc::new(Shared {
        admission: Admission::new(a.dir.clone(), seed),
        unauthenticated: AtomicUsize::new(0),
        devices: AtomicUsize::new(0),
        next: AtomicU64::new(started),
        gate: Mutex::new(LogGate::new(10, Duration::from_secs(60))),
        a,
    });
    let listener = shared.a.listen.as_deref().map(|at| listen(&shared.a.dir, at)).transpose()?;
    let relay_at = shared.a.relay.as_deref().and_then(|spec| match relay_setting(spec, shared.a.relay_ca.as_deref()) {
        Ok(t) => Some(t),
        Err(why) => {
            eprintln!("marspot-remote: remote.relay_refused {why}; remote access stays off");
            None
        }
    });
    if relay_at.is_none() && listener.is_none() {
        eprintln!("marspot-remote: no relay to dial and no listener: no device can reach this Mac");
    }
    if let Some((target, tls)) = relay_at {
        let dial = relay::Dial {
            target,
            tls,
            dir: shared.a.dir.clone(),
            route_key: keys::route_key(&seed)?,
            handshake_within: HANDSHAKE_WITHIN,
            write_within: WRITE_WITHIN,
        };
        let s = Arc::clone(&shared);
        std::thread::Builder::new().name("relay".into()).spawn(move || {
            relay::run(&dial, move |r, w| {
                if s.enter() {
                    connection(&s, r, w);
                }
            })
        })?;
    }
    let Some(listener) = listener else {
        // the relay thread does the work; the process ends with the shell
        loop {
            std::thread::park();
        }
    };
    for conn in listener.incoming() {
        let Ok(stream) = conn else { continue };
        if !shared.enter() {
            continue;
        }
        let s = Arc::clone(&shared);
        let spawned = std::thread::Builder::new().name("device".into()).spawn(move || {
            let at = ws::Accept { deadline: Instant::now() + HANDSHAKE_WITHIN, write_within: WRITE_WITHIN, origins: &s.a.origins };
            match ws::accept(stream, &at) {
                Ok((r, w)) => connection(&s, r, w),
                Err(e) => {
                    s.unauthenticated.fetch_sub(1, Ordering::AcqRel);
                    s.log(&format!("a handshake failed: {e}"));
                }
            }
        });
        if spawned.is_err() {
            shared.unauthenticated.fetch_sub(1, Ordering::AcqRel);
        }
    }
    Ok(())
}

/// The relay of the setting and the TLS it needs.  A plain relay is
/// checked now as well as on every try, so one elsewhere leaves remote
/// access off with a log line instead of failing quietly forever.
fn relay_setting(spec: &str, ca: Option<&Path>) -> Result<(Target, Option<grpcx_crypto::TlsConfig>), String> {
    let target = Target::parse(spec)?;
    if let Target::Plain { .. } = target {
        target.resolve()?;
    }
    let tls = target.tls(ca)?;
    Ok((target, tls))
}

fn listen(dir: &Path, at: &str) -> io::Result<TcpListener> {
    let listener = TcpListener::bind(at)?;
    let at = listener.local_addr()?;
    // devices reach the studio through the relay; a listener is for the
    // machine itself
    if !at.ip().is_loopback() {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{at} is not a loopback address")));
    }
    std::fs::write(dir.join("listen"), format!("{at}\n"))?;
    eprintln!("marspot-remote: listening on {at}");
    Ok(listener)
}

struct Shared {
    a: Args,
    admission: Admission,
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

    /// Take a place among the connections in their handshake: an
    /// unauthenticated peer holds no device slot, and only a few of these.
    fn enter(&self) -> bool {
        if self.unauthenticated.fetch_add(1, Ordering::AcqRel) >= MAX_UNAUTHENTICATED {
            self.unauthenticated.fetch_sub(1, Ordering::AcqRel);
            self.log("a connection was closed: too many are in their handshake");
            return false;
        }
        true
    }
}

/// Handshake on a carrier (a direct WebSocket or a relayed call), then
/// serve the device until it leaves.
fn connection(s: &Shared, mut r: impl Source + 'static, mut w: impl Sink + 'static) {
    let got = s.admission.admit(&mut r, &mut w);
    s.unauthenticated.fetch_sub(1, Ordering::AcqRel);
    let adm = match got {
        Ok(a) => a,
        Err(e) => return s.log(&format!("a handshake failed: {e}")),
    };
    let (inp, mut out) = match link::split(r, w, adm.session) {
        Ok(h) => h,
        Err(e) => return s.log(&format!("a session would not start: {e}")),
    };
    let name = adm.name;
    if s.devices.fetch_add(1, Ordering::AcqRel) >= MAX_DEVICES {
        s.devices.fetch_sub(1, Ordering::AcqRel);
        out.close();
        return s.log(&format!("device {name:?} was closed on: {MAX_DEVICES} are connected"));
    }
    eprintln!("marspot-remote: device {name:?} ({}) connected ({})", keys::hex(&adm.device_id), adm.how);
    let epoch = s.next.fetch_add(1, Ordering::Relaxed);
    serve::run(&serve::Device { control: s.a.control.clone(), epoch, name: name.clone(), heartbeat: HEARTBEAT, answer_within: ANSWER_WITHIN }, inp, out);
    s.devices.fetch_sub(1, Ordering::AcqRel);
    eprintln!("marspot-remote: device {name:?} left");
}
