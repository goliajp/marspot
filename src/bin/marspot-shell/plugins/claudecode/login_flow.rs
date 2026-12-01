//! A claude pane in a login flow (the switch rules' P4a column): no
//! automatic move takes it while the person logs in, nor for two
//! minutes after (then a claude started by hand holds it as P1).
//!
//! Three readings, taken generously: the session record's `/login`
//! (read on the scan thread from the tail it already has), a login
//! process anywhere in the pane (`claude auth login`), and the pane's
//! screen showing a login screen.  The screen is read only when a move
//! of the pane would otherwise be made, and again on every scan while
//! it showed one.  A login's start and end are facts in the event log
//! (`login_flow`) and lines of `svc.switch.person`.

use std::collections::HashMap;

use marspot_adapters::login;
use marspot_agent::switch::rules::{self, PersonState, Row, Verdict};

use super::allocation_events::Event;
use super::*;

const KIND: &str = "login_flow";

/// Since when pane `session`'s claude has been in a login flow at
/// `now`, and what shows it: its record's `tail`, or a login process
/// in the pane.
pub(super) fn read(tail: Option<&str>, session: Option<&crate::observe::Session>, now: i64) -> Option<(i64, &'static str)> {
    let procs = session.into_iter().flat_map(|s| s.descendants.iter());
    let by_proc = procs.filter(|p| p.argv.as_deref().is_some_and(|a| login::login_argv("claude", a))).map(|p| p.row.start_unix as i64).min();
    let by_records = tail.and_then(login::claude_records).and_then(|f| f.since(now));
    match (by_proc, by_records) {
        (Some(p), r) if r.is_none_or(|r| p <= r) => Some((p, "process")),
        (_, Some(r)) => Some((r, "records")),
        _ => None,
    }
}

/// The panes in a login flow, as last said.  Bounded by the panes.
pub(super) struct Logins {
    /// Since when, what showed it, and on which account.
    on: HashMap<u64, (i64, &'static str, u8)>,
    /// What a pane shows; a test gives its own.
    pub(super) screen: fn(u64) -> Option<String>,
}

impl Default for Logins {
    fn default() -> Self {
        Logins { on: HashMap::new(), screen: |sid| marspot::pane_read::screen(sid, 0).ok() }
    }
}

impl std::fmt::Debug for Logins {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Logins").field("on", &self.on).finish_non_exhaustive()
    }
}

impl Logins {
    pub(super) fn retain(&mut self, live: impl Fn(u64) -> bool) {
        self.on.retain(|sid, _| live(*sid));
    }

    fn on_screen(&self, sid: u64) -> bool {
        (self.screen)(sid).is_some_and(|s| login::login_screen("claude", &s))
    }
}

impl ClaudecodePlugin {
    /// Since when pane `sid` has been in a login flow, as this scan
    /// reads it; a start or an end said.  A login seen on the screen
    /// is looked for again while it lasts.
    pub(super) fn login_of(&mut self, host: &dyn PluginHost, sid: u64, profile: u8, result: &ScanResult) -> Option<i64> {
        let now = rooms::unix_now();
        let seen = match result.logins.get(&sid) {
            Some(&l) => Some(l),
            None => match self.rules.logins.on.get(&sid) {
                Some(&(since, "screen", _)) if self.rules.logins.on_screen(sid) => Some((since, "screen")),
                _ => None,
            },
        };
        self.say_login(host, sid, profile, seen, now);
        seen.map(|(since, _)| since)
    }

    /// Every login last said is read again on each scan, so one whose
    /// pane is no longer judged by the rules still ends: `logging_in_now`
    /// trusts what was last said.
    pub(super) fn settle_logins(&mut self, host: &dyn PluginHost, result: &ScanResult) {
        let mut on: Vec<(u64, u8)> = self.rules.logins.on.iter().map(|(&sid, &(_, _, profile))| (sid, profile)).collect();
        marspot_sort::all(&mut on);
        for (sid, profile) in on {
            self.login_of(host, sid, profile, result);
        }
    }

    /// Pane `sid`, of person `p`, would be moved by one of `rows`: if
    /// its screen shows a login, it is in P4a from now.
    pub(super) fn login_on_screen(&mut self, host: &dyn PluginHost, sid: u64, profile: u8, rows: &[Row], p: &mut PersonState) {
        let moves = rows.iter().any(|&r| matches!(rules::may_move_unasked(r, p), Verdict::Move(_)));
        if p.logging_in.is_some() || !moves || !self.rules.logins.on_screen(sid) {
            return;
        }
        let now = rooms::unix_now();
        self.say_login(host, sid, profile, Some((now, "screen")), now);
        p.logging_in = Some(now);
    }

    /// Whether pane `sid` shows a login screen as an automatic move of
    /// it is about to start: the move is not made, and the pane is in
    /// P4a from now.
    pub(super) fn logging_in_now(&mut self, host: &dyn PluginHost, sid: u64, profile: u8) -> bool {
        if self.rules.logins.on.contains_key(&sid) || self.rules.logins.on_screen(sid) {
            let now = rooms::unix_now();
            if !self.rules.logins.on.contains_key(&sid) {
                self.say_login(host, sid, profile, Some((now, "screen")), now);
            }
            host.log(LogLevel::Info, "svc.switch.rule", &format!("sid={sid} agent=claude row=- col=P4a verdict=hold why=logging_in from=P{profile}"));
            return true;
        }
        false
    }

    /// The pane's login as `seen` now: its start or end, when either
    /// is new, written as a fact and said.
    fn say_login(&mut self, host: &dyn PluginHost, sid: u64, profile: u8, seen: Option<(i64, &'static str)>, now: i64) {
        let before = self.rules.logins.on.get(&sid).map(|&(since, by, _)| (since, by));
        if before.map(|b| b.0) == seen.map(|s| s.0) {
            return;
        }
        let (on, (since, by)) = match (seen, before) {
            (Some(s), _) => (1, s),
            (None, Some(b)) => (0, b),
            (None, None) => return,
        };
        match seen {
            Some(s) => self.rules.logins.on.insert(sid, (s.0, s.1, profile)),
            None => self.rules.logins.on.remove(&sid),
        };
        let detail = format!("occurred_at={} on={on} by={by} since={since}", if on == 1 { since } else { now });
        let ev = Event { at: now, sid, kind: KIND.into(), profile: Some(profile), class: "-".into(), detail };
        if let Err(e) = self.alloc_moved.log().append(&ev) {
            host.log(LogLevel::Warn, "alloc.events_failed", &format!("{e}"));
        }
        let line = format!("sid={sid} col=P4a on={on} why=logging_in by={by} account=P{profile} since={since}");
        host.log(LogLevel::Info, "svc.switch.person", &line);
    }
}
