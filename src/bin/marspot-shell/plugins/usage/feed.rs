//! What is known about each account, and the feed file it is written
//! to: the schema `marspot::cc_usage` reads.
//!
//! An account keeps the last observation of each of its windows, with
//! when it was made.  A pass that could not read an account leaves its
//! numbers as they were, so one refused request does not blank a row.

use std::path::Path;

use marspot_peer::json::{obj, Value};

use marspot_agent::types::wallet::{Cap, Lot};

pub(super) use super::feed_v1::{ReadState, Renew, StoredResets};

pub(in crate::plugins) use super::iso_time::iso_utc;

/// A window nobody has read for this long is dropped.
const KEEP_SECS: i64 = 7 * 86_400;
/// A window whose reset has passed is dropped once it is this old: the
/// number described the period that ended.
const PAST_RESET_KEEP_SECS: i64 = 15 * 60;

const FIVE_HOUR_MINUTES: i64 = 300;
pub(super) const WEEK_MINUTES: i64 = 10_080;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Window {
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
    pub(super) fn new(util: f64, reset: Option<i64>, seen: i64) -> Window {
        Window { util, reset, severity: None, is_active: None, seen }
    }

    pub(super) fn expired(&self, now: i64) -> bool {
        let age = now - self.seen;
        age > KEEP_SECS || (age > PAST_RESET_KEEP_SECS && self.reset.is_some_and(|r| r <= now))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct ModelWindow {
    pub label: String,
    pub minutes: i64,
    pub window: Window,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Credits {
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
pub(super) struct Reading {
    pub five_hour: Option<Window>,
    pub seven_day: Option<Window>,
    pub month: Option<Window>,
    pub models: Vec<ModelWindow>,
    pub credits: Option<Credits>,
    /// The provider itself says the account is refused, whatever the
    /// windows read.
    pub limit_reached: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Account {
    pub name: String,
    pub email: String,
    pub tier: String,
    pub auth_error: bool,
    pub limit_reached: bool,
    pub five_hour: Option<Window>,
    pub seven_day: Option<Window>,
    pub month: Option<Window>,
    pub models: Vec<ModelWindow>,
    pub credits: Option<Credits>,
    /// Unix seconds of the last successful read; 0 for none yet.
    pub last_read: i64,
    /// Unix seconds of the last read that carried `credits`; a read
    /// without them leaves the spend held, not observed again.
    pub credits_seen: i64,
    /// The provider's own id for the account, never its address.
    pub account_id: Option<String>,
    pub read: ReadState,
    /// Unix seconds before which the usage endpoint is not asked again.
    pub next_read_at: Option<i64>,
    pub stored: Option<StoredResets>,
    pub login: super::login::Login,
}

impl Account {
    /// Take a successful read: each window it carries replaces the one
    /// held, and a window it does not carry stays until it expires.
    pub(super) fn absorb(&mut self, r: Reading, now: i64) {
        self.auth_error = false;
        self.limit_reached = r.limit_reached;
        self.last_read = now;
        if r.five_hour.is_some() {
            self.five_hour = r.five_hour;
        }
        if r.seven_day.is_some() {
            self.seven_day = r.seven_day;
        }
        self.absorb_month(r.month);
        for m in r.models {
            match self.models.iter_mut().find(|h| h.label == m.label && h.minutes == m.minutes) {
                Some(held) => *held = m,
                None => self.models.push(m),
            }
        }
        if r.credits.is_some() {
            self.credits = r.credits;
            self.credits_seen = now;
        }
    }

    pub(super) fn expire(&mut self, now: i64) {
        if self.five_hour.as_ref().is_some_and(|w| w.expired(now)) {
            self.five_hour = None;
        }
        if self.seven_day.as_ref().is_some_and(|w| w.expired(now)) {
            self.seven_day = None;
        }
        self.expire_month(now);
        self.models.retain(|m| !m.window.expired(now));
    }

    pub(super) fn has_reading(&self) -> bool {
        self.last_read > 0
    }

    pub(super) fn status(&self) -> &'static str {
        let full = |w: &Window| w.util >= 1.0;
        if self.auth_error {
            "auth_error"
        } else if !self.has_reading() {
            // only a row nothing is collected for gets this far unread
            "unknown"
        } else if self.limit_reached
            || self.five_hour.as_ref().is_some_and(full)
            || self.seven_day.as_ref().is_some_and(full)
            || self.models.iter().any(|m| full(&m.window))
        {
            "rejected"
        } else {
            "allowed"
        }
    }

    /// When the model windows were read, if that is not when the row
    /// was: the reader then knows those numbers are older than the row.
    pub(super) fn limits_as_of(&self) -> Option<i64> {
        let oldest = self.models.iter().map(|m| m.window.seen).min()?;
        (oldest != self.last_read).then_some(oldest)
    }

    fn to_value(&self) -> Value {
        let util = |w: &Option<Window>| num(w.as_ref().map(|w| w.util));
        let reset = |w: &Option<Window>| int(w.as_ref().and_then(|w| w.reset));
        let models = self.models.iter().map(model_value).collect();
        let mut row = obj([
            ("name", self.name.as_str().into()),
            ("profile", super::feed_v1::profile(self)),
            ("account_id", text(&self.account_id)),
            ("status", self.status().into()),
            ("utilization_5h", util(&self.five_hour)),
            ("utilization_7d", util(&self.seven_day)),
            ("reset_5h", reset(&self.five_hour)),
            ("reset_7d", reset(&self.seven_day)),
            ("model_limits", Value::Arr(models)),
            ("credits", self.credits.as_ref().map_or(Value::Null, credits_value)),
            ("tier", self.tier.as_str().into()),
        ]);
        if let Some(at) = self.limits_as_of() {
            row.set("limits_as_of", iso_utc(at).into());
        }
        self.month_into(&mut row);
        super::feed_v1::into_row(self, &mut row);
        row
    }
}

fn num(n: Option<f64>) -> Value {
    n.map_or(Value::Null, Value::Num)
}

fn int(n: Option<i64>) -> Value {
    n.map_or(Value::Null, Value::from)
}

fn text(s: &Option<String>) -> Value {
    s.as_deref().map_or(Value::Null, Value::from)
}

fn flag(b: Option<bool>) -> Value {
    b.map_or(Value::Null, Value::from)
}

fn model_value(m: &ModelWindow) -> Value {
    obj([
        ("label", m.label.as_str().into()),
        ("utilization", Value::Num(m.window.util)),
        ("reset", int(m.window.reset)),
        ("window_minutes", m.minutes.into()),
        ("severity", text(&m.window.severity)),
        ("is_active", flag(m.window.is_active)),
        ("as_of", iso_utc(m.window.seen).into()),
    ])
}

fn credits_value(c: &Credits) -> Value {
    let mut v = obj([
        ("enabled", flag(c.enabled)),
        ("unlimited", flag(c.unlimited)),
        ("balance", num(c.balance)),
        ("used", num(c.used)),
        ("limit", num(c.limit)),
        ("utilization", num(c.utilization)),
        ("disabled_reason", text(&c.disabled_reason)),
    ]);
    super::credits::wallet_fields(&mut v, c);
    v
}

/// The feed file's text: a row for every account that was asked or
/// read.  One never read has null numbers, status `unknown` and the
/// collection state that says why.  An account nobody asked, with
/// nothing read and nothing known of its login (a kimi home whose API
/// is not one a token is sent to, and no login file), has nothing to
/// say and gets no row.  No row carries an address: [`super::emails`]
/// keeps those for marspot's own readers.
pub(super) fn render(accounts: &[Account], now: i64) -> String {
    let says = |a: &&Account| a.has_reading() || a.auth_error || a.read != ReadState::NotCollected || a.login.logged_in.is_some();
    render_rows(accounts.iter().filter(says), now)
}

/// The feed file's text with a row for each of `accounts`.
pub(super) fn render_rows<'a>(accounts: impl Iterator<Item = &'a Account>, now: i64) -> String {
    let rows = accounts.map(Account::to_value).collect();
    let version = super::feed_v1::VERSION;
    obj([("version", version.into()), ("generated_at", iso_utc(now).into()), ("accounts", Value::Arr(rows))]).to_json()
}

/// Which of an account's own windows a span of `minutes` is.
pub(super) fn own_window(minutes: i64) -> Option<OwnWindow> {
    match minutes {
        FIVE_HOUR_MINUTES => Some(OwnWindow::FiveHour),
        WEEK_MINUTES => Some(OwnWindow::SevenDay),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OwnWindow {
    FiveHour,
    SevenDay,
}

/// Replace `path` in one step, so a reader never sees half a file.
pub(super) fn write_atomic(path: &Path, body: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, body)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
#[path = "feed_tests.rs"]
mod tests;
