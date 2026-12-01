//! A toolbar icon drawn by the shell for the core; see `IconMaskWanted`.

use std::io;

pub fn encode_icon_mask_wanted(symbol: u16, point_px: u16) -> Vec<u8> {
    let mut v = Vec::with_capacity(4);
    v.extend_from_slice(&symbol.to_le_bytes());
    v.extend_from_slice(&point_px.to_le_bytes());
    v
}

pub fn decode_icon_mask_wanted(payload: &[u8]) -> io::Result<(u16, u16)> {
    if payload.len() < 4 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "ICON_MASK_WANTED payload < 4 bytes"));
    }
    Ok((u16::from_le_bytes([payload[0], payload[1]]), u16::from_le_bytes([payload[2], payload[3]])))
}

pub fn encode_icon_mask(symbol: u16, point_px: u16, side: u16, mask: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(6 + mask.len());
    v.extend_from_slice(&symbol.to_le_bytes());
    v.extend_from_slice(&point_px.to_le_bytes());
    v.extend_from_slice(&side.to_le_bytes());
    v.extend_from_slice(mask);
    v
}

/// `(symbol, point_px, side, mask)`; the mask must be exactly
/// `side * side` bytes.
pub fn decode_icon_mask(payload: &[u8]) -> io::Result<(u16, u16, u16, Vec<u8>)> {
    if payload.len() < 6 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "ICON_MASK payload < 6 bytes"));
    }
    let side = u16::from_le_bytes([payload[4], payload[5]]);
    let mask = &payload[6..];
    if mask.len() != side as usize * side as usize {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "ICON_MASK mask is not side * side bytes"));
    }
    Ok((
        u16::from_le_bytes([payload[0], payload[1]]),
        u16::from_le_bytes([payload[2], payload[3]]),
        side,
        mask.to_vec(),
    ))
}
