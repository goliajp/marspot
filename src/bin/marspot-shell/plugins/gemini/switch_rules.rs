//! The switch rules on gemini panes: the allocation's move of a pane
//! whose model its account refuses (row C1) is judged by the one table
//! and counted down when the table says so.
//!
//! What the person is doing is read on the tick that sees the panes: a
//! gemini started by hand (`launches::Seen`) holds its pane until it
//! finished a turn (its session file written and then quiet), a refusal
//! newer than the start reached it, or another process took its place;
//! a switch from the badge menu holds the pane over the new gemini it
//! starts, until a refusal newer than the switch.  A pane whose
//! `oauth_creds.json` was written in the last two minutes, or whose
//! screen shows gemini's sign in, is not moved.

use std::path::Path;
use std::time::{Duration, SystemTime};

use marspot_agent::switch::rules::{Permit, Row};
use marspot_proc::ProcId;

use super::pane::config_dir;
use super::GeminiPlugin;
use crate::plugins::claudecode::rooms::unix_now;
use crate::plugins::switch_guard::login;
use crate::plugins::PluginHost;

/// A session file written this recently means a turn is under way.
const TURN_QUIET: Duration = Duration::from_secs(20);

/// A key this recent counts as the person at work (P3).
const TYPED_S: i64 = 5;

/// What pane `sid`'s gemini is, as the tick saw it.
pub(super) struct Saw<'a> {
    pub sid: u64,
    pub gemini: ProcId,
    pub profile: Option<u8>,
    pub root: &'a Path,
    pub written: Option<SystemTime>,
    pub refused_at: Option<i64>,
}

impl GeminiPlugin {
    /// One gemini pane as the tick saw it, in shell session `s`.
    pub(super) fn rules_saw(&mut self, host: &dyn PluginHost, s: Option<&crate::observe::Session>, saw: Saw) {
        let Saw { sid, gemini, profile, root, written, refused_at } = saw;
        let account = crate::plugins::launches::account_of_profile(profile.unwrap_or(0));
        let locked = crate::plugins::pty_op::locks::held_since(sid).is_some();
        let source = self.launched.saw(sid, "gemini", gemini, &account, locked);
        let busy = written.map(|w| w.elapsed().is_ok_and(|e| e < TURN_QUIET));
        self.guard.saw(host, sid, gemini, profile, source, busy);
        if let Some(at) = refused_at {
            self.guard.refused(host, sid, at);
        }
        let creds = config_dir(root).join("oauth_creds.json");
        let seen = login::seen_now("gemini", s, &[creds], unix_now());
        self.guard.login(host, sid, profile, seen);
    }

    /// The table's leave for row C1 to move pane `sid` off `from`.
    pub(super) fn permit(&mut self, host: &dyn PluginHost, sid: u64, from: u8) -> Option<Permit> {
        let typed = crate::plugins::cold_restore::hub_last_typed(sid).is_some_and(|t| unix_now() - t < TYPED_S);
        let mut p = self.guard.person(sid, typed, None);
        self.guard.judge(host, sid, Row::C1, Some(from), &mut p)
    }

    pub(super) fn rules_inbox(&mut self, host: &dyn PluginHost) {
        let panes = &self.panes;
        self.guard.inbox(host, |sid| panes.contains_key(&sid), |sid| panes.get(&sid).map(|p| p.worker.pid));
    }

    /// After a tick over the panes `live` names.
    pub(super) fn rules_end(&mut self, host: &dyn PluginHost, live: impl Fn(u64) -> bool + Copy) {
        let seen: Vec<u64> = self.panes.keys().copied().collect();
        self.guard.settle_logins(host, &seen);
        self.launched.end_pass(live);
        let panes = &self.panes;
        self.guard.end_pass(host, live, |sid| panes.get(&sid).map(|p| p.worker.pid));
    }
}
