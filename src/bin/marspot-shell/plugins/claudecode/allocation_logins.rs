//! A number logged in to another account, or gone, starts again: its
//! burn, its week's cycle and its last reading were the other account's.
//!
//! The feed reads each account under the number it was logged in at
//! when it was read, and the scan pairs a number with a feed row by the
//! address its config names now.  Right after a login changes, the feed
//! row with the new address was read for another number (or for nobody
//! here), so the number's reading waits for the feed to read it again,
//! for at most `HOLD_S`.

use marspot_agent::quota::seen::login_hash;

use super::Allocation;
use crate::plugins::claudecode::allocation_inputs::AccountIn;

/// How long a number whose login changed waits for the feed to read it
/// again before it is planned on the reading there is: three feed
/// passes.  A pass may miss one account (a read that fails or times
/// out); three in a row is a login the feed does not read at all, an
/// auth error or a read that keeps failing, and the number would
/// otherwise stay out of the plan until the shell restarts.
pub(in crate::plugins::claudecode) const HOLD_S: i64 = 3 * crate::plugins::usage::PASS_EVERY.as_secs() as i64;

/// Who is logged in at a number.
#[derive(Clone, Copy, Debug)]
pub(in crate::plugins::claudecode) struct Login {
    /// The login, as `login_hash` has it.
    hash: u64,
    /// When it replaced another there, until the feed reads it or
    /// `HOLD_S` passes.
    changed_at: Option<i64>,
    /// The hold was logged.
    said: bool,
}

impl Allocation {
    /// `profiles` with who is logged in at each, `None` where nobody is;
    /// a line for each number forgotten.
    pub(in crate::plugins::claudecode) fn logins(&mut self, profiles: &[(u8, Option<String>)], now: i64) -> Vec<(&'static str, String)> {
        let mut log = Vec::new();
        if profiles.is_empty() {
            return log;
        }
        let gone: Vec<u8> = self.who.keys().copied().filter(|p| !profiles.iter().any(|(n, _)| n == p)).collect();
        for p in gone {
            self.who.remove(&p);
            self.forget_account(p);
            log.push(("alloc.login_changed", format!("profile={p} why=gone")));
        }
        for (p, who) in profiles {
            let Some(hash) = who.as_deref().map(login_hash) else { continue };
            match self.who.get(p) {
                None => {
                    self.who.insert(*p, Login { hash, changed_at: None, said: false });
                }
                Some(was) if was.hash != hash => {
                    self.who.insert(*p, Login { hash, changed_at: Some(now), said: false });
                    self.forget_account(*p);
                    log.push(("alloc.login_changed", format!("profile={p} why=another_login")));
                }
                Some(_) => {}
            }
        }
        log
    }

    /// `accounts` without a reading taken before its number's login last
    /// changed, for `HOLD_S` at most: it is another number's account, and
    /// writing it would end a cycle that is not this number's.  A line
    /// when a number starts to be held and one when it is planned again.
    pub(in crate::plugins::claudecode) fn settled(&mut self, accounts: &mut Vec<AccountIn>, now: i64) -> Vec<(&'static str, String)> {
        let mut log = Vec::new();
        for (p, login) in self.who.iter_mut() {
            let Some(at) = login.changed_at else { continue };
            let why = if accounts.iter().any(|a| a.profile == *p && a.measured_at > at) {
                "read_again"
            } else if now - at >= HOLD_S {
                "unread"
            } else {
                if !login.said {
                    login.said = true;
                    log.push(("alloc.login_held", format!("profile={p} until={}", at + HOLD_S)));
                }
                continue;
            };
            login.changed_at = None;
            log.push(("alloc.login_settled", format!("profile={p} why={why} held_s={}", now - at)));
        }
        accounts.retain(|a| self.who.get(&a.profile).is_none_or(|w| w.changed_at.is_none()));
        log
    }

    fn forget_account(&mut self, p: u8) {
        self.slopes.remove(&p);
        self.more.forget(p);
    }
}

#[cfg(test)]
#[path = "allocation_logins_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "allocation_accounts_tests.rs"]
mod accounts_tests;
