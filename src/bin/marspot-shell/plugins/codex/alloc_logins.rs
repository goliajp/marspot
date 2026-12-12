//! A codex number logged in to another account, or gone, starts again:
//! the week a pane's rollout read there, its balance and its open
//! credit periods were the other account's.
//!
//! A codex started before the login changed still runs on the account
//! it started on, so what its rollout reads is not counted for the
//! number's new login.  The same holds while nobody is logged in there
//! and after: a logout or a number gone leaves a mark with no login, so
//! the login read next is dated from the reads that saw none.

use marspot_agent::quota::seen::login_hash;
use marspot_term::id_hash::IdMap;

use super::super::alloc_per_point::PeriodStore;
use super::super::alloc_wallet::{Seen, Wallets};
use super::super::credits::spent_week;
use super::{AccountIn, CodexAlloc, Log};
use crate::plugins::usage::login_read::signed_in::CodexLogin;

/// Who is logged in at a number.
#[derive(Clone, Copy, Debug)]
pub(in super::super) struct Login {
    /// The login, as `login_hash` has it; `None` while nobody is logged
    /// in there or the number is gone.
    hash: Option<u64>,
    /// The last read that saw this login, or saw none.
    seen: i64,
    /// When it replaced another login there, or the last one went, as
    /// early as the reads can tell: the last read that still saw the
    /// other one.  `None` for one first seen.
    since: Option<i64>,
}

pub(in super::super) type Logins = IdMap<u8, Login>;

impl CodexAlloc {
    /// The logins at the numbers there are, as read at `read_at`; a line
    /// for each number forgotten.  A number missing from `logins` is
    /// gone.  A login that cannot be told (`Unread`, `NoId`) keeps what
    /// the number holds: only a logout or another account's id forgets it.
    pub(in super::super) fn logins(&mut self, logins: &[(u8, CodexLogin)], read_at: i64) -> Log {
        let mut log = Vec::new();
        let gone: Vec<u8> = self.who.keys().copied().filter(|p| !logins.iter().any(|(n, _)| n == p)).collect();
        for p in gone {
            if self.no_login(p, read_at) {
                log.push(("codex.alloc.login_changed", format!("profile={p} why=gone")));
            }
        }
        for (p, login) in logins {
            match login {
                CodexLogin::Out => {
                    if self.no_login(*p, read_at) {
                        log.push(("codex.alloc.login_changed", format!("profile={p} why=logged_out")));
                    }
                }
                CodexLogin::Id(id) => {
                    let hash = Some(login_hash(id));
                    match self.who.get_mut(p) {
                        None => {
                            self.who.insert(*p, Login { hash, seen: read_at, since: None });
                        }
                        // after a logout: what the number held is forgotten already
                        Some(was) if was.hash.is_none() => *was = Login { hash, seen: read_at, since: Some(was.seen) },
                        Some(was) if was.hash != hash => {
                            *was = Login { hash, seen: read_at, since: Some(was.seen) };
                            self.forget_account(*p);
                            log.push(("codex.alloc.login_changed", format!("profile={p} why=another_login")));
                        }
                        Some(was) => was.seen = was.seen.max(read_at),
                    }
                }
                CodexLogin::NoId | CodexLogin::Unread => {}
            }
        }
        log
    }

    /// Nobody is logged in at `p` as read at `read_at`: what it held is
    /// forgotten, and a codex started before is not this number's from
    /// now on.  True when a login was there to forget.
    fn no_login(&mut self, p: u8, read_at: i64) -> bool {
        let had = match self.who.get_mut(&p) {
            Some(was) if was.hash.is_none() => {
                was.seen = was.seen.max(read_at);
                return false;
            }
            was => was.is_some(),
        };
        self.who.insert(p, Login { hash: None, seen: read_at, since: Some(read_at) });
        if had {
            self.forget_account(p);
        }
        had
    }

    /// A codex on `profile` started at `started_at` runs on the login
    /// there now.
    pub(in super::super) fn of_this_login(&self, profile: u8, started_at: i64) -> bool {
        self.who.get(&profile).and_then(|l| l.since).is_none_or(|since| started_at >= since)
    }

    /// A rollout's reading of its account's week and balance, counted
    /// only when its codex runs on the number's login now.
    pub(super) fn limits_reading(&mut self, started_at: i64, s: Seen) {
        if !self.of_this_login(s.profile, started_at) {
            return;
        }
        if let Some((used, renews)) = s.week
            && self.limits.get(&s.profile).is_none_or(|(was, _, _)| s.at > *was)
        {
            self.limits.insert(s.profile, (s.at, used, renews));
        }
        self.credit_reading(s.profile, s.at, s.balance);
        self.wallets.seen(s);
    }

    /// The feed's credits balances, written at `at`.  A balance written
    /// before its number's login changed is the last login's and is left
    /// out, else `logins` forgets it and this puts it back.
    pub(in super::super) fn feed_balances(&mut self, at: i64, list: Vec<(u8, f64)>, accounts: &[AccountIn], now: i64) {
        for (n, b) in list {
            if !self.of_this_login(n, at) {
                continue;
            }
            let spent = accounts.iter().find(|a| a.profile == n).and_then(|a| spent_week(a, now));
            self.credit_seen.saw(n, at, b, spent);
        }
    }

    fn forget_account(&mut self, p: u8) {
        self.limits.remove(&p);
        self.credit_seen.forget(p);
        self.wallets.forget(p);
    }
}

impl Wallets {
    /// Account `profile` is another account now, or gone: its balance,
    /// spends and open weeks were that account's.
    fn forget(&mut self, profile: u8) {
        self.accounts.remove(&profile);
        self.pending.retain(|s| s.profile != profile);
        self.periods.forget(profile);
        self.cost.forget(profile);
    }
}

impl PeriodStore {
    /// Account `profile`'s open week is dropped: its login changed.
    fn forget(&mut self, profile: u8) {
        self.dirty |= self.open.remove(&profile).is_some();
    }
}

#[cfg(test)]
#[path = "alloc_logins_tests.rs"]
mod tests;
