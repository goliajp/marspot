//! The host as a peer: a record in a Claude session registry under the
//! host's own name, and an inbox socket served by `embed-inbox`, so
//! `marspot-peer send <host> …` and any agent session reach it.  What
//! arrives becomes an `Event::Message`; whether to trust it is the
//! host's call.  The record names the host's process, so readers drop
//! it once the host is gone, and the host writes it again on open.

use std::io::{BufRead, BufReader};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use marspot_json::{Value, obj};
use marspot_peer::envelope::{self, Mode};
use marspot_peer::frame::{self, Inbound, Priority};

use crate::error::Error;
use crate::inner::Inner;
use crate::types::{Class, Event};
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

/// `embed-inbox`: block in `accept` and turn each user frame into an
/// event.  Woken for `close` by a connection of its own.
pub(crate) fn serve(inner: Arc<Inner>, listener: UnixListener) {
    for conn in listener.incoming() {
        if inner.stop.load(Ordering::Acquire) {
            return;
        }
        let Ok(conn) = conn else { continue };
        let _ = conn.set_read_timeout(Some(Duration::from_secs(5)));
        for line in BufReader::new(conn).lines().map_while(Result::ok).take(256) {
            if let Ok(Inbound::User(f)) = frame::parse_line(&line) {
                inner.emit(message(f.content, f.from));
            }
        }
    }
}

fn message(content: String, from: Option<String>) -> Event {
    match envelope::parse(&content) {
        Some(p) => Event::Message {
            from: p.from_name.or(p.from.clone()).or(from).unwrap_or_default(),
            from_class: match p.from_mode {
                Some(Mode::Bypass) => Class::Bypass,
                _ => Class::Prompting,
            },
            text: p.body,
            reply_to: p.from,
        },
        None => Event::Message { from: from.clone().unwrap_or_default(), from_class: Class::Prompting, text: content, reply_to: from },
    }
}

/// Wake `serve` for good and remove the record and the socket.
pub(crate) fn unregister(peer: &Peer) {
    let _ = UnixStream::connect(&peer.socket);
    let _ = std::fs::remove_file(&peer.record);
    let _ = std::fs::remove_file(&peer.socket);
}

fn own_entry(record: &Path) -> Option<marspot_peer::registry::Entry> {
    marspot_peer::registry::read(record.parent()?, std::process::id() as i32)
}

impl Embed {
    /// Send `text` to a pane, a session or a host by its name, as the
    /// host.  A recipient whose inbox only the app serves is reported
    /// not online while the app is not running.
    pub fn send(&self, to: &str, text: &str) -> Result<(), Error> {
        let fail = |m: String| Error::Io(std::io::Error::other(m));
        let me = own_entry(&self.peer.record).ok_or_else(|| fail("this host's own record is gone".into()))?;
        let entries = marspot_peer::peers::live_entries();
        let panes = marspot_peer::panes::live(&entries);
        marspot_peer::peers::send(&me, &entries, &panes, to, text, Priority::Next, false).map(drop).map_err(fail)
    }
}
