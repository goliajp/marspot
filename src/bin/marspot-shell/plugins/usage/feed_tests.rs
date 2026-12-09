use super::super::feed_load::load;
use marspot_usage_claude::reading::{KEEP_SECS, PAST_RESET_KEEP_SECS};
use super::*;

const NOW: i64 = 1_794_290_114; // 2026-11-10T05:55:14Z

fn sample() -> Account {
    let mut fable = Window::new(0.91, Some(1_794_538_799), NOW - 6);
    fable.severity = Some("critical".into());
    fable.is_active = Some(false);
    Account {
        name: "Claude 1".into(),
        email: "a@b".into(),
        tier: "default_claude_max_20x".into(),
        seven_day: Some(Window::new(0.42, Some(1_794_538_799), NOW - 6)),
        models: vec![ModelWindow { label: "Fable".into(), minutes: Some(WEEK_MINUTES), window: fable }],
        credits: Some(Credits {
            enabled: Some(false),
            used: Some(0.0),
            utilization: Some(0.0),
            disabled_reason: Some("user_disabled".into()),
            ..Credits::default()
        }),
        last_read: NOW - 6,
        credits_seen: NOW - 6,
        account_id: Some("acct-1".into()),
        read: ReadState::Ok,
        next_read_at: Some(NOW + 300),
        ..Account::default()
    }
}

/// What a restart reads back: everything but the address, which the
/// feed does not carry.
fn without_email(a: &Account) -> Account {
    Account { email: String::new(), ..a.clone() }
}

#[test]
fn times_are_written_the_way_the_reader_parses_them() {
    assert_eq!(iso_utc(0), "1970-01-01T00:00:00+00:00");
    assert_eq!(iso_utc(NOW), "2026-11-10T05:55:14+00:00");
    assert_eq!(iso_utc(1_709_164_800), "2024-02-29T00:00:00+00:00");
    for t in [0, NOW, 1_709_164_800, 1_784_423_639] {
        assert_eq!(marspot::cc_usage::parse_iso_utc(iso_utc(t)), Some(t));
    }
}

#[test]
fn the_written_feed_has_the_schema_keys_in_order() {
    let body = render(&[sample()], NOW);
    assert_eq!(
        body,
        concat!(
            r#"{"version":1,"generated_at":"2026-11-10T05:55:14+00:00","accounts":[{"name":"Claude 1","#,
            r#""profile":1,"account_id":"acct-1","#,
            r#""status":"allowed","utilization_5h":null,"utilization_7d":0.42,"reset_5h":null,"#,
            r#""reset_7d":1794538799,"model_limits":[{"label":"Fable","utilization":0.91,"#,
            r#""reset":1794538799,"window_minutes":10080,"severity":"critical","is_active":false,"as_of":"2026-11-10T05:55:08+00:00"}],"#,
            r#""credits":{"enabled":false,"unlimited":null,"balance":null,"used":0,"limit":null,"#,
            r#""utilization":0,"disabled_reason":"user_disabled","#,
            r#""unit":null,"observed_at":null,"spend":null,"spending":null,"#,
            r#""spent_24h":null,"rate_per_h":null,"lots":null,"expiry_source":null,"cap":null,"#,
            r#""unexplained_drops":null},"tier":"default_claude_max_20x","#,
            r#""collection":{"status":"ok","until":null,"cli_renew":null},"#,
            r#""collected_at":"2026-11-10T05:55:08+00:00","as_of_5h":null,"as_of_7d":"2026-11-10T05:55:08+00:00","#,
            r#""next_read_at":"2026-11-10T06:00:14+00:00","#,
            r#""stored_resets":null,"#,
            r#""login":{"expires_at":null,"access_expires_at":null,"last_refresh":null,"logged_in":null,"read_at":null}}]}"#
        )
    );
}

#[test]
fn the_written_feed_reads_back_through_the_readers_parser() {
    let mut second = sample();
    second.name = "Claude 2".into();
    second.email = "c@d".into();
    second.tier = "default_claude_max_5x".into();
    second.five_hour = Some(Window::new(1.0, Some(NOW + 600), NOW - 6));
    second.models[0].window.seen = NOW - 3_600;
    let u = marspot::cc_usage::parse(&render(&[sample(), second], NOW)).expect("parses");
    assert_eq!(u.generated_at, NOW);
    let a = &u.accounts[0];
    assert_eq!((a.name.as_str(), a.email.as_str(), a.status.as_str()), ("Claude 1", "", "allowed"), "no address");
    assert_eq!((a.util_5h, a.reset_5h), (None, None), "a missing 5h window is null, which reads as none");
    assert_eq!((a.util_7d, a.reset_7d), (Some(0.42), Some(1_794_538_799)));
    assert_eq!(a.model_limits.len(), 1);
    assert_eq!(a.model_limits[0].label, "Fable");
    assert_eq!(a.model_limits[0].util, Some(0.91));
    assert_eq!(a.model_limits[0].reset, Some(1_794_538_799));
    assert_eq!(a.tier, "default_claude_max_20x");
    assert_eq!(a.collected_at, NOW - 6);
    assert_eq!(a.limits_as_of, None, "the model window was read with the row");

    let b = &u.accounts[1];
    assert_eq!(b.status, "rejected", "a full window refuses the account");
    assert_eq!((b.util_5h, b.reset_5h), (Some(1.0), Some(NOW + 600)));
    assert_eq!(b.limits_as_of, Some(NOW - 3_600), "an older model window says how old");
}

#[test]
fn a_codex_row_reads_back_through_the_codex_parser() {
    let a = Account {
        name: "Codex 1".into(),
        email: "a@b".into(),
        tier: "pro".into(),
        limit_reached: true,
        seven_day: Some(Window::new(0.5, Some(1_794_427_376), NOW)),
        last_read: NOW,
        ..Account::default()
    };
    let u = marspot::cc_usage::parse_codex(&render(&[a], NOW)).expect("parses");
    let row = &u.accounts[0];
    assert_eq!((row.name.as_str(), row.status.as_str()), ("Codex 1", "rejected"));
    assert_eq!(row.windows.len(), 1);
    assert_eq!((row.windows[0].util, row.windows[0].reset), (Some(0.5), Some(1_794_427_376)));
}

#[test]
fn a_restart_reloads_the_last_observations_from_the_feed() {
    let mut stale_models = sample();
    stale_models.models[0].window.seen = NOW - 3_600;
    let mut refused = sample();
    refused.email = "c@d".into();
    refused.auth = Auth::LoggedOut;
    let mut codex = sample();
    codex.email = "e@f".into();
    codex.limit_reached = true;
    let held = vec![sample(), stale_models, refused, codex];
    assert_eq!(load(&render(&held, NOW)), held.iter().map(without_email).collect::<Vec<_>>());
    assert!(load("not json").is_empty());
}

#[test]
fn a_model_window_of_unknown_length_stays_unknown_through_a_restart() {
    let mut unknown = sample();
    unknown.models[0].minutes = None;
    let body = render(std::slice::from_ref(&unknown), NOW);
    assert!(body.contains(r#""window_minutes":null"#), "{body}");
    let again = render(&load(&body), NOW);
    assert_eq!(load(&again)[0].models[0].minutes, None);
    assert!(again.contains(r#""window_minutes":null"#), "{again}");
    assert!(!again.contains("10080"), "{again}");

    let mut day = sample();
    day.models[0].minutes = Some(1_440);
    let again = render(&load(&render(std::slice::from_ref(&day), NOW)), NOW);
    assert_eq!(load(&again)[0].models[0].minutes, Some(1_440));
    assert!(again.contains(r#""window_minutes":1440"#), "{again}");

    let absent = body.replace(r#""window_minutes":null,"#, "");
    assert!(!absent.contains("window_minutes"), "{absent}");
    let again = render(&load(&absent), NOW);
    assert_eq!(load(&again)[0].models[0].minutes, None);
    assert!(again.contains(r#""window_minutes":null"#), "{again}");
}

/// A window of unknown length read back from the feed is the window a
/// later read of its label carries, whatever length that says: the
/// read replaces it, and a known length is not forgotten for an unknown
/// one.  Two known lengths under one label are two windows.
#[test]
fn a_model_window_of_unknown_length_is_replaced_by_a_read_of_its_label() {
    let later = NOW + 600;
    let read = |minutes| Reading { models: vec![ModelWindow { label: "Fable".into(), minutes, window: Window::new(0.5, None, later) }], ..Reading::default() };
    let held = |minutes| {
        let mut a = sample();
        a.models[0].minutes = minutes;
        load(&render(std::slice::from_ref(&a), NOW)).remove(0)
    };
    let cases = [
        ("unknown, then known", None, Some(WEEK_MINUTES), vec![Some(WEEK_MINUTES)]),
        ("known, then unknown", Some(WEEK_MINUTES), None, vec![Some(WEEK_MINUTES)]),
        ("unknown, then unknown", None, None, vec![None]),
        ("two known lengths", Some(WEEK_MINUTES), Some(300), vec![Some(WEEK_MINUTES), Some(300)]),
    ];
    for (why, before, now, lengths) in cases {
        let mut a = held(before);
        a.absorb(read(now), later);
        assert_eq!(a.models.iter().map(|m| m.minutes).collect::<Vec<_>>(), lengths, "{why}");
        let fresh = a.models.iter().find(|m| m.minutes == now.or(before)).unwrap();
        assert_eq!((fresh.window.util, fresh.window.seen), (0.5, later), "{why}");
    }
}

/// An account that was asked and never read has a row: every number
/// null and the collection state that says why.  marspot's own readers
/// take such a row as no row, so no chooser reads its blanks as an
/// account with everything left.  An account nobody asked has none.
#[test]
fn an_account_asked_and_never_read_has_a_row_of_nulls_with_its_state() {
    let unasked = Account { name: "Claude 3".into(), email: "x@y".into(), ..Account::default() };
    assert_eq!(load(&render(std::slice::from_ref(&unasked), NOW)), Vec::new());
    let states = [
        (ReadState::TokenExpired(Renew::Pending), "token_expired"),
        (ReadState::RateLimited(NOW + 600), "rate_limited"),
        (ReadState::Unreachable, "unreachable"),
        (ReadState::AuthFailed, "auth_failed"),
    ];
    for (state, word) in states {
        let a = Account { read: state, next_read_at: Some(NOW + 300), ..unasked.clone() };
        let body = render(std::slice::from_ref(&a), NOW);
        let v = marspot_peer::json::parse(&body).unwrap();
        let row = &v.get("accounts").unwrap().arr()[0];
        assert_eq!(row.str_at("status"), Some("unknown"), "{body}");
        assert_eq!(row.at(&["collection", "status"]).and_then(|s| s.str()), Some(word));
        for key in ["utilization_5h", "utilization_7d", "reset_5h", "reset_7d", "credits", "collected_at", "as_of_7d"] {
            assert_eq!(row.get(key), Some(&marspot_peer::json::Value::Null), "{word}: {key}");
        }
        assert!(!body.contains("x@y"));
        let back = load(&body);
        assert_eq!((back.len(), back[0].last_read, back[0].read.clone()), (1, 0, a.read.clone()));
        assert!(marspot::cc_usage::parse(&body).is_none(), "marspot's reader sees no row");
        assert!(marspot::cc_usage::parse_codex(&body).is_none());
    }
    let refused = Account { auth: Auth::LoggedOut, read: ReadState::AuthFailed, ..unasked };
    let u = marspot::cc_usage::parse(&render(&[refused], NOW)).expect("one row");
    assert_eq!(u.accounts[0].status, "auth_error");
}

/// A read that did not carry the week (a plan not metered weekly)
/// leaves the held week with its own read time: the feed, a restart and
/// marspot's reader all see that it is older than `collected_at`.
#[test]
fn a_window_a_read_did_not_carry_keeps_its_own_read_time() {
    let mut a = sample();
    let later = NOW + 600;
    a.absorb(Reading { five_hour: Some(Window::new(0.2, Some(later + 3_600), later)), ..Reading::default() }, later);
    let body = render(std::slice::from_ref(&a), later);
    assert!(body.contains(&format!(r#""collected_at":"{}""#, iso_utc(later))), "{body}");
    assert!(body.contains(&format!(r#""as_of_5h":"{}","as_of_7d":"{}""#, iso_utc(later), iso_utc(NOW - 6))), "{body}");
    let back = &load(&body)[0];
    assert_eq!((back.seven_day.as_ref().map(|w| w.seen), back.five_hour.as_ref().map(|w| w.seen)), (Some(NOW - 6), Some(later)));
    assert_eq!(back.models[0].window.seen, NOW - 6);
    let row = &marspot::cc_usage::parse(&body).expect("one row").accounts[0];
    assert_eq!((row.collected_at, row.seen_7d(), row.seen_5h()), (later, NOW - 6, later));
    // a row from before per-window times stands for all of them
    let old = body.replace(&format!(r#""as_of_5h":"{}","as_of_7d":"{}","#, iso_utc(later), iso_utc(NOW - 6)), "");
    let row = &marspot::cc_usage::parse(&old).expect("one row").accounts[0];
    assert_eq!((row.as_of_7d, row.seen_7d()), (None, later));
}

#[test]
fn a_failed_pass_keeps_the_numbers_and_a_good_one_replaces_them() {
    let mut a = sample();
    let before = a.clone();
    a.expire(NOW + 300);
    assert_eq!(a, before, "five minutes on, nothing has been read and nothing is dropped");

    let later = NOW + 300;
    a.absorb(
        Reading { seven_day: Some(Window::new(0.5, Some(1_794_538_799), later)), ..Reading::default() },
        later,
    );
    assert_eq!(a.seven_day.as_ref().map(|w| (w.util, w.seen)), Some((0.5, later)));
    assert_eq!(a.models, before.models, "a window the read did not carry stays");
    assert_eq!(a.credits, before.credits);
    assert_eq!(a.limits_as_of(), Some(NOW - 6), "and is dated when it was read");
}

#[test]
fn a_window_is_dropped_after_a_week_or_once_its_reset_is_behind_it() {
    let reset = NOW + 3_600;
    let w = Window::new(0.3, Some(reset), NOW);
    assert!(!w.expired(reset - 1), "its period is still running");
    assert!(w.expired(reset), "the period it described has ended");
    let fresh = Window::new(0.3, Some(NOW - 60), NOW);
    assert!(!fresh.expired(NOW + PAST_RESET_KEEP_SECS), "just read, whatever its reset says");
    assert!(fresh.expired(NOW + PAST_RESET_KEEP_SECS + 1));
    let open = Window::new(0.3, None, NOW);
    assert!(!open.expired(NOW + KEEP_SECS), "no reset: kept for the week");
    assert!(open.expired(NOW + KEEP_SECS + 1));

    let mut a = sample();
    a.five_hour = Some(Window::new(0.2, Some(NOW + 60), NOW - 6));
    a.expire(NOW + 3_600);
    assert_eq!(a.five_hour, None);
    assert!(a.seven_day.is_some() && a.models.len() == 1, "their reset is days away");
}

/// A week dropped because its reset passed is written as `null`,
/// read by the panel and the chooser as no reading, and still no
/// reading after a restart: at no step a week with nothing used.
#[test]
fn a_week_with_no_reading_is_null_in_the_feed_and_none_to_every_reader() {
    let mut a = sample();
    a.expire(1_794_538_799 + PAST_RESET_KEEP_SECS + 1);
    assert_eq!(a.seven_day, None, "the number described the week that ended");
    let body = render(std::slice::from_ref(&a), NOW);
    assert!(body.contains(r#""utilization_7d":null"#) && body.contains(r#""reset_7d":null"#), "{body}");
    let row = &marspot::cc_usage::parse(&body).expect("one row").accounts[0];
    assert_eq!((row.util_7d, row.reset_7d), (None, None));
    assert_eq!(load(&body)[0].seven_day, None);

    // a week read at nothing used is a reading, and stays one
    a.absorb(Reading { seven_day: Some(Window::new(0.0, None, NOW)), ..Reading::default() }, NOW);
    let body = render(std::slice::from_ref(&a), NOW);
    let row = &marspot::cc_usage::parse(&body).expect("one row").accounts[0];
    assert_eq!((row.util_7d, row.reset_7d), (Some(0.0), None));
    assert_eq!(load(&body)[0].seven_day, Some(Window::new(0.0, None, NOW)));
}

#[test]
fn the_status_is_auth_error_then_rejected_then_allowed() {
    let mut a = sample();
    assert_eq!(a.status(), "allowed");
    a.models[0].window.util = 1.0;
    assert_eq!(a.status(), "rejected");
    a.auth = Auth::LoggedOut;
    assert_eq!(a.status(), "auth_error");
    let provider_says = Account { limit_reached: true, ..sample() };
    assert_eq!(provider_says.status(), "rejected");
}

#[test]
fn the_feed_is_replaced_whole() {
    let dir = marspot_term::test_env::TempDir::new("usage-feed-write");
    let path = dir.join("usage/claude-usage.json");
    write_atomic(&path, "one").unwrap();
    write_atomic(&path, "two").unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "two");
    let left: Vec<_> = std::fs::read_dir(dir.join("usage")).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(left, ["claude-usage.json"], "no temporary file is left behind");
}
