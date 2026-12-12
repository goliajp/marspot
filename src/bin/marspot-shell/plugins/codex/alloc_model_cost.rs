//! What a codex reply costs in weeks of its account, per model, measured
//! from the account's own readings.
//!
//! Every reading gives the week used in whole percent and the tokens of
//! the reply it came with.  Per account, a span runs from one reading to
//! the first one at least `SPAN_POINTS` higher; it records how many
//! points the week rose and what each model's replies in it cost at the
//! reference token weights (`CxTokens::dollars`).  Each closed span is a
//! line of `model_cost.tsv`, the newest `KEPT` kept.  Panes on one
//! account run side by side and often on different models, so a span
//! rarely belongs to one model: the points per reference dollar of each
//! model are the least-squares fit of `points = sum of coef × dollars`
//! over the kept spans.
//!
//! A model's fit is used once it made at least half the cost of
//! `SPANS_NEEDED` spans.  The week reads in whole percent, so one span of
//! five points is off by up to a point (20%); eight spans where the
//! model led give forty points or more, the error of their sum a few
//! percent, and they come from several sessions and hours rather than
//! one burst.  Until then, or when its fit is not a positive number, a
//! model costs `DEFAULT_POINTS_PER_DOLLAR`, what the model it replaces
//! was measured to cost (the dearest measured), so a new model is never
//! taken to last longer than the old one before its own readings say so.
//!
//! A span ends without a line when the week is used up (the rest is paid
//! in credits), renews, or reads lower than the span's high by more than
//! `DROP_POINTS` (a claimed reset).  Use of the account the readings do
//! not show (a codex outside marspot) only adds points, which makes a
//! model look dearer, never cheaper.

use marspot_term::id_hash::IdMap;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use super::alloc::{CodexAlloc, Log};
use super::alloc_per_point::write_atomic;
use super::alloc_rollout::CxTokens;
use super::alloc_wallet::Seen;

/// Points of a week per reference dollar before a model is measured.
/// The highest measured: gpt-6.2-astra over 94 spans (475 points) of its
/// own between 2026-11-15 and 12-12 read 1479 reference dollars a week;
/// taken as 1450 so the default is no cheaper than that model.
pub(super) const DEFAULT_POINTS_PER_DOLLAR: f64 = 100.0 / 1450.0;

const SPAN_POINTS: f64 = 5.0;
const DROP_POINTS: f64 = 2.0;
const SPANS_NEEDED: usize = 8;
const KEPT: usize = 256;
/// The share of a span's cost a model must make for the span to count
/// towards its `SPANS_NEEDED`.
const LEADS: f64 = 0.5;
const SAME_RENEWAL_S: i64 = 3600;
const FULL: f64 = 1.0 - 1e-9;

/// One account's span being read.
#[derive(Clone, Debug, PartialEq)]
struct Open {
    renews: i64,
    /// Week used, in points: where the span began and its highest reading.
    start: f64,
    high: f64,
    cost: Vec<(String, f64)>,
}

/// One closed span.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Span {
    pub points: f64,
    pub cost: Vec<(String, f64)>,
}

/// One model's measured cost.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Fit {
    pub model: String,
    /// Spans the model made at least half the cost of.
    pub led: usize,
    /// The least-squares points per reference dollar; `None` when the
    /// spans do not determine it.
    pub fitted: Option<f64>,
}

impl Fit {
    pub(super) fn measured(&self) -> Option<f64> {
        self.fitted.filter(|c| self.led >= SPANS_NEEDED && c.is_finite() && *c > 0.0)
    }
}

pub(super) struct ModelCost {
    path: PathBuf,
    open: IdMap<u8, Open>,
    spans: Vec<Span>,
    fits: Vec<Fit>,
}

impl ModelCost {
    /// `dir` holds `model_cost.tsv`.
    pub(super) fn new(dir: &Path) -> ModelCost {
        let path = dir.join("model_cost.tsv");
        let spans: Vec<Span> = fs::read_to_string(&path).unwrap_or_default().lines().filter_map(parse_span).collect();
        let fits = fit(&spans);
        ModelCost { path, open: IdMap::default(), spans, fits }
    }

    /// Account `profile`'s open span is dropped: its login changed.
    pub(super) fn forget(&mut self, profile: u8) {
        self.open.remove(&profile);
    }

    /// Points of a week one reference dollar of `model` uses.
    pub(super) fn points_per_dollar(&self, model: Option<&str>) -> f64 {
        model.and_then(|m| self.fits.iter().find(|f| f.model == m)).and_then(Fit::measured).unwrap_or(DEFAULT_POINTS_PER_DOLLAR)
    }

    /// What `t` on `model` costs in weeks of an account.
    pub(super) fn weeks(&self, model: Option<&str>, t: &CxTokens) -> f64 {
        t.dollars() * self.points_per_dollar(model) / 100.0
    }

    #[cfg(test)]
    pub(super) fn fits(&self) -> &[Fit] {
        &self.fits
    }

    /// Count reading `s` of a pane on `model`, taken in time order per
    /// account; the log line of a span it closes.
    pub(super) fn take(&mut self, s: &Seen, model: Option<&str>) -> std::io::Result<Option<String>> {
        let Some((used, renews)) = s.week else { return Ok(None) };
        if used >= FULL {
            self.open.remove(&s.profile);
            return Ok(None);
        }
        // the week reads in whole percent; unrounded, 0.07 reads 7.000000000000001
        let points = (used * 100.0).round();
        let restart = self.open.get(&s.profile).is_none_or(|o| (o.renews - renews).abs() > SAME_RENEWAL_S || points < o.high - DROP_POINTS);
        if restart {
            // the reply this reading came with was before the span began
            self.open.insert(s.profile, Open { renews, start: points, high: points, cost: Vec::new() });
            return Ok(None);
        }
        let Some(o) = self.open.get_mut(&s.profile) else { return Ok(None) };
        if let Some(t) = &s.tokens {
            let m = model.map_or_else(|| "-".to_string(), |m| m.replace(['\t', ' ', ',', '=', ';'], "_"));
            match o.cost.iter_mut().find(|(k, _)| *k == m) {
                Some((_, c)) => *c += t.dollars(),
                None => o.cost.push((m, t.dollars())),
            }
        }
        o.high = o.high.max(points);
        if o.high - o.start < SPAN_POINTS {
            return Ok(None);
        }
        let span = Span { points: o.high - o.start, cost: std::mem::take(&mut o.cost) };
        o.start = o.high;
        if span.cost.iter().all(|(_, c)| *c <= 0.0) {
            return Ok(None);
        }
        let line = span_line(s.at, s.profile, &span);
        self.spans.push(span);
        if self.spans.len() > KEPT {
            self.spans.drain(..self.spans.len() - KEPT);
        }
        self.save(&line)?;
        self.fits = fit(&self.spans);
        let fits: Vec<String> = self.fits.iter().map(|f| format!("{}={}/{}", f.model, f.fitted.map_or_else(|| "-".to_string(), |c| format!("{c:.5}")), f.led)).collect();
        Ok(Some(format!("P{} {} fits={}", s.profile, line.trim_end(), fits.join(","))))
    }

    fn save(&self, line: &str) -> std::io::Result<()> {
        let text = fs::read_to_string(&self.path).unwrap_or_default();
        if text.lines().count() >= KEPT {
            let kept: Vec<&str> = text.lines().collect();
            let mut body: String = kept[kept.len() + 1 - KEPT..].iter().map(|l| format!("{l}\n")).collect();
            body.push_str(line);
            return write_atomic(&self.path, &body);
        }
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::OpenOptions::new().create(true).append(true).open(&self.path)?.write_all(line.as_bytes())
    }
}

impl CodexAlloc {
    /// Count one reading into its account's week (credits per point) and
    /// its span (points per dollar of each model).
    pub(super) fn measure(&mut self, s: &Seen, model: Option<&str>, spent: f64, now: i64, log: &mut Log) {
        if let Some(done) = self.wallets.periods.take(s, model, spent) {
            match self.wallets.periods.record(s.profile, &done, now) {
                Ok(Some(line)) => log.push(("codex.wallet.per_point", line)),
                Ok(None) => {}
                Err(e) => log.push(("codex.wallet.per_point_failed", e.to_string())),
            }
        }
        match self.wallets.cost.take(s, model) {
            Ok(Some(line)) => log.push(("codex.cost.span", line)),
            Ok(None) => {}
            Err(e) => log.push(("codex.cost.span_failed", e.to_string())),
        }
    }
}

fn span_line(at: i64, profile: u8, s: &Span) -> String {
    let cost: Vec<String> = s.cost.iter().map(|(m, d)| format!("{m}={d:.6}")).collect();
    format!("{at}\t{profile}\t{:.2}\t{}\n", s.points, cost.join(","))
}

fn parse_span(line: &str) -> Option<Span> {
    let f: Vec<&str> = line.split('\t').collect();
    if f.len() != 4 {
        return None;
    }
    let cost = f[3].split(',').map(|kv| kv.split_once('=').and_then(|(m, d)| Some((m.to_string(), d.parse().ok()?)))).collect::<Option<Vec<_>>>()?;
    Some(Span { points: f[2].parse().ok()?, cost })
}

/// Each model's points per reference dollar: the least-squares solution
/// of `points = sum over models of coef × dollars` over `spans`.  A model
/// the spans do not determine (it only ran beside another one in the same
/// proportion) gets `None`; the others keep their fit.
pub(super) fn fit(spans: &[Span]) -> Vec<Fit> {
    let mut models: Vec<String> = Vec::new();
    for s in spans {
        for (m, d) in &s.cost {
            if *d > 0.0 && !models.contains(m) {
                models.push(m.clone());
            }
        }
    }
    marspot_sort::by(&mut models, |a, b| a.cmp(b));
    let n = models.len();
    let col = |s: &Span, i: usize| s.cost.iter().find(|(m, _)| *m == models[i]).map_or(0.0, |(_, d)| d.max(0.0));
    // the normal equations, augmented with the right-hand side
    let mut a: Vec<Vec<f64>> = (0..n)
        .map(|i| {
            let mut row: Vec<f64> = (0..n).map(|j| spans.iter().map(|s| col(s, i) * col(s, j)).sum()).collect();
            row.push(spans.iter().map(|s| col(s, i) * s.points).sum());
            row
        })
        .collect();
    // entries are dollars squared, so the zero test scales with them
    let tol = 1e-9 * (0..n).map(|i| a[i][i]).fold(0.0, f64::max);
    let mut pivot: Vec<Option<usize>> = vec![None; n];
    let mut r = 0;
    for c in 0..n {
        let Some(p) = (r..n).max_by(|x, y| a[*x][c].abs().total_cmp(&a[*y][c].abs())) else { break };
        if a[p][c].abs() <= tol {
            continue;
        }
        a.swap(r, p);
        for q in 0..n {
            if q != r {
                let f = a[q][c] / a[r][c];
                for k in c..=n {
                    a[q][k] -= f * a[r][k];
                }
            }
        }
        pivot[c] = Some(r);
        r += 1;
    }
    // a column without a pivot is free; a pivot row that still leans on one
    // does not determine its model either
    let free: Vec<usize> = (0..n).filter(|c| pivot[*c].is_none()).collect();
    (0..n)
        .map(|i| {
            let led = spans
                .iter()
                .filter(|s| {
                    let total: f64 = s.cost.iter().map(|(_, d)| d.max(0.0)).sum();
                    total > 0.0 && col(s, i) >= LEADS * total
                })
                .count();
            let fitted = pivot[i].filter(|r| free.iter().all(|j| a[*r][*j].abs() <= tol)).map(|r| a[r][n] / a[r][i]);
            Fit { model: models[i].clone(), led, fitted }
        })
        .collect()
}

#[cfg(test)]
#[path = "alloc_model_cost_tests.rs"]
mod tests;
