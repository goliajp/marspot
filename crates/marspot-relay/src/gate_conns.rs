//! The gate's connections: the global cap, those of QUIC and of the
//! front end, and each source's share.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use super::{FRONT_END_CONNECTIONS, Gate, MAX_CONNECTIONS, QUIC_CONNECTIONS, Refused, Source, Table, key, lock};

/// What a connection came over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via {
    Tcp,
    Quic,
}

impl Table {
    /// The count a connection goes into besides the global one; a
    /// studio's on the relay's own TLS port has none.
    fn kind(&mut self, via: Via, src: Option<Source>) -> Option<&mut usize> {
        match (via, src) {
            (Via::Quic, _) => Some(&mut self.quic),
            (Via::Tcp, None) => Some(&mut self.front_end),
            (Via::Tcp, Some(_)) => None,
        }
    }
}

/// An open connection; counted out when dropped (grpcx drops it when
/// the connection ends).  `src` is `None` for a peer on this machine,
/// which over TCP is the front end.
pub struct Conn {
    table: Arc<Mutex<Table>>,
    via: Via,
    src: Option<Source>,
}

impl Drop for Conn {
    fn drop(&mut self) {
        let mut g = lock(&self.table);
        g.connections = g.connections.saturating_sub(1);
        if let Some(n) = g.kind(self.via, self.src) {
            *n = n.saturating_sub(1);
        }
        if let Some(e) = self.src.and_then(|s| g.sources.get_mut(&s)) {
            e.connections = e.connections.saturating_sub(1);
        }
    }
}

impl Gate {
    /// A new connection from `peer`, before its TLS handshake (for
    /// QUIC, once its address is validated): within the global cap,
    /// over QUIC within `QUIC_CONNECTIONS`, for the front end within
    /// `FRONT_END_CONNECTIONS`, and for a peer elsewhere within its
    /// source's connections and handshake rate.
    pub fn connection(&self, via: Via, peer: SocketAddr, now: Instant) -> Result<Conn, Refused> {
        let mut g = lock(&self.table);
        if g.connections >= MAX_CONNECTIONS {
            return Err(Refused::Connections);
        }
        let ip = peer.ip().to_canonical();
        let src = (!ip.is_loopback()).then(|| key(ip));
        let cap = if via == Via::Quic { QUIC_CONNECTIONS } else { FRONT_END_CONNECTIONS };
        if g.kind(via, src).is_some_and(|n| *n >= cap) {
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
        if let Some(n) = g.kind(via, src) {
            *n += 1;
        }
        Ok(Conn { table: Arc::clone(&self.table), via, src })
    }

    /// Connections open now.
    pub fn connections(&self) -> usize {
        lock(&self.table).connections
    }

    /// Of them, the front end's.
    pub fn front_end_connections(&self) -> usize {
        lock(&self.table).front_end
    }

    /// Of them, those over QUIC.
    pub fn quic_connections(&self) -> usize {
        lock(&self.table).quic
    }
}
