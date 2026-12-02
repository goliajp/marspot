//! Where the relay is and how this process reaches it: the `--relay`
//! setting, the TLS it needs, and the one address each connect attempt
//! dials.
//!
//! `wss://<name>[:<port>]` reaches a relay anywhere over TLS 1.3 (port
//! 443 unless given), its certificate checked for `<name>` against the
//! system's roots, or against one pinned certificate (`--relay-ca`).  A
//! plain `<host>:<port>` is a relay on this machine: over plain TCP an
//! on-path party could read the route id and pass a live registration
//! challenge through to the real studio, so a plain address that is not
//! loopback is refused.

use std::net::{SocketAddr, ToSocketAddrs};
use std::path::Path;

use grpcx_crypto::TlsConfig;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// Over TLS to `name`.
    Tls { name: String, port: u16 },
    /// Plain, on this machine.
    Plain { host: String, port: u16 },
}

fn port(p: &str, spec: &str) -> Result<u16, String> {
    p.parse().map_err(|_| format!("{spec}: no port"))
}

impl Target {
    pub fn parse(spec: &str) -> Result<Target, String> {
        if let Some(rest) = spec.strip_prefix("wss://") {
            let rest = rest.trim_end_matches('/');
            let (name, p) = match rest.rsplit_once(':') {
                Some((n, p)) if !p.contains(']') => (n, port(p, spec)?),
                _ => (rest, 443),
            };
            let name = name.trim_start_matches('[').trim_end_matches(']');
            if name.is_empty() || name.contains('/') {
                return Err(format!("{spec}: no relay name"));
            }
            return Ok(Target::Tls {
                name: name.to_string(),
                port: p,
            });
        }
        let (host, p) = spec
            .rsplit_once(':')
            .ok_or_else(|| format!("{spec}: no port"))?;
        Ok(Target::Plain {
            host: host
                .trim_start_matches('[')
                .trim_end_matches(']')
                .to_string(),
            port: port(p, spec)?,
        })
    }

    /// Resolve once, for one connect attempt: the addresses to dial in
    /// turn, so what was checked is what is dialled.  Every answer for a
    /// plain target must be on this machine.
    pub fn resolve(&self) -> Result<Vec<SocketAddr>, String> {
        let (host, port) = match self {
            Target::Tls { name, port } | Target::Plain { host: name, port } => {
                (name.as_str(), *port)
            }
        };
        let at: Vec<SocketAddr> = (host, port)
            .to_socket_addrs()
            .map_err(|e| format!("{host} does not resolve: {e}"))?
            .collect();
        if at.is_empty() {
            return Err(format!("{host} resolves to nothing"));
        }
        if let (Target::Plain { .. }, Some(a)) = (self, at.iter().find(|a| !a.ip().is_loopback())) {
            return Err(format!(
                "{host}:{port} is not on this machine ({a}); a relay elsewhere is reached only over TLS (wss://)"
            ));
        }
        Ok(at)
    }

    /// The `Host` of the WebSocket upgrade, and the name TLS checks.
    pub fn host(&self) -> String {
        match self {
            Target::Tls { name, .. } => name.clone(),
            Target::Plain { host, port } => format!("{host}:{port}"),
        }
    }

    /// The TLS client config a TLS target needs: one pinned certificate
    /// from `ca`, else the system's roots.  `None` for a plain target.
    pub fn tls(&self, ca: Option<&Path>) -> Result<Option<TlsConfig>, String> {
        if let Target::Plain { .. } = self {
            return Ok(None);
        }
        let cfg = match ca {
            Some(p) => {
                let pem = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
                TlsConfig::client_from_pem_roots(&pem)
                    .map_err(|e| format!("{}: {e}", p.display()))?
            }
            None => TlsConfig::client_with_system_roots()
                .map_err(|e| format!("the system's root certificates: {e}"))?,
        };
        Ok(Some(cfg))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_setting_names_a_tls_relay_or_a_plain_one() {
        let tls = |n: &str, p| {
            Ok(Target::Tls {
                name: n.into(),
                port: p,
            })
        };
        assert_eq!(
            Target::parse("wss://remote.example"),
            tls("remote.example", 443)
        );
        assert_eq!(
            Target::parse("wss://remote.example:8443/"),
            tls("remote.example", 8443)
        );
        assert_eq!(Target::parse("wss://[::1]:8443"), tls("::1", 8443));
        assert_eq!(
            Target::parse("127.0.0.1:4433"),
            Ok(Target::Plain {
                host: "127.0.0.1".into(),
                port: 4433
            })
        );
        assert!(Target::parse("wss://").is_err());
        assert!(Target::parse("wss://a.example:x").is_err());
        assert!(Target::parse("no port").is_err());
    }

    #[test]
    fn a_plain_relay_is_dialled_only_on_this_machine() {
        let plain = |s: &str| Target::parse(s).unwrap().resolve();
        assert!(plain("127.0.0.1:4433").unwrap()[0].ip().is_loopback());
        assert!(plain("[::1]:4433").is_ok());
        assert!(plain("192.0.2.1:4433").is_err(), "an address elsewhere");
        assert!(
            plain("relay.invalid:4433").is_err(),
            "a name that does not resolve"
        );
        // over TLS an address elsewhere is fine
        assert!(
            Target::parse("wss://192.0.2.1:4433")
                .unwrap()
                .resolve()
                .is_ok()
        );
    }

    #[test]
    fn a_tls_relay_takes_a_pinned_certificate_and_a_plain_one_none() {
        assert!(matches!(
            Target::parse("127.0.0.1:1").unwrap().tls(None),
            Ok(None)
        ));
        assert!(
            Target::parse("wss://a.example")
                .unwrap()
                .tls(Some(Path::new("/nonexistent/ca.pem")))
                .is_err()
        );
    }
}
