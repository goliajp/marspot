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
    Want { credits: Credits::Held, ..Want::new(hours, false) }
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

/// Work that never spends credits (`marspot-peer run`) is refused on the
/// only home where a helper would pay with them, and not told of a
/// setting that would not change that.
#[test]
fn credits_a_run_on_the_only_home_is_refused_where_it_would_pay() {
    use marspot_peer::control::AccountPickArgs;
    let dir = TempDir::new("run-default-credits");
    let home = dir.join("home");
    let mut env = EnvGuard::new();
    env.set("HOME", &home).set("MARSPOT_STATE_DIR", dir.join("state"));
    std::fs::create_dir_all(home.join(".codex")).unwrap();
    let args = AccountPickArgs { agent: "codex".into(), model: "gpt-6-astra".into(), stop_at: None, batch: None, ppid: None };

    write_feed("Codex", 60, 1.0, 12.0);
    let refused = crate::plugins::usage::for_runs::pick(&args).expect_err("the default home pays with credits").message;
    assert!(refused.contains("default at") && refused.contains("its week is used up"), "{refused}");
    assert!(!refused.contains("Settings"), "{refused}");

    write_feed("Codex", 2 * 3600, 0.1, 12.0);
    assert!(crate::plugins::usage::for_runs::pick(&args).is_err(), "a stale reading");

    write_feed("Codex", 60, 0.5, 12.0);
    let picked = crate::plugins::usage::for_runs::pick(&args).unwrap_or_else(|r| panic!("{}", r.message));
    assert_eq!(picked.get("profile").and_then(marspot_peer::json::Value::i64), Some(0), "{}", picked.to_json());
}
