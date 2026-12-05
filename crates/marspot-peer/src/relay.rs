//! `marspot-peer relay`: the process that stands for one Codex session
//! on the inbox sockets.
//!
//! Claude Code checks who is on the other end of an inbox socket: an
//! idle subscription is sent only to a socket whose listening process
//! is the pid in the recipient's registry record, and an idle notice
//! goes back only to a socket served by the process that sent the
//! subscription.  A Codex session's inbox is served by marspot, not by
//! Codex, so one small process per session takes that place: it
//! listens on the public inbox and passes every connection through to
//! marspot, and it makes every connection the session opens to a peer.
//! The registry record names this process.
//!
//! Started by the message process, it lives until the agent it stands
//! for exits, or until the message process ends it: a shell that
//! replaces its image keeps its inboxes.  Started with no agent (by a
//! shell that runs without a message process), it lives as long as its
//! standard input, the other end of which that shell holds.
//!
//! What arrives while nothing listens upstream is not dropped in
//! silence: each message's sender gets a refusal.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use marspot_chan::{Receiver, SyncSender};

use crate::frame;
use crate::json::{self, Value, obj};
use crate::relay_life::{self, Ev};
use crate::{bounce, inbox, registry};

/// Connections served at once, per socket.
const MAX_CONNS: usize = 8;
const IO_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a peer gets to take a frame.
const SEND_TIMEOUT: Duration = inbox::WRITE_TIMEOUT;

/// Serve until `agent` exits, or with no agent until standard input
/// closes.  `public` is the inbox peers write to, `upstream` where
/// marspot reads what arrives, `send` where this session hands over
/// frames for peers.
pub fn run(public: &Path, upstream: &Path, send: &Path, agent: Option<i32>) -> io::Result<()> {
    let inbox = bind(public)?;
    let outbox = bind(send)?;
    let (up, address) = (upstream.to_path_buf(), format!("uds:{}", public.display()));
    let (tx, rx) = relay_life::channel();
    let claims = agent.map(|_| tx.clone());
    let me = address.clone();
    spawn("relay-inbox", move || serve(inbox, &me, move |c| pass_through(c, &up, &address)))?;
    let me = format!("uds:{}", send.display());
    spawn("relay-send", move || serve(outbox, &me, move |c| send_for(c, &registry::default_dirs(), claims.as_ref())))?;
    match agent {
        Some(pid) => wait_for_exit(pid, tx, rx),
        // blocks until marspot closes the pipe, or exits
        None => drop(io::copy(&mut io::stdin().lock(), &mut io::sink())),
    }
    let _ = std::fs::remove_file(public);
    let _ = std::fs::remove_file(send);
    Ok(())
}

/// Until `pid` exits, or the message process that started this relay
/// has gone unreplaced for a while (`relay_life`).
#[cfg(target_os = "macos")]
fn wait_for_exit(pid: i32, tx: SyncSender<Ev>, rx: Receiver<Ev>) {
    let owner = i32::try_from(std::os::unix::process::parent_id()).ok().filter(|p| *p > 1);
    relay_life::wait(pid, owner, tx, rx, relay_life::orphan_wait());
}

#[cfg(not(target_os = "macos"))]
fn wait_for_exit(_pid: i32, _tx: SyncSender<Ev>, _rx: Receiver<Ev>) {
    let _ = io::copy(&mut io::stdin().lock(), &mut io::sink());
}

fn bind(path: &Path) -> io::Result<UnixListener> {
    let l = marspot_term::uds_path::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(l)
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> io::Result<()> {
    std::thread::Builder::new().name(name.into()).spawn(f).map(drop)
}

/// Serve each connection on a thread of its own; one over the cap is
/// read on the accepting thread, each message on it answered with a
/// dropped receipt from `address`.
fn serve(listener: UnixListener, address: &str, handle: impl Fn(UnixStream) + Send + Sync + Clone + 'static) {
    let active = Arc::new(AtomicUsize::new(0));
    for conn in marspot_term::exec_lock::incoming(&listener) {
        let Ok(conn) = conn else { continue };
        if active.load(Ordering::SeqCst) >= MAX_CONNS {
            bounce::turn_away(conn, address, |to, r| drop(inbox::write(to, r)));
            continue;
        }
        active.fetch_add(1, Ordering::SeqCst);
        let (active, handle) = (active.clone(), handle.clone());
        let spawned = spawn("relay-conn", move || {
            handle(conn);
            active.fetch_sub(1, Ordering::SeqCst);
        });
        if spawned.is_err() {
            continue;
        }
    }
}

/// Copy what a peer writes to marspot.  An empty connection (a
/// liveness check) is passed on as one too.  When marspot cannot be
/// reached, every message read is refused back to its sender.
fn pass_through(mut conn: UnixStream, upstream: &Path, address: &str) {
    let _ = conn.set_read_timeout(Some(IO_TIMEOUT));
    match marspot_term::uds_path::connect(upstream) {
        Ok(mut up) => {
            let _ = up.set_write_timeout(Some(IO_TIMEOUT));
            let _ = io::copy(&mut (&mut conn).take(frame::MAX_LINE as u64 * 4), &mut up);
        }
        Err(e) => refuse_all(conn, address, &format!("the recipient's marspot is not taking messages ({e}); nothing was delivered")),
    }
}

fn refuse_all(conn: UnixStream, address: &str, why: &str) {
    bounce::read_lines(conn, IO_TIMEOUT, |line| {
        if let Some((to, receipt)) = refusal(&line, address, why) {
            let _ = inbox::write(&to, &receipt);
        }
    });
}

/// For a message frame `line` that did not get through: where its
/// sender takes a receipt, and the receipt refusing it, from `address`.
/// None for any other frame, and for a message without a reply address.
pub fn refusal(line: &str, address: &str, why: &str) -> Option<(String, String)> {
    bounce::receipt(line, address, frame::Receipt::Refused, why)
}

/// A request to send, one JSON object per line:
/// `{"to":"/tmp/cc-socks/1.sock","line":"{…}"}`, answered `ok` or
/// `error: …` on a line of its own.  `dirs` is the session registry
/// the recipient is checked against.  A relay the message process
/// started also takes `{"owner":<pid>}` from a message process that
/// takes it over (`relay_life`).
fn send_for(conn: UnixStream, dirs: &[PathBuf], claims: Option<&SyncSender<Ev>>) {
    let _ = conn.set_read_timeout(Some(IO_TIMEOUT));
    let Ok(mut out) = conn.try_clone() else { return };
    let mut reader = BufReader::new((&conn).take(u64::MAX));
    let mut line = String::new();
    loop {
        line.clear();
        reader.get_mut().set_limit(frame::MAX_LINE as u64 * 2);
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let answer = match deliver(line.trim_end(), dirs, claims) {
            Ok(()) => "ok\n".to_string(),
            Err(e) => format!("error: {e}\n"),
        };
        if out.write_all(answer.as_bytes()).is_err() {
            return;
        }
    }
}

fn deliver(request: &str, dirs: &[PathBuf], claims: Option<&SyncSender<Ev>>) -> Result<(), String> {
    let v = json::parse(request)?;
    if let Some(pid) = relay_life::parse_claim(&v) {
        let tx = claims.ok_or("this relay has no owner to change")?;
        if !crate::proc::alive(pid) {
            return Err(format!("pid {pid} is not running"));
        }
        return tx.try_send(Ev::Claim(pid)).map_err(|e| e.to_string());
    }
    let to = v.str_at("to").ok_or("no `to`")?;
    let line = v.str_at("line").ok_or("no `line`")?;
    if line.contains('\n') {
        return Err("not one frame".into());
    }
    inbox::write_in(dirs, to, line)
}

/// Hand `line` (one frame, with or without its newline) to the relay at
/// `relay` for delivery to the socket at `to`.
pub fn send_via(relay: &str, to: &str, line: &str) -> Result<(), String> {
    let mut s = marspot_term::uds_path::connect(relay).map_err(|e| format!("this session's relay is not running: {e}"))?;
    let _ = s.set_read_timeout(Some(SEND_TIMEOUT + Duration::from_secs(5)));
    let req = obj([("to", Value::from(to)), ("line", Value::from(line.trim_end_matches('\n')))]).to_json();
    s.write_all(req.as_bytes()).and_then(|()| s.write_all(b"\n")).map_err(|e| e.to_string())?;
    let mut answer = String::new();
    BufReader::new(&s).read_line(&mut answer).map_err(|e| e.to_string())?;
    match answer.trim_end() {
        "ok" => Ok(()),
        "" => Err("the relay closed without answering".into()),
        other => Err(other.strip_prefix("error: ").unwrap_or(other).to_string()),
    }
}

/// marspot's private sockets for relay `key`, under `dir`: where the
/// relay passes inbound connections, and where it takes sends.
pub fn private_paths(dir: &Path, key: u64) -> (PathBuf, PathBuf) {
    (dir.join(format!("{key}-in.sock")), dir.join(format!("{key}-send.sock")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> PathBuf {
        let d = PathBuf::from(format!("/tmp/mpr-{}", crate::rand::hex(6)));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A frame through the inbox reaches upstream byte for byte, and a
    /// send request reaches its target, from the relay's own process.
    #[test]
    fn frames_pass_both_ways() {
        let d = dir();
        let (public, upstream, send, target) = (d.join("pub.sock"), d.join("up.sock"), d.join("send.sock"), d.join("t.sock"));
        let up = UnixListener::bind(&upstream).unwrap();
        let tl = UnixListener::bind(&target).unwrap();
        let (inbox, outbox) = (bind(&public).unwrap(), bind(&send).unwrap());
        let u = upstream.clone();
        spawn("t-in", move || serve(inbox, "uds:/pub", move |c| pass_through(c, &u, "uds:/pub"))).unwrap();
        let reg = vec![d.clone()];
        spawn("t-out", move || serve(outbox, "uds:/send", move |c| send_for(c, &reg, None))).unwrap();
        let me = std::process::id() as i32;
        let rec = format!(
            "{{\"pid\":{me},\"procStart\":\"{}\",\"messagingSocketPath\":\"{}\"}}",
            crate::proc::lstart(me).unwrap(),
            target.display()
        );
        std::fs::write(d.join(format!("{me}.json")), rec).unwrap();

        let mut c = UnixStream::connect(&public).unwrap();
        c.write_all(b"{\"type\":\"user\"}\n").unwrap();
        drop(c);
        let (mut got, _) = up.accept().unwrap();
        let mut s = String::new();
        got.read_to_string(&mut s).unwrap();
        assert_eq!(s, "{\"type\":\"user\"}\n");

        send_via(send.to_str().unwrap(), target.to_str().unwrap(), "{\"a\":1}\n").unwrap();
        let (mut got, _) = tl.accept().unwrap();
        let mut s = String::new();
        got.read_to_string(&mut s).unwrap();
        assert_eq!(s, "{\"a\":1}\n");

        let err = send_via(send.to_str().unwrap(), d.join("nobody.sock").to_str().unwrap(), "{}").unwrap_err();
        assert!(!err.is_empty());
        assert_eq!(std::fs::metadata(&public).unwrap().permissions().mode() & 0o777, 0o600);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// With nothing listening upstream, the sender of each message gets
    /// a refusal naming its message, not a silent close.
    #[test]
    fn a_message_upstream_cannot_take_is_refused_to_its_sender() {
        let d = dir();
        let (public, upstream, sender) = (d.join("pub.sock"), d.join("nobody.sock"), d.join("sender.sock"));
        let from = UnixListener::bind(&sender).unwrap();
        let inbox = bind(&public).unwrap();
        let (u, address) = (upstream.clone(), format!("uds:{}", public.display()));
        spawn("t-in", move || serve(inbox, "uds:/pub", move |c| pass_through(c, &u, &address))).unwrap();
        let mut c = UnixStream::connect(&public).unwrap();
        let line = frame::user_line("hello", &format!("uds:{}", sender.display()), frame::Priority::Next, "m-1");
        c.write_all(line.as_bytes()).unwrap();
        drop(c);
        let (mut got, _) = from.accept().unwrap();
        let mut s = String::new();
        got.read_to_string(&mut s).unwrap();
        let v = json::parse(s.trim_end()).unwrap();
        assert_eq!(v.str_at("action"), Some("peer_message_status"), "{s}");
        assert_eq!(v.str_at("status_detail"), Some("refused"));
        assert_eq!(v.str_at("orig_msg_id"), Some("m-1"));
        assert_eq!(v.str_at("from"), Some(format!("uds:{}", public.display()).as_str()));
        assert!(refusal(r#"{"type":"control","action":"x"}"#, "uds:/a", "why").is_none());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
