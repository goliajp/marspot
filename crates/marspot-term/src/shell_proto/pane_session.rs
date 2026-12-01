//! PaneSession: a plugin or the supervisor holding one pane's input
//! for a while (begin, end, the keys it is sent, the user's way out).

use std::io;

use super::{decode_key_event, encode_key_event, WireKeyEvent, FIRST_WINDOW_ID};

/// PaneSession capability bits — packed into the u32 carried by
/// `PaneSessionBegin`.  Each capability gates one host-mediated
/// behaviour the plugin can ask for.
pub const PANE_SESSION_CAP_INPUT: u32 = 1 << 0;
pub const PANE_SESSION_CAP_LOCK_KEYS: u32 = 1 << 1;
pub const PANE_SESSION_CAP_FREEZE_GRID: u32 = 1 << 2;

pub fn encode_pane_session_begin(session_id: u64, caps: u32) -> Vec<u8> {
    let mut v = Vec::with_capacity(12);
    v.extend_from_slice(&session_id.to_le_bytes());
    v.extend_from_slice(&caps.to_le_bytes());
    v
}

pub fn decode_pane_session_begin(payload: &[u8]) -> io::Result<(u64, u32)> {
    if payload.len() != 12 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "pane_session_begin payload != 12 bytes (got {})",
                payload.len()
            ),
        ));
    }
    let sid = u64::from_le_bytes(payload[0..8].try_into().unwrap());
    let caps = u32::from_le_bytes(payload[8..12].try_into().unwrap());
    Ok((sid, caps))
}

pub fn encode_pane_session_end(session_id: u64) -> Vec<u8> {
    session_id.to_le_bytes().to_vec()
}

pub fn decode_pane_session_end(payload: &[u8]) -> io::Result<u64> {
    if payload.len() != 8 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "pane_session_end payload != 8 bytes",
        ));
    }
    Ok(u64::from_le_bytes(payload.try_into().unwrap()))
}

/// PaneSessionKey payload: `session_id u64 LE` + the existing
/// WireKeyEvent encoding (variable-length).  Plugin handler decodes
/// the WireKeyEvent the same way the regular KeyEvent path does.
pub fn encode_pane_session_key(session_id: u64, ev: &WireKeyEvent) -> Vec<u8> {
    // Pane sessions are addressed by session id, which is window-blind
    // — the plugin holding the pane does not care which window it is
    // drawn in — so the embedded key event carries a placeholder id
    // that the decoder drops.
    let mut v = session_id.to_le_bytes().to_vec();
    encode_key_event(ev, FIRST_WINDOW_ID, &mut v);
    v
}

pub fn decode_pane_session_key(payload: &[u8]) -> io::Result<(u64, WireKeyEvent)> {
    if payload.len() < 8 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "pane_session_key payload < 8 bytes",
        ));
    }
    let sid = u64::from_le_bytes(payload[0..8].try_into().unwrap());
    let (ev, _window_id) = decode_key_event(&payload[8..])?;
    Ok((sid, ev))
}

pub fn encode_pane_session_user_escape(session_id: u64) -> Vec<u8> {
    session_id.to_le_bytes().to_vec()
}

pub fn decode_pane_session_user_escape(payload: &[u8]) -> io::Result<u64> {
    if payload.len() != 8 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "pane_session_user_escape payload != 8 bytes",
        ));
    }
    Ok(u64::from_le_bytes(payload.try_into().unwrap()))
}
