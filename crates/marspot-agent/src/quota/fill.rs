//! A stock a five-hour window rations, filled past the fleet's caps on
//! resting moves.
//!
//! The fleet's caps on resting moves (`waste::PARAMS.per_day` a day,
//! `rest::BAND_PER_HOUR` an hour, and the switches the day leaves a pass)
//! keep the owner from living through a run of restarts for savings that
//! can as well be made later: a stock with hours to spare loses nothing
//! while a move waits.  A stock a five-hour window rations, and that
//! cannot be used up before it renews even at a window's fill
//! (`Quant::slack_h` at or below zero), loses every hour its panes use
//! less than that fill, and no later move wins the hour back.  Held to
//! four moves an hour and eight a day, such an account stays under-filled
//! for hours while panes rest elsewhere.
//!
//! So a resting move to such a stock is made past the fleet's caps while
//! the panes there use less than a window's fill an hour.  The exemption
//! is bounded three ways: it stops once the panes there reach the fill,
//! so it is at most as many moves as fill one window; it stops once the
//! stock has hours to spare; and each pane's own limits stand (its
//! cooldown after a move and its moves of the week), so a pane is moved
//! and told once.  One move a pass still holds, and the shell makes the
//! next such move only once the last one's pane is bound there, so the
//! loads it reads count every pane already sent.  The moves still count
//! against the day.

use super::{Class, EPS, Load, Quant};

/// Account `q`, with `load` on it, is a rationed stock still being
/// filled: it has a five-hour window, its week lapses at the renewal even
/// used at the window's fill, and its panes use less than that fill.
pub fn filling(q: &Quant, load: &Load) -> bool {
    q.five.is_some_and(|w| q.slack_h(Class::Plain) <= 0.0 && load.total() < w.fill() - EPS)
}

/// A resting move to account `to` fills a rationed stock, as `filling`
/// reads it with `loads` (in `accounts`' order) on the accounts.
pub fn fills(accounts: &[Quant], loads: &[Load], to: u8) -> bool {
    accounts.iter().position(|q| q.id == to).is_some_and(|j| filling(&accounts[j], &loads[j]))
}
