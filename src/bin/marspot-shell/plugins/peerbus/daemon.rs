//! The worker's connections to Codex app-servers: one per `CODEX_HOME`,
//! opened on first use, with a reader thread that turns everything the
//! daemon sends into worker events.

use std::path::Path;
use marspot_chan::RecvTimeoutError;
use std::time::Instant;

use marspot_peer::json::Value;
use marspot_peer::registry::Status;
use marspot_peer::rpc::{self, Rpc, RpcError};
use marspot_term::{lx_info, lx_warn};

use super::worker::{Binding, Conn, Event, Worker, CALL_TIMEOUT, OPT_OUT, RETRY_MAX};

impl Worker {
    pub(super) fn conn(&mut self, home: &Path) -> Result<&Conn, RpcError> {
        if !self.conns.contains_key(home) {
            let sock = home.join("app-server-control/app-server-control.sock");
            let rpc = Rpc::connect(&sock, "marspot-peerbus", marspot::PRODUCT_VERSION, OPT_OUT, CALL_TIMEOUT)?;
            // "codex-tui/0.163.0 (…)" → "0.163.0"
            let version = rpc.user_agent.split([' ', '/']).nth(1).unwrap_or_default().to_string();
            let (tx, mut events) = rpc.into_split();
            events.set_read_timeout(None)?;
            let (wtx, h) = (self.tx.clone(), home.to_path_buf());
            // Detached: `teardown` shuts the socket down, which ends the
            // read, and the send after it fails once the worker is gone.
            marspot_term::threads::Builder::new()
                .name("peerbus-daemon".into())
                .spawn(move || loop {
                    match events.recv() {
                        Ok(msg) => {
                            if wtx.send(Event::Rpc { home: h.clone(), msg }).is_err() {
                                return;
                            }
                        }
                        Err(_) => {
                            let _ = wtx.send(Event::RpcClosed { home: h });
                            return;
                        }
                    }
                })
                .map_err(RpcError::Io)?;
            lx_info!("peerbus.daemon.connected", "app-server connected", home = home.display().to_string(), version = version.clone());
            self.conns.insert(home.to_path_buf(), Conn { tx, version });
        }
        Ok(&self.conns[home])
    }

    pub(super) fn call(&mut self, home: &Path, method: &str, params: Value) -> Result<Value, RpcError> {
        let id = self.conn(home)?.tx.request(method, params)?;
        let deadline = Instant::now() + CALL_TIMEOUT;
        loop {
            match self.rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(Event::Rpc { home: h, msg }) if h == home => match rpc::answer(&msg) {
                    Some((got, result)) if got == id => return result,
                    Some(_) => {} // the answer to a call that already timed out
                    None => self.set_aside(Event::Rpc { home: h, msg }),
                },
                Ok(Event::RpcClosed { home: h }) => {
                    self.connection_closed(&h);
                    if h == home { return Err(RpcError::Closed); }
                }
                Ok(ev) => self.set_aside(ev),
                Err(RecvTimeoutError::Timeout) => {
                    return Err(RpcError::Protocol(format!("{method}: no answer in {}s", CALL_TIMEOUT.as_secs())));
                }
                Err(RecvTimeoutError::Disconnected) => return Err(RpcError::Closed),
            }
        }
    }

    pub(super) fn connection_closed(&mut self, home: &Path) {
        if self.conns.remove(home).is_some() {
            lx_warn!("peerbus.daemon.closed", "app-server connection closed", home = home.display().to_string());
            self.bindings.values_mut().filter(|b| b.home == home).for_each(Binding::stop_hearing);
            self.schedule_retry();
        }
    }

    pub(super) fn schedule_retry(&mut self) {
        self.retry_at = Some(Instant::now() + self.backoff);
        self.backoff = (self.backoff * 2).min(RETRY_MAX);
    }
}

/// A thread status as the registry words it.
pub(super) fn status_of(s: &Value) -> Option<Status> {
    match s.str_at("type")? {
        "idle" => Some(Status::Idle),
        "active" => {
            let waiting = s.get("activeFlags").map_or(&[][..], Value::arr).iter().filter_map(Value::str).any(|f| f.starts_with("waiting"));
            Some(if waiting { Status::Waiting } else { Status::Busy })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use marspot_peer::json::parse;

    #[test]
    fn statuses_map_to_registry_words() {
        assert_eq!(status_of(&parse(r#"{"type":"idle"}"#).unwrap()), Some(Status::Idle));
        assert_eq!(status_of(&parse(r#"{"type":"active","activeFlags":[]}"#).unwrap()), Some(Status::Busy));
        assert_eq!(status_of(&parse(r#"{"type":"active","activeFlags":["waitingOnApproval"]}"#).unwrap()), Some(Status::Waiting));
        assert_eq!(status_of(&parse(r#"{"type":"systemError"}"#).unwrap()), None);
    }
}
