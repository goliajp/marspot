//! A Codex feed row reduced to the windows the panel draws.

use super::{num_field, objects_in_array, str_field, top_level_value, CcWindow, WEEK_SECS};

/// A bucket's model codename, without the window span.
///
/// `GPT-5.3-Codex-Spark` -> `spark`, `gpt-reserve` -> `reserve`.  A
/// bucket metering two windows carries the span after a space
/// (`GPT-5.3-Codex-Spark 7d`) — the span is not part of the model's
/// name, and leaving it in produces a row nothing can be looked up by.
pub(super) fn codex_model_name(label: &str) -> String {
    let name = label.split_whitespace().next().unwrap_or(label);
    name.rsplit('-').next().unwrap_or(name).to_ascii_lowercase()
}

/// The four rows of one Codex account, in reading order:
///
///   5h       the only sub-day allowance Codex meters, and it
///            constrains Spark alone
///   spark    Spark's weekly
///   astra    the account-wide weekly — what the default model draws on
///   reserve  gpt-reserve's own weekly
///
/// The point of per-model metering is knowing where there is headroom,
/// so every bucket gets a row; showing only the busiest hides the ones
/// worth switching to.  A bucket nobody named here still gets a row
/// rather than disappearing.
pub(super) fn codex_windows(obj: &str) -> Vec<CcWindow> {
    struct Bucket {
        name: String,
        util: Option<f64>,
        reset: Option<i64>,
        span: i64,
    }
    let buckets: Vec<Bucket> = match top_level_value(obj, "model_limits") {
        None => Vec::new(),
        Some(arr) => objects_in_array(arr)
            .into_iter()
            .map(|m| {
                let minutes = num_field(m, "window_minutes").unwrap_or(0.0) as i64;
                Bucket {
                    name: codex_model_name(&str_field(m, "label").unwrap_or_default()),
                    util: num_field(m, "utilization"),
                    reset: num_field(m, "reset").map(|t| t as i64),
                    span: minutes * 60,
                }
            })
            .collect(),
    };
    let is_sub_day = |b: &&Bucket| b.span > 0 && b.span <= 86_400;
    let row = |label: &str, b: &Bucket| CcWindow {
        label: label.to_string(),
        util: b.util,
        reset: b.reset,
        span_secs: if b.span > 0 { b.span } else { WEEK_SECS },
    };
    let weekly_named = |n: &str| buckets.iter().find(|b| !is_sub_day(b) && b.name == n);

    let mut out = Vec::new();
    if let Some(b) = buckets.iter().find(is_sub_day) {
        out.push(row("5h", b));
    }
    if let Some(b) = weekly_named("spark") {
        out.push(row("spark", b));
    }
    // The account-wide weekly has no name of its own in the feed; on
    // this account it is what the default model spends, which is Astra.
    out.push(CcWindow {
        label: "astra".into(),
        util: num_field(obj, "utilization_7d"),
        reset: num_field(obj, "reset_7d").map(|t| t as i64),
        span_secs: WEEK_SECS,
    });
    if let Some(b) = weekly_named("reserve") {
        out.push(row("reserve", b));
    }
    out.extend(
        buckets
            .iter()
            .filter(|b| !is_sub_day(b) && b.name != "spark" && b.name != "reserve")
            .map(|b| row(&b.name, b)),
    );
    out
}
