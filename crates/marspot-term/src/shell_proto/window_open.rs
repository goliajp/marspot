//! Reopening a saved window, and which saved window a window is.

use std::io;

/// Ask L1 to reopen a saved window, restoring its geometry from entry
/// `frame_index` of `window-state.bin`.  An index past the end of that
/// file is not an error — the window opens at the default rect.
/// `WindowOpenRequest` with this frame index is a USER action (move a
/// pane to a brand-new window), not a boot restore: L1 opens it at
/// the default rect and does NOT apply the crash-loop / generation
/// gates that guard automatic restores.
pub const WINDOW_OPEN_USER: u32 = u32::MAX;

pub fn encode_window_open_request(frame_index: u32) -> Vec<u8> {
    frame_index.to_le_bytes().to_vec()
}

/// `WINDOW_OPEN_USER` request carrying a placement hint: the window
/// opens centred on `(x, y)` screen points (drag-to-desktop births a
/// window where the pane was dropped).  Old readers see only the
/// leading frame_index.
pub fn encode_window_open_request_at(frame_index: u32, x: f64, y: f64) -> Vec<u8> {
    let mut out = frame_index.to_le_bytes().to_vec();
    out.extend_from_slice(&x.to_le_bytes());
    out.extend_from_slice(&y.to_le_bytes());
    out
}

/// `(frame_index, hint)` — hint is `None` when the tail is absent or
/// zero (no meaningful screen point is ever exactly (0, 0) for a
/// centred window; the boot restore path never sends one).
pub fn decode_window_open_request_at(payload: &[u8]) -> io::Result<(u32, Option<(f64, f64)>)> {
    let idx = decode_window_open_request(payload)?;
    if payload.len() >= 20 {
        let x = f64::from_le_bytes(payload[4..12].try_into().unwrap());
        let y = f64::from_le_bytes(payload[12..20].try_into().unwrap());
        if x != 0.0 || y != 0.0 {
            return Ok((idx, Some((x, y))));
        }
    }
    Ok((idx, None))
}

pub fn decode_window_open_request(payload: &[u8]) -> io::Result<u32> {
    if payload.len() < 4 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "WINDOW_OPEN_REQUEST payload < 4 bytes",
        ));
    }
    Ok(u32::from_le_bytes(payload[0..4].try_into().unwrap()))
}

/// The key of the saved record `window_id` is, so L1 can name it when
/// the window closes.  Sent whenever
/// the core binds a window to a key.  Payload: `window_id u32 LE`,
/// `key u64 LE`.
pub fn encode_window_key(window_id: u32, key: u64) -> Vec<u8> {
    let mut out = window_id.to_le_bytes().to_vec();
    out.extend_from_slice(&key.to_le_bytes());
    out
}

pub fn decode_window_key(payload: &[u8]) -> io::Result<(u32, u64)> {
    if payload.len() < 12 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "WINDOW_KEY payload < 12 bytes"));
    }
    let window_id = u32::from_le_bytes(payload[0..4].try_into().unwrap());
    Ok((window_id, u64::from_le_bytes(payload[4..12].try_into().unwrap())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_key_round_trips_and_a_short_payload_is_refused() {
        let p = encode_window_key(7, u64::MAX - 3);
        assert_eq!(decode_window_key(&p).unwrap(), (7, u64::MAX - 3));
        assert!(decode_window_key(&p[..11]).is_err());
    }
}
