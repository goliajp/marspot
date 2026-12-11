//! How a scheduler pass is driven: what one pass reads (`Obs`), what it
//! decides (`Actions`), and the policies that decide it.  The live
//! scheduler and the closed loop both drive the planner through this
//! module, so a change to how a pass runs reaches both.
//!
//! `planner` is the level-2 planner as a pass drives it: the speeds
//! checked against the readings, a full search when a trigger is due
//! and the standing plan re-timed otherwise, the switches the executor
//! watches.  `classes` is level 1 as a pass drives it.  `notices` is what
//! the plan has to know of the executor's notices.  `refusals` keeps the
//! refusals a plan is judged by.  `today` is today's rule as a pass
//! drives it.  `input` assembles level 2's input from a scan's pane
//! rows.  `burn` is how fast each account's windows fill and how long
//! one lasts at that speed; `leave` who leaves an account running short
//! and where to, `closing` when the five hours shut too soon to wait
//! for rest, `leave_record` what its plan believed of each
//! account; `gate` what holds a resting move or a timed order back;
//! `day` the switches the day's caps leave one pass; `spread` which panes go where the kind of room they use lasts; `sweep` what the main thread carries out of one scan's decisions.
//! `clock` holds the windows the shell assembles the planner's
//! input with and when that input next flips with the clock alone.
//! `frames` drives the planner over recorded inputs every few seconds
//! and only at events and `due`, to compare the two.  Nothing here
//! reads a file, starts a thread or keeps a clock: a caller passes the
//! time in, and asks `due` when it next has to.

pub mod burn;
pub mod classes;
pub mod clock;
pub mod closing;
pub mod day;
pub mod frames;
pub mod gate;
pub mod input;
pub mod leave;
pub mod leave_record;
pub mod notices;
pub mod planner;
pub mod refusals;
pub mod spread;
pub mod sweep;
pub mod today;
pub mod watch;

pub use planner::{Cadence, Planner, Ran};
pub use refusals::Refusals;
pub use watch::{Watch, calib_line, digest, watches};

use super::level2::Input;

/// What one pass reads.
pub struct Obs<'a> {
    pub now: i64,
    /// The planner's input, the speeds already scaled by the factor in force.
    pub input: &'a Input<'a>,
    /// A pane was refused since the last pass.
    pub refused: bool,
    /// A digest of what level 1 is offered.
    pub offers: u64,
    /// Panes whose three-hour speed is outside their band.
    pub outside: &'a [u64],
    /// The digest a full search records; `None`: the digest of `input`.
    pub digest: Option<u64>,
    /// The scene today's rule reads; the planner reads `input`.
    pub today: Option<&'a today::Scene>,
}

/// What one pass decided.
#[derive(Default)]
pub struct Actions {
    /// The committed first switches the executor watches.
    pub watch: Vec<Watch>,
    /// Log lines, `(tag, line)`.
    pub log: Vec<(&'static str, String)>,
    /// The pass ran a full search.
    pub searched: bool,
    /// Panes to move now: pane, account, why (today's rule).
    pub moves: Vec<(u64, u8, crate::quota::replay::Why)>,
}

/// A scheduling policy as a pass drives it.
pub trait Policy {
    /// One pass at `obs.now`.
    fn step(&mut self, obs: &Obs<'_>, out: &mut Actions);
    /// The next moment the policy needs a pass even if nothing happens.
    fn due(&self) -> Option<i64>;
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod cost_tests;
#[cfg(test)]
mod carry_tests;
#[cfg(test)]
mod lapse_cap_tests;
#[cfg(test)]
mod lapse_gate_tests;
