use super::*;
use crate::plugins::allocation::KAPPA_FABLE;
use crate::plugins::claudecode::allocation_inputs::{AccountIn, account_in};
use crate::plugins::claudecode::quota::{Room, same_model};
use crate::plugins::claudecode::rooms::room_of;
use marspot::agent_resets::{CLAUDE_FABLE, Grant as Read, Resets};
use marspot_agent::types::account::{Expiry, ExpirySource};
use marspot_agent::types::reset::Supply;

const NOW: i64 = 1_795_910_400;
const AT: i64 = 1_795_910_124;

/// Three rows in the shape the devops Claude feed writes, addresses made
/// up; then rows for what such a reading does not show: a balance of 0,
/// renewals that have passed, a Fable cap
/// listed with no reading.
const FEED: &str = r#"{"generated_at":"2026-11-28T23:55:31.506698+00:00","accounts":[
{"name":"Claude 1","email":"one@example.jp","status":"allowed","utilization_5h":null,"utilization_7d":0.8,"reset_5h":null,"reset_7d":1796353199,"model_limits":[{"label":"Fable","utilization":0.44,"reset":1796353199,"window_minutes":10080,"severity":"normal","is_active":false}],"credits":{"enabled":false,"unlimited":null,"balance":null,"used":0.0,"limit":null,"utilization":0.0,"disabled_reason":"user_disabled","resets_available":null,"resets_expire_at":null,"cap":null,"unit":null,"observed_at":1795910124,"spend":null,"spending":null,"spent_24h":null,"rate_per_h":null,"lots":null,"expiry_source":null,"unexplained_drops":null},"tier":"default_claude_max_20x","collected_at":"2026-11-28T23:55:24.684429+00:00"},
{"name":"Claude 2","email":"two@example.jp","status":"rejected","utilization_5h":null,"utilization_7d":1.0,"reset_5h":null,"reset_7d":1795986000,"model_limits":[{"label":"Fable","utilization":1.0,"reset":1795986000,"window_minutes":10080,"severity":"critical","is_active":false}],"credits":{"enabled":false,"unlimited":null,"balance":200.0,"used":0.0,"limit":200.0,"utilization":0.0,"disabled_reason":"out_of_credits","resets_available":null,"resets_expire_at":null,"cap":null,"unit":null,"observed_at":1795910125,"spend":null,"spending":false,"spent_24h":0.0,"rate_per_h":0.0,"lots":null,"expiry_source":null,"unexplained_drops":[]},"tier":"default_claude_max_20x","collected_at":"2026-11-28T23:55:25.017675+00:00"},
{"name":"Claude 4","email":"four@example.jp","status":"allowed","utilization_5h":null,"utilization_7d":0.68,"reset_5h":null,"reset_7d":1796396399,"model_limits":[{"label":"Fable","utilization":0.95,"reset":1796396399,"window_minutes":10080,"severity":"critical","is_active":true}],"credits":{"enabled":false,"unlimited":null,"balance":null,"used":0.0,"limit":null,"utilization":0.0,"disabled_reason":"never_enabled","resets_available":null,"resets_expire_at":null,"cap":null,"unit":null,"observed_at":1795910125,"spend":null,"spending":null,"spent_24h":null,"rate_per_h":null,"lots":null,"expiry_source":null,"unexplained_drops":null},"tier":"default_claude_max_20x","collected_at":"2026-11-28T23:55:25.667921+00:00"},
{"name":"Claude 5","email":"five@example.jp","status":"allowed","utilization_5h":0.3,"utilization_7d":null,"reset_5h":1795914000,"reset_7d":null,"model_limits":[],"credits":{"enabled":true,"balance":0.0,"spend":"auto","observed_at":1795910000},"tier":"","collected_at":"2026-11-28T23:55:24+00:00"},
{"name":"Claude 6","email":"six@example.jp","status":"rejected","utilization_5h":null,"utilization_7d":1.0,"reset_5h":null,"reset_7d":1795910000,"model_limits":[{"label":"Fable","utilization":0.7,"reset":1795910000}],"credits":null,"tier":"","collected_at":"2026-11-28T23:55:24+00:00"},
{"name":"Claude 7","email":"seven@example.jp","status":"allowed","utilization_5h":null,"utilization_7d":0.2,"reset_5h":null,"reset_7d":1796396399,"model_limits":[{"label":"Fable","utilization":null,"reset":null}],"tier":"","collected_at":"2026-11-28T23:55:24+00:00"}]}"#;

/// Each account row of the feed body `body`, by address.
fn rows_by_email(body: &str) -> Vec<(String, Value)> {
    let v = marspot_peer::json::parse(body).expect("the feed parses");
    v.get("accounts").map(Value::arr).unwrap_or_default().iter().filter_map(|r| Some((r.str_at("email")?.to_string(), r.clone()))).collect()
}

fn row(n: usize) -> (CcAccount, Option<Value>) {
    let usage = marspot::cc_usage::parse(FEED).expect("the feed parses");
    let rows = rows_by_email(FEED);
    let a = usage.accounts[n].clone();
    let credits = rows.iter().find(|(e, _)| *e == a.email).and_then(|(_, r)| r.get("credits").cloned());
    (a, credits)
}

fn week(used: Option<f64>, renews_at: Option<i64>, observed_at: i64) -> Window {
    Window { span: Span::Week, scope: Scope::All, used, renews_at, observed_at, inside: None }
}

fn fable(used: Option<f64>, renews_at: Option<i64>, observed_at: i64) -> Window {
    Window { span: Span::Week, scope: Scope::Model("fable".into()), used, renews_at, observed_at, inside: Some(Inside { parent: Span::Week, kappa: Some(KAPPA_FABLE) }) }
}

fn usd(enabled: Option<bool>, balance: Option<f64>, spend: Spend, observed_at: i64) -> Wallet {
    Wallet { enabled, unlimited: None, balance, unit: Unit::Usd, spend, lots: Expiry::Unknown, expiry_source: ExpirySource::None, cap: None, per_point: None, observed_at }
}

#[test]
fn each_row_becomes_its_account_field_by_field() {
    let next_week = 1_795_910_000 + 7 * 86_400;
    // (row, windows, refusing, wallet)
    let table: [(usize, Vec<Window>, bool, Option<Wallet>); 6] = [
        (0, vec![week(Some(0.8), Some(1_796_353_199), AT), fable(Some(0.44), Some(1_796_353_199), AT)], false, Some(usd(Some(false), None, Spend::Off, AT))),
        (1, vec![week(Some(1.0), Some(1_795_986_000), AT + 1), fable(Some(1.0), Some(1_795_986_000), AT + 1)], true, Some(usd(Some(false), Some(200.0), Spend::Off, AT + 1))),
        (2, vec![week(Some(0.68), Some(1_796_396_399), AT + 1), fable(Some(0.95), Some(1_796_396_399), AT + 1)], false, Some(usd(Some(false), None, Spend::Off, AT + 1))),
        (
            3,
            vec![Window { span: Span::FiveHour, scope: Scope::All, used: Some(0.3), renews_at: Some(1_795_914_000), observed_at: AT, inside: None }, week(None, None, AT)],
            false,
            Some(usd(Some(true), Some(0.0), Spend::Auto, 1_795_910_000)),
        ),
        // a renewal that passed: nothing used, the next renewal a week on
        (4, vec![week(Some(0.0), Some(next_week), AT), fable(Some(0.0), None, AT)], false, None),
        (5, vec![week(Some(0.2), Some(1_796_396_399), AT), fable(None, None, AT)], false, None),
    ];
    for (n, windows, refusing, wallet) in table {
        let (a, credits) = row(n);
        let got = account(n as u8 + 1, &a, credits.as_ref(), None, KAPPA_FABLE, NOW);
        assert_eq!(got.agent, "claude");
        assert_eq!(got.profile, n as u8 + 1);
        assert_eq!(got.billing_group, None);
        assert_eq!(got.windows, windows, "row {n}");
        assert_eq!(got.refusing, Some(refusing), "row {n}");
        assert_eq!(got.wallet, wallet, "row {n}");
        assert_eq!(got.grants, None, "row {n}");
    }
}

#[test]
fn no_balance_a_balance_of_nothing_and_switched_off_stay_apart() {
    let wallet = |n: usize| {
        let (a, c) = row(n);
        account(1, &a, c.as_ref(), None, KAPPA_FABLE, NOW).wallet
    };
    let off_unread = wallet(0).expect("a credits object");
    let off_with_money = wallet(1).expect("a credits object");
    let on_empty = wallet(3).expect("a credits object");
    assert_eq!((off_unread.enabled, off_unread.balance), (Some(false), None));
    assert_eq!((off_with_money.enabled, off_with_money.balance), (Some(false), Some(200.0)));
    assert_eq!((on_empty.enabled, on_empty.balance), (Some(true), Some(0.0)));
    assert_eq!(wallet(4), None, "credits null is no reading");
    assert_eq!(wallet(5), None, "no credits key is no reading");
}

/// The planner's input as it was made before the account model: from
/// the choices' room of the row, with the row's own Fable renewal.
fn before(profile: u8, a: &CcAccount, supply: Vec<Supply>, now: i64) -> Option<AccountIn> {
    let room = room_of(a, now);
    let fable_reset = a.model_limits.iter().find(|m| same_model("fable", &m.label.to_ascii_lowercase())).and_then(|m| m.reset).filter(|r| *r > now);
    let Room::Known { util_5h, util_7d: Some(w), reset_7d, models, measured_at, .. } = &room else { return None };
    let fable_used = models.iter().find(|(l, _)| same_model("fable", l)).and_then(|(_, u)| *u);
    Some(AccountIn {
        profile,
        week_used: *w,
        fable_used,
        fable_known: room.known_for(Some(FABLE)),
        week_renews: *reset_7d,
        fable_renews: fable_reset.unwrap_or(*reset_7d),
        open: !room.refused_for(None),
        measured_at: *measured_at,
        supply,
        five: util_5h.map(|u| (u, a.reset_5h.filter(|t| *t > now))),
    })
}

#[test]
fn the_planner_input_made_from_the_account_is_the_one_made_before() {
    let full = Grant {
        kind: marspot::agent_resets::CLAUDE_FULL.into(),
        brings: Brings { week: true, window: true, gives_back_week: false, week_cut: WeekCut::Nothing },
        moves_week: true,
        requires_limit: Some(false),
        starts_at: None,
        ends_at: Some(NOW + 7_200),
        left: Some(1),
    };
    let supply = Supply { week: true, window: true, gives_back_week: false, week_cut: WeekCut::Nothing, moves_week: true, requires_limit: false, starts_h: 0.0, ends_h: Some(2.0), left: 1, usable_below_left: None };
    for n in 0..6 {
        let (a, credits) = row(n);
        let p = n as u8 + 1;
        let grants = (n == 1).then(|| vec![full.clone()]);
        let want = before(p, &a, if n == 1 { vec![supply] } else { Vec::new() }, NOW);
        assert_eq!(account_in(&account(p, &a, credits.as_ref(), grants, KAPPA_FABLE, NOW), NOW), want, "row {n}");
    }
    assert_eq!(account_in(&account(4, &row(3).0, None, None, KAPPA_FABLE, NOW), NOW), None, "no week reading, no target");
}

fn resets(agent: &str, grants: Vec<Read>) -> Vec<AccountResets> {
    vec![AccountResets { agent: agent.into(), profile: 1, name: "Claude 1".into(), resets: Resets { grants, ..Resets::none(NOW, "app_server") } }]
}

fn supply_of(all: &[AccountResets], profile: u8, usable_below_left: Option<f64>) -> Vec<Supply> {
    grants(all, profile).unwrap_or_default().iter().filter_map(|g| g.supply(usable_below_left, NOW)).collect()
}

#[test]
fn grants_become_supply_by_what_they_bring_back() {
    let week = Read {
        kind: "whole".into(),
        restores: vec!["seven_day".into()],
        moves_weekly_reset: true,
        left: Some(1),
        use_requires_limit: Some(false),
        starts_at: Some(NOW - 60),
        ends_at: Some(NOW + 7_200),
        ..Read::default()
    };
    let fable = Read { kind: "window".into(), restores: vec!["seven_day_overage_included".into()], gives_back_weekly: true, left: None, ends_at: None, starts_at: Some(NOW + 3_600), ..Read::default() };
    let session = Read { kind: "session".into(), restores: vec!["five_hour".into()], left: Some(2), ..Read::default() };
    let used = Read { left: Some(0), ..week.clone() };
    let ended = Read { ends_at: Some(NOW), ..week.clone() };
    let all = resets(AGENT, vec![week, fable, session, used, ended]);
    let got = supply_of(&all, 1, None);
    assert_eq!(got.len(), 2, "the session reset brings back no week; the used and ended ones nothing");
    assert_eq!(got[0], Supply { week: true, window: false, gives_back_week: false, week_cut: WeekCut::Nothing, moves_week: true, requires_limit: false, starts_h: 0.0, ends_h: Some(2.0), left: 1, usable_below_left: None });
    assert_eq!(got[1], Supply { week: false, window: true, gives_back_week: true, week_cut: WeekCut::Nothing, moves_week: false, requires_limit: true, starts_h: 1.0, ends_h: None, left: 1, usable_below_left: None });
    assert!(supply_of(&all, 2, None).is_empty());
    let other = resets("codex", vec![Read { kind: "whole".into(), restores: vec!["seven_day".into()], left: Some(1), ..Read::default() }]);
    assert_eq!(grants(&other, 1), None, "another agent's resets are not claude's");
}

#[test]
fn the_agents_rule_for_using_a_reset_is_carried_into_its_supply() {
    let all = resets(AGENT, vec![Read { kind: "whole".into(), restores: vec!["seven_day".into()], left: Some(1), ..Read::default() }]);
    assert_eq!(supply_of(&all, 1, Some(0.8))[0].usable_below_left, Some(0.8));
}

#[test]
fn grants_keep_what_each_brings_back_and_unread_resets_stay_none() {
    let fable = Read { kind: CLAUDE_FABLE.into(), left: Some(1), use_requires_limit: Some(false), ends_at: Some(NOW + 60), ..Read::default() };
    let all = vec![AccountResets { agent: AGENT.into(), profile: 2, name: "Claude 2".into(), resets: Resets { grants: vec![fable], ..Resets::none(NOW, "app_server") } }];
    let want = Grant {
        kind: CLAUDE_FABLE.into(),
        brings: Brings { week: false, window: true, gives_back_week: true, week_cut: WeekCut::Nothing },
        moves_week: false,
        requires_limit: Some(false),
        starts_at: None,
        ends_at: Some(NOW + 60),
        left: Some(1),
    };
    assert_eq!(grants(&all, 2), Some(vec![want]));
    assert_eq!(grants(&all, 3), None);
    let none = vec![AccountResets { agent: AGENT.into(), profile: 1, name: "Claude 1".into(), resets: Resets::none(NOW, "app_server") }];
    assert_eq!(grants(&none, 1), Some(Vec::new()), "read with none is not unread");
}

/// A stored claude_fable reset as the planner counts it, from the grant
/// the feed reads to the quota it adds: on a week at its limit with
/// Fable at 60% of its cap (half the week), using it gives the week back
/// what Fable used, 0.3, so the week reads 70% used after it; half of
/// what the week used would read 50%.
#[test]
fn a_claude_fable_reset_counts_as_giving_the_week_back_what_fable_used() {
    use marspot_agent::quota::{Load, Quant};
    let fable = Read { kind: CLAUDE_FABLE.into(), left: Some(1), use_requires_limit: Some(false), ends_at: Some(NOW + 36), ..Read::default() };
    let supply = supply_of(&resets(AGENT, vec![fable]), 1, None);
    assert_eq!(supply.len(), 1, "{supply:?}");
    let q = Quant { id: 1, r: 0.0, f: KAPPA_FABLE * (1.0 - 0.6), t: 100.0, tf: 100.0, open: false, stale: false, window_unread: false, five: None };
    let got = marspot_agent::sched::reset::with_supply(&q, &Load { restricted: 0.001, plain: 0.0 }, KAPPA_FABLE, &supply);
    assert!((got.f - KAPPA_FABLE).abs() < 1e-4, "{got:?}");
    assert!((1.0 - got.r - 0.7).abs() < 1e-4, "the week used after it: {got:?}");
}

/// What the planner made of `accounts` under each profile, as text: the
/// class plan's inputs and the pane plan of one full search, for three
/// panes on the Fable-short P3 and one on P1.
fn summaries(accounts: &[AccountIn], name: &str) -> Vec<String> {
    use crate::plugins::allocation::Class;
    use crate::plugins::claudecode::allocation_adapter::{Allocation, events_dir};
    use crate::plugins::claudecode::allocation_inputs::{PaneIn, Snapshot};
    use crate::plugins::claudecode::allocation_level1::ClassPlan;
    use crate::plugins::claudecode::allocation_level2_input::build;
    use crate::plugins::claudecode::allocation_view::View;
    use marspot_agent::sched::forecast::{self, Facts};
    use marspot_agent::sched::level2::standing::Standing;
    use marspot_agent::sched::level2::{Input, Limits, pass};

    let root = std::env::temp_dir().join(format!("marspot-account-summary-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let pane = |sid: u64, profile: u8| PaneIn { sid, profile, number: profile, class: Class::Plain, marked_at: None, refused_at: None, resting: true, helper: false, out: false, transcript: None, session: None, cwd: None };
    let panes = vec![pane(441, 3), pane(481, 3), pane(430, 3), pane(402, 1)];
    let live: Vec<u64> = panes.iter().map(|p| p.sid).collect();
    let snap = Snapshot { now: NOW, feed_at: Some(AT), accounts: accounts.to_vec(), panes, live: live.clone(), refused_five: Vec::new() };
    let rates = [(0.0, 0.006), (0.0, 0.004), (0.0, 0.003), (0.0, 0.002)];
    let view = View::from_rates(&snap, &rates, 0.0);
    let mut facts = Facts::default();
    for (sid, (_, b)) in live.iter().zip(rates) {
        for k in 1..=10 {
            facts.used(NOW - k * 3600, *sid, Class::Plain, b);
        }
    }
    let fc = forecast::build(&facts, NOW, &live);
    let a = Allocation::new(events_dir(&root));
    let mut cp = ClassPlan::default();
    cp.scan(&snap.accounts, &view, Some(&fc), 0.0, NOW);
    let class = cp.last().expect("a class plan");
    let out = [Limits::STEADY, Limits::BALANCED, Limits::FULL]
        .into_iter()
        .map(|lim| {
            let b = build(&a, &snap, &view, Some(&fc), class, &Standing::default(), &lim, None);
            let input = Input { accounts: &b.accounts, panes: &b.panes, young: b.young, window_full: KAPPA_FABLE, pi: b.pi, fleet_left: b.fleet_left, notices_left: lim.notices_per_hour, stale_feed: b.stale_feed, limits: lim };
            let r = pass::full(&mut Standing::default(), &input, marspot_agent::sched::drive::digest(&input), NOW);
            format!("{:?}\n{:?}", class.0, r.plan)
        })
        .collect();
    let _ = std::fs::remove_dir_all(&root);
    out
}

#[test]
fn the_planners_summaries_from_the_account_are_byte_for_byte_the_ones_before_under_each_profile() {
    let mut before_in = Vec::new();
    let mut after_in = Vec::new();
    for n in 0..6 {
        let (a, credits) = row(n);
        let p = n as u8 + 1;
        before_in.extend(before(p, &a, Vec::new(), NOW));
        after_in.extend(account_in(&account(p, &a, credits.as_ref(), None, KAPPA_FABLE, NOW), NOW));
    }
    assert_eq!(before_in.len(), 5, "every row with a week reading is a target");
    let (was, now) = (summaries(&before_in, "before"), summaries(&after_in, "after"));
    assert_eq!(was.len(), 3);
    for (i, (w, n)) in was.iter().zip(&now).enumerate() {
        assert_eq!(w.as_bytes(), n.as_bytes(), "profile {i}");
    }
    assert!(was[0].contains("switches"), "a plan was made: {}", was[0]);
}
