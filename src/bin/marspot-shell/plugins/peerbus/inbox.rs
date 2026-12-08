//! One Codex session's inbox: a socket in the Claude Code socket
//! directory, speaking the frames a Claude Code session accepts.
//!
//! The public socket is served by the session's relay process
//! (`marspot_peer::relay`), which Claude Code can match against the
//! registry record; the relay passes every connection to a private
//! socket here (through the message process, which keeps the relay
//! while the shell replaces its image: `inbox_relay`), and makes every
//! connection this session opens.
//!
//! Each accepted connection gets its own short-lived thread; a sender
//! writes a line and hangs up, and a liveness check connects and hangs
//! up without writing anything — both are normal.  Frames go to the
//! worker over its bounded channel; when that is full the sender is
//! told the message was refused, here, rather than queued without
//! bound.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use marspot_chan::{SyncSender, TrySendError};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use marspot_term::{lx_info, lx_warn};
use marspot_peer::frame::{self, DropReason, Inbound, Receipt};
use marspot_peer::mail::forward::{ACK_FULL, ACK_TAKEN, ACKS_ACTION};
use marspot_peer::{bounce, envelope};

use super::worker::Event;
use super::deliver::send_receipt;
use super::inbox_relay::{self, Relay};

/// Connections served at once per inbox.
const MAX_CONNS: usize = 8;
/// A sender gets this long to finish its line.
const READ_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) struct Inbox {
    /// The public socket peers write to.
    pub path: PathBuf,
    /// The relay's send socket.
    pub relay: PathBuf,
    relay_pid: i32,
    upstream: PathBuf,
    runner: Option<Relay>,
    stop: Arc<AtomicBool>,
    accept: Option<JoinHandle<()>>,
}

impl Inbox {
    /// The inbox for `agent`'s session `tag`: `<dir>/<agent pid>-<8
    /// hex>.sock`, the one an earlier image of this shell had when the
    /// message process kept it, or a new one.  The random part keeps a
    /// new inbox from colliding with a socket file a dead process left.
    pub fn open(dir: &Path, private: &Path, agent: marspot_proc::ProcId, tag: &str, key: u64, tx: SyncSender<Event>) -> std::io::Result<Inbox> {
        let upstream = inbox_relay::upstream_path(private, key);
        let _ = std::fs::remove_file(&upstream);
        let listener = marspot_term::uds_path::bind(&upstream)?;
        std::fs::set_permissions(&upstream, std::fs::Permissions::from_mode(0o600))?;
        let r = inbox_relay::start(dir, private, agent, tag, key, &upstream).inspect_err(|_| drop(std::fs::remove_file(&upstream)))?;
        let stop = Arc::new(AtomicBool::new(false));
        let address = format!("uds:{}", r.path.display());
        let accept = {
            let (stop, relay) = (stop.clone(), r.send.clone());
            marspot_term::threads::Builder::new()
                .name(format!("peerbus-inbox-{}", agent.pid))
                .spawn(move || accept_loop(listener, stop, key, address, relay, tx))?
        };
        lx_info!("peerbus.inbox.open", "inbox bound", path = r.path.display().to_string(), relay_pid = r.pid);
        Ok(Inbox { path: r.path.clone(), relay: r.send.clone(), relay_pid: r.pid, upstream, runner: Some(r), stop, accept: Some(accept) })
    }

    pub fn relay_pid(&self) -> i32 {
        self.relay_pid
    }

    /// End the relay, which removes the public socket, then stop
    /// accepting here.  The wake-up connection is made before the
    /// unlink, while the path still reaches the listener.
    pub fn close(mut self) {
        if let Some(r) = self.runner.take() {
            r.end();
        }
        self.stop.store(true, Ordering::SeqCst);
        let _ = marspot_term::uds_path::connect(&self.upstream);
        if let Some(h) = self.accept.take() {
            let _ = h.join();
        }
        let _ = std::fs::remove_file(&self.upstream);
        lx_info!("peerbus.inbox.close", "inbox closed", path = self.path.display().to_string());
    }
}

/// The `marspot-peer` binary: `MARSPOT_PEER_BIN`, then the binaries
/// tree an update runs from, then the one the app bundle ships beside
/// this shell, then `PATH`, then where `install-local` puts it.
///
/// The tree's first: a silent update and an install put the release's
/// own there, while the bundle keeps the one of the disk image it came
/// from.  Then the bundle's: on a machine that has only the app,
/// nothing else has put the helper anywhere.  A shell that updated
/// itself runs from outside the bundle and is told where the bundle is.
pub(super) fn peer_bin() -> Option<PathBuf> {
    peer_bins().into_iter().next()
}

/// Every `marspot-peer` that exists, in [`peer_bin`]'s order.  A hook or
/// MCP command written before the binaries tree had one still names a
/// later entry, and the session that read it runs that one until it
/// restarts.
pub(super) fn peer_bins() -> Vec<PathBuf> {
    if let Some(p) = std::env::var_os("MARSPOT_PEER_BIN") {
        return vec![PathBuf::from(p)];
    }
    let tree = marspot_term::paths::binaries_root().join("current");
    let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
    let bundle_dir = std::env::var_os("MARSPOT_BUNDLE_DIR").map(PathBuf::from);
    let on_path = std::env::var_os("PATH").into_iter().flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>()).find(|d| d.join("marspot-peer").is_file());
    let home = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/bin"));
    let mut out: Vec<PathBuf> = Vec::new();
    for p in std::iter::once(tree).chain(exe_dir).chain(bundle_dir).chain(on_path).chain(home).map(|d| d.join("marspot-peer")) {
        if p.is_file() && !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

fn accept_loop(listener: UnixListener, stop: Arc<AtomicBool>, key: u64, address: String, relay: PathBuf, tx: SyncSender<Event>) {
    let active = Arc::new(AtomicUsize::new(0));
    for conn in marspot_term::exec_lock::incoming(&listener) {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let Ok(conn) = conn else { continue };
        if active.load(Ordering::SeqCst) >= MAX_CONNS {
            let send = relay.to_string_lossy();
            bounce::turn_away(conn, &address, |to, r| drop(marspot_peer::relay::send_via(&send, to, r)));
            continue;
        }
        // read now: once the sender hangs up the kernel no longer says
        active.fetch_add(1, Ordering::SeqCst);
        let peer = peer_pid(&conn);
        let (active, address, relay, tx) = (active.clone(), address.clone(), relay.clone(), tx.clone());
        let spawned = marspot_term::threads::Builder::new().name("peerbus-conn".into()).spawn(move || {
            serve(conn, peer, key, &address, &relay, &tx);
            active.fetch_sub(1, Ordering::SeqCst);
        });
        if spawned.is_err() {
            lx_warn!("peerbus.inbox.spawn_failed", "could not start a connection thread");
        }
    }
}

/// What became of one line.
enum Took {
    Yes,
    /// The worker's queue is full: the message's reply address and id.
    Full(Option<String>, Option<String>),
    /// The message process asks for an answer to each frame after this.
    Acks,
    Gone,
}

/// Frames from one connection, in order.  The message process asks
/// (`forward::ACKS_ACTION`) to be answered `ok` or `full` for each
/// frame; it passes a frame not taken on again later, so that one gets
/// no receipt here.  Anyone else is told of a full queue by receipt.
fn serve(conn: UnixStream, peer_pid: Option<i32>, key: u64, address: &str, relay: &Path, tx: &SyncSender<Event>) {
    let _ = conn.set_read_timeout(Some(READ_TIMEOUT));
    let mut answers = conn.try_clone().ok();
    let mut acks: Option<UnixStream> = None;
    let mut reader = BufReader::new(conn.take(u64::MAX));
    let mut line = String::new();
    loop {
        line.clear();
        reader.get_mut().set_limit(frame::MAX_LINE as u64 + 1);
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => return,
            Ok(n) if n > frame::MAX_LINE => {
                lx_warn!("peerbus.inbox.line_too_long", "dropping connection", bytes = n);
                return;
            }
            Ok(_) => {}
        }
        let took = take(line.trim_end(), peer_pid, key, tx);
        if let Took::Full(..) = took {
            lx_warn!("peerbus.inbox.backlog_full", "not taking a message", key = key, acks = acks.is_some());
        }
        match (took, acks.as_mut()) {
            (Took::Gone, _) => return,
            (Took::Acks, None) => match answers.take() {
                Some(a) => acks = Some(a),
                None => return,
            },
            (took, Some(out)) => {
                let a = if matches!(took, Took::Full(..)) { ACK_FULL } else { ACK_TAKEN };
                if out.write_all(format!("{a}\n").as_bytes()).is_err() {
                    return;
                }
            }
            (Took::Full(Some(to), msg_id), None) => {
                send_receipt(relay, &to, address, Receipt::Dropped(DropReason::QueueFull), msg_id.as_deref(), "recipient inbox is full");
            }
            _ => {}
        }
    }
}

fn take(line: &str, peer_pid: Option<i32>, key: u64, tx: &SyncSender<Event>) -> Took {
    match frame::parse_line(line) {
        Ok(Inbound::User(f)) => {
            let reply_to = f.from.clone();
            let msg_id = f.msg_id.clone();
            match tx.try_send(Event::Inbound { key, frame: f, peer_pid }) {
                Ok(()) => Took::Yes,
                Err(TrySendError::Full(_)) => Took::Full(reply_to, msg_id),
                Err(TrySendError::Disconnected(_)) => Took::Gone,
            }
        }
        Ok(Inbound::Control { action, .. }) if action == ACKS_ACTION => Took::Acks,
        Ok(Inbound::Control { action, frame }) => {
            let from = frame.str_at("from").filter(|a| a.starts_with("uds:") && envelope::is_address(a));
            let ev = match (action.as_str(), from) {
                ("notify_when_idle", Some(from)) => frame
                    .str_at("msg_id")
                    .map(|id| Event::Subscribe { key, from: from.to_string(), msg_id: id.to_string() }),
                ("peer_idle_notice", Some(from)) => frame.str_at("state").map(|state| Event::Notice {
                    key,
                    from: from.to_string(),
                    state: state.to_string(),
                    finished_at: frame.get("finished_at").and_then(marspot_peer::json::Value::i64),
                }),
                _ => None, // receipts and actions this side does not take
            };
            match ev.map(|ev| tx.try_send(ev)) {
                Some(Err(TrySendError::Disconnected(_))) => Took::Gone,
                _ => Took::Yes,
            }
        }
        Ok(_) => Took::Yes, // auth and unknown frames: nothing to do
        Err(e) => {
            lx_warn!("peerbus.inbox.bad_frame", &e);
            Took::Yes
        }
    }
}

/// The connecting process, as the kernel reports it (LOCAL_PEERPID).
/// For the log only: a pid is provenance, not identity.  None once the
/// sender has closed (ENOTCONN), which a fast sender often has.
fn peer_pid(conn: &UnixStream) -> Option<i32> {
    use std::os::fd::AsRawFd;
    let mut pid: libc::pid_t = 0;
    let mut len = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
    let rc = unsafe {
        libc::getsockopt(conn.as_raw_fd(), libc::SOL_LOCAL, libc::LOCAL_PEERPID, (&raw mut pid).cast(), &mut len)
    };
    (rc == 0).then_some(pid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use marspot_chan::sync_channel;

    fn dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("pb-inbox-{}", marspot_peer::rand::hex(6)));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// `target/<profile>/marspot-peer`: the relay is the `marspot-mail`
    /// built beside it.
    fn relay_bin() -> PathBuf {
        marspot_term::test_env::built_binary("marspot-peer")
    }

    /// What an update or an install put in the binaries tree comes before
    /// the one the app bundle was shipped with.
    #[test]
    fn the_trees_marspot_peer_comes_before_the_bundles() {
        let mut sb = marspot_term::test_env::sandbox_state_dir();
        let bundle = marspot_term::test_env::TempDir::new("bundle");
        std::fs::write(bundle.join("marspot-peer"), b"the disk image's").unwrap();
        sb.env.set("MARSPOT_BUNDLE_DIR", bundle.path()).remove("MARSPOT_PEER_BIN");
        assert_eq!(peer_bin(), Some(bundle.join("marspot-peer")));
        let current = sb.path().join("binaries/current");
        std::fs::create_dir_all(&current).unwrap();
        std::fs::write(current.join("marspot-peer"), b"the release's").unwrap();
        assert_eq!(peer_bin(), Some(current.join("marspot-peer")));
    }

    /// The message process asks for answers: each frame gets `ok` or
    /// `full`, in order, and a full queue sends no receipt of its own.
    #[test]
    fn the_message_process_is_answered_frame_by_frame() {
        let (mut a, b) = UnixStream::pair().unwrap();
        let (tx, rx) = sync_channel(1);
        let t = marspot_term::threads::spawn(move || serve(b, None, 3, "uds:/tmp/pub.sock", Path::new("/nonexistent/send.sock"), &tx));
        let msg = |n: u32| frame::user_line(&format!("m{n}"), "uds:/tmp/s.sock", frame::Priority::Next, &format!("id-{n}"));
        a.write_all(format!("{{\"type\":\"control\",\"action\":\"{ACKS_ACTION}\"}}\n").as_bytes()).unwrap();
        a.write_all((msg(1) + &msg(2)).as_bytes()).unwrap();
        a.write_all(b"not json\n").unwrap();
        let mut answers = BufReader::new(a.try_clone().unwrap());
        let mut got = Vec::new();
        for _ in 0..3 {
            let mut l = String::new();
            answers.read_line(&mut l).unwrap();
            got.push(l.trim_end().to_string());
        }
        assert_eq!(got, [ACK_TAKEN, ACK_FULL, ACK_TAKEN], "a bad frame is not passed again");
        drop((a, answers));
        t.join().unwrap();
        let Event::Inbound { frame, .. } = rx.try_recv().unwrap() else { panic!("expected a message") };
        assert_eq!(frame.content, "m1");
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn frames_reach_the_worker_through_the_relay_and_close_removes_its_sockets() {
        let mut env = marspot_term::test_env::EnvGuard::new();
        env.set("MARSPOT_PEER_BIN", relay_bin());
        let d = dir();
        // the private sockets live in the state dir, which a sandbox can
        // put past the 104 bytes a sockaddr_un declares
        let private = d.join("p".repeat(140 - d.as_os_str().len()));
        std::fs::create_dir_all(&private).unwrap();
        let (tx, rx) = sync_channel(4);
        let agent = marspot_proc::proc_id(std::process::id() as i32).unwrap();
        let inbox = Inbox::open(&d, &private, agent, "t", 7, tx).unwrap();
        assert!(inbox.relay.as_os_str().len() > 104, "{}", inbox.relay.display());
        // a liveness check: connect and hang up
        drop(UnixStream::connect(&inbox.path).unwrap());
        let mut c = UnixStream::connect(&inbox.path).unwrap();
        // what a Claude Code sender checks against the registry record
        assert_eq!(peer_pid(&c), Some(inbox.relay_pid()), "the relay is the process on the public socket");
        c.write_all(b"{\"type\":\"auth\",\"token\":\"x\"}\n").unwrap();
        c.write_all(frame::user_line("hello", "uds:/nowhere.sock", frame::Priority::Next, "m1").as_bytes()).unwrap();
        c.write_all(frame::notify_when_idle_line("uds:/tmp/cc-socks/1.sock", "bypass", "s1").as_bytes()).unwrap();
        drop(c);
        let Event::Inbound { key, frame, .. } = rx.recv_timeout(Duration::from_secs(5)).unwrap() else {
            panic!("expected an inbound frame")
        };
        assert_eq!(key, 7);
        assert_eq!(frame.content, "hello");
        let Event::Subscribe { from, msg_id, .. } = rx.recv_timeout(Duration::from_secs(5)).unwrap() else {
            panic!("expected a subscription")
        };
        assert_eq!((from.as_str(), msg_id.as_str()), ("uds:/tmp/cc-socks/1.sock", "s1"));
        let (path, relay) = (inbox.path.clone(), inbox.relay.clone());
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        inbox.close();
        assert!(!path.exists() && !relay.exists());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
