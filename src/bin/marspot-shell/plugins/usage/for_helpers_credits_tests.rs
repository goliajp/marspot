use super::*;
use marspot_term::test_env::{EnvGuard, TempDir};

/// The codex usage feed, written now, with one account whose week
/// `used` and credits `balance` were read `age` seconds ago.
fn write_feed(name: &str, age: i64, used: f64, balance: f64) {
    let wallet = format!(r#"{{"enabled":true,"balance":{balance},"spend":"auto","observed_at":{}}}"#, unix_now() - age);
    fixture::write(&[fixture::row(name, age, used, &wallet)]);
}

fn held(hours: f64) -> Want {
    Want::new(Credits::Held, hours, false)
}

/// An account no rule weighed passes only where it is known not to pay
/// for the helper's hours: a fresh week reading with enough left, or a
/// balance of 0.  A stale reading, or a week too short for the hours,
/// is refused, with the setting named where it is held.
#[test]
fn credits_an_unweighed_account_passes_only_where_it_would_not_pay() {
    let dir = TempDir::new("held-on");
    let mut env = EnvGuard::new();
    env.set("HOME", dir.join("home")).set("MARSPOT_STATE_DIR", dir.path());
    fixture::install_cli(&dir.join("home/.codex-profile-2"));
    let on = |want: &Want| held_on(Agent::Codex, 2, None, want);

    write_feed("Codex 2", 2 * 3600, 0.1, 12.0);
    let stale = on(&held(0.5)).expect("a reading two hours old says nothing of credits");
    assert_eq!((stale.number, stale.limit, stale.credits), (2, Limit::Stale, true), "{stale:?}");
    assert!(stale.why.as_deref().is_some_and(|w| w.contains("its last reading is 2 h old")), "{stale:?}");

    write_feed("Codex 2", 60, 0.9, 12.0);
    assert_eq!(on(&held(0.5)), None, "10% left covers half an hour");
    let short = on(&held(20.0)).expect("10% left does not cover twenty hours");
    assert_eq!((short.limit, short.credits), (Limit::UsedUp, true), "{short:?}");
    assert!(short.why.as_deref().is_some_and(|w| w.starts_with("10% of its week is left, under the 13%")), "{short:?}");
    write_feed("Codex 2", 60, 0.97, 12.0);
    assert!(on(&held(0.5)).is_some(), "under the 5% any helper needs");

    write_feed("Codex 2", 60, 0.5, 12.0);
    assert_eq!(on(&held(2.0)), None, "a fresh week with room");

    write_feed("Codex 2", 60, 1.0, 0.0);
    assert_eq!(on(&held(2.0)), None, "no credits to spend, read a minute ago");
    write_feed("Codex 2", 2 * 3600, 1.0, 0.0);
    assert!(on(&held(2.0)).is_some(), "a balance of 0 read two hours ago says nothing of now");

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

    fixture::write(&[fixture::row("Codex", 2 * 3600, 0.1, &fixture::spendable(60))]);
    assert!(run_pick().is_err(), "a stale reading");

    // nothing enforces a run's stop: a week with room does not let it in
    fixture::write(&[fixture::row("Codex", 60, 0.5, &fixture::spendable(60))]);
    let refused = run_pick().expect_err("a run with no stop that is watched, on credits that would pay");
    assert!(refused.contains("no stop before paid credits") && refused.contains("Settings"), "{refused}");
}

/// A run on P2, its week at 94% read a minute ago: a helper would be let
/// in under a stop, but nothing stops a run, so with credits that would
/// pay it is refused and told how to allow them; with a wallet read a
/// minute ago that is switched off, it starts.
#[test]
fn credits_held_run_on_p2_with_week_left_starts_only_where_credits_cannot_pay() {
    use crate::plugins::usage::login_read::signed_in::fixture::log_in;
    let dir = TempDir::new("run-held-week-left");
    let home = dir.join("home");
    let mut env = EnvGuard::new();
    env.set("HOME", &home).set("MARSPOT_STATE_DIR", dir.join("state"));
    let p2 = home.join(".codex-profile-2");
    std::fs::create_dir_all(&p2).unwrap();
    log_in(Agent::Codex, &p2, "p2");
    fixture::install_cli(&p2);
    marspot::settings::set_for_thread(marspot::settings::parse(""));

    fixture::write(&[fixture::row("Codex 2", 60, 0.94, &fixture::spendable(60))]);
    let refused = run_pick().expect_err("a run on P2 with credits that would pay");
    assert!(refused.contains("A helper could run on paid credits there (P2)") && refused.contains("Settings"), "{refused}");

    let off = format!(r#"{{"enabled":false,"balance":12,"spend":"auto","observed_at":{}}}"#, unix_now() - 60);
    fixture::write(&[fixture::row("Codex 2", 60, 0.94, &off)]);
    let picked = run_pick().unwrap_or_else(|r| panic!("{r}"));
    assert_eq!(picked.get("profile").and_then(marspot_peer::json::Value::i64), Some(2), "{}", picked.to_json());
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

/// Each state of a wallet, read at `NOW`: only a fresh wallet says
/// either way, and only one that leaves nothing out says it would pay.
#[test]
fn spendable_table() {
    use crate::plugins::codex::{Spendable, spendable};
    const NOW: i64 = 1_795_000_000;
    let fresh = NOW - 60;
    let stale = NOW - 2 * 3600;
    for (wallet, want) in [
        (format!(r#"{{"enabled":true,"balance":12,"spend":"auto","observed_at":{fresh}}}"#), Spendable::Yes),
        (format!(r#"{{"enabled":true,"balance":0,"unlimited":true,"spend":"auto","observed_at":{fresh}}}"#), Spendable::Yes),
        (format!(r#"{{"enabled":false,"balance":12,"spend":"auto","observed_at":{fresh}}}"#), Spendable::No),
        (format!(r#"{{"enabled":true,"balance":12,"spend":"asks","observed_at":{fresh}}}"#), Spendable::No),
        (format!(r#"{{"enabled":true,"balance":12,"spend":"off","observed_at":{fresh}}}"#), Spendable::No),
        (format!(r#"{{"enabled":true,"balance":0,"spend":"auto","observed_at":{fresh}}}"#), Spendable::No),
        (format!(r#"{{"enabled":true,"balance":12,"spend":"auto","cap":{{"reached":true}},"observed_at":{fresh}}}"#), Spendable::No),
        (format!(r#"{{"enabled":true,"balance":12,"spend":"auto","cap":{{"remaining_percent":0}},"observed_at":{fresh}}}"#), Spendable::No),
        (format!(r#"{{"balance":12,"spend":"auto","observed_at":{fresh}}}"#), Spendable::Unknown),
        (format!(r#"{{"enabled":true,"balance":12,"observed_at":{fresh}}}"#), Spendable::Unknown),
        (format!(r#"{{"enabled":true,"spend":"auto","observed_at":{fresh}}}"#), Spendable::Unknown),
        (r#"{"enabled":true,"balance":12,"spend":"auto"}"#.to_string(), Spendable::Unknown),
        (format!(r#"{{"enabled":true,"balance":0,"spend":"auto","observed_at":{stale}}}"#), Spendable::Unknown),
        (format!(r#"{{"enabled":false,"balance":12,"spend":"auto","observed_at":{stale}}}"#), Spendable::Unknown),
        ("null".to_string(), Spendable::Unknown),
    ] {
        let v = marspot_peer::json::parse(&wallet).unwrap();
        assert_eq!(spendable(Some(&v), NOW), want, "{wallet}");
    }
    assert_eq!(spendable(None, NOW), Spendable::Unknown, "no credits object");
}

/// A sandbox home with `profiles` codex accounts logged in (none: the
/// default home alone), the setting unset.
fn codex_world(tag: &str, profiles: &[u8]) -> (TempDir, EnvGuard) {
    use crate::plugins::usage::login_read::signed_in::fixture::log_in;
    let dir = TempDir::new(tag);
    let home = dir.join("home");
    let mut env = EnvGuard::new();
    env.set("HOME", &home).set("MARSPOT_STATE_DIR", dir.join("state"));
    std::fs::create_dir_all(home.join(".codex")).unwrap();
    fixture::install_cli(&home.join(".codex"));
    for n in profiles {
        let p = home.join(format!(".codex-profile-{n}"));
        std::fs::create_dir_all(&p).unwrap();
        log_in(Agent::Codex, &p, &format!("p{n}"));
        fixture::install_cli(&p);
    }
    marspot::settings::set_for_thread(marspot::settings::parse(""));
    (dir, env)
}

fn held_pick() -> crate::plugins::usage::for_helpers::Pick {
    crate::plugins::usage::for_helpers::pick_account(Agent::Codex, None, Want::new(Credits::Held, 0.5, false))
}

fn number(p: &crate::plugins::usage::for_helpers::Pick) -> Option<u8> {
    match p {
        crate::plugins::usage::for_helpers::Pick::Account(a) => Some(a.number),
        crate::plugins::usage::for_helpers::Pick::NoAccount(_) => None,
    }
}

fn refusal(p: crate::plugins::usage::for_helpers::Pick) -> String {
    match p {
        crate::plugins::usage::for_helpers::Pick::NoAccount(r) => crate::plugins::usage::for_helpers::no_account_text("codex", None, &r),
        crate::plugins::usage::for_helpers::Pick::Account(a) => panic!("started on {}", a.number),
    }
}

/// With no model named, P1's week used up (its credits switched off) and
/// no row for P2, the rule would take P2 as an account it has not read:
/// a held helper is refused instead, with P2 named.
#[test]
fn held_helper_two_profiles_one_without_a_row_is_not_placed_there() {
    let _w = codex_world("held-no-row", &[1, 2]);
    let off = format!(r#"{{"enabled":false,"balance":12,"spend":"auto","observed_at":{}}}"#, unix_now() - 60);
    fixture::write(&[fixture::row("Codex 1", 60, 1.0, &off)]);
    for _ in 0..4 {
        let why = refusal(held_pick());
        assert!(why.contains("A helper could run on paid credits there (P2)"), "{why}");
    }
}

/// The only home, its week used up, with a wallet read a minute ago that
/// cannot pay: the helper starts.
#[test]
fn held_helper_default_home_week_used_no_wallet_fresh_starts() {
    let _w = codex_world("held-no-wallet", &[]);
    let off = format!(r#"{{"enabled":false,"balance":12,"spend":"auto","observed_at":{}}}"#, unix_now() - 60);
    fixture::write(&[fixture::row("Codex", 60, 1.0, &off)]);
    assert_eq!(number(&held_pick()), Some(0));
}

/// The same with the wallet read two hours ago: it may have been topped
/// up since, so the helper is refused, told how old the reading is and
/// how to allow credits.
#[test]
fn held_helper_default_home_week_used_wallet_stale_is_refused_with_hint() {
    let _w = codex_world("held-wallet-stale", &[]);
    let off = format!(r#"{{"enabled":false,"balance":12,"spend":"auto","observed_at":{}}}"#, unix_now() - 2 * 3600);
    fixture::write(&[fixture::row("Codex", 60, 1.0, &off)]);
    let why = refusal(held_pick());
    assert!(why.contains("its credits' last reading is 2 h old"), "{why}");
    assert!(why.contains("A helper could run on paid credits there (default)") && why.contains("Settings"), "{why}");
}

/// The same with a wallet that would pay.
#[test]
fn held_helper_default_home_week_used_wallet_spendable_is_refused_with_hint() {
    let _w = codex_world("held-wallet-spendable", &[]);
    fixture::write(&[fixture::row("Codex", 60, 1.0, &fixture::spendable(60))]);
    let why = refusal(held_pick());
    assert!(why.contains("its week is used up; its credits would pay for the helper"), "{why}");
    assert!(why.contains("A helper could run on paid credits there (default)") && why.contains("Settings"), "{why}");
}

/// A feed written a minute ago whose row for P2 was last read two hours
/// ago: the row's own time counts, so the week there is too old to say.
#[test]
fn held_helper_row_unread_under_new_generated_at_is_refused() {
    let _w = codex_world("held-old-row", &[2]);
    fixture::write(&[fixture::row("Codex 2", 2 * 3600, 0.1, &fixture::spendable(60))]);
    let why = refusal(held_pick());
    assert!(why.contains("its last reading is 2 h old") && why.contains("(P2)"), "{why}");
}

/// Every numbered account would pay: the helper is refused with each
/// named, and is not put on the default home instead, though its week
/// has room.
#[test]
fn held_helper_all_profiles_would_pay_is_refused_with_hint_not_default_home() {
    let _w = codex_world("held-all-pay", &[1, 2]);
    let wallet = fixture::spendable(60);
    fixture::write(&[fixture::row("Codex", 60, 0.1, &wallet), fixture::row("Codex 1", 60, 1.0, &wallet), fixture::row("Codex 2", 60, 1.0, &wallet)]);
    let why = refusal(held_pick());
    assert!(why.contains("A helper could run on paid credits there (P1, P2)") && why.contains("Settings"), "{why}");
}

/// An account whose home has no CLI of codex's own installer (a codex
/// from brew or npm) is never read by the usage collector: with no
/// reading of P2, the refusal says marspot cannot read it, never that it
/// has not been read yet, and how a person lets a helper start there.
#[test]
fn held_helper_unpollable_home_says_its_usage_cannot_be_read() {
    let (dir, _env) = codex_world("held-unpollable", &[2]);
    let cli = dir.join("home/.codex-profile-2/packages");
    std::fs::remove_dir_all(&cli).unwrap();
    fixture::write(&[fixture::row("Codex 1", 60, 0.1, &fixture::spendable(60))]);
    let r = held_on(Agent::Codex, 2, None, &held(0.5)).expect("an unread account may pay");
    assert_eq!((r.limit, r.credits), (Limit::Unreadable, true), "{r:?}");
    let why = refusal(held_pick());
    assert!(why.contains("marspot cannot read this account's usage") && !why.contains("not been read yet"), "{why}");
    assert!(why.contains("Marspot cannot read the usage of P2") && why.contains("\"Last resort\" or \"Unlimited\" for \"Codex paid credits\""), "{why}");
    assert!(why.contains("do not change the setting yourself") && !why.contains("could run on paid credits there"), "{why}");

    fixture::install_cli(&dir.join("home/.codex-profile-2"));
    let why = refusal(held_pick());
    assert!(why.contains("it has not been read yet") && why.contains("A helper could run on paid credits there (P2)"), "{why}");
}
