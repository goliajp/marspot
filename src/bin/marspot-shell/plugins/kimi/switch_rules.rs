//! The switch rules on kimi panes: a pane whose account is out (row
//! D1) and a resting pane the allocation plans elsewhere (D2) are
//! judged by the one table before they are handed on, and counted down
//! when the table says so.
//!
//! What the person is doing is read on the tick that sees the panes: a
//! kimi started by hand (`launches::Seen`) holds its pane until a turn
//! the person started ended (kimi's `Stop` hook with nothing left to
//! hand over, as the message process keeps it, of a turn no message
//! started, though mail may have been handed at its stop: the line
//! marspot types to wake a pane for its mail starts a turn that takes
//! the mail), a quota refusal newer than the
//! start reached it, its account's week renewed or another process
//! took its place; a switch from the badge menu, or a hand-off to kimi
//! from another agent's menu, holds the pane the same way, over the new
//! kimi.  A pane in `kimi login` is not moved, and an account
//! the feed reads as signed out or about to be is the P4b column.

use marspot_agent::switch::rules::{Permit, Row};
use marspot_peer::registry::Status;

use super::{accounts, quota, KimiPlugin, PaneKimi};
use crate::plugins::claudecode::rooms::unix_now;
use crate::plugins::switch_guard::{login, Gate};
use crate::plugins::PluginHost;

/// A key this recent counts as the person at work (P3).
const TYPED_S: i64 = 5;

fn busy(pane: &PaneKimi) -> Option<bool> {
    match pane.facts.as_ref()?.status {
        Status::Busy | Status::Waiting => Some(true),
        Status::Idle => Some(false),
        Status::Unknown => None,
    }
}

impl KimiPlugin {
    /// Pane `sid`, in shell session `s`, runs `pane`'s kimi.
    pub(super) fn rules_saw(&mut self, host: &dyn PluginHost, s: &crate::observe::Session, sid: u64, pane: &PaneKimi) {
        let account = crate::plugins::launches::account_of_profile(pane.profile.unwrap_or(0));
        let locked = crate::plugins::pty_op::locks::held_since(sid).is_some();
        let source = self.launched.saw(sid, "kimi", pane.proc, &account, locked);
        let done = self.guard.hook_done(sid, pane.session.as_deref(), false);
        self.guard.saw(host, sid, pane.proc, pane.profile, source, done);
        if let Some(f) = pane.facts.as_ref().and_then(|f| f.failure.as_ref()).filter(|f| quota::is_quota(f)) {
            self.guard.refused(host, sid, f.at);
        }
        let usage = self.balance.usage.as_ref();
        if let Some((p, renews)) = pane.profile.and_then(|p| Some((p, accounts::week_renews(usage, p)?))) {
            self.guard.week(host, sid, p, renews);
        }
        let seen = login::seen_now("kimi", Some(s), &mut self.guard.creds, &[], unix_now());
        self.guard.login(host, sid, pane.profile, seen);
    }

    /// The table's leave for `row` to move pane `sid` off `from`.
    fn permit(&mut self, host: &dyn PluginHost, sid: u64, row: Row, from: u8) -> Option<Permit> {
        let now = unix_now();
        let working = self.panes.get(&sid).and_then(busy) == Some(true);
        let typed = crate::plugins::cold_restore::hub_last_typed(sid).is_some_and(|t| now - t < TYPED_S);
        let lapsed = accounts::login_lapsed(self.balance.usage.as_ref(), from, now).then_some(now);
        let mut p = self.guard.person(sid, working || typed, lapsed);
        self.guard.judge(host, sid, row, Some(from), &mut p)
    }

    /// The table's leave for the move of pane `sid` by `row` from `from`
    /// to `to`, once its countdown ran out; none while it holds or counts.
    pub(super) fn may_go(&mut self, host: &dyn PluginHost, sid: u64, row: Row, (from, to): (u8, u8)) -> Option<Permit> {
        let permit = self.permit(host, sid, row, from)?;
        match self.guard.count(host, sid, permit, (from, to), true) {
            Gate::Go(permit) => Some(permit),
            Gate::Wait | Gate::Off => None,
        }
    }

    pub(super) fn rules_inbox(&mut self, host: &dyn PluginHost) {
        self.guard.take_handed(host, crate::plugins::handoff::Agent::Kimi);
        let panes = &self.panes;
        self.guard.inbox(host, |sid| panes.contains_key(&sid), |sid| panes.get(&sid).map(|p| p.proc.pid));
    }

    /// After a tick over the panes `live` names.
    pub(super) fn rules_end(&mut self, host: &dyn PluginHost, live: impl Fn(u64) -> bool + Copy) {
        let seen: Vec<u64> = self.panes.keys().copied().collect();
        self.guard.settle_logins(host, &seen);
        self.launched.end_pass(live);
        let panes = &self.panes;
        self.guard.end_pass(host, live, |sid| panes.get(&sid).map(|p| p.proc.pid));
    }
}

#[cfg(test)]
#[path = "switch_rules_tests.rs"]
mod tests;
