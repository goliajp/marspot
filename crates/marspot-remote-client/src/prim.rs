//! The handshake's derivations over ring: every HKDF info, MAC input
//! and signed message is `"grpcx-e2e/1 " || label || 0x00 || context`,
//! so no value made for one purpose is valid for another.

use ring::{aead, digest, hkdf, hmac};

use crate::Error;

const PREFIX: &[u8] = b"grpcx-e2e/1 ";

/// A 32-byte key, zeroed when dropped.
pub struct Secret(pub [u8; 32]);

impl Drop for Secret {
    fn drop(&mut self) {
        zero(&mut self.0);
    }
}

pub fn zero(b: &mut [u8]) {
    for x in b.iter_mut() {
        // SAFETY: a valid, aligned, exclusively borrowed byte
        unsafe { std::ptr::write_volatile(x, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

pub fn info(label: &[u8], ctx: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(PREFIX.len() + label.len() + 1 + ctx.len());
    v.extend_from_slice(PREFIX);
    v.extend_from_slice(label);
    v.push(0);
    v.extend_from_slice(ctx);
    v
}

pub fn sha256(parts: &[&[u8]]) -> [u8; 32] {
    let mut c = digest::Context::new(&digest::SHA256);
    for p in parts {
        c.update(p);
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(c.finish().as_ref());
    out
}

struct Len(usize);

impl hkdf::KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

fn fill(prk: &hkdf::Prk, info: &[u8], out: &mut [u8]) {
    let parts = [info];
    // a 32-byte output is far inside HKDF-SHA256's limit
    if let Ok(okm) = prk.expand(&parts, Len(out.len())) {
        let _ = okm.fill(out);
    }
}

/// HKDF-Expand of the 32-byte PRK `prk` under a labelled info.
pub fn expand(prk: &[u8; 32], label: &[u8], ctx: &[u8], out: &mut [u8]) {
    fill(&hkdf::Prk::new_less_safe(hkdf::HKDF_SHA256, prk), &info(label, ctx), out);
}

pub fn expand32(prk: &[u8; 32], label: &[u8], ctx: &[u8]) -> Secret {
    let mut s = Secret([0u8; 32]);
    expand(prk, label, ctx, &mut s.0);
    s
}

/// The handshake secret: HKDF-Extract salted with the pairing key (all
/// zeroes when not pairing), then Expand under "handshake".
pub fn handshake_secret(dh: &[u8], salt: &[u8; 32]) -> Secret {
    let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, salt).extract(dh);
    let mut s = Secret([0u8; 32]);
    fill(&prk, &info(b"handshake", &[]), &mut s.0);
    s
}

pub fn mac(key: &[u8; 32], label: &[u8], data: &[u8; 32]) -> [u8; 32] {
    let tag = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), &info(label, data));
    let mut out = [0u8; 32];
    out.copy_from_slice(tag.as_ref());
    out
}

pub fn mac_verify(key: &[u8; 32], label: &[u8], data: &[u8; 32], tag: &[u8]) -> Result<(), Error> {
    hmac::verify(&hmac::Key::new(hmac::HMAC_SHA256, key), &info(label, data), tag).map_err(|_| Error::BadMac)
}

pub fn aead_key(key: &[u8; 32]) -> aead::LessSafeKey {
    aead::LessSafeKey::new(aead::UnboundKey::new(&aead::CHACHA20_POLY1305, key).expect("ChaCha20-Poly1305 takes a 32-byte key"))
}

/// Seal `plain` onto the end of `out` with its tag.
pub fn seal(key: &aead::LessSafeKey, nonce: [u8; 12], aad: &[u8], plain: &[u8], out: &mut Vec<u8>) -> Result<(), Error> {
    let mut buf = plain.to_vec();
    key.seal_in_place_append_tag(aead::Nonce::assume_unique_for_key(nonce), aead::Aad::from(aad), &mut buf).map_err(|_| Error::Internal)?;
    out.extend_from_slice(&buf);
    Ok(())
}

/// Open `sealed` (ciphertext and tag) in place; the plaintext's length.
pub fn open(key: &aead::LessSafeKey, nonce: [u8; 12], aad: &[u8], sealed: &mut [u8]) -> Option<usize> {
    key.open_in_place(aead::Nonce::assume_unique_for_key(nonce), aead::Aad::from(aad), sealed).ok().map(|p| p.len())
}
