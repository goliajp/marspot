//! v5 beside the live scheduler, acting on nothing: with `sched.v5_shadow
//! = 1` in the settings, each pane's best move under v5 (`level2::v5`)
//! and where a new Fable and a new other-model helper would go are
//! worked out from the pane plan's input at most once a minute, and a
//! line with every number is logged for each pane whose target or answer
//! changed (`sched.v5`) and for each helper class whose account changed
//! (`sched.v5.place`).  Off by default; nothing here moves or places.
//! Each pass logs what it took (`sched.v5.pass`); a layout past
//! `PAIRS_CAP` pane-account pairs is skipped and said so.  Accounts the
//! feed reads a five-hour window for are planned with it (`fives`); how
//! many of those windows had no end read, and were assumed to renew a
//! whole window on, is logged when it changes (`sched.v5.fives`).

use marspot_term::id_hash::IdMap;
use std::time::Instant;

use marspot_agent::sched::forecast::Forecast;
use marspot_agent::sched::level2::v5;
use marspot_agent::quota::room::FIVE_HOUR_SPENT;
use marspot_agent::sched::level2::{Input, Pane};
use crate::plugins::allocation::RHO0;

use super::super::allocation_inputs::AccountIn;

/// At most this often, seconds.
const EVERY_S: i64 = 60;
/// Panes whose last answer is kept at most.
const SAID_CAP: usize = 256;
/// Pane-account pairs a pass values at most: each pair is nine maximum
/// flows, and a pass runs on the pane plan's worker.
const PAIRS_CAP: usize = 256;

/// Whether the settings turn the shadow on.
pub(super) fn on(s: &marspot::settings::SchedSettings) -> bool {
    s.overrides.iter().any(|(k, v)| k == "v5_shadow" && *v >= 1.0)
}

#[derive(Debug, Default)]
pub(super) struct Shadow {
    at: Option<i64>,
    said: IdMap<u64, String>,
    placed: [Option<u8>; 2],
    /// The windows with no end read, as last logged.
    guessed: usize,
}

/// The five-hour windows a pass plans with, and how many of them the
/// feed gave no end for.
#[derive(Debug)]
pub(super) struct Windows {
    pub fives: v5::Fives,
    pub guessed: usize,
}

impl Windows {
    #[cfg(test)]
    const NONE: Windows = Windows { fives: v5::Fives::NONE, guessed: 0 };
}

/// A helper of `restricted` class at the default speed, on no account.
fn helper(restricted: bool) -> Pane {
    let speed = if restricted { [RHO0, 0.0] } else { [0.0, RHO0] };
    Pane {
        sid: 0,
        on: 0,
        restricted,
        speed,
        high: speed.map(|x| 1.5 * x),
        low: speed.map(|x| 0.3 * x),
        mean: speed,
        rewrite: 0.0,
        lost_work: 0.0,
        clean_per_h: 0.0,
        long_background: false,
        earliest_h: 0.0,
        left: None,
        barred: Default::default(),
        switches_left: 0,
        disturb_left: 0,
        attended: false,
    }
}

/// The five-hour windows of `accounts` as of `now`: what is left of the
/// running one at `v5::FIVE_FULL` a window, spent from the margin the
/// choices read it spent at; one with no end read renews five hours on,
/// and none renews later than that, a window's whole length.
/// An account closed with its week and Fable window left is closed by
/// its window alone; one that cannot log in has no window here
/// (`allocation_inputs::logged_in_window`).
pub(super) fn fives(accounts: &[AccountIn], now: i64) -> Windows {
    let guessed = accounts.iter().filter(|a| a.five.is_some_and(|(_, at)| at.is_none())).count();
    let list: Vec<v5::Five> = accounts
        .iter()
        .filter_map(|a| {
            let (used, renews) = a.five?;
            let spent = used >= FIVE_HOUR_SPENT;
            let left = if spent { 0.0 } else { (1.0 - used).max(0.0) * v5::FIVE_FULL };
            // an end the feed does not give is assumed a whole window
            // away, the longest a window runs
            let renews_h = renews.map_or(v5::FIVE_H, |at| ((at - now) as f64 / 3600.0).min(v5::FIVE_H));
            let only = !a.open && spent && a.week_used < 1.0 && a.fable_used.is_none_or(|u| u < 1.0);
            Some(v5::Five { id: a.profile, left, renews_h, full: v5::FIVE_FULL, only })
        })
        .collect();
    Windows { fives: v5::Fives::of(list), guessed }
}

impl Shadow {
    pub(super) fn scan(&mut self, input: &Input, forecast: Option<&Forecast>, windows: impl FnOnce() -> Windows, now: i64) -> Vec<(&'static str, String)> {
        if self.at.is_some_and(|at| now - at < EVERY_S) || input.panes.is_empty() {
            return Vec::new();
        }
        self.at = Some(now);
        let pairs = input.panes.len() * input.accounts.len();
        if pairs > PAIRS_CAP {
            return vec![("sched.v5.pass", format!("skipped pairs={pairs} cap={PAIRS_CAP}"))];
        }
        let t0 = Instant::now();
        let w = windows();
        let mut log = Vec::new();
        if w.fives.dropped() > 0 || w.guessed != self.guessed {
            self.guessed = w.guessed;
            log.push(("sched.v5.fives", format!("dropped={} cap={} guessed={}", w.fives.dropped(), v5::Fives::CAP, w.guessed)));
        }
        let sp = v5::Spread::of(forecast).with_fives(w.fives);
        let moves = v5::moves(input, &sp, &[], |_| true, |_, _| true);
        self.said.retain(|sid, _| moves.iter().any(|m| m.sid == *sid));
        for m in &moves {
            let decision = format!("{}|{}", m.to, m.worth());
            if self.said.get(&m.sid) != Some(&decision) && (self.said.len() < SAID_CAP || self.said.contains_key(&m.sid)) {
                self.said.insert(m.sid, decision);
                log.push(("sched.v5", m.line()));
            }
        }
        for (k, restricted) in [(0, true), (1, false)] {
            let x = v5::place(input, &sp, &[], &helper(restricted), |_| true);
            let to = x.map(|x| input.accounts[x.j].q.id);
            if to != self.placed[k] {
                self.placed[k] = to;
                let class = if restricted { "fable" } else { "plain" };
                let price = |x: &v5::Placed| x.price.map_or("-".to_string(), |p| format!("{p:.3}"));
                let what = x.map_or("to=-".to_string(), |x| format!("to=P{} rise={:.5} price={}", input.accounts[x.j].q.id, x.rise, price(&x)));
                log.push(("sched.v5.place", format!("helper={class} {what}")));
            }
        }
        let ms = t0.elapsed().as_secs_f64() * 1e3;
        log.push(("sched.v5.pass", format!("pairs={pairs} ms={ms:.1} spread={:.2},{:.2}/{:.2},{:.2}", sp.lo[0], sp.hi[0], sp.lo[1], sp.hi[1])));
        log
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use marspot_agent::quota::Quant;
    use marspot_agent::sched::level2::{Account, Limits};

    fn acct(id: u8, r: f64, f: f64, t: f64) -> Account {
        Account { q: Quant { id, r, f, t, tf: t, open: true, stale: false }, spare: 0.0, price: [1.0, 1.0], renewed: false }
    }

    #[test]
    fn allocation_v5_shadow_is_off_unless_set_and_logs_changed_answers_only() {
        let s = |body: &str| marspot::settings::parse(body).sched;
        assert!(!on(&s("")));
        assert!(!on(&s("sched.v5_shadow = 0\n")));
        assert!(on(&s("sched.v5_shadow = 1\n")));
        // an other-model pane past the split beside an account with room
        // only other models can use, Fable short
        let a = [acct(1, 0.30, 0.5, 150.0), acct(2, 0.80, 0.5, 150.0)];
        let mut p: Vec<Pane> = (1..=4).map(|sid| Pane { sid, on: 1, ..helper(true) }).collect();
        p.push(Pane { sid: 9, on: 1, ..helper(false) });
        let input = Input { accounts: &a, panes: &p, young: [0.0; 2], window_full: 0.5, pi: 0.5, fleet_left: 8, notices_left: 4, stale_feed: false, limits: Limits::STEADY };
        let mut sh = Shadow::default();
        let log = sh.scan(&input, None, || Windows::NONE, 1000);
        assert!(log.iter().any(|(k, l)| *k == "sched.v5" && l.starts_with("sid=9 P1 → P2")), "{log:?}");
        assert!(log.iter().any(|(k, l)| *k == "sched.v5.place" && l.starts_with("helper=plain to=P2")), "{log:?}");
        // within the minute nothing is worked out, the windows not even read;
        // after it, nothing changed
        assert!(sh.scan(&input, None, || unreachable!("windows read inside the minute"), 1030).is_empty());
        let again = sh.scan(&input, None, || Windows::NONE, 1100);
        assert!(again.iter().all(|(k, _)| *k == "sched.v5.pass"), "{again:?}");
    }

    #[test]
    fn allocation_v5_a_full_five_hours_closes_the_account_until_its_reset() {
        use super::super::super::account;
        use super::super::super::allocation_inputs::account_in;
        use crate::plugins::allocation::{Class, KAPPA_FABLE};
        use marspot::cc_usage::CcAccount;
        let now = 1_796_000_000;
        let row = CcAccount {
            tier: String::new(),
            login: Default::default(),
            read_at_profile: None,
            account_id: None,
            util_5h: Some(0.99),
            reset_5h: Some(now + 7200),
            name: "a".into(),
            email: "a".into(),
            status: "rejected".into(),
            util_7d: Some(0.4),
            reset_7d: Some(now + 3 * 86_400),
            model_limits: Vec::new(),
            collected_at: now - 60,
            limits_as_of: None,
            as_of_5h: None,
            as_of_7d: None,
        };
        let at = |t: i64| account_in(&account::account(1, &row, None, None, KAPPA_FABLE, t), t).unwrap();
        // the week and Fable have room; the five hours are spent
        let shut = at(now);
        assert!(!shut.reading(now, 0.0).accepts(Class::Plain));
        let f = fives(std::slice::from_ref(&shut), now).fives;
        assert_eq!(f.get(1), Some(&v5::Five { id: 1, left: 0.0, renews_h: 2.0, full: v5::FIVE_FULL, only: true }));
        // the same row read at its reset: open, a whole window
        let back = at(now + 7200);
        assert!(back.reading(now + 7200, 0.0).accepts(Class::Plain));
        let f = fives(std::slice::from_ref(&back), now + 7200).fives;
        assert_eq!(f.get(1), Some(&v5::Five { id: 1, left: v5::FIVE_FULL, renews_h: v5::FIVE_H, full: v5::FIVE_FULL, only: false }));
        // an account the feed reads no window for has none
        let none = AccountIn { five: None, ..back.clone() };
        assert!(fives(&[none], now).fives.is_empty());
        // nor has one that cannot log in, whatever its window read
        let out = super::super::super::allocation_inputs::logged_in_window(at(now), "auth_error");
        assert!(fives(&[out], now).fives.is_empty());
        assert!(!fives(&[super::super::super::allocation_inputs::logged_in_window(back, "allowed")], now).fives.is_empty());
    }

    #[test]
    fn allocation_v5_a_window_renews_within_five_hours_and_an_unread_end_is_counted() {
        let now = 1_796_000_000;
        let five = |profile, five| AccountIn { profile, week_used: 0.5, fable_used: Some(0.0), fable_known: true, week_renews: now + 100 * 3600, fable_renews: now + 100 * 3600, open: true, measured_at: now, supply: Vec::new(), five: Some(five) };
        // an end read further out than a window runs is read as a window
        let far = fives(&[five(1, (0.5, Some(now + 9 * 3600)))], now);
        assert_eq!(far.fives.get(1).map(|f| f.renews_h), Some(v5::FIVE_H));
        assert_eq!(far.guessed, 0);
        let near = fives(&[five(1, (0.5, Some(now + 1800)))], now);
        assert_eq!(near.fives.get(1).map(|f| f.renews_h), Some(0.5));
        // no end read: assumed a whole window, and counted
        let w = |guessed: bool| fives(&[five(1, (0.5, if guessed { None } else { Some(now + 3600) })), five(2, (0.1, Some(now + 3600)))], now);
        assert_eq!(w(true).guessed, 1);
        assert_eq!(w(true).fives.get(1).map(|f| f.renews_h), Some(v5::FIVE_H));
        let a = [acct(1, 0.30, 0.5, 150.0), acct(2, 0.80, 0.5, 150.0)];
        let p = [Pane { sid: 9, on: 1, ..helper(false) }];
        let input = Input { accounts: &a, panes: &p, young: [0.0; 2], window_full: 0.5, pi: 0.5, fleet_left: 8, notices_left: 4, stale_feed: false, limits: Limits::STEADY };
        let said = |log: Vec<(&str, String)>| log.into_iter().filter(|(k, _)| *k == "sched.v5.fives").map(|(_, l)| l).collect::<Vec<_>>();
        let mut sh = Shadow::default();
        assert_eq!(said(sh.scan(&input, None, || w(true), now)), [format!("dropped=0 cap={} guessed=1", v5::Fives::CAP)]);
        // logged when the count changes only
        assert!(said(sh.scan(&input, None, || w(true), now + 60)).is_empty());
        assert_eq!(said(sh.scan(&input, None, || w(false), now + 120)), [format!("dropped=0 cap={} guessed=0", v5::Fives::CAP)]);
        assert!(said(sh.scan(&input, None, || w(false), now + 180)).is_empty());
    }
}
