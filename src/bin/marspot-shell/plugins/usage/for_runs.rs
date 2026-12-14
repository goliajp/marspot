//! `account.pick`: the account a command on a named model runs on, for
//! `marspot-peer run`, chosen and counted as a helper's is.  Runs of one
//! batch go to the account the batch is on while it can take them, so
//! the account's cache and its readings serve the whole batch.  Called
//! on the control socket's threads: it reads the feeds.
//!
//! A run is counted on its account for its own expected length, not as
//! a pane until the window renews, and stops counting when its
//! `marspot-peer run` says the command ended (`account.done`), or when
//! a helper's placement would expire where it never says so.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use marspot_peer::control::{AccountPickArgs, ErrorCode, Reject};
use marspot_peer::json::{Value, obj};

use super::for_helpers::{self, Credits, Pick, Want};
use crate::plugins::claudecode::quota::helper_pick::{self, Pool};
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

static NEXT_RUN: AtomicU64 = AtomicU64::new(0);

/// A new run's id: the milliseconds now and a counter, under 2^53 so a
/// JSON number carries it exactly; one from before the app restarted
/// matches nothing.
fn run_id() -> u64 {
    let n = NEXT_RUN.fetch_add(1, Ordering::Relaxed) & 0xfff;
    (now_ms() & 0xff_ffff_ffff) << 12 | n
}

/// The key `a`'s batch is remembered by.
pub(in crate::plugins) fn batch_key(a: &AccountPickArgs) -> Option<String> {
    a.batch.as_ref().map(|b| format!("batch:{b}")).or_else(|| a.ppid.map(|p| format!("ppid:{p}")))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// `pick` with the account batch `key` is on, and that account
/// remembered for it when `pick` gives one; with the account it had.
/// The lock is held throughout: two runs of one batch at once land on
/// one account, the second seeing where the first went.
fn in_batch(batches: &Mutex<Option<Batches>>, key: Option<&str>, now: u64, pick: impl FnOnce(Option<u8>) -> Pick) -> (Pick, Option<u8>) {
    let mut guard = batches.lock().unwrap_or_else(|p| p.into_inner());
    let b = guard.get_or_insert_with(Batches::default);
    let prefer = key.and_then(|k| b.get(k, now));
    let picked = pick(prefer);
    if let (Some(k), Pick::Account(acct)) = (key, &picked) {
        b.put(k.to_string(), acct.number, now);
    }
    (picked, prefer)
}

/// The answer to `account.pick`.
pub(crate) fn pick(a: &AccountPickArgs) -> Result<Value, Reject> {
    let agent = if a.agent == "codex" { Agent::Codex } else { Agent::Claude };
    let stop_at = a.stop_at.map(|p| f64::from(p.min(95)) / 100.0);
    let id = run_id();
    let (picked, prefer) = in_batch(&BATCH, batch_key(a).as_deref(), now_ms(), |prefer| {
        for_helpers::pick_account(agent, Some(&a.model), Want { stop_at, prefer, run: Some(id), ..Want::new(Credits::now(), RUN_H, true) })
    });
    match picked {
        Pick::Account(acct) => {
            let moved = prefer.filter(|p| *p != acct.number);
            let var = if agent == Agent::Codex { "CODEX_HOME" } else { "CLAUDE_CONFIG_DIR" };
            let env: Vec<Value> = acct.env.iter().map(|(k, v)| obj([("name", (*k).into()), ("value", v.as_str().into())])).collect();
            marspot::lx_info!("runs.account", &format!("{} {} -> P{} run={id} batch={:?} moved_from={moved:?}", a.agent, a.model, acct.number, a.batch));
            let mut v = obj([
                ("profile", i64::from(acct.number).into()),
                ("run", (id as i64).into()),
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
            if let Some(p) = &acct.past_stop {
                v.set("placement", p.as_str().into());
            }
            set_readings(&mut v, &acct.readings);
            Ok(v)
        }
        Pick::NoAccount(r) => {
            let text = for_helpers::no_account_text(&a.agent, Some(&a.model), &r);
            marspot::lx_info!("runs.no_account", &text);
            Err(Reject::new(ErrorCode::NoAccount, text))
        }
    }
}

/// The answer to `account.done`: run `id` ended, so it stops counting
/// on its account.  An id no tally holds (it expired, or the app
/// restarted since) is answered too: there is nothing left to clear.
pub(crate) fn done(id: u64) -> Result<Value, Reject> {
    let cleared = [Pool::Claude, Pool::Codex].into_iter().any(|pool| helper_pick::placed(pool, |p| p.run_done(id)));
    marspot::lx_info!("runs.done", &format!("run={id} cleared={cleared}"));
    Ok(obj([("cleared", cleared.into())]))
}

/// The readings the pick had of the account, in percent used, on the
/// answer: `week_used`, and `model_limit` (`label`, `used`) where the
/// model has a limit of its own; each left out where it was not read.
fn set_readings(v: &mut Value, r: &for_helpers::readings::Readings) {
    let pct = |x: f64| -> Value { ((x * 100.0).round() as i64).into() };
    if let Some(w) = r.week {
        v.set("week_used", pct(w));
    }
    if let Some((label, used)) = &r.cap {
        let mut limit = obj([("label", label.as_str().into())]);
        if let Some(u) = used {
            limit.set("used", pct(*u));
        }
        v.set("model_limit", limit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The answer carries what was read and leaves out what was not.
    #[test]
    fn runs_answer_carries_the_readings_in_percent() {
        use for_helpers::readings::Readings;
        let answer = |r: Readings| {
            let mut v = obj([("profile", 1i64.into())]);
            set_readings(&mut v, &r);
            v.to_json()
        };
        let all = answer(Readings { cap: Some(("fable".into(), Some(0.034))), week: Some(0.05) });
        assert!(all.contains(r#""week_used":5"#) && all.contains(r#""model_limit":{"label":"fable","used":3}"#), "{all}");
        let unread = answer(Readings { cap: Some(("fable".into(), None)), week: None });
        assert!(!unread.contains("week_used") && unread.contains(r#""model_limit":{"label":"fable"}"#), "{unread}");
        assert!(!answer(Readings::default()).contains("model_limit"));
    }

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

    /// Two runs of one batch picked at the same moment land on one
    /// account: the second waits for the first and is offered its account.
    #[test]
    fn runs_of_one_batch_at_once_land_on_one_account() {
        let batches: Mutex<Option<Batches>> = Mutex::new(None);
        let next = std::sync::atomic::AtomicU8::new(1);
        let picked: Vec<u8> = std::thread::scope(|s| {
            let one = || {
                s.spawn(|| {
                    let (p, _) = in_batch(&batches, Some("batch:x"), 0, |prefer| {
                        std::thread::sleep(std::time::Duration::from_millis(50));
                        let n = prefer.unwrap_or_else(|| next.fetch_add(1, std::sync::atomic::Ordering::SeqCst));
                        Pick::Account(for_helpers::account(Agent::Claude, n, format!("/h/.claude-profile-{n}").into()))
                    });
                    match p {
                        Pick::Account(a) => a.number,
                        Pick::NoAccount(_) => 0,
                    }
                })
            };
            let (a, b) = (one(), one());
            vec![a.join().unwrap(), b.join().unwrap()]
        });
        assert_eq!(picked, vec![picked[0]; 2], "{picked:?}");
        assert_eq!(next.load(std::sync::atomic::Ordering::SeqCst), 2, "the second run was not offered the first's account");
    }
}
