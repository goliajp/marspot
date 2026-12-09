//! `sched-sim demand <trace> [--world W] [--seeds N] [--holdout-days D]`:
//! the demand a run is handed, from the trace itself and from worlds
//! generated off its fit, both read through the trace reader as a run
//! reads them.  Per day: the fleet's points, its Fable and other-model
//! points, and the other-model points of Fable panes; per hour: the
//! fleet's points at the 10th, 50th and 90th percentiles.
//!
//! Without `--holdout-days` the fit and the check see the same span
//! (in-sample, said in the output); with it the fit sees all but the
//! trace's last `D` days and both sides are measured over those days.

use std::path::Path;

use marspot_agent::sched::sim::script::{Quota, Script};
use marspot_agent::sched::sim::{self, world};

/// A generated day total within this share of the trace's passes, the
/// tolerance of C2's free-run check.
const DAY_TOLERANCE: f64 = 0.25;
/// An hour quantile within this share passes, the generator's own check.
const HOUR_TOLERANCE: f64 = 0.15;
const DAY_S: i64 = 86_400;

/// Per-day and per-hour measures of one script, points.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Measures {
    /// `[total, fable, other, other on Fable panes]` per day.
    pub day: [f64; 4],
    pub hours: Vec<f64>,
}

/// The measures of `s` over the unix seconds [from, to): the span the
/// fit saw, so a trace's quiet hours before its first pane do not count.
pub fn measures(s: &Script, from: i64, to: i64) -> Measures {
    let (from, to) = (from - s.origin, to - s.origin);
    let n_hours = ((to - from) / 3600).max(1) as usize;
    let mut hours = vec![0.0; n_hours];
    let mut sum = [0.0; 4];
    for p in s.panes.iter().filter(|p| p.quota == Quota::Window) {
        for t in &p.turns {
            let mut a = t.at.max(from);
            while a < t.until.min(to) {
                let b = (a - (a - from).rem_euclid(3600) + 3600).min(t.until).min(to);
                let h = (b - a) as f64 / 3600.0;
                let (f, o) = (t.rate[0] * h * 100.0, t.rate[1] * h * 100.0);
                if let Some(x) = hours.get_mut(((a - from) / 3600) as usize) {
                    *x += f + o;
                }
                sum[0] += f + o;
                sum[1] += f;
                sum[2] += o;
                if p.fable_main {
                    sum[3] += o;
                }
                a = b;
            }
        }
    }
    let days = (to - from) as f64 / DAY_S as f64;
    Measures { day: sum.map(|x| x / days), hours }
}

fn quantile(v: &mut [f64], q: f64) -> f64 {
    marspot_sort::by(v, |a, b| a.total_cmp(b));
    v.get(((v.len().max(1) - 1) as f64 * q).round() as usize).copied().unwrap_or(0.0)
}

/// The table: trace against the generated seeds pooled, `PASS` or `FAIL`.
pub fn table(real: &Measures, made: &[Measures]) -> (bool, String) {
    let n = made.len().max(1) as f64;
    let mut s = String::from("measure\treplay\tgenerated\tdiff\tallowed\tresult\n");
    let mut pass = true;
    let mut row = |what: &str, r: f64, g: f64, tol: f64| {
        let diff = if r != 0.0 { (g - r) / r } else { 0.0 };
        let ok = (g - r).abs() <= tol * r.abs();
        pass &= ok;
        s.push_str(&format!("{what}\t{r:.2}\t{g:.2}\t{:+.1}%\t±{:.0}%\t{}\n", diff * 100.0, tol * 100.0, if ok { "pass" } else { "FAIL" }));
    };
    for (k, what) in ["day_pts", "day_fable_pts", "day_other_pts", "day_other_pts_fable_panes"].into_iter().enumerate() {
        row(what, real.day[k], made.iter().map(|m| m.day[k]).sum::<f64>() / n, DAY_TOLERANCE);
    }
    let mut want = real.hours.clone();
    let mut got: Vec<f64> = made.iter().flat_map(|m| m.hours.iter().copied()).collect();
    for q in [0.1, 0.5, 0.9] {
        let (r, g) = (quantile(&mut want, q), quantile(&mut got, q));
        row(&format!("hour_pts_p{:.0}", q * 100.0), r, g, HOUR_TOLERANCE);
    }
    s.push_str(if pass { "PASS\n" } else { "FAIL\n" });
    (pass, s)
}

/// The lines of `text` stamped before `cut`.
fn before(text: &str, cut: i64) -> String {
    text.lines().filter(|l| l.split('\t').next().and_then(|t| t.parse::<i64>().ok()).is_some_and(|t| t < cut)).flat_map(|l| [l, "\n"]).collect()
}

pub fn cmd(args: &[String]) -> Result<(bool, String), String> {
    let path = args.first().ok_or("usage: sched-sim demand <trace> [--world W] [--seeds N] [--holdout-days D]")?;
    let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1));
    let seeds: u64 = flag("--seeds").map_or(Ok(10), |v| v.parse().map_err(|_| format!("not a number: {v}")))?;
    let holdout: f64 = flag("--holdout-days").map_or(Ok(0.0), |v| v.parse().ok().filter(|d: &f64| *d > 0.0).ok_or(format!("not a number of days: {v}")))?;
    let name = flag("--world").map_or("base", String::as_str);
    let w = world::world(name).ok_or_else(|| format!("no world {name}"))?;
    let text = crate::genload::read_trace(Path::new(path)).map_err(|e| format!("{path}: {e}"))?;
    let all = sim::r#gen::fit(&text).ok_or_else(|| format!("{path}: no pane lines"))?;
    let (start, end) = (all.start, all.end);
    let (fit, from, sample) = if holdout > 0.0 {
        let cut = end - (holdout * DAY_S as f64) as i64;
        let fit = sim::r#gen::fit(&before(&text, cut)).ok_or_else(|| format!("{path}: no pane lines before the held-out {holdout} days"))?;
        (fit, cut, format!("out-of-sample: fit before the last {holdout} days, checked on them"))
    } else {
        (all, start, "in-sample: fit and checked on the same span".to_string())
    };
    let real = measures(&sim::trace::read(&text)?, from, end);
    let mut made = Vec::new();
    for seed in 0..seeds {
        let lines: String = sim::r#gen::generate_span(&fit, w, seed, from, end).into_iter().map(|l| l.1).collect();
        made.push(measures(&sim::trace::read(&lines)?, from, end));
    }
    let (pass, t) = table(&real, &made);
    let days = crate::days::line(&[Path::new(path)], &text, crate::days::Form::Trace, None, (from, end));
    Ok((pass, format!("world={name} seeds={seeds} span_days={:.2} {sample}\n{days}\n{t}", (end - from) as f64 / DAY_S as f64)))
}
