//! Pane lifetimes, counting the panes still open when the trace ends.
//!
//! A pane open at the end only says its life is longer than what was
//! seen of it.  Leaving such panes out keeps only the short lives, and
//! giving them no end keeps their panes open for the whole run, so load
//! piles up week after week.  The survival curve is the product-limit
//! (Kaplan–Meier) estimate over every pane, ended or not; past the
//! longest time seen, where the curve says nothing, a life ends at the
//! constant rate the trace shows overall (ended lives over all the time
//! panes were seen open), which keeps the mean finite.  A pane open
//! when the trace starts counts from that moment: its age before it is
//! not known.

use super::rng::Stream;
use crate::detmath;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lives {
    /// At each time a life ended, seconds, the share still alive after it.
    steps: Vec<(f64, f64)>,
    /// Lives seen, and of them ended.
    seen: usize,
    ended: usize,
    /// The longest time seen, and the rate a life ends past it, an
    /// hour.
    last: f64,
    hazard: f64,
}

impl Lives {
    /// From each pane's time seen, seconds, and whether it ended.  With
    /// no life ended at all the rate past the longest time is as if one
    /// had ended at the end of everything seen.
    pub fn fit(obs: &[(f64, bool)]) -> Lives {
        let mut v: Vec<(f64, bool)> = obs.iter().copied().filter(|o| o.0.is_finite() && o.0 >= 0.0).collect();
        // at one time, the ended lives leave before the open ones
        marspot_sort::by(&mut v, |a, b| a.0.total_cmp(&b.0).then(b.1.cmp(&a.1)));
        let (mut steps, mut alive, mut at_risk) = (Vec::new(), 1.0, v.len());
        let mut i = 0;
        while i < v.len() {
            let t = v[i].0;
            let n = v[i..].iter().take_while(|o| o.0 == t).count();
            let d = v[i..i + n].iter().filter(|o| o.1).count();
            if d > 0 {
                alive *= 1.0 - d as f64 / at_risk as f64;
                steps.push((t, alive));
            }
            at_risk -= n;
            i += n;
        }
        let ended = v.iter().filter(|o| o.1).count();
        let exposure_h: f64 = v.iter().map(|o| o.0).sum::<f64>() / 3600.0;
        let hazard = if exposure_h > 0.0 { ended.max(1) as f64 / exposure_h } else { 0.0 };
        Lives { steps, seen: v.len(), ended, last: v.last().map_or(0.0, |o| o.0), hazard }
    }

    pub fn seen(&self) -> usize {
        self.seen
    }

    pub fn ended(&self) -> usize {
        self.ended
    }

    pub fn steps(&self) -> &[(f64, f64)] {
        &self.steps
    }

    pub fn is_empty(&self) -> bool {
        self.seen == 0
    }

    /// The share alive at `t` seconds.
    fn alive(&self, t: f64) -> f64 {
        let at = self.steps.iter().take_while(|s| s.0 <= t).last().map_or(1.0, |s| s.1);
        if t <= self.last { at } else { at * detmath::exp(-self.hazard * (t - self.last) / 3600.0) }
    }

    /// The life whose share alive is `v`: the first ended life where the
    /// curve is at or below it, else past the longest time seen.
    fn at(&self, v: f64) -> f64 {
        if let Some(s) = self.steps.iter().find(|s| s.1 <= v) {
            return s.0;
        }
        let tail = self.steps.last().map_or(1.0, |s| s.1);
        if self.hazard <= 0.0 {
            return self.last;
        }
        self.last + detmath::ln(tail / v) / self.hazard * 3600.0
    }

    /// One life, seconds; `None` when no pane was seen.
    pub fn draw(&self, s: &mut Stream) -> Option<f64> {
        (!self.is_empty()).then(|| self.at(1.0 - s.uniform()))
    }

    /// One life known to be longer than `a`, seconds.
    pub fn draw_beyond(&self, a: f64, s: &mut Stream) -> Option<f64> {
        (!self.is_empty()).then(|| self.at((1.0 - s.uniform()) * self.alive(a)).max(a))
    }

    /// The median life, seconds.
    pub fn median(&self) -> Option<f64> {
        (!self.is_empty()).then(|| self.at(0.5))
    }
}
