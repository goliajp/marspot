//! Every claude start marspot makes in a pane finds the pane's flags by
//! the pane itself, with no observation of the shell needed: a restore
//! right after a restart has none yet.

use super::*;
use crate::plugins::handoff::{Agent, launch_flags};

fn line(op: pty_op::PtyOp) -> String {
    op.steps
        .iter()
        .filter_map(|s| match &s.kind {
            pty_op::StepKind::Send(b) if s.at_shell.is_some() && b.len() > 1 => Some(String::from_utf8_lossy(b).into_owned()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_cold_restore_a_cycle_and_a_wake_carry_the_pane_s_flags() {
    let _state = sandbox_state_dir();
    let flags = ["--add-dir", "/w/lib", "--append-system-prompt", "be brief"].map(String::from).to_vec();
    launch_flags::give(81, Agent::Claude, flags);
    let shell = pidtree::ProcId { pid: 4200, start_us: 1 };
    assert!(crate::observe::shared().latest().sessions.is_empty(), "nothing observed");
    let want = " --add-dir /w/lib --append-system-prompt 'be brief'";
    let cold = line(super::cold_restore::cold_restore_op(81, "u-1", None, shell, None, &known()).unwrap());
    assert!(cold.contains(want), "{cold}");
    let cycle = line(profile_cycle_op(Some(&resume_word()), "u-1", true, 4, fid(4242), None, 4200, None, &known(), 81).unwrap());
    assert!(cycle.contains(&format!("{want} -- ")), "the flags before the sentence: {cycle}");
    let wake = line(reclaim_op("u-1", None, Some(fid(1)), 4200, None, &known(), 81).unwrap());
    assert!(wake.contains(want), "{wake}");
    let other = line(reclaim_op("u-1", None, Some(fid(1)), 4200, None, &known(), 82).unwrap());
    assert!(!other.contains("--add-dir"), "another pane's: {other}");
}

/// The card over a restore and over an account switch names steps the
/// script has, so each is marked as it runs.
#[test]
fn a_restore_and_a_switch_carry_cards_whose_steps_the_script_has() {
    use marspot::shell_proto::{BusyVerb, BusyWhy};
    let _state = sandbox_state_dir();
    let shell = pidtree::ProcId { pid: 4200, start_us: 1 };
    let cold = super::cold_restore::cold_restore_op(81, "7febb16d-aaaa", None, shell, Some("/w/p"), &known()).unwrap();
    let card = cold.card.as_ref().expect("a card");
    assert_eq!((card.verb, card.why, card.dir.as_str()), (BusyVerb::Restoring, BusyWhy::MachineRestarted, "/w/p"));
    assert_eq!(card.steps.last().map(|s| s.arg.as_str()), Some("7febb16d"), "the conversation by its short id");
    assert!(pty_op::card::unmapped(&cold).is_empty(), "{:?}", pty_op::card::unmapped(&cold));

    let meta = BindMeta { profile_num: 3, ..super::support::pane_on_p1(std::path::Path::new("/w"), "u-1") };
    let op = profile_cycle_op(Some(&resume_word()), "u-1", true, 2, fid(4242), None, 4200, None, &known(), 81).unwrap();
    for (why, notice) in [(BusyWhy::AccountAsked, false), (BusyWhy::AccountOut, true), (BusyWhy::AccountMoved, true)] {
        let op = op.clone().card(super::cycle_op::cycle_card(&meta, 2, &known(), why));
        let card = op.card.as_ref().expect("a card");
        assert_eq!((card.verb, card.why_a.as_str(), card.why_b.as_str()), (BusyVerb::SwitchingAccount, "P3", "P2"));
        assert_eq!(card.steps.len(), if notice { 4 } else { 3 }, "the notice only when nobody asked: {why:?}");
        assert!(pty_op::card::unmapped(&op).is_empty(), "{:?}", pty_op::card::unmapped(&op));
    }
}
