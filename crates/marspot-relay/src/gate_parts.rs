//! The gate's parts that hold no state: what a source is, and the
//! shares and rates each one gets.

use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::time::Instant;

use grpcx::Peer;

use super::{CALLS_PER_MINUTE, CONNECTIONS_PER_SOURCE, HANDSHAKES_PER_MINUTE, PENDING_PER_SOURCE, ROUTES_PER_SOURCE, Refused, Source};

/// An address counted as a source: IPv4 as it is, IPv6 by its /64.
pub(super) fn key(ip: IpAddr) -> Source {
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

/// The last entry of an `X-Forwarded-For` list: an address, a bracketed
/// IPv6 address, or either with a port (`192.0.2.1:443`, `[2001:db8::1]`,
/// `[2001:db8::1]:443`).
fn forwarded(list: &str) -> Option<IpAddr> {
    let last = list.rsplit(',').next()?.trim();
    last.parse::<IpAddr>()
        .ok()
        .or_else(|| last.strip_prefix('[')?.strip_suffix(']')?.parse::<Ipv6Addr>().ok().map(IpAddr::V6))
        .or_else(|| last.parse::<SocketAddr>().ok().map(|a| a.ip()))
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
pub(super) struct Rate {
    pub(super) tokens: f64,
    pub(super) at: Instant,
}

impl Rate {
    pub(super) fn take(&mut self, per_minute: f64, now: Instant) -> bool {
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
