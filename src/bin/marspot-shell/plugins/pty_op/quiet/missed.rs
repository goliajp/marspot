//! What an `AwaitQuiet` that ran out saw, and which of its two ways
//! to finish came nearer.

use std::time::Duration;

use super::{STATUS_TICK_BYTES, TRICKLE_BYTES_PER_SEC};

/// What the two ways an `AwaitQuiet` can finish saw when it gave up.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::plugins) struct Missed {
    pub drawn: u64,
    pub floor: u64,
    pub quiet: Duration,
    pub still: Duration,
    /// Output over the last `still`, once the samples reach that far.
    pub grew: Option<u64>,
    /// `None`: the screen could not be read.
    pub boxed: Option<bool>,
    pub or_composer: bool,
}

impl Missed {
    fn allowance(&self) -> u64 {
        TRICKLE_BYTES_PER_SEC * self.still.as_millis() as u64 / 1000
    }

    /// How far each condition got, from 0 to 1, and the nearer one.
    fn nearest(&self) -> (&'static str, String) {
        let ratio = |a: f64, b: f64| if b <= 0.0 { 1.0 } else { (a / b).min(1.0) };
        let ticking = |g: u64| ratio(STATUS_TICK_BYTES as f64, g as f64);
        let quiet = if self.drawn < self.floor {
            0.5 * ratio(self.drawn as f64, self.floor as f64)
        } else {
            let silent = ratio(self.quiet.as_millis() as f64, self.still.as_millis() as f64);
            let tick = if self.floor > 0 { self.grew.map_or(0.0, ticking) } else { 0.0 };
            0.5 + 0.5 * silent.max(tick)
        };
        let quiet_why = if self.drawn < self.floor {
            format!("{}B short of the floor", self.floor - self.drawn)
        } else {
            let mut why = format!("{}ms short of still", self.still.saturating_sub(self.quiet).as_millis());
            if let Some(g) = self.grew.filter(|&g| self.floor > 0 && g > STATUS_TICK_BYTES) {
                why.push_str(&format!(", {}B over the status-line allowance", g - STATUS_TICK_BYTES));
            }
            why
        };
        if !self.or_composer {
            return ("quiet", quiet_why);
        }
        let allowance = self.allowance();
        let trickle = match self.grew {
            Some(g) if g <= allowance => 1.0,
            Some(g) => ratio(allowance as f64, g as f64),
            None => 0.0,
        };
        let boxed = self.boxed == Some(true);
        let composer = 0.5 * trickle + if boxed { 0.5 } else { 0.0 };
        if composer <= quiet {
            return ("quiet", quiet_why);
        }
        let mut why = Vec::new();
        match self.grew {
            Some(g) if g > allowance => why.push(format!("{}B over the trickle allowance", g - allowance)),
            None => why.push("no full window sampled".to_string()),
            _ => {}
        }
        match self.boxed {
            Some(true) => {}
            Some(false) => why.push("no input box on screen".to_string()),
            None => why.push("screen not readable".to_string()),
        }
        ("composer", why.join(", "))
    }
}

impl std::fmt::Display for Missed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let grew = self.grew.map_or("?".to_string(), |g| format!("{g}B"));
        let boxed = match self.boxed {
            Some(true) => "yes",
            Some(false) => "no",
            None => "unread",
        };
        let (nearest, why) = self.nearest();
        write!(
            f,
            "drew={}B floor={}B quiet={}ms/{}ms grew={grew}/{}B (still at {}B) over the last {}ms \
             input_box={boxed} or_composer={} closest={nearest} ({why})",
            self.drawn,
            self.floor,
            self.quiet.as_millis(),
            self.still.as_millis(),
            self.allowance(),
            STATUS_TICK_BYTES,
            self.still.as_millis(),
            self.or_composer,
        )
    }
}
