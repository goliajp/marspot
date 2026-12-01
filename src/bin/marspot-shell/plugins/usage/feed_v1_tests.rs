use marspot_peer::json::{self, Value};

use super::super::claude::{apply, outcome, Waits};
use super::super::feed::{render, Window};
use super::super::feed_load::load;
use super::super::http::Response;
use super::*;

const NOW: i64 = 1_794_290_114; // 2026-11-10T05:55:14Z
const EVERY: i64 = 300;

const BODY: &str = r#"{"limits":[
  {"kind":"session","percent":6,"resets_at":"2026-11-10T08:00:00+00:00"},
  {"kind":"weekly_all","percent":62,"resets_at":"2026-11-14T00:00:00+00:00"}]}"#;

fn answer(status: u16, retry_after: Option<i64>, body: &str) -> Response {
    Response { status, retry_after, body: body.into() }
}

fn row(body: &str) -> Value {
    json::parse(body).unwrap().get("accounts").unwrap().arr()[0].clone()
}

/// Someone else's reads used up the endpoint's allowance: the 429 is
/// waited out, the last good numbers stay with when they were read, and
/// nothing turns into an error or a zero.
#[test]
fn a_429_from_someone_elses_reads_holds_the_last_good_values_until_it_lifts() {
    let mut a = Account { name: "Claude 2".into(), email: "a@b".into(), ..Account::default() };
    let mut waits = Waits::default();
    apply(&mut a, &mut waits, outcome(Some(&answer(200, None, BODY)), NOW), NOW);
    stamp_next_reads(std::slice::from_mut(&mut a), NOW, EVERY);
    let good = row(&render(std::slice::from_ref(&a), NOW));
    assert_eq!(good.at(&["collection", "status"]).and_then(Value::str), Some("ok"));

    let later = NOW + EVERY;
    let until = later + 1_800;
    apply(&mut a, &mut waits, outcome(Some(&answer(429, Some(1_800), "")), later), later);
    stamp_next_reads(std::slice::from_mut(&mut a), later, EVERY);
    let body = render(std::slice::from_ref(&a), later);
    let held = row(&body);
    assert_eq!(held.at(&["collection", "status"]).and_then(Value::str), Some("rate_limited"));
    assert_eq!(held.at(&["collection", "until"]).and_then(Value::str), Some(iso_utc(until).as_str()));
    assert_eq!(held.str_at("next_read_at"), Some(iso_utc(until).as_str()), "not before the provider said");
    for key in ["utilization_5h", "utilization_7d", "reset_5h", "reset_7d", "collected_at", "status"] {
        assert_eq!(held.get(key), good.get(key), "{key} stays as the last good read left it");
    }
    assert_eq!(held.str_at("collected_at"), Some(iso_utc(NOW).as_str()));
    assert_eq!(waits.until("a@b", later), Some(until), "the endpoint is not asked before then");

    // a restart in the middle of the wait reads the same state back
    let mut back = load(&body).remove(0);
    assert_eq!((back.read.clone(), back.last_read), (ReadState::RateLimited(until), NOW));
    assert_eq!(back.seven_day.as_ref().map(|w| w.util), Some(0.62));

    // once it lifts a good read replaces everything
    let after = until + 1;
    back.email = "a@b".into();
    apply(&mut back, &mut waits, outcome(Some(&answer(200, None, BODY)), after), after);
    assert_eq!((back.read, back.last_read), (ReadState::Ok, after));
}

#[test]
fn each_state_is_written_apart_from_the_numbers_and_read_back() {
    let states = [
        ReadState::Ok,
        ReadState::RateLimited(NOW + 60),
        ReadState::TokenExpired(Renew::Pending),
        ReadState::TokenExpired(Renew::Rejected),
        ReadState::AuthFailed,
        ReadState::Unreachable,
        ReadState::NotCollected,
    ];
    for state in states {
        let a = Account {
            name: "Kimi 3".into(),
            seven_day: Some(Window::new(0.5, None, NOW)),
            last_read: NOW,
            read: state.clone(),
            ..Account::default()
        };
        let body = render(std::slice::from_ref(&a), NOW);
        assert_eq!(row(&body).get("utilization_7d"), Some(&Value::Num(0.5)), "{state:?}");
        assert_eq!(load(&body)[0].read, state);
    }
}

#[test]
fn the_next_read_is_the_next_pass_or_later_when_the_provider_says() {
    let mut accounts = vec![
        Account { read: ReadState::Ok, ..Account::default() },
        Account { read: ReadState::RateLimited(NOW + 1_000), ..Account::default() },
        Account { read: ReadState::RateLimited(NOW + 10), ..Account::default() },
        Account { read: ReadState::TokenExpired(Renew::Pending), ..Account::default() },
        Account { read: ReadState::NotCollected, ..Account::default() },
    ];
    stamp_next_reads(&mut accounts, NOW, EVERY);
    let got: Vec<_> = accounts.iter().map(|a| a.next_read_at).collect();
    assert_eq!(got, [Some(NOW + EVERY), Some(NOW + 1_000), Some(NOW + EVERY), Some(NOW + EVERY), None]);
}

/// The unnumbered home is profile 0; an id the provider gave is
/// written, an address never.
#[test]
fn identity_is_a_profile_number_and_an_id() {
    let a = Account {
        name: "Codex".into(),
        email: "a@b".into(),
        account_id: Some("acc-9".into()),
        last_read: NOW,
        stored: Some(StoredResets { available: 2, nearest_expiry: Some(NOW + 86_400) }),
        ..Account::default()
    };
    let body = render(std::slice::from_ref(&a), NOW);
    let r = row(&body);
    assert_eq!((r.get("profile").and_then(Value::i64), r.str_at("account_id")), (Some(0), Some("acc-9")));
    assert!(!body.contains("a@b") && r.get("email").is_none(), "{body}");
    assert_eq!(r.at(&["stored_resets", "available"]).and_then(Value::i64), Some(2));
    assert_eq!(r.at(&["stored_resets", "nearest_expiry"]).and_then(Value::i64), Some(NOW + 86_400));
    assert_eq!(load(&body)[0].stored, a.stored);
}
