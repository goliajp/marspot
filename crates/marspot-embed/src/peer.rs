//! The host as a peer: a record in a Claude session registry under the
//! host's own name, and an inbox socket served by `embed-inbox`, so
//! `marspot-peer send <host> …` and any agent session reach it.  What
//! arrives is kept in the host's inbox (`host_inbox`); whether to trust it is the
//! host's call.  The record names the host's process, so readers drop
//! it once the host is gone, and the host writes it again on open.

use std::io::BufRead;

use marspot_peer::control::{LineRead, MAX_SEND_BYTES};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use marspot_json::{Value, obj};
use marspot_peer::envelope::{self, Mode};
use marspot_peer::frame::{self, Inbound, Priority, UserFrame};

use crate::error::Error;
use crate::inner::Inner;
use crate::host_inbox::{Arrived, Incoming};
use crate::types::{Class, SessionId};
use crate::Embed;

/// What a record of ours says it is, beside Claude Code's own fields.
const ENTRYPOINT: &str = "marspot-embed";

pub(crate) struct Peer {
    pub socket: PathBuf,
    pub record: PathBuf,
}

/// The registry the host's record goes in: the default Claude one of
/// this user (`$CLAUDE_CONFIG_DIR`, else `~/.claude`).
fn registry_dir() -> PathBuf {
    let config = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".claude")
    });
    config.join("sessions")
}

fn mode(c: Class) -> Mode {
    match c {
        Class::Bypass => Mode::Bypass,
        Class::Prompting => Mode::Prompting,
    }
}

/// Bind the inbox and write the record.
pub(crate) fn register(inner: &Inner) -> std::io::Result<(Peer, UnixListener)> {
    let socket = inner.root.path().join("inbox.sock");
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket)?;
    crate::accept::listen(&listener)?;
    let dir = registry_dir();
    std::fs::create_dir_all(&dir)?;
    let pid = std::process::id() as i32;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
    let rec = obj([
        ("pid", Value::from(i64::from(pid))),
        ("sessionId", Value::from(format!("embed-{}-{pid}", inner.host.as_str()))),
        ("cwd", Value::from(inner.root.path().to_string_lossy().as_ref())),
        ("startedAt", Value::from(now)),
        ("procStart", Value::from(marspot_peer::proc::lstart(pid).unwrap_or_default())),
        ("peerProtocol", Value::from(1i64)),
        ("peerFeatures", Value::Arr(Vec::new())),
        ("kind", Value::from("interactive")),
        ("entrypoint", Value::from(ENTRYPOINT)),
        ("pidDomain", Value::from("darwin")),
        ("messagingSocketPath", Value::from(socket.to_string_lossy().as_ref())),
        ("name", Value::from(inner.host.as_str())),
        ("nameSource", Value::from("user")),
        ("nameSince", Value::from(now)),
        ("status", Value::from("idle")),
        ("updatedAt", Value::from(now)),
        ("marspotAgent", Value::from("host")),
        ("marspotPermissionClass", Value::from(mode(inner.accounts.cap_for(&inner.host)).as_str())),
    ]);
    let record = dir.join(format!("{pid}.json"));
    let tmp = dir.join(format!(".marspot-embed-{pid}.json.tmp"));
    std::fs::write(&tmp, rec.to_json())?;
    std::fs::rename(&tmp, &record)?;
    Ok((Peer { socket, record }, listener))
}

/// `embed-inbox`: block in `poll` on the host's inbox and the sessions'
/// diverted ones, and turn each user frame to the host into an event.
/// Woken for `close` by a connection of its own, and by `divert::sync`
/// when the set of sockets changed.
pub(crate) fn serve(inner: Arc<Inner>, listener: UnixListener) {
    loop {
        let diverts = crate::divert::fds(&inner);
        let mut fds = vec![listener.as_raw_fd(), inner.inbox_wake.fd()];
        fds.extend(diverts.iter().map(|(_, fd)| *fd));
        let ready = crate::accept::wait_readable(&fds);
        if inner.stop.load(Ordering::Acquire) {
            return;
        }
        if ready[1] {
            inner.inbox_wake.drain();
        }
        let ids: Vec<u64> = diverts.iter().zip(&ready[2..]).filter(|(_, r)| **r).map(|((id, _), _)| *id).collect();
        one_wake(&inner, ready[0].then_some(&listener), &ids);
    }
}

/// One wake: the connections waiting on the host's socket and on the
/// diverted ones of sessions `ids`, at most `ROUND_CONNS` of them in
/// all, read within one round; those left are served on the next wake.
/// How many were taken.
pub(crate) fn one_wake(inner: &Inner, host: Option<&UnixListener>, ids: &[u64]) -> usize {
    let round = crate::accept::Round::start();
    let conns = crate::divert::take_round(inner, host, ids);
    for (to, conn) in &conns {
        match to {
            None => {
                for a in read_messages(&mut round.reader(conn)) {
                    crate::host_inbox::take_in(inner, a);
                }
            }
            Some(id) => crate::divert::one(inner, *id, conn, round),
        }
    }
    conns.len()
}

/// The messages of one connection: at most 256 lines, each at most
/// `MAX_LINE` bytes (a longer one ends the connection), each body cut
/// to `MAX_SEND_BYTES`.
fn read_messages(r: &mut impl BufRead) -> Vec<Arrived> {
    let mut out = Vec::new();
    for _ in 0..256 {
        let Ok(LineRead::Line(line)) = marspot_peer::control::read_line(r) else { break };
        if let Ok(Inbound::User(f)) = frame::parse_line(&line) {
            out.push(arrived(f, None));
        }
    }
    out
}

/// `text` held to `MAX_SEND_BYTES`, cut at a character, saying so.
fn capped(mut text: String) -> String {
    if text.len() <= MAX_SEND_BYTES {
        return text;
    }
    let len = text.len();
    let mut at = MAX_SEND_BYTES;
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    text.truncate(at);
    text.push_str(&format!("\n[cut at {at} bytes of {len}]"));
    text
}

/// A message as the host keeps it; `to`: the session it was sent to,
/// `None` for the host itself.
pub(crate) fn arrived(f: UserFrame, to: Option<SessionId>) -> Arrived {
    let from = f.from.clone();
    let m = match envelope::parse(&f.content) {
        Some(p) => Incoming {
            to,
            from: p.from_name.or(p.from.clone()).or(from.clone()).unwrap_or_default(),
            from_class: match p.from_mode {
                Some(Mode::Bypass) => Class::Bypass,
                _ => Class::Prompting,
            },
            text: capped(p.body),
            reply_to: p.from,
        },
        None => Incoming { to, from: from.clone().unwrap_or_default(), from_class: Class::Prompting, text: capped(f.content), reply_to: from.clone() },
    };
    Arrived { m, sender: from, msg_id: f.msg_id }
}

/// Wake `serve` for good and remove the record and the socket.
pub(crate) fn unregister(peer: &Peer) {
    let _ = UnixStream::connect(&peer.socket);
    let _ = std::fs::remove_file(&peer.record);
    let _ = std::fs::remove_file(&peer.socket);
}

/// The host's own record, as a sender.
pub(crate) fn host_entry() -> Option<marspot_peer::registry::Entry> {
    marspot_peer::registry::read(&registry_dir(), std::process::id() as i32)
}

/// Send `text` from `me` to the pane, session or host named `to`.
pub(crate) fn send_as(me: &marspot_peer::registry::Entry, to: &str, text: &str) -> Result<(), String> {
    let entries = marspot_peer::peers::live_entries();
    let panes = marspot_peer::panes::live(&entries);
    marspot_peer::peers::send(me, &entries, &panes, to, text, Priority::Next, false).map(drop)
}

impl Embed {
    /// Send `text` to a pane, a session or a host by its name, as the
    /// host.  A recipient whose inbox only the app serves is reported
    /// not online while the app is not running.
    pub fn send(&self, to: &str, text: &str) -> Result<(), Error> {
        let fail = |m: String| Error::Io(std::io::Error::other(m));
        let me = host_entry().ok_or_else(|| fail("this host's own record is gone".into()))?;
        send_as(&me, to, text).map_err(fail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use marspot_peer::control::MAX_LINE;

    fn line(text: &str) -> String {
        format!("{}\n", frame::user_line(text, "uds:/tmp/x.sock", Priority::Next, "m1"))
    }

    #[test]
    fn a_line_over_the_cap_ends_the_connection_and_a_long_body_is_cut() {
        let long = "y".repeat(MAX_SEND_BYTES + 10);
        let input = format!("{}{}{}", line("short"), line(&long), "z".repeat(MAX_LINE + 2));
        let evs = read_messages(&mut std::io::Cursor::new(input.clone() + &line("after")));
        assert_eq!(evs.len(), 2, "the over-long line and what follows it are not read");
        let text = &evs[1].m.text;
        assert!(text.starts_with(&"y".repeat(MAX_SEND_BYTES)));
        assert!(text.ends_with(&format!("[cut at {MAX_SEND_BYTES} bytes of {}]", MAX_SEND_BYTES + 10)), "{}", &text[MAX_SEND_BYTES..]);
        assert_eq!(capped("é".repeat(MAX_SEND_BYTES)).len(), MAX_SEND_BYTES + format!("\n[cut at {MAX_SEND_BYTES} bytes of {}]", 2 * MAX_SEND_BYTES).len());
    }
}
