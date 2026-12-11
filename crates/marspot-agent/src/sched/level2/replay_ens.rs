//! The replay's readings over an ensemble of window delays: the shell
//! opens a window a few seconds after it, and a few seconds can move a
//! switch to the next cut of the grid, so one trajectory is one draw.
//! Each seed opens every switch's windows a fixed `0..=SPAN_S` seconds
//! late; a bar against a fixed limit passes when its mean over the
//! seeds is within the limit.  The limits come from today's rule, which
//! the delay does not touch.

use super::super::Limits;
use super::super::loop_streams::mean_se;
use super::super::standing_delay::Delay;
use super::cut_tests::{CUTS, cut, reading};
use super::fx::{Fx, fixture, refused_today};
use super::tests::sum;
use super::{Mode, Out, run_cuts};

pub(super) const SEEDS: u64 = 16;
pub(super) const SPAN_S: i64 = 10;

/// The tiers read: each profile, and full with strict protection's
/// waits made.
pub(super) const TIERS: [(&str, Limits, bool); 4] = [("steady", Limits::STEADY, false), ("balanced", Limits::BALANCED, false), ("full", Limits::FULL, false), ("full-hold", Limits::FULL, true)];

/// One run's readings at one cut.
#[derive(Clone, Copy, Debug)]
pub(super) struct Row {
    pub refusals: f64,
    pub certain: f64,
    pub reserve: f64,
    pub proposed_day: f64,
    pub counted_day: f64,
    pub all_day: f64,
    pub within_hour: f64,
    /// 488's first planned switch onto P1: hours from the start, exempt.
    pub p1_488: Option<(f64, bool)>,
}

impl Row {
    fn of(fx: &Fx, o: &Out) -> Row {
        let (r, s) = (reading(fx, o), sum(fx, o));
        let p1_488 = o.planned.iter().find(|x| x.1 == 488 && x.3 == 1).map(|x| ((x.0 - fx.t0) as f64 / 3600.0, x.5));
        Row {
            refusals: s.refusals as f64,
            certain: r.certain(),
            reserve: r.reserve,
            proposed_day: s.proposed_day.0 as f64,
            counted_day: s.late_per_day.1,
            all_day: s.late_per_day.2,
            within_hour: s.within_hour as f64,
            p1_488,
        }
    }

    /// 0 when 488 reaches P1 by an exempt switch before +63 h, else 1.
    fn late_488(&self) -> f64 {
        if self.p1_488.is_some_and(|(at, exempt)| exempt && at < 63.0) { 0.0 } else { 1.0 }
    }

    pub(super) fn line(&self, tier: &str, seed: &str, back_h: i64) -> String {
        let p1 = self.p1_488.map_or("none".to_string(), |(at, ex)| format!("{at:.3}/{}", u8::from(ex)));
        format!(
            "ENSROW tier={tier} seed={seed} cut=-{back_h}h refusals={} certain={:.3} reserve={:.3} proposed_day={} counted_day={:.3} all_day={:.3} within_hour={} p1_488={p1}",
            self.refusals, self.certain, self.reserve, self.proposed_day, self.counted_day, self.all_day, self.within_hour
        )
    }
}

/// Today's rule, the undelayed planner and each seed's, rows by `CUTS`.
pub(super) struct Ens {
    pub tier: &'static str,
    /// What the bars print before each line.
    pub tag: &'static str,
    pub refused_today: f64,
    pub today: Vec<Row>,
    pub single: Option<Vec<Row>>,
    pub seeds: Vec<Vec<Row>>,
}

/// One replay a thread: today's rule, seeds `1..=seeds`, and with
/// `single` the planner with no delay.
pub(super) fn ensemble(tier: &'static str, lim: Limits, hold: bool, seeds: u64, single: bool) -> Ens {
    let fx = fixture();
    let rows = |outs: Vec<Out>| -> Vec<Row> { CUTS.iter().zip(&outs).map(|(h, o)| Row::of(&cut(&fx, *h), o)).collect() };
    let (today, single, seeds) = std::thread::scope(|s| {
        let fx = &fx;
        let planner = move |delay: Option<Delay>| move || run_cuts(fx, Mode::Planner(lim), hold, delay, &CUTS);
        let today = s.spawn(move || run_cuts(fx, Mode::Actual, false, None, &CUTS));
        let single = single.then(|| s.spawn(planner(None)));
        let seeds: Vec<_> = (1..=seeds).map(|k| s.spawn(planner(Some(Delay { seed: k, span_s: SPAN_S })))).collect();
        (today.join().expect("today's replay"), single.map(|t| t.join().expect("the undelayed replay")), seeds.into_iter().map(|t| t.join().expect("a seed's replay")).collect::<Vec<_>>())
    });
    Ens { tier, tag: "ENSBAR", refused_today: refused_today(&fx) as f64, today: rows(today), single: single.map(rows), seeds: seeds.into_iter().map(rows).collect() }
}

impl Ens {
    /// The first `k` seeds, their bars printed after `tag`.
    pub(super) fn first(&self, k: usize, tag: &'static str) -> Ens {
        Ens { tier: self.tier, tag, refused_today: self.refused_today, today: self.today.clone(), single: self.single.clone(), seeds: self.seeds[..k].to_vec() }
    }

    /// Every row, as `ENSROW` lines: today's, the undelayed planner's, each seed's.
    pub(super) fn lines(&self) -> Vec<String> {
        let mut v = Vec::new();
        let mut put = |seed: &str, rows: &[Row]| v.extend(CUTS.iter().zip(rows).map(|(h, r)| r.line(self.tier, seed, *h)));
        put("today", &self.today);
        if let Some(s) = &self.single {
            put("single", s);
        }
        for (k, s) in self.seeds.iter().enumerate() {
            put(&(k + 1).to_string(), s);
        }
        v
    }
}

/// Min, median, max, mean and standard error of the mean.
pub(super) fn stat(v: &[f64]) -> (f64, f64, f64, f64, f64) {
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    let n = s.len();
    let med = if n % 2 == 1 { s[n / 2] } else { 0.5 * (s[n / 2 - 1] + s[n / 2]) };
    let (mean, se) = mean_se(v);
    (s[0], med, s[n - 1], mean, se)
}

/// One bar at one cut over the seeds' `values`, printed; it passes when
/// their mean is within `limit`.  The failure, if it fails.
pub(super) fn over(tag: &str, id: &str, back_h: i64, values: &[f64], limit: f64) -> Option<String> {
    let (min, med, max, mean, se) = stat(values);
    let pass = mean <= limit + 1e-9;
    println!(
        "{tag} {id} cut=-{back_h}h limit={limit:.3} n={} min={min:.3} med={med:.3} max={max:.3} mean={mean:.3} se={se:.3} margin={:.3} {}",
        values.len(),
        limit - mean,
        if pass { "PASS" } else { "FAIL" }
    );
    (!pass).then(|| format!("{id} at -{back_h}h: mean {mean:.3} against {limit:.3}"))
}

#[path = "replay_ens_bars.rs"]
mod bars;
pub(super) use bars::bars;
