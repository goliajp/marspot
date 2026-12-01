//! The card over a pane marspot drives, centred in its pane, at both
//! display scales: a restore running, and an account switch that
//! failed.  Baselines `bench/ui/snapshots/chrome_pane_busy{,_failed}{,.2x}.png`.

use super::super::density_kit;
use super::super::pane_busy::{card_text, CardState};
use super::{pane, snapshot, PaneSpec};
use crate::session::SessionState;
use crate::shell_proto::{BusyEnd, BusyStep, BusyStepKind, BusyVerb, BusyWhy, PaneBusy, PaneFree};

pub(super) fn restore() -> PaneBusy {
    let step = |kind, arg: &str| BusyStep { kind, arg: arg.into() };
    PaneBusy {
        verb: BusyVerb::Restoring,
        why: BusyWhy::MachineRestarted,
        why_a: String::new(),
        why_b: String::new(),
        agent: "claude".into(),
        model: "fable5.2".into(),
        dir: "/home/u/work/devops".into(),
        steps: vec![
            step(BusyStepKind::StartShell, "/home/u/work/devops"),
            step(BusyStepKind::ApplyLaunchArgs, ""),
            step(BusyStepKind::ResumeConversation, "7febb16d"),
        ],
        current: 1,
        started_ms: 1_000_000,
        bound_ms: 60_000,
    }
}

fn switch() -> PaneBusy {
    let step = |kind, arg: &str| BusyStep { kind, arg: arg.into() };
    PaneBusy {
        verb: BusyVerb::SwitchingAccount,
        why: BusyWhy::AccountOut,
        why_a: "P3".into(),
        why_b: "P2".into(),
        steps: vec![
            step(BusyStepKind::NoticeSent, ""),
            step(BusyStepKind::QuitAgent, "claude"),
            step(BusyStepKind::StartOn, "P2"),
            step(BusyStepKind::ResumeConversation, "7febb16d"),
        ],
        ..restore()
    }
}

#[test]
pub(super) fn chrome_snapshot_pane_busy() {
    let text = card_text(&CardState::Busy(&restore()), "devops #5528", "/home/u", 1_012_000);
    let panes = [PaneSpec { notice: Some(text), busy: true, ..pane("devops", "", SessionState::Idle) }, pane("smix", "", SessionState::Active)];
    snapshot("chrome_pane_busy", (1200, 640), (2, 1), &panes, 0, |_, _, _| {});
}

#[test]
fn chrome_snapshot_pane_busy_2x() {
    density_kit::at_scale(2.0, chrome_snapshot_pane_busy);
}

#[test]
pub(super) fn chrome_snapshot_pane_busy_failed() {
    let busy = switch();
    let free = PaneFree { end: BusyEnd::TimedOut, step: 2, detail: "drew nothing in 20 s".into() };
    let text = card_text(&CardState::Failed(Some(&busy), &free), "devops #5528", "/home/u", 0);
    let panes = [PaneSpec { notice: Some(text), busy: true, ..pane("devops", "", SessionState::Idle) }, pane("smix", "", SessionState::Active)];
    snapshot("chrome_pane_busy_failed", (1200, 640), (2, 1), &panes, 0, |_, _, _| {});
}

#[test]
fn chrome_snapshot_pane_busy_failed_2x() {
    density_kit::at_scale(2.0, chrome_snapshot_pane_busy_failed);
}

/// The countdown before an unasked move, drawn as the busy card is.
/// Baselines `bench/ui/snapshots/chrome_pane_countdown{,.2x}.png`.
#[test]
pub(super) fn chrome_snapshot_pane_countdown() {
    use crate::shell_proto::PaneCountdown;
    use crate::ui::components::pane_countdown::countdown_text;
    let c = PaneCountdown { started_ms: 1_000_000, secs: 5, latest_ms: 1_060_000, row: "A1".into(), from: "P6".into(), to: "P9".into() };
    let text = countdown_text(&c, c.started_ms, 1_001_200);
    let panes = [PaneSpec { notice: Some(text), busy: true, ..pane("devops", "", SessionState::Idle) }, pane("smix", "", SessionState::Active)];
    snapshot("chrome_pane_countdown", (1200, 640), (2, 1), &panes, 0, |_, _, _| {});
}

#[test]
fn chrome_snapshot_pane_countdown_2x() {
    density_kit::at_scale(2.0, chrome_snapshot_pane_countdown);
}
