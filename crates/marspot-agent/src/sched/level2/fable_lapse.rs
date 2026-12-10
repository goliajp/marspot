//! What one Fable renewal lapses, as the closed loop counts it.  The
//! replay still counts the whole window left, uncapped by the week.
//!
//! Fable use draws on the Fable window and on the week at once, and the
//! Fable renewal refills only the window.  So the most Fable work the
//! account could still have served before the renewal is the window left
//! capped by the week left (`Quant::phi`): window beyond the week was
//! stopped by the week cap however much Fable work waited, and counting
//! it would make plain use that spends the week grow the lapse.

use crate::quota::Quant;

/// The Fable an account lapses when its Fable window renews with `q` left.
pub(super) fn fable_lapse(q: &Quant) -> f64 {
    q.phi()
}

#[cfg(test)]
mod tests {
    use super::fable_lapse;
    use crate::quota::{KAPPA_FABLE, Quant};

    fn acc(r: f64, f: f64) -> Quant {
        Quant { id: 1, r, f, t: 10.0, tf: 10.0, open: true, stale: false, five: None }
    }

    /// One account starts the cycle with a full week and window.  Plain
    /// use spends the week only; Fable use spends both.  The lapse is the
    /// most a flood of Fable work could still take before the renewal.
    #[test]
    fn plain_use_that_spends_the_week_shrinks_the_fable_lapse() {
        let near = |a: f64, b: f64| (a - b).abs() < 1e-12;
        // nothing used: the whole window could still be served
        assert!(near(fable_lapse(&acc(1.0, KAPPA_FABLE)), KAPPA_FABLE));
        // plain use left more week than window: still the whole window
        assert!(near(fable_lapse(&acc(0.6, KAPPA_FABLE)), KAPPA_FABLE));
        // plain use took the week below the window: only the week left can
        // still serve Fable, the rest of the window is stopped by the cap
        let q = acc(0.2, KAPPA_FABLE);
        assert!(near(fable_lapse(&q), 0.2));
        // a flood of Fable work serves exactly that before the week runs out
        let served = q.f.min(q.r);
        let after = acc(q.r - served, q.f - served);
        assert!(near(served, fable_lapse(&q)) && near(fable_lapse(&after), 0.0));
        // the week spent: nothing Fable could use lapses
        assert!(near(fable_lapse(&acc(0.0, KAPPA_FABLE)), 0.0));
        // a window overdrawn reads as nothing left, not a negative lapse
        assert!(near(fable_lapse(&acc(0.5, -0.01)), 0.0));
    }
}
