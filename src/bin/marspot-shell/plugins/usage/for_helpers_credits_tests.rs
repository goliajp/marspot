use super::*;
use marspot_term::test_env::{EnvGuard, TempDir};

/// The codex usage feed with one account, read `age` seconds ago, its
/// week `used` and its credits `balance`.
fn write_feed(name: &str, age: i64, used: f64, balance: f64) {
    let feed = marspot::cc_usage::own_codex_feed_path();
    std::fs::create_dir_all(feed.parent().unwrap()).unwrap();
    let at = crate::plugins::usage::iso_utc(unix_now() - age);
    std::fs::write(&feed, format!(r#"{{"generated_at":"{at}","accounts":[{{"name":"{name}","status":"allowed","utilization_7d":{used},"reset_7d":99999999999,"credits":{{"enabled":true,"balance":{balance},"spend":"auto"}}}}]}}"#)).unwrap();
}

fn held(hours: f64) -> Want {
    Want { credits: Credits::Held, ..Want::new(Credits::Held, hours, false) }
}

/// An account no rule weighed passes only where it is known not to pay
/// for the helper's hours: a fresh week reading with enough left, or a
/// balance of 0.  A stale reading, or a week too short for the hours,
/// is refused, with the setting named where it is held.
#[test]
fn credits_an_unweighed_account_passes_only_where_it_would_not_pay() {
    let dir = TempDir::new("held-on");
    let mut env = EnvGuard::new();
    env.set("MARSPOT_STATE_DIR", dir.path());
    let on = |want: &Want| held_on(Agent::Codex, 2, None, want);

    write_feed("Codex 2", 2 * 3600, 0.1, 12.0);
    let stale = on(&held(0.5)).expect("a feed two hours old says nothing of credits");
    assert_eq!((stale.number, stale.limit, stale.credits), (2, Limit::Stale, true), "{stale:?}");
    assert!(stale.why.as_deref().is_some_and(|w| w.contains("120 min ago")), "{stale:?}");

    write_feed("Codex 2", 60, 0.9, 12.0);
    assert_eq!(on(&held(0.5)), None, "10% left covers half an hour");
    let short = on(&held(20.0)).expect("10% left does not cover twenty hours");
    assert_eq!((short.limit, short.credits), (Limit::UsedUp, true), "{short:?}");
    assert!(short.why.as_deref().is_some_and(|w| w.starts_with("10% of its week is left, under the 13%")), "{short:?}");
    write_feed("Codex 2", 60, 0.97, 12.0);
    assert!(on(&held(0.5)).is_some(), "under the 5% any helper needs");

    write_feed("Codex 2", 60, 0.5, 12.0);
    assert_eq!(on(&held(2.0)), None, "a fresh week with room");

    for age in [60, 2 * 3600] {
        write_feed("Codex 2", age, 1.0, 0.0);
        assert_eq!(on(&held(2.0)), None, "no credits to spend, read {age} s ago");
    }

    write_feed("Codex 1", 60, 0.1, 12.0);
    let unread = on(&held(0.5)).expect("no reading of P2");
    assert_eq!(unread.limit, Limit::Unread, "{unread:?}");

    write_feed("Codex 2", 60, 1.0, 12.0);
    assert_eq!(on(&Want { credits: Credits::Allowed, ..held(0.5) }), None, "a person chose credits");
    assert_eq!(held_on(Agent::Claude, 2, None, &held(0.5)), None, "only codex spends credits by itself");
}

fn run_args() -> marspot_peer::control::AccountPickArgs {
    marspot_peer::control::AccountPickArgs { agent: "codex".into(), model: "gpt-6-astra".into(), stop_at: None, batch: None, ppid: None }
}

fn run_pick() -> Result<marspot_peer::json::Value, String> {
    crate::plugins::usage::for_runs::pick(&run_args()).map_err(|r| r.message)
}

/// A run (`marspot-peer run`) goes by the setting as a helper does: with
/// it unset, the only home, whose week is used up and whose credits
/// would pay, refuses the run and says how to allow credits.
#[test]
fn run_held_spendable_refused_with_hint() {
    let dir = TempDir::new("run-held-credits");
    let home = dir.join("home");
    let mut env = EnvGuard::new();
    env.set("HOME", &home).set("MARSPOT_STATE_DIR", dir.join("state"));
    std::fs::create_dir_all(home.join(".codex")).unwrap();
    marspot::settings::set_for_thread(marspot::settings::parse(""));

    fixture::write(&[fixture::row("Codex", 60, 1.0, &fixture::spendable(60))]);
    let refused = run_pick().expect_err("the default home pays with credits");
    assert!(refused.contains("default at") && refused.contains("its week is used up"), "{refused}");
    assert!(refused.contains("A helper could run on paid credits there (default)") && refused.contains("Settings"), "{refused}");

    fixture::write(&[fixture::row("Codex", 60, 0.5, &fixture::spendable(60))]);
    let picked = run_pick().unwrap_or_else(|r| panic!("{r}"));
    assert_eq!(picked.get("profile").and_then(marspot_peer::json::Value::i64), Some(0), "{}", picked.to_json());
}

/// Once a person chose credits, a run starts on the only home though
/// its credits would pay.
#[test]
fn run_allowed_spendable_starts() {
    let dir = TempDir::new("run-allowed-credits");
    let home = dir.join("home");
    let mut env = EnvGuard::new();
    env.set("HOME", &home).set("MARSPOT_STATE_DIR", dir.join("state"));
    std::fs::create_dir_all(home.join(".codex")).unwrap();
    fixture::write(&[fixture::row("Codex", 60, 1.0, &fixture::spendable(60))]);
    for line in ["sched.credits = last-chosen\n", "sched.credits = free\n"] {
        marspot::settings::set_for_thread(marspot::settings::parse(line));
        let picked = run_pick().unwrap_or_else(|r| panic!("{line:?}: {r}"));
        assert_eq!(picked.get("profile").and_then(marspot_peer::json::Value::i64), Some(0), "{line:?}");
    }
}

/// Credits a person allowed let a run start where it would pay, but a
/// run is never placed on them: where every account's week is used up
/// it is refused, where a helper would go on credits.
#[test]
fn run_allowed_no_plan_account_is_not_placed_on_credits() {
    use crate::plugins::usage::for_helpers::{Pick, pick_account};
    use crate::plugins::usage::login_read::signed_in::fixture::log_in;
    let dir = TempDir::new("run-no-plan");
    let home = dir.join("home");
    let mut env = EnvGuard::new();
    env.set("HOME", &home).set("MARSPOT_STATE_DIR", dir.join("state"));
    for n in [1, 2] {
        let p = home.join(format!(".codex-profile-{n}"));
        std::fs::create_dir_all(&p).unwrap();
        log_in(Agent::Codex, &p, &format!("p{n}"));
    }
    marspot::settings::set_for_thread(marspot::settings::parse("sched.credits = free\n"));
    fixture::write(&[fixture::row("Codex 1", 60, 1.0, &fixture::spendable(60)), fixture::row("Codex 2", 60, 1.0, &fixture::spendable(60))]);
    let refused = run_pick().expect_err("a run went on credits");
    assert!(refused.contains("P1") && refused.contains("P2"), "{refused}");
    let helper = pick_account(Agent::Codex, Some("gpt-6-astra"), Want::new(Credits::Allowed, 0.5, true));
    assert!(matches!(helper, Pick::Account(_)), "a helper the person allowed goes on credits there: {helper:?}");
}
