//! The launch records a resume handshake needs, kept across restarts of
//! this process: a device that connected once since its app started
//! reconnects without its device key (and without asking its owner for
//! a fingerprint again) even after marspot updated itself.
//!
//! `launches.tsv` in the remote directory (mode 0600), a line per launch:
//!
//! ```text
//! <resume id, hex> TAB <device id, hex> TAB <launch key, hex> TAB <made, unix seconds> TAB <device public key, hex>
//! ```
//!
//! A device keeps its newest `PER_DEVICE` launches (one per app start;
//! a web device may have a few tabs), none older than `MAX_AGE`.  A
//! launch is bound to the device key it was made under: once that
//! device is out of the device table, or its id is in it with another
//! key, the launch is not used.  A pairing drops the paired id's
//! launches (`forget_device`).
//!
//! A line of the older format (four fields, no device key) cannot be
//! bound to a key and is not used: filling in the device's key now
//! would accept a launch made under a key it has since replaced.  Such
//! lines, and lines that do not parse, are counted and logged once per
//! process; that device resumes with its device key and the next write
//! of the file leaves them out.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use grpcx_crypto::e2e::{LaunchRecord, Secret32};

use crate::keys::{hex, unhex};

pub const PER_DEVICE: usize = 4;
pub const MAX_AGE_S: u64 = 30 * 24 * 3600;
const FILE: &str = "launches.tsv";

/// One launch as stored.
pub struct Launch {
    pub resume_id: [u8; 16],
    pub device_id: Vec<u8>,
    /// The device's public key when the launch was made.
    pub device_key: [u8; 65],
    key: [u8; 32],
    made: u64,
}

impl Launch {
    pub fn record(&self) -> LaunchRecord {
        LaunchRecord { device_id: self.device_id.clone(), resume_id: self.resume_id, key: Secret32::from_bytes(self.key) }
    }
}

impl Drop for Launch {
    fn drop(&mut self) {
        self.key = [0; 32];
    }
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn parse(line: &str) -> Option<Launch> {
    let mut f = line.split('\t');
    let resume_id = unhex(f.next()?)?.try_into().ok()?;
    let device_id = unhex(f.next()?)?;
    let key = unhex(f.next()?)?.try_into().ok()?;
    let made = f.next()?.parse().ok()?;
    let device_key = unhex(f.next()?)?.try_into().ok()?;
    Some(Launch { resume_id, device_id, device_key, key, made })
}

/// What a read of the file found besides the launches.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Skipped {
    /// Lines of the older format, without the device key.
    pub older: usize,
    /// Lines that do not parse at all.
    pub unreadable: usize,
}

fn tally(text: &str) -> (Vec<Launch>, Skipped) {
    let mut skipped = Skipped::default();
    let mut all = Vec::new();
    for line in text.lines().filter(|l| !l.is_empty()) {
        match parse(line) {
            Some(l) => all.push(l),
            None if line.split('\t').count() == 4 => skipped.older += 1,
            None => skipped.unreadable += 1,
        }
    }
    (all, skipped)
}

static LOGGED: AtomicBool = AtomicBool::new(false);

/// The launches not yet too old.
pub fn read(dir: &Path) -> Vec<Launch> {
    let text = fs::read_to_string(dir.join(FILE)).unwrap_or_default();
    let cutoff = now().saturating_sub(MAX_AGE_S);
    let (mut all, s) = tally(&text);
    if s != Skipped::default() && !LOGGED.swap(true, Ordering::Relaxed) {
        eprintln!("marspot-remote: {FILE}: {} launches of the older format and {} unreadable lines are not used", s.older, s.unreadable);
    }
    all.retain(|l| l.made >= cutoff);
    all
}

/// Writers of the file in this process take turns.
static WRITE: Mutex<()> = Mutex::new(());

/// Keep `rec`, made under `device_key`, dropping what falls past the
/// caps.
pub fn keep(dir: &Path, rec: &LaunchRecord, device_key: &[u8; 65], devices_max: usize) -> io::Result<()> {
    let _turn = WRITE.lock().unwrap_or_else(|p| p.into_inner());
    let mut all = read(dir);
    all.retain(|l| l.resume_id != rec.resume_id);
    let made = Launch { resume_id: rec.resume_id, device_id: rec.device_id.clone(), device_key: *device_key, key: *rec.key.expose(), made: now() };
    all.insert(0, made);
    // newest first (a stable sort keeps the one just made ahead of its
    // second), then at most PER_DEVICE per device
    all.sort_by_key(|l| std::cmp::Reverse(l.made));
    let mut counts: Vec<(Vec<u8>, usize)> = Vec::new();
    all.retain(|l| {
        let i = counts.iter().position(|(d, _)| *d == l.device_id).unwrap_or_else(|| {
            counts.push((l.device_id.clone(), 0));
            counts.len() - 1
        });
        counts[i].1 += 1;
        counts[i].1 <= PER_DEVICE
    });
    all.truncate(devices_max * PER_DEVICE);
    write(dir, &all)
}

/// Drop every launch of `device_id`: a pairing that records the id
/// starts it with none.
pub fn forget_device(dir: &Path, device_id: &[u8]) -> io::Result<()> {
    let _turn = WRITE.lock().unwrap_or_else(|p| p.into_inner());
    let mut all = read(dir);
    let before = all.len();
    all.retain(|l| l.device_id != device_id);
    if all.len() == before {
        return Ok(());
    }
    write(dir, &all)
}

fn write(dir: &Path, all: &[Launch]) -> io::Result<()> {
    let tmp = dir.join(format!("{FILE}.tmp"));
    let _ = fs::remove_file(&tmp);
    let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    for l in all {
        writeln!(f, "{}\t{}\t{}\t{}\t{}", hex(&l.resume_id), hex(&l.device_id), hex(&l.key), l.made, hex(&l.device_key))?;
    }
    f.sync_all()?;
    fs::rename(&tmp, dir.join(FILE))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(id: u8, resume: u8) -> LaunchRecord {
        LaunchRecord { device_id: vec![id], resume_id: [resume; 16], key: Secret32::from_bytes([resume; 32]) }
    }

    #[test]
    fn launches_survive_a_restart_and_each_device_keeps_its_newest_four() {
        let d = std::env::temp_dir().join(format!("marspot-remote-launches-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        for r in 1..=6 {
            keep(&d, &rec(1, r), &[1; 65], 64).unwrap();
        }
        keep(&d, &rec(2, 9), &[2; 65], 64).unwrap();
        let all = read(&d);
        assert_eq!(all.iter().filter(|l| l.device_id == [1]).count(), PER_DEVICE);
        let nine = all.iter().find(|l| l.resume_id == [9; 16]).unwrap().record();
        assert_eq!((nine.device_id, *nine.key.expose()), (vec![2], [9; 32]));
        forget_device(&d, &[1]).unwrap();
        assert!(read(&d).iter().all(|l| l.device_id == [2]), "the forgotten device's launches are gone");
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(d.join(FILE)).unwrap().permissions().mode() & 0o777, 0o600);
        fs::write(d.join(FILE), format!("{}\t01\t{}\t5\t{}\n", hex(&[1; 16]), hex(&[1; 32]), hex(&[1; 65]))).unwrap();
        assert!(read(&d).is_empty(), "a launch past its age is not used");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn older_and_unreadable_lines_are_counted_and_not_used() {
        let new = format!("{}\t01\t{}\t5\t{}", hex(&[1; 16]), hex(&[1; 32]), hex(&[1; 65]));
        let old = format!("{}\t02\t{}\t5", hex(&[2; 16]), hex(&[2; 32]));
        let (all, s) = tally(&format!("{new}\n{old}\nnot a launch\n\n"));
        assert_eq!(all.len(), 1);
        assert_eq!(s, Skipped { older: 1, unreadable: 1 });
    }
}
