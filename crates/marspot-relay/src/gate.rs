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
//! TCP connections are checked when they are accepted, before their
//! TLS handshake, by the peer address alone.  QUIC connections are
//! checked once grpcx has validated the client's address (its first
//! packet to the connection id the relay picked, which only a client
//! that got the relay's first flight at that address knows): the
//! source of a client Initial is the sender's claim, and Initials
//! with forged sources must neither fill the global cap, make their
//! claimed source a holder, nor spend its handshakes.  Until then
//! grpcx keeps them in a pool of its own (1024 per listener, the
//! oldest dropped for a new one).
//!
//! The front end's connections count toward the global cap and toward
//! `FRONT_END_CONNECTIONS`, not toward any source: it carries many
//! clients, whose addresses are known only at their calls.  It must
//! limit the connections of each of its clients itself.  The relay
//! closes a TCP connection that starts no call within
//! `FIRST_CALL_WITHIN` of its accept, which ends silent ones; one that
//! made a call, let in or not, stays until it is idle for
//! `STUDIO_IDLE`.
//!
//! Limits of the design: one holder of a /48 has 65536 /64 sources,
//! each with its own share, and 16 sources fill the 256 global waiting
//! slots.  The per-source shares slow one address down; they do not
//! stop a caller with many addresses.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use grpcx::Peer;

/// New studio, device or `Accept` calls one source may open per
/// minute.  A studio's `Accept` of each device counts, so a studio
/// joins about this many devices a minute at most (less its own
/// registrations), and a device past that is refused: intended, a
/// token from the relay does not make joins free.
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
/// Connections from the front end open at once: half the global cap,
/// so clients through it cannot take what devices over QUIC and
/// studios on the relay's own TLS port need.
pub const FRONT_END_CONNECTIONS: usize = MAX_CONNECTIONS / 2;
/// Sources tracked at once, a hard cap.  A full table first drops the
/// entries that hold nothing; if every entry holds a route, a waiting
/// device or a connection a new source is refused.
pub const MAX_SOURCES: usize = 8192;
/// The web page allowed by default (RFC 6454 serialisation).
pub const WEB_ORIGIN: &str = "https://app.marspot.com";

pub type Source = IpAddr;

#[path = "gate_parts.rs"]
mod parts;
use parts::{Rate, key};
pub use parts::{Shares, source};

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
    /// The source holds its connections already, the front end holds
    /// `FRONT_END_CONNECTIONS`, or the relay holds `MAX_CONNECTIONS`.
    Connections,
    /// The source opened connections faster than its handshake rate.
    Handshakes,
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
    /// Of them, the front end's.
    front_end: usize,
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
        match self.src {
            Some(s) => {
                if let Some(e) = g.sources.get_mut(&s) {
                    e.connections = e.connections.saturating_sub(1);
                }
            }
            None => g.front_end = g.front_end.saturating_sub(1),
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

    /// A new connection from `peer`, before its TLS handshake (for
    /// QUIC, once its address is validated): within the global cap,
    /// for the front end within `FRONT_END_CONNECTIONS`, and for any
    /// other peer within its source's connections and handshake rate.
    pub fn connection(&self, peer: SocketAddr, now: Instant) -> Result<Conn, Refused> {
        let mut g = lock(&self.table);
        if g.connections >= MAX_CONNECTIONS {
            return Err(Refused::Connections);
        }
        let ip = peer.ip().to_canonical();
        let src = (!ip.is_loopback()).then(|| key(ip));
        if src.is_none() && g.front_end >= FRONT_END_CONNECTIONS {
            return Err(Refused::Connections);
        }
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
        g.front_end += usize::from(src.is_none());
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

    /// Of them, the front end's.
    pub fn front_end_connections(&self) -> usize {
        lock(&self.table).front_end
    }

    /// Sources tracked now that hold a route, a waiting device or a
    /// connection.
    pub fn holders(&self) -> usize {
        lock(&self.table).sources.values().filter(|e| e.holds()).count()
    }
}

#[cfg(test)]
#[path = "gate_tests.rs"]
mod tests;
