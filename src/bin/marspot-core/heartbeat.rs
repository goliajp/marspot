//! The core loop's periodic heartbeat line.

use super::*;

/// The loop's turn after `frame`; every 300th logs where the key
/// window's focused pane is.
pub(super) fn tick(app: &CoreApp, frame: u64, start: Instant) -> u64 {
    let frame = frame + 1;
    if !frame.is_multiple_of(300) {
        return frame;
    }
    let t = start.elapsed().as_secs_f64();
    // The focused pane of the key window — indexing blindly
    // would panic on a window that is mid-restore and holds no
    // panes yet.
    let kw = app.key_window;
    let (state, cols, rows) = match win!(app, kw).try_focused_pane() {
        Some(p) => (
            match p.session().state() {
                SessionState::Active => "active",
                SessionState::Idle => "idle",
                SessionState::Exited => "exited",
            },
            p.session().grid().cols(),
            p.session().grid().rows(),
        ),
        None => ("none", 0, 0),
    };
    lx_debug!(
        "core.heartbeat",
        "periodic heartbeat",
        frame = frame,
        t_s = format!("{t:.1}"),
        windows = app.windows.len(),
        panes = app.total_panes(),
        key_window = win!(app, kw).window_id,
        focused = win!(app, kw).focused_idx,
        state = state,
        cols = cols,
        rows = rows
    );
    frame
}
