//! The `MouseUp` payload: a mouse event with the window under the
//! pointer at release, and where in it.

use std::io;

use super::{decode_mouse, encode_mouse};

/// `MouseUp` grows a second trailing id: the marspot window under the
/// pointer at release time (0 = none).  RFC-005 step 5's drag-a-pane-
/// between-windows needs it — AppKit keeps delivering the drag to the
/// window that took the press, so only L1 (which owns the NSWindows)
/// can say where the pointer actually ended up.  An old reader stops
/// at its own tail and never sees it; a new reader missing the tail
/// (old shell) reads 0 = "no drop target", which cancels the drag —
/// the safe end of the deal.
/// …and, since RFC-006, the release point: physical coords in the
/// drop window when `drop_window_id ≠ 0`, SCREEN POINTS when it is 0
/// (the only case that needs screen space — placing the new window a
/// drag-to-desktop births).
pub fn encode_mouse_up(
    x: f64,
    y: f64,
    mods: u8,
    window_id: u32,
    drop_window_id: u32,
    drop_x: f64,
    drop_y: f64,
) -> Vec<u8> {
    let mut out = encode_mouse(x, y, mods, window_id);
    out.extend_from_slice(&drop_window_id.to_le_bytes());
    out.extend_from_slice(&drop_x.to_le_bytes());
    out.extend_from_slice(&drop_y.to_le_bytes());
    out
}

/// `(x, y, mods, window_id, drop_window_id, drop_x, drop_y)`.
pub fn decode_mouse_up(payload: &[u8]) -> io::Result<(f64, f64, u8, u32, u32, f64, f64)> {
    let (x, y, mods, win) = decode_mouse(payload)?;
    let drop = if payload.len() >= 25 {
        u32::from_le_bytes(payload[21..25].try_into().unwrap())
    } else {
        0
    };
    let (dx, dy) = if payload.len() >= 41 {
        (
            f64::from_le_bytes(payload[25..33].try_into().unwrap()),
            f64::from_le_bytes(payload[33..41].try_into().unwrap()),
        )
    } else {
        (0.0, 0.0)
    };
    Ok((x, y, mods, win, drop, dx, dy))
}
