//! `sched-sim run --accounts`: each account's stranded Fable window over
//! a run, points, read off the accounts sampled every five minutes and
//! just before every renewal and reset.
//!
//! The window past the week (`v − w`, when positive) is Fable room no
//! Fable work can use any more: other work spent the week under it.  An
//! account's stranded room is that excess just before each time its
//! week comes back (a renewal or a reset), and at the run's end, summed.
//! Unlike the run's `stranded_fable_pts_per_day`, which counts only at
//! renewals, this counts a day that ends before the account renews.
//!
//! After them each hour's week and window left of every account, points.
//!
//! The excess an account already had at the first sample was stranded
//! before the run, whatever the policy does; `made` is the rest, what
//! the run itself stranded.

use marspot_agent::sched::sim::Outcome;
use marspot_agent::sched::sim::script::{Script, WEEK_S};

/// Sampled this often, seconds.
pub const EVERY_S: i64 = 300;
/// A week this much fuller than at the last sample came back, weeks.
const BACK: f64 = 0.01;

/// The moments to sample a run of `s` at: every `EVERY_S`, and a second
/// before each renewal and reset, where the excess it ends is largest.
pub fn probes(s: &Script) -> Vec<i64> {
    let mut v: Vec<i64> = (1..).map(|k| k * EVERY_S).take_while(|t| *t <= s.end).collect();
    for a in &s.windowed {
        let last = a.renew.last().copied();
        let later = last.into_iter().flat_map(|r| (1..).map(move |k| r + k * WEEK_S));
        v.extend(a.renew.iter().copied().chain(later).take_while(|r| *r <= s.end).map(|r| r - 1));
    }
    v.extend(s.resets.iter().map(|r| r.at - 1));
    v.retain(|t| (0..=s.end).contains(t));
    marspot_sort::by_key(&mut v, |t| *t);
    v.dedup();
    v
}

/// One account's stranded window over a run, weeks.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Strand {
    pub id: u8,
    pub total: f64,
    pub at_start: f64,
    last_excess: f64,
    last_week: f64,
}

impl Strand {
    pub fn made(&self) -> f64 {
        self.total - self.at_start
    }
}

/// Per account, by id.
pub fn stranded(o: &Outcome) -> Vec<Strand> {
    let mut out: Vec<Strand> = Vec::new();
    for (_, accts) in &o.record.probes {
        for a in accts {
            let excess = (a.v - a.w.max(0.0)).max(0.0);
            match out.iter_mut().find(|x| x.id == a.id) {
                Some(x) => {
                    if a.w > x.last_week + BACK {
                        x.total += x.last_excess;
                    }
                    (x.last_excess, x.last_week) = (excess, a.w);
                }
                None => out.push(Strand { id: a.id, total: 0.0, at_start: excess, last_excess: excess, last_week: a.w }),
            }
        }
    }
    out.iter_mut().for_each(|x| x.total += x.last_excess);
    marspot_sort::by_key(&mut out, |x| x.id);
    out
}

/// The lines `run --accounts` prints.
pub fn lines(o: &Outcome) -> String {
    let v = stranded(o);
    let pts = |x: f64| 100.0 * x;
    let mut s: String = v.iter().map(|x| format!("stranded acct=P{} pts={:.2} at_start={:.2} made={:.2}\n", x.id, pts(x.total), pts(x.at_start), pts(x.made()))).collect();
    let sum = |f: &dyn Fn(&Strand) -> f64| pts(v.iter().map(f).sum::<f64>());
    s.push_str(&format!("stranded total_pts={:.2} at_start={:.2} made={:.2}\n", sum(&|x| x.total), sum(&|x| x.at_start), sum(&|x| x.made())));
    for (t, accts) in o.record.probes.iter().filter(|p| p.0 % 3600 == 0) {
        let each: Vec<String> = accts.iter().map(|a| format!("P{}={:.1}/{:.1}", a.id, pts(a.w), pts(a.v))).collect();
        s.push_str(&format!("left t={t} {}\n", each.join(" ")));
    }
    s
}
