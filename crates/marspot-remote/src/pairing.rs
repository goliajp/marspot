//! Pairing a new device.
//!
//! `marspot-remote pair` writes a one-time offer, `pairing.offer` in the
//! remote directory (mode 0600: `<pairing key, hex> <expires, unix
//! seconds>`), and prints the pairing string for it.  The running
//! process uses the offer for the first pairing handshake that proves
//! it, records the device, and removes the offer; a proven handshake it
//! refuses (the device's id under another key, a full table) removes it
//! too.  An offer opened after the proof stays.  An offer past its time
//! is not used.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use marspot_remote_proto::pairing::Pairing;

use crate::keys::{self, hex, unhex};

/// How long an offer is good for.
pub const VALID_FOR_S: u64 = 300;
const FILE: &str = "pairing.offer";

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Open an offer, replacing any earlier one, and return its pairing
/// string; `relay` is where devices reach the relay.
pub fn offer(dir: &Path, relay: &str) -> io::Result<String> {
    let identity = keys::identity(dir)?;
    let route = crate::studio_link::route_of(&keys::route_key(identity.seed())?.public_key());
    let mut key = [0u8; 32];
    grpcx_crypto::fill_random(&mut key).map_err(|e| io::Error::other(format!("{e:?}")))?;
    let expires = now() + VALID_FOR_S;
    let tmp = dir.join(format!("{FILE}.tmp"));
    let _ = fs::remove_file(&tmp);
    let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    writeln!(f, "{} {expires}", hex(&key))?;
    fs::rename(&tmp, dir.join(FILE))?;
    let p = Pairing { relay: relay.into(), route, identity: identity.public_key(), key, expires, web_key: Vec::new() };
    Ok(p.encode())
}

/// The open offer's key, if there is one still in its time.
pub fn open_offer(dir: &Path) -> Option<[u8; 32]> {
    let text = fs::read_to_string(dir.join(FILE)).ok()?;
    let (key, expires) = text.trim().split_once(' ')?;
    if expires.parse::<u64>().ok()? < now() {
        return None;
    }
    unhex(key)?.try_into().ok()
}

/// The offer with `key` was proven: remove it, unless the file holds a
/// newer offer by now, which stays open.  No offer file is nothing to
/// close.  An offer that cannot be put back is closed all the same, as
/// only the offer file is read; its copy stays aside to be looked at,
/// with the error.
pub fn close(dir: &Path, key: &[u8; 32]) -> io::Result<()> {
    let (file, aside) = (dir.join(FILE), dir.join(format!("{FILE}.closing")));
    // taken aside by a rename, as a new offer is written by one: what is
    // read below is what was removed, never an offer written meanwhile
    match fs::rename(&file, &aside) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(io::Error::new(e.kind(), format!("{} could not be taken aside, so the offer stays open until it runs out: {e}", file.display()))),
        Ok(()) => {}
    }
    let not_put_back = |e: io::Error| io::Error::new(e.kind(), format!("the offer is closed; a newer offer may have been taken aside with it and is in {}: {e}", aside.display()));
    let text = fs::read_to_string(&aside).map_err(not_put_back)?;
    if text.split_once(' ').map(|(k, _)| k) != Some(hex(key).as_str()) {
        // put back, unless a newer offer took its place
        match fs::hard_link(&aside, &file) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(not_put_back(e)),
            _ => {}
        }
    }
    fs::remove_file(&aside).map_err(|e| io::Error::new(e.kind(), format!("the offer is closed; its copy {} was not removed: {e}", aside.display())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_offer_is_in_the_pairing_string_until_it_closes_or_expires() {
        let d = std::env::temp_dir().join(format!("marspot-remote-pairing-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let s = offer(&d, "relay.example:4433").unwrap();
        let p = Pairing::decode(&s).unwrap();
        assert_eq!(open_offer(&d), Some(p.key));
        assert_eq!(p.identity, keys::identity(&d).unwrap().public_key());
        assert_eq!(p.relay, "relay.example:4433");
        close(&d, &p.key).unwrap();
        assert_eq!(open_offer(&d), None);
        fs::write(d.join(FILE), format!("{} 5\n", hex(&[1; 32]))).unwrap();
        assert_eq!(open_offer(&d), None, "an offer past its time");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn closing_a_proven_offer_keeps_one_opened_since() {
        let d = std::env::temp_dir().join(format!("marspot-remote-pairing-close-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let proven = Pairing::decode(&offer(&d, "relay.example:4433").unwrap()).unwrap().key;
        let newer = Pairing::decode(&offer(&d, "relay.example:4433").unwrap()).unwrap().key;
        close(&d, &proven).unwrap();
        assert_eq!(open_offer(&d), Some(newer), "an offer made after the proof stays open");
        assert!(!d.join(format!("{FILE}.closing")).exists());
        close(&d, &newer).unwrap();
        assert_eq!(open_offer(&d), None, "the offer proven is closed");
        close(&d, &newer).unwrap();
        assert_eq!(open_offer(&d), None, "no offer: nothing to close");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn an_offer_that_cannot_be_taken_aside_says_it_stays_open() {
        let d = std::env::temp_dir().join(format!("marspot-remote-pairing-stuck-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let key = Pairing::decode(&offer(&d, "relay.example:4433").unwrap()).unwrap().key;
        // a directory with something in it cannot be renamed over
        fs::create_dir_all(d.join(format!("{FILE}.closing")).join("x")).unwrap();
        let e = close(&d, &key).unwrap_err().to_string();
        assert!(e.contains("stays open until it runs out"), "{e}");
        assert_eq!(open_offer(&d), Some(key));
        let _ = fs::remove_dir_all(&d);
    }
}
