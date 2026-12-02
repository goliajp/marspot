//! The record layer, as grpcx's `e2e` writes it: `[u64 counter]
//! [ciphertext][16-byte tag]`, ChaCha20-Poly1305 with nonce `stream id
//! (u32) || counter (u64)` and associated data `counter || previous
//! counter`.  Each stream and direction has its own key chain; key
//! generation `g` covers counters `g << 24 ..`, and a key that has
//! sealed for an hour is retired, so the receiver learns of every key
//! change from the counter alone.
//!
//! Time is the caller's, in milliseconds: a page has no `Instant`.

use ring::aead::LessSafeKey;

use crate::Error;
use crate::prim::{Secret, aead_key, expand32};

const HEADER: usize = 8;
const TAG: usize = 16;
const GENERATION_SHIFT: u32 = 24;
const END_COUNTER: u64 = u64::MAX;
const NO_PREVIOUS: u64 = u64::MAX;
/// How long a sealer uses one key.
const KEY_AGE_MS: f64 = 3_600_000.0;
/// How much longer an opener keeps a key its peer went quiet on.
const OPENER_GRACE_MS: f64 = 600_000.0;

/// An established channel's two direction secrets.
pub struct Session {
    pub version: u16,
    i2r: Secret,
    r2i: Secret,
    last_sealed: Option<u32>,
}

impl Session {
    pub(crate) fn new(version: u16, i2r: Secret, r2i: Secret) -> Session {
        Session { version, i2r, r2i, last_sealed: None }
    }

    /// The next stream this device sends on and its sealer: ids only
    /// increase, so no two sealers share a key and counter.
    pub fn next_sealer(&mut self) -> Result<(u32, Sealer), Error> {
        let id = match self.last_sealed {
            None => 0,
            Some(l) => l.checked_add(1).ok_or(Error::Exhausted)?,
        };
        self.last_sealed = Some(id);
        Ok((id, Sealer { chain: Chain::new(&self.i2r, id), next: 0, prev: NO_PREVIOUS, since: None }))
    }

    /// The opener for the studio's stream `id`; the caller makes at
    /// most one per id for the session's life (`streams::OpenedIds`).
    pub fn opener(&self, id: u32) -> Opener {
        Opener { chain: Chain::new(&self.r2i, id), last: None, since: None, ended: false }
    }
}

struct Chain {
    stream: u32,
    generation: u64,
    key: Secret,
    aead: LessSafeKey,
    end: LessSafeKey,
}

impl Chain {
    fn new(direction: &Secret, stream: u32) -> Chain {
        let ctx = stream.to_be_bytes();
        let key = expand32(&direction.0, b"stream", &ctx);
        let end = aead_key(&expand32(&direction.0, b"stream end", &ctx).0);
        Chain { stream, generation: 0, aead: aead_key(&key.0), key, end }
    }

    fn next_key(&self) -> Secret {
        expand32(&self.key.0, b"rekey", &[])
    }

    fn advance(&mut self) {
        let key = self.next_key();
        self.aead = aead_key(&key.0);
        self.key = key;
        self.generation += 1;
    }

    fn nonce(&self, counter: u64) -> [u8; 12] {
        let mut n = [0u8; 12];
        n[..4].copy_from_slice(&self.stream.to_be_bytes());
        n[4..].copy_from_slice(&counter.to_be_bytes());
        n
    }
}

fn aad(counter: u64, prev: u64) -> [u8; 16] {
    let mut a = [0u8; 16];
    a[..8].copy_from_slice(&counter.to_be_bytes());
    a[8..].copy_from_slice(&prev.to_be_bytes());
    a
}

pub struct Sealer {
    chain: Chain,
    next: u64,
    prev: u64,
    /// When the current key sealed its first record.
    since: Option<f64>,
}

impl Sealer {
    /// Seal `plain` as one record appended to `out`.
    pub fn seal(&mut self, now_ms: f64, plain: &[u8], out: &mut Vec<u8>) -> Result<(), Error> {
        if self.since.is_some_and(|t| now_ms - t >= KEY_AGE_MS) {
            self.next = (self.chain.generation + 1).checked_mul(1 << GENERATION_SHIFT).ok_or(Error::Exhausted)?;
        }
        while self.next >> GENERATION_SHIFT != self.chain.generation {
            self.chain.advance();
            self.since = None;
        }
        if self.next == END_COUNTER {
            return Err(Error::Exhausted);
        }
        let counter = self.next;
        out.extend_from_slice(&counter.to_be_bytes());
        crate::prim::seal(&self.chain.aead, self.chain.nonce(counter), &aad(counter, self.prev), plain, out)?;
        self.prev = counter;
        self.next += 1;
        self.since.get_or_insert(now_ms);
        Ok(())
    }
}

pub struct Opener {
    chain: Chain,
    last: Option<u64>,
    /// When the current key opened its first record.
    since: Option<f64>,
    ended: bool,
}

impl Opener {
    /// Authenticate and decrypt one record in place; its plaintext, which
    /// is empty for the end-of-stream record.  A refused record changes
    /// no state here, but the caller must treat the stream as ended:
    /// records are never sent again, so nothing after it can open.
    pub fn open<'a>(&mut self, now_ms: f64, record: &'a mut [u8]) -> Result<&'a [u8], Error> {
        if self.ended {
            return Err(Error::Ended);
        }
        if record.len() < HEADER + TAG {
            return Err(Error::Malformed);
        }
        if self.since.is_some_and(|t| now_ms - t >= KEY_AGE_MS + OPENER_GRACE_MS) {
            self.chain.advance();
            self.since = None;
        }
        let counter = u64::from_be_bytes(record[..HEADER].try_into().map_err(|_| Error::Malformed)?);
        if self.last.is_some_and(|l| counter <= l) {
            return Err(Error::Replay);
        }
        let (aad, nonce) = (aad(counter, self.last.unwrap_or(NO_PREVIOUS)), self.chain.nonce(counter));
        let body = &mut record[HEADER..];
        let generation = counter >> GENERATION_SHIFT;
        let n = if counter == END_COUNTER {
            let n = crate::prim::open(&self.chain.end, nonce, &aad, body);
            self.ended = n.is_some();
            n
        } else if generation == self.chain.generation {
            crate::prim::open(&self.chain.aead, nonce, &aad, body)
        } else if generation == self.chain.generation + 1 {
            let n = crate::prim::open(&aead_key(&self.chain.next_key().0), nonce, &aad, body);
            if n.is_some() {
                self.chain.advance();
                self.since = None;
            }
            n
        } else {
            return Err(Error::Replay);
        }
        .ok_or(Error::BadRecord)?;
        self.last = Some(counter);
        self.since.get_or_insert(now_ms);
        Ok(&record[HEADER..HEADER + n])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> (Sealer, Opener) {
        let mut s = Session::new(1, Secret([7; 32]), Secret([7; 32]));
        let (id, sealer) = s.next_sealer().unwrap();
        (sealer, s.opener(id))
    }

    #[test]
    fn a_record_opens_once_and_in_order() {
        let (mut s, mut o) = pair();
        let (mut a, mut b) = (Vec::new(), Vec::new());
        s.seal(0.0, b"one", &mut a).unwrap();
        s.seal(0.0, b"two", &mut b).unwrap();
        let mut b2 = b.clone();
        assert_eq!(o.open(0.0, &mut b2), Err(Error::BadRecord), "a record after a dropped one");
        assert_eq!(o.open(0.0, &mut a).unwrap(), b"one");
        assert_eq!(o.open(0.0, &mut b).unwrap(), b"two");
        let mut again = a.clone();
        assert_eq!(o.open(0.0, &mut again), Err(Error::Replay));
    }

    #[test]
    fn an_hour_moves_both_ends_to_the_next_key() {
        let (mut s, mut o) = pair();
        let (mut a, mut b) = (Vec::new(), Vec::new());
        s.seal(0.0, b"early", &mut a).unwrap();
        s.seal(KEY_AGE_MS, b"late", &mut b).unwrap();
        assert_eq!(u64::from_be_bytes(b[..8].try_into().unwrap()), 1 << GENERATION_SHIFT);
        assert_eq!(o.open(0.0, &mut a).unwrap(), b"early");
        assert_eq!(o.open(KEY_AGE_MS, &mut b).unwrap(), b"late");
        assert_eq!(o.chain.generation, 1);
    }
}
