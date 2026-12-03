//! A number logged in to another account, or gone, starts again: its
//! burn, its week's cycle and its last reading were the other account's.

use marspot_agent::quota::seen::login_hash;

use super::Allocation;

impl Allocation {
    /// `profiles` with who is logged in at each, `None` where nobody is;
    /// a line for each number forgotten.
    pub(in crate::plugins::claudecode) fn logins(&mut self, profiles: &[(u8, Option<String>)]) -> Vec<(&'static str, String)> {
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
            if self.who.insert(*p, h).is_some_and(|was| was != h) {
                self.forget_account(*p);
                log.push(("alloc.login_changed", format!("profile={p} why=another_login")));
            }
        }
        log
    }

    fn forget_account(&mut self, p: u8) {
        self.slopes.remove(&p);
        self.more.forget(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allocation_another_login_at_a_number_starts_its_burn_again() {
        let d = marspot_term::test_env::TempDir::new("alloc-logins");
        let mut a = Allocation::new(d.join("alloc_events"));
        let at = |n: u8, who: &str| (n, Some(who.to_string()));
        assert!(a.logins(&[at(9, "a"), at(10, "b")]).is_empty());
        for p in [9, 10] {
            let s = a.slopes.entry(p).or_default();
            s.0.note(0, 0.1, 5400);
            s.0.note(1200, 0.2, 5400);
        }
        assert!(a.logins(&[at(9, "a"), (10, None)]).is_empty(), "logged out only");
        let log = a.logins(&[at(9, "a"), at(10, "c")]);
        assert_eq!(log, [("alloc.login_changed", "profile=10 why=another_login".to_string())]);
        assert!(a.slopes.contains_key(&9) && !a.slopes.contains_key(&10));
        let log = a.logins(&[at(10, "c")]);
        assert_eq!(log, [("alloc.login_changed", "profile=9 why=gone".to_string())]);
        assert!(a.slopes.is_empty());
    }
}
