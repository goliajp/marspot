//! One pane address the message process listens on (`post`): what
//! arrives is handed to the session the pane runs right then, and a
//! message waits while the pane has none.
//!
//! One thread at a time hands a pane's messages over, oldest first, and
//! holds no lock while it writes; the message process's clock refuses
//! what waited too long (`next_due`, `expire_due`).

use std::collections::VecDeque;
use std::os::unix::net::UnixListener;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use crate::bounce;
use crate::frame::{self, Inbound};
use crate::panes::Pane;

use super::budget::Budget;
use super::daemon::now_ms;
use super::event::Ms;

/// Messages that wait for a pane's next session.
pub const MAX_HELD: usize = 64;
/// Bytes that wait for one pane.
pub const MAX_HELD_BYTES: usize = 8 << 20;
const MAX_CONNS: usize = 8;
const IO_TIMEOUT: Duration = Duration::from_secs(30);

const NO_ROOM: &str = "the pane has no session to take it and no room for more messages; nothing was delivered";
pub const WAITED: &str = "the pane had no session to take it for too long; nothing was delivered";

pub type Wake = Arc<dyn Fn() + Send + Sync>;

pub struct PaneBox {
    pub path: String,
    closing: AtomicBool,
    held: Mutex<Held>,
    budget: Arc<Budget>,
    hold_for: Ms,
    /// Tells the clock a wait may have started.
    wake: Wake,
}

#[derive(Default)]
struct Held {
    q: VecDeque<(u64, Ms, String)>,
    bytes: usize,
    next_seq: u64,
    /// A thread is handing messages over; others leave them to it.
    flushing: bool,
    /// Something changed while it was: it looks again.
    again: bool,
}

impl PaneBox {
    pub fn new(path: String, budget: Arc<Budget>, hold_for: Ms, wake: Wake) -> PaneBox {
        PaneBox { path, closing: AtomicBool::new(false), held: Mutex::new(Held::default()), budget, hold_for, wake }
    }

    fn lock(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap()
    }

    pub fn accept(self: Arc<Self>, listener: UnixListener) {
        let active = Arc::new(AtomicUsize::new(0));
        let address = format!("uds:{}", self.path);
        for conn in listener.incoming() {
            if self.closing.load(Ordering::SeqCst) {
                return;
            }
            let Ok(conn) = conn else { continue };
            if active.load(Ordering::SeqCst) >= MAX_CONNS {
                bounce::turn_away(conn, &address, |to, r| drop(crate::inbox::write(to, r)));
                continue;
            }
            active.fetch_add(1, Ordering::SeqCst);
            let (me, active) = (self.clone(), active.clone());
            let spawned = std::thread::Builder::new().name("mail-pane-conn".into()).spawn(move || {
                bounce::read_lines(conn, IO_TIMEOUT, |line| {
                    if !me.closing.load(Ordering::SeqCst) {
                        me.arrive(line.trim_end());
                    }
                });
                active.fetch_sub(1, Ordering::SeqCst);
            });
            if spawned.is_err() {
                continue;
            }
        }
    }

    /// One frame for this pane.  A message waits when no session takes
    /// it; any other frame is for the session there now, or nobody.
    fn arrive(&self, line: &str) {
        let live = super::post::live_panes();
        match frame::parse_line(line) {
            Ok(Inbound::User(f)) => {
                let line = f.from.as_deref().and_then(|from| super::post::from_pane(line, from, &live)).unwrap_or_else(|| format!("{line}\n"));
                if self.hold(line) {
                    self.flush();
                }
            }
            Ok(Inbound::Control { .. }) => {
                if let Err(e) = self.hand(line, &live) {
                    eprintln!("marspot-peer mail: a control frame for {} went nowhere: {e}", self.path);
                }
            }
            Ok(_) => {}
            Err(e) => eprintln!("marspot-peer mail: a bad frame for {}: {e}", self.path),
        }
    }

    /// Queue `line`, or refuse it when it does not fit.
    fn hold(&self, line: String) -> bool {
        let fits = {
            let mut h = self.lock();
            let fits = h.q.len() < MAX_HELD && h.bytes + line.len() <= MAX_HELD_BYTES && self.budget.take(line.len());
            if fits {
                let seq = h.next_seq;
                h.next_seq += 1;
                h.bytes += line.len();
                h.q.push_back((seq, now_ms(), line.clone()));
            }
            fits
        };
        if !fits {
            self.refuse(&line, NO_ROOM);
        }
        fits
    }

    /// Hand over what waits, oldest first, until the pane has no session
    /// that takes one; then refuse what waited too long.
    pub fn flush(&self) {
        {
            let mut h = self.lock();
            if h.flushing {
                h.again = true;
                return;
            }
            h.flushing = true;
            h.again = false;
        }
        let mut live = super::post::live_panes();
        loop {
            let front = self.lock().q.front().map(|(seq, _, l)| (*seq, l.clone()));
            let handed = front.as_ref().is_some_and(|(_, l)| self.hand(l, &live).is_ok());
            let mut h = self.lock();
            if let Some((seq, _)) = front.filter(|_| handed) {
                if let Some((_, _, l)) = h.q.pop_front_if(|f| f.0 == seq) {
                    h.bytes -= l.len();
                    self.budget.give(l.len());
                }
                continue;
            }
            if std::mem::take(&mut h.again) {
                drop(h);
                live = super::post::live_panes();
                continue;
            }
            h.flushing = false;
            let expired = self.expire(&mut h, now_ms());
            let waiting = !h.q.is_empty();
            drop(h);
            expired.iter().for_each(|l| self.refuse(l, WAITED));
            if waiting {
                (self.wake)();
            }
            return;
        }
    }

    /// When the oldest message has waited long enough; None while
    /// nothing waits, or while a thread hands messages over (it looks
    /// when it is done).
    pub fn next_due(&self) -> Option<Ms> {
        let h = self.lock();
        h.q.front().filter(|_| !h.flushing).map(|(_, at, _)| at + self.hold_for)
    }

    /// Take out what waited too long by `now`, for refusing.
    pub fn expire_due(&self, now: Ms) -> Vec<String> {
        let mut h = self.lock();
        if h.flushing {
            return Vec::new();
        }
        self.expire(&mut h, now)
    }

    fn expire(&self, h: &mut Held, now: Ms) -> Vec<String> {
        let mut out = Vec::new();
        while h.q.front().is_some_and(|(_, at, _)| now - at >= self.hold_for) {
            let (_, _, l) = h.q.pop_front().expect("checked above");
            h.bytes -= l.len();
            self.budget.give(l.len());
            out.push(l);
        }
        out
    }

    pub fn held(&self) -> usize {
        self.lock().q.len()
    }

    /// Stop listening; what waits is refused with `why`.
    pub fn close(&self, why: &str) {
        self.closing.store(true, Ordering::SeqCst);
        let _ = marspot_term::uds_path::connect(&self.path);
        let _ = std::fs::remove_file(&self.path);
        let held = {
            let mut h = self.lock();
            h.bytes = 0;
            std::mem::take(&mut h.q)
        };
        for (_, _, line) in held {
            self.budget.give(line.len());
            self.refuse(&line, why);
        }
    }

    fn hand(&self, line: &str, live: &[Pane]) -> Result<(), String> {
        let p = live.iter().find(|p| p.address.as_deref() == Some(self.path.as_str()) && p.has_inbox()).ok_or("the pane runs no session now")?;
        crate::inbox::write(&p.socket, line)
    }

    pub fn refuse(&self, line: &str, why: &str) {
        if let Some((to, receipt)) = crate::relay::refusal(line, &format!("uds:{}", self.path), why) {
            let _ = crate::inbox::write(&to, &receipt);
        }
    }
}
