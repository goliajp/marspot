//! What one relay's inbox hands the message process, passed on to the
//! shell's private socket for that inbox.
//!
//! Everything that arrives waits in order, up to [`MAX_HELD`] frames,
//! [`MAX_HELD_BYTES`] and the process's [`Budget`], and one thread per
//! inbox passes it on, oldest first, over one connection at a time.  A
//! shell that says so (`Upstream::acks`) answers each frame on that
//! connection: `ok` when taken, `full` when not, and what was not taken
//! is passed on again after a wait that doubles from [`RETRY_FIRST`] to
//! [`RETRY_CAP`].  An older shell answers nothing, and a frame written
//! to it counts as taken.
//!
//! The shell replaces its image now and then; while its new image has
//! not taken the inbox back, its socket is gone or refuses, and what
//! arrives waits the same way.  `attach` names the socket of the image
//! that took the inbox.  A frame that waited [`MAX_WAIT`], or finds no
//! room, is refused back to its sender, never dropped in silence.

use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use super::budget::{Budget, test_ms};
use crate::{bounce, frame};

/// Frames that wait for the shell, per inbox.
pub const MAX_HELD: usize = 256;
pub const MAX_HELD_BYTES: usize = 16 << 20;
/// How long a frame waits for the shell before it is refused.
pub const MAX_WAIT: Duration = Duration::from_secs(120);
pub const RETRY_FIRST: Duration = Duration::from_millis(100);
pub const RETRY_CAP: Duration = Duration::from_secs(5);
/// The first line on a connection to a shell that answers each frame.
pub const ACKS_ACTION: &str = "forward_acks";
pub const ACK_TAKEN: &str = "ok";
pub const ACK_FULL: &str = "full";
/// Connections served at once, per inbox.
const MAX_CONNS: usize = 8;
const IO_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the shell gets to answer one frame.
const ACK_TIMEOUT: Duration = Duration::from_secs(10);

const NO_ROOM: &str = "the recipient's marspot is restarting and has no room for more messages; nothing was delivered";
const TOO_LONG: &str = "the message is longer than a frame may be; nothing was delivered";
const CLOSED: &str = "the recipient's inbox closed before the message was passed on; nothing was delivered";
const WAITED: &str = "the recipient's marspot did not take the message in time; nothing was delivered";

/// Where the shell's image that took an inbox reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Upstream {
    pub path: PathBuf,
    /// It answers each frame (`ACKS_ACTION`).
    pub acks: bool,
}

pub struct Forward {
    /// Where the relay passes what arrives.
    pub inlet: PathBuf,
    /// The inbox's public address, which a refusal comes from.
    address: String,
    /// The relay's send socket, which a refusal goes through.
    send: PathBuf,
    state: Mutex<State>,
    wake: Condvar,
    closing: AtomicBool,
    budget: Arc<Budget>,
    max_wait: Duration,
}

struct Held {
    seq: u64,
    at: Instant,
    line: String,
}

#[derive(Default)]
struct State {
    upstream: Option<Upstream>,
    held: VecDeque<Held>,
    bytes: usize,
    next_seq: u64,
    failures: u32,
    retry_at: Option<Instant>,
    /// The last frame of the batch being passed on: frames up to it may
    /// have reached the shell, and only the passing thread knows.
    in_flight: Option<u64>,
}

enum Job {
    Pass(Upstream, Vec<(u64, String)>),
    Refuse(Vec<String>),
}

impl Forward {
    /// Listen on `inlet`, passing what arrives to `upstream` once one is
    /// attached.
    pub fn start(inlet: PathBuf, public: &Path, send: PathBuf, upstream: Option<Upstream>, budget: Arc<Budget>) -> io::Result<Arc<Forward>> {
        let _ = std::fs::remove_file(&inlet);
        let listener = marspot_term::uds_path::bind(&inlet)?;
        std::fs::set_permissions(&inlet, std::fs::Permissions::from_mode(0o600))?;
        let state = Mutex::new(State { upstream, ..State::default() });
        let max_wait = test_ms("MARSPOT_TEST_MAIL_FORWARD_WAIT_MS", MAX_WAIT);
        let address = format!("uds:{}", public.display());
        let f = Arc::new(Forward { inlet, address, send, state, wake: Condvar::new(), closing: AtomicBool::new(false), budget, max_wait });
        let me = f.clone();
        std::thread::Builder::new().name("mail-inlet".into()).spawn(move || me.accept(listener))?;
        let me = f.clone();
        std::thread::Builder::new().name("mail-forward".into()).spawn(move || me.pass_on())?;
        Ok(f)
    }

    fn accept(self: Arc<Self>, listener: UnixListener) {
        let active = Arc::new(AtomicUsize::new(0));
        for conn in marspot_term::exec_lock::incoming(&listener) {
            if self.closing.load(Ordering::SeqCst) {
                return;
            }
            let Ok(conn) = conn else { continue };
            if active.load(Ordering::SeqCst) >= MAX_CONNS {
                bounce::turn_away(conn, &self.address, |to, r| self.deliver(to, r));
                continue;
            }
            active.fetch_add(1, Ordering::SeqCst);
            let (me, active) = (self.clone(), active.clone());
            let spawned = std::thread::Builder::new().name("mail-inlet-conn".into()).spawn(move || {
                bounce::read_lines(conn, IO_TIMEOUT, |line| me.take(line));
                active.fetch_sub(1, Ordering::SeqCst);
            });
            if spawned.is_err() {
                continue;
            }
        }
    }

    /// One frame, newline included, for the shell.
    pub fn take(&self, line: String) {
        if line.len() > frame::MAX_LINE {
            return self.refuse(&line, TOO_LONG);
        }
        let refused = {
            let mut st = self.state.lock().unwrap();
            let fits = st.held.len() < MAX_HELD && st.bytes + line.len() <= MAX_HELD_BYTES && self.budget.take(line.len());
            if fits {
                st.bytes += line.len();
                let seq = st.next_seq;
                st.next_seq += 1;
                st.held.push_back(Held { seq, at: Instant::now(), line });
                self.wake.notify_one();
                None
            } else {
                Some(line)
            }
        };
        if let Some(line) = refused {
            self.refuse(&line, NO_ROOM);
        }
    }

    /// The shell's image that took this inbox reads it at `upstream`:
    /// what waits is passed on now.
    pub fn attach(&self, upstream: Upstream) {
        let mut st = self.state.lock().unwrap();
        st.upstream = Some(upstream);
        st.failures = 0;
        st.retry_at = None;
        self.wake.notify_one();
    }

    pub fn upstream(&self) -> Option<Upstream> {
        self.state.lock().unwrap().upstream.clone()
    }

    pub fn held(&self) -> usize {
        self.state.lock().unwrap().held.len()
    }

    /// Stop taking frames; what still waits is refused to its senders.
    /// A batch being passed on is left to its thread, which refuses
    /// what of it the shell did not take.
    pub fn close(&self, why: &str) {
        self.closing.store(true, Ordering::SeqCst);
        let _ = marspot_term::uds_path::connect(&self.inlet);
        let _ = std::fs::remove_file(&self.inlet);
        let held = {
            let mut st = self.state.lock().unwrap();
            self.wake.notify_one();
            let keep = st.in_flight;
            let (kept, out): (VecDeque<Held>, VecDeque<Held>) = std::mem::take(&mut st.held).into_iter().partition(|h| keep.is_some_and(|k| h.seq <= k));
            st.bytes = kept.iter().map(|h| h.line.len()).sum();
            st.held = kept;
            out
        };
        for h in held {
            self.budget.give(h.line.len());
            self.refuse(&h.line, why);
        }
    }

    fn refuse(&self, line: &str, why: &str) {
        if let Some((to, receipt)) = crate::relay::refusal(line, &self.address, why) {
            self.deliver(&to, &receipt);
        }
    }

    /// A receipt for `to`, through the session's relay.
    fn deliver(&self, to: &str, receipt: &str) {
        let _ = crate::relay::send_via(&self.send.to_string_lossy(), to, receipt);
    }

    /// The thread that passes frames on, until the inbox closes.
    fn pass_on(self: Arc<Self>) {
        while let Some(job) = self.next_job() {
            match job {
                Job::Refuse(lines) => lines.iter().for_each(|l| self.refuse(l, WAITED)),
                Job::Pass(up, batch) => {
                    let (taken, all) = pass(&up, &batch);
                    self.passed(batch[..taken].last().map(|(seq, _)| *seq), all);
                }
            }
        }
    }

    /// Sleep until a frame can be passed on or one has waited too long.
    fn next_job(&self) -> Option<Job> {
        let mut st = self.state.lock().unwrap();
        loop {
            if self.closing.load(Ordering::SeqCst) {
                return None;
            }
            let now = Instant::now();
            let mut expired = Vec::new();
            while st.held.front().is_some_and(|h| now.duration_since(h.at) >= self.max_wait) {
                let h = st.held.pop_front().expect("checked above");
                st.bytes -= h.line.len();
                self.budget.give(h.line.len());
                expired.push(h.line);
            }
            if !expired.is_empty() {
                return Some(Job::Refuse(expired));
            }
            if let Some(up) = st.upstream.clone().filter(|_| !st.held.is_empty() && st.retry_at.is_none_or(|t| t <= now)) {
                st.in_flight = st.held.back().map(|h| h.seq);
                return Some(Job::Pass(up, st.held.iter().map(|h| (h.seq, h.line.clone())).collect()));
            }
            let retry = st.retry_at.filter(|_| st.upstream.is_some());
            let due = [retry, st.held.front().map(|h| h.at + self.max_wait)].into_iter().flatten().min();
            st = match due {
                Some(t) => self.wake.wait_timeout(st, t.saturating_duration_since(now)).unwrap().0,
                None => self.wake.wait(st).unwrap(),
            };
        }
    }

    /// Frames up to `last` were taken; `all` says whether every frame
    /// passed was, and if not, the next try waits.
    fn passed(&self, last: Option<u64>, all: bool) {
        let mut st = self.state.lock().unwrap();
        st.in_flight = None;
        while let Some(seq) = last
            && st.held.front().is_some_and(|h| h.seq <= seq)
        {
            let h = st.held.pop_front().expect("checked above");
            st.bytes -= h.line.len();
            self.budget.give(h.line.len());
        }
        if self.closing.load(Ordering::SeqCst) {
            // the inbox closed while the batch was out: what the shell
            // did not take is refused now, once
            let left = std::mem::take(&mut st.held);
            st.bytes = 0;
            drop(st);
            for h in left {
                self.budget.give(h.line.len());
                self.refuse(&h.line, CLOSED);
            }
            return;
        }
        if all || last.is_some() {
            st.failures = 0;
            st.retry_at = None;
        }
        if !all {
            st.failures += 1;
            let wait = RETRY_FIRST.saturating_mul(1 << st.failures.saturating_sub(1).min(16)).min(RETRY_CAP);
            st.retry_at = Some(Instant::now() + wait);
        }
    }
}

/// Pass `batch` on over one connection, in order: how many the shell
/// took, and whether it took them all.
fn pass(up: &Upstream, batch: &[(u64, String)]) -> (usize, bool) {
    let Ok(mut s) = marspot_term::uds_path::connect(&up.path) else { return (0, false) };
    let _ = s.set_write_timeout(Some(IO_TIMEOUT));
    let _ = s.set_read_timeout(Some(ACK_TIMEOUT));
    if !up.acks {
        // an older shell: a frame written is a frame taken
        let written = batch.iter().take_while(|(_, l)| s.write_all(l.as_bytes()).is_ok()).count();
        return (written, written == batch.len());
    }
    let Ok(answers) = s.try_clone() else { return (0, false) };
    let mut answers = BufReader::new(answers);
    if s.write_all(format!("{{\"type\":\"control\",\"action\":\"{ACKS_ACTION}\"}}\n").as_bytes()).is_err() {
        return (0, false);
    }
    let mut answer = String::new();
    for (i, (_, line)) in batch.iter().enumerate() {
        answer.clear();
        let taken = s.write_all(line.as_bytes()).is_ok() && answers.read_line(&mut answer).is_ok() && answer.trim_end() == ACK_TAKEN;
        if !taken {
            return (i, false);
        }
    }
    (batch.len(), true)
}
