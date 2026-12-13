//! The pairing string: what the studio shows (as a QR code or a link)
//! for one new device to pair with it.
//!
//! `mp1.` followed by base64url (no padding) of
//!
//! ```text
//! 0x01 | route id (16) | studio identity public key (32) | pairing key (32)
//!      | expires u64 BE (unix seconds) | web key fingerprint len u8 | fingerprint
//!      | relay address len u8 | relay address (utf-8, host:port)
//! ```
//!
//! The pairing key pairs one device and is good until `expires`; the
//! web key fingerprint is empty until signed web releases exist.  On
//! the web the string travels after `#pair=` in the page's address, which
//! a browser never sends to a server.

use crate::relay::ROUTE_LEN;

pub const PREFIX: &str = "mp1.";
const VERSION: u8 = 1;
const MAX_PAYLOAD: usize = 1 + ROUTE_LEN + 32 + 32 + 8 + 2 * (1 + u8::MAX as usize);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pairing {
    pub relay: String,
    pub route: [u8; ROUTE_LEN],
    pub identity: [u8; 32],
    pub key: [u8; 32],
    pub expires: u64,
    pub web_key: Vec<u8>,
}

impl Pairing {
    pub fn encode(&self) -> String {
        let mut b = vec![VERSION];
        b.extend_from_slice(&self.route);
        b.extend_from_slice(&self.identity);
        b.extend_from_slice(&self.key);
        b.extend_from_slice(&self.expires.to_be_bytes());
        let web = &self.web_key[..self.web_key.len().min(255)];
        b.push(web.len() as u8);
        b.extend_from_slice(web);
        let relay = &self.relay.as_bytes()[..self.relay.len().min(255)];
        b.push(relay.len() as u8);
        b.extend_from_slice(relay);
        format!("{PREFIX}{}", b64url(&b))
    }

    pub fn decode(s: &str) -> Option<Pairing> {
        let encoded = s.trim().strip_prefix(PREFIX)?;
        if encoded.len() > (4 * MAX_PAYLOAD).div_ceil(3) {
            return None;
        }
        let b = unb64url(encoded)?;
        let (&v, mut rest) = b.split_first()?;
        if v != VERSION {
            return None;
        }
        let mut take = |n: usize| {
            let (a, r) = rest.split_at_checked(n)?;
            rest = r;
            Some(a)
        };
        let route = take(ROUTE_LEN)?.try_into().ok()?;
        let identity = take(32)?.try_into().ok()?;
        let key = take(32)?.try_into().ok()?;
        let expires = u64::from_be_bytes(take(8)?.try_into().ok()?);
        let n = *take(1)?.first()? as usize;
        let web_key = take(n)?.to_vec();
        let n = *take(1)?.first()? as usize;
        let relay = String::from_utf8(take(n)?.to_vec()).ok()?;
        rest.is_empty().then_some(Pairing { relay, route, identity, key, expires, web_key })
    }
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn b64url(b: &[u8]) -> String {
    let mut out = String::new();
    for c in b.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..=c.len() {
            out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

fn unb64url(s: &str) -> Option<Vec<u8>> {
    let vals: Vec<u32> = s.bytes().map(|c| ALPHABET.iter().position(|&a| a == c).map(|p| p as u32)).collect::<Option<_>>()?;
    if vals.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::new();
    for c in vals.chunks(4) {
        let n = c.iter().enumerate().fold(0u32, |n, (i, v)| n | v << (18 - 6 * i));
        out.extend_from_slice(&n.to_be_bytes()[1..c.len()]);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(relay: &str, web: usize) -> Pairing {
        Pairing { relay: relay.into(), route: [1; 16], identity: [2; 32], key: [3; 32], expires: 1_900_000_000, web_key: vec![4; web] }
    }

    #[test]
    fn a_pairing_string_round_trips_at_every_length() {
        for (relay, web) in [("relay.example:4433", 0), ("r:1", 32), ("", 1), ("[::1]:4433", 2)] {
            let p = sample(relay, web);
            let s = p.encode();
            assert!(s.starts_with(PREFIX) && !s.contains('=') && !s.contains('+') && !s.contains('/'), "{s}");
            assert_eq!(Pairing::decode(&s), Some(p));
        }
    }

    // the web client's tests decode this same string
    #[test]
    fn a_fixed_string_is_what_the_web_client_reads() {
        let s = "mp1.AQEBAQEBAQEBAQEBAQEBAQECAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAAAAAHE_swAAEnJlbGF5LmV4YW1wbGU6NDQzMw";
        assert_eq!(sample("relay.example:4433", 0).encode(), s);
    }

    #[test]
    fn damaged_strings_are_refused() {
        let s = sample("relay.example:4433", 0).encode();
        assert_eq!(Pairing::decode(&s[..s.len() - 1]), None, "cut short");
        assert_eq!(Pairing::decode(&s.replacen("mp1.", "mp2.", 1)), None);
        assert_eq!(Pairing::decode(&format!("{s}AAAA")), None, "bytes after the end");
        assert_eq!(Pairing::decode("mp1.!!!!"), None);
    }

    #[test]
    fn base64url_matches_the_rfc_vectors() {
        assert_eq!(b64url(b"f"), "Zg");
        assert_eq!(b64url(b"fo"), "Zm8");
        assert_eq!(b64url(b"foo"), "Zm9v");
        assert_eq!(b64url(&[0xfb, 0xff]), "-_8");
        assert_eq!(unb64url("Zm9vYg"), Some(b"foob".to_vec()));
    }
}
