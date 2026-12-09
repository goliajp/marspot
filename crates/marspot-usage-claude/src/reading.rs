//! What one read of an account found: each window with when it was
//! seen, the model caps, and the paid balance.

use marspot_agent::types::wallet::{Cap, Lot};

/// A window nobody has read for this long is dropped.
pub const KEEP_SECS: i64 = 7 * 86_400;
/// A window whose reset has passed is dropped once it is this old: the
/// number described the period that ended.
pub const PAST_RESET_KEEP_SECS: i64 = 15 * 60;

pub const WEEK_MINUTES: i64 = 10_080;

#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    /// 0.0 ..= 1.0
    pub util: f64,
    /// Unix seconds.
    pub reset: Option<i64>,
    pub severity: Option<String>,
    pub is_active: Option<bool>,
    /// Unix seconds this was observed.
    pub seen: i64,
}

impl Window {
    pub fn new(util: f64, reset: Option<i64>, seen: i64) -> Window {
        Window { util, reset, severity: None, is_active: None, seen }
    }

    pub fn expired(&self, now: i64) -> bool {
        let age = now - self.seen;
        age > KEEP_SECS || (age > PAST_RESET_KEEP_SECS && self.reset.is_some_and(|r| r <= now))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModelWindow {
    pub label: String,
    /// the window's length; `None` when nobody said
    pub minutes: Option<i64>,
    pub window: Window,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Credits {
    pub enabled: Option<bool>,
    pub unlimited: Option<bool>,
    pub balance: Option<f64>,
    pub used: Option<f64>,
    pub limit: Option<f64>,
    pub utilization: Option<f64>,
    pub disabled_reason: Option<String>,
    /// `credits`, `usd` or `cny`: what `balance` counts.
    pub unit: Option<String>,
    /// When `balance` was read, unix seconds.
    pub observed_at: Option<i64>,
    /// What the provider does with the balance once the plan's
    /// allowance is used up: `auto`, `asks` or `off`.
    pub spend: Option<String>,
    pub spending: Option<bool>,
    pub spent_24h: Option<f64>,
    pub rate_per_h: Option<f64>,
    pub lots: Option<Vec<Lot>>,
    /// `none`, `api`, `manual` or `inferred`: where the expiry of the
    /// balance comes from.
    pub expiry_source: Option<String>,
    pub cap: Option<Cap>,
    /// `(at, amount)` of each drop with the allowance not used up.
    pub drops: Option<Vec<(i64, f64)>>,
}

/// What one successful read of an account returned.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reading {
    pub five_hour: Option<Window>,
    pub seven_day: Option<Window>,
    pub month: Option<Window>,
    pub models: Vec<ModelWindow>,
    pub credits: Option<Credits>,
    /// The provider itself says the account is refused, whatever the
    /// windows read.
    pub limit_reached: bool,
}
