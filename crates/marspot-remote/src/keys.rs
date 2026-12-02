//! The studio's identity key and the device table, in the remote
//! directory (mode 0700).
//!
//! `identity.key` is the Ed25519 seed, made once (mode 0600);
//! `identity.pub` is its public half in hex, for pairing.  `devices.tsv`
//! holds a line per device that may connect:
//!
//! ```text
//! <device id, hex> TAB <P-256 public key, 65 bytes uncompressed, hex> TAB <sig | webauthn:<count>> TAB <name>
//! ```
//!
//! The table is read again at every handshake, so a line removed takes
//! effect at the device's next connection, its launches (`launches`)
//! included: a launch counts only while its device id is in the table
//! with the key the launch was made under.  A pairing appends a line
//! (`enroll`), or keeps the line of a device that pairs again with the
//! key it is recorded with, and drops any launches left under that id.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

use grpcx_crypto::Ed25519KeyPair;
use grpcx_crypto::e2e::{DeviceKey, Devices, LaunchRecord, ProofForm};

/// Devices a table may hold.
pub const MAX_DEVICES: usize = 64;

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

fn private_dir(dir: &Path) -> io::Result<()> {
    fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
}

/// The identity key, made on first use.
pub fn identity(dir: &Path) -> io::Result<Ed25519KeyPair> {
    private_dir(dir)?;
    let path = dir.join("identity.key");
    let key = match fs::read(&path) {
        Ok(seed) => {
            narrow(&path)?;
            let seed: [u8; 32] = seed.try_into().map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "identity.key is not 32 bytes"))?;
            Ed25519KeyPair::from_seed(&seed).map_err(|e| io::Error::other(format!("{e:?}")))?
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let k = Ed25519KeyPair::generate().map_err(|e| io::Error::other(format!("{e:?}")))?;
            let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?;
            f.write_all(k.seed())?;
            k
        }
        Err(e) => return Err(e),
    };
    fs::write(dir.join("identity.pub"), format!("{}\n", hex(&key.public_key())))?;
    Ok(key)
}

/// A key file others may read is made private again before it is used:
/// the directory around it is the owner's alone, so nobody else could
/// have read it through there, and refusing would leave remote access
/// off with nothing the owner can do but this.
fn narrow(path: &Path) -> io::Result<()> {
    let mode = fs::metadata(path)?.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        eprintln!("marspot-remote: identity.key was mode {mode:o}; made 600");
    }
    Ok(())
}

/// The key the studio proves its relay route with, derived from the
/// identity so it needs no file of its own; the relay cannot tell the
/// identity from it.
pub fn route_key(identity_seed: &[u8; 32]) -> io::Result<Ed25519KeyPair> {
    let mut seed = [0u8; 32];
    grpcx_crypto::Hkdf::<grpcx_crypto::Sha256>::extract(b"marspot relay route key", identity_seed)
        .expand(b"route key", &mut seed)
        .map_err(|e| io::Error::other(format!("{e:?}")))?;
    Ed25519KeyPair::from_seed(&seed).map_err(|e| io::Error::other(format!("{e:?}")))
}

/// The devices of `devices.tsv` and their launches; lines that do not
/// parse are left out.
pub struct Table(Vec<(Vec<u8>, DeviceKey, String)>, Vec<crate::launches::Launch>);

impl Table {
    pub fn read(dir: &Path) -> Table {
        let text = fs::read_to_string(dir.join("devices.tsv")).unwrap_or_default();
        Table(text.lines().filter_map(device).take(MAX_DEVICES).collect(), crate::launches::read(dir))
    }

    /// No devices and no launches.
    pub fn empty() -> Table {
        Table(Vec::new(), Vec::new())
    }

    pub fn name(&self, id: &[u8]) -> Option<&str> {
        self.0.iter().find(|(d, _, _)| d == id).map(|(_, _, n)| n.as_str())
    }
}

fn device(line: &str) -> Option<(Vec<u8>, DeviceKey, String)> {
    let mut f = line.split('\t');
    let id = unhex(f.next()?)?;
    let key: [u8; 65] = unhex(f.next()?)?.try_into().ok()?;
    let form = match f.next()? {
        "sig" => ProofForm::Signature,
        w => ProofForm::WebAuthn { sign_count: w.strip_prefix("webauthn:")?.parse().ok()? },
    };
    let name = f.next().unwrap_or("").to_string();
    (!id.is_empty() && id.len() <= 64).then_some((id, DeviceKey { public_key: key, form }, name))
}

impl Devices for Table {
    fn device(&self, device_id: &[u8]) -> Option<DeviceKey> {
        self.0.iter().find(|(d, _, _)| d == device_id).map(|(_, k, _)| k.clone())
    }

    fn launch(&self, resume_id: &[u8; 16]) -> Option<LaunchRecord> {
        let l = self.1.iter().find(|l| l.resume_id == *resume_id)?;
        self.device(&l.device_id).filter(|k| k.public_key == l.device_key).map(|_| l.record())
    }
}

/// What a pairing did to the table.
#[derive(Debug, PartialEq, Eq)]
pub enum Enrolled {
    /// The device is new: its line was added.
    New,
    /// The device paired again with the key it is recorded with (a
    /// pairing it never saw finish): its line is kept as it is.
    Again,
}

/// A pairing the table refuses, carried in the `io::Error`.
#[derive(Debug, PartialEq, Eq)]
pub enum NotEnrolled {
    /// The id is recorded with another key; a line is never replaced.
    OtherKey,
    Full,
}

impl std::fmt::Display for NotEnrolled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            NotEnrolled::OtherKey => "the device is recorded with another key",
            NotEnrolled::Full => "the device table is full",
        })
    }
}

impl std::error::Error for NotEnrolled {}

/// Record a device that paired.  Either way the id is left with no
/// launches: the pairing's own launch is kept after this.
pub fn enroll(dir: &Path, id: &[u8], key: &DeviceKey, name: &str) -> io::Result<Enrolled> {
    let t = Table::read(dir);
    let refused = |why: NotEnrolled| Err(io::Error::new(io::ErrorKind::AlreadyExists, why));
    match t.device(id) {
        Some(k) if k.public_key != key.public_key => return refused(NotEnrolled::OtherKey),
        Some(_) => {
            crate::launches::forget_device(dir, id)?;
            return Ok(Enrolled::Again);
        }
        None if t.0.len() >= MAX_DEVICES => return refused(NotEnrolled::Full),
        None => {}
    }
    let form = match key.form {
        ProofForm::Signature => "sig".to_string(),
        ProofForm::WebAuthn { sign_count } => format!("webauthn:{sign_count}"),
    };
    let name: String = name.chars().filter(|c| !c.is_control()).collect();
    crate::launches::forget_device(dir, id)?;
    let mut f = fs::OpenOptions::new().create(true).append(true).mode(0o600).open(dir.join("devices.tsv"))?;
    writeln!(f, "{}\t{}\t{form}\t{name}", hex(id), hex(&key.public_key))?;
    Ok(Enrolled::New)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_lines_parse_and_bad_ones_are_left_out() {
        let key = hex(&[4u8; 65]);
        let good = format!("0a0b\t{key}\tsig\tphone");
        let (id, k, name) = device(&good).unwrap();
        assert_eq!((id, k.form, name.as_str()), (vec![10, 11], ProofForm::Signature, "phone"));
        let web = format!("01\t{key}\twebauthn:7\tweb");
        assert_eq!(device(&web).unwrap().1.form, ProofForm::WebAuthn { sign_count: 7 });
        assert!(device(&format!("zz\t{key}\tsig")).is_none());
        assert!(device("0a\t0404\tsig").is_none(), "a short key");
        assert!(device(&format!("0a\t{key}\tpasskey")).is_none());
        assert_eq!(unhex("0aff"), Some(vec![10, 255]));
        assert_eq!(unhex("0"), None);
    }

    #[test]
    fn a_launch_counts_only_while_its_device_is_in_the_table_with_the_same_key() {
        use grpcx_crypto::e2e::{LaunchRecord, Secret32};
        let d = std::env::temp_dir().join(format!("marspot-remote-launch-bind-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        private_dir(&d).unwrap();
        let key = |b: u8| DeviceKey { public_key: [b; 65], form: ProofForm::Signature };
        enroll(&d, &[7], &key(4), "phone").unwrap();
        let rec = LaunchRecord { device_id: vec![7], resume_id: [3; 16], key: Secret32::from_bytes([5; 32]) };
        crate::launches::keep(&d, &rec, &[4; 65], MAX_DEVICES).unwrap();
        assert!(Table::read(&d).launch(&[3; 16]).is_some());
        fs::write(d.join("devices.tsv"), "").unwrap();
        assert!(Table::read(&d).launch(&[3; 16]).is_none(), "the device was removed: its launch is refused");
        fs::write(d.join("devices.tsv"), format!("07\t{}\tsig\tother\n", hex(&[9; 65]))).unwrap();
        assert!(Table::read(&d).launch(&[3; 16]).is_none(), "the same id under another key");
        fs::write(d.join("devices.tsv"), "").unwrap();
        enroll(&d, &[7], &key(4), "again").unwrap();
        assert!(Table::read(&d).launch(&[3; 16]).is_none(), "a pairing starts the id with no launches");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_device_pairs_again_with_its_own_key_and_never_with_another() {
        use grpcx_crypto::e2e::{LaunchRecord, Secret32};
        let d = std::env::temp_dir().join(format!("marspot-remote-repair-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        private_dir(&d).unwrap();
        let key = |b: u8| DeviceKey { public_key: [b; 65], form: ProofForm::Signature };
        assert_eq!(enroll(&d, &[7], &key(4), "phone").unwrap(), Enrolled::New);
        let table = fs::read_to_string(d.join("devices.tsv")).unwrap();
        let rec = LaunchRecord { device_id: vec![7], resume_id: [3; 16], key: Secret32::from_bytes([5; 32]) };
        crate::launches::keep(&d, &rec, &[4; 65], MAX_DEVICES).unwrap();
        assert_eq!(enroll(&d, &[7], &key(4), "again").unwrap(), Enrolled::Again);
        assert_eq!(fs::read_to_string(d.join("devices.tsv")).unwrap(), table, "the line is kept, name and all");
        assert!(Table::read(&d).launch(&[3; 16]).is_none(), "pairing again starts the id with no launches");
        let e = enroll(&d, &[7], &key(9), "other").unwrap_err();
        assert_eq!(e.get_ref().and_then(|r| r.downcast_ref::<NotEnrolled>()), Some(&NotEnrolled::OtherKey));
        assert_eq!(fs::read_to_string(d.join("devices.tsv")).unwrap(), table, "another key changes nothing");
        assert_eq!(Table::read(&d).device(&[7]).unwrap().public_key, [4; 65]);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn the_identity_is_made_once_and_kept() {
        let d = std::env::temp_dir().join(format!("marspot-remote-keys-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let a = identity(&d).unwrap().public_key();
        let b = identity(&d).unwrap().public_key();
        assert_eq!(a, b);
        let mode = fs::metadata(d.join("identity.key")).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(fs::read_to_string(d.join("identity.pub")).unwrap().trim(), hex(&a));
        fs::set_permissions(d.join("identity.key"), fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(identity(&d).unwrap().public_key(), a);
        let mode = fs::metadata(d.join("identity.key")).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "a key others could read is made private again");
        let _ = fs::remove_dir_all(&d);
    }
}
