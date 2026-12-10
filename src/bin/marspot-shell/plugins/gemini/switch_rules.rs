//! The switch rules on gemini panes: the allocation's move of a pane
//! whose model its account refuses (row C1) is judged by the one table
//! and counted down when the table says so.
//!
//! What the person is doing is read on the tick that sees the panes: a
//! gemini started by hand (`launches::Seen`) holds its pane until a
//! turn that did not fail ended after the start (gemini's `AfterAgent` hook, as the
//! message process keeps it; a message never starts a gemini turn, so
//! every turn there is the person's), a refusal newer than the start
//! reached it, or another process took its place; a switch from the
//! badge menu, or a hand-off to gemini from another agent's menu, holds
//! the pane over the new gemini, until a refusal newer than the switch.
//! A pane whose `oauth_creds.json` appeared or changed account in the
//! last two minutes (not a token refresh), or whose screen shows
//! gemini's sign in, is not moved; an account whose login the feed
//! reads as lapsed or about to is the P4b column.

use std::path::{Path, PathBuf};

use marspot::shell_proto::BusyWhy;
use marspot_agent::switch::rules::{Permit, Row};
use marspot_proc::ProcId;

use super::pane::{config_dir, profile_dirs, profile_switch_op, PaneGemini};
use super::{session_by_id, GeminiPlugin};
use crate::plugins::claudecode::rooms::unix_now;
use crate::plugins::switch_guard::{lapse, login};
use crate::plugins::{LogLevel, PluginHost};

/// A key this recent counts as the person at work (P3).
const TYPED_S: i64 = 5;

/// What pane `sid`'s gemini is, as the tick saw it.
pub(super) struct Saw<'a> {
    pub sid: u64,
    pub gemini: ProcId,
    pub profile: Option<u8>,
    pub root: &'a Path,
    pub session: Option<&'a str>,
    pub refused_at: Option<i64>,
}

impl GeminiPlugin {
    /// One gemini pane as the tick saw it, in shell session `s`.
    pub(super) fn rules_saw(&mut self, host: &dyn PluginHost, s: Option<&crate::observe::Session>, saw: Saw) {
        let Saw { sid, gemini, profile, root, session, refused_at } = saw;
        let account = crate::plugins::launches::account_of_profile(profile.unwrap_or(0));
        let locked = crate::plugins::pty_op::locks::held_since(sid).is_some();
        let source = self.launched.saw(sid, "gemini", gemini, &account, locked);
        let done = self.guard.hook_done(sid, session, true);
        self.guard.saw(host, sid, gemini, profile, source, done);
        if let Some(at) = refused_at {
            self.guard.refused(host, sid, at);
        }
        let files = [config_dir(root).join("oauth_creds.json")];
        let seen = login::seen_now("gemini", s, &mut self.guard.creds, &files, unix_now());
        // gemini rewrites this file on its hourly token refresh too, so a refresh during a screen login completes that login
        self.guard.creds_written(sid, &files);
        self.guard.login(host, sid, profile, seen);
    }

    /// A switch of pane `sid` to account `profile` picked from the badge
    /// menu: the pane is moved and held there as a pick.
    pub(super) fn switch_by_menu(&mut self, host: &dyn PluginHost, sid: u64, pane: &PaneGemini, profile: u8) {
        let warn = |tag: &str, why: &str| {
            host.log(LogLevel::Warn, tag, &format!("pane {sid}: {why}; not switching"));
        };
        let Some((_, dir)) = profile_dirs().into_iter().find(|(n, _)| *n == profile) else {
            return warn("profile.gone", &format!("profile {profile} no longer exists"));
        };
        let (Some(session), Some(cwd)) = (pane.session.as_deref(), pane.cwd.as_deref()) else {
            return warn("cycle.no_session", "its session could not be told");
        };
        // Sessions live inside the home.  One that the target home does
        // not hold cannot be resumed there, and finding that out after
        // the running gemini was stopped would leave the pane with
        // neither.
        if session_by_id(&config_dir(&dir), cwd, session).is_none() {
            return warn("cycle.session_not_there", &format!("profile {profile} does not hold session {session}"));
        }
        let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return };
        let Some(op) = profile_switch_op(pane, profile, &dir, session, &home).map(|op| op.card(switch_card(pane, profile, BusyWhy::AccountAsked, session))) else {
            return warn("cycle.no_command", "the resume line cannot be built");
        };
        match host.submit_pty_op(sid, op) {
            Ok(()) => self.guard.picked(host, sid, profile),
            Err(e) => host.log(LogLevel::Warn, "cycle.submit_failed", &format!("pane {sid}: {e}")),
        }
    }

    /// The table's leave for row C1 to move pane `sid` off `from`.
    pub(super) fn permit(&mut self, host: &dyn PluginHost, sid: u64, from: u8) -> Option<Permit> {
        let now = unix_now();
        let typed = crate::plugins::cold_restore::hub_last_typed(sid).is_some_and(|t| now - t < TYPED_S);
        let feed = marspot::paths::state_root().join("usage/gemini-usage.json");
        let name = if from == 0 { "Gemini".to_string() } else { format!("Gemini {from}") };
        let lapsed = lapse::lapsed(&feed, marspot::cc_usage::login::LoginAgent::Gemini, &name, now);
        let mut p = self.guard.person(sid, typed, lapsed);
        self.guard.judge(host, sid, Row::C1, Some(from), &mut p)
    }

    pub(super) fn rules_inbox(&mut self, host: &dyn PluginHost) {
        self.guard.take_handed(host, crate::plugins::handoff::Agent::Gemini);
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

/// The card over a pane whose gemini moves to account `to`.
pub(super) fn switch_card(pane: &PaneGemini, to: u8, why: BusyWhy, session: &str) -> crate::plugins::pty_op::card::Card {
    use crate::plugins::pty_op::card::{Card, SwitchSteps};
    let from = pane.profile.map_or_else(|| "default".to_string(), |n| format!("P{n}"));
    let at = SwitchSteps { quit: "hold_settle", start: "resume", resume: "await_process" };
    // no move of a gemini pane tells the session first
    Card::switch("gemini", pane.model.as_deref(), pane.cwd.as_deref(), (why, &from, &format!("P{to}")), session, at, false)
}
