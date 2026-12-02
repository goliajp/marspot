//! The switch rules on claude's panes: what the person at a pane is
//! doing, read before any automatic move of this scan is judged, and
//! every judgement logged with its table row (`svc.switch.rule`).
//!
//! A claude a person started in a pane themselves (not marspot, a
//! helper or a kept pane) holds the pane where it started until it has
//! finished a turn a person started, its own model is refused after
//! the start, its account's week renews, or another process takes its
//! place.  A pick holds longer: the turn does not end it.  The start is a
//! fact in the event log (`started_by_hand`); the hold is kept with the
//! picks, so a restart of the shell keeps it.
//!
//! A pane in a login flow is not moved either (`login_flow`), nor is a
//! lost login a reason to end a pick or a start by hand.

use marspot_term::id_hash::IdMap;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use marspot_agent::switch::rules::{self, Col, Leave, Permit, PersonState, Row, Verdict};

use super::allocation_events::Event;
use super::manual_pick::By;
use super::*;
use crate::plugins::launches;

/// The kind of the fact.
const STARTED: &str = "started_by_hand";

/// How long after marspot started a move of a pane the first new
/// claude in it is taken as that move's: a resume reads its whole
/// transcript before the scan can bind it.
const CYCLE_LANDS: Duration = Duration::from_secs(300);

/// What the rules keep per pane.  Bounded by the panes: a pane gone is
/// forgotten.
#[derive(Debug, Default)]
pub(super) struct State {
    /// The last judgement per row, so a line is written only when it
    /// changes.
    said: HashMap<(u64, Row), String>,
    /// Moves marspot started: when, and the claude they replace.
    cycled: IdMap<u64, (Instant, pidtree::ProcId)>,
    /// Panes held by P1 and by P2, as last said.
    protected: Option<(usize, usize)>,
    pub(super) logins: super::login_flow::Logins,
    /// Countdowns before automatic moves, and retries after cancels.
    pub(super) counts: super::countdown::Counts,
}

impl State {
    pub(super) fn retain(&mut self, live: impl Fn(u64) -> bool) {
        self.said.retain(|(sid, _), _| live(*sid));
        self.cycled.retain(|sid, _| live(*sid));
        self.logins.retain(&live);
        self.counts.retain(live);
    }

    /// marspot started moving pane `sid` off claude `from`.
    pub(super) fn cycled(&mut self, sid: u64, from: pidtree::ProcId) {
        self.cycled.insert(sid, (Instant::now(), from));
    }
}

impl ClaudecodePlugin {
    /// The claudes people started by hand since the last scan, noted
    /// before this scan's moves are judged; and the end of the hold of
    /// each one whose pane now runs another process.
    pub(super) fn note_hand_starts(&mut self, host: &dyn PluginHost, result: &ScanResult) {
        // a pane a person handed to claude from another agent's menu
        // stays where they put it, as a pick
        for h in crate::plugins::handoff::handed::take(crate::plugins::handoff::Agent::Claude) {
            let line = format!("sid={} agent=claude account=P{} at={}: handed here by hand, held as a pick", h.sid, h.profile, h.at);
            host.log(LogLevel::Info, "svc.switch.handed", &line);
            self.picked_by_hand(host, h.sid, h.at, Some(h.profile));
        }
        let mut sids: Vec<u64> = result.new_meta.keys().copied().collect();
        marspot_sort::all(&mut sids);
        for sid in sids {
            let meta = &result.new_meta[&sid];
            if self.picks.exited(sid, meta.claude) {
                let line = format!("sid={sid} on P{}: the claude started there by hand is gone", meta.profile_num);
                self.lift_pick(host, sid, "exited", &line);
            }
            let turned = result.turns_done.get(&sid).copied();
            if let (Some((By::Hand(_), at)), Some(done)) = (self.picks.held(sid), turned)
                && done > at
            {
                let line = format!("sid={sid} on P{}: the claude started there by hand finished a turn at {done}", meta.profile_num);
                self.lift_pick(host, sid, "turn_done", &line);
            }
            let marspots = self.marspot_moving(sid, meta.claude);
            let source = self.cold.seen.saw(sid, "claude", meta.claude, &launches::account_of_profile(meta.profile_num), marspots);
            if let Some(source) = source.filter(|_| !result.helpers.is_helper(sid)) {
                let started = (meta.claude.start_us / 1_000_000) as i64;
                let at = if started > 0 { started } else { rooms::unix_now() };
                self.started_by_hand(host, sid, meta.claude, at, meta.profile_num, &source);
            }
        }
        self.cold.seen.end_pass(|sid| result.sessions_seen.contains(&sid));
        self.say_protected(host);
    }

    /// How many panes no automatic move takes, said when it changes:
    /// after a restart the person starts claude by hand in many panes,
    /// and none of them is scheduled until its hold ends.
    fn say_protected(&mut self, host: &dyn PluginHost) {
        let (hand, picked) = self.picks.counts();
        if self.rules.protected.replace((hand, picked)) != Some((hand, picked)) {
            let line = format!("p1={hand} p2={picked}: panes left where a person started or placed them");
            host.log(LogLevel::Info, "svc.switch.protected", &line);
        }
    }

    /// Whether a move marspot made is under way in pane `sid`, which
    /// runs claude `bound`: the queue holds the pane, a move of it has
    /// not landed, or `bound` is the first new claude since marspot
    /// started one (used up by that claude).  Such a claude is not one
    /// a person started, though its launch was not claimed in time.
    pub(super) fn marspot_moving(&mut self, sid: u64, bound: pidtree::ProcId) -> bool {
        let landing = |at: &Instant| at.elapsed() < rebalance::LANDING;
        let cycled = match self.rules.cycled.get(&sid) {
            Some((at, from)) if at.elapsed() < CYCLE_LANDS => *from != bound,
            _ => false,
        };
        if cycled {
            self.rules.cycled.remove(&sid);
        }
        cycled
            || pty_op::locks::held_since(sid).is_some()
            || self.moved_at.get(&sid).is_some_and(landing)
            || self.rebalanced.get(&sid).is_some_and(|(at, _)| landing(at))
    }

    /// A person started claude `id` in pane `sid` at `at`, on `profile`:
    /// it stays there, judged by the model it runs, and a move already
    /// announced for the pane is called off.
    pub(super) fn started_by_hand(&mut self, host: &dyn PluginHost, sid: u64, id: pidtree::ProcId, at: i64, profile: u8, source: &str) {
        self.picks.note_hand(sid, at, Some(profile), id);
        self.countdown_person(host, sid, STARTED);
        self.fable_need.forget(sid);
        if let (Some(t), Some(meta)) = (self.stranded.get_mut(&sid), self.last_meta.get(&sid)) {
            super::switching::refused_timed::call_off(host, t, sid, meta, STARTED);
        }
        super::allocation_exec::picked_now(sid);
        // filed by when it was recorded; when it happened is the process start
        let detail = format!("occurred_at={at} pid={} start_us={} source={}", id.pid, id.start_us, allocation_events::word(source));
        let ev = Event { at: rooms::unix_now(), sid, kind: STARTED.into(), profile: Some(profile), class: "-".into(), detail };
        if let Err(e) = self.alloc_moved.log().append(&ev) {
            host.log(LogLevel::Warn, "alloc.events_failed", &format!("{e}"));
        }
        let line = format!("sid={sid} col=P1 on=1 why={STARTED} pid={} account=P{profile} source={source} since={at}", id.pid);
        host.log(LogLevel::Info, "svc.switch.person", &line);
        self.persist_picks(host);
        self.persist_fable_need(host);
    }

    /// The hold of pane `sid` (a pick, or a claude started by hand) ends
    /// for `why`; `line` says it in the quota log.
    pub(super) fn lift_pick(&mut self, host: &dyn PluginHost, sid: u64, why: &str, line: &str) {
        let col = match self.picks.held(sid) {
            Some((By::Hand(_), _)) => "P1",
            Some((By::Pick, _)) => "P2",
            None => return,
        };
        self.picks.release(sid);
        host.log(LogLevel::Info, "quota.pick_lifted", line);
        host.log(LogLevel::Info, "svc.switch.person", &format!("sid={sid} col={col} on=0 why={why}"));
    }

    /// What the person at pane `sid` is doing, for the table's P1, P2,
    /// P4a and P5 columns.  A pick or hand start lifted by a refusal of
    /// the model it runs ends here (`left_where_picked`).
    pub(super) fn person_of(&mut self, host: &dyn PluginHost, sid: u64, meta: &BindMeta, model: Option<&str>, result: &ScanResult) -> PersonState {
        let locked = pty_op::locks::held_since(sid);
        let logging_in = self.login_of(host, sid, meta.profile_num, result);
        let mut p = PersonState { locked, logging_in, ..Default::default() };
        match self.left_where_picked(host, sid, meta, model, result) {
            Some((By::Hand(_), at)) => p.started_by_hand = Some(at),
            Some((By::Pick, at)) => p.picked = Some(at),
            None => {}
        }
        p
    }

    /// The table's leave for `row` to move pane `sid` off `from`, at
    /// the moment the move would start: the lock, a login flow and what
    /// a person did are read again now, and a hold is said as any is.
    pub(super) fn permit_now(&mut self, host: &dyn PluginHost, sid: u64, row: Row, from: u8) -> Option<Permit> {
        let locked = pty_op::locks::held_since(sid);
        let logging_in = self.logging_in_now(host, sid, from);
        let mut p = PersonState { locked, logging_in, ..Default::default() };
        match self.picks.held(sid) {
            Some((By::Hand(_), at)) => p.started_by_hand = Some(at),
            Some((By::Pick, at)) => p.picked = Some(at),
            None => {}
        }
        if self.held(host, sid, from, &[row], &p, false) {
            return None;
        }
        match rules::may_move_unasked(row, &p) {
            Verdict::Move(permit) => Some(permit),
            Verdict::Hold { .. } => None,
        }
    }

    /// Whether each of `rows` holds pane `sid`, of person `p`, on
    /// `from`.  A changed judgement is logged, rows judged alike on one
    /// line; a move judged for a pane with no line yet only when
    /// `say_moves`.
    pub(super) fn held(&mut self, host: &dyn PluginHost, sid: u64, from: u8, rows: &[Row], p: &PersonState, say_moves: bool) -> bool {
        let mut all = true;
        let mut lines: Vec<(String, Vec<&str>)> = Vec::new();
        for &row in rows {
            let v = rules::may_move_unasked(row, p);
            let (col, why) = match &v {
                Verdict::Hold { col, why } => (*col, why.word()),
                Verdict::Move(permit) => (permit.col(), "-"),
            };
            let hold = matches!(v, Verdict::Hold { .. });
            all &= hold;
            if hold && self.rules.counts.running.get(&sid).is_some_and(|r| r.row == row) {
                self.countdown_withdraw(host, sid, if col == Col::P5 { "locked" } else { "protected" });
            }
            let key = format!("{} {}", col.id(), v.word());
            let prev = self.rules.said.get(&(sid, row));
            if prev == Some(&key) || (!hold && prev.is_none() && !say_moves) {
                continue;
            }
            self.rules.said.insert((sid, row), key);
            let since = p.since(col).map_or("-".into(), |s| s.to_string());
            let rest = format!("col={} verdict={} why={why} since={since} from=P{from}", col.id(), v.word());
            match lines.iter_mut().find(|(r, _)| *r == rest) {
                Some((_, ids)) => ids.push(row.id()),
                None => lines.push((rest, vec![row.id()])),
            }
        }
        for (rest, ids) in lines {
            host.log(LogLevel::Info, "svc.switch.rule", &format!("sid={sid} agent=claude row={} {rest}", ids.join(",")));
        }
        all
    }

    /// Whether the move of pane `sid` off an account that cannot take
    /// it holds: row A8 for a helper, A2 for a lost login, else A1.
    /// A pane that would move is first looked at for a login screen.
    pub(super) fn refused_held(&mut self, host: &dyn PluginHost, sid: u64, meta: &BindMeta, result: &ScanResult, p: &mut PersonState) -> bool {
        let row = refused_row(sid, meta, result);
        self.login_on_screen(host, sid, meta.profile_num, &[row], p);
        self.held(host, sid, meta.profile_num, &[row], p, true)
    }

    /// The leave for a cold restore of pane `sid` to go to another
    /// account than `profile`, the one it ran on, which cannot take it;
    /// none while a pick from before the restart still stands (row A9).
    /// A claude started by hand is not one: that process is gone.
    pub(super) fn cold_move_permit(&mut self, host: &dyn PluginHost, sid: u64, profile: u8) -> Option<Permit> {
        let picked = match self.picks.held(sid) {
            Some((By::Pick, at)) => Some(at),
            _ => None,
        };
        let p = PersonState { picked, ..Default::default() };
        if self.held(host, sid, profile, &[Row::A9], &p, true) {
            return None;
        }
        match rules::may_move_unasked(Row::A9, &p) {
            Verdict::Move(permit) => Some(permit),
            Verdict::Hold { .. } => None,
        }
    }
}

/// What the card over a moving pane says it moves for: the person's
/// ask, an account that cannot take it, or a plan.
pub(super) fn busy_why(leave: &Leave) -> marspot::shell_proto::BusyWhy {
    use marspot::shell_proto::BusyWhy;
    match leave {
        Leave::Asked => BusyWhy::AccountAsked,
        Leave::Unasked(p) if matches!(p.row(), Row::A1 | Row::A2 | Row::A4 | Row::A8) => BusyWhy::AccountOut,
        Leave::Unasked(_) => BusyWhy::AccountMoved,
    }
}

/// The row that moves pane `sid` off an account that cannot take it:
/// A8 for a helper, A2 for a lost login, else A1.
pub(super) fn refused_row(sid: u64, meta: &BindMeta, result: &ScanResult) -> Row {
    match () {
        _ if result.helpers.is_helper(sid) => Row::A8,
        _ if meta.refused_at.as_ref().is_some_and(|r| r.logged_out) => Row::A2,
        _ => Row::A1,
    }
}
