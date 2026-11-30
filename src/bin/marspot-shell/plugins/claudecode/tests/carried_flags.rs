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
