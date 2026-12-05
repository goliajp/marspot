//! `marspot-mail <dir> <shell pid>`: the message process.
//!
//! The shell starts it and is its owner: it ends when the shell exits,
//! and when the shell exec's a new image that does not say hello in
//! time (an older build that knows nothing of it).  While it runs, the
//! control socket `<dir>/ctl.sock` takes requests (`control`), and
//! `<dir>/mail.pid` names it (pid and start time) for the process
//! monitor.  It removes both when it ends.
//!
//! One process writes a record: it holds an exclusive lock on
//! `<dir>/mail.lock` from before it reads the record until it has
//! written its last byte, so a second one started for the same
//! directory goes before touching anything.
//!
//! Threads: the writer (`daemon`), one accepting on the control socket
//! and one per connection, and one watching the shell; for each relay
//! and each pane address one accepting and one per connection
//! (`side`).  All of them sleep until something arrives.
//!
//! The relays end with it, unless it stops to hand them over.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::fs::File;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use marspot_chan::{SyncSender, sync_channel};
use std::time::Duration;

use super::book::Book;
use super::budget::{Budget, MAX_HELD_BYTES};
use super::control;
use super::daemon::{Cmd, Daemon, End, now_ms};
use super::control::Request;
use super::courier::Courier;
use super::pane_box::Submitter;
use super::post::{Inform, Post};
use super::turns::Turns;
use super::relays::Relays;
use super::side::Side;
use super::store::{RETENTION, Retention};

/// What a hello answer carries and means; a shell that expects
/// another stops this process and starts its own.
pub const PROTO: i64 = 1;

/// How long a new image of the shell gets to say hello.
pub const HELLO_WAIT: Duration = Duration::from_secs(30);
/// Requests waiting for the writer.
const CHANNEL: usize = 64;
/// Connections served at once.
const MAX_CONNS: usize = 8;
const IO_TIMEOUT: Duration = Duration::from_secs(30);

pub fn ctl_path(dir: &Path) -> PathBuf {
    dir.join("ctl.sock")
}

pub fn pid_path(dir: &Path) -> PathBuf {
    dir.join("mail.pid")
}

/// Where a reporter leaves what it could not tell the process.
pub fn outbox_path(dir: &Path) -> PathBuf {
    dir.join("outbox.jsonl")
}

/// Serve until the shell goes or says stop.  `hello_wait`: how long a
/// new image of the shell gets ([`HELLO_WAIT`] but in tests).
pub fn run(dir: &Path, parent: i32, hello_wait: Duration) -> io::Result<End> {
    std::fs::DirBuilder::new().mode(0o700).recursive(true).create(dir)?;
    let _lock = lock(dir)?;
    let ctl = ctl_path(dir);
    // a test fills the store with one message instead of hundreds of
    // synced writes
    let body_cap = std::env::var("MARSPOT_TEST_MAIL_BODY_CAP_BYTES").ok().and_then(|v| v.parse().ok()).unwrap_or(RETENTION.body_cap);
    let mut book = Book::open(dir, Retention { body_cap, ..RETENTION })?;
    book.settle(now_ms())?;
    let (tx, rx) = sync_channel(CHANNEL);
    watch_parent(parent, tx.clone())?;
    let bin = std::env::current_exe()?;
    let cap = std::env::var("MARSPOT_TEST_MAIL_BUDGET_BYTES").ok().and_then(|v| v.parse().ok()).unwrap_or(MAX_HELD_BYTES);
    let budget = Arc::new(Budget::new(cap));
    let submit: Submitter = {
        let tx = tx.clone();
        Arc::new(move |s| {
            let (reply_tx, reply_rx) = sync_channel(1);
            tx.send(Cmd::Submit(s, reply_tx)).map_err(|_| "the recipient's marspot is stopping".to_string())?;
            reply_rx.recv().map_err(|_| "the recipient's marspot is stopping".to_string())?
        })
    };
    let inform: Inform = {
        let tx = tx.clone();
        Arc::new(move |i| drop(tx.send(Cmd::Input(i))))
    };
    let courier = Courier::start(inform.clone())?;
    let side = Arc::new(Side { relays: Relays::load(dir.join("relays"), bin, budget)?, post: Post::load(dir, submit, inform) });
    // nothing answers on it: a socket file a killed process left
    let _ = std::fs::remove_file(&ctl);
    let listener = marspot_term::uds_path::bind(&ctl)?;
    std::fs::set_permissions(&ctl, std::fs::Permissions::from_mode(0o600))?;
    write_pid(dir)?;
    let closing = Arc::new(AtomicBool::new(false));
    let accepting = {
        let (closing, side) = (closing.clone(), side.clone());
        std::thread::Builder::new().name("mail-accept".into()).spawn(move || accept(listener, tx, &side, &closing))?
    };
    let mut daemon = Daemon::new(book, parent, hello_wait.as_millis() as i64);
    daemon.clock = Some(side.post.clone());
    daemon.courier = Some(courier);
    daemon.turns = Some(Turns::load(dir));
    daemon.outbox = Some(outbox_path(dir));
    let end = daemon.serve(&rx);
    // no request is taken from here on; the lock goes last
    closing.store(true, Ordering::SeqCst);
    if marspot_term::uds_path::connect(&ctl).is_ok() {
        let _ = accepting.join();
    }
    drop(rx);
    side.post.close_all();
    match end {
        Ok(End::HandedOver) => side.relays.hand_over(),
        _ => side.relays.close_all(),
    }
    let snap = match end {
        Ok(_) => daemon.book.log.snapshot(&daemon.book.mail),
        Err(_) => Ok(()),
    };
    let _ = std::fs::remove_file(&ctl);
    let _ = std::fs::remove_file(pid_path(dir));
    snap?;
    end
}

/// The record's lock, held while the returned file is open.
fn lock(dir: &Path) -> io::Result<File> {
    let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).mode(0o600).open(dir.join("mail.lock"))?;
    // SAFETY: a lock request on a descriptor this function owns.
    if unsafe { marspot_sys::flock(f.as_raw_fd(), marspot_sys::LOCK_EX | marspot_sys::LOCK_NB) } != 0 {
        let e = io::Error::last_os_error();
        if e.kind() == io::ErrorKind::WouldBlock {
            return Err(io::Error::new(io::ErrorKind::AddrInUse, format!("a message process already serves {}", dir.display())));
        }
        return Err(e);
    }
    Ok(f)
}

/// What names the binary at `path`: a new build installed there is a
/// new file, so this changes with it.
pub fn exe_id(path: &Path) -> Option<String> {
    let m = std::fs::metadata(path).ok()?;
    Some(format!("{}:{}:{}:{}", m.dev(), m.ino(), m.size(), m.mtime_nsec() + m.mtime() * 1_000_000_000))
}

#[cfg(target_os = "macos")]
fn watch_parent(parent: i32, tx: SyncSender<Cmd>) -> io::Result<()> {
    super::watch::start(parent, tx, Cmd::Parent)
}

#[cfg(not(target_os = "macos"))]
fn watch_parent(_parent: i32, _tx: SyncSender<Cmd>) -> io::Result<()> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "the message process runs on macOS only"))
}

/// `<pid> <start in µs>`: the pid alone could name a later process.
fn write_pid(dir: &Path) -> io::Result<()> {
    let pid = std::process::id() as i32;
    let start = marspot_proc::proc_id(pid).map_or(0, |p| p.start_us);
    let tmp = dir.join(".mail.pid.tmp");
    std::fs::write(&tmp, format!("{pid} {start}\n"))?;
    std::fs::rename(&tmp, pid_path(dir))
}

fn accept(listener: UnixListener, tx: SyncSender<Cmd>, side: &Arc<Side>, closing: &AtomicBool) {
    let active = Arc::new(AtomicUsize::new(0));
    for conn in marspot_term::exec_lock::incoming(&listener) {
        if closing.load(Ordering::SeqCst) {
            return;
        }
        let Ok(mut conn) = conn else { continue };
        if active.load(Ordering::SeqCst) >= MAX_CONNS {
            let _ = conn.write_all(format!("{}\n", control::err("busy: too many connections")).as_bytes());
            continue;
        }
        active.fetch_add(1, Ordering::SeqCst);
        let (active, tx, side) = (active.clone(), tx.clone(), side.clone());
        let spawned = std::thread::Builder::new().name("mail-conn".into()).spawn(move || {
            serve_conn(conn, &tx, &side);
            active.fetch_sub(1, Ordering::SeqCst);
        });
        if spawned.is_err() {
            continue;
        }
    }
}

fn serve_conn(conn: UnixStream, tx: &SyncSender<Cmd>, side: &Side) {
    let _ = conn.set_read_timeout(Some(IO_TIMEOUT));
    let _ = conn.set_write_timeout(Some(IO_TIMEOUT));
    let Ok(mut out) = conn.try_clone() else { return };
    let mut reader = BufReader::new((&conn).take(0));
    let mut line = String::new();
    loop {
        line.clear();
        reader.get_mut().set_limit(crate::frame::MAX_LINE as u64 * 2 + 1);
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let answer = match control::parse(line.trim_end()) {
            Err(e) => control::err(&e),
            Ok(Request::Side(req)) => side.answer(req),
            Ok(req) => {
                let (reply_tx, reply_rx) = sync_channel(1);
                if tx.send(Cmd::Req(req, reply_tx)).is_err() {
                    return;
                }
                match reply_rx.recv() {
                    Ok(a) => a,
                    Err(_) => return,
                }
            }
        };
        if out.write_all(answer.as_bytes()).and_then(|()| out.write_all(b"\n")).is_err() {
            return;
        }
    }
}
