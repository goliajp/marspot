//! The switch rules on codex panes: rows B1 (the allocation moving a
//! pane whose account is out), B2 (moving a resting pane) and B3 (the
//! credits rule), each judged by the one table before it moves a pane,
//! and counted down when the table says so.
//!
//! What the person is doing is read here, on the tick that sees the
//! panes: a codex started by hand (`launches::Seen`) holds its pane
//! until it finished a turn, a refusal newer than the start reached it,
//! its week renewed or another process took its place; a switch from
//! the badge menu holds the pane the same way but over the switch's own
//! new codex.  A pane in `codex login`, or whose home's `auth.json` was
//! written in the last two minutes, or whose screen shows codex's sign
//! in, is not moved.  The switch's own ten-minute cool-down still holds
//! a pane as before, as one of the B rows' inputs.

use std::path::Path;

use marspot_agent::switch::rules::{Permit, PersonState, Row};
use marspot_proc::ProcId;

use super::switch::By;
use super::CodexPlugin;
use crate::plugins::switch_guard::login;
use crate::plugins::claudecode::rooms::unix_now;
use crate::plugins::PluginHost;

/// A key this recent counts as the person at work (P3).
const TYPED_S: i64 = 5;

/// The row the allocation's move `why` is.
pub(super) fn plan_row(why: &str) -> Row {
    if why == "out" { Row::B1 } else { Row::B2 }
}

/// Who asks for a switch; one nobody asked for carries the switch
/// rules' leave, so a path that skipped them has no switch to ask for.
pub(super) enum Order {
    Menu,
    Credits(Permit),
    Plan(Permit),
}

impl Order {
    /// The table row that let an automatic switch go.
    pub(super) fn row(&self) -> Option<Row> {
        match self {
            Order::Menu => None,
            Order::Credits(p) | Order::Plan(p) => Some(p.row()),
        }
    }

    pub(super) fn by(&self) -> By {
        match self {
            Order::Menu => By::Menu,
            Order::Credits(_) => By::Credits,
            Order::Plan(_) => By::Plan,
        }
    }
}

impl CodexPlugin {
    /// Pane `sid`, whose shell session is `s`, runs codex `id` on
    /// `profile` with home `home`; `source` says how a person started
    /// it, when one did.
    pub(super) fn rules_saw(&mut self, host: &dyn PluginHost, s: &crate::observe::Session, (sid, id): (u64, ProcId), profile: Option<u8>, home: &Path, source: Option<String>) {
        let views = crate::plugins::peerbus::threads();
        let view = views.get(&sid).filter(|v| v.codex == id);
        self.guard.saw(host, sid, id, profile, source, view.map(|v| v.turn_running));
        if let Some((at, _)) = view.and_then(|v| v.ends.refused.clone()) {
            self.guard.refused(host, sid, at);
        }
        if let Some((p, renews)) = profile.and_then(|p| Some((p, self.alloc.week_renews(p)?))) {
            self.guard.week(host, sid, p, renews);
        }
        let seen = login::seen_now("codex", Some(s), &mut self.guard.creds, &[home.join("auth.json")], unix_now());
        self.guard.login(host, sid, profile, seen);
    }

    /// What the person at pane `sid` is doing: at work while its turn
    /// runs or a key came in the last five seconds.
    pub(super) fn person(&self, sid: u64) -> PersonState {
        let running = crate::plugins::peerbus::threads().get(&sid).is_some_and(|v| v.turn_running);
        let typed = crate::plugins::cold_restore::hub_last_typed(sid).is_some_and(|t| unix_now() - t < TYPED_S);
        self.guard.person(sid, running || typed, None)
    }

    /// The table's leave for `row` to move pane `sid` off `from`.
    pub(super) fn permit(&mut self, host: &dyn PluginHost, sid: u64, row: Row, from: u8) -> Option<Permit> {
        let mut p = self.person(sid);
        self.guard.judge(host, sid, row, Some(from), &mut p)
    }

    /// Before a tick judges anything: the core's answers about counts.
    pub(super) fn rules_inbox(&mut self, host: &dyn PluginHost) {
        let panes = &self.panes;
        self.guard.inbox(host, |sid| panes.contains_key(&sid), |sid| panes.get(&sid).map(|p| p.codex.pid));
    }

    /// After a tick over the panes `live` names: what the rules keep is
    /// settled and written.  A pane between two codexes keeps its holds.
    pub(super) fn rules_end(&mut self, host: &dyn PluginHost, live: impl Fn(u64) -> bool) {
        let seen: Vec<u64> = self.panes.keys().copied().collect();
        self.guard.settle_logins(host, &seen);
        let panes = &self.panes;
        self.guard.end_pass(host, live, |sid| panes.get(&sid).map(|p| p.codex.pid));
    }
}
