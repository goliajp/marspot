//! How fast each account's windows fill (`drive::burn`), from the feed's
//! rows, and the readings kept across a restart of the shell.

use std::path::PathBuf;

use marspot::cc_usage::{CcAccount, CcUsage};
pub(super) use marspot_agent::sched::drive::burn::{SHORT_H, Speeds, Trends, Usage};
use marspot_agent::sched::drive::burn::Cap;

use crate::plugins::LogLevel;

/// What the speeds read of a feed row.
pub(super) fn usage_of(a: &CcAccount) -> Usage {
    let caps = a.model_limits.iter().map(|m| Cap { label: m.label.clone(), util: m.util, reset: m.reset }).collect();
    Usage { email: a.email.clone(), util_5h: a.util_5h, util_7d: a.util_7d, reset_5h: a.reset_5h, reset_7d: a.reset_7d, caps, collected_at: a.collected_at, limits_as_of: a.limits_as_of, as_of_5h: a.as_of_5h, as_of_7d: a.as_of_7d }
}

/// The readings, kept by the scan thread in `usage_trend.tsv` so a
/// restart of the shell -- every silent update is one -- does not wait
/// half an hour for a speed again.
pub(super) const TRENDS_FILE: &str = "usage_trend.tsv";

#[derive(Default)]
pub(super) struct TrendCache {
    trends: Trends,
    file: Option<PathBuf>,
}

impl TrendCache {
    pub(super) fn at(file: PathBuf) -> Self {
        TrendCache { trends: Trends::default(), file: Some(file) }
    }

    /// Read back what an earlier shell wrote.
    pub(super) fn load(&mut self) {
        if let Some(text) = self.file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()) {
            self.trends = Trends::decode(&text);
        }
    }

    /// Take in this scan's feed, write the readings when they changed,
    /// and say every window's speed now.
    pub(super) fn take(&mut self, usage: Option<&CcUsage>, now: i64, log: &mut Vec<(LogLevel, &'static str, String)>) -> Speeds {
        let feed: Vec<Usage> = usage.map_or(&[][..], |u| &u.accounts).iter().map(usage_of).collect();
        self.trends.note(&feed, now);
        if let (Some(text), Some(file)) = (self.trends.changed(), self.file.as_ref())
            && let Err(e) = std::fs::write(file, text)
        {
            log.push((LogLevel::Warn, "quota.trend_persist_failed", format!("{e}")));
        }
        self.trends.speeds(now)
    }
}

#[cfg(test)]
#[path = "burn_tests.rs"]
mod tests;
