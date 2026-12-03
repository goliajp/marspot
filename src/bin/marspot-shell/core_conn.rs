//! One live core process as the shell holds it: the child, the control
//! socket and the liveness handshake.

use super::*;
use marspot::latency_trace::{self as trace, Stage};
use marspot::shell_proto::encode_frame_shown;
use std::cell::RefCell;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

/// Everything tied to one live core process: its child handle, the
/// control socket (both directions), and the liveness-handshake
/// bookkeeping.  Aggregating these is what makes a flash-free silent
/// update possible — the shell can hold an `active` and a `pending`
/// CoreConn at once, let a fresh core prove itself, and only then
/// atomic-swap the presenter and tear the old one down.
///
/// `child` is `Option` because the child can legitimately be gone
/// while the rest of the conn lives: after a HELLO mismatch we kill
/// the child but keep `spawned_at` so the HELLO-timeout path in
/// `poll_supervisor` respawns; and `poll_supervisor` reaps the child
/// (`child.take()`) before `restart_core` drops the whole conn.
pub(super) struct CoreConn {
    /// The core child process, or `None` once killed/reaped.
    pub(super) child: Option<Child>,
    /// Parent end of the AF_UNIX socketpair we share with the core.
    /// Wrapped in `Mutex` so the `MarspotApp` callbacks (all on the
    /// main thread, but the type system doesn't know that) can mutate
    /// it without splitting the struct.  Frames written here arrive
    /// at the core's stdin-side fd 3 / `MARSPOT_SHELL_CONTROL_FD`.
    pub(super) control_tx: Mutex<UnixStream>,
    /// Receives parsed inbound frames from this core's reader thread.
    pub(super) control_rx: Receiver<ShellInbox>,
    /// True after this core has confirmed at least one HelloAck.
    pub(super) hello_acked: bool,
    /// The core answered `FramePace`: it waits for `FrameShown`, so its
    /// surfaces go on the window as they are.  Settled by the HelloAck,
    /// which such a core sends after that answer.
    pub(super) paced: bool,
    /// Surfaces announced before the HelloAck said how to show them.
    pub(super) early_ready: Vec<u32>,
    /// When this core was spawned — drives the HELLO timeout.
    pub(super) spawned_at: Instant,
    /// When to fire the next PING to this core.
    pub(super) next_ping_at: Instant,
    /// Nonce of the most recent PING we sent this core.  Pongs with a
    /// different nonce are stale and ignored.  Per-conn: a fresh core
    /// gets its own channel, so a previous core's Pong can't reach it.
    pub(super) last_ping_nonce: u32,
    /// When the most recent matching Pong arrived — or, until the
    /// first one does, when the core became **able** to answer at all
    /// (its HelloAck).  Seeding this at spawn instead is what turned
    /// one slow boot into a bricked window: see the reset in the
    /// `HelloAck` arm.
    pub(super) last_pong_at: Instant,
    /// A write to the control socket made no progress for
    /// `CONTROL_WRITE_TIMEOUT`: the core stopped reading and the frame
    /// may have gone out in part, so nothing more is sent to it and the
    /// supervisor takes it for hung.  Shared with the frame layer,
    /// which writes its reports on a clone of the same socket.
    pub(super) stalled: Arc<AtomicBool>,
    /// The version line the core said it runs, after its handshake.
    pub(super) version: Option<String>,
}

/// How long a write to a core's control socket may make no progress.
/// The core reads the socket on a thread of its own, so a live core
/// never comes near it; past it the shell's main thread would be held
/// by a core that stopped reading.
pub(super) const CONTROL_WRITE_TIMEOUT: Duration = Duration::from_millis(200);

/// Why a core is being retired.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Retire {
    /// The core answers: it gets a last ping to write down what it
    /// keeps pending.
    Live,
    /// The core missed its pong or stopped reading: it is not pinged.
    Hung,
}

/// Make `stream` a control socket whose writes cannot hold the caller
/// past `CONTROL_WRITE_TIMEOUT`.
pub(super) fn bound_writes(stream: &UnixStream) -> std::io::Result<()> {
    stream.set_write_timeout(Some(CONTROL_WRITE_TIMEOUT))
}

/// Write one frame to a core unless it has stalled; `Ok(false)` when it
/// had.  A write that ran into `CONTROL_WRITE_TIMEOUT` may have put part
/// of the frame out, after which no frame can be read right, so it marks
/// the core stalled for every writer sharing `stalled`.
pub(super) fn write_unless_stalled(
    stream: &mut UnixStream,
    stalled: &AtomicBool,
    msg_type: MsgType,
    payload: &[u8],
) -> std::io::Result<bool> {
    if stalled.load(Ordering::Relaxed) {
        return Ok(false);
    }
    match marspot::shell_proto::write_frame(stream, msg_type, payload) {
        Ok(_) => Ok(true),
        Err(e) => {
            use std::io::ErrorKind::{TimedOut, WouldBlock, WriteZero};
            if matches!(e.kind(), WouldBlock | TimedOut | WriteZero) {
                stalled.store(true, Ordering::Relaxed);
            }
            Err(e)
        }
    }
}

thread_local! {
    /// The active core's socket, for the reports the frame layer's
    /// display links send, with the stall mark it shares with that
    /// core's `CoreConn`.  Written only on the main thread, like every
    /// other frame to the core.
    static CORE: RefCell<Option<(UnixStream, Arc<AtomicBool>)>> = const { RefCell::new(None) };
}

/// Reports go to this core from now on; `None` when there is none.
pub(super) fn set_core(core: Option<(UnixStream, Arc<AtomicBool>)>) {
    CORE.with(|c| *c.borrow_mut() = core);
}

/// Tell the core `surface_id` has left window `window_id`'s screen.  A
/// core that stopped reading holds this at most once: the timed-out
/// write marks it stalled and nothing more goes to it.
pub(super) fn report_shown(window_id: u32, surface_id: u32) {
    CORE.with(|c| {
        if let Some((stream, stalled)) = c.borrow_mut().as_mut() {
            let payload = encode_frame_shown(window_id, surface_id);
            // a core that is gone is the supervisor's to find
            if let Ok(true) = write_unless_stalled(stream, stalled, MsgType::FrameShown, &payload) {
                trace::mark(Stage::ShownSent, 0);
            }
        }
    });
}

impl CoreConn {
    /// Write a frame to this core.  Logs and drops on EPIPE; a core
    /// dying mid-session is the supervisor's problem, not this path's.
    /// True when the frame was written.
    pub(super) fn send(&self, msg_type: MsgType, payload: &[u8]) -> bool {
        let mut stream = match self.control_tx.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(), // poisoned: still try
        };
        match write_unless_stalled(&mut stream, &self.stalled, msg_type, payload) {
            Ok(written) => written,
            Err(e) => {
                lx_warn!(
                    "shell.control_frame_write_failed",
                    &format!("{e}"),
                    msg_type = format!("{:?}", msg_type)
                );
                false
            }
        }
    }

    pub(super) fn is_stalled(&self) -> bool {
        self.stalled.load(Ordering::Relaxed)
    }

    /// Ping a live core one last time (`ping_before_kill`, never a hung
    /// one), drop the control socket (clean EOF for the core's read
    /// side), then SIGKILL + reap the child.  Order matters: the EOF
    /// gives a well-behaved core the chance to exit on its own before
    /// the kill.
    pub(super) fn shutdown(mut self, why: Retire) {
        if why == Retire::Live {
            self.ping_before_kill();
        }
        let CoreConn { child, control_tx, control_rx, .. } = self;
        drop(control_tx);
        drop(control_rx);
        if let Some(mut child) = child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// Ping a live core and wait up to `RETIRE_PONG_WAIT` for its pong:
    /// a core writes down what it keeps pending (where its web pages are
    /// scrolled) before it answers, so the core that comes next finds it.
    /// Frames it sends meanwhile go unread, as they would with the kill.
    fn ping_before_kill(&mut self) {
        let alive = self.child.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)));
        if !self.hello_acked || !alive || self.is_stalled() {
            return;
        }
        self.last_ping_nonce = self.last_ping_nonce.wrapping_add(1);
        let nonce = self.last_ping_nonce;
        if !self.send(MsgType::Ping, &marspot::shell_proto::encode_retire_ping(nonce)) {
            return;
        }
        let deadline = Instant::now() + RETIRE_PONG_WAIT;
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            match self.control_rx.recv_timeout(left) {
                Ok(ShellInbox::Pong(n)) if n == nonce => return,
                Ok(_) => {}
                Err(_) => break,
            }
        }
        lx_warn!("shell.retire_no_pong", "the core did not answer the last ping before its kill");
    }
}

/// How long a core being retired has to answer its last ping.
const RETIRE_PONG_WAIT: Duration = Duration::from_millis(250);

// What happens to the core's messages on every frame.
//
// The reader thread decodes a frame, pushes its message into
// `control_rx`'s channel (one mutex lock) and signals the run loop
// source.  Signals coalesce: however many messages arrive before the
// main thread runs, it gets one `user_event`, which drains everything
// queued in arrival order into the reused `inbox` buffer (one lock per
// message, one more to find the queue empty) and handles it all in
// that pass.  A message pushed while the pass runs signals again and
// is taken by the next pass, never lost.
//
// Per frame the core sends one `SurfaceReady` per window, put on the
// window in the pass that drains it.  A pacing core draws that window
// nothing new until the shell reports the surface shown, so at most
// one `SurfaceReady` per window waits in the queue; the queue's length
// is bounded by what the core sends between two passes, not by time.
// The buffer is kept between passes so a pass allocates nothing; one
// that a burst grew past `INBOX_KEEP` is dropped instead of kept.

/// The largest inbox buffer a pass keeps for the next one.
pub(super) const INBOX_KEEP: usize = 256;

/// Append everything queued on `rx` to `buf`, oldest first.
pub(super) fn drain_into(mut buf: Vec<ShellInbox>, rx: Option<&Receiver<ShellInbox>>) -> Vec<ShellInbox> {
    if let Some(rx) = rx {
        buf.extend(rx.try_iter());
    }
    buf
}

/// The emptied buffer to keep for the next pass, unless a burst grew it.
pub(super) fn reusable(buf: Vec<ShellInbox>) -> Vec<ShellInbox> {
    debug_assert!(buf.is_empty());
    if buf.capacity() <= INBOX_KEEP { buf } else { Vec::new() }
}

impl ShellApp {
    /// What the active core has sent since the last wake, in the buffer
    /// every wake reuses.
    pub(super) fn take_inbox(&mut self) -> Vec<ShellInbox> {
        drain_into(std::mem::take(&mut self.inbox), self.active.as_ref().map(|c| &c.control_rx))
    }

    /// Give the emptied buffer back, unless a burst grew it past use.
    pub(super) fn keep_inbox(&mut self, inbox: Vec<ShellInbox>) {
        self.inbox = reusable(inbox);
    }
}

#[cfg(test)]
#[path = "core_conn_tests.rs"]
mod tests;
