//! What the shell keeps the active core told about each pane: its
//! badge, its title, how far it is dimmed, the helpers under it.
//!
//! Plugins restate these every tick, and the shell used to forward
//! every restatement to the core.  Now a value goes out when it differs
//! from what the current core was sent, and everything goes out again,
//! once, to a core that has just come up: a new core starts knowing
//! nothing, and that is the case the restatements were for.

use marspot_term::id_hash::{IdMap, IdSet};

use marspot::shell_proto::{self, CAP_HELPER_STRIP, HelperStrip, MsgType};

use crate::plugins::pty_op::busy::BusyDecl;
use crate::plugins::pty_op::busy::countdown::CountdownDecl;

/// How each pane should look, as far as the shell tells the core:
/// recede level, plugin badge, plugin title, helper strip.
pub struct PaneLook {
    pub recede: PaneDecls<u32>,
    pub badges: PaneDecls<String>,
    pub titles: PaneDecls<String>,
    pub strips: PaneDecls<HelperStrip>,
    /// Kept panes marked as their agent not running.
    pub kept: PaneDecls<bool>,
    /// Panes a sequence of marspot's own drives, and how the last one ended.
    pub busy: PaneDecls<BusyDecl>,
    /// Countdowns before an unasked account move, and how the last one ended.
    pub countdown: PaneDecls<CountdownDecl>,
    /// Everything there is to say of helpers was declared at least once.
    pub strips_known: bool,
    /// The current core was told that it has all of it.
    all_told: bool,
}

impl PaneLook {
    pub fn new() -> Self {
        Self {
            recede: PaneDecls::new(),
            badges: PaneDecls::new(),
            titles: PaneDecls::new(),
            strips: PaneDecls::new(),
            kept: PaneDecls::new(),
            busy: PaneDecls::new(),
            countdown: PaneDecls::new(),
            strips_known: false,
            all_told: false,
        }
    }

    pub fn core_replaced(&mut self) {
        self.recede.core_replaced();
        self.badges.core_replaced();
        self.titles.core_replaced();
        self.strips.core_replaced();
        self.kept.core_replaced();
        // a failure already shown is not shown again by a new core
        self.busy.declared.retain(|_, d| matches!(d, BusyDecl::Busy(_)));
        self.busy.core_replaced();
        // a new core has no card to take down
        self.countdown.declared.retain(|_, d| matches!(d, CountdownDecl::Count(_)));
        self.countdown.core_replaced();
        self.all_told = false;
    }

    pub fn retain(&mut self, keep: impl Fn(u64) -> bool) {
        self.recede.retain(&keep);
        self.badges.retain(&keep);
        self.titles.retain(&keep);
        self.strips.retain(&keep);
        self.kept.retain(&keep);
        self.busy.retain(&keep);
        self.countdown.retain(&keep);
    }

    /// Frame everything the current core, which does what `caps` says,
    /// has not been sent.  `send` returns whether the frame reached a
    /// core.
    pub fn flush(&mut self, caps: u32, mut send: impl FnMut(MsgType, Vec<u8>) -> bool) {
        self.badges.flush(|sid, text| {
            send(MsgType::PaneBadge, shell_proto::encode_pane_badge(sid, text))
        });
        self.titles.flush(|sid, text| {
            send(MsgType::PaneTitle, shell_proto::encode_pane_title(sid, text))
        });
        self.recede.flush(|sid, level| {
            send(MsgType::PaneRecede, shell_proto::encode_pane_recede(sid, *level))
        });
        self.kept.flush(|sid, on| send(MsgType::PaneKept, shell_proto::encode_pane_kept(sid, *on)));
        self.busy.flush(|sid, d| match d {
            BusyDecl::Busy(b) => send(MsgType::PaneBusy, shell_proto::encode_pane_busy(sid, b)),
            BusyDecl::Free(f) => send(MsgType::PaneFree, shell_proto::encode_pane_free(sid, f)),
        });
        self.countdown.flush(|sid, d| match d {
            CountdownDecl::Count(c) => send(MsgType::PaneCountdown, shell_proto::encode_pane_countdown(sid, c)),
            CountdownDecl::End(e) => send(MsgType::PaneCountdownEnd, shell_proto::encode_pane_countdown_end(sid, *e)),
        });
        if caps & CAP_HELPER_STRIP != 0 {
            self.strips.flush(|_, strip| {
                send_strip(&mut send, strip)
            });
            if self.strips_known && !self.all_told && self.strips.pending.is_empty() {
                self.all_told = send_strip(&mut send, &HelperStrip::all_told());
            }
        }
    }
}

fn send_strip(send: &mut impl FnMut(MsgType, Vec<u8>) -> bool, strip: &HelperStrip) -> bool {
    shell_proto::encode_helper_strip(strip).is_ok_and(|p| send(MsgType::HelperStrip, p))
}

/// One kind of per-pane value, keyed by session id.
///
/// `declared` is what the pane should show; `delivered` is what the
/// current core was actually sent.  Only a send that reached a core
/// counts as delivered, so a value declared while no core is attached
/// goes out as soon as one is.
pub struct PaneDecls<V> {
    declared: IdMap<u64, V>,
    delivered: IdMap<u64, V>,
    /// Sessions whose declared value may differ from the delivered one.
    pending: IdSet<u64>,
}

impl<V: Clone + PartialEq> PaneDecls<V> {
    pub fn new() -> Self {
        Self {
            declared: IdMap::default(),
            delivered: IdMap::default(),
            pending: IdSet::default(),
        }
    }

    /// Record what `sid` should show.  True when that differs from what
    /// was declared before.
    pub fn declare(&mut self, sid: u64, value: V) -> bool {
        if self.declared.get(&sid) == Some(&value) {
            return false;
        }
        self.declared.insert(sid, value);
        self.pending.insert(sid);
        true
    }

    /// [`Self::declare`], cloning only what differs.
    pub fn declare_ref(&mut self, sid: u64, value: &V) {
        if self.declared.get(&sid) != Some(value) {
            self.declare(sid, value.clone());
        }
    }

    /// What was last declared for `sid`.
    pub fn declared(&self, sid: u64) -> Option<&V> {
        self.declared.get(&sid)
    }

    /// Send every declared value the current core does not have yet.
    /// `send` returns whether the frame reached a core; one that did
    /// not stays pending.
    pub fn flush(&mut self, mut send: impl FnMut(u64, &V) -> bool) {
        self.pending.retain(|sid| {
            let Some(value) = self.declared.get(sid) else {
                return false;
            };
            if self.delivered.get(sid) == Some(value) {
                return false;
            }
            if send(*sid, value) {
                self.delivered.insert(*sid, value.clone());
                return false;
            }
            true
        });
    }

    /// A new core is attached: it has been told nothing, so everything
    /// declared is pending again.
    pub fn core_replaced(&mut self) {
        self.delivered.clear();
        self.pending.extend(self.declared.keys().copied());
    }

    /// Forget every session `keep` rejects.
    pub fn retain(&mut self, keep: impl Fn(u64) -> bool) {
        self.declared.retain(|sid, _| keep(*sid));
        self.delivered.retain(|sid, _| keep(*sid));
        self.pending.retain(|sid| keep(*sid));
    }
}

#[cfg(test)]
#[path = "pane_decls_tests.rs"]
mod tests;
