//! The accounts' quota as the simulator keeps it, in weeks (`0.01` is
//! a point).
//!
//! A windowed account has its week `w` and its Fable window `v` (the
//! window's share left times κ): other models take only from `w`, Fable
//! takes the same amount from both, so Fable alone ends at the week half
//! spent and the window spent.  A renewal sets `w = 1`, `v = κ`; what
//! was left lapses.  A full reset does the same; a window reset fills
//! the window and gives back `θ` of the week used.
//!
//! A credited account has its week and credit lots: once the week is spent
//! use is paid from the lots, a week at `χ` credits a point, earliest
//! expiry first; a lot lapses at its expiry.  A full reset fills the week
//! and moves the renewal to a week after the claim.

use crate::quota::{KAPPA_FABLE, Quant};

pub const KAPPA: f64 = KAPPA_FABLE;
/// Credits a point, observed once.
pub const CHI: f64 = 209.0;
/// Of the week used, what a window reset gives back.
pub const THETA: f64 = 0.5;
const EPS: f64 = 1e-12;

#[derive(Clone, Debug, PartialEq)]
pub struct Windowed {
    pub id: u8,
    pub w: f64,
    pub v: f64,
    /// The next renewal, simulated seconds.
    pub renew: i64,
    /// Lost for good: it serves nothing and renews to nothing.
    pub lost: bool,
}

/// What a renewal or a reset left behind: week, Fable window usable,
/// and the window the spent week left stranded (window past the week).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Left {
    pub w: f64,
    pub v: f64,
    pub stranded: f64,
}

impl Windowed {
    /// What the Fable model can still use.
    pub fn phi(&self) -> f64 {
        self.v.min(self.w).max(0.0)
    }

    /// Take `fable` and `plain` weeks; Fable takes no more than the
    /// window has, and nothing goes below zero.
    pub fn take(&mut self, fable: f64, plain: f64) {
        let fable = fable.min(self.phi());
        self.w = (self.w - fable - plain).max(0.0);
        self.v = (self.v - fable).max(0.0);
    }

    /// Seconds until the week or the window runs out at these speeds
    /// (weeks an hour), whichever first; `None` if neither does.
    pub fn runs_out_in(&self, fable: f64, plain: f64) -> Option<f64> {
        let w = (fable + plain > EPS && self.w > EPS).then(|| self.w / (fable + plain) * 3600.0);
        let v = (fable > EPS && self.phi() > EPS).then(|| self.phi() / fable * 3600.0);
        match (w, v) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    pub fn renew(&mut self) -> Left {
        let left = Left { w: self.w, v: self.phi(), stranded: (self.v - self.w.max(0.0)).max(0.0) };
        (self.w, self.v) = if self.lost { (0.0, 0.0) } else { (1.0, KAPPA) };
        left
    }

    pub fn reset_full(&mut self) {
        if !self.lost {
            (self.w, self.v) = (1.0, KAPPA);
        }
    }

    /// It stops serving for good.
    pub fn lose(&mut self) {
        (self.lost, self.w, self.v) = (true, 0.0, 0.0);
    }

    /// It starts serving: an account logged in anew, its week and
    /// window full.
    pub fn join(&mut self) {
        (self.lost, self.w, self.v) = (false, 1.0, KAPPA);
    }

    pub fn reset_fable(&mut self, theta: f64) {
        if self.lost {
            return;
        }
        self.v = KAPPA;
        self.w += theta * (1.0 - self.w);
    }

    /// The account as the shell's feed gives it at `now`, with `err` on
    /// the shares of the week and the window used: the shares used in
    /// whole points, the window left as `κ` times its share left and not
    /// capped by the week, open while the week has any left.  A week or
    /// window with nothing left reads all used.
    pub fn read(&self, now: i64, err: [f64; 2]) -> Quant {
        let used = |left: f64, of: f64, e: f64| if left <= EPS { 1.0 } else { ((1.0 - left / of + e).clamp(0.0, 1.0) * 100.0).round() / 100.0 };
        let r = 1.0 - used(self.w, 1.0, err[0]);
        let f = KAPPA * (1.0 - used(self.v, KAPPA, err[1]));
        let t = (self.renew - now) as f64 / 3600.0;
        Quant { id: self.id, r, f, t, tf: t, open: r > 0.0, stale: false, window_unread: false, five: None }
    }

    /// The same reading as the planner is given it: not in whole points,
    /// `err` in weeks, the window capped by the week, always open.  The
    /// planner's passes between events are known to match its two-second
    /// passes only on this form: on whole points its `due` misses a
    /// moment the plan's order changes.
    pub fn read_exact(&self, now: i64, err: [f64; 2]) -> Quant {
        let read = |x: f64, e: f64, top: f64| if x <= EPS { 0.0 } else { (x + e).clamp(0.0, top) };
        let r = read(self.w, err[0], 1.0);
        let t = (self.renew - now) as f64 / 3600.0;
        Quant { id: self.id, r, f: read(self.v.min(self.w), err[1], r), t, tf: t, open: true, stale: false, window_unread: false, five: None }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Credited {
    pub id: u8,
    pub w: f64,
    pub renew: i64,
    /// Credit lots: credits, expiry; earliest expiry first.
    pub lots: Vec<(f64, i64)>,
    pub chi: f64,
}

impl Credited {
    /// Take `x` weeks at `now`: from the week, then from the lots.
    /// Returns the credits paid and the weeks left unserved.
    pub fn take(&mut self, x: f64, now: i64) -> (f64, f64) {
        let week = x.min(self.w.max(0.0));
        self.w -= week;
        let mut need = (x - week) * 100.0 * self.chi;
        let mut paid = 0.0;
        marspot_sort::by_key(&mut self.lots, |l| l.1);
        for lot in self.lots.iter_mut().filter(|l| l.1 > now) {
            let c = need.min(lot.0);
            lot.0 -= c;
            need -= c;
            paid += c;
        }
        self.lots.retain(|l| l.0 > EPS);
        (paid, need / 100.0 / self.chi)
    }

    /// Lots expired by `now` lapse: the credits lost.
    pub fn expire(&mut self, now: i64) -> f64 {
        let lost = self.lots.iter().filter(|l| l.1 <= now).map(|l| l.0).sum();
        self.lots.retain(|l| l.1 > now);
        lost
    }

    pub fn renew(&mut self, week_s: i64) -> f64 {
        let left = self.w;
        self.w = 1.0;
        self.renew += week_s;
        left
    }

    /// A full reset claimed at `now`.
    pub fn reset_full(&mut self, now: i64, week_s: i64) {
        self.w = 1.0;
        self.renew = now + week_s;
    }

    pub fn credits(&self) -> f64 {
        self.lots.iter().map(|l| l.0).sum()
    }
}
