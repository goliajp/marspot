use super::{AttachedGeometry, ShellWindow};
use crate::surfaces::SurfacePair;

fn window() -> ShellWindow {
    ShellWindow::new(2, 1)
}

/// After a shell self-update, windows two and three had only their
/// waiting pairs when the core died, and the replay into the new core
/// skipped both: they stayed black.
#[test]
fn a_window_never_drawn_in_is_sized_from_its_waiting_pair() {
    let mut w = window();
    w.pending_surfaces = Some(SurfacePair::create(640, 400).expect("pair"));
    assert_eq!(w.known_px(2.0), Some((640, 400)));
}

/// A resize made a new pair and the core died before drawing in it:
/// the new core must start at the new size, or nothing tells it until
/// the next resize.
#[test]
fn the_waiting_pair_comes_before_the_live_one() {
    let mut w = window();
    w.surfaces = Some(SurfacePair::create(800, 600).expect("pair"));
    w.pending_surfaces = Some(SurfacePair::create(640, 400).expect("pair"));
    assert_eq!(w.known_px(2.0), Some((640, 400)));
    w.pending_surfaces = None;
    assert_eq!(w.known_px(2.0), Some((800, 600)));
}

#[test]
fn a_window_without_a_pair_is_sized_from_its_view() {
    let mut w = window();
    w.last_saved_window = Some((10.0, 20.0, 500.0, 300.0, 1));
    assert_eq!(w.known_px(2.0), Some((1000, 600)), "the saved frame in points, at the backing scale");
    w.last_attached = Some(AttachedGeometry { w_px: 1200, h_px: 700, scale: 2.0, lights_right_phys: 0.0 });
    assert_eq!(w.known_px(2.0), Some((1200, 700)), "what the last core was told comes before the saved frame");
}

#[test]
fn a_window_with_nothing_known_has_no_size() {
    assert_eq!(window().known_px(2.0), None);
}
