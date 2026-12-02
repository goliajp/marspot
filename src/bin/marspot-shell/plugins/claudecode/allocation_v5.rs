//! v5 beside the live scheduler, acting on nothing: with `sched.v5_shadow
//! = 1` in the settings, each pane's best move under v5 (`level2::v5`)
//! and where a new Fable and a new other-model helper would go are
//! worked out from the pane plan's input at most once a minute, and a
//! line with every number is logged for each pane whose target or answer
//! changed (`sched.v5`) and for each helper class whose account changed
//! (`sched.v5.place`).  Off by default; nothing here moves or places.
//! Each pass logs what it took (`sched.v5.pass`); a layout past
//! `PAIRS_CAP` pane-account pairs is skipped and said so.

use marspot_term::id_hash::IdMap;
use std::time::Instant;

use marspot_agent::sched::forecast::Forecast;
use marspot_agent::sched::level2::v5;
use marspot_agent::sched::level2::{Input, Pane};
use crate::plugins::allocation::RHO0;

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
        barred: 0,
        switches_left: 0,
        disturb_left: 0,
        attended: false,
    }
}

impl Shadow {
    pub(super) fn scan(&mut self, input: &Input, forecast: Option<&Forecast>, now: i64) -> Vec<(&'static str, String)> {
        if self.at.is_some_and(|at| now - at < EVERY_S) || input.panes.is_empty() {
            return Vec::new();
        }
        self.at = Some(now);
        let pairs = input.panes.len() * input.accounts.len();
        if pairs > PAIRS_CAP {
            return vec![("sched.v5.pass", format!("skipped pairs={pairs} cap={PAIRS_CAP}"))];
        }
        let t0 = Instant::now();
        let sp = v5::Spread::of(forecast);
        let mut log = Vec::new();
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
        Account { q: Quant { id, r, f, t, tf: t, open: true, stale: false }, spare: 0.0, price: [1.0, 1.0] }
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
        let log = sh.scan(&input, None, 1000);
        assert!(log.iter().any(|(k, l)| *k == "sched.v5" && l.starts_with("sid=9 P1 → P2")), "{log:?}");
        assert!(log.iter().any(|(k, l)| *k == "sched.v5.place" && l.starts_with("helper=plain to=P2")), "{log:?}");
        // within the minute nothing is worked out; after it, nothing changed
        assert!(sh.scan(&input, None, 1030).is_empty());
        let again = sh.scan(&input, None, 1100);
        assert!(again.iter().all(|(k, _)| *k == "sched.v5.pass"), "{again:?}");
    }
}
