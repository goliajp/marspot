//! What one source may take of the relay: new calls at a rate, and a
//! share of the routes and of the devices waiting for their studio, so
//! no one address fills the global caps.  Also which web pages may
//! open a call.
//!
//! A source is the remote address of the connection, an IPv6 address
//! counted by its /64 (one household or host usually holds a whole
//! /64).  A connection from this machine is a front end that ends TLS
//! (Caddy): its source is the last address of its `X-Forwarded-For`,
//! the one that front end saw.  From anywhere else that header is the
//! peer's own word and is ignored.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::Mutex;
use std::time::Instant;

use grpcx::Peer;

/// New studio or device calls one source may open per minute.
pub const CALLS_PER_MINUTE: f64 = 30.0;
/// Routes one source may hold: 1/64 of `MAX_ROUTES`.
pub const ROUTES_PER_SOURCE: usize = 64;
/// Devices from one source waiting for their studio: 1/16 of
/// `MAX_PENDING`.
pub const PENDING_PER_SOURCE: usize = 16;
/// Sources tracked at once.  Only routes and waiting devices keep a
/// source's entry from being dropped, and there are at most
/// `MAX_ROUTES + MAX_PENDING` of those, so a full table always has
/// room to clear.
pub const MAX_SOURCES: usize = 8192;
/// The web page allowed by default (RFC 6454 serialisation).
pub const WEB_ORIGIN: &str = "https://app.marspot.com";

pub type Source = IpAddr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// The call came from a web page that is not allowed.
    Origin,
    /// The source opened calls faster than `CALLS_PER_MINUTE`.
    Rate,
    /// The source holds its share already.
    Share,
}

/// The source of a call.
pub fn source(peer: &Peer) -> Source {
    let addr = peer.addr.map_or(IpAddr::from([0u8; 4]), |a| a.ip());
    let fwd = || {
        peer.forwarded_for
            .as_deref()?
            .rsplit(',')
            .next()?
            .trim()
            .parse::<IpAddr>()
            .ok()
    };
    let ip = if addr.is_loopback() {
        fwd().unwrap_or(addr)
    } else {
        addr
    };
    let IpAddr::V6(v6) = ip else { return ip };
    if let Some(v4) = v6.to_ipv4_mapped() {
        return IpAddr::V4(v4);
    }
    let s = v6.segments();
    IpAddr::V6(Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0))
}

/// What one source may take: the constants above, larger for a load
/// test that runs every party from one address.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shares {
    pub calls_per_minute: f64,
    pub routes: usize,
    pub pending: usize,
}

impl Default for Shares {
    fn default() -> Shares {
        Shares {
            calls_per_minute: CALLS_PER_MINUTE,
            routes: ROUTES_PER_SOURCE,
            pending: PENDING_PER_SOURCE,
        }
    }
}

impl Shares {
    /// `<calls per minute>:<routes>:<waiting devices>`.
    pub fn parse(s: &str) -> Option<Shares> {
        let mut p = s.split(':');
        let shares = Shares {
            calls_per_minute: p.next()?.parse().ok()?,
            routes: p.next()?.parse().ok()?,
            pending: p.next()?.parse().ok()?,
        };
        (p.next().is_none() && shares.calls_per_minute >= 1.0).then_some(shares)
    }
}

struct Entry {
    tokens: f64,
    at: Instant,
    routes: usize,
    pending: usize,
}

pub struct Gate {
    origins: Vec<String>,
    shares: Shares,
    sources: Mutex<HashMap<Source, Entry>>,
}

impl Default for Gate {
    fn default() -> Gate {
        Gate::new(vec![WEB_ORIGIN.to_string()], Shares::default())
    }
}

/// A place taken from a source's share; given back when dropped.
pub struct Held<'a> {
    gate: &'a Gate,
    src: Source,
    route: bool,
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        let mut g = self.gate.lock();
        if let Some(e) = g.get_mut(&self.src) {
            let n = if self.route {
                &mut e.routes
            } else {
                &mut e.pending
            };
            *n = n.saturating_sub(1);
        }
    }
}

impl Gate {
    pub fn new(origins: Vec<String>, shares: Shares) -> Gate {
        Gate {
            origins,
            shares,
            sources: Mutex::new(HashMap::new()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<Source, Entry>> {
        self.sources.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// A call from a web page must come from an allowed one; a call
    /// with no `Origin` is not from a browser and has no page to check.
    pub fn origin(&self, peer: &Peer) -> Result<(), Refused> {
        match &peer.origin {
            Some(o) if !self.origins.iter().any(|a| a == o) => Err(Refused::Origin),
            _ => Ok(()),
        }
    }

    /// Run `f` on `src`'s entry, made if need be.  A full table first
    /// drops every entry that holds nothing; only its rate is lost.
    fn with<T>(&self, src: Source, now: Instant, f: impl FnOnce(&mut Entry) -> T) -> T {
        let mut g = self.lock();
        if g.len() >= MAX_SOURCES && !g.contains_key(&src) {
            g.retain(|_, e| e.routes > 0 || e.pending > 0);
        }
        let e = g.entry(src).or_insert(Entry {
            tokens: self.shares.calls_per_minute,
            at: now,
            routes: 0,
            pending: 0,
        });
        f(e)
    }

    /// One new call from `src`, within its rate.
    pub fn call(&self, src: Source, now: Instant) -> Result<(), Refused> {
        let per_minute = self.shares.calls_per_minute;
        self.with(src, now, |e| {
            let refill = now.saturating_duration_since(e.at).as_secs_f64() * per_minute / 60.0;
            e.tokens = (e.tokens + refill).min(per_minute);
            e.at = now;
            if e.tokens < 1.0 {
                return Err(Refused::Rate);
            }
            e.tokens -= 1.0;
            Ok(())
        })
    }

    /// A route for `src`, within its share.
    pub fn route(&self, src: Source) -> Result<Held<'_>, Refused> {
        self.take(src, true, self.shares.routes)
    }

    /// A waiting device for `src`, within its share.
    pub fn pending(&self, src: Source) -> Result<Held<'_>, Refused> {
        self.take(src, false, self.shares.pending)
    }

    fn take(&self, src: Source, route: bool, cap: usize) -> Result<Held<'_>, Refused> {
        self.with(src, Instant::now(), |e| {
            let n = if route { &mut e.routes } else { &mut e.pending };
            if *n >= cap {
                return Err(Refused::Share);
            }
            *n += 1;
            Ok(())
        })?;
        Ok(Held {
            gate: self,
            src,
            route,
        })
    }

    /// Sources tracked now.
    pub fn sources(&self) -> usize {
        self.lock().len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn peer(addr: &str, fwd: Option<&str>, origin: Option<&str>) -> Peer {
        Peer {
            addr: Some(addr.parse().unwrap()),
            origin: origin.map(String::from),
            forwarded_for: fwd.map(String::from),
        }
    }

    #[test]
    fn a_source_is_the_address_a_local_front_end_saw_or_else_the_peer() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        assert_eq!(
            source(&peer("203.0.113.5:9", Some("198.51.100.1"), None)),
            ip("203.0.113.5"),
            "a remote peer's header is ignored"
        );
        assert_eq!(
            source(&peer("127.0.0.1:9", Some("10.0.0.1, 198.51.100.7"), None)),
            ip("198.51.100.7")
        );
        assert_eq!(
            source(&peer("127.0.0.1:9", Some("junk"), None)),
            ip("127.0.0.1")
        );
        assert_eq!(
            source(&peer("[2001:db8:1:2:3:4:5:6]:9", None, None)),
            ip("2001:db8:1:2::"),
            "a /64"
        );
        assert_eq!(
            source(&peer("[::ffff:192.0.2.9]:9", None, None)),
            ip("192.0.2.9")
        );
    }

    #[test]
    fn only_allowed_pages_and_non_browsers_get_in() {
        let g = Gate::default();
        assert_eq!(g.origin(&peer("192.0.2.1:1", None, None)), Ok(()));
        assert_eq!(
            g.origin(&peer("192.0.2.1:1", None, Some(WEB_ORIGIN))),
            Ok(())
        );
        assert_eq!(
            g.origin(&peer("192.0.2.1:1", None, Some("https://evil.example"))),
            Err(Refused::Origin)
        );
    }

    #[test]
    fn a_source_opens_thirty_calls_a_minute() {
        let g = Gate::default();
        let (a, b) = ("192.0.2.1".parse().unwrap(), "192.0.2.2".parse().unwrap());
        let t = Instant::now();
        for _ in 0..30 {
            assert_eq!(g.call(a, t), Ok(()));
        }
        assert_eq!(g.call(a, t), Err(Refused::Rate));
        assert_eq!(g.call(b, t), Ok(()), "another source is not held back");
        assert_eq!(
            g.call(a, t + Duration::from_secs(2)),
            Ok(()),
            "one more after two seconds"
        );
        assert_eq!(g.call(a, t + Duration::from_secs(2)), Err(Refused::Rate));
    }

    #[test]
    fn a_source_holds_its_share_and_gets_it_back() {
        let g = Gate::default();
        let a = "192.0.2.1".parse().unwrap();
        let held: Vec<_> = (0..ROUTES_PER_SOURCE)
            .map(|_| g.route(a).unwrap())
            .collect();
        assert_eq!(g.route(a).err(), Some(Refused::Share));
        let waiting: Vec<_> = (0..PENDING_PER_SOURCE)
            .map(|_| g.pending(a).unwrap())
            .collect();
        assert_eq!(g.pending(a).err(), Some(Refused::Share));
        drop(held);
        drop(waiting);
        assert!(g.route(a).is_ok() && g.pending(a).is_ok());
    }

    #[test]
    fn shares_are_read_from_three_numbers() {
        assert_eq!(
            Shares::parse("600:64:256"),
            Some(Shares {
                calls_per_minute: 600.0,
                routes: 64,
                pending: 256
            })
        );
        for bad in ["", "1:2", "1:2:3:4", "0:1:1", "x:1:1"] {
            assert_eq!(Shares::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_full_table_drops_the_sources_that_hold_nothing() {
        let g = Gate::default();
        let t = Instant::now();
        let held = g.route("10.0.0.1".parse().unwrap()).unwrap();
        // the holder and MAX_SOURCES - 1 others fill the table
        for i in 1..MAX_SOURCES as u32 {
            g.call(IpAddr::from((0x0b00_0000 + i).to_be_bytes()), t)
                .unwrap();
        }
        assert_eq!(g.sources(), MAX_SOURCES);
        g.call("192.0.2.1".parse().unwrap(), t).unwrap();
        assert_eq!(g.sources(), 2, "the holder and the newcomer");
        drop(held);
    }
}
