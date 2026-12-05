//! Who runs an inbox's relay.  The message process does, so the inbox
//! outlives this image of the shell (`mail_client::open_relay`); a
//! shell running without one starts the relay itself, as its child,
//! tied to it by a pipe: that inbox ends with this image.

use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Command};
use marspot_term::launch::Child;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use marspot_proc::ProcId;
use marspot_term::{lx_info, lx_warn};

use super::mail_client;

/// How long a new relay gets to put its sockets up.
const RELAY_START: Duration = Duration::from_secs(5);

pub(super) enum Runner {
    /// The message process in `dir` keeps relay `id`.
    Mail { dir: PathBuf, id: String },
    Own { child: Child, stdin: Option<ChildStdin> },
}

pub(super) struct Relay {
    /// The public socket peers write to.
    pub path: PathBuf,
    /// The relay's send socket.
    pub send: PathBuf,
    pub pid: i32,
    pub runner: Runner,
}

/// This image's sockets in `private` for inbox `key`: an image after an
/// exec numbers its inboxes from one again, and an inbox the message
/// process kept must not reach a socket of the next image meant for
/// another.
pub(super) fn upstream_path(private: &Path, key: u64) -> PathBuf {
    static IMAGE: OnceLock<String> = OnceLock::new();
    private.join(format!("{}-{key}-in.sock", IMAGE.get_or_init(|| marspot_peer::rand::hex(6))))
}

/// The relay for `agent`'s session `tag`, with its public socket in
/// `dir`, passing what arrives to `upstream`.
pub(super) fn start(dir: &Path, private: &Path, agent: ProcId, tag: &str, key: u64, upstream: &Path) -> std::io::Result<Relay> {
    let mail = super::mail_proc::dir();
    match mail_client::open_relay(&mail, agent, tag, dir, upstream) {
        Some(Ok(o)) => {
            lx_info!("peerbus.inbox.relay", "the message process keeps this inbox", id = o.id.clone(), adopted = o.adopted, path = o.public.clone());
            Ok(Relay { path: o.public.into(), send: o.send.into(), pid: o.relay_pid, runner: Runner::Mail { dir: mail, id: o.id } })
        }
        Some(Err(e)) => Err(std::io::Error::other(format!("the message process: {e}"))),
        None => {
            lx_warn!("peerbus.inbox.own_relay", "no message process; this inbox ends with this image", agent = agent.pid);
            own(dir, private, agent.pid, key, upstream)
        }
    }
}

fn own(dir: &Path, private: &Path, agent: i32, key: u64, upstream: &Path) -> std::io::Result<Relay> {
    let path = dir.join(format!("{agent}-{}.sock", marspot_peer::rand::hex(8)));
    let send = private.join(format!("{key}-{}-send.sock", marspot_peer::rand::hex(4)));
    let _ = std::fs::remove_file(&send);
    let bin = super::mail_proc::bin().ok_or_else(|| std::io::Error::other("neither marspot-mail nor marspot-peer is installed"))?;
    // `relay` in marspot-mail and in an earlier marspot-peer alike
    let mut child = marspot_term::launch::spawn(Command::new(bin.path)
        .arg("relay")
        .args([&path, upstream, &send]), &marspot_term::launch::Opts::stdio(marspot_term::launch::Io::Piped, marspot_term::launch::Io::Null, marspot_term::launch::Io::Null))?;
    let deadline = Instant::now() + RELAY_START;
    while !(path.exists() && send.exists()) {
        if Instant::now() > deadline || child.try_wait()?.is_some() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::other("the relay did not start"));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let stdin = child.stdin.take();
    Ok(Relay { path, send, pid: child.id() as i32, runner: Runner::Own { child, stdin } })
}

impl Relay {
    /// End the relay; its public socket goes with it.
    pub(super) fn end(self) {
        match self.runner {
            Runner::Mail { dir, id } => {
                if let Err(e) = mail_client::close_relay(&dir, &id) {
                    lx_warn!("peerbus.inbox.close_failed", &e, id = id);
                }
            }
            Runner::Own { mut child, stdin } => {
                drop(stdin);
                let _ = child.wait();
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }
}
