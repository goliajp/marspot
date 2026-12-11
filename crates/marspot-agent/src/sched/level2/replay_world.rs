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
//! Counted: Fable lapsing at a renewal, the window stranded there and
//! on accounts whose week is spent at the end, plain use that took what only Fable could use
//! (`Phi`), week lapsing at a renewal, refusals, every switch.  Fable
//! lapsing is `fable_lapse`, the closed loop's definition: the window
//! left capped by the week left.  The window beyond the week is
//! reported apart as stranded.

use std::collections::BTreeMap;

use super::exec::{NOTICE_S, Watched};
use cycle::Cycle;
use fx::{Ev, Fx};
use super::route::Routing;
use crate::sched::drive::Planner;
use super::{Kind, Limits};
use crate::quota::speed::{PaneUse, Slope};
use crate::sched::drive::classes::Classes;
use crate::sched::forecast::{Facts, Forecast};
use crate::quota::{Class, Quant};

pub(super) const WEEK: i64 = 7 * 86_400;
/// A week this nearly spent at the end strands its Fable window.
const SPENT: f64 = 0.005;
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
        Acc { q: Quant { id, r, f, t: 0.0, tf: 0.0, open: true, stale: false, five: None }, renew, renew_f, taken: 0.0, taken_reserve: 0.0, unmet_f: 0.0, spare: 0.0 }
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

/// What one run did; quota in weeks.
#[derive(Debug, Default)]
pub(super) struct Out {
    /// `fable_lapse` at Fable renewals.
    pub fable_lapsed: f64,
    /// The window left beyond the week at Fable renewals and on accounts
    /// spent at the end: the week cap stopped it, no Fable use could have
    /// taken it.
    pub fable_stranded: f64,
    pub phi_taken: f64,
    /// Other-model use beyond level 1's spare (the reserve Fable was to
    /// use), and `Phi` taken while another open account had other-model room.
    pub reserve_taken: f64,
    /// A Fable pane's other-model use beyond the spare where no account
    /// held both its classes.
    pub unavoidable: f64,
    pub phi_taken_room: f64,
    /// The reserve taken, by account and pane.
    pub taken_by: BTreeMap<(u8, u64), f64>,
    /// Other-model use held back by strict protection's waits.
    pub waited: f64,
    pub week_lapsed: f64,
    /// Planned switches: when, pane, from, to, kind, whether it averts a refusal soon.
    pub planned: Vec<(i64, u64, u8, u8, Kind, bool)>,
    pub refusals: Vec<(i64, u8, u64)>,
    /// Every change of account: when, the pane.
    pub moves: Vec<(i64, u64)>,
    pub notices: usize,
    pub unmet: f64,
    pub full: usize,
    pub cycles: Vec<Cycle>,
    /// The executor's answers on open windows: wait, notify, switch.
    pub diag: [usize; 3],
    /// By pane, over passes: with a watched switch, re-targeted, dropped,
    /// its deadline put later, a notice left for another target, and the
    /// committed switches ended for their gain and for any other reason.
    pub churn: BTreeMap<u64, [usize; 7]>,
    /// Passes run, and what the executor saw of each watched switch at
    /// each of its looks.
    pub passes: usize,
    pub looks: Vec<Look>,
}

/// One watched switch at one look of the executor: the pass that handed
/// it over, whether the executor would act on it now (its window open,
/// the pane on `from`, not stalled, nobody at it), whether the fleet's
/// daily limit held it there, and whether it was made there.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Look {
    pub pass: usize,
    pub at: i64,
    pub sid: u64,
    pub from: u8,
    pub to: u8,
    pub exempt: bool,
    pub act: bool,
    pub capped: bool,
    pub made: bool,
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
}

pub(super) fn run(fx: &Fx, mode: Mode) -> Out {
    run_holding(fx, mode, false)
}

/// `run`, new and refused panes placed by price.
#[cfg(test)]
pub(super) fn run_priced(fx: &Fx, mode: Mode) -> Out {
    run_with(fx, mode, false, true)
}

/// `run`, with strict protection's waits made, not only rehearsed.
pub(super) fn run_holding(fx: &Fx, mode: Mode, hold: bool) -> Out {
    run_with(fx, mode, hold, false)
}

fn run_with(fx: &Fx, mode: Mode, hold: bool, priced: bool) -> Out {
    let accs = fx.start.iter().map(|&(id, r, f, renew, renew_f)| Acc::new(id, r, f, renew, renew_f)).collect();
    let mut w = W { mode, accs, panes: BTreeMap::new(), gone: BTreeMap::new(), went: false, out: Out::default(), planner: Planner::default(), refused: false, table: None, watch: Vec::new(), facts: Facts::default(), forecast: None, forecast_hour: None, hours: BTreeMap::new(), classes: Classes::default(), slopes: BTreeMap::new(), waits: Vec::new(), hold, stuck: false, priced };
    let mut next = 0;
    for k in 0..fx.len / fx.step {
        let now = fx.t0 + k * fx.step;
        w.renew(now);
        // today's rule ran the planner in shadow: its level 1 still says what Fable was to use
        w.pass(now, if let Mode::Planner(lim) = mode { lim } else { Limits::STEADY });
        // the shell scans every few seconds: a window found open is told
        // now and its switch made when the notice's time is over
        if let Mode::Planner(lim) = mode {
            w.execute(now, &lim);
            w.execute(now + NOTICE_S, &lim);
        }
        while next < fx.events.len() && fx.events[next].0 < now + fx.step {
            let (at, ev) = fx.events[next];
            w.event(at, ev);
            next += 1;
        }
        for &(sid, class, amount, ctx) in fx.usage.get(&k).map_or(&[][..], Vec::as_slice) {
            w.use_(now, sid, class, amount * USAGE_SCALE, ctx);
        }
    }
    w.close(fx.t0 + fx.len);
    w.out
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
            self.planner = Planner::default();
            self.watch.clear();
            self.table = None;
        }
        self.panes.insert(sid, P { busy: false, stalled: false, ..p });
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
#[cfg(test)]
#[path = "replay_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "replay_lapse_tests.rs"]
mod lapse_tests;
#[path = "replay_drive.rs"]
mod drive;
#[cfg(test)]
#[path = "replay_propose.rs"]
mod propose;
#[path = "replay_input.rs"]
mod input;
