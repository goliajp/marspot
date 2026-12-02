//! `marspot-remote --dir <remote dir> --control <control.sock> --listen <host:port>`
//!
//! Started by the shell; ends with it.  Prints where it listens to
//! `<dir>/listen` once bound.

use std::io;
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use grpcx_crypto::Ed25519KeyPair;
use grpcx_crypto::e2e::{ResponderConfig, Verified};
use marspot_remote::{E2E_VERSIONS, MAX_DEVICES, keys, link, serve, ws};

struct Args {
    dir: PathBuf,
    control: PathBuf,
    listen: String,
}

fn args() -> Option<Args> {
    let mut a = std::env::args().skip(1);
    let (mut dir, mut control, mut listen) = (None, None, None);
    while let Some(k) = a.next() {
        let v = a.next()?;
        match k.as_str() {
            "--dir" => dir = Some(PathBuf::from(v)),
            "--control" => control = Some(PathBuf::from(v)),
            "--listen" => listen = Some(v),
            _ => return None,
        }
    }
    Some(Args { dir: dir?, control: control?, listen: listen? })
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
        eprintln!("usage: marspot-remote --dir <dir> --control <control.sock> --listen <host:port>");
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
    std::fs::write(a.dir.join("listen"), format!("{}\n", listener.local_addr()?))?;
    eprintln!("marspot-remote: listening on {}", listener.local_addr()?);
    let a = Arc::new(a);
    let active = Arc::new(AtomicUsize::new(0));
    let started = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    let next = Arc::new(AtomicU64::new(started));
    for conn in listener.incoming() {
        let Ok(stream) = conn else { continue };
        if active.fetch_add(1, Ordering::AcqRel) >= MAX_DEVICES {
            active.fetch_sub(1, Ordering::AcqRel);
            continue;
        }
        let (a, held, epoch) = (Arc::clone(&a), Arc::clone(&active), next.fetch_add(1, Ordering::Relaxed));
        let spawned = std::thread::Builder::new().name("device".into()).spawn(move || {
            if let Err(e) = device(&a, stream, seed, epoch) {
                eprintln!("marspot-remote: a connection ended: {e}");
            }
            held.fetch_sub(1, Ordering::AcqRel);
        });
        if spawned.is_err() {
            active.fetch_sub(1, Ordering::AcqRel);
        }
    }
    Ok(())
}

fn device(a: &Args, stream: TcpStream, seed: [u8; 32], epoch: u64) -> io::Result<()> {
    let (mut r, mut w) = ws::accept(stream)?;
    let identity = Ed25519KeyPair::from_seed(&seed).map_err(|e| io::Error::other(format!("{e:?}")))?;
    let cfg = ResponderConfig { identity, versions: E2E_VERSIONS, pairing: None, relying_party: None };
    let table = keys::Table::read(&a.dir);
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
    let name = table.name(device_id).unwrap_or("").to_string();
    eprintln!("marspot-remote: device {name:?} ({}) connected", keys::hex(device_id));
    let (inp, out) = link::split(r, w, done.session)?;
    serve::run(&serve::Device { control: a.control.clone(), epoch, name: name.clone() }, inp, out);
    eprintln!("marspot-remote: device {name:?} left");
    Ok(())
}
