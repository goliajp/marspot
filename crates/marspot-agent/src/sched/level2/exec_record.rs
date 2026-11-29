//! A dry-run record: what decided a switch, written so the decision can
//! be made again from the record alone and compared with the one
//! written beside it.

use super::{At, Watched, Would, decide};

/// The window, the notice and the moment as `key=value` words.
pub fn words(w: &Watched, b: &At) -> String {
    let opt = |t: Option<i64>| t.map_or("-".to_string(), |t| t.to_string());
    format!("open={} dead={} noticed={} at={} typed={}", w.open_at, w.dead_at, opt(w.noticed_at), b.at, opt(b.typed_at))
}

/// `words` read back; what the record does not carry is left as zero.
pub fn parse(detail: &str) -> Option<(Watched, At)> {
    let get = |k: &str| detail.split(' ').find_map(|x| x.strip_prefix(k)?.strip_prefix('='));
    let opt = |k: &str| -> Option<Option<i64>> {
        match get(k)? {
            "-" => Some(None),
            v => Some(Some(v.parse().ok()?)),
        }
    };
    let w = Watched {
        open_at: get("open")?.parse().ok()?,
        dead_at: get("dead")?.parse().ok()?,
        exempt: false,
        clean_per_h: 0.0,
        long_background: false,
        lost_work: 0.0,
        gain: 0.0,
        noticed_at: opt("noticed")?,
    };
    let b = At { at: get("at")?.parse().ok()?, typed_at: opt("typed")? };
    Some((w, b))
}

/// The record of `would`, decided at `b` for `w`: the decision and `words`.
pub fn record(w: &Watched, b: &At, would: Would) -> String {
    format!("decided={} {}", would.word(), words(w, b))
}

/// Whether `detail` (a `record`, possibly inside a longer line) decides
/// again to the decision it records; `None` when it does not read.
pub fn replay(detail: &str) -> Option<bool> {
    let get = |k: &str| detail.split(' ').find_map(|x| x.strip_prefix(k)?.strip_prefix('='));
    let recorded = Would::of(get("decided")?)?;
    let (w, b) = parse(detail)?;
    Some(decide(&w, &b) == recorded)
}
