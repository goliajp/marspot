//! What to do with a pane its account has refused: whether it waits,
//! and, for an agent whose choice of account is not the allocation
//! core's yet, where it goes.

use std::time::Duration;

use super::{best_profile, Room};

/// Everything the decision depends on.
///
/// Gathered by the caller, decided here: one place says what happens
/// to a refused pane, and it can be read as a table.
pub(in crate::plugins) struct Situation<'a> {
    /// What the feed says about every profile on the machine.
    pub rooms: &'a [(u8, Room)],
    /// The profile the pane is on — the one that just refused it.
    pub current: u8,
    /// Moves already made while this pane has been continuously
    /// refused.
    pub moves_this_episode: u8,
    /// Since the last move, if there was one.
    pub since_last_move: Option<Duration>,
    /// Where the last move was aimed, if there was one.  A pane is
    /// bound to a profile by the scan, which happens after the
    /// process it names exists — so between the move and the binding
    /// the pane still reads as being on the account it is leaving.
    pub last_target: Option<u8>,
    /// The model this pane is working in, when the feed caps it
    /// separately.
    ///
    /// Some projects can only run on Fable. Fable carries a quota of
    /// its own, and it is bounded by the account's 5h and 7d windows
    /// as well -- so a profile is usable for such a pane only when
    /// both the account and the model have room. For every other pane
    /// this is `None` and nothing about the decision changes.
    pub needs_model: Option<&'a str>,
}

/// What to do with a pane its account has refused.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::plugins) enum Move {
    /// Move it to this profile.
    To(u8),
    /// Leave it where it is, for this reason — worth a log line and
    /// worth asserting on.
    Hold(&'static str),
}

/// Two moves per refusal: the second corrects the first.
pub(in crate::plugins) const MOVES_PER_EPISODE: u8 = 2;
/// And then it waits.
pub(in crate::plugins) const MOVE_COOLDOWN: Duration = Duration::from_secs(600);

/// Why a refused pane waits where it is, or `None` when it may move
/// now: only where it goes is left to choose.
///
/// Mechanical on purpose: no clock of its own, no filesystem, no
/// side effect.  The caller gathers, this decides, the caller acts.
pub(in crate::plugins) fn hold_for(s: &Situation) -> Option<Move> {
    // A command in the foreground or work in the background used to
    // hold the pane here, at most five minutes.  The move is now told a
    // minute ahead and made then whatever runs (`refused_timed`).
    //
    // A move already made and not yet visible.  The pane is rebound by
    // the scan, and the scan can only bind it once the new process is
    // there — until then it still reads as sitting on the account it
    // is leaving, and moving again restarts a resume that is halfway
    // through.  The caller has to keep this tally across the gap where
    // the pane has no binding at all, which is exactly where it was
    // being dropped (pane 442, 2026-09-29: three cycles in 40 seconds).
    if let Some(t) = s.last_target
        && t != s.current {
            return Some(Move::Hold("the last move has not landed"));
        }
    if s.moves_this_episode >= MOVES_PER_EPISODE
        && s.since_last_move.map(|d| d < MOVE_COOLDOWN).unwrap_or(false)
    {
        return Some(Move::Hold("cooling down"));
    }
    None
}

/// Where a refused pane goes next, or why it stays, by `best_profile`'s
/// ranking: Kimi's choice until it has an allocation of its own.
pub(in crate::plugins) fn next_move(s: &Situation) -> Move {
    if let Some(hold) = hold_for(s) {
        return hold;
    }
    let Some(target) = best_profile(s.rooms, s.current, s.needs_model) else {
        return Move::Hold("nowhere else to go");
    };
    // Every account is out.  That is a normal ending: the CLI is
    // already waiting for its own window to reopen, and moving would
    // trade one closed door for another.
    let known_shut = s
        .rooms
        .iter()
        .find(|(p, _)| *p == target)
        .map(|(_, r)| r.refused_for(s.needs_model))
        .unwrap_or(false);
    if known_shut {
        return Move::Hold("every account is out");
    }
    Move::To(target)
}
