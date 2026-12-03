//! The handshake and liveness payloads, and what a reader of a
//! session's frames says it reads.

use std::io;

/// HELLO payload: protocol version the sender speaks (u32).
pub fn encode_hello(version: u32) -> Vec<u8> {
    version.to_le_bytes().to_vec()
}
pub fn decode_hello(payload: &[u8]) -> io::Result<u32> {
    if payload.len() != 4 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "HELLO payload != 4 bytes",
        ));
    }
    Ok(u32::from_le_bytes(payload[0..4].try_into().unwrap()))
}

/// HELLO_ACK: same shape as HELLO — version the receiver agrees on
/// (echoed back, so the sender knows both sides are aligned).
pub fn encode_hello_ack(version: u32) -> Vec<u8> {
    version.to_le_bytes().to_vec()
}
pub fn decode_hello_ack(payload: &[u8]) -> io::Result<u32> {
    decode_hello(payload)
}

/// PING / PONG payload: u32 LE nonce.  Shell rotates the nonce so it
/// can ignore Pongs from a previous Ping that arrived after a timeout.
pub fn encode_ping(nonce: u32) -> Vec<u8> {
    nonce.to_le_bytes().to_vec()
}
pub fn decode_ping(payload: &[u8]) -> io::Result<u32> {
    if payload.len() != 4 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "PING payload != 4 bytes",
        ));
    }
    Ok(u32::from_le_bytes(payload[0..4].try_into().unwrap()))
}
/// The PING the shell sends right before it kills or replaces a core:
/// the nonce, then a nonzero byte asking the core to write down what it
/// keeps pending before it answers.  A core that predates the byte
/// drops the frame and the shell's wait for the pong runs out.
pub fn encode_retire_ping(nonce: u32) -> Vec<u8> {
    let mut p = encode_ping(nonce);
    p.push(1);
    p
}
/// A PING's nonce and whether it is the one before a retire.
pub fn decode_any_ping(payload: &[u8]) -> io::Result<(u32, bool)> {
    match payload {
        [n @ .., retire] if n.len() == 4 => Ok((decode_ping(n)?, *retire != 0)),
        _ => Ok((decode_ping(payload)?, false)),
    }
}
pub fn encode_pong(nonce: u32) -> Vec<u8> {
    nonce.to_le_bytes().to_vec()
}
pub fn decode_pong(payload: &[u8]) -> io::Result<u32> {
    decode_ping(payload)
}

/// SESSION_FRAME_CELLS (core → session): the newest grid-region frame
/// layout the core reads, as the header's `version` names it: u32.
/// Sent first on every connection.  A session shows a core nothing but
/// twenty-byte frames until it has this from that core, and a session
/// from before the message drops it unread.
pub fn encode_frame_cells(version: u32) -> Vec<u8> {
    version.to_le_bytes().to_vec()
}
/// `None` for a payload that is not four bytes: read as a core that
/// reads nothing new.
pub fn decode_frame_cells(payload: &[u8]) -> Option<u32> {
    payload.try_into().ok().map(u32::from_le_bytes)
}

/// The longest version line either side sends or takes.
pub const VERSION_LINE_MAX: usize = 64;

/// CORE_VERSION (core → shell) and VERSION_FROM (shell → core): a
/// version line as the toolbar shows it, `0.24.0 (core 0.12.930)`, in
/// UTF-8.  A core sends its own after its `HelloAck`; the shell sends a
/// new core the line of the core it replaced, after that core's
/// `HelloAck`.  Each is sent once, and an image from before them skips
/// the type, so either side may be the older one.
pub fn encode_version_line(line: &str) -> Vec<u8> {
    line.as_bytes().to_vec()
}
/// Refuses an empty or overlong line and anything but printable ASCII:
/// the label is laid out one cell per character.
pub fn decode_version_line(payload: &[u8]) -> io::Result<String> {
    let bad = |why: &str| io::Error::new(io::ErrorKind::InvalidData, format!("version line {why}"));
    if payload.is_empty() || payload.len() > VERSION_LINE_MAX {
        return Err(bad("empty or longer than the limit"));
    }
    let line = std::str::from_utf8(payload).map_err(|_| bad("not UTF-8"))?;
    if !line.bytes().all(|b| b == b' ' || b.is_ascii_graphic()) {
        return Err(bad("has a character other than printable ASCII"));
    }
    Ok(line.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_line_round_trips_and_a_bad_one_is_refused() {
        let line = "0.24.0 (core 0.12.930)";
        assert_eq!(decode_version_line(&encode_version_line(line)).unwrap(), line);
        assert!(decode_version_line(b"").is_err());
        assert!(decode_version_line(&[b'1'; VERSION_LINE_MAX + 1]).is_err());
        assert!(decode_version_line(&[0xff, 0xfe]).is_err());
        assert!(decode_version_line(b"0.24.0\n(core)").is_err());
        assert!(decode_version_line("0.24.0 (core\u{ff10})".as_bytes()).is_err());
        assert!(decode_version_line("0.24.0\u{202e}".as_bytes()).is_err());
    }

    #[test]
    fn a_retire_ping_carries_its_nonce_and_its_flag() {
        assert_eq!(decode_any_ping(&encode_retire_ping(0xCAFE_BABE)).unwrap(), (0xCAFE_BABE, true));
        assert_eq!(decode_any_ping(&encode_ping(7)).unwrap(), (7, false));
        assert!(decode_any_ping(&[1, 2, 3]).is_err());
        assert!(decode_any_ping(&[1, 2, 3, 4, 1, 0]).is_err());
        // what a core from before the flag does with it
        assert!(decode_ping(&encode_retire_ping(7)).is_err());
    }
}
