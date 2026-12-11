//! What one replay run reports.

use std::collections::BTreeMap;

use super::super::Kind;
use super::cycle::Cycle;

/// What one run did; quota in weeks.
#[derive(Debug, Default)]
pub(in super::super) struct Out {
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
    /// Fable lapsed and stranded at Fable renewals inside the records.
    pub lost_inside: f64,
    /// Every account at the end of the records.
    pub ends: Vec<End>,
    /// Passes whose plan handed over more counted first switches than
    /// the fleet's day had left, under a limit with no soft day.
    pub over_quota: usize,
}

/// One watched switch at one look of the executor: the pass that handed
/// it over, whether the executor would act on it now (its window open,
/// the pane on `from`, not stalled, nobody at it), whether the fleet's
/// daily limit held it there, and whether it was made there.
#[derive(Clone, Copy, Debug, Default)]
pub(in super::super) struct Look {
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

/// One account at the end of the records; quota in weeks.  `beyond` is
/// the window the week left cannot serve.  It is certainly lost when the
/// week does not renew before the window does: until then no Fable use
/// can take it, and the window's renewal drops it.
#[derive(Clone, Copy, Debug)]
pub(in super::super) struct End {
    pub id: u8,
    pub week: f64,
    pub fable: f64,
    pub beyond: f64,
    pub certain: bool,
    pub taken_reserve: f64,
    pub unmet_f: f64,
}
