//! What a run holds between events: the accounts, the panes as they
//! are now, the events still to come.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};

use super::acct::{Windowed, Credited};
use super::script::{Quota, Script};
use crate::quota::speed::PaneUse;

/// An event, ordered by `(time, seq)`; at the same second every event
/// of the fleet comes before a pass only a policy asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Ev {
    /// A pane's next turn starts (pane index, turn index).
    Turn(usize, usize),
    /// A pane's turn ends.
    TurnEnd(usize),
    Born(usize),
    End(usize),
    /// A windowed account renews (index); a credited account renews.
    Renew(usize),
    RenewCredited(usize),
    /// A windowed account runs out (index, generation).
    Out(usize, u64),
    /// A credited lot expires.
    Lot(usize),
    /// The accounts are read.
    Read,
    /// A notice's minute is over (pane index, notice generation).
    Notice(usize, u64),
    /// A pane's stall after a refusal ends.
    Stall(usize),
    Reset(usize),
    /// The world's lost accounts stop serving.
    Lose,
    /// An account comes or goes (index into the run's roster).
    Roster(usize),
    /// A recorded move is made (index into the run's moves).
    Moved(usize),
    /// An account is set as recorded after a reset (index into the
    /// run's sets).
    Set(usize),
    /// A pane is bound after the shell started anew (index into the
    /// run's rebinds).
    Rebind(usize),
    /// The feed brings the accounts as recorded (index into the run's feeds).
    Feed(usize),
    /// A pass at a moment the shell logged a decision (`Config::shadow`).
    Look,
    /// A pane rests or goes busy as the record says (pane index, index
    /// into its `Script::states`).
    State(usize, usize),
    /// A pass the policy asked for, and the dense driver's tick.
    Wake,
    Tick,
    /// The accounts are sampled (index into the run's moments).
    Probe(usize),
}

#[derive(Default)]
pub struct Queue {
    heap: BinaryHeap<Reverse<(i64, u8, u64, Ev)>>,
    seq: u64,
}

impl Queue {
    pub fn push(&mut self, at: i64, ev: Ev) {
        self.seq += 1;
        let late = u8::from(matches!(ev, Ev::Wake | Ev::Tick | Ev::Probe(_) | Ev::Look));
        self.heap.push(Reverse((at, late, self.seq, ev)));
    }

    pub fn pop(&mut self) -> Option<(i64, Ev)> {
        self.heap.pop().map(|Reverse((t, _, _, e))| (t, e))
    }

}

/// A pane now.
#[derive(Clone, Debug)]
pub struct Pane {
    pub sid: u64,
    pub quota: Quota,
    /// The account it is on, by id.
    pub on: u8,
    pub fable_main: bool,
    /// Another pane started it.
    pub helper: bool,
    pub alive: bool,
    /// The turn it is in, if busy, and where the next one is.
    pub turn: Option<usize>,
    pub next: usize,
    /// It rests at this moment (a rest between turns).
    pub resting: bool,
    pub attended: bool,
    pub ctx: u64,
    pub ctx_per_week: f64,
    pub last_reply: Option<i64>,
    /// Its account cannot answer it; and it stalls until this moment.
    pub blocked: bool,
    pub stall_until: i64,
    pub refused_at: Option<i64>,
    pub used: PaneUse,
    /// Use since the last reading, `[restricted, plain]`: written into
    /// `used` at each reading, one amount a class, as the shell writes a
    /// pane's use every five minutes.
    pub unwritten: [f64; 2],
    /// Its measured speeds `(restricted, plain, known)` as of the last reading.
    pub speed: (f64, f64, bool),
    pub bound_at: Option<i64>,
    pub left: Option<(u8, i64)>,
    pub rest_moves: Vec<i64>,
    /// Planned switches made, for the planner's limits.
    pub planned: Vec<i64>,
    /// A notice running: to, told at, generation.
    pub notice: Option<(u8, i64, u64)>,
    /// When a policy last moved it while it could answer.
    pub rebalanced_at: Option<i64>,
    /// Beside the record: the shell's use lines up to this moment are in
    /// `used`.
    pub live_upto: i64,
    /// Beside the record: the shell did not have it now.
    pub hidden: bool,
    /// Busy since this moment, with no rest in between.
    pub busy_since: Option<i64>,
    /// A policy's last move of it onto lapsing week went to an account
    /// renewing at this moment.
    pub lapse_until: Option<i64>,
}

impl Pane {
    /// It rests, or goes busy, at `t`.
    pub fn set_resting(&mut self, resting: bool, t: i64) {
        if resting {
            self.busy_since = None;
        } else if self.resting || self.busy_since.is_none() {
            self.busy_since = Some(t);
        }
        self.resting = resting;
    }
}

pub struct State {
    pub now: i64,
    pub windowed: Vec<Windowed>,
    pub credited: Vec<Credited>,
    pub panes: Vec<Pane>,
    /// Renewals still to come per windowed account, ascending.
    pub renewals: Vec<Vec<i64>>,
    /// Each windowed account's run-out generation, and the speeds and the
    /// moment it was worked out at.
    pub out_gen: Vec<u64>,
    pub out_at: Vec<Option<([f64; 2], i64)>>,
    pub q: Queue,
    /// Refusals since the last pass: pane, when.
    pub refused: Vec<(u64, i64)>,
    pub notice_gen: u64,
    /// The panes alive, by index, ascending: the fleet's loops run over
    /// these, in the order a loop over every pane would meet them.
    pub live: Vec<usize>,
    /// Panes ended since the last reading, whose last use the reading
    /// still writes.
    pub ended: Vec<usize>,
    /// The accounts have been read at least once.
    pub read_once: bool,
    /// The moves of the last day that count against the fleet's day, as
    /// the shell counts them (`drive::clock::counts_today`).
    pub day_moves: Vec<i64>,
    /// What each windowed account served since the run began, weeks:
    /// from the week, from the window.
    pub served: Vec<[f64; 2]>,
    /// Each windowed account's five-hour window, where it has one.
    pub five: Vec<Option<super::five::Acct>>,
    by_sid: BTreeMap<u64, usize>,
}

impl State {
    pub fn new(s: &Script) -> State {
        let windowed = s.windowed.iter().map(|a| Windowed { id: a.id, w: a.w, v: a.v, renew: a.renew.first().copied().unwrap_or(i64::MAX), lost: false }).collect();
        let credited = s.credited.iter().map(|a| Credited { id: a.id, w: a.w, renew: a.renew, lots: a.lots.clone(), chi: super::acct::CHI }).collect();
        let panes = s
            .panes
            .iter()
            .map(|p| Pane {
                sid: p.sid,
                quota: p.quota,
                on: p.on,
                fable_main: p.fable_main,
                helper: s.helpers.contains(&p.sid),
                alive: false,
                turn: None,
                next: 0,
                resting: false,
                attended: false,
                ctx: p.ctx,
                ctx_per_week: p.ctx_per_week,
                last_reply: None,
                blocked: false,
                stall_until: 0,
                refused_at: None,
                used: PaneUse::default(),
                unwritten: [0.0; 2],
                speed: (0.0, 0.0, false),
                bound_at: None,
                left: None,
                rest_moves: Vec::new(),
                planned: Vec::new(),
                notice: None,
                rebalanced_at: None,
                live_upto: i64::MIN,
                hidden: false,
                busy_since: None,
                lapse_until: None,
            })
            .collect();
        let renewals = s.windowed.iter().map(|a| a.renew.iter().skip(1).rev().copied().collect()).collect();
        let by_sid = s.panes.iter().enumerate().map(|(k, p)| (p.sid, k)).collect();
        State { now: 0, windowed, credited, panes, renewals, out_gen: vec![0; s.windowed.len()], out_at: vec![None; s.windowed.len()], q: Queue::default(), refused: Vec::new(), notice_gen: 0, live: Vec::new(), ended: Vec::new(), read_once: false, day_moves: Vec::new(), served: vec![[0.0; 2]; s.windowed.len()], five: Vec::new(), by_sid }
    }

    /// Everything but the queue, to run forward and look at without
    /// touching the run.
    pub fn look(&self) -> State {
        State {
            now: self.now,
            windowed: self.windowed.clone(),
            credited: self.credited.clone(),
            panes: self.panes.clone(),
            renewals: self.renewals.clone(),
            out_gen: self.out_gen.clone(),
            out_at: self.out_at.clone(),
            q: Queue::default(),
            refused: self.refused.clone(),
            notice_gen: self.notice_gen,
            live: self.live.clone(),
            ended: self.ended.clone(),
            read_once: self.read_once,
            day_moves: self.day_moves.clone(),
            served: self.served.clone(),
            five: self.five.clone(),
            by_sid: self.by_sid.clone(),
        }
    }

    /// The pane numbered `sid`, by index.
    pub fn ix(&self, sid: u64) -> Option<usize> {
        self.by_sid.get(&sid).copied()
    }

    pub fn born(&mut self, k: usize) {
        if let Err(at) = self.live.binary_search(&k) {
            self.live.insert(at, k);
        }
    }

    pub fn end(&mut self, k: usize) {
        if let Ok(at) = self.live.binary_search(&k) {
            self.live.remove(at);
            self.ended.push(k);
        }
    }

    pub fn windowed_ix(&self, id: u8) -> Option<usize> {
        self.windowed.iter().position(|a| a.id == id)
    }
}
