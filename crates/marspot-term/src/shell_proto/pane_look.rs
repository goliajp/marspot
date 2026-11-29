//! How the shell has the core draw a pane, shell → core: how far it
//! recedes, whether its picture is held, whether it is a kept pane
//! whose agent does not run.

use std::io;

/// PaneRecede payload: `session_id u64 LE, level u32 LE`.
pub fn encode_pane_recede(session_id: u64, level: u32) -> Vec<u8> {
    let mut v = Vec::with_capacity(12);
    v.extend_from_slice(&session_id.to_le_bytes());
    v.extend_from_slice(&level.to_le_bytes());
    v
}

pub fn decode_pane_recede(payload: &[u8]) -> io::Result<(u64, u32)> {
    if payload.len() < 12 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "PaneRecede payload too short",
        ));
    }
    let sid = u64::from_le_bytes(payload[0..8].try_into().unwrap());
    let level = u32::from_le_bytes(payload[8..12].try_into().unwrap());
    Ok((sid, level))
}

/// PaneHoldGrid payload: `session_id u64 LE, on u8` (1 = hold).
pub fn encode_pane_hold_grid(session_id: u64, on: bool) -> Vec<u8> {
    let mut v = Vec::with_capacity(9);
    v.extend_from_slice(&session_id.to_le_bytes());
    v.push(on as u8);
    v
}

pub fn decode_pane_hold_grid(payload: &[u8]) -> io::Result<(u64, bool)> {
    if payload.len() < 9 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "PaneHoldGrid payload too short",
        ));
    }
    let sid = u64::from_le_bytes(payload[0..8].try_into().unwrap());
    Ok((sid, payload[8] != 0))
}

/// PaneKept payload: `session_id u64 LE, marked u8` (1 = the kept
/// pane's agent does not run, and it is left to the person).
pub fn encode_pane_kept(session_id: u64, marked: bool) -> Vec<u8> {
    let mut v = Vec::with_capacity(9);
    v.extend_from_slice(&session_id.to_le_bytes());
    v.push(marked as u8);
    v
}

pub fn decode_pane_kept(payload: &[u8]) -> io::Result<(u64, bool)> {
    let Some((sid, rest)) = payload.split_first_chunk::<8>() else {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "PaneKept payload too short"));
    };
    let Some(&marked) = rest.first() else {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "PaneKept payload too short"));
    };
    Ok((u64::from_le_bytes(*sid), marked != 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_mark_round_trips_and_a_short_one_is_refused() {
        assert_eq!(decode_pane_kept(&encode_pane_kept(7, true)).unwrap(), (7, true));
        assert_eq!(decode_pane_kept(&encode_pane_kept(7, false)).unwrap(), (7, false));
        assert!(decode_pane_kept(&[0; 8]).is_err());
        assert_eq!(decode_pane_recede(&encode_pane_recede(3, 2)).unwrap(), (3, 2));
        assert_eq!(decode_pane_hold_grid(&encode_pane_hold_grid(3, true)).unwrap(), (3, true));
    }
}
