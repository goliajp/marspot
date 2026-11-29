//! `account.pick`: the account a command on a named model runs on, for
//! `marspot-peer run`, chosen and counted as a helper's is.  Runs of one
//! batch go to the account the batch is on while it can take them, so
//! the account's cache and its readings serve the whole batch.  Called
//! on the control socket's threads: it reads the feeds.

use std::collections::HashMap;
use std::sync::Mutex;

use marspot_peer::control::{AccountPickArgs, ErrorCode, Reject};
use marspot_peer::json::{Value, obj};

use super::for_helpers::{self, Pick, Want};
use crate::plugins::handoff::Agent;

/// How long a run is expected to take, hours, when weighing an account.
const RUN_H: f64 = 0.5;
/// Runs from one parent process this close together are one batch.
const PARENT_BATCH_MS: u64 = 10 * 60_000;
/// A named batch is forgotten this long after its last run.
const NAMED_BATCH_MS: u64 = 24 * 3_600_000;
/// The most batches remembered; the one run longest ago goes first.
const BATCHES: usize = 256;

/// Each batch's account and when it last ran, by key.
#[derive(Debug, Default)]
pub(in crate::plugins) struct Batches(HashMap<String, (u8, u64)>);

impl Batches {
    /// The account batch `key` is on, while it is remembered at `now_ms`.
    pub fn get(&mut self, key: &str, now_ms: u64) -> Option<u8> {
        self.0.retain(|k, (_, at)| now_ms.saturating_sub(*at) < if k.starts_with("ppid:") { PARENT_BATCH_MS } else { NAMED_BATCH_MS });
        self.0.get(key).map(|(n, _)| *n)
    }

    pub fn put(&mut self, key: String, n: u8, now_ms: u64) {
        if self.0.len() >= BATCHES && !self.0.contains_key(&key) {
            let oldest = self.0.iter().min_by_key(|(_, (_, at))| *at).map(|(k, _)| k.clone());
            oldest.map(|k| self.0.remove(&k));
        }
        self.0.insert(key, (n, now_ms));
    }
}

static BATCH: Mutex<Option<Batches>> = Mutex::new(None);

/// The key `a`'s batch is remembered by.
pub(in crate::plugins) fn batch_key(a: &AccountPickArgs) -> Option<String> {
    a.batch.as_ref().map(|b| format!("batch:{b}")).or_else(|| a.ppid.map(|p| format!("ppid:{p}")))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// The answer to `account.pick`.
pub(crate) fn pick(a: &AccountPickArgs) -> Result<Value, Reject> {
    let agent = if a.agent == "codex" { Agent::Codex } else { Agent::Claude };
    let key = batch_key(a);
    let now = now_ms();
    let batches = |f: &mut dyn FnMut(&mut Batches)| f(BATCH.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(Batches::default));
    let mut prefer = None;
    if let Some(k) = &key {
        batches(&mut |b| prefer = b.get(k, now));
    }
    let want = Want { hours: RUN_H, stop_at: a.stop_at.map(|p| f64::from(p.min(95)) / 100.0), prefer, ..Want::default() };
    match for_helpers::pick_account(agent, Some(&a.model), want) {
        Pick::Account(acct) => {
            if let Some(k) = key {
                batches(&mut |b| b.put(k.clone(), acct.number, now));
            }
            let moved = prefer.filter(|p| *p != acct.number);
            let var = if agent == Agent::Codex { "CODEX_HOME" } else { "CLAUDE_CONFIG_DIR" };
            let env: Vec<Value> = acct.env.iter().map(|(k, v)| obj([("name", (*k).into()), ("value", v.as_str().into())])).collect();
            marspot::lx_info!("runs.account", &format!("{} {} -> P{} batch={:?} moved_from={moved:?}", a.agent, a.model, acct.number, a.batch));
            let mut v = obj([
                ("profile", i64::from(acct.number).into()),
                ("dir", acct.dir.display().to_string().into()),
                ("unset", var.into()),
                ("env", Value::Arr(env)),
            ]);
            if let Some(s) = acct.stop_at {
                v.set("stop_at", ((s * 100.0).round() as i64).into());
            }
            if let Some(m) = moved {
                v.set("moved_from", i64::from(m).into());
            }
            Ok(v)
        }
        Pick::NoAccount(r) => {
            let text = for_helpers::no_account_text(&a.agent, Some(&a.model), &r);
            marspot::lx_info!("runs.no_account", &text);
            Err(Reject::new(ErrorCode::NoAccount, text))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A parent's runs are one batch for ten minutes after the last; a
    /// named batch for a day; the oldest is forgotten past the cap.
    #[test]
    fn runs_a_batch_keeps_its_account_while_it_is_remembered() {
        let mut b = Batches::default();
        b.put("ppid:7".into(), 3, 0);
        b.put("batch:x".into(), 5, 0);
        assert_eq!(b.get("ppid:7", PARENT_BATCH_MS - 1), Some(3));
        assert_eq!(b.get("ppid:7", PARENT_BATCH_MS), None);
        assert_eq!(b.get("batch:x", PARENT_BATCH_MS), Some(5));
        for i in 0..BATCHES as u64 {
            b.put(format!("batch:{i}"), 1, PARENT_BATCH_MS + i + 1);
        }
        assert_eq!(b.0.len(), BATCHES);
        assert_eq!(b.get("batch:x", PARENT_BATCH_MS + 1000), None, "the oldest went");
        let named = |batch: Option<&str>, ppid| AccountPickArgs { agent: "claude".into(), model: "m".into(), stop_at: None, batch: batch.map(String::from), ppid };
        assert_eq!(batch_key(&named(Some("exp"), Some(9))).as_deref(), Some("batch:exp"));
        assert_eq!(batch_key(&named(None, Some(9))).as_deref(), Some("ppid:9"));
        assert_eq!(batch_key(&named(None, None)), None);
    }
}
