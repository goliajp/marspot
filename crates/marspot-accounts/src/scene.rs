//! What the readings and leases say of each account: the placement's
//! input (`Quant`) and what a caller is told (`AccountReading`).

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use marspot_agent::quota::{KAPPA_FABLE, Quant};

use crate::usage::{AccountUsage, Readings};
pub use crate::usage::WindowReading;
use crate::{Agent, Lease, ModelClass};

/// Hours to a renewal the readings do not give: a week.
const WEEK_H: f64 = 168.0;

/// One account as a caller is told of it.
#[derive(Clone, Debug, PartialEq)]
pub struct AccountReading {
    pub agent: Agent,
    pub profile: u8,
    /// `P3`, or what the readings call it.
    pub label: String,
    pub windows: Vec<WindowReading>,
    pub read_at: SystemTime,
    pub stale: bool,
    /// The holders of its leases: `app`, `embed:<host>`.
    pub held_by: Vec<String>,
    /// When the window that shuts it renews, where one does.
    pub recovers_at: Option<SystemTime>,
}

impl AccountReading {
    /// One line for an error: label, each window's share, why it is out.
    pub fn summary(&self) -> String {
        let mut s = self.label.clone();
        for w in &self.windows {
            s.push_str(&format!(" {} {:.0}%", w.name, w.used * 100.0));
        }
        if self.stale {
            s.push_str(" (reading over 15 minutes old)");
        }
        if let Some(at) = self.recovers_at.and_then(|t| t.duration_since(UNIX_EPOCH).ok()) {
            s.push_str(&format!(" back at unix {}", at.as_secs()));
        }
        s
    }
}

/// Whether window `name` is `model`'s own: `model:<label>` where the
/// model, lowercased and without a leading `claude-`, is the label or
/// starts with it and a dash (`fable-5-2` has the window `model:fable`).
pub fn is_model_window(name: &str, model: &str) -> bool {
    let Some(label) = name.strip_prefix("model:").filter(|l| !l.is_empty()) else { return false };
    let m = model.to_ascii_lowercase();
    let m = m.strip_prefix("claude-").unwrap_or(&m);
    m == label || m.strip_prefix(label).is_some_and(|rest| rest.starts_with('-'))
}

/// `model`'s own window on account `a`.
pub fn model_window<'a>(a: &'a AccountUsage, model: &str) -> Option<&'a WindowReading> {
    a.windows.iter().find(|w| is_model_window(&w.name, model))
}

/// The class a session on `model` takes: restricted where some account
/// lists a window of that model's own.
pub fn class_of(r: &Readings, model: Option<&str>) -> ModelClass {
    let Some(m) = model else { return ModelClass::Plain };
    if r.accounts.iter().any(|a| model_window(a, m).is_some()) { ModelClass::Restricted } else { ModelClass::Plain }
}

/// How much of a week the model's own window is worth: Fable's is half
/// of Claude's week; elsewhere nothing says, and it counts whole.
pub fn kappa(agent: Agent) -> Option<f64> {
    (agent == Agent::Claude).then_some(KAPPA_FABLE)
}

fn hours(at: Option<i64>, now: i64) -> f64 {
    at.map_or(WEEK_H, |at| (at - now) as f64 / 3600.0)
}

/// The placement's view of account `a` for a session on `model`.
pub fn quant(agent: Agent, a: &AccountUsage, model: Option<&str>, now: i64) -> Quant {
    let week = a.window("week");
    let r = (1.0 - week.map_or(0.0, |w| w.used)).max(0.0);
    let t = hours(week.and_then(|w| w.resets_at), now);
    let own = model.and_then(|m| model_window(a, m));
    let (f, tf) = match &own {
        Some(w) => (kappa(agent).unwrap_or(1.0) * (1.0 - w.used).max(0.0), hours(w.resets_at, now)),
        None => (r, t),
    };
    let five_open = a.window("five_hour").is_none_or(|w| w.used < 1.0);
    Quant { id: a.profile, r, f, t, tf, open: a.open && five_open, stale: a.stale(now), window_unread: false, five: None }
}

fn at(secs: i64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(secs.max(0) as u64)
}

/// When `a` takes `model` again, where a full window shuts it.
fn recovers(a: &AccountUsage, model: Option<&str>) -> Option<i64> {
    a.windows.iter().filter(|w| counts_for(w, model)).filter(|w| w.used >= 1.0).filter_map(|w| w.resets_at).max()
}

/// Whether window `w` bears on a session of `model`.
fn counts_for(w: &WindowReading, model: Option<&str>) -> bool {
    ["week", "five_hour"].contains(&w.name.as_str()) || model.is_some_and(|m| is_model_window(&w.name, m))
}

/// Every account of `r` as a caller is told of it, with the holders of
/// `leases` on it.
pub fn readings_of(r: &Readings, leases: &[Lease], model: Option<&str>, now: i64) -> Vec<AccountReading> {
    r.accounts
        .iter()
        .map(|a| {
            let mut held_by: Vec<String> = Vec::new();
            for l in leases.iter().filter(|l| l.agent == r.agent && l.profile == a.profile) {
                let w = l.holder.word();
                if !held_by.contains(&w) {
                    held_by.push(w);
                }
            }
            let mine = |w: &&WindowReading| counts_for(w, model);
            AccountReading {
                agent: r.agent,
                profile: a.profile,
                label: a.label.clone(),
                windows: a.windows.iter().filter(mine).cloned().collect(),
                read_at: at(a.read_at),
                stale: a.stale(now),
                held_by,
                recovers_at: recovers(a, model).map(at),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::is_model_window;

    #[test]
    fn a_model_finds_its_window_by_label() {
        assert!(is_model_window("model:fable", "claude-fable-5-2"));
        assert!(is_model_window("model:fable", "FABLE"));
        assert!(is_model_window("model:fable-5-2", "fable-5-2"));
        assert!(is_model_window("model:spark", "spark"));
        assert!(!is_model_window("model:fable", "fabled"));
        assert!(!is_model_window("model:", "fable"));
        assert!(!is_model_window("week", "week"));
        assert!(!is_model_window("model:opus", "fable"));
    }
}
