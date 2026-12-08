//! Who is logged in at each number, so that what was learnt of one
//! login is not read as the next one's when the same number is logged
//! in again to another account, or the number goes.

use super::Seen;

/// A fixed hash of who is logged in: the same in every build, so the
/// file it is kept in reads the same after an update.
pub fn login_hash(who: &str) -> u64 {
    who.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

impl Seen {
    /// Everything learnt at `profile`.
    pub fn forget(&mut self, profile: u8) {
        let had = self.logged_out.remove(&profile).is_some()
            | self.who.remove(&profile).is_some()
            | self.since.remove(&profile).is_some();
        let before = self.out.len();
        self.out.retain(|(p, _), _| *p != profile);
        self.dirty |= had || self.out.len() != before;
    }

    /// The numbers whose login changed or which are gone, with what was
    /// learnt there forgotten. `profiles` are every number there is with
    /// who is logged in there, `None` where nobody is: a number nobody is
    /// logged in to keeps what it had until someone logs in. Only a
    /// number seen logged in can go: what is known of one never listed
    /// here, as the default home, stays. A login seen in place of
    /// another at `now` takes no refusal from before `now` (`note`).
    pub fn logins(&mut self, profiles: &[(u8, Option<String>)], now: i64) -> Vec<u8> {
        let mut changed: Vec<u8> = self.who.keys().copied().filter(|p| !profiles.iter().any(|(n, _)| n == p)).collect();
        for p in &changed {
            self.forget(*p);
        }
        for (p, who) in profiles {
            let Some(who) = who else { continue };
            let h = login_hash(who);
            match self.who.get(p) {
                Some(was) if *was == h => continue,
                Some(_) => {
                    self.forget(*p);
                    self.since.insert(*p, now);
                    changed.push(*p);
                }
                None => {}
            }
            self.who.insert(*p, h);
            self.dirty = true;
        }
        marspot_sort::all(&mut changed);
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Refusal, Window};
    use super::*;

    fn refused(seen: &mut Seen, p: u8) {
        seen.note(p, &Refusal { at: 100, model: String::new(), logged_out: true, window: Window::Week });
        seen.note(p, &Refusal { at: 100, model: "fable".into(), logged_out: false, window: Window::Week });
    }

    fn at(seen: &Seen, p: u8) -> bool {
        seen.logged_out.contains_key(&p) || seen.out.keys().any(|(n, _)| *n == p)
    }

    #[test]
    fn seen_another_login_at_the_same_number_starts_with_nothing_learnt() {
        let mut seen = Seen::default();
        let first = [(9, Some("a".to_string())), (10, Some("b".to_string()))];
        assert!(seen.logins(&first, 50).is_empty(), "the first look only learns who is there");
        for p in [0, 9, 10, 255] {
            refused(&mut seen, p);
        }
        assert!(seen.logins(&first, 50).is_empty());
        assert!(at(&seen, 0) && at(&seen, 255), "numbers never listed keep what is known of them");
        // P10 logged out: what it had stays until someone logs in
        assert!(seen.logins(&[(9, Some("a".into())), (10, None)], 50).is_empty());
        assert!(at(&seen, 10));
        // another account at P10
        assert_eq!(seen.logins(&[(9, Some("a".into())), (10, Some("c".into()))], 50), [10]);
        assert!(!at(&seen, 10) && at(&seen, 9), "P9 keeps its refusals");
        // kept across a restart, the same login is the same
        let text = seen.changed().unwrap();
        let mut back = Seen::decode(&text);
        assert!(back.logins(&[(9, Some("a".into())), (10, Some("c".into()))], 60).is_empty());
        // P9 removed: forgotten
        assert_eq!(back.logins(&[(10, Some("c".into()))], 60), [9]);
        assert!(!at(&back, 9));
    }

    /// The pane that met the earlier login's refusal still has it in its
    /// record after the number is logged in to another account, and it
    /// is read again on the next scan: it stays the earlier login's.
    #[test]
    fn a_refusal_from_before_another_login_is_not_the_new_accounts() {
        let mut seen = Seen::default();
        assert!(seen.logins(&[(3, Some("a".into()))], 1_000).is_empty());
        let old = Refusal { at: 1_100, model: String::new(), logged_out: false, window: Window::Week };
        let lost = Refusal { at: 1_150, model: String::new(), logged_out: true, window: Window::Week };
        assert!(seen.note(3, &old) && seen.note(3, &lost));
        assert_eq!(seen.logins(&[(3, Some("b".into()))], 1_200), [3]);
        assert!(!seen.note(3, &old) && !seen.note(3, &lost), "read again from the pane's record");
        assert!(!at(&seen, 3));
        // kept across a restart
        let mut back = Seen::decode(&seen.changed().unwrap());
        assert!(back.logins(&[(3, Some("b".into()))], 1_300).is_empty());
        assert!(!back.note(3, &old));
        let new = Refusal { at: 1_250, ..old };
        assert!(back.note(3, &new), "met after the new login was seen");
        assert!(at(&back, 3));
    }
}
    