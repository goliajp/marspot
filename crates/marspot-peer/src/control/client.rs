//! The asking side of the control socket, for the command line and the
//! MCP tools.
//!
//! Retries are limited to what cannot do anything twice: an app that
//! cannot be reached, or a core that is restarting, is asked again for
//! up to [`RETRY_FOR`]; a connection lost after a request went out is
//! asked again only for a read.  Sending `pane.open` twice could open
//! two panes.

use std::io::{BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::{ErrorCode, LineRead, Op, Request, Response, read_line, socket_path};
use crate::wake::{self, Ready};

pub const RETRY_FOR: Duration = Duration::from_secs(3);
const RETRY_STEP: Duration = Duration::from_millis(200);

#[derive(Debug, PartialEq)]
pub enum CallError {
    /// No app answered on the socket.
    Unreachable(String),
    /// The connection went after the request was sent: it may have been
    /// carried out.
    Lost,
}

/// How long `marspot-peer run` waits to hear the app took its report:
/// its caller waits on it after the command ended, and an app that does
/// not answer lets the count expire anyway.
const DONE_WITHIN: Duration = Duration::from_secs(1);

/// How long to wait for the answer to `op`: its own deadline and some.
fn answer_within(op: &Op) -> Duration {
    let wait = match op {
        Op::AccountDone { .. } => return DONE_WITHIN,
        Op::Run(r) => r.timeout_s,
        Op::Read(r) if r.wait.is_some() => r.timeout_s,
        Op::HelperStart(_) => 30,
        Op::ResetClaim(_) => super::cli_reset::CLAIM_WITHIN_S,
        _ => 0,
    };
    Duration::from_secs(u64::from(wait) + 30)
}

/// Ends a call from another thread: the call stops waiting on the
/// connection it has open, closes it, and opens no other.  The app ends
/// a wait whose caller closed its connection.
///
/// Each wait polls the connection and one end of a socket pair whose
/// other end is held here; `cancel` closes that end (see `crate::wake`).
#[derive(Default)]
pub struct Cancel(Mutex<(bool, Option<UnixStream>)>);

impl Cancel {
    pub fn cancel(&self) {
        let mut g = self.0.lock().unwrap();
        g.0 = true;
        drop(g.1.take());
    }

    /// A socket that reads as ended once cancelled; Ok(None) when it is
    /// already.
    fn arm(&self) -> std::io::Result<Option<UnixStream>> {
        let (held, mine) = marspot_term::exec_lock::pair()?;
        let mut g = self.0.lock().unwrap();
        if g.0 {
            return Ok(None);
        }
        g.1 = Some(held);
        Ok(Some(mine))
    }

    /// [`Cancel::arm`]; None too when no socket could be made.
    pub(crate) fn watch(&self) -> Option<UnixStream> {
        self.arm().ok().flatten()
    }
}

/// The call's connection, every read and write of which waits on the
/// connection and the cancel together, until one deadline.
struct Endable<'a> {
    s: &'a UnixStream,
    wake: &'a UnixStream,
    until: Instant,
}

impl Endable<'_> {
    fn ready(&self, events: marspot_sys::c_short) -> std::io::Result<()> {
        match wake::wait(self.s.as_raw_fd(), events, self.wake.as_raw_fd(), Some(self.until))? {
            Ready::Fd => Ok(()),
            Ready::Woken => Err(wake::woken()),
            Ready::TimedOut => Err(std::io::ErrorKind::TimedOut.into()),
        }
    }

    fn retried<T>(&self, events: marspot_sys::c_short, mut op: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
        loop {
            self.ready(events)?;
            match op() {
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                r => return r,
            }
        }
    }
}

impl Read for Endable<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let s = self.s;
        self.retried(wake::READ, || (&*s).read(buf))
    }
}

impl Write for Endable<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let s = self.s;
        self.retried(wake::WRITE, || (&*s).write(buf))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn once(path: &Path, req: &Request, line: &str, cancel: &Cancel) -> Result<Response, Attempt> {
    let s = marspot_term::uds_path::connect(path).map_err(|e| Attempt::Connect(e.to_string()))?;
    let Some(wake) = cancel.arm().map_err(|e| Attempt::Connect(e.to_string()))? else {
        return Err(Attempt::Cancelled);
    };
    s.set_nonblocking(true).map_err(|e| Attempt::Connect(e.to_string()))?;
    let mut c = Endable { s: &s, wake: &wake, until: Instant::now() + answer_within(&req.op) };
    c.write_all(line.as_bytes()).map_err(|_| Attempt::Lost)?;
    let mut r = BufReader::new(c);
    match read_line(&mut r) {
        Ok(LineRead::Line(l)) => Response::parse(&l).map_err(|_| Attempt::Lost),
        _ => Err(Attempt::Lost),
    }
}

enum Attempt {
    Connect(String),
    Lost,
    Cancelled,
}

/// Send `req` and wait for its answer, retrying as the module says.
pub fn call(req: &Request) -> Result<Response, CallError> {
    call_at(&socket_path(), req)
}

pub fn call_at(path: &Path, req: &Request) -> Result<Response, CallError> {
    call_cancellable(path, req, &Cancel::default())
}

/// [`call_at`], ended early by `cancel`; a cancelled call is [`CallError::Lost`].
pub fn call_cancellable(path: &Path, req: &Request, cancel: &Cancel) -> Result<Response, CallError> {
    if path == Path::new(super::DISABLED_SOCKET) {
        return Err(CallError::Unreachable("control is disabled for this session: its host started it without control".into()));
    }
    let line = format!("{}\n", req.to_json());
    let until = Instant::now() + RETRY_FOR;
    loop {
        let pause = match once(path, req, &line, cancel) {
            Ok(Response::Err(r)) if r.code == ErrorCode::CoreRestarting && Instant::now() < until => {
                Duration::from_millis(r.retry_after_ms.unwrap_or(200)).min(RETRY_STEP * 5)
            }
            Ok(resp) => return Ok(resp),
            Err(Attempt::Connect(e)) if Instant::now() >= until => return Err(CallError::Unreachable(e)),
            Err(Attempt::Connect(_)) => RETRY_STEP,
            Err(Attempt::Lost) if req.op.is_read_only() && Instant::now() < until => RETRY_STEP,
            Err(Attempt::Lost | Attempt::Cancelled) => return Err(CallError::Lost),
        };
        std::thread::sleep(pause.min(until.saturating_duration_since(Instant::now())).max(Duration::from_millis(10)));
    }
}

#[cfg(test)]
mod pane_control_tests {
    use super::*;
    use std::io::BufRead;
    use std::os::unix::net::UnixListener;

    fn sock(tag: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("mpc-{tag}-{}.sock", crate::rand::hex(16)))
    }

    #[test]
    fn a_disabled_control_is_refused_at_once() {
        let t = Instant::now();
        let e = call_at(Path::new(crate::control::DISABLED_SOCKET), &Request { op: Op::List, caller_thread: None }).unwrap_err();
        assert!(matches!(&e, CallError::Unreachable(m) if m.contains("control is disabled for this session")), "{e:?}");
        assert!(t.elapsed() < RETRY_FOR);
    }

    #[test]
    fn pane_control_unreachable_after_retrying() {
        let t = Instant::now();
        let e = call_at(&sock("none"), &Request { op: Op::List, caller_thread: None }).unwrap_err();
        assert!(matches!(e, CallError::Unreachable(_)));
        assert!(t.elapsed() >= RETRY_FOR);
    }

    /// A server that hangs up on the first request and answers the next.
    fn flaky(path: &Path) -> std::thread::JoinHandle<usize> {
        let l = UnixListener::bind(path).unwrap();
        std::thread::spawn(move || {
            let mut seen = 0;
            for conn in l.incoming().take(2) {
                let mut c = conn.unwrap();
                let mut line = String::new();
                BufReader::new(&c).read_line(&mut line).unwrap();
                seen += 1;
                if seen == 2 {
                    c.write_all(b"{\"ok\":true,\"result\":{}}\n").unwrap();
                }
            }
            seen
        })
    }

    #[test]
    fn pane_control_a_lost_read_is_asked_again() {
        let p = sock("read");
        let h = flaky(&p);
        let r = call_at(&p, &Request { op: Op::List, caller_thread: None }).unwrap();
        assert!(matches!(r, Response::Ok(_)));
        assert_eq!(h.join().unwrap(), 2);
        let _ = std::fs::remove_file(&p);
    }

    /// The app cancels each call right after reading its request, a
    /// varying spin later, so the cancel lands before, during or after
    /// the call starts waiting for the answer; every call must end then,
    /// not at its own deadline.  The app closes no connection itself.
    #[test]
    fn pane_control_a_cancel_ends_the_call_wherever_it_lands() {
        const CALLS: usize = 300;
        let p = sock("cancel");
        let l = UnixListener::bind(&p).unwrap();
        let (to_app, cancels) = std::sync::mpsc::channel::<std::sync::Arc<Cancel>>();
        let h = std::thread::spawn(move || {
            for (i, conn) in l.incoming().take(CALLS).enumerate() {
                let c = conn.unwrap();
                let mut line = String::new();
                BufReader::new(&c).read_line(&mut line).unwrap();
                for k in 0..(i * 37 % 3000) {
                    std::hint::black_box(k);
                }
                cancels.recv().unwrap().cancel();
                // until the call has let its connection go
                let _ = (&c).read(&mut [0u8; 1]);
            }
        });
        for _ in 0..CALLS {
            let cancel = std::sync::Arc::new(Cancel::default());
            to_app.send(cancel.clone()).unwrap();
            let t = Instant::now();
            let e = call_cancellable(&p, &Request { op: Op::Close { target: "x".into() }, caller_thread: None }, &cancel);
            assert_eq!(e.unwrap_err(), CallError::Lost);
            assert!(t.elapsed() < Duration::from_secs(5), "a call outlived its cancel by {:?}", t.elapsed());
        }
        h.join().unwrap();
        let _ = std::fs::remove_file(&p);
    }

    /// An app that takes a run's report and never answers holds the run
    /// a moment, not the half minute a call may otherwise wait.
    #[test]
    fn pane_control_a_run_report_waits_a_moment_for_its_answer() {
        let p = sock("done");
        let l = UnixListener::bind(&p).unwrap();
        std::thread::spawn(move || {
            let mut kept = Vec::new();
            for conn in l.incoming() {
                let c = conn.unwrap();
                let mut line = String::new();
                BufReader::new(&c).read_line(&mut line).unwrap();
                kept.push(c);
            }
        });
        let t = Instant::now();
        let e = call_at(&p, &Request { op: Op::AccountDone { run: 7 }, caller_thread: None }).unwrap_err();
        assert_eq!(e, CallError::Lost);
        assert!(t.elapsed() < RETRY_FOR + DONE_WITHIN * 2, "{:?}", t.elapsed());
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn pane_control_a_lost_change_is_not_sent_twice() {
        let p = sock("close");
        let l = UnixListener::bind(&p).unwrap();
        let h = std::thread::spawn(move || {
            {
                let (c, _) = l.accept().unwrap();
                let mut line = String::new();
                BufReader::new(&c).read_line(&mut line).unwrap();
            }
            l.set_nonblocking(true).unwrap();
            std::thread::sleep(Duration::from_millis(300));
            l.accept().is_err()
        });
        let e = call_at(&p, &Request { op: Op::Close { target: "x".into() }, caller_thread: None }).unwrap_err();
        assert_eq!(e, CallError::Lost);
        assert!(h.join().unwrap(), "a second connection was made");
        let _ = std::fs::remove_file(&p);
    }
}
