use super::*;
use crate::plugins::claudecode::quota::helper_pick::{Placed, rooms_scene};
use crate::plugins::claudecode::seen::Resets;

const NOW: i64 = 1_795_000_000;

fn room(week_used: f64, five_used: f64) -> Room {
    Room::Known {
        status: "allowed".into(),
        util_5h: Some(five_used),
        util_7d: Some(week_used),
        reset_7d: NOW + 86_400,
        models: Vec::new(),
        models_measured_at: NOW - 60,
        measured_at: NOW - 60,
    }
}

fn logged_out() -> Room {
    let mut r = room(0.1, 0.0);
    if let Room::Known { status, .. } = &mut r {
        *status = "auth_error".into();
    }
    r
}

fn homes(n: u8) -> Vec<(u8, PathBuf)> {
    (1..=n).map(|i| (i, PathBuf::from(format!("/h/.claude-profile-{i}")))).collect()
}

fn accounts(rooms: Vec<(u8, Room)>, feed_at: i64) -> Accounts {
    let resets = rooms.iter().map(|(n, _)| (*n, Resets { five_hour: NOW + 600, week: NOW + 86_400, models: Vec::new() })).collect();
    Accounts { rooms, resets, feed_at }
}

fn renewing(week_used: f64, hours: f64) -> Room {
    let mut r = room(week_used, 0.0);
    if let Room::Known { reset_7d, .. } = &mut r {
        *reset_7d = NOW + (hours * 3600.0) as i64;
    }
    r
}

/// `choose` on `a` read as the core reads rooms, with `placed`.
fn pick(agent: Agent, homes: &[(u8, PathBuf)], a: &Accounts, model: Option<&str>, placed: &mut Placed, now: i64) -> Pick {
    choose(agent, homes, a, &rooms_scene(&a.rooms, &a.resets, model, now), model, &Want::new(Credits::Held, super::HELPER_HOURS, true), placed, now, None)
}

fn number(p: &Pick) -> u8 {
    match p {
        Pick::Account(a) => a.number,
        Pick::NoAccount(_) => panic!("no account: {p:?}"),
    }
}

#[test]
fn helpers_go_where_the_allocation_has_a_gap_and_get_its_config_dir() {
    // P2 has the most left; P3 renews first and has room for the helper
    let a = accounts(vec![(1, renewing(0.7, 140.0)), (2, renewing(0.1, 150.0)), (3, renewing(0.5, 30.0))], NOW);
    let got = pick(Agent::Claude, &homes(3), &a, None, &mut Placed::default(), NOW);
    let want = HelperAccount {
        number: 3,
        dir: PathBuf::from("/h/.claude-profile-3"),
        env: vec![("CLAUDE_CONFIG_DIR", "/h/.claude-profile-3".to_string())],
        stop_at: None,
        held_stop: false,
        readings: super::readings::Readings { cap: None, week: Some(0.5) },
        past_stop: None,
    };
    assert_eq!(got, Pick::Account(want));
}

#[test]
fn helpers_a_new_feed_starts_the_tally_over() {
    let a = accounts(vec![(1, renewing(0.7, 140.0)), (2, renewing(0.1, 150.0)), (3, renewing(0.5, 30.0))], NOW);
    let mut placed = Placed::default();
    let first = number(&pick(Agent::Codex, &homes(3), &a, None, &mut placed, NOW));
    (0..4).for_each(|_| _ = pick(Agent::Codex, &homes(3), &a, None, &mut placed, NOW));
    assert_eq!(placed.counts().iter().map(|(_, _, k)| k).sum::<u32>(), 5);
    let newer = Accounts { feed_at: NOW + 60, ..a.clone() };
    assert_eq!(number(&pick(Agent::Codex, &homes(3), &newer, None, &mut placed, NOW + 60)), first, "the new feed counts them");
    assert_eq!(placed.counts().iter().map(|(_, _, k)| k).sum::<u32>(), 1);

    // claude's tally waits for a view of the panes, which a feed is not
    let mut claude = Placed::default();
    _ = pick(Agent::Claude, &homes(3), &a, None, &mut claude, NOW);
    _ = pick(Agent::Claude, &homes(3), &newer, None, &mut claude, NOW + 60);
    assert_eq!(claude.counts().iter().map(|(_, _, k)| k).sum::<u32>(), 2);
}

#[test]
fn helpers_get_no_account_with_each_recovery_when_every_one_refuses() {
    let a = accounts(vec![(1, room(1.0, 0.0)), (2, room(0.4, 0.99)), (3, logged_out())], NOW);
    let got = pick(Agent::Claude, &homes(3), &a, None, &mut Placed::default(), NOW);
    let want = vec![
        Recovery { number: 1, at: Some(NOW + 86_400), why: None, limit: Limit::Unknown, credits: false },
        Recovery { number: 2, at: Some(NOW + 600), why: None, limit: Limit::Unknown, credits: false },
        Recovery { number: 3, at: None, why: None, limit: Limit::Unknown, credits: false },
    ];
    assert_eq!(got, Pick::NoAccount(want));
}

#[test]
fn helpers_on_a_default_home_get_no_variable() {
    assert!(account(Agent::Kimi, 0, PathBuf::from("/h/.kimi-code")).env.is_empty());
    assert!(account(Agent::Gemini, 0, PathBuf::from("/h")).env.is_empty());
    assert_eq!(account(Agent::Kimi, 2, PathBuf::from("/k2")).env, [("KIMI_CODE_HOME", "/k2".to_string())]);
    assert_eq!(account(Agent::Codex, 1, PathBuf::from("/c1")).env, [("CODEX_HOME", "/c1".to_string())]);
}

#[test]
fn helpers_on_gemini_take_turns_over_its_homes() {
    let homes = vec![(1, PathBuf::from("/g1")), (2, PathBuf::from("/g2"))];
    let got: Vec<u8> = (0..4).map(|_| number(&take_turns(Agent::Gemini, &homes))).collect();
    assert_eq!(got, [1, 2, 1, 2]);
    assert_eq!(take_turns(Agent::Gemini, &[]), Pick::NoAccount(Vec::new()));
}

#[test]
fn helpers_name_models_as_the_feeds_do() {
    assert_eq!(feed_model(Agent::Codex, Some("GPT-5.3-Codex-Spark")).as_deref(), Some("spark"));
    assert_eq!(feed_model(Agent::Claude, Some("claude-fable-5")).as_deref(), Some("fable-5"));
    assert_eq!(feed_model(Agent::Kimi, None), None);
}

const CODEX_FEED: &str = r#"{"generated_at":"2026-11-20T00:00:00+00:00","accounts":[
  {"name":"Codex 1","email":"a@example.jp","status":"allowed","utilization_5h":null,"utilization_7d":0.9,"reset_5h":null,"reset_7d":1795100000,
   "model_limits":[{"label":"GPT-5.3-Codex-Spark 5h","utilization":1.0,"reset":1795003000,"window_minutes":300},
                   {"label":"GPT-5.3-Codex-Spark 7d","utilization":0.2,"reset":1795100000,"window_minutes":10080}]},
  {"name":"Codex 2","email":"b@example.jp","status":"allowed","utilization_5h":null,"utilization_7d":0.3,"reset_7d":1795200000,"model_limits":[]}]}"#;

#[test]
fn helpers_on_codex_go_by_its_feed() {
    let usage = marspot::cc_usage::parse_codex(CODEX_FEED);
    let a = codex_accounts(&[1, 2, 3], usage, NOW);
    assert_eq!(a.rooms[2].1, Room::Unknown, "no row for profile 3");
    let homes: Vec<(u8, PathBuf)> = (1..=3).map(|n| (n, PathBuf::from(format!("/c{n}")))).collect();
    let mut placed = Placed::default();
    // Codex 1 renews in under 28 hours with a tenth left, which a helper
    // can use up in time; Codex 2 has the most left
    assert_eq!(number(&pick(Agent::Codex, &homes, &a, None, &mut placed, NOW)), 1);
    // Spark's five hours are spent on profile 1 and it has no Spark on 2
    let one = Accounts { rooms: a.rooms[..1].to_vec(), resets: a.resets[..1].to_vec(), feed_at: a.feed_at };
    let spark = pick(Agent::Codex, &homes[..1], &one, Some("spark"), &mut placed, NOW);
    assert_eq!(spark, Pick::NoAccount(vec![Recovery { number: 1, at: Some(1_795_003_000), why: Some("its spark cap is used up".into()), limit: Limit::UsedUp, credits: false }]));
}

/// 2026-11-24 15:00Z: Codex 1 has 0.84 left for 46.6 hours, 1.8 points
/// an hour; Codex 2 1.00 for 144.8 hours, 0.69 an hour.
fn codex_example() -> (Vec<(u8, PathBuf)>, Accounts) {
    const NOW_EX: i64 = 1_795_532_400;
    let feed = format!(
        r#"{{"generated_at":"2026-11-24T15:00:00+00:00","accounts":[
  {{"name":"Codex 1","email":"a@example.jp","status":"allowed","utilization_5h":null,"utilization_7d":0.16,"reset_7d":{},"model_limits":[]}},
  {{"name":"Codex 2","email":"b@example.jp","status":"allowed","utilization_5h":null,"utilization_7d":0.0,"reset_7d":{},"model_limits":[]}}]}}"#,
        NOW_EX + (46.6 * 3600.0) as i64,
        NOW_EX + (144.8 * 3600.0) as i64
    );
    let a = codex_accounts(&[1, 2], marspot::cc_usage::parse_codex(&feed), NOW_EX);
    ((1..=2).map(|n| (n, PathBuf::from(format!("/c{n}")))).collect(), a)
}

#[test]
fn helpers_on_codex_go_to_codex_1_until_its_gap_is_full_then_codex_2() {
    let (homes, a) = codex_example();
    let now = a.feed_at;
    let s = rooms_scene(&a.rooms, &a.resets, None, now);
    assert!((s.accounts[0].rate_cap() * 100.0 - 1.8).abs() < 0.01 && (s.accounts[1].rate_cap() * 100.0 - 0.69).abs() < 0.01, "{s:?}");
    let mut placed = Placed::default();
    let got: Vec<u8> = (0..4).map(|_| number(&pick(Agent::Codex, &homes, &a, None, &mut placed, now))).collect();
    assert_eq!(got, [1, 1, 1, 2], "the most left (Codex 2) was where every one went before");
}

#[test]
fn helpers_a_batch_of_five_is_not_all_on_one_account_while_two_have_a_gap() {
    let (homes, a) = codex_example();
    let now = a.feed_at;
    let s = rooms_scene(&a.rooms, &a.resets, None, now);
    // the precondition: with the batch's demand both accounts have a gap
    let p = crate::plugins::allocation::plan::plan(&s.accounts, 0.0, 5.0 * RHO0, None);
    assert!(p.t_n.iter().filter(|t| **t >= RHO0 / 2.0).count() >= 2, "{p:?}");
    let mut placed = Placed::default();
    let got: Vec<u8> = (0..5).map(|_| number(&pick(Agent::Codex, &homes, &a, None, &mut placed, now))).collect();
    assert!(got.iter().any(|n| *n != got[0]), "{got:?}");
}

/// What follows the refusal where only Codex 1's paid credits are left.
const HELD_TEXT: &str = ". A helper could run on paid credits there (P1), and a helper spends those only after the person has chosen \"Last resort\" or \"Unlimited\" for \"Codex paid credits\" in Marspot's Settings; neither is chosen now. That choice is the person's: tell them, and do not change the setting yourself";

#[test]
fn codex_helper_credit_fallback_requires_a_live_spendable_wallet() {
    let body = r#"{"generated_at":"1970-01-01T01:00:00Z","accounts":[
        {"name":"Codex 1","status":"rejected","utilization_7d":1,"credits":{"enabled":true,"balance":12,"spend":"auto"}},
        {"name":"Codex 2","status":"rejected","utilization_7d":1,"credits":{"enabled":false,"balance":0}}]}"#;
    let pick = |text: &str, at| codex::credit_profile(text, &homes(2), Some("astra"), &Placed::default(), at);
    assert_eq!(pick(body, 3600), Some(1));
    assert_eq!(pick(body, 7200), None);
    assert_eq!(pick(&body.replace("\"balance\":12", "\"balance\":0"), 3600), None);
    assert_eq!(pick(&body.replace("\"balance\":12", "\"unlimited\":true"), 3600), Some(1));
    assert_eq!(pick(&body.replace("\"balance\":12", "\"balance\":12,\"cap\":{\"reached\":true}"), 3600), None);
    assert_eq!(pick(&body.replace("\"rejected\"", "\"auth_error\""), 3600), None);

    let dir = marspot_term::test_env::TempDir::new("codex-helper-credits");
    let mut env = marspot_term::test_env::EnvGuard::new();
    env.set("MARSPOT_STATE_DIR", dir.path());
    let path = marspot::cc_usage::own_codex_feed_path();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
    let choose_for = |want: &Want, body: &str| {
        let a = codex_accounts(&[1, 2], marspot::cc_usage::parse_codex(body), 3600);
        let scene = rooms_scene(&a.rooms, &a.resets, Some("astra"), 3600);
        choose(Agent::Codex, &homes(2), &a, &scene, Some("astra"), want, &mut Placed::default(), 3600, None)
    };
    use marspot::settings::SchedCredits;
    let codex_helper = |mode: SchedCredits| Want { credits: Credits::of(mode), ..Want::new(Credits::Held, 0.5, true) };
    // a choice of `last` or `free` uses credits once every week is spent
    let helper = codex_helper(SchedCredits::Last);
    for mode in [SchedCredits::Last, SchedCredits::Free] {
        let Pick::Account(paid) = choose_for(&codex_helper(mode), body) else { panic!("{mode:?}: the helper could not use its credits") };
        assert_eq!((paid.number, paid.stop_at), (1, None), "{mode:?}");
        assert!(paid.past_stop.unwrap().contains("credits"), "{mode:?}");
    }
    // `hold`, and no choice, hold them: the answer says whose choice it is
    for mode in [SchedCredits::Hold, SchedCredits::Undecided] {
        let Pick::NoAccount(r) = choose_for(&codex_helper(mode), body) else { panic!("{mode:?} placed a helper on credits") };
        assert_eq!(r.iter().map(|r| (r.number, r.credits)).collect::<Vec<_>>(), [(1, true), (2, false)], "{mode:?}");
        let text = super::no_account_text("codex", Some("astra"), &r);
        assert!(text.ends_with(HELD_TEXT), "{mode:?}: {text}");
    }
    // a person's kept pane, or a helper that asked for a stop, is not told of the setting
    for want in [Want::new(Credits::Kept, 0.5, true), Want { stop_at: Some(0.8), ..helper.clone() }, Want { stop_at: Some(0.8), ..codex_helper(SchedCredits::Hold) }] {
        let Pick::NoAccount(r) = choose_for(&want, body) else { panic!("{want:?} placed a helper on credits") };
        assert!(!super::no_account_text("codex", Some("astra"), &r).contains("credits"), "{r:?}");
    }
    // an account with week left is preferred to credits, whatever the setting
    let plan = body.replace(r#""Codex 2","status":"rejected","utilization_7d":1"#, r#""Codex 2","status":"allowed","utilization_7d":0.1"#);
    for mode in [SchedCredits::Last, SchedCredits::Undecided, SchedCredits::Hold] {
        let Pick::Account(week) = choose_for(&codex_helper(mode), &plan) else { panic!("{mode:?}: no account") };
        assert_eq!(week.number, 2, "{mode:?}");
        assert!(week.past_stop.as_ref().is_none_or(|t| !t.contains("credits")), "{mode:?}: placed on its week, not on credits");
    }
}

/// A Codex helper goes on credits while every week is spent, and back to
/// an account's week once that week renews.
#[test]
fn codex_helpers_go_back_to_the_week_once_it_renews() {
    let body = |at: &str, one: &str| format!(r#"{{"generated_at":"1970-01-01T01:{at}Z","accounts":[
        {{"name":"Codex 1",{one},"credits":{{"enabled":true,"balance":12,"spend":"auto"}}}},
        {{"name":"Codex 2","status":"rejected","utilization_7d":1,"reset_7d":99999,"credits":{{"enabled":true,"balance":40,"spend":"auto"}}}}]}}"#);
    let dir = marspot_term::test_env::TempDir::new("codex-helper-renewal");
    let mut env = marspot_term::test_env::EnvGuard::new();
    env.set("MARSPOT_STATE_DIR", dir.path());
    let path = marspot::cc_usage::own_codex_feed_path();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let want = Want { credits: Credits::Allowed, ..Want::new(Credits::Held, 0.5, true) };
    let at = |text: &str, now: i64| {
        std::fs::write(&path, text).unwrap();
        let a = codex_accounts(&[1, 2], marspot::cc_usage::parse_codex(text), now);
        let scene = rooms_scene(&a.rooms, &a.resets, Some("astra"), now);
        choose(Agent::Codex, &homes(2), &a, &scene, Some("astra"), &want, &mut Placed::default(), now, None)
    };
    // both weeks spent, Codex 1's until 4000: on credits
    let spent = body("00:00", r#""status":"rejected","utilization_7d":1,"reset_7d":4000"#);
    let Pick::Account(paid) = at(&spent, 3600) else { panic!("no account while both are on credits") };
    assert!(paid.past_stop.as_ref().is_some_and(|t| t.contains("credits")), "{paid:?}");
    // the reading after Codex 1's renewal: the new helper goes on its week
    let renewed = body("08:20", r#""status":"allowed","utilization_7d":0.01,"reset_7d":608800"#);
    let Pick::Account(week) = at(&renewed, 4100) else { panic!("no account after the renewal") };
    assert_eq!(week.number, 1);
    assert!(week.past_stop.as_ref().is_none_or(|t| !t.contains("credits")), "{week:?}");
}

/// Between two accounts both on credits, the one whose credits end first
/// takes the helper, where that end was read; an end inferred from the
/// first sighting (`bound: latest`) orders nothing.
#[test]
fn codex_helpers_on_credits_take_the_known_end_first() {
    let lots = |one: &str, two: &str, source: &str| format!(r#"{{"generated_at":"1970-01-01T01:00:00Z","accounts":[
        {{"name":"Codex 1","status":"rejected","utilization_7d":1,"credits":{{"enabled":true,"balance":12,"spend":"auto","lots":[{one}],"expiry_source":"{source}"}}}},
        {{"name":"Codex 2","status":"rejected","utilization_7d":1,"credits":{{"enabled":true,"balance":12,"spend":"auto","lots":[{two}],"expiry_source":"{source}"}}}}]}}"#);
    let lot = |at: i64, bound: &str| format!(r#"{{"amount":12,"expires_at":{at},"bound":"{bound}"}}"#);
    let pick = |text: &str| codex::credit_profile(text, &homes(2), Some("astra"), &Placed::default(), 3600);
    assert_eq!(pick(&lots(&lot(9_000_000, "exact"), &lot(5_000_000, "exact"), "api")), Some(2), "Codex 2's credits end first");
    assert_eq!(pick(&lots(&lot(5_000_000, "exact"), &lot(9_000_000, "exact"), "manual")), Some(1));
    assert_eq!(pick(&lots(&lot(9_000_000, "latest"), &lot(5_000_000, "latest"), "inferred")), Some(1), "an inferred end orders nothing");
    assert_eq!(pick(&lots(&lot(9_000_000, "exact"), &lot(5_000_000, "exact"), "inferred")), Some(1), "nor does an inferred source");
    assert_eq!(pick(&lots(&lot(9_000_000, "exact"), &lot(5_000_000, "latest"), "api")), Some(1), "a known end goes before an unknown one");
}
