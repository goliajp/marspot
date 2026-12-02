//! What one source may take of the relay: new calls at a rate, and a
//! share of the routes and of the devices waiting for their studio, so
//! no one address fills the global caps.  Also which web pages may
//! open a call.
//!
//! A source is the remote address of the connection, an IPv6 address
//! counted by its /64 (one household or host usually holds a whole
//! /64).  A connection from this machine is a front end that ends TLS
//! (Caddy): its source is the last address across all its
//! `X-Forwarded-For` lines, the one that front end added (grpcx joins
//! repeated lines in order).  A last entry that is no address refuses
//! the call rather than count every such caller as one source.  From
//! anywhere else that header is the peer's own word and is ignored.
//!
//! Limits of the design: one holder of a /48 has 65536 /64 sources,
//! each with its own share, and 16 sources fill the 256 global waiting
//! slots.  The per-source shares slow one address down; they do not
//! stop a caller with many addresses.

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
/// Sources tracked at once, a hard cap.  A full table first drops the
/// entries that hold nothing; if every entry holds a route or a waiting
/// device (at most `MAX_ROUTES + MAX_PENDING` can, so this needs a
/// smaller table or larger shares) a new source is refused.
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
    /// The front end's `X-Forwarded-For` names no address.
    Forwarded,
    /// The source table is full of sources that hold something.
    Full,
}

/// The source of a call; `Err(Refused::Forwarded)` when a local front
/// end's `X-Forwarded-For` ends in something that is not an address.
pub fn source(peer: &Peer) -> Result<Source, Refused> {
    // a listener on [::] sees a local IPv4 front end as ::ffff:127.0.0.1
    let addr = peer
        .addr
        .map_or(IpAddr::from([0u8; 4]), |a| a.ip().to_canonical());
    let ip = match peer.forwarded_for.as_deref() {
        Some(fwd) if addr.is_loopback() => forwarded(fwd).ok_or(Refused::Forwarded)?,
        _ => addr,
    };
    let IpAddr::V6(v6) = ip.to_canonical() else {
        return Ok(ip.to_canonical());
    };
    let s = v6.segments();
    Ok(IpAddr::V6(Ipv6Addr::new(
        s[0], s[1], s[2], s[3], 0, 0, 0, 0,
    )))
}

/// The last entry of an `X-Forwarded-For` list: an address, or an
/// address with a port (`192.0.2.1:443`, `[2001:db8::1]:443`).
fn forwarded(list: &str) -> Option<IpAddr> {
    let last = list.rsplit(',').next()?.trim();
    last.parse::<IpAddr>()
        .ok()
        .or_else(|| last.parse::<std::net::SocketAddr>().ok().map(|a| a.ip()))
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
    /// drops every entry that holds nothing (only its rate is lost);
    /// still full, a new source is refused.
    fn with(
        &self,
        src: Source,
        now: Instant,
        f: impl FnOnce(&mut Entry) -> Result<(), Refused>,
    ) -> Result<(), Refused> {
        let mut g = self.lock();
        if g.len() >= MAX_SOURCES && !g.contains_key(&src) {
            g.retain(|_, e| e.routes > 0 || e.pending > 0);
            if g.len() >= MAX_SOURCES {
                return Err(Refused::Full);
            }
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
        let mut p = Peer::default();
        p.addr = Some(addr.parse().unwrap());
        p.origin = origin.map(String::from);
        p.forwarded_for = fwd.map(String::from);
        p
    }

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn a_source_is_the_address_a_local_front_end_saw_or_else_the_peer() {
        let src = |a: &str, f: Option<&str>| source(&peer(a, f, None));
        assert_eq!(
            src("203.0.113.5:9", Some("198.51.100.1")),
            Ok(ip("203.0.113.5")),
            "a remote peer's header is ignored"
        );
        assert_eq!(
            src("127.0.0.1:9", Some("10.0.0.1, 198.51.100.7")),
            Ok(ip("198.51.100.7"))
        );
        assert_eq!(
            src("127.0.0.1:9", None),
            Ok(ip("127.0.0.1")),
            "a local caller with no front end"
        );
        assert_eq!(
            src("[2001:db8:1:2:3:4:5:6]:9", None),
            Ok(ip("2001:db8:1:2::")),
            "a /64"
        );
        assert_eq!(src("[::ffff:192.0.2.9]:9", None), Ok(ip("192.0.2.9")));
    }

    /// A front end that adds its own line leaves the client's forged
    /// line first; grpcx joins the lines in order, so the last entry
    /// is the one the front end added.
    #[test]
    fn the_front_ends_line_wins_over_a_forged_one_before_it() {
        let joined = "1.2.3.4, 198.51.100.7";
        assert_eq!(
            source(&peer("127.0.0.1:9", Some(joined), None)),
            Ok(ip("198.51.100.7"))
        );
    }

    #[test]
    fn a_front_end_on_a_v6_listener_is_still_local() {
        assert_eq!(
            source(&peer("[::ffff:127.0.0.1]:9", Some("198.51.100.7"), None)),
            Ok(ip("198.51.100.7"))
        );
        assert_eq!(
            source(&peer("[::1]:9", Some("2001:db8:9:9:1::1"), None)),
            Ok(ip("2001:db8:9:9::"))
        );
    }

    #[test]
    fn a_forwarded_entry_with_a_port_is_read_and_junk_is_refused() {
        let src = |f: &str| source(&peer("127.0.0.1:9", Some(f), None));
        assert_eq!(src("198.51.100.7:443"), Ok(ip("198.51.100.7")));
        assert_eq!(src("[2001:db8:1:2::5]:443"), Ok(ip("2001:db8:1:2::")));
        assert_eq!(src("::ffff:192.0.2.9"), Ok(ip("192.0.2.9")));
        for junk in ["junk", "198.51.100.7, unknown", "", "1.2.3.4, "] {
            assert_eq!(src(junk), Err(Refused::Forwarded), "{junk:?}");
        }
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

    #[test]
    fn a_table_full_of_holders_refuses_a_new_source() {
        let g = Gate::default();
        let t = Instant::now();
        let held: Vec<_> = (0..MAX_SOURCES as u32)
            .map(|i| {
                g.route(IpAddr::from((0x0b00_0000 + i).to_be_bytes()))
                    .unwrap()
            })
            .collect();
        let new = ip("192.0.2.1");
        assert_eq!(g.call(new, t), Err(Refused::Full));
        assert_eq!(g.route(new).err(), Some(Refused::Full));
        assert_eq!(g.sources(), MAX_SOURCES);
        let known = IpAddr::from(0x0b00_0000u32.to_be_bytes());
        assert_eq!(g.call(known, t), Ok(()), "a known source still gets in");
        drop(held);
        assert_eq!(g.call(new, t), Ok(()), "room once the holders leave");
    }
}
