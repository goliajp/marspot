use std::net::Ipv6Addr;

use marspot_remote_proto::pairing::Pairing;

use super::{RemoteClient, with_input};
use crate::handshake::{Fresh, Pair};
use crate::{Client, Error};

pub(super) struct Offer {
    identity: [u8; 32],
    key: [u8; 32],
}

impl Drop for Offer {
    fn drop(&mut self) {
        crate::prim::zero(&mut self.key);
    }
}

impl Offer {
    pub(super) fn start(self, client: &mut Client, input: &[u8]) -> Result<Vec<u8>, Error> {
        let (ephemeral, rest) = input.split_first_chunk().ok_or(Error::Malformed)?;
        let (nonce, rest) = rest.split_first_chunk().ok_or(Error::Malformed)?;
        let (device_public, id) = rest.split_first_chunk().ok_or(Error::Malformed)?;
        let fresh = Fresh {
            ephemeral: *ephemeral,
            nonce: *nonce,
        };
        let pair = Pair {
            key: self.key,
            device_public: *device_public,
        };
        client.start(self.identity, id, &fresh, Some(pair))
    }
}

fn valid_relay(relay: &str) -> bool {
    let Some((host, port)) = relay.rsplit_once(':') else {
        return false;
    };
    if port.len() > 5
        || !port.bytes().all(|b| b.is_ascii_digit())
        || !port.parse::<u16>().is_ok_and(|p| p != 0)
    {
        return false;
    }
    if let Some(ip) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        return ip.parse::<Ipv6Addr>().is_ok();
    }
    !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
}

/// Decode a pairing code, keeping its key in the native client for step 6.
///
/// # Safety
/// Non-null pointers must refer to a live, exclusively used handle and
/// readable input of `len` bytes that does not alias the handle or its output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mr_native_pairing_offer(
    client: *mut RemoteClient,
    unix_ms: f64,
    input: *const u8,
    len: usize,
) -> u32 {
    // SAFETY: input and the handle follow the caller contract above
    unsafe {
        with_input(client, input, len, |client, input| {
            client.pairing = None;
            let text = std::str::from_utf8(input).map_err(|_| Error::Malformed)?;
            let mut pairing = Pairing::decode(text).ok_or(Error::Malformed)?;
            let offer = Offer {
                identity: pairing.identity,
                key: pairing.key,
            };
            crate::prim::zero(&mut pairing.key);
            if !valid_relay(&pairing.relay) || !unix_ms.is_finite() || unix_ms < 0.0 {
                return Err(Error::Malformed);
            }
            if (pairing.expires as f64) * 1000.0 < unix_ms {
                return Err(Error::PairingExpired);
            }
            client.pairing = Some(offer);
            let mut endpoint = pairing.route.to_vec();
            endpoint.extend_from_slice(&pairing.identity);
            endpoint.extend_from_slice(pairing.relay.as_bytes());
            Ok(endpoint)
        })
    }
}
