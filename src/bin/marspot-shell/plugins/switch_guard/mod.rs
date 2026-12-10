//! The switch rules on the panes of codex, gemini and kimi: what the
//! person at a pane is doing, every automatic move judged by the one
//! table (`may_move_unasked`) and logged with its row
//! (`svc.switch.rule agent=<agent>`), and the countdown before a move
//! the table lets go after one.
//!
//! What a person did is a fact in the agent's event log
//! (`started_by_hand`, `picked_by_hand`, `login_flow`,
//! `countdown_cancelled`) and a line of `svc.switch.person`; the holds
//! it leaves and the retries after cancels are kept beside the plugin's
//! state (`switch_holds.tsv`, `switch_retry.tsv`), so a restart of the
//! shell keeps them.

mod count;
pub(crate) mod creds;
pub(crate) mod holds;
mod inputs;
pub(crate) mod lapse;
pub(crate) mod login;
pub(crate) mod turn_ends;
#[cfg(test)]
pub(crate) mod tests;
#[cfg(test)]
mod l3_tests;
#[cfg(test)]
mod recorded_tests;

use std::collections::HashMap;
use std::path::PathBuf;

use marspot_adapters::login::Screen;
use marspot_agent::switch::rules::{self, Col, Permit, PersonState, Row, Verdict};
use marspot_proc::ProcId;

pub(crate) use count::Gate;
use holds::{By, End, Holds};
use login::{Change, Logins};

use crate::plugins::claudecode::allocation_events::{Event, EventLog};
use crate::plugins::claudecode::countdown::Counts;
use crate::plugins::claudecode::rooms::unix_now;
use crate::plugins::{LogLevel, PluginHost};

const HOLDS_FILE: &str = "switch_holds.tsv";
const RETRY_FILE: &str = "switch_retry.tsv";

pub(crate) struct Guard {
    agent: &'static str,
    holds: Holds,
    logins: Logins,
    pub(crate) creds: creds::CredFiles,
    /// The last judgement per pane and row, said only when it changes.
    said: HashMap<(u64, Row), String>,
    counts: Counts,
    protected: Option<(usize, usize)>,
    events: Option<EventLog>,
    /// What a pane shows; a test gives its own.
    pub(crate) screen: fn(u64) -> Option<String>,
    /// The time now, in unix seconds; a test gives its own.
    pub(crate) clock: fn() -> i64,
    /// gemini's and kimi's turn ends, as their hooks reported them.
    pub(crate) turns: turn_ends::HookTurns,
}

impl Guard {
    pub(crate) fn new(agent: &'static str) -> Self {
        Guard {
            agent,
            holds: Holds::default(),
            logins: Logins::default(),
            creds: creds::CredFiles::default(),
            said: HashMap::new(),
            counts: Counts::default(),
            protected: None,
            events: None,
            screen: |sid| marspot::pane_read::screen(sid, 0).ok(),
            clock: unix_now,
            turns: turn_ends::HookTurns::default(),
        }
    }

    /// What was kept before the shell started, and where the facts go.
    pub(crate) fn load(&mut self, host: &dyn PluginHost, events_dir: PathBuf) {
        self.events = Some(EventLog::for_agent(events_dir, self.agent));
        let Ok(dir) = host.state_dir() else { return };
        if let Ok(text) = std::fs::read_to_string(dir.join(HOLDS_FILE)) {
            self.holds = Holds::decode(&text);
        }
        if let Ok(text) = std::fs::read_to_string(dir.join(RETRY_FILE)) {
            self.counts = Counts::decode(&text);
        }
    }

    fn fact(&mut self, host: &dyn PluginHost, sid: u64, kind: &str, profile: Option<u8>, detail: String) {
        let Some(log) = self.events.as_mut() else { return };
        let ev = Event { at: (self.clock)(), sid, kind: kind.into(), profile, class: "-".into(), detail };
        if let Err(e) = log.append(&ev) {
            host.log(LogLevel::Warn, "alloc.events_failed", &format!("{e}"));
        }
    }

    /// Pane `sid` runs agent `id` on `profile`; the last turn there that
    /// the person started ended at `done`, when known; `source` says how
    /// a person started it, when one did (`Seen`).
    pub(crate) fn saw(&mut self, host: &dyn PluginHost, sid: u64, id: ProcId, profile: Option<u8>, source: Option<String>, done: Option<i64>) {
        if let Some(end) = self.holds.saw(sid, id, done) {
            self.lift(host, sid, end);
        }
        let Some(source) = source else { return };
        let started = (id.start_us / 1_000_000) as i64;
        let at = if started > 0 { started } else { (self.clock)() };
        self.holds.note(sid, at, By::Hand(id), profile);
        self.person_moved(host, sid, "started_by_hand");
        let detail = format!("occurred_at={at} pid={} start_us={} source={source}", id.pid, id.start_us);
        self.fact(host, sid, "started_by_hand", profile, detail);
        let account = profile.map_or("-".into(), |p| format!("P{p}"));
        let line = format!("sid={sid} col=P1 on=1 why=started_by_hand pid={} account={account} source={source} since={at}", id.pid);
        host.log(LogLevel::Info, "svc.switch.person", &line);
    }

    /// The person switched pane `sid` to `profile` from its badge or menu.
    pub(crate) fn picked(&mut self, host: &dyn PluginHost, sid: u64, profile: u8) {
        let at = (self.clock)();
        self.holds.note(sid, at, By::Pick, Some(profile));
        self.person_moved(host, sid, "picked");
        self.fact(host, sid, "picked_by_hand", Some(profile), format!("occurred_at={at}"));
        host.log(LogLevel::Info, "svc.switch.person", &format!("sid={sid} col=P2 on=1 why=picked account=P{profile} since={at}"));
    }

    /// A refusal at `at` reached pane `sid`: a hold older ends.
    pub(crate) fn refused(&mut self, host: &dyn PluginHost, sid: u64, at: i64) {
        if self.holds.refused(sid, at) {
            self.lift(host, sid, End::Refused);
        }
    }

    /// A refusal at `at` that the agent started at `started` shows on
    /// pane `sid`'s screen: a hold older than both ends.
    pub(crate) fn refused_on_screen(&mut self, host: &dyn PluginHost, sid: u64, at: i64, started: i64) {
        if self.holds.refused_from(sid, at, started) {
            self.lift(host, sid, End::Refused);
        }
    }

    /// Pane `sid` is on `profile`, whose week ends at `renews`.
    pub(crate) fn week(&mut self, host: &dyn PluginHost, sid: u64, profile: u8, renews: i64) {
        if self.holds.week(sid, profile, renews) {
            self.lift(host, sid, End::WeekRenewed);
        }
    }

    fn lift(&mut self, host: &dyn PluginHost, sid: u64, end: End) {
        if let Some(by) = self.holds.release(sid) {
            host.log(LogLevel::Info, "svc.switch.person", &format!("sid={sid} col={} on=0 why={}", by.col(), end.word()));
        }
    }

    /// What pane `sid` shows of a login now (`login::seen_now`), on
    /// `profile`: a start or an end is said and written.  A login seen
    /// on the screen is looked for there again while it lasts.
    pub(crate) fn login(&mut self, host: &dyn PluginHost, sid: u64, profile: Option<u8>, seen: Option<(i64, &'static str)>) {
        let now = (self.clock)();
        let change = match seen {
            None if self.logins.by(sid) == Some("screen") => {
                let shown = self.shown(sid);
                self.logins.screen(sid, shown, now)
            }
            _ => self.logins.read(sid, seen, now),
        };
        self.say_login(host, sid, profile, change, now);
    }

    /// Pane `sid`'s credential `files` as `login::seen_now` last read
    /// them: one written during a screen login completes it.
    pub(crate) fn creds_written(&mut self, sid: u64, files: &[PathBuf]) {
        if let Some(at) = files.iter().filter_map(|f| self.creds.written_at(f)).max() {
            self.logins.written(sid, at);
        }
    }

    /// What pane `sid`'s screen shows of the agent's login.
    fn shown(&self, sid: u64) -> Option<Screen> {
        (self.screen)(sid).and_then(|s| marspot_adapters::login::screen_state(self.agent, &s))
    }

    fn say_login(&mut self, host: &dyn PluginHost, sid: u64, profile: Option<u8>, change: Option<Change>, now: i64) {
        let Some(change) = change else { return };
        let (on, l) = match change {
            Change::On(l) => (1, l),
            Change::Off(l) => (0, l),
        };
        let detail = format!("occurred_at={} on={on} by={} since={}", if on == 1 { l.since } else { now }, l.by, l.since);
        self.fact(host, sid, "login_flow", profile, detail);
        let account = profile.map_or("-".into(), |p| format!("P{p}"));
        let line = format!("sid={sid} col=P4a on={on} why=logging_in by={} account={account} since={}", l.by, l.since);
        host.log(LogLevel::Info, "svc.switch.person", &line);
    }

    /// Panes in a login flow not seen this pass, their agent gone: a
    /// screen login is over at once, any other ends in its own time.
    pub(crate) fn settle_logins(&mut self, host: &dyn PluginHost, seen: &[u64]) {
        let now = (self.clock)();
        for sid in self.logins.sids().into_iter().filter(|s| !seen.contains(s)) {
            let change = if self.logins.by(sid) == Some("screen") { self.logins.screen(sid, None, now) } else { self.logins.read(sid, None, now) };
            self.say_login(host, sid, None, change, now);
        }
    }

    /// What the person at pane `sid` is doing: `at_work` a turn running
    /// or a key lately, `lapsed` since when its account's login has
    /// lapsed or is about to.
    pub(crate) fn person(&self, sid: u64, at_work: bool, lapsed: Option<i64>) -> PersonState {
        let held = self.holds.held(sid);
        PersonState {
            locked: crate::plugins::pty_op::locks::held_since(sid),
            logging_in: self.logins.since(sid),
            started_by_hand: held.and_then(|(by, at)| matches!(by, By::Hand(_)).then_some(at)),
            picked: held.and_then(|(by, at)| (by == By::Pick).then_some(at)),
            login_lapsed: lapsed,
            at_work: at_work.then(self.clock),
        }
    }

    /// The table's answer for moving pane `sid` off `from` by `row`,
    /// said when it changes.  A pane about to move whose screen shows a
    /// login is in a login flow from now.
    pub(crate) fn judge(&mut self, host: &dyn PluginHost, sid: u64, row: Row, from: Option<u8>, p: &mut PersonState) -> Option<Permit> {
        let mut v = rules::may_move_unasked(row, p);
        if let Some(shown) = (matches!(v, Verdict::Move(_)) && p.logging_in.is_none()).then(|| self.shown(sid)).flatten() {
            let now = (self.clock)();
            self.login(host, sid, from, Some((now, "screen")));
            self.logins.screen(sid, Some(shown), now);
            p.logging_in = Some(now);
            v = rules::may_move_unasked(row, p);
        }
        let (col, why) = match &v {
            Verdict::Hold { col, why } => (*col, why.word()),
            Verdict::Move(permit) => (permit.col(), "-"),
        };
        if matches!(v, Verdict::Hold { .. }) && self.counts.running.get(&sid).is_some_and(|r| r.row == row) {
            self.withdraw(host, sid, if col == Col::P5 { "locked" } else { "protected" });
        }
        let key = format!("{} {}", col.id(), v.word());
        if self.said.get(&(sid, row)) != Some(&key) {
            self.said.insert((sid, row), key);
            let since = p.since(col).map_or("-".into(), |s| s.to_string());
            let from = from.map_or("-".into(), |f| format!("P{f}"));
            let line = format!("sid={sid} agent={} row={} col={} verdict={} why={why} since={since} from={from}", self.agent, row.id(), col.id(), v.word());
            host.log(LogLevel::Info, "svc.switch.rule", &line);
        }
        match v {
            Verdict::Move(permit) => Some(permit),
            Verdict::Hold { .. } => None,
        }
    }

    /// How many panes no automatic move takes, said when it changes.
    fn say_protected(&mut self, host: &dyn PluginHost) {
        let n = self.holds.counts();
        if self.protected.replace(n) != Some(n) {
            let line = format!("agent={} p1={} p2={}: panes left where a person started or placed them", self.agent, n.0, n.1);
            host.log(LogLevel::Info, "svc.switch.protected", &line);
        }
    }

    fn persist(&mut self, host: &dyn PluginHost) {
        let holds = std::mem::take(&mut self.holds.dirty).then(|| self.holds.encode());
        let retry = std::mem::take(&mut self.counts.dirty).then(|| self.counts.encode());
        let Ok(dir) = host.state_dir() else { return };
        let written = [holds.map(|t| std::fs::write(dir.join(HOLDS_FILE), t)), retry.map(|t| std::fs::write(dir.join(RETRY_FILE), t))];
        for e in written.into_iter().flatten().filter_map(Result::err) {
            host.log(LogLevel::Warn, "svc.switch.persist_failed", &format!("{e}"));
        }
    }

    pub(crate) fn retain(&mut self, live: impl Fn(u64) -> bool) {
        self.holds.retain(&live);
        self.logins.retain(&live);
        self.said.retain(|(sid, _), _| live(*sid));
        self.counts.retain(&live);
    }
}
