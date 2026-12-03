//! What a run plays: the accounts at the start and when they renew,
//! and each pane's life (born, turns at their speeds, attended or not,
//! ended).  A world's generator and the trace reader both write one;
//! where each pane sits is the policy's, never the script's.

use std::collections::BTreeMap;

use crate::sched::switch_cost::Sample;

pub const WEEK_S: i64 = 7 * 24 * 3600;

/// Panes numbered from here are an account's use from outside the
/// machine: they load the account, and no policy sees or moves them.
pub const OUTSIDE_SID: u64 = 1 << 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quota {
    /// A week and a restricted model's window inside it.
    Window,
    /// A week, and credits paid once it is spent.
    Credits,
}

/// A windowed account at the start: week, window (weeks), renewals.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowInit {
    pub id: u8,
    pub w: f64,
    pub v: f64,
    /// Renewals, simulated seconds, ascending; after the last one the
    /// account renews a week apart.
    pub renew: Vec<i64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CreditInit {
    pub id: u8,
    pub w: f64,
    pub renew: i64,
    pub lots: Vec<(f64, i64)>,
}

/// One turn: from `at` to `until`, at `rate` (`[Fable, other]` weeks an
/// hour), attended or not.  Between turns the pane rests; a turn that
/// starts where the last ended only changes the speed, unless `rest`
/// says the pane rested for that moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Turn {
    pub at: i64,
    pub until: i64,
    pub rate: [f64; 2],
    pub attended: bool,
    pub rest: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PaneScript {
    pub sid: u64,
    pub quota: Quota,
    /// The account it is born on; 0: placed at birth as a new pane is
    /// (`drive::today::Scene::place_new`), the same for every policy.
    pub on: u8,
    /// Its main model is Fable: refused where the window is spent;
    /// otherwise its Fable share falls to other models there.
    pub fable_main: bool,
    pub born: i64,
    pub end: i64,
    /// Context at birth, tokens, and its growth per week of use.
    pub ctx: u64,
    pub ctx_per_week: f64,
    pub turns: Vec<Turn>,
}

/// A reset handed out: account, kind, when it may be claimed until.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ResetKind {
    Full,
    Window,
    CreditFull,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reset {
    /// 0: not named in advance; the run claims it, when it comes, on the
    /// account where it is worth most (`engine`'s `claimed`).
    pub acct: u8,
    pub kind: ResetKind,
    /// Claimed at this moment.
    pub at: i64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Script {
    /// Simulated seconds the run lasts.
    pub end: i64,
    pub windowed: Vec<WindowInit>,
    pub credited: Vec<CreditInit>,
    pub panes: Vec<PaneScript>,
    pub resets: Vec<Reset>,
    /// The resets a fleet day a policy may count on, `[full, window]`:
    /// a fitted load's rate, never read off this run's own resets.
    pub resets_per_day: [f64; 2],
    /// Switch-cost samples the rewrite is fitted from.
    pub samples: Vec<Sample>,
    /// The fleet's recorded hours, `[restricted, plain]` weeks an hour:
    /// level 1's buckets.
    pub hours: Vec<[f64; 2]>,
    /// The unix second simulated second 0 is: the hour of the day and
    /// of the week the forecast reads.
    pub origin: i64,
    /// What each pane's boundary rows said of it, by pane: when, and
    /// `[child, timer, helpers, focus]` (a child or a timer not read
    /// counts as one, as the shell counts it).
    pub desks: BTreeMap<u64, Vec<(i64, [bool; 4])>>,
    /// Where the record says when each pane rested and went busy, by
    /// pane: when, resting.  A pane with none rests between its turns.
    pub states: BTreeMap<u64, Vec<(i64, bool)>>,
    /// The panes that are helpers another pane started.
    pub helpers: std::collections::BTreeSet<u64>,
}

impl Script {
    /// Every turn ordered by start.  A script is checked once: turns of a
    /// pane in order and inside its life, at least a second long.
    pub fn check(&self) -> Result<(), String> {
        for p in &self.panes {
            let mut last = p.born;
            for t in &p.turns {
                if t.at < last || t.until <= t.at || t.until > p.end {
                    return Err(format!("pane {}: turn {}..{} out of order", p.sid, t.at, t.until));
                }
                last = t.until;
            }
        }
        Ok(())
    }
}
