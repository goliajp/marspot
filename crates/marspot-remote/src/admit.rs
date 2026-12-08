//! Who may in: the responder's handshake over any carrier, against the
//! device table and the kept launches, with the open pairing offer for
//! a handshake that asks to pair.  A full or pairing handshake keeps
//! its launch for later resumes; a pairing records the device.

use std::io;
use std::path::PathBuf;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use grpcx_crypto::Ed25519KeyPair;
use grpcx_crypto::e2e::{DeviceKey, Devices, PairingOffer, ResponderConfig, Secret32, Session, Verified};
use marspot_remote_proto::relay::Refusal;

use crate::link::{self, Got, Sink, Source};
use crate::{E2E_VERSIONS, keys, launches, pairing};

/// Byte of message 1 that says the device asks to pair.
const MSG1_PAIRING: usize = 5;

pub struct Admission {
    pub dir: PathBuf,
    pub seed: [u8; 32],
    /// Pairing handshakes take turns, so an offer pairs one device.
    pairing: Turns,
}

/// A device let in.
pub struct Admitted {
    pub session: Session,
    pub device_id: Vec<u8>,
    pub name: String,
    pub how: &'static str,
}

impl Admission {
    pub fn new(dir: PathBuf, seed: [u8; 32]) -> Admission {
        Admission { dir, seed, pairing: Turns::default() }
    }

    /// Run the handshake.  Every failure is a closed connection to the
    /// peer, and the error says which it was, for the log; a refused
    /// pairing also tells the peer why (`Refusal`), as the one holding
    /// the pairing string needs to know what to do next.  `deadline` is
    /// the handshake's: a pairing waits for its turn no longer.
    pub fn admit(&self, r: &mut dyn Source, w: &mut dyn Sink, deadline: Instant) -> io::Result<Admitted> {
        let got = self.shake(r, w, deadline);
        match &got {
            Ok(_) => {}
            Err(e) => match e.get_ref().and_then(|e| e.downcast_ref::<Refused>()) {
                Some(Refused(why)) => {
                    w.refuse(*why);
                    linger(r);
                }
                None => w.close(),
            },
        }
        got
    }

    fn shake(&self, r: &mut dyn Source, w: &mut dyn Sink, deadline: Instant) -> io::Result<Admitted> {
        let msg1 = link::message(r)?;
        let pairs = msg1.get(MSG1_PAIRING) == Some(&1);
        let _turn = if pairs {
            Some(self.pairing.take(deadline).ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "no turn to pair by the deadline"))?)
        } else {
            None
        };
        let offer = if pairs { pairing::open_offer(&self.dir) } else { None };
        if pairs && offer.is_none() {
            return Err(Refused(Refusal::PairingClosed).into());
        }
        let identity = Ed25519KeyPair::from_seed(&self.seed).map_err(|e| io::Error::other(format!("{e:?}")))?;
        let cfg = ResponderConfig { identity, versions: E2E_VERSIONS, pairing: offer.map(|k| PairingOffer::new(Secret32::from_bytes(k))), relying_party: None };
        // a pairing handshake is checked against no devices: the responder
        // would refuse any id in the table, and `enroll` decides that
        let table = if pairs { keys::Table::empty() } else { keys::Table::read(&self.dir) };
        let done = match link::respond_to(&msg1, r, w, &cfg, &table) {
            Err(e) if pairs && e.kind() == io::ErrorKind::PermissionDenied => return Err(Refused(Refusal::PairingProof).into()),
            got => got?,
        };
        let (device_id, how) = match &done.verified {
            Verified::Device { device_id, .. } => (device_id.clone(), "full"),
            Verified::Resumed { device_id } => (device_id.clone(), "resume"),
            Verified::Paired { device_id, key } => {
                // the responder pairs only against the offer it was given
                let Some(proved) = offer else {
                    return Err(io::Error::other("a device paired with no offer open"));
                };
                (device_id.clone(), self.enroll(device_id, key, &proved, done.session.confirmation_code())?)
            }
        };
        let table = keys::Table::read(&self.dir);
        if how != "resume"
            && let Some(key) = table.device(&device_id)
            && let Err(e) = launches::keep(&self.dir, &done.launch, &key.public_key, keys::MAX_DEVICES)
        {
            eprintln!("marspot-remote: the launch was not kept: {e}");
        }
        let name = table.name(&device_id).unwrap_or("").to_string();
        Ok(Admitted { session: done.session, device_id, name, how })
    }

    /// Record a device that proved the open offer, and close the offer.
    /// A device that pairs again with the key it is recorded with is let
    /// in: its first pairing may have been cut off before it learnt the
    /// studio took it, and its key proves it is the same device.  A
    /// device refused for its key or a full table closes the offer too:
    /// its holder proved it, and what it must do first (remove a device
    /// on the studio) is followed by a new string either way, so the
    /// string pairs one device or is spent on one refusal.  Only the offer
    /// `proved` is closed: one opened since stays open.
    fn enroll(&self, id: &[u8], key: &DeviceKey, proved: &[u8; 32], code: u32) -> io::Result<&'static str> {
        let enrolled = keys::enroll(&self.dir, id, key, "paired");
        let how = match enrolled {
            Ok(keys::Enrolled::New) => "pair",
            Ok(keys::Enrolled::Again) => "pair again",
            Err(e) => {
                let why = match e.get_ref().and_then(|e| e.downcast_ref::<keys::NotEnrolled>()) {
                    Some(keys::NotEnrolled::OtherKey) => Refusal::OtherKey,
                    Some(keys::NotEnrolled::Full) => Refusal::Full,
                    None => return Err(e),
                };
                close(&self.dir, proved);
                return Err(Refused(why).into());
            }
        };
        close(&self.dir, proved);
        let again = if how == "pair" { "" } else { " again with its recorded key" };
        eprintln!("marspot-remote: device {} paired{again}, confirmation code {code:06}", keys::hex(id));
        Ok(how)
    }
}

/// Close the proven offer.  The device's outcome is already decided, so
/// a failure is only logged, saying how far closing got: an offer left
/// open still runs out in its time.
fn close(dir: &std::path::Path, proved: &[u8; 32]) {
    if let Err(e) = pairing::close(dir, proved) {
        eprintln!("marspot-remote: closing the proven pairing offer: {e}");
    }
}

/// Pairing handshakes one at a time.  A pairing waits for its turn only
/// until its handshake's deadline, so with every read also ending there
/// a peer holds its handshake slot at most `HANDSHAKE_WITHIN` (and one
/// write's `WRITE_WITHIN`), however long another pairing holds the turn.
#[derive(Default)]
struct Turns {
    busy: Mutex<bool>,
    freed: Condvar,
}

struct Turn<'a>(&'a Turns);

impl Turns {
    /// The turn, or None if it is not free by `deadline`.
    fn take(&self, deadline: Instant) -> Option<Turn<'_>> {
        let busy = self.busy.lock().unwrap_or_else(|p| p.into_inner());
        let left = deadline.saturating_duration_since(Instant::now());
        let (mut busy, _) = self.freed.wait_timeout_while(busy, left, |b| *b).unwrap_or_else(|p| p.into_inner());
        // a turn freed just as the deadline passed is not taken: the
        // handshake has no time left for it
        if *busy || Instant::now() >= deadline {
            return None;
        }
        *busy = true;
        Some(Turn(self))
    }

    /// Free the turn and wake every waiter, returning the lock still
    /// held.  Not just one: a waiter woken past its deadline leaves
    /// without the turn and without passing the wake on, and the waiters
    /// are at most `MAX_UNAUTHENTICATED`.
    fn give_back(&self) -> std::sync::MutexGuard<'_, bool> {
        let mut busy = self.busy.lock().unwrap_or_else(|p| p.into_inner());
        *busy = false;
        self.freed.notify_all();
        busy
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        drop(self.0.give_back());
    }
}

/// How long a refused peer's carrier is held, at most, for the refusal
/// to leave; never past the handshake's own deadline.
pub const LINGER: Duration = Duration::from_secs(2);
/// Messages read while lingering, at most.
const LINGER_READS: usize = 4;

/// Hold the carrier until the other end has ended it, or `LINGER` in
/// all: a relayed call dropped at once is cancelled, and the refusal
/// queued on it with it.  A peer that keeps sending gains nothing: the
/// reads share one deadline.
pub fn linger(r: &mut dyn Source) {
    let until = Instant::now() + LINGER;
    for _ in 0..LINGER_READS {
        // set before every read: a carrier with no deadline of its own
        // turns it into a time per read, of what is left
        if r.give_up_by(until).is_err() {
            return;
        }
        match r.recv() {
            Ok(Got::Closed) | Err(_) => return,
            Ok(_) => {}
        }
    }
}

/// A handshake refused for a reason the peer is told.
#[derive(Debug)]
struct Refused(Refusal);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "a pairing was refused ({})", self.0.code())
    }
}

impl std::error::Error for Refused {}

impl From<Refused> for io::Error {
    fn from(r: Refused) -> io::Error {
        io::Error::new(io::ErrorKind::PermissionDenied, r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A carrier with no deadline of its own (the trait's `give_up_by`)
    /// whose peer sends a message every `every`.
    struct Trickle {
        every: Duration,
        timeout: Option<Duration>,
    }

    impl Source for Trickle {
        fn recv(&mut self) -> io::Result<Got> {
            let wait = self.timeout.unwrap_or(Duration::MAX);
            std::thread::sleep(wait.min(self.every));
            match wait < self.every {
                true => Err(io::ErrorKind::TimedOut.into()),
                false => Ok(Got::Message(vec![1])),
            }
        }

        fn set_timeout(&mut self, t: Option<Duration>) -> io::Result<()> {
            self.timeout = t;
            Ok(())
        }
    }

    #[test]
    fn a_linger_ends_at_its_cap_on_a_carrier_that_times_each_read() {
        // with a time per read of what was left when it was set, four
        // reads of 1.5 s each take 6 s; the cap is 2 s.  The 1.5 s of
        // slack covers a loaded runner and still misses 6 s by 2.5 s
        let mut r = Trickle { every: Duration::from_millis(1500), timeout: None };
        let at = Instant::now();
        linger(&mut r);
        let took = at.elapsed();
        assert!(took >= LINGER - Duration::from_millis(50) && took < LINGER + Duration::from_millis(1500), "{took:?}");
    }

    #[test]
    fn a_turn_is_waited_for_until_the_deadline_and_given_back_when_dropped() {
        let t = Turns::default();
        let held = t.take(Instant::now() + Duration::from_secs(1)).expect("a free turn");
        let at = Instant::now();
        assert!(t.take(at + Duration::from_millis(300)).is_none(), "a busy turn by the deadline");
        assert!(at.elapsed() >= Duration::from_millis(300) && at.elapsed() < Duration::from_secs(2), "{:?}", at.elapsed());
        assert!(t.take(Instant::now()).is_none(), "past the deadline");
        drop(held);
        assert!(t.take(Instant::now()).is_none(), "a free turn past the deadline is not taken");
        let waiter = std::thread::scope(|s| {
            let held = t.take(Instant::now() + Duration::from_secs(1)).unwrap();
            let w = s.spawn(|| t.take(Instant::now() + Duration::from_secs(5)).is_some());
            std::thread::sleep(Duration::from_millis(100));
            drop(held);
            w.join().unwrap()
        });
        assert!(waiter, "a waiter takes a turn given back");
    }

    #[test]
    fn a_waiter_woken_past_its_deadline_leaves_the_turn_to_another() {
        let t = Turns::default();
        std::mem::forget(t.take(Instant::now() + Duration::from_secs(1)).unwrap());
        // the deadline is fixed before the thread starts, which may start late
        let by = Instant::now() + Duration::from_millis(300);
        let (soon, late) = std::thread::scope(|s| {
            let soon = s.spawn(|| t.take(by).is_some());
            std::thread::sleep(Duration::from_millis(50));
            let late = s.spawn(|| {
                let at = Instant::now();
                (t.take(at + Duration::from_secs(5)).is_some(), at.elapsed())
            });
            std::thread::sleep(Duration::from_millis(100));
            // both are woken while the lock is held past the first one's
            // deadline, so it wakes with no time left
            let held = t.give_back();
            std::thread::sleep(Duration::from_millis(400));
            drop(held);
            (soon.join().unwrap(), late.join().unwrap())
        });
        assert!(!soon, "a turn taken past its waiter's deadline");
        assert!(late.0 && late.1 < Duration::from_secs(2), "the other waiter slept on a free turn: {late:?}");
    }
}
