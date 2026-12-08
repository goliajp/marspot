//! The allocation's move of a gemini pane whose model is refused (row
//! C1) judged by the switch rules: a gemini started by hand or switched
//! from the menu stays until a refusal newer than that, a live move
//! counts down first, and its card says no notice went.

use marspot::shell_proto::{BusyStepKind, BusyWhy};

use super::*;
use crate::plugins::gemini::switch_rules::switch_card;

const GEMINI: ProcId = ProcId { pid: i32::MAX - 1, start_us: 5 };

#[test]
fn a_gemini_started_by_hand_stays_until_a_refusal_newer_than_the_start() {
    let mut w = World::new("gemini-rules-hand", true);
    let host = Recorder::default();
    w.plugin.guard.screen = |_| None;
    w.plugin.guard.saw(&host, SID, GEMINI, Some(1), Some("shell".into()), None);
    assert!(w.pass(AgentAllocation::Live).is_empty(), "held where it was started");
    // the refusal the move is for came after the start
    w.plugin.guard.refused(&host, SID, crate::plugins::claudecode::rooms::unix_now() + 1);
    assert_eq!(w.pass(AgentAllocation::Live), [(SID, "gemini.profile_switch")]);
}

/// The turn that met the limit failed, so its end lets nothing go, and
/// the session file has no refusal: the dialog is the one sign of it.
#[test]
fn a_quota_dialog_on_screen_ends_a_start_by_hand() {
    let mut w = World::new("gemini-rules-dialog", true);
    let host = Recorder::default();
    w.plugin.guard.screen = |_| None;
    // the gemini the tick sees, started when `seen` says
    let hand = ProcId { pid: GEMINI.pid, start_us: (NOW - 3600) as u64 * 1_000_000 };
    w.plugin.guard.saw(&host, SID, hand, Some(1), Some("shell".into()), None);
    let (now, quiet) = (crate::plugins::claudecode::rooms::unix_now() + 1, Duration::from_secs(120));
    assert!(w.pass_with(AgentAllocation::Live, seen(None, quiet), now).is_empty(), "no refusal seen");
    w.plugin.alloc.looks.clear();
    w.plugin.alloc.screen = |_| Some("│ Usage limit reached for gemini-3-pro-preview. Your quota will reset after 2h. │\n│ ● 1. Stop │".into());
    assert_eq!(w.pass_with(AgentAllocation::Live, seen(None, quiet), now), [(SID, "gemini.profile_switch")]);
}

#[test]
fn a_menu_switch_is_a_pick_the_allocation_leaves() {
    let mut w = World::new("gemini-rules-pick", true);
    w.plugin.guard.screen = |_| None;
    w.plugin.guard.picked(&Recorder::default(), SID, 1);
    assert!(w.pass(AgentAllocation::Live).is_empty());
}

/// While a switch from the menu runs, the old gemini's quota dialog is
/// still on the screen; only a gemini started after the pick speaks
/// for the account picked.
#[test]
fn the_dialog_of_the_gemini_a_pick_replaces_does_not_end_the_pick() {
    let mut w = World::new("gemini-rules-pick-dialog", true);
    w.plugin.guard.screen = |_| None;
    w.plugin.guard.picked(&Recorder::default(), SID, 1);
    let (now, quiet) = (crate::plugins::claudecode::rooms::unix_now() + 1, Duration::from_secs(120));
    w.plugin.alloc.screen = |_| Some("│ Usage limit reached for gemini-3-pro-preview. Your quota will reset after 2h. │\n│ ● 1. Stop │".into());
    // `seen` has its gemini started an hour before the pick
    assert!(w.pass_with(AgentAllocation::Live, seen(None, quiet), now).is_empty(), "the pick holds");
    w.plugin.alloc.looks.clear();
    let new = AllocSeen { started_at: now, ..seen(None, quiet) };
    assert_eq!(w.pass_with(AgentAllocation::Live, new, now + 30), [(SID, "gemini.profile_switch")], "the new gemini refused");
}

/// A pane another agent's menu handed to gemini is held as a pick noted
/// once that gemini was already up; the gemini replaced no gemini, so
/// its own quota dialog ends the hold.
#[test]
fn the_dialog_of_a_gemini_handed_the_pane_ends_the_hand_off() {
    use crate::plugins::handoff::{Agent, handed};
    let mut w = World::new("gemini-rules-handed-dialog", true);
    w.plugin.guard.screen = |_| None;
    let up = crate::plugins::claudecode::rooms::unix_now();
    handed::handed(handed::Handed { sid: SID, to: Agent::Gemini, profile: 1, at: up });
    w.plugin.guard.take_handed(&Recorder::default(), Agent::Gemini);
    let (now, quiet) = (up + 30, Duration::from_secs(120));
    let new = || AllocSeen { started_at: up - 1, ..seen(None, quiet) };
    assert!(w.pass_with(AgentAllocation::Live, new(), now).is_empty(), "held where it was handed");
    w.plugin.alloc.looks.clear();
    w.plugin.alloc.screen = |_| Some("│ Usage limit reached for gemini-3-pro-preview. Your quota will reset after 2h. │\n│ ● 1. Stop │".into());
    assert_eq!(w.pass_with(AgentAllocation::Live, new(), now + 1), [(SID, "gemini.profile_switch")], "its own dialog");
}

#[test]
fn a_live_move_counts_down_before_it_is_made() {
    crate::plugins::claudecode::countdown::count_in_this_test();
    let mut w = World::new("gemini-rules-count", true);
    w.plugin.guard.screen = |_| None;
    assert!(w.pass(AgentAllocation::Live).is_empty(), "not before the count ran out");
    assert_eq!(w.plugin.guard.running_row(SID), Some(marspot_agent::switch::rules::Row::C1));
}

#[test]
fn the_card_says_no_notice_went() {
    let w = World::new("gemini-rules-card", true);
    let pane = w.plugin.panes[&SID].clone();
    for why in [BusyWhy::AccountMoved, BusyWhy::AccountAsked] {
        let card = switch_card(&pane, 2, why, ID);
        assert!(!card.steps.iter().any(|s| s.kind == BusyStepKind::NoticeSent), "{why:?}");
    }
}
