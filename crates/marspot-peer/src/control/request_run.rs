//! The `account.pick` request: the account a command on a model runs
//! on, chosen and counted as a helper's is, for `marspot-peer run`.

use super::{Args, bad};
use crate::control::Reject;
use crate::json::Value;

/// The longest batch name.
pub const MAX_BATCH: usize = 64;

#[derive(Clone, Debug, PartialEq)]
pub struct AccountPickArgs {
    /// `claude` or `codex`.
    pub agent: String,
    /// As the agent's command line names it; never replaced.
    pub model: String,
    /// The reading of the model, in percent, at which no more runs
    /// start there; none for what the account's other panes leave.
    pub stop_at: Option<u8>,
    /// Runs of one batch go to one account while it can take them;
    /// none: the asking process's parent's runs of the last ten minutes.
    pub batch: Option<String>,
    /// The asking process's parent.
    pub ppid: Option<u32>,
}

/// What a model name may be, as words after the name of the field.
pub const MODEL_RULE: &str = "is at most 128 letters, digits and - . _ [ ]";

/// Whether `m` is a model name a request may carry.
pub fn model_ok(m: &str) -> bool {
    !m.is_empty() && m.len() <= 128 && m.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | '[' | ']'))
}

pub(super) fn pick(a: &Args) -> Result<AccountPickArgs, Reject> {
    let agent = a.str("agent")?.ok_or_else(|| bad("`agent` is required: claude or codex"))?;
    if !matches!(agent.as_str(), "claude" | "codex") {
        return Err(bad("`agent` is claude or codex"));
    }
    let model = a.str("model")?.filter(|m| !m.trim().is_empty()).ok_or_else(|| bad("`model` is required"))?;
    if !model_ok(&model) {
        return Err(bad(format!("`model` {MODEL_RULE}")));
    }
    let stop_at = match a.uint("stop_at")? {
        None => None,
        Some(p @ 1..=100) => Some(p as u8),
        Some(_) => return Err(bad("`stop_at` is a percentage from 1 to 100")),
    };
    let batch = a.str("batch")?.filter(|b| !b.is_empty());
    if batch.as_ref().is_some_and(|b| b.len() > MAX_BATCH || b.chars().any(char::is_control)) {
        return Err(bad(format!("`batch` is one line of at most {MAX_BATCH} bytes")));
    }
    let ppid = a.uint("ppid")?.map(|p| p.min(u64::from(u32::MAX)) as u32);
    Ok(AccountPickArgs { agent, model, stop_at, batch, ppid })
}

pub(super) fn pick_json(p: &AccountPickArgs) -> Vec<(String, Value)> {
    let mut kv: Vec<(String, Value)> = vec![("agent".into(), p.agent.as_str().into()), ("model".into(), p.model.as_str().into())];
    if let Some(s) = p.stop_at {
        kv.push(("stop_at".into(), i64::from(s).into()));
    }
    if let Some(b) = &p.batch {
        kv.push(("batch".into(), b.as_str().into()));
    }
    if let Some(p) = p.ppid {
        kv.push(("ppid".into(), i64::from(p).into()));
    }
    kv
}
