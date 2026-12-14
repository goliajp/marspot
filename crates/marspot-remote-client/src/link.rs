//! The relay call a native client talks to the studio over: grpcx's
//! WebTransport client to the relay named in the pairing code, one
//! `Device` call for the studio's route, and in it link messages.  The
//! server's certificate chain goes to the host, which judges it with
//! the platform's trust store; nothing here trusts a chain on its own.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use grpcx::{Metadata, Method, RpcError, RpcKind, StreamChannel, StreamRx, StreamTx};
use grpcx_crypto::{CertRejected, TlsConfig};
use marspot_remote_proto::relay as rp;

/// Why a link call failed.  The numbers are what the C functions return;
/// the reason text is the link's output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkEnd {
    /// The relay address or the route is malformed.
    Malformed = 1,
    /// The relay knows no studio on the route right now.
    Offline = 20,
    /// The studio refused the device (`studio refused: <code>`).
    Refused = 21,
    /// The host refused the relay's certificate chain.
    Untrusted = 22,
    /// The relay or the studio ended the call.
    Ended = 23,
    /// The network failed, or the link was closed here.
    Transport = 24,
}

impl LinkEnd {
    /// Whether waiting and trying again can help.
    pub fn retryable(self) -> bool {
        matches!(self, LinkEnd::Offline | LinkEnd::Ended | LinkEnd::Transport)
    }
}

/// The host's judgement of a certificate chain: 0 to trust it, anything
/// else to refuse, with up to `reason_cap` bytes of UTF-8 reason written
/// at `reason` and their count at `reason_len`.  `der` and `der_len`
/// hold `count` certificates, leaf first; `name` is the relay's host
/// name (or IP address).  Called on grpcx's connection thread.
pub type CertCheck = unsafe extern "C" fn(
    context: *mut c_void,
    der: *const *const u8,
    der_len: *const usize,
    count: usize,
    name: *const u8,
    name_len: usize,
    reason: *mut u8,
    reason_cap: usize,
    reason_len: *mut usize,
) -> u32;

const REASON_CAP: usize = 512;

/// How long the studio may be silent before the link counts as lost.  It
/// pings a device it heard nothing from every 20 seconds, so this is two
/// pings missed.  A phone that lost its network gets no error from it:
/// without this the app would show a dead connection as connected.
const SILENT_AFTER: Duration = Duration::from_secs(45);

pub(crate) struct HostCheck {
    check: CertCheck,
    context: *mut c_void,
}

// SAFETY: the host promises a thread-safe callback whose context stays
// valid until the link is freed, and the link joins grpcx's thread then
unsafe impl Send for HostCheck {}
// SAFETY: as above
unsafe impl Sync for HostCheck {}

impl HostCheck {
    pub(crate) fn new(check: CertCheck, context: *mut c_void) -> Self {
        HostCheck { check, context }
    }

    fn verify(&self, chain: &[&[u8]], name: &str) -> Result<(), CertRejected> {
        let der: Vec<*const u8> = chain.iter().map(|c| c.as_ptr()).collect();
        let lens: Vec<usize> = chain.iter().map(|c| c.len()).collect();
        let mut reason = [0u8; REASON_CAP];
        let mut written = 0usize;
        // SAFETY: every pointer is valid for the call, and the reason
        // buffer holds `REASON_CAP` writable bytes
        let verdict = unsafe {
            (self.check)(
                self.context,
                der.as_ptr(),
                lens.as_ptr(),
                chain.len(),
                name.as_ptr(),
                name.len(),
                reason.as_mut_ptr(),
                REASON_CAP,
                &mut written,
            )
        };
        if verdict == 0 {
            return Ok(());
        }
        let text = String::from_utf8_lossy(&reason[..written.min(REASON_CAP)]).into_owned();
        Err(CertRejected(if text.is_empty() { "the platform does not trust the relay".into() } else { text }))
    }
}

/// One `Device` call to a relay.
pub struct Link {
    check: Arc<HostCheck>,
    /// the last refusal the host gave, for the call's failure text
    rejected: Arc<Mutex<Option<String>>>,
    channel: Mutex<Option<StreamChannel>>,
    call: OnceLock<(StreamTx, StreamRx)>,
    /// set by `close`, under the channel lock, so a connect running on
    /// another thread cannot install a call after it
    closed: AtomicBool,
}

/// The TLS name in a relay authority (`host:port`, `[v6]:port`).
pub fn server_name(relay: &str) -> Option<&str> {
    let (host, port) = relay.rsplit_once(':')?;
    port.parse::<u16>().ok().filter(|p| *p != 0)?;
    if let Some(inner) = host.strip_prefix('[') {
        let inner = inner.strip_suffix(']')?;
        return inner.parse::<std::net::Ipv6Addr>().is_ok().then_some(inner);
    }
    (!host.is_empty() && !host.contains(':')).then_some(host)
}

impl Link {
    pub(crate) fn new(check: HostCheck) -> Link {
        Link {
            check: Arc::new(check),
            rejected: Arc::default(),
            channel: Mutex::new(None),
            call: OnceLock::new(),
            closed: AtomicBool::new(false),
        }
    }

    /// Resolve the relay, start the connection and open the call for
    /// `route`.  The TLS handshake runs on; its failure surfaces on the
    /// first receive.
    pub fn connect(&self, relay: &str, route: &[u8]) -> Result<(), (LinkEnd, String)> {
        let name = server_name(relay).ok_or((LinkEnd::Malformed, format!("not a relay address: {relay}")))?;
        if route.len() != rp::ROUTE_LEN {
            return Err((LinkEnd::Malformed, "a route is 16 bytes".into()));
        }
        if self.call.get().is_some() {
            return Err((LinkEnd::Malformed, "the link is connected already".into()));
        }
        let mut tls = TlsConfig::client();
        let (check, rejected) = (Arc::clone(&self.check), Arc::clone(&self.rejected));
        let verifier = move |chain: &[&[u8]], name: &str| {
            let verdict = check.verify(chain, name);
            if let Err(CertRejected(why)) = &verdict {
                *rejected.lock().unwrap_or_else(|p| p.into_inner()) = Some(why.clone());
            }
            verdict
        };
        tls.set_cert_verifier(Arc::new(verifier)).map_err(|_| (LinkEnd::Transport, "TLS refused the verifier".into()))?;
        let channel = StreamChannel::connect_wt(relay, &tls, name, None).map_err(|e| self.ending(&e))?;
        let method = Method { service: rp::SERVICE.into(), method: rp::DEVICE.into(), kind: RpcKind::BidirectionalStreaming };
        let md = Metadata { headers: vec![(rp::ROUTE.into(), rp::hex(route).into_bytes())] };
        let call = channel.open(&method, &md).map_err(|e| self.ending(&e))?;
        let mut slot = self.channel.lock().unwrap_or_else(|p| p.into_inner());
        if self.closed.load(Ordering::SeqCst) {
            return Err((LinkEnd::Transport, "the link was closed".into()));
        }
        if self.call.set(call).is_err() {
            return Err((LinkEnd::Malformed, "the link is connected already".into()));
        }
        *slot = Some(channel);
        Ok(())
    }

    /// Send one link data message (a handshake message or a record).
    pub fn send(&self, message: &[u8]) -> Result<(), (LinkEnd, String)> {
        let (tx, _) = self.call.get().ok_or((LinkEnd::Transport, "the link is not connected".into()))?;
        tx.blocking_send(&link_message(rp::LINK_DATA, message)).map_err(|e| self.ending(&e))
    }

    /// The next data message, answering the relay's pings on the way.
    pub fn receive(&self) -> Result<Vec<u8>, (LinkEnd, String)> {
        self.receive_within(SILENT_AFTER)
    }

    fn receive_within(&self, silent_after: Duration) -> Result<Vec<u8>, (LinkEnd, String)> {
        let (tx, rx) = self.call.get().ok_or((LinkEnd::Transport, "the link is not connected".into()))?;
        loop {
            let message = match grpcx_rt::block_on(grpcx_rt::timeout(silent_after, rx.recv())) {
                Ok(Ok(Some(m))) => m,
                Ok(Ok(None)) => return Err((LinkEnd::Ended, "the relay ended the call".into())),
                Ok(Err(e)) => return Err(self.ending(&e)),
                Err(_) => return Err((LinkEnd::Transport, format!("nothing heard for {} s", silent_after.as_secs()))),
            };
            let Some((&kind, body)) = message.split_first() else { continue };
            match kind {
                rp::LINK_DATA => return Ok(body.to_vec()),
                rp::LINK_PING => tx.blocking_send(&link_message(rp::LINK_PONG, body)).map_err(|e| self.ending(&e))?,
                _ => {}
            }
        }
    }

    /// End the call and the connection; a receive or send blocked on
    /// another thread returns.
    pub fn close(&self) {
        let channel = {
            let mut slot = self.channel.lock().unwrap_or_else(|p| p.into_inner());
            self.closed.store(true, Ordering::SeqCst);
            slot.take()
        };
        if let Some((tx, _)) = self.call.get() {
            tx.close();
        }
        drop(channel);
    }

    fn ending(&self, error: &RpcError) -> (LinkEnd, String) {
        if let Some(why) = self.rejected.lock().unwrap_or_else(|p| p.into_inner()).clone() {
            return (LinkEnd::Untrusted, why);
        }
        classify(error)
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.close();
    }
}

fn link_message(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut m = Vec::with_capacity(body.len() + 1);
    m.push(kind);
    m.extend_from_slice(body);
    m
}

/// What a failed call means to the device, and its text.
pub fn classify(error: &RpcError) -> (LinkEnd, String) {
    match error {
        RpcError::Status(s) if s.message.starts_with(rp::REFUSED) => (LinkEnd::Refused, s.message.clone()),
        RpcError::Status(s) if s.message.starts_with(rp::OFFLINE) => (LinkEnd::Offline, s.message.clone()),
        RpcError::Status(s) if s.message.is_empty() => (LinkEnd::Ended, format!("the relay ended the call ({:?})", s.code)),
        RpcError::Status(s) => (LinkEnd::Ended, s.message.clone()),
        RpcError::Transport(t) => (LinkEnd::Transport, (*t).to_owned()),
        other => (LinkEnd::Transport, format!("{other:?}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use grpcx::{Status, StatusCode};

    fn status(message: &str) -> RpcError {
        RpcError::Status(Status { code: StatusCode::Unavailable, message: message.into() })
    }

    unsafe extern "C" fn unasked(
        _: *mut c_void,
        _: *const *const u8,
        _: *const usize,
        _: usize,
        _: *const u8,
        _: usize,
        _: *mut u8,
        _: usize,
        _: *mut usize,
    ) -> u32 {
        1
    }

    #[test]
    fn a_silent_peer_ends_the_receive_as_retryable() {
        let silent = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let link = Link::new(HostCheck::new(unasked, std::ptr::null_mut()));
        link.connect(&silent.local_addr().unwrap().to_string(), &[0; rp::ROUTE_LEN]).unwrap();
        // the connection itself gives up only after ten seconds
        let started = std::time::Instant::now();
        let (end, why) = link.receive_within(Duration::from_secs(1)).unwrap_err();
        assert_eq!((end, why.as_str()), (LinkEnd::Transport, "nothing heard for 1 s"));
        assert!(end.retryable() && started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn relay_statuses_read_as_offline_refused_or_ended() {
        assert_eq!(classify(&status("studio offline; last seen 17")).0, LinkEnd::Offline);
        let refused = classify(&status("studio refused: pairing-closed"));
        assert_eq!(refused, (LinkEnd::Refused, "studio refused: pairing-closed".into()));
        assert_eq!(classify(&status("the studio left")), (LinkEnd::Ended, "the studio left".into()));
        assert_eq!(classify(&RpcError::Transport("udp: connect failed")).0, LinkEnd::Transport);
    }

    #[test]
    fn only_ends_a_wait_can_mend_are_retried() {
        assert!(LinkEnd::Offline.retryable() && LinkEnd::Ended.retryable() && LinkEnd::Transport.retryable());
        assert!(!LinkEnd::Refused.retryable() && !LinkEnd::Untrusted.retryable() && !LinkEnd::Malformed.retryable());
    }

    unsafe extern "C" fn trust_all(
        _: *mut c_void,
        _: *const *const u8,
        _: *const usize,
        _: usize,
        _: *const u8,
        _: usize,
        _: *mut u8,
        _: usize,
        _: *mut usize,
    ) -> u32 {
        0
    }

    #[test]
    fn a_connect_after_close_installs_no_call() {
        let link = Link::new(HostCheck::new(trust_all, std::ptr::null_mut()));
        link.close();
        let ended = link.connect("127.0.0.1:9", &[7; rp::ROUTE_LEN]).unwrap_err();
        assert_eq!((ended.0 as u32, ended.1.as_str()), (24, "the link was closed"));
        assert!(link.call.get().is_none());
        assert_eq!(link.send(b"x").unwrap_err().0, LinkEnd::Transport);
    }

    #[test]
    fn the_tls_name_is_the_host_of_the_relay_address() {
        assert_eq!(server_name("remote.marspot.com:4433"), Some("remote.marspot.com"));
        assert_eq!(server_name("[::1]:4433"), Some("::1"));
        assert_eq!(server_name("127.0.0.1:9"), Some("127.0.0.1"));
        for bad in ["remote.marspot.com", "host:0", "host:x", ":4433", "::1:4433", "[]:4433", "[x]:1"] {
            assert_eq!(server_name(bad), None, "{bad}");
        }
    }
}
