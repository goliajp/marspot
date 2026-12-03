//! What one source may take of the relay: connections open at once and
//! new ones (each a TLS handshake) at a rate, new calls at a rate, and a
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
//! Connections are checked when they are accepted, before their TLS
//! handshake, by the peer address alone.  A connection from this
//! machine counts only toward the global cap: the front end carries
//! many clients, whose addresses are known only at their calls.
//!
//! Limits of the design: one holder of a /48 has 65536 /64 sources,
//! each with its own share, and 16 sources fill the 256 global waiting
//! slots.  The per-source shares slow one address down; they do not
//! stop a caller with many addresses.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use grpcx::Peer;

/// New studio, device or `Accept` calls one source may open per minute.
pub const CALLS_PER_MINUTE: f64 = 30.0;
/// Routes one source may hold: 1/64 of `MAX_ROUTES`.
pub const ROUTES_PER_SOURCE: usize = 64;
/// Devices from one source waiting for their studio: 1/16 of
/// `MAX_PENDING`.
pub const PENDING_PER_SOURCE: usize = 16;
/// Connections one source holds open at once: a studio per route it
/// may hold and a device per waiting place, with room for sessions.
pub const CONNECTIONS_PER_SOURCE: usize = 128;
/// New connections, each a TLS handshake, one source may open per
/// minute.
pub const HANDSHAKES_PER_MINUTE: f64 = 60.0;
/// Connections open at once, all sources and the front end together.
pub const MAX_CONNECTIONS: usize = 8192;
/// Sources tracked at once, a hard cap.  A full table first drops the
/// entries that hold nothing; if every entry holds a route, a waiting
/// device or a connection a new source is refused.
pub const MAX_SOURCES: usize = 8192;
/// The web page allowed by default (RFC 6454 serialisation).
pub const WEB_ORIGIN: &str = "https://app.marspot.com";

pub type Source = IpAddr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// The call came from a web page that is not allowed.
    Origin,
    /// The source opened calls faster than its rate.
    Rate,
    /// The source holds its share already.
    Share,
    /// The front end's `X-Forwarded-For` names no address.
    Forwarded,
    /// The source table is full of sources that hold something.
    Full,
    /// The source holds its connections already, or the relay holds
    /// `MAX_CONNECTIONS`.
    Connections,
    /// The source opened connections faster than its handshake rate.
    Handshakes,
}

/// An address counted as a source: IPv4 as it is, IPv6 by its /64.
fn key(ip: IpAddr) -> Source {
    let IpAddr::V6(v6) = ip.to_canonical() else {
        return ip.to_canonical();
    };
    let s = v6.segments();
    IpAddr::V6(Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0))
}

/// The source of a call; `Err(Refused::Forwarded)` when a local front
/// end's `X-Forwarded-For` ends in something that is not an address.
pub fn source(peer: &Peer) -> Result<Source, Refused> {
    // a listener on [::] sees a local IPv4 front end as ::ffff:127.0.0.1
    let addr = peer.addr.map_or(IpAddr::from([0u8; 4]), |a| a.ip().to_canonical());
    let ip = match peer.forwarded_for.as_deref() {
        Some(fwd) if addr.is_loopback() => forwarded(fwd).ok_or(Refused::Forwarded)?,
        _ => addr,
    };
    Ok(key(ip))
}

/// The last entry of an `X-Forwarded-For` list: an address, or an
/// address with a port (`192.0.2.1:443`, `[2001:db8::1]:443`).
fn forwarded(list: &str) -> Option<IpAddr> {
    let last = list.rsplit(',').next()?.trim();
    last.parse::<IpAddr>().ok().or_else(|| last.parse::<SocketAddr>().ok().map(|a| a.ip()))
}

/// What one source may take: the constants above, larger for a load
/// test that runs every party from one address.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shares {
    pub calls_per_minute: f64,
    pub routes: usize,
    pub pending: usize,
    pub connections: usize,
    pub handshakes_per_minute: f64,
}

impl Default for Shares {
    fn default() -> Shares {
        Shares {
            calls_per_minute: CALLS_PER_MINUTE,
            routes: ROUTES_PER_SOURCE,
            pending: PENDING_PER_SOURCE,
            connections: CONNECTIONS_PER_SOURCE,
            handshakes_per_minute: HANDSHAKES_PER_MINUTE,
        }
    }
}

impl Shares {
    /// `<calls per minute>:<routes>:<waiting devices>`, optionally
    /// followed by `:<connections>:<handshakes per minute>`.
    pub fn parse(s: &str) -> Option<Shares> {
        let n: Vec<&str> = s.split(':').collect();
        if n.len() != 3 && n.len() != 5 {
            return None;
        }
        let mut shares = Shares { calls_per_minute: n[0].parse().ok()?, routes: n[1].parse().ok()?, pending: n[2].parse().ok()?, ..Shares::default() };
        if n.len() == 5 {
            shares.connections = n[3].parse().ok()?;
            shares.handshakes_per_minute = n[4].parse().ok()?;
        }
        (shares.calls_per_minute >= 1.0 && shares.handshakes_per_minute >= 1.0).then_some(shares)
    }
}

/// A token bucket refilled at `per_minute`, holding at most that many.
struct Rate {
    tokens: f64,
    at: Instant,
}

impl Rate {
    fn take(&mut self, per_minute: f64, now: Instant) -> bool {
        let refill = now.saturating_duration_since(self.at).as_secs_f64() * per_minute / 60.0;
        self.tokens = (self.tokens + refill).min(per_minute);
        self.at = now;
        if self.tokens < 1.0 {
            return false;
        }
        self.tokens -= 1.0;
        true
    }
}

struct Entry {
    calls: Rate,
    handshakes: Rate,
    routes: usize,
    pending: usize,
    connections: usize,
}

impl Entry {
    fn holds(&self) -> bool {
        self.routes > 0 || self.pending > 0 || self.connections > 0
    }
}

#[derive(Default)]
struct Table {
    sources: HashMap<Source, Entry>,
    /// Connections open, all sources and the front end.
    connections: usize,
    /// The most sources tracked at once since start.
    peak: usize,
}

pub struct Gate {
    origins: Vec<String>,
    shares: Shares,
    table: Arc<Mutex<Table>>,
}

impl Default for Gate {
    fn default() -> Gate {
        Gate::new(vec![WEB_ORIGIN.to_string()], Shares::default())
    }
}

fn lock(t: &Mutex<Table>) -> std::sync::MutexGuard<'_, Table> {
    t.lock().unwrap_or_else(|p| p.into_inner())
}

/// A place taken from a source's share; given back when dropped.
pub struct Held<'a> {
    gate: &'a Gate,
    src: Source,
    route: bool,
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        let mut g = lock(&self.gate.table);
        if let Some(e) = g.sources.get_mut(&self.src) {
            let n = if self.route { &mut e.routes } else { &mut e.pending };
            *n = n.saturating_sub(1);
        }
    }
}

/// An open connection; counted out when dropped (grpcx drops it when
/// the connection ends).  `src` is `None` for the local front end.
pub struct Conn {
    table: Arc<Mutex<Table>>,
    src: Option<Source>,
}

impl Drop for Conn {
    fn drop(&mut self) {
        let mut g = lock(&self.table);
        g.connections = g.connections.saturating_sub(1);
        if let Some(e) = self.src.and_then(|s| g.sources.get_mut(&s)) {
            e.connections = e.connections.saturating_sub(1);
        }
    }
}

impl Gate {
    pub fn new(origins: Vec<String>, shares: Shares) -> Gate {
        Gate { origins, shares, table: Arc::default() }
    }

    /// A call from a web page must come from an allowed one; a call
    /// with no `Origin` is not from a browser and has no page to check.
    pub fn origin(&self, peer: &Peer) -> Result<(), Refused> {
        match &peer.origin {
            Some(o) if !self.origins.iter().any(|a| a == o) => Err(Refused::Origin),
            _ => Ok(()),
        }
    }

    /// Run `f` on `src`'s entry in `g`, made if need be.  A full table
    /// first drops every entry that holds nothing (only its rates are
    /// lost); still full, a new source is refused.
    fn with<T>(&self, g: &mut Table, src: Source, now: Instant, f: impl FnOnce(&mut Entry) -> Result<T, Refused>) -> Result<T, Refused> {
        if g.sources.len() >= MAX_SOURCES && !g.sources.contains_key(&src) {
            g.sources.retain(|_, e| e.holds());
            if g.sources.len() >= MAX_SOURCES {
                return Err(Refused::Full);
            }
        }
        let s = &self.shares;
        let e = g.sources.entry(src).or_insert(Entry {
            calls: Rate { tokens: s.calls_per_minute, at: now },
            handshakes: Rate { tokens: s.handshakes_per_minute, at: now },
            routes: 0,
            pending: 0,
            connections: 0,
        });
        let r = f(e);
        g.peak = g.peak.max(g.sources.len());
        r
    }

    /// A new connection from `peer`, before its TLS handshake: within
    /// the global cap, and for a remote peer within its source's
    /// connections and handshake rate.
    pub fn connection(&self, peer: SocketAddr, now: Instant) -> Result<Conn, Refused> {
        let mut g = lock(&self.table);
        if g.connections >= MAX_CONNECTIONS {
            return Err(Refused::Connections);
        }
        let ip = peer.ip().to_canonical();
        let src = (!ip.is_loopback()).then(|| key(ip));
        if let Some(src) = src {
            let (cap, per_minute) = (self.shares.connections, self.shares.handshakes_per_minute);
            self.with(&mut g, src, now, |e| {
                if e.connections >= cap {
                    return Err(Refused::Connections);
                }
                if !e.handshakes.take(per_minute, now) {
                    return Err(Refused::Handshakes);
                }
                e.connections += 1;
                Ok(())
            })?;
        }
        g.connections += 1;
        Ok(Conn { table: Arc::clone(&self.table), src })
    }

    /// One new call from `src`, within its rate.
    pub fn call(&self, src: Source, now: Instant) -> Result<(), Refused> {
        let per_minute = self.shares.calls_per_minute;
        self.with(&mut lock(&self.table), src, now, |e| if e.calls.take(per_minute, now) { Ok(()) } else { Err(Refused::Rate) })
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
        self.with(&mut lock(&self.table), src, Instant::now(), |e| {
            let n = if route { &mut e.routes } else { &mut e.pending };
            if *n >= cap {
                return Err(Refused::Share);
            }
            *n += 1;
            Ok(())
        })?;
        Ok(Held { gate: self, src, route })
    }

    /// Sources tracked now.
    pub fn sources(&self) -> usize {
        lock(&self.table).sources.len()
    }

    /// The most sources tracked at once since start.
    pub fn sources_peak(&self) -> usize {
        lock(&self.table).peak
    }

    /// Connections open now.
    pub fn connections(&self) -> usize {
        lock(&self.table).connections
    }
}

#[cfg(test)]
#[path = "gate_tests.rs"]
mod tests;
