//! What a Claude reply's tokens cost, in dollars and in weeks of an
//! account.
//!
//! The dollar prices are the devops control plane's Claude pricing
//! table (Anthropic's published prices, as the control plane had them
//! on 2026-11-24), matched the same way: the first name fragment the
//! model contains, Opus when none does.  Dollars become weeks at what
//! the accounts' own readings say a point costs: a regression of the
//! week's daily rise on the day's Fable and non-Fable dollars gives
//! 11.2 dollars a point for Fable and 30.5 for the other models.

use crate::types::Tokens;

const DOLLARS_PER_POINT_RESTRICTED: f64 = 11.2;
const DOLLARS_PER_POINT_PLAIN: f64 = 30.5;

/// Dollars per million tokens: input, cache write (5 minutes), cache
/// write (1 hour), cache read, output.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Price(f64, f64, f64, f64, f64);

const OPUS: Price = Price(4.0, 5.0, 8.0, 0.2, 20.0);

/// In the control plane's order; the first fragment the model contains wins.
const RULES: [(&str, Price); 26] = [
    ("mythos-5-1", Price(10.0, 12.5, 20.0, 0.25, 50.0)),
    ("mythos-5-2", Price(8.0, 10.0, 16.0, 0.2, 40.0)),
    ("sonnet-4-5", Price(3.0, 3.75, 6.0, 0.3, 15.0)),
    ("sonnet-4-6", Price(3.0, 3.75, 6.0, 0.3, 15.0)),
    ("sonnet-5-5", Price(2.0, 2.5, 4.0, 0.1, 10.0)),
    ("fable-5-1", Price(10.0, 12.5, 20.0, 0.25, 50.0)),
    ("fable-5-2", Price(8.0, 10.0, 16.0, 0.2, 40.0)),
    ("haiku-4-5", Price(1.0, 1.25, 2.0, 0.1, 5.0)),
    ("haiku-5-5", Price(0.5, 0.625, 1.0, 0.05, 2.5)),
    ("mythos-5", Price(10.0, 12.5, 20.0, 1.0, 50.0)),
    ("opus-4-1", Price(15.0, 18.75, 30.0, 1.5, 75.0)),
    ("opus-4-5", Price(5.0, 6.25, 10.0, 0.5, 25.0)),
    ("opus-4-6", Price(5.0, 6.25, 10.0, 0.5, 25.0)),
    ("opus-4-7", Price(5.0, 6.25, 10.0, 0.5, 25.0)),
    ("opus-4-8", Price(5.0, 6.25, 10.0, 0.5, 25.0)),
    ("opus-5-5", OPUS),
    ("sonnet-4", Price(3.0, 3.75, 6.0, 0.3, 15.0)),
    ("sonnet-5", Price(2.0, 2.5, 4.0, 0.2, 10.0)),
    ("fable-5", Price(10.0, 12.5, 20.0, 1.0, 50.0)),
    ("opus-4", Price(15.0, 18.75, 30.0, 1.5, 75.0)),
    ("opus-5", Price(5.0, 6.25, 10.0, 0.5, 25.0)),
    ("fable", Price(8.0, 10.0, 16.0, 0.2, 40.0)),
    ("mythos", Price(8.0, 10.0, 16.0, 0.2, 40.0)),
    ("opus", OPUS),
    ("sonnet", Price(2.0, 2.5, 4.0, 0.1, 10.0)),
    ("haiku", Price(0.1, 0.125, 0.2, 0.01, 0.5)),
];

/// The models with a window of their own (Fable and Mythos).
pub fn restricted(model: &str) -> bool {
    let m = model.to_ascii_lowercase();
    m.contains("fable") || m.contains("mythos")
}

/// Dollars `t` costs on `model`.
pub fn dollars(model: &str, t: &Tokens) -> f64 {
    let m = model.to_ascii_lowercase();
    let p = RULES.iter().find(|(k, _)| m.contains(k)).map_or(OPUS, |(_, p)| *p);
    let f = [t.input, t.cache_5m, t.cache_1h, t.cache_read, t.output].map(|x| x as f64);
    (f[0] * p.0 + f[1] * p.1 + f[2] * p.2 + f[3] * p.3 + f[4] * p.4) / 1e6
}

/// Weeks of an account `t` uses on `model`: a hundred points a week.
pub fn weeks(model: &str, t: &Tokens) -> f64 {
    let per_point = if restricted(model) { DOLLARS_PER_POINT_RESTRICTED } else { DOLLARS_PER_POINT_PLAIN };
    dollars(model, t) / per_point / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prices_follow_the_control_plane_table() {
        let t = |input, cache_5m, cache_1h, cache_read, output| Tokens { input, cache_5m, cache_1h, cache_read, output };
        let m = 1_000_000;
        let near = |x: f64, y: f64| assert!((x - y).abs() < 1e-9, "{x} vs {y}");
        near(dollars("claude-fable-5-2", &t(m, m, m, m, m)), 74.2);
        near(dollars("claude-opus-5-5", &t(m, m, m, m, m)), 37.2);
        near(dollars("something-new", &t(m, 0, 0, 0, 0)), 4.0);
        near(weeks("claude-fable-5-2", &t(0, 0, 0, 0, m)), 40.0 / 11.2 / 100.0);
        assert!(restricted("claude-Fable-5-2") && !restricted("claude-opus-5-5"));
    }
}
