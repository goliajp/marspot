//! The limits on moves nothing forced -- the hourly band and each
//! pane's week -- and what counts against them.
//!
//! In a dry run a would-move counts: it is what a live run would have
//! done, and a replay of the dry run depends on the count.  Live, only
//! a move that was made counts, a `moved` line the main thread wrote;
//! would-moves that were never made do not.  When the mode changes the
//! counts are made again from the kept events, so a run switched to live
//! does not start with its limits used by moves that never happened.

use super::{Allocation, Last, WEEK_S};
use super::super::allocation_events::{Event, Tail};
use crate::plugins::allocation::replay::{Inputs, Why};
use crate::plugins::allocation::rest::MOVES_PER_WEEK;
use marspot_agent::sched::drive::clock;

/// The span the hourly band counts over.
const HOUR_S: i64 = 3600;

/// The span the daily budget counts over.
const DAY_S: i64 = 24 * HOUR_S;

impl Last {
    pub(in super::super) fn rest_moved(&mut self, at: i64) {
        while self.rest_moves.front().is_some_and(|t| at - t >= WEEK_S) || self.rest_moves.len() >= MOVES_PER_WEEK {
            self.rest_moves.pop_front();
        }
        self.rest_moves.push_back(at);
    }

    /// Whether a would-move to `to` is news: a new target, and not one
    /// already written since the pane bound.  A dry run's target can
    /// flap between two near-equal accounts every few seconds; each is
    /// written and counted once a stretch.
    pub(in super::super) fn would_news(&mut self, to: u8) -> bool {
        let news = self.would != Some(to) && !self.would_seen.has(to);
        self.would = Some(to);
        self.would_seen.add(to);
        news
    }
}

/// The account a lapse move logged as `e` went to: the `to=P<n>` of a
/// would-move, the line's account for a move made.
fn lapse_to(e: &Event) -> Option<u8> {
    let to = e.detail.split(' ').find_map(|w| w.strip_prefix("to=P")).and_then(|p| p.parse::<u8>().ok());
    to.or(e.profile.filter(|_| e.kind == "moved"))
}

/// When account `to` of a lapse move logged as `e` renews, from the
/// inputs the line carries.  A pane is moved onto lapsing week once
/// until then.
fn lapse_renews(e: &Event, to: u8) -> Option<i64> {
    let q = Inputs::decode(&e.detail)?.accounts.into_iter().find(|q| q.id == to)?;
    Some(e.at + (q.t * 3600.0) as i64)
}

/// The account a correction `e` put its pane back from (`from=P<n>`).
fn put_back_from(e: &Event) -> Option<u8> {
    e.detail.split(' ').find_map(|w| w.strip_prefix("from=P")).and_then(|p| p.parse::<u8>().ok())
}

/// The reason a `would_move` or `moved` line gives.
fn why_of(detail: &str) -> Option<&str> {
    detail.split(' ').find_map(|w| w.strip_prefix("why="))
}

/// `e` is a move of `kind` that counts: a correction (a failed switch's
/// pane put back) is no move made.
fn a_move(e: &Event, kind: &str) -> bool {
    e.kind == kind && why_of(&e.detail) != Some(super::super::alloc_moves::RELAUNCH)
}

impl Allocation {
    /// One move made for the reason `word` counted against the limits it
    /// falls under: the day's for every switch the scheduler chooses, the
    /// band's and the pane's week for today's rule's reasons.
    pub(in super::super) fn count_move(&mut self, at: i64, sid: u64, word: &str) {
        if clock::counts_today(word) {
            self.day_moves.push_back(at);
        }
        let Some(why) = Why::from_word(word) else { return };
        if matches!(why, Why::Plan | Why::Rescue | Why::UOut) || why.by_waste() {
            self.band_moves.push_back(at);
        }
        if why.resting()
            && let Some(l) = self.last.get_mut(&sid)
        {
            l.rest_moved(at);
        }
    }

    /// The counts from `events`, oldest first: would-moves in a dry
    /// run, moves made when live.  A lapse move whose switch failed and
    /// put the pane back (its correction) leaves the pane its lapse move.
    pub(in super::super) fn count_from(&mut self, events: &[Event], now: i64) {
        let kind = if self.live { "moved" } else { "would_move" };
        for e in events.iter().filter(|e| e.kind == kind && now - e.at < WEEK_S) {
            let Some(word) = why_of(&e.detail) else { continue };
            if word == super::super::alloc_moves::RELAUNCH {
                // a pane may be moved onto lapsing week only while the
                // mark is spent, so none stood before the failed move
                if let Some(l) = self.last.get_mut(&e.sid).filter(|l| l.lapse_to.is_some() && l.lapse_to == put_back_from(e)) {
                    l.lapse_until = None;
                    l.lapse_to = None;
                }
                continue;
            }
            self.count_move(e.at, e.sid, word);
            if Why::from_word(word).is_some_and(Why::lapse)
                && let Some(l) = self.last.get_mut(&e.sid)
                && let Some(to) = lapse_to(e)
            {
                l.lapse_until = lapse_renews(e, to).or(l.lapse_until);
                l.lapse_to = Some(to);
            }
        }
        self.band_moves.retain(|t| now - t < HOUR_S);
        self.day_moves.retain(|t| now - t < DAY_S);
    }

    /// Set the mode for the scans that follow; on a change, count
    /// again from the kept events.
    pub(in super::super) fn set_live(&mut self, live: bool, now: i64) {
        if live == self.live {
            return;
        }
        self.live = live;
        if !self.rebuilt {
            return;
        }
        self.band_moves.clear();
        self.day_moves.clear();
        self.day_pending.clear();
        for l in self.last.values_mut() {
            l.rest_moves.clear();
            l.lapse_until = None;
            l.lapse_to = None;
        }
        let events = self.events.read_since(now - WEEK_S, now);
        self.count_from(&events, now);
        // what the recount read is not read again as new
        self.tail = Tail::default();
        self.events.read_new(&mut self.tail, now);
    }

    /// The moves the main thread made since the last scan, counted when live.
    pub(in super::super) fn count_made(&mut self, now: i64) {
        // read before the lines: every line of a scan acted on is written by then
        let swept = super::super::allocation_handover::last_swept();
        let fresh = self.events.read_new(&mut self.tail, now);
        if self.live {
            let made: Vec<Event> = fresh.into_iter().filter(|e| e.kind == "moved").collect();
            for e in made.iter().filter(|e| a_move(e, "moved")) {
                self.day_pending.made(e.sid);
            }
            self.count_from(&made, now);
        }
        self.day_pending.settle(swept);
    }
}

#[cfg(test)]
#[path = "allocation_caps_tests.rs"]
mod tests;
