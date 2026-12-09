use marspot_term::id_hash::IdMap;

use super::*;
use super::super::burn::{Speeds, usage_of};
use marspot_agent::sched::drive::leave::RHO0;
use marspot::cc_usage::{CcAccount, CcModelLimit};

const NOW: i64 = 1_795_530_644;

/// Fable at 90%, the week at a fifth, no speed known yet.
fn p1() -> CcAccount {
    let reset = NOW + 3 * 86_400;
    CcAccount {
        name: "Claude 1".into(),
        email: "p1".into(),
        status: "allowed".into(),
        util_5h: None,
        util_7d: Some(0.2),
        reset_5h: None,
        reset_7d: Some(reset),
        model_limits: vec![CcModelLimit { label: "Fable".into(), util: Some(0.9), reset: Some(reset), span_secs: Some(604_800) }],
        collected_at: NOW,
        limits_as_of: None,
        as_of_5h: None,
        as_of_7d: None,
        tier: "default_claude_max_20x".into(),
        login: Default::default(),
        read_at_profile: None,
        account_id: None,
    }
}

/// Where no speed is measured, only the Fable panes on an account are
/// taken to fill its Fable cap: ten Opus panes on it leave a Fable pane
/// its ten points.
#[test]
fn quota_fable_speed_where_none_is_measured_counts_only_the_fable_panes() {
    let a = p1();
    let rooms = vec![(1u8, super::super::rooms::room_of(&a, NOW))];
    let speeds = Speeds::default();
    let profiles = vec![(1u8, Some("p1".to_string()))];
    let opus: Vec<Taking> = (0..10).map(|sid| (sid, 1u8, Some("opus-5-5"))).collect();
    let plan_opus = plan(&speeds, &rooms, &[usage_of(&a)], &profiles, &opus, &IdMap::default(), &IdMap::default(), NOW);
    let h = plan_opus.lasts(1, Some("fable-5"), RHO0);
    // the week: 0.8 / (10 + 1) panes' 0.006 is twelve hours; Fable on its
    // own would be 0.1 * KAPPA_FABLE / 0.006, over eight
    assert!(h > TARGET_H, "{h}");

    let fable: Vec<Taking> = (0..10).map(|sid| (sid, 1u8, Some("fable-5"))).collect();
    let plan_fable = plan(&speeds, &rooms, &[usage_of(&a)], &profiles, &fable, &IdMap::default(), &IdMap::default(), NOW);
    let h = plan_fable.lasts(1, Some("fable-5"), RHO0);
    assert!(h < 1.0, "ten Fable panes fill ten points of Fable within the hour: {h}");
}

/// What the panes sent this pass are counted against where they went.
#[test]
fn quota_placed_panes_count_against_their_target() {
    let a = p1();
    let rooms = vec![(1u8, super::super::rooms::room_of(&a, NOW))];
    let speeds = Speeds::default();
    let profiles = vec![(1u8, Some("p1".to_string()))];
    let mut p = plan(&speeds, &rooms, &[usage_of(&a)], &profiles, &[], &IdMap::default(), &IdMap::default(), NOW);
    let before = p.lasts(1, Some("opus-5-5"), 0.1);
    assert!((before - 8.0).abs() < 1e-9, "{before}");
    p.place(1, Some("opus-5-5"), 0.1);
    let after = p.lasts(1, Some("opus-5-5"), 0.1);
    assert!((after - 4.0).abs() < 1e-9, "{after}");
}

/// A pane a person placed on a short account is the one that stays
/// there; the slowest pane leaves with the rest.
#[test]
fn quota_a_pane_placed_by_hand_stays_on_a_short_account_in_place_of_the_slowest() {
    let a = CcAccount { util_7d: Some(0.999), ..p1() };
    let rooms = vec![(1u8, super::super::rooms::room_of(&a, NOW))];
    let speeds = Speeds::default();
    let profiles = vec![(1u8, Some("p1".to_string()))];
    let panes: Vec<Taking> = (0..3).map(|sid| (sid, 1u8, Some("opus-5-5"))).collect();
    let mut p = plan(&speeds, &rooms, &[usage_of(&a)], &profiles, &panes, &IdMap::default(), &IdMap::default(), NOW);
    assert!(p.parts.values().all(|x| x.short), "{:?}", p.parts);
    assert!(p.part(0).stays && !p.part(2).stays);
    super::super::leave_early::hold_picked(&mut p, |sid| sid == 2);
    assert!(!p.part(0).stays && !p.part(1).stays && p.part(2).stays, "{:?}", p.parts);
}
