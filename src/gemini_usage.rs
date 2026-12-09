//! The Gemini usage feed marspot writes, as accounts panel rows.
//!
//! The shell writes a row per gemini home.  A row whose status is
//! `unknown` carries no reading, only what the login file says, and
//! the panel treats it as no row, as it does a Claude, Codex or Kimi
//! account never read.  A row that carries a reading is listed with
//! the windows it gives, and only those.

use std::path::PathBuf;

use crate::cc_usage::{self, CcUsage, CodexUsage, CxAccount};

/// Where the shell writes the Gemini feed.
pub fn own_feed_path() -> PathBuf {
    marspot_term::paths::state_root().join("usage/gemini-usage.json")
}

/// The Gemini accounts with a reading; `None` when the feed is missing,
/// does not parse, or has no account read, so that an empty feed's
/// stamp does not speak for the panel.
pub fn read() -> Option<CodexUsage> {
    rows(cc_usage::read_at(&own_feed_path())?)
}

/// The accounts of `usage` as panel rows.  gemini meters no week of its
/// own: a week without a figure or a reset is no window, not a row
/// with a dash in it.
pub(crate) fn rows(usage: CcUsage) -> Option<CodexUsage> {
    let accounts: Vec<CxAccount> = usage
        .accounts
        .into_iter()
        .map(|a| {
            let windows = a.windows().into_iter().filter(|w| w.label != "7d" || w.util.is_some() || w.reset.is_some()).collect();
            CxAccount { windows, login: a.login, name: a.name, email: a.email, status: a.status }
        })
        .collect();
    (!accounts.is_empty()).then_some(CodexUsage { generated_at: usage.generated_at, accounts })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the shell writes today: a row per home, never read.
    const UNREAD: &str = r#"{"version":1,"generated_at":"2026-12-09T16:25:03+00:00","accounts":[
      {"name":"Gemini 1","profile":1,"status":"unknown","utilization_5h":null,"utilization_7d":null,"reset_5h":null,"reset_7d":null,"model_limits":[],"credits":null,"tier":"","collected_at":null,"login":{"logged_in":true}},
      {"name":"Gemini 2","profile":2,"status":"unknown","utilization_5h":null,"utilization_7d":null,"reset_5h":null,"reset_7d":null,"model_limits":[],"credits":null,"tier":"","collected_at":null,"login":{"logged_in":true}}]}"#;

    const READ: &str = r#"{"version":1,"generated_at":"2026-12-09T16:25:03+00:00","accounts":[
      {"name":"Gemini 1","profile":1,"status":"allowed","utilization_5h":null,"utilization_7d":null,"reset_5h":null,"reset_7d":null,"model_limits":[{"label":"Pro","utilization":1,"reset":1796025600,"window_minutes":1440}],"credits":null,"tier":"","collected_at":"2026-12-09T16:25:03+00:00"},
      {"name":"Gemini 2","profile":2,"status":"unknown","utilization_5h":null,"utilization_7d":null,"reset_5h":null,"reset_7d":null,"model_limits":[],"credits":null,"tier":"","collected_at":null},
      {"name":"Gemini 3","profile":3,"status":"allowed","utilization_5h":null,"utilization_7d":0.25,"reset_5h":null,"reset_7d":1796500000,"model_limits":[],"credits":null,"tier":"","collected_at":"2026-12-09T16:25:03+00:00"}]}"#;

    #[test]
    fn a_feed_with_no_account_read_lists_nothing() {
        assert_eq!(cc_usage::parse(UNREAD).and_then(rows), None);
        assert_eq!(rows(CcUsage { generated_at: 1, accounts: Vec::new() }), None);
    }

    #[test]
    fn every_account_read_is_a_row_with_only_the_windows_it_gives() {
        let g = rows(cc_usage::parse(READ).unwrap()).expect("two accounts read");
        let names: Vec<&str> = g.accounts.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["Gemini 1", "Gemini 3"], "the unread row is left out");
        let labels = |i: usize| g.accounts[i].windows.iter().map(|w| (w.label.clone(), w.util, w.reset)).collect::<Vec<_>>();
        assert_eq!(labels(0), [("pro".to_string(), Some(1.0), Some(1_796_025_600))], "no week without a figure");
        assert_eq!(labels(1), [("7d".to_string(), Some(0.25), Some(1_796_500_000))]);
    }
}
