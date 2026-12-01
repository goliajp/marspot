//! `marspot-peer mail <dir> <shell pid>`: the message process.
//!
//! The shell starts it and is its owner: it ends when the shell exits,
//! and when the shell exec's a new image that does not say hello in
//! time (an older build that knows nothing of it).  While it runs, the
//! control socket `<dir>/ctl.sock` takes requests (`control`), and
//! `<dir>/mail.pid` names it (pid and start time) for the process
//! monitor.  It removes both when it ends.
//!
//! Threads: the writer (`daemon`), one accepting on the control socket
//! and one per connection, and one watching the shell.  All of them
//! sleep until something arrives.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::time::Duration;

use super::book::Book;
use super::control;
use super::daemon::{Cmd, Daemon, End, now_ms};
use super::store::RETENTION;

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

/// Serve until the shell goes or says stop.  `hello_wait`: how long a
/// new image of the shell gets ([`HELLO_WAIT`] but in tests).
pub fn run(dir: &Path, parent: i32, hello_wait: Duration) -> io::Result<End> {
    std::fs::DirBuilder::new().mode(0o700).recursive(true).create(dir)?;
    let ctl = ctl_path(dir);
    if marspot_term::uds_path::connect(&ctl).is_ok() {
        return Err(io::Error::new(io::ErrorKind::AddrInUse, format!("a message process already serves {}", ctl.display())));
    }
    let mut book = Book::open(dir, RETENTION)?;
    book.settle(now_ms())?;
    let (tx, rx) = sync_channel(CHANNEL);
    watch_parent(parent, tx.clone())?;
    // nothing answers on it: a socket file a killed process left
    let _ = std::fs::remove_file(&ctl);
    let listener = marspot_term::uds_path::bind(&ctl)?;
    std::fs::set_permissions(&ctl, std::fs::Permissions::from_mode(0o600))?;
    write_pid(dir)?;
    std::thread::Builder::new().name("mail-accept".into()).spawn(move || accept(listener, tx))?;
    let mut daemon = Daemon::new(book, parent, hello_wait.as_millis() as i64);
    let end = daemon.serve(&rx);
    let _ = std::fs::remove_file(&ctl);
    let _ = std::fs::remove_file(pid_path(dir));
    if end.is_ok() {
        daemon.book.log.snapshot(&daemon.book.mail)?;
    }
    end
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

fn accept(listener: UnixListener, tx: SyncSender<Cmd>) {
    let active = Arc::new(AtomicUsize::new(0));
    for conn in listener.incoming() {
        let Ok(mut conn) = conn else { continue };
        if active.load(Ordering::SeqCst) >= MAX_CONNS {
            let _ = conn.write_all(format!("{}\n", control::err("busy: too many connections")).as_bytes());
            continue;
        }
        active.fetch_add(1, Ordering::SeqCst);
        let (active, tx) = (active.clone(), tx.clone());
        let spawned = std::thread::Builder::new().name("mail-conn".into()).spawn(move || {
            serve_conn(conn, &tx);
            active.fetch_sub(1, Ordering::SeqCst);
        });
        if spawned.is_err() {
            continue;
        }
    }
}

fn serve_conn(conn: UnixStream, tx: &SyncSender<Cmd>) {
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
