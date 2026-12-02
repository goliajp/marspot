//! The pane control socket: `<state dir>/control.sock`, one JSON
//! request per line (`marspot_peer::control`), served on a thread per
//! connection.
//!
//! What is read only (`pane.list`, a `pane.read` without a wait,
//! `pane.audit`) is answered on the connection's thread, from what the
//! observer and the main loop have published.  What changes a pane goes
//! to the main loop as a frame to send ([`MainCmd`]), and the
//! connection sleeps on its answer: the core's reader thread hands the
//! answers here by request id (`links`), never through the main loop.
//! Waits never poll: the session judges the condition and reports it;
//! the connection thread sleeps until that report or its deadline.
//!
//! Who asks decides nothing about what may be done; it sets the limits,
//! the parent of a new pane and the audit line (`caller`).

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use marspot_chan::{Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant, SystemTime};

use marspot::shell_proto::MsgType;
use marspot_peer::control::Reject;

pub(crate) mod attend;
mod audit;
pub(crate) mod audit_log;
pub(crate) mod caller;
mod config;
mod conn;
mod dispatch;
mod hangup;
pub(crate) mod helpers_port;
mod links;
mod matched;
mod limits;
pub(crate) mod mainloop;
pub(crate) mod names;
mod ops_input;
pub(crate) mod ops_keep;
mod ops_name;
mod ops_pane;
mod ops_parent;
mod ops_proc;
mod ops_read;
mod ops_remote;
mod panel_act;
mod panes;
mod recent;
pub(crate) mod run_trailer;
mod server;
mod shadow_gate;
mod shadow_tree;
mod typed_in;
mod wait;

pub(crate) use mainloop::MainSide;
pub(crate) use panes::{PaneView, in_window};

/// A frame for the main loop to send to the core, with how to answer
/// when it cannot.
pub(crate) enum MainCmd {
    Send {
        sid: u64,
        msg: MsgType,
        payload: Vec<u8>,
        /// Refuse while a multi-step script runs on the pane.
        guard_ops: bool,
        reply: Option<(u32, Sender<Reply>)>,
    },
    /// A core announced what it does: clear every session's watches,
    /// then register the table's again.
    Resync,
    /// A connection came while the per-pane state was not being kept.
    PublishViews,
}

/// What came back for one request.
#[derive(Debug)]
pub(crate) enum Reply {
    Typed(marspot::shell_proto::PaneTyped),
    Done(marspot::shell_proto::PaneDone),
    Spawned(marspot::shell_proto::PaneSpawned),
    Fired(marspot::shell_proto::PaneWatchFired),
    /// The main loop did not send request `.0`.
    Refused(u32, Reject),
    /// The caller's end of the connection closed during a wait.
    HungUp,
    /// What a subscription follows changed.
    Rang,
}

/// Everything the connection threads, the core's reader and the main
/// loop share.
pub(crate) struct Hub {
    epoch: Instant,
    caps: AtomicU32,
    /// When the current core said hello, ms after `epoch`; 0 before.
    hello_ms: AtomicU64,
    /// The pane keys go to; 0 for none.
    focus: AtomicU64,
    /// The current core says which pane keys go to (`KeyboardPane`); a
    /// core that does not is followed by its `PaneFocused`.
    keyboard_known: AtomicBool,
    last_key_ms: AtomicU64,
    typed: typed_in::TypedIn,
    conns: AtomicUsize,
    links: links::Links,
    limits: Mutex<limits::Limits>,
    /// One new pane or move into the shadows at a time.
    shadow_gate: shadow_gate::Gate,
    /// Panes opened a moment ago, for lists from older observations.
    recent: Mutex<recent::Recent>,
    config: RwLock<Arc<config::Config>>,
    deny: Mutex<marspot::control_deny::DenyList>,
    panes: RwLock<Arc<panes::PaneViews>>,
    /// Nobody was connected, so the main loop stopped publishing `panes`.
    views_stale: AtomicBool,
    /// A connection asked for `panes` again and the main loop has not
    /// published yet.
    views_owed: (Mutex<bool>, Condvar),
    /// Which entries of the saved layout are windows open now.
    open_windows: RwLock<Arc<Vec<usize>>>,
    /// The subscriptions to the panes' changes, by id.
    bells: Mutex<(u64, Vec<(u64, Sender<Reply>)>)>,
    audit: audit_log::Audit,
    main_tx: Sender<MainCmd>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

static HUB: OnceLock<Hub> = OnceLock::new();

/// A key went to the core: the user is typing in the focused pane.  A
/// relaxed add and a relaxed store of a clock reading are all the key
/// path pays.
pub(crate) fn key_pressed() {
    attend::key_pressed();
    if let Some(h) = HUB.get() {
        h.key_pressed();
    }
}

/// Something a pane row shows changed besides its state: the
/// subscriptions to the panes look again.
pub(crate) fn panes_changed() {
    if let Some(h) = HUB.get() {
        h.ring_bells();
    }
}

/// The hub, once [`start`] ran.
pub(crate) fn hub() -> Option<&'static Hub> {
    HUB.get()
}

/// Bind the socket and start serving; the main loop's half.
pub(crate) fn start(wake: Arc<dyn Fn() + Send + Sync>) -> Receiver<MainCmd> {
    let (main_tx, main_rx) = marspot_chan::channel();
    let built = Hub {
        epoch: Instant::now(),
        caps: AtomicU32::new(0),
        hello_ms: AtomicU64::new(0),
        focus: AtomicU64::new(0),
        keyboard_known: AtomicBool::new(false),
        last_key_ms: AtomicU64::new(0),
        typed: typed_in::TypedIn::default(),
        conns: AtomicUsize::new(0),
        links: links::Links::new(),
        limits: Mutex::new(limits::Limits::default()),
        shadow_gate: shadow_gate::Gate::default(),
        recent: Mutex::new(recent::Recent::default()),
        config: RwLock::new(Arc::new(config::Config::load())),
        deny: Mutex::new(marspot::control_deny::DenyList::at(marspot::control_deny::path())),
        panes: RwLock::new(Arc::new(panes::PaneViews::default())),
        views_stale: AtomicBool::new(true),
        views_owed: (Mutex::new(false), Condvar::new()),
        open_windows: RwLock::new(Arc::new(Vec::new())),
        bells: Mutex::new((0, Vec::new())),
        audit: audit_log::Audit::start(),
        main_tx,
        wake,
    };
    if HUB.set(built).is_ok()
        && let Some(h) = hub()
        && let Err(e) = server::serve(h)
    {
        marspot::lx_warn!("shell.control.bind_failed", &format!("{e}"));
    }
    main_rx
}

impl Hub {
    fn now_ms(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64
    }

    /// Queue `cmd` for the main loop and knock.
    fn queue(&self, cmd: MainCmd) -> bool {
        let ok = self.main_tx.send(cmd).is_ok();
        if ok {
            (self.wake)();
        }
        ok
    }

    /// Knock on the main loop.
    pub(crate) fn knock(&self) {
        (self.wake)();
    }

    pub(crate) fn caps(&self) -> u32 {
        self.caps.load(Ordering::Acquire)
    }

    fn config(&self) -> Arc<config::Config> {
        Arc::clone(&self.config.read().unwrap_or_else(|p| p.into_inner()))
    }

    fn pane_views(&self) -> Arc<panes::PaneViews> {
        Arc::clone(&self.panes.read().unwrap_or_else(|p| p.into_inner()))
    }

    /// A key reached the core: the user is typing in the focused pane.
    pub(crate) fn key_pressed(&self) {
        self.last_key_ms.store(self.now_ms().max(1), Ordering::Relaxed);
    }

    /// One window's focused pane changed.  It tells nothing when only
    /// the key window changes, so it is followed only while the core
    /// says nothing of the keyboard.
    pub(crate) fn focused(&self, sid: u64) {
        if !self.keyboard_known.load(Ordering::Relaxed) {
            self.keys_go_to(sid);
        }
    }

    /// The core says keys now go to `sid`, or to no pane.
    fn keyboard(&self, sid: Option<u64>) {
        self.keyboard_known.store(true, Ordering::Relaxed);
        self.keys_go_to(sid.unwrap_or(0));
    }

    fn keys_go_to(&self, sid: u64) {
        self.typed.focused(sid, self.key_at(), SystemTime::now());
        attend::focus_moved(sid);
        self.focus.store(sid, Ordering::Relaxed);
    }

    /// The wall-clock time of the last key, if any.
    pub(super) fn key_at(&self) -> Option<SystemTime> {
        let last = self.last_key_ms.load(Ordering::Relaxed);
        (last > 0).then(|| SystemTime::now() - Duration::from_millis(self.now_ms().saturating_sub(last)))
    }

    /// A new core said hello: until it says what it does, it does nothing.
    /// Nor does it say where keys go until it does: every core says so
    /// as soon as the app is active.
    fn core_hello(&self) {
        self.keyboard_known.store(false, Ordering::Relaxed);
        self.keys_go_to(0);
        self.caps.store(0, Ordering::Release);
        self.hello_ms.store(self.now_ms().max(1), Ordering::Release);
    }

    pub(crate) fn reload_config(&self) {
        *self.config.write().unwrap_or_else(|p| p.into_inner()) = Arc::new(config::Config::load());
    }

    pub(crate) fn publish_panes(&self, views: panes::PaneViews) {
        let mut cur = self.panes.write().unwrap_or_else(|p| p.into_inner());
        let changed = **cur != views;
        if changed {
            *cur = Arc::new(views);
        }
        drop(cur);
        if changed {
            self.ring_bells();
        }
        let (owed, cv) = &self.views_owed;
        *owed.lock().unwrap_or_else(|p| p.into_inner()) = false;
        cv.notify_all();
    }

    /// Subscribe `tx` to the panes' changes; None past one per connection.
    fn add_bell(&self, tx: Sender<Reply>) -> Option<u64> {
        let mut b = self.bells.lock().unwrap_or_else(|p| p.into_inner());
        if b.1.len() >= self.config().connections {
            return None;
        }
        b.0 += 1;
        let id = b.0;
        b.1.push((id, tx));
        Some(id)
    }

    fn remove_bell(&self, id: u64) {
        self.bells.lock().unwrap_or_else(|p| p.into_inner()).1.retain(|(i, _)| *i != id);
    }

    fn ring_bells(&self) {
        for (_, tx) in &self.bells.lock().unwrap_or_else(|p| p.into_inner()).1 {
            let _ = tx.send(Reply::Rang);
        }
    }

    /// Whether the main loop should publish per-pane state: only while
    /// someone is connected to read it.
    pub(crate) fn wants_views(&self) -> bool {
        if self.conns.load(Ordering::Acquire) > 0 {
            return true;
        }
        self.views_stale.store(true, Ordering::Release);
        false
    }

    /// A connection was let in: per-pane state not kept while nobody was
    /// connected is asked for again.
    fn connected(&self) {
        if self.views_stale.swap(false, Ordering::AcqRel) {
            *self.views_owed.0.lock().unwrap_or_else(|p| p.into_inner()) = true;
            self.queue(MainCmd::PublishViews);
        }
    }

    /// Per-pane state as published, once the main loop caught up with
    /// a request for it (or `within` passed).
    fn fresh_pane_views(&self, within: std::time::Duration) -> Arc<panes::PaneViews> {
        let (owed, cv) = &self.views_owed;
        let g = owed.lock().unwrap_or_else(|p| p.into_inner());
        drop(cv.wait_timeout_while(g, within, |o| *o).unwrap_or_else(|p| p.into_inner()));
        self.pane_views()
    }

    /// Panes that closed leave every per-pane table.
    pub(crate) fn forget(&self, open: &dyn Fn(u64) -> bool) {
        self.limits.lock().unwrap_or_else(|p| p.into_inner()).retain(open);
        self.links.retain_panes(open);
    }

    /// A pane-control frame from the core; false when it is not one.
    ///
    /// Read on the core's reader thread, in the order the core sent: a
    /// core's `HelloAck` comes before its `PaneControlCaps`, so the reset
    /// cannot land after the caps it precedes.
    pub(crate) fn take_core_frame(&self, msg: MsgType, payload: &[u8]) -> bool {
        if msg == MsgType::HelloAck {
            self.core_hello();
            return false;
        }
        if msg == MsgType::PaneControlCaps {
            if let Ok(caps) = marspot::shell_proto::decode_pane_control_caps(payload) {
                self.caps.store(caps, Ordering::Release);
                marspot::lx_event!("PANE_CONTROL_CAPS_SEEN", "the core said what it does with pane control", caps = caps);
                self.queue(MainCmd::Resync);
            }
            return true;
        }
        if msg == MsgType::KeyboardPane {
            // here, in the core's order, so a new core's hello cannot
            // land after the keyboard frame it precedes
            if let Ok(sid) = marspot::shell_proto::decode_keyboard_pane(payload) {
                self.keyboard(sid);
            }
            return true;
        }
        if msg == MsgType::PaneUserInput {
            if let Ok(sid) = marspot::shell_proto::decode_pane_user_input(payload) {
                self.user_input(sid);
            }
            return true;
        }
        if msg == MsgType::HelperPanelAct {
            panel_act::take(payload);
            return true;
        }
        if msg == MsgType::ResetPanelAct {
            crate::agentsvc::accounts::reset::from_panel(payload);
            return true;
        }
        self.links.route(msg, payload)
    }
}

#[cfg(test)]
pub(crate) mod tests;
