//! PaneBadge payload: `session_id u64 LE, badge_len u16 LE, badge_utf8`,
//! then optionally `tone u8`.  Empty `badge_len` means "clear any badge
//! currently set for this session".  Caps `badge_len` at 64 bytes — a
//! sane upper bound for the right-edge decoration the title strip can
//! fit.
//!
//! The tone byte comes after the text so a reader that predates it
//! takes the text and ignores the rest.  Inside a process a toned badge
//! is its text after one leading mark, [`BADGE_WARN`] or
//! [`BADGE_ALERT`], which no badge text holds.

use std::io;

pub const PANE_BADGE_MAX_LEN: u16 = 64;

/// The leading mark of a badge to be drawn as a warning.
pub const BADGE_WARN: char = '\u{11}';
/// The leading mark of a badge to be drawn as a problem.
pub const BADGE_ALERT: char = '\u{12}';

/// A badge's tone and its text: 0 plain, 1 warning, 2 problem.
pub fn badge_tone(badge: &str) -> (u8, &str) {
    match badge.chars().next() {
        Some(BADGE_WARN) => (1, &badge[BADGE_WARN.len_utf8()..]),
        Some(BADGE_ALERT) => (2, &badge[BADGE_ALERT.len_utf8()..]),
        _ => (0, badge),
    }
}

/// `text` marked with `tone`, as [`badge_tone`] reads it.  An empty
/// badge stays empty: there is nothing to draw in a tone.
pub fn toned_badge(tone: u8, text: &str) -> String {
    let mark = match tone {
        1 => Some(BADGE_WARN),
        2 => Some(BADGE_ALERT),
        _ => None,
    };
    match mark.filter(|_| !text.is_empty()) {
        Some(m) => format!("{m}{text}"),
        None => text.to_string(),
    }
}

pub fn encode_pane_badge(session_id: u64, badge: &str) -> Vec<u8> {
    let (tone, text) = badge_tone(badge);
    let bytes = text.as_bytes();
    let n = bytes.len().min(PANE_BADGE_MAX_LEN as usize);
    let mut out = Vec::with_capacity(8 + 2 + n + 1);
    out.extend_from_slice(&session_id.to_le_bytes());
    out.extend_from_slice(&(n as u16).to_le_bytes());
    out.extend_from_slice(&bytes[..n]);
    if tone != 0 {
        out.push(tone);
    }
    out
}

/// The session and the badge, its tone as the leading mark.
pub fn decode_pane_badge(payload: &[u8]) -> io::Result<(u64, String)> {
    if payload.len() < 10 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "pane_badge payload < 10 bytes"));
    }
    let session_id = u64::from_le_bytes(payload[0..8].try_into().unwrap());
    let n = u16::from_le_bytes(payload[8..10].try_into().unwrap()) as usize;
    if n > PANE_BADGE_MAX_LEN as usize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("pane_badge len {} > cap {}", n, PANE_BADGE_MAX_LEN),
        ));
    }
    if payload.len() < 10 + n {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "pane_badge payload truncated before body"));
    }
    let text = String::from_utf8_lossy(&payload[10..10 + n]);
    // a tone this reader does not know is drawn plain
    let tone = payload.get(10 + n).copied().unwrap_or(0);
    Ok((session_id, toned_badge(tone, &text)))
}

#[cfg(test)]
mod tests {
    use super::super::MsgType;
    use super::*;

    #[test]
    fn pane_badge_roundtrip_carries_text() {
        let p = encode_pane_badge(7, "cc:3ad170c8");
        let (sid, badge) = decode_pane_badge(&p).unwrap();
        assert_eq!(sid, 7);
        assert_eq!(badge, "cc:3ad170c8");
        assert_eq!(MsgType::from_u32(41), Some(MsgType::PaneBadge));
    }

    #[test]
    fn pane_badge_empty_means_clear() {
        let p = encode_pane_badge(9, "");
        let (sid, badge) = decode_pane_badge(&p).unwrap();
        assert_eq!(sid, 9);
        assert!(badge.is_empty());
    }

    #[test]
    fn pane_badge_truncates_at_cap() {
        let long = "x".repeat(PANE_BADGE_MAX_LEN as usize + 10);
        let p = encode_pane_badge(1, &long);
        let (_sid, badge) = decode_pane_badge(&p).unwrap();
        assert_eq!(badge.len(), PANE_BADGE_MAX_LEN as usize);
    }

    #[test]
    fn pane_badge_rejects_short_payload() {
        let err = decode_pane_badge(&[0u8; 9]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    /// The tone goes after the text: the frame an older reader takes is
    /// the plain badge, and a frame without one decodes plain.
    #[test]
    fn a_tone_rides_after_the_text_where_an_older_reader_does_not_look() {
        for tone in [1u8, 2] {
            let toned = toned_badge(tone, "P6@opus");
            let p = encode_pane_badge(3, &toned);
            assert_eq!(p.len(), 10 + "P6@opus".len() + 1);
            assert_eq!(&p[10..17], b"P6@opus", "the text an older reader takes");
            let (_, back) = decode_pane_badge(&p).unwrap();
            assert_eq!(badge_tone(&back), (tone, "P6@opus"));
        }
        let plain = encode_pane_badge(3, "P6@opus");
        assert_eq!(plain.len(), 17);
        assert_eq!(badge_tone(&decode_pane_badge(&plain).unwrap().1), (0, "P6@opus"));
        assert_eq!(toned_badge(2, ""), "", "an empty badge has no tone");
        let mut unknown = plain.clone();
        unknown.push(9);
        assert_eq!(decode_pane_badge(&unknown).unwrap().1, "P6@opus");
    }
}
