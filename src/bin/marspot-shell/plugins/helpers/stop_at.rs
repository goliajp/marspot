//! A helper's stop on its model's reading: once the reading of its model
//! on the account it runs on gets to the stop it was started with, it is
//! stopped as a spent budget is, and its parent is told why with its
//! result.  The feeds are read on the worker's clock, once every
//! [`CHECK_MS`] while such a helper is at work, and not at all while
//! none is.

use marspot_term::id_hash::IdSet;
use std::sync::Arc;

use super::notify::Stop;
use super::table::{Helper, Table};
use super::work::Job;
use super::{Shared, launch};
use crate::plugins::usage::for_helpers;

/// How often the readings are looked at; the feeds are written every
/// few minutes, so a look more often finds nothing new.
pub(super) const CHECK_MS: u64 = 60_000;

/// The helpers with a stop that are at work: given their task, not
/// being closed.
fn watched<'a>(t: &'a Table, closing: &'a IdSet<u64>) -> impl Iterator<Item = &'a Helper> {
    t.map.values().filter(|h| h.started.stop_at.is_some() && h.delivered_ms.is_some() && !closing.contains(&h.sid))
}

/// When the next look is due (ms after the epoch), the last one having
/// been at `last_ms`; None while no helper has a stop.
pub(super) fn next_ms(t: &Table, closing: &IdSet<u64>, last_ms: u64) -> Option<u64> {
    watched(t, closing).next().map(|_| last_ms + CHECK_MS)
}

/// The account number an account label names: `P3` is 3, `default` 0.
pub(super) fn number(label: &str) -> Option<u8> {
    if label == "default" {
        return Some(0);
    }
    label.strip_prefix('P')?.parse().ok()
}

/// Whether a reading `r` (0 to 1) is at a stop of `stop` percent.
pub(super) fn at_stop(r: f64, stop: u8) -> bool {
    r * 100.0 >= f64::from(stop) - 1e-9
}

/// Read each watched helper's reading, and the stop jobs of those at
/// their stop, each counted as closing with the reason kept for its
/// notice.  Reads the feeds: on the worker only.
pub(super) fn check(s: &Arc<Shared>) -> Vec<Job> {
    let t = s.table();
    let closing = s.lock().closing.clone();
    let mut due = Vec::new();
    for h in watched(&t, &closing) {
        let (Some(stop), Some(n)) = (h.started.stop_at, number(&h.account)) else { continue };
        let Some(r) = for_helpers::reading_now(launch::agent_of(h.started.agent), n, &h.started.model) else { continue };
        if at_stop(r, stop) {
            let why = format!("{} on account {} read {:.0}%, the stop it was started with is {stop}%.", h.started.model, h.account, r * 100.0);
            due.push((h.sid, why));
        }
    }
    let mut st = s.lock();
    // a reason whose helper went before it was told is not kept
    st.stop_at_why.retain(|sid, _| t.map.contains_key(sid));
    let mut jobs = Vec::new();
    for (sid, why) in due {
        if st.closing.insert(sid) {
            marspot::lx_info!("helpers.stop_at_due", &format!("sid={sid}: {why}"));
            st.stop_at_why.insert(sid, why);
            jobs.push(Job::Stopped { sid, stop: Stop::AtLimit, by_screen: false });
        }
    }
    jobs
}

/// Why helper `sid` was stopped at its limit, once.
pub(super) fn take_why(s: &Shared, sid: u64) -> Option<String> {
    s.lock().stop_at_why.remove(&sid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::table::{Event, Started};
    use super::super::tests::{shared_at, started, temp};
    use super::super::{records, timers};
    use marspot_peer::control::AgentKind;

    #[test]
    fn helpers_stop_at_reads_account_labels_and_compares_in_percent() {
        assert_eq!((number("P3"), number("default"), number("x")), (Some(3), Some(0), None));
        assert!(at_stop(0.95, 95) && at_stop(0.951, 95) && !at_stop(0.94, 95));
    }

    /// A codex helper whose account's week reads 97% against a stop of
    /// 95% is stopped once its reading is looked at, with the reason
    /// kept for its notice; one with a stop of 98% keeps working, and a
    /// helper with no stop is never looked at.
    #[test]
    fn helpers_a_helper_at_its_stop_is_stopped_with_the_reason() {
        let mut sb = marspot_term::test_env::sandbox_state_dir();
        let home = marspot_term::test_env::TempDir::new("stop-at-home");
        sb.env.set("HOME", home.path());
        let at = crate::plugins::usage::iso_utc(crate::plugins::claudecode::rooms::unix_now());
        let feed = format!(
            r#"{{"generated_at":"{at}","accounts":[{{"name":"Codex 2","email":"b@example.jp","status":"allowed","utilization_5h":null,"utilization_7d":0.97,"reset_7d":4102444800,"model_limits":[]}}]}}"#
        );
        std::fs::create_dir_all(sb.path().join("usage")).unwrap();
        std::fs::write(sb.path().join("usage/codex-usage.json"), feed).unwrap();

        let dir = temp("stop-at");
        let (s, _rx) = shared_at(&dir);
        let with = |stop| Started { model: "gpt-5.5".into(), stop_at: stop, ..started(10, "claude", AgentKind::Codex) };
        let now = records::now_ms();
        for (sid, stop) in [(1, Some(95)), (2, Some(98)), (3, None)] {
            s.record(sid, Event::started(with(stop)));
            s.record(sid, Event::TaskDelivered);
        }
        let jobs = timers::due_jobs(&s, s.epoch(), now, |_| false);
        assert!(matches!(jobs.as_slice(), [Job::StopAt]), "the first look is due at once");
        assert!(timers::due_jobs(&s, s.epoch(), now + 1, |_| false).is_empty(), "the next a minute on");
        let stopped = check(&s);
        assert!(matches!(stopped.as_slice(), [Job::Stopped { sid: 1, stop: Stop::AtLimit, .. }]), "{:?}", stopped.iter().map(Job::name).collect::<Vec<_>>());
        let why = take_why(&s, 1).unwrap();
        assert!(why.contains("read 97%") && why.contains("95%"), "{why}");
        assert!(check(&s).is_empty(), "a helper being closed is not stopped twice");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A codex helper on the default home, started with no model named,
    /// is stopped at its stop as one on a numbered account is: the
    /// feed's `Codex` row is that home's.
    #[test]
    fn helpers_a_helper_on_the_default_home_is_stopped_at_its_stop() {
        let mut sb = marspot_term::test_env::sandbox_state_dir();
        let home = marspot_term::test_env::TempDir::new("stop-at-default-home");
        sb.env.set("HOME", home.path());
        let at = crate::plugins::usage::iso_utc(crate::plugins::claudecode::rooms::unix_now());
        let feed = format!(r#"{{"generated_at":"{at}","accounts":[{{"name":"Codex","status":"allowed","utilization_7d":0.97,"reset_7d":4102444800,"collected_at":"{at}","model_limits":[]}}]}}"#);
        std::fs::create_dir_all(sb.path().join("usage")).unwrap();
        std::fs::write(sb.path().join("usage/codex-usage.json"), feed).unwrap();

        let dir = temp("stop-at-default");
        let (s, _rx) = shared_at(&dir);
        s.record(1, Event::started(Started { account: "default".into(), stop_at: Some(95), ..started(10, "claude", AgentKind::Codex) }));
        s.record(1, Event::TaskDelivered);
        let stopped = check(&s);
        assert!(matches!(stopped.as_slice(), [Job::Stopped { sid: 1, stop: Stop::AtLimit, .. }]), "{:?}", stopped.iter().map(Job::name).collect::<Vec<_>>());
        assert!(take_why(&s, 1).is_some_and(|w| w.contains("account default read 97%")));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
