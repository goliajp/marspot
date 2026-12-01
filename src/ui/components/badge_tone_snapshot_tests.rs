//! Pane badges in their three tones, at both display scales: plain, a
//! warning, a problem.  Baselines
//! `bench/ui/snapshots/chrome_badge_tones{,.2x}.png`.

use super::super::density_kit;
use super::{pane, snapshot};
use crate::session::SessionState;

#[test]
pub(super) fn chrome_snapshot_badge_tones() {
    let panes = [
        pane("api", "P2@fable·max", SessionState::Idle),
        pane("web", "\u{11}P6@fable·max", SessionState::Active),
        pane("ops", "\u{12}P7@opus", SessionState::Idle),
    ];
    assert_eq!(crate::shell_proto::badge_tone(panes[1].badge), (1, "P6@fable·max"));
    assert_eq!(crate::shell_proto::badge_tone(panes[2].badge), (2, "P7@opus"));
    snapshot("chrome_badge_tones", (1500, 500), (3, 1), &panes, 1, |_, _, _| {});
}

#[test]
fn chrome_snapshot_badge_tones_2x() {
    density_kit::at_scale(2.0, chrome_snapshot_badge_tones);
}
