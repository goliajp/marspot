use super::*;

/// 2026-11-27 17:20 UTC.
const NOW: i64 = 1_795_800_000;
const DAY: i64 = 86_400;

fn ends(at: i64) -> LoginFacts {
    LoginFacts { expires_at: Some(at), logged_in: Some(true), ..LoginFacts::default() }
}

fn renewed(days_ago: i64) -> LoginFacts {
    LoginFacts { last_refresh: Some(NOW - days_ago * DAY), logged_in: Some(true), ..LoginFacts::default() }
}

#[test]
fn a_dated_login_is_a_warning_within_three_days_and_a_problem_within_one() {
    for agent in [LoginAgent::Claude, LoginAgent::Kimi] {
        assert_eq!(judge(agent, &ends(NOW + 4 * DAY), NOW), None, "{agent:?}");
        let at = NOW + 3 * DAY;
        assert_eq!(judge(agent, &ends(at), NOW), Some((LoginTone::Soon, LoginSays::EndsAt(at))));
        let at = NOW + DAY;
        assert_eq!(judge(agent, &ends(at), NOW), Some((LoginTone::Urgent, LoginSays::EndsAt(at))));
        assert_eq!(judge(agent, &ends(NOW), NOW), Some((LoginTone::Urgent, LoginSays::Ended)));
        assert_eq!(judge(agent, &ends(NOW - DAY), NOW), Some((LoginTone::Urgent, LoginSays::Ended)));
        assert_eq!(judge(agent, &LoginFacts::default(), NOW), None, "nothing known is nothing shown");
    }
}

#[test]
fn an_undated_login_is_judged_by_days_without_a_renewal() {
    assert_eq!(judge(LoginAgent::Codex, &renewed(20), NOW), None);
    assert_eq!(judge(LoginAgent::Codex, &renewed(21), NOW), Some((LoginTone::Soon, LoginSays::Idle(21))));
    assert_eq!(judge(LoginAgent::Codex, &renewed(28), NOW), Some((LoginTone::Urgent, LoginSays::Idle(28))));
    assert_eq!(judge(LoginAgent::Gemini, &renewed(149), NOW), None);
    assert_eq!(judge(LoginAgent::Gemini, &renewed(150), NOW), Some((LoginTone::Soon, LoginSays::Idle(150))));
    assert_eq!(judge(LoginAgent::Gemini, &renewed(175), NOW), Some((LoginTone::Urgent, LoginSays::Idle(175))));
    // a date is not what an undated login is judged by
    assert_eq!(judge(LoginAgent::Codex, &ends(NOW - DAY), NOW), None);
    let refused = LoginFacts { refused: true, ..renewed(1) };
    assert_eq!(judge(LoginAgent::Codex, &refused, NOW), Some((LoginTone::Urgent, LoginSays::Refused)));
    assert_eq!(judge(LoginAgent::Gemini, &refused, NOW), None, "only codex's renewal is read");
}

#[test]
fn a_known_logout_is_a_problem_for_every_agent() {
    let out = LoginFacts { logged_in: Some(false), ..LoginFacts::default() };
    for agent in [LoginAgent::Claude, LoginAgent::Codex, LoginAgent::Gemini, LoginAgent::Kimi] {
        assert_eq!(judge(agent, &out, NOW), Some((LoginTone::Urgent, LoginSays::LoggedOut)));
    }
}

#[test]
fn a_feed_row_gives_its_login_facts() {
    let row = r#"{"name":"Codex 2","credits":{"enabled":true,"read_at":"1999-01-01T00:00:00+00:00"},
        "collection":{"status":"auth_failed","until":null},
        "login":{"expires_at":"2026-12-02T13:31:00+00:00","access_expires_at":null,
                 "last_refresh":"2026-11-24T22:45:12+00:00","logged_in":true,"read_at":"2026-11-27T17:20:00+00:00"},
        "stored_resets":{"available":1,"nearest_expiry":null}}"#;
    let f = of_row(row);
    assert_eq!(f.expires_at, parse_iso_utc("2026-12-02T13:31:00Z".into()));
    assert_eq!(f.last_refresh, parse_iso_utc("2026-11-24T22:45:12Z".into()));
    assert_eq!((f.logged_in, f.refused), (Some(true), true));
    let nulls = r#"{"login":{"expires_at":null,"last_refresh":null,"logged_in":null},"collection":{"status":"ok"}}"#;
    assert_eq!(of_row(nulls), LoginFacts::default());
    assert_eq!(of_row(r#"{"name":"Claude 1","status":"allowed"}"#), LoginFacts::default(), "a row from before");
    assert_eq!(of_row(r#"{"login":{"logged_in":false}}"#).logged_in, Some(false));
}

#[test]
fn accounts_and_plugins_name_their_agent() {
    assert_eq!(LoginAgent::of_name("Claude 6"), Some(LoginAgent::Claude));
    assert_eq!(LoginAgent::of_name("Kimi"), Some(LoginAgent::Kimi));
    assert_eq!(LoginAgent::of_name("Other 1"), None);
    assert_eq!(LoginAgent::of_plugin("claudecode"), Some(LoginAgent::Claude));
    assert_eq!(LoginAgent::of_plugin("usage"), None);
}

#[test]
fn only_known_facts_settle_that_a_login_needs_nobody() {
    for agent in [LoginAgent::Claude, LoginAgent::Kimi, LoginAgent::Codex, LoginAgent::Gemini] {
        assert!(!known_fine(agent, &LoginFacts::default(), NOW), "{agent:?}: nothing known");
        assert!(!known_fine(agent, &LoginFacts { logged_in: Some(true), ..LoginFacts::default() }, NOW), "{agent:?}");
    }
    assert!(known_fine(LoginAgent::Claude, &ends(NOW + 20 * DAY), NOW));
    assert!(!known_fine(LoginAgent::Kimi, &ends(NOW + DAY), NOW), "ending soon needs a person");
    assert!(known_fine(LoginAgent::Codex, &renewed(2), NOW));
    assert!(!known_fine(LoginAgent::Gemini, &renewed(160), NOW));
}
