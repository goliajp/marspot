//! How much of one model an account can still give a new piece of work
//! that may wait or go elsewhere (a helper, a batch command), and the
//! reading at which that work stops.
//!
//! What is left, in week points, is the week left narrowed by the
//! model's own cap where the feed reports one: `min(κ (1 − cap), 1 −
//! week)`, with `κ` the share of a week a full cap is worth (Claude's
//! Fable: [`super::KAPPA_FABLE`], so Fable's usable amount is `min((1 −
//! Fable) / 2, 1 − week)`).  The work's reading of an account, which its
//! stop is compared with, is how much of the full amount is gone: `1 −
//! left / κ`; with no cap, the week's own reading.
//!
//! The panes already on an account come first: switching a working
//! pane to another account costs it its cache, while new work can wait
//! or go elsewhere.  So what they are expected to use while the work
//! runs is taken off before it is weighed, and its default stop leaves
//! them what they need until the window renews.

use super::room::{Room, same_model};
use super::Load;

/// A reading older than this does not count: what it says may be gone.
pub const STALE_S: i64 = 15 * 60;
/// The highest stop: the last points of a window are where a pane's
/// own refusal comes before the feed's.
pub const STOP_MOST: f64 = 0.95;
/// The lowest default stop, however busy the account's panes are.
pub const STOP_LEAST: f64 = 0.50;

/// The new work.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ask<'a> {
    /// As the feed labels it, lower case; `None` for the account's default.
    pub model: Option<&'a str>,
    /// The share of a week a full cap of `model` is worth, where the
    /// feed reports a cap of its own.
    pub kappa: f64,
    /// Its speed, week per hour.
    pub rate: f64,
    /// How long it runs, hours.
    pub hours: f64,
    /// The reading it stops at, as asked (capped at [`STOP_MOST`]);
    /// `None` for the account's default.
    pub stop_at: Option<f64>,
}

/// The rest of the account.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Around {
    /// What the panes there use an hour, by class; `restricted` is what
    /// counts against the model's cap.
    pub load: Load,
    /// Hours until the week renews.
    pub week_h: f64,
    /// Hours until the model's cap renews.
    pub cap_h: f64,
    /// What work of a known length already placed there and not in the
    /// readings yet will use in all, week points by class: a batch
    /// command holds what it uses while it runs, not a pane's share
    /// until the window renews.
    pub held: Load,
}

/// An account that can take the work.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit {
    /// Week points the model can still use there now.
    pub left: f64,
    /// The work's reading of the account now.
    pub reading: f64,
    /// The reading it stops at there.
    pub stop_at: f64,
    /// What is left once the panes there and the work have had theirs.
    pub spare: f64,
}

/// Why an account cannot take the work.
#[derive(Clone, Debug, PartialEq)]
pub enum Out {
    /// The feed does not cover it, or gives no reading of the week or
    /// of the model's cap.
    Unread,
    /// Its reading is this many seconds old.
    Stale(i64),
    /// It refuses work now: rejected, paying, spent, logged out.
    Refused(String),
    /// The work's reading has reached its stop.
    AtStop { reading: f64, stop_at: f64 },
    /// After the panes there, less than the work needs is left.
    Short { left: f64, need: f64 },
}

impl Out {
    /// Why, as words for a person; `model` as the work names it.
    pub fn why(&self, model: &str) -> String {
        let pct = |x: f64| (x * 100.0).round() as i64;
        match self {
            Out::Unread => format!("no reading of {model} there"),
            Out::Stale(s) => format!("its reading is {} minutes old (more than {})", s / 60, STALE_S / 60),
            Out::Refused(w) => format!("it refuses work now ({w})"),
            Out::AtStop { reading, stop_at } => format!("{model} is at {}%, its stop is {}%", pct(*reading), pct(*stop_at)),
            Out::Short { left, need } => {
                format!("{:.1} points of {model} left after the panes there, {:.1} needed", left.max(0.0) * 100.0, need * 100.0)
            }
        }
    }
}

/// The model's own cap reading on `room`, where the feed lists one.
fn cap_of(room: &Room, model: Option<&str>) -> Option<Option<f64>> {
    let (Room::Known { models, .. }, Some(want)) = (room, model) else { return None };
    models.iter().find(|(label, _)| same_model(want, label)).map(|(_, u)| *u)
}

fn left_week(room: &Room) -> f64 {
    match room {
        Room::Known { util_7d: Some(week), .. } => 1.0 - week,
        _ => 0.0,
    }
}

/// What `model` can still use on `room` now, in week points, and the
/// share of a week its full amount is (`kappa` where a cap narrows it,
/// else 1); `None` where a reading it needs is missing.
pub fn left(room: &Room, model: Option<&str>, kappa: f64) -> Option<(f64, f64)> {
    let Room::Known { util_7d: Some(week), .. } = room else { return None };
    let week_left = (1.0 - week).max(0.0);
    match cap_of(room, model) {
        Some(Some(cap)) => Some(((kappa * (1.0 - cap)).max(0.0).min(week_left), kappa)),
        Some(None) => None,
        None => Some((week_left, 1.0)),
    }
}

/// The work's reading of `room` (see the module), where it is read.
pub fn reading(room: &Room, model: Option<&str>, kappa: f64) -> Option<f64> {
    left(room, model, kappa).map(|(l, full)| (1.0 - l / full).clamp(0.0, 1.0))
}

/// [`reading`], where it was taken within [`STALE_S`] of `now`.
pub fn fresh_reading(room: &Room, model: Option<&str>, kappa: f64, now: i64) -> Option<f64> {
    let Room::Known { measured_at, models_measured_at, .. } = room else { return None };
    let capped = cap_of(room, model).is_some();
    let age = now - if capped { (*measured_at).min(*models_measured_at) } else { *measured_at };
    (age <= STALE_S).then(|| reading(room, model, kappa)).flatten()
}

/// The stop that leaves the panes of `around` what they use until the
/// binding window renews, and the work held there what it holds,
/// between [`STOP_LEAST`] and [`STOP_MOST`]; the highest where nothing
/// uses the account.
pub fn default_stop(around: &Around, capped: bool, full: f64) -> f64 {
    unclamped_stop(around, capped, full).clamp(STOP_LEAST, STOP_MOST)
}

/// [`default_stop`] before it is held between the bounds.
fn unclamped_stop(around: &Around, capped: bool, full: f64) -> f64 {
    1.0 - reserve(around, capped) / full
}

/// What the panes of `around` use until the binding window renews, and
/// the work held there.
fn reserve(around: &Around, capped: bool) -> f64 {
    if capped { around.load.restricted * around.cap_h + around.held.restricted } else { around.load.total() * around.week_h + around.held.total() }
}

/// Whether `room`, with `around`, can take `ask` at `now`.
pub fn judge(room: &Room, around: &Around, ask: &Ask, now: i64) -> Result<Fit, Out> {
    let Room::Known { status, measured_at, models_measured_at, .. } = room else { return Err(Out::Unread) };
    if room.refused_for(ask.model) || status == "paying" {
        let word = if status.is_empty() || status.starts_with("allowed") { "spent" } else { status.as_str() };
        return Err(Out::Refused(word.to_string()));
    }
    let (left, full) = left(room, ask.model, ask.kappa).ok_or(Out::Unread)?;
    let capped = cap_of(room, ask.model).is_some();
    let age = now - if capped { (*measured_at).min(*models_measured_at) } else { *measured_at };
    if age > STALE_S {
        return Err(Out::Stale(age));
    }
    let reading = (1.0 - left / full).clamp(0.0, 1.0);
    let stop_at = ask.stop_at.unwrap_or_else(|| default_stop(around, capped, full)).min(STOP_MOST);
    // a default stop keeps the held work's use above it, all of it unless the stop was clamped at STOP_LEAST
    let held_uncovered = if ask.stop_at.is_none() { (reserve(around, capped) - full * (1.0 - stop_at)).max(0.0) } else { f64::INFINITY };
    if reading >= stop_at {
        return Err(Out::AtStop { reading, stop_at });
    }
    let h = ask.hours;
    let week_after = left_week(room) - around.load.total() * h - around.held.total();
    let after = match cap_of(room, ask.model) {
        Some(Some(cap)) => (ask.kappa * (1.0 - cap) - around.load.restricted * h - around.held.restricted).min(week_after),
        _ => week_after,
    };
    // the work stops at its stop, which the panes and the held work there move it toward too
    let (theirs, held) = if capped { (around.load.restricted, around.held.restricted) } else { (around.load.total(), around.held.total()) };
    let room_to_stop = full * (stop_at - reading) - theirs * h - held.min(held_uncovered);
    let need = ask.rate * h;
    let spare = after.min(room_to_stop) - need;
    if spare < 0.0 {
        return Err(Out::Short { left: after.min(room_to_stop), need });
    }
    Ok(Fit { left, reading, stop_at, spare })
}

#[cfg(test)]
#[path = "allowance_tests.rs"]
mod tests;
