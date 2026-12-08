//! A refused login in a usage pass: the account's state moved on, each
//! change of it logged once, and the time before the second look.
//! What counts as logged out is `marspot_usage_claude::auth`'s; what is
//! logged of the token is when it ends.

use std::time::{Duration, Instant};

use marspot_term::{lx_info, lx_warn};
use marspot_usage_claude::auth::{Look, LOOK_AGAIN_S};

use super::feed::{iso_utc, Account, Auth, ReadState};

/// The time of one pass, in which a refusal and its second look are
/// told apart.
pub(super) struct Clock<'a> {
    /// When the pass began, unix seconds.
    pub began: i64,
    started: Instant,
    /// The latest time waited for.
    reached: i64,
    wait: Box<dyn FnMut(Duration) + 'a>,
}

impl<'a> Clock<'a> {
    pub(super) fn new(now: i64) -> Clock<'a> {
        Clock::with_wait(now, std::thread::sleep)
    }

    /// `wait` lets the time before the second look go by.
    pub(super) fn with_wait(now: i64, wait: impl FnMut(Duration) + 'a) -> Clock<'a> {
        Clock { began: now, started: Instant::now(), reached: now, wait: Box::new(wait) }
    }

    pub(super) fn at(&self) -> i64 {
        self.reached.max(self.began + self.started.elapsed().as_secs() as i64)
    }

    /// Let the time go by until every login that came in doubt in this
    /// pass may be looked at again; false, at once, when none did.
    pub(super) fn second_look(&mut self, accounts: &[Account]) -> bool {
        let Some(due) = accounts.iter().filter_map(|a| a.auth.look_again_at(self.began)).max() else {
            return false;
        };
        let at = self.at();
        // also for a doubt no look of this pass has dated again
        let left = (due - at).clamp(0, LOOK_AGAIN_S);
        if left > 0 {
            (self.wait)(Duration::from_secs(left as u64));
        }
        self.reached = at + left;
        true
    }
}

/// A read of `a` succeeded: its login works.
pub(super) fn taken(a: &mut Account, http: Option<u16>, at: i64) {
    looked(a, Look::Taken, http, at);
}

/// The login of `a` was refused at `at`.  Its numbers stay as the last
/// good read left them, and until the refusal is confirmed it counts as
/// an attempt that said nothing.
pub(super) fn refused(a: &mut Account, http: Option<u16>, current: bool, at: i64) {
    looked(a, Look::Refused { current }, http, at);
    a.read = if a.auth == Auth::LoggedOut { ReadState::AuthFailed } else { ReadState::Unreachable };
}

/// No login of `a` was found stored.  One was before if it was ever
/// read, the end of its token is known or one was found stored; the
/// feed keeps all three.
pub(super) fn missing(a: &mut Account, at: i64) {
    looked(a, Look::Missing { seen: was_stored(a) }, None, at);
    a.read = ReadState::AuthFailed;
}

/// Whether finding no login of `a` stored at `at` closes it.
pub(super) fn missing_closes(a: &Account, at: i64) -> bool {
    a.auth != Auth::LoggedOut && a.auth.after(Look::Missing { seen: was_stored(a) }, at) == Auth::LoggedOut
}

fn was_stored(a: &Account) -> bool {
    a.has_reading() || a.login.access_expires_at.is_some() || a.login.stored_at.is_some()
}

/// This look said nothing about the login of `a`.
pub(super) fn silent(a: &mut Account, at: i64) {
    looked(a, Look::Silent, None, at);
}

fn looked(a: &mut Account, look: Look, http: Option<u16>, at: i64) {
    let was = a.auth;
    a.auth = was.after(look, at);
    if was == a.auth {
        return;
    }
    let account = a.name.clone();
    let http = http.map_or_else(|| "-".to_string(), |s| s.to_string());
    let token_ends = a.login.access_expires_at.map_or_else(|| "-".to_string(), iso_utc);
    match (was, a.auth) {
        (Auth::Ok | Auth::Missed { .. }, Auth::Doubted { .. }) => {
            lx_info!("usage.auth.failed", "login refused once; asked again before it counts", account = account, http = http, token_ends = token_ends);
        }
        (Auth::Ok | Auth::Missed { .. } | Auth::Doubted { .. }, Auth::LoggedOut) => {
            let why = if matches!(look, Look::Missing { .. }) { "no login found stored, twice in a row" } else { "login refused again with the login stored" };
            lx_warn!("usage.auth.logged_out", why, account = account, http = http, token_ends = token_ends);
        }
        (Auth::Doubted { .. } | Auth::LoggedOut, Auth::Ok) => {
            lx_info!("usage.auth.recovered", "login taken again", account = account, http = http, token_ends = token_ends);
        }
        _ => {}
    }
}

#[cfg(test)]
#[path = "auth_tests.rs"]
mod tests;
