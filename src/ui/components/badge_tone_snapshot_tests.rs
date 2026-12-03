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

/// A two-digit account number is drawn whole in the badge at both
/// display scales: against `P1@opus`, the badge `P10@opus` changes the
/// first three of its cells and none of `@opus`, which a badge cut to a
/// fixed width would.
#[test]
fn chrome_a_two_digit_account_badge_is_drawn_whole() {
    let Ok(mut renderer) = crate::render_metal::MetalRenderer::new_headless() else {
        eprintln!("SKIPPED: no Metal device");
        return;
    };
    for scale in [1.0, 2.0] {
        let (cols, cell_w) = density_kit::at_scale(scale, || {
            let mut draw = |badge: &'static str| {
                let panes = [pane("api", badge, SessionState::Idle), pane("web", "P2@opus", SessionState::Idle)];
                let mut wr = crate::render_metal::WindowRender::new();
                let (rgba, (w, _), _) = super::scene_rgba(&mut renderer, &mut wr, None, (1500, 500), (2, 1), &panes, 1, |_, _, _| {}).expect("a frame");
                (rgba, w as usize)
            };
            let ((one, w), (ten, _)) = (draw("P1@opus"), draw("P10@opus"));
            let cols: Vec<usize> = (0..one.len() / 4).filter(|i| one[i * 4..i * 4 + 3] != ten[i * 4..i * 4 + 3]).map(|i| i % w).collect();
            (cols, renderer.cell_dims().0)
        });
        let (lo, hi) = (cols.iter().min().copied().expect("the badges differ"), cols.iter().max().copied().unwrap());
        let cells = (hi - lo + 1) as f64 / cell_w;
        assert!((2.0..=3.2).contains(&cells), "at {scale}x the change spans {cells:.2} cells, not P10's first three");
    }
}
