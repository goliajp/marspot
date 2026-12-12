//! The fixture's panes (`replay_fx`) on its accounts, in five-minute
//! steps.
//!
//! - `Actual`: every pane where it really was; a refused pane waits for
//!   the move that really happened.
//! - `Planner(lim)`: the planner as the shell drives it under `lim`:
//!   every step one pass on the input the shell's own code assembles
//!   (`replay_input`), a full search when a trigger is due, else the
//!   standing plan re-timed, and the shell's executor on the switches
//!   the pass hands over (`replay_drive`): a window found open is told
//!   at the pass and switched when the notice's time is over, with the
//!   ladder at the step that switches unattended panes.  A pane appears
//!   where the shell has it appear: one the replay already had (the
//!   shell restarted under it) on the account it was on here, with all
//!   it had read of it, which the shell keeps in its facts; a new one
//!   on its recorded account while that is open here, else by today's
//!   objective on the replay's own accounts; the routing table books a
//!   new one as the shell's shadow placement does.  A shell that
//!   restarts starts its planner afresh, so the first pane coming back
//!   does the same here.  Refused panes go where the routing table
//!   says, by today's objective when it has no entry.  The recorded
//!   boundaries say whether the user was at a pane; they decide no
//!   switch.
//!
//! Counted: Fable lapsing at a renewal and the window stranded there,
//! each account's window beyond its week at the end, plain use that
//! took what only Fable could use (`Phi`), week lapsing at a renewal,
//! refusals, every switch.  Fable lapsing is `fable_lapse`, the closed
//! loop's definition: the window left capped by the week left.  The
//! window beyond the week is reported apart as stranded.

use std::collections::BTreeMap;

use super::exec::Watched;
use super::standing_delay::Delay;
use fx::Ev;
pub(super) use out::{End, Look, Out};
use super::route::Routing;
use crate::sched::drive::Planner;
use super::{Kind, Limits};
use crate::quota::speed::{PaneUse, Slope};
use crate::sched::drive::classes::Classes;
use crate::sched::forecast::{Facts, Forecast};
use crate::quota::{Class, Quant};

pub(super) const WEEK: i64 = 7 * 86_400;
/// The recorded replies price at 504 points over the window, the
/// accounts' readings rose by 540: use the records do not hold (a pane's
/// subagents, a reply never logged) is spread over all of it.
pub(super) const USAGE_SCALE: f64 = 540.0 / 504.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Mode {
    Actual,
    Planner(Limits),
}

pub(super) struct Acc {
    pub q: Quant,
    renew: i64,
    renew_f: i64,
    /// What other models took of its `Phi` this cycle, and what they
    /// took beyond level 1's spare: the reserve Fable was to use.
    taken: f64,
    taken_reserve: f64,
    /// Fable demand of the panes on it it left unserved this cycle.
    unmet_f: f64,
    /// Level 1's spare at the last pass, less the other-model use since.
    spare: f64,
}

impl Acc {
    fn new(id: u8, r: f64, f: f64, renew: i64, renew_f: i64) -> Acc {
        Acc { q: Quant { id, r, f, t: 0.0, tf: 0.0, open: true, stale: false, window_unread: false, five: None }, renew, renew_f, taken: 0.0, taken_reserve: 0.0, unmet_f: 0.0, spare: 0.0 }
    }
}

pub(super) struct P {
    pub on: u8,
    pub class: Class,
    pub busy: bool,
    pub used: PaneUse,
    pub stalled: bool,
    /// When it opened, for a pane that opened in the records.
    pub opened_at: Option<i64>,
    /// Planned switches taken.
    pub planned: Vec<i64>,
    pub moved_at: Option<i64>,
    pub left: Option<(u8, i64)>,
    pub ctx: u64,
    /// A notice went out for a switch to this account.
    pub noticed: Option<(i64, u8)>,
    /// That switch averts a refusal: the fleet's daily limit does not count it.
    pub noticed_exempt: bool,
    /// The last recorded boundary with the user at it.
    pub user_at: Option<i64>,
}

/// One committed switch whose window the last pass left open.
#[derive(Clone, Copy, Debug)]
pub(super) struct Watch {
    pub sid: u64,
    pub from: u8,
    pub to: u8,
    pub w: Watched,
}

pub(super) struct W {
    pub mode: Mode,
    pub accs: Vec<Acc>,
    pub panes: BTreeMap<u64, P>,
    /// Each pane that went, for its return.
    pub gone: BTreeMap<u64, P>,
    /// A pane went since the planner last started afresh.
    pub went: bool,
    pub out: Out,
    /// The planner as the shell drives it.
    pub planner: Planner,
    pub refused: bool,
    pub table: Option<Routing>,
    pub watch: Vec<Watch>,
    /// What the shell keeps for its planner's input: the facts, the
    /// forecast and the hour it was built in, the fleet's use by hour
    /// `[restricted, plain]`, the class plan, the Fable readings' slopes.
    pub facts: Facts,
    pub forecast: Option<Forecast>,
    pub forecast_hour: Option<i64>,
    pub hours: BTreeMap<i64, [f64; 2]>,
    pub classes: Classes,
    pub slopes: BTreeMap<u8, Slope>,
    /// The other-model panes strict protection would make wait, and
    /// whether the replay makes the unattended ones wait.
    pub waits: Vec<u64>,
    pub hold: bool,
    /// The use being served is a Fable pane's unavoidable other-model use.
    pub stuck: bool,
    /// Refused panes go where the table's priced pick says.
    pub priced: bool,
    /// How late the planner's windows open; `None` under today's rule.
    pub delay: Option<Delay>,
}

impl W {
    pub(super) fn open(&self, id: u8) -> bool {
        self.accs.iter().any(|a| a.q.id == id && a.q.open)
    }

    fn add(&mut self, at: i64, sid: u64, on: u8, class: Class) {
        let mut used = PaneUse::default();
        used.watched(at);
        self.facts.seen(at, sid);
        self.panes.insert(sid, P { on, class, busy: false, used, stalled: false, opened_at: None, planned: Vec::new(), moved_at: None, left: None, ctx: 0, noticed: None, noticed_exempt: false, user_at: None });
    }

    fn event(&mut self, at: i64, ev: Ev) {
        let planner = matches!(self.mode, Mode::Planner(_));
        match ev {
            Ev::Bind(sid, to, class) => match self.panes.get_mut(&sid) {
                None => self.add(at, sid, to, class),
                Some(p) => {
                    p.class = class;
                    if !planner && p.on != to {
                        self.switch(at, sid, to, None);
                    }
                }
            },
            Ev::New(sid, to, class) if planner => match self.gone.remove(&sid) {
                Some(p) => self.back(sid, p),
                None => {
                    let to = self.place_new(at, class, to);
                    self.add(at, sid, to, class);
                    self.panes.get_mut(&sid).expect("just added").opened_at = Some(at);
                }
            },
            Ev::New(sid, to, class) => self.add(at, sid, to, class),
            Ev::Gone(sid) => {
                if let Some(p) = self.panes.remove(&sid) {
                    self.gone.insert(sid, p);
                    self.went = true;
                }
            }
            Ev::Busy(sid, busy) => {
                if let Some(p) = self.panes.get_mut(&sid) {
                    p.busy = busy;
                }
            }
            Ev::Boundary(sid, b) => self.at_boundary(at, sid, b),
            Ev::Out(..) => {}
            Ev::Join(id, r, f, renew, renew_f) => {
                if !self.accs.iter().any(|a| a.q.id == id) {
                    let mut a = Acc::new(id, r, f, renew, renew_f);
                    (a.q.t, a.q.tf) = ((renew - at) as f64 / 3600.0, (renew_f - at) as f64 / 3600.0);
                    self.accs.push(a);
                }
            }
            // a pane still on an account that went is refused at its next use and moves on
            Ev::Leave(id) => self.accs.retain(|a| a.q.id != id),
        }
    }

    /// Pane `sid` comes back after the shell restarted under it.  The
    /// first one back restarts the planner as the shell's restart does.
    fn back(&mut self, sid: u64, p: P) {
        if std::mem::take(&mut self.went) {
            self.planner = self.fresh_planner();
            self.watch.clear();
            self.table = None;
        }
        self.panes.insert(sid, P { busy: false, stalled: false, ..p });
    }

    /// A planner started afresh, its windows as late as the replay's.
    pub(super) fn fresh_planner(&self) -> Planner {
        let mut p = Planner::default();
        p.standing.delay = self.delay.filter(|_| matches!(self.mode, Mode::Planner(_)));
        p
    }

    /// `sid` moves to `to`; a planned switch's kind and whether it is exempt.
    pub(super) fn switch(&mut self, at: i64, sid: u64, to: u8, kind: Option<(Kind, bool)>) {
        let p = self.panes.get_mut(&sid).expect("a live pane");
        let from = p.on;
        p.left = Some((from, at));
        p.on = to;
        p.moved_at = Some(at);
        p.stalled = false;
        p.noticed = None;
        if let Some((k, exempt)) = kind {
            p.planned.push(at);
            self.out.planned.push((at, sid, from, to, k, exempt));
        }
        self.out.moves.push((at, sid));
    }
}

#[path = "replay_fx.rs"]
pub(super) mod fx;
#[path = "replay_use.rs"]
mod use_;
#[path = "replay_cycle.rs"]
mod cycle;
#[path = "replay_out.rs"]
mod out;
#[cfg(test)]
#[path = "replay_cut_tests.rs"]
mod cut_tests;
#[cfg(test)]
#[path = "replay_ens.rs"]
mod ens;
#[cfg(test)]
#[path = "replay_ens_tests.rs"]
mod ens_tests;
#[cfg(test)]
#[path = "replay_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "replay_lapse_tests.rs"]
mod lapse_tests;
#[cfg(test)]
#[path = "replay_twice_tests.rs"]
mod twice_tests;
#[path = "replay_run.rs"]
mod run_;
pub(super) use run_::{run, run_cuts};
#[cfg(test)]
pub(super) use run_::run_priced;
#[path = "replay_drive.rs"]
mod drive;
#[cfg(test)]
#[path = "replay_propose.rs"]
mod propose;
#[path = "replay_input.rs"]
mod input;
