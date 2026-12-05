//! A number logged in to another account, or gone, starts again: its
//! burn, its week's cycle and its last reading were the other account's.
//!
//! The feed reads each account under the number it was logged in at
//! when it was read, and the scan pairs a number with a feed row by the
//! address its config names now.  Right after a login changes, the feed
//! row with the new address was read for another number (or for nobody
//! here), so the number's reading waits for the feed to read it again.

use marspot_agent::quota::seen::login_hash;

use super::Allocation;
use crate::plugins::claudecode::allocation_inputs::AccountIn;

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
            let Some(h) = who.as_deref().map(login_hash) else { continue };
            match self.who.get(p) {
                None => {
                    self.who.insert(*p, (h, None));
                }
                Some((was, _)) if *was != h => {
                    self.who.insert(*p, (h, Some(now)));
                    self.forget_account(*p);
                    log.push(("alloc.login_changed", format!("profile={p} why=another_login")));
                }
                Some(_) => {}
            }
        }
        log
    }

    /// `accounts` without a reading taken before its number's login last
    /// changed: it is another number's account, and writing it would
    /// end a cycle that is not this number's.
    pub(in crate::plugins::claudecode) fn settled(&self, accounts: &mut Vec<AccountIn>) {
        accounts.retain(|a| self.who.get(&a.profile).and_then(|w| w.1).is_none_or(|at| a.measured_at > at));
    }

    fn forget_account(&mut self, p: u8) {
        self.slopes.remove(&p);
        self.more.forget(p);
    }
}

#[cfg(test)]
#[path = "allocation_logins_tests.rs"]
mod tests;
