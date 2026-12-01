//! `Inbound::ViaHost`: a session whose messages from outside go to the
//! host.  Its peerbus name leads to a socket of the host's
//! (`divert/<id>.sock`, marked routed in the name table) rather than to
//! its agent's inbox.  What the host itself, or a process under one of
//! its sessions or helpers, sends there is passed on to the agent
//! unchanged; anything else is kept in the host's inbox naming the
//! session and never reaches the agent.  The sender is told apart by
//! the process at the other end of the connection while it is still
//! connected; one that wrote and closed already (as `marspot-peer send`
//! does) by the address its frames say they come from, the host's own
//! inbox or one of its agents'.  Like the control socket's rule this
//! guards against mistakes, not against a sender that lies.
//! `embed-inbox` serves these sockets beside the host's own.

use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::MutexGuard;

use marspot_peer::control::LineRead;
use marspot_peer::frame::{self, Inbound as Frame};

use crate::inner::Inner;
use crate::root::Root;
use crate::types::SessionId;

/// One connection's most lines.
const MAX_LINES: usize = 256;

pub(crate) fn path(root: &Root, id: u64) -> PathBuf {
    root.path().join("divert").join(format!("{id}.sock"))
}

fn diverts(inner: &Inner) -> MutexGuard<'_, Vec<(u64, UnixListener)>> {
    inner.diverts.lock().unwrap_or_else(|e| e.into_inner())
}

/// Bind a socket for each session in `want` that has none, and close
/// those of sessions no longer in it; `embed-inbox` is told when the
/// set changed.
pub(crate) fn sync(inner: &Inner, want: &[u64]) {
    let mut d = diverts(inner);
    let before = d.len();
    d.retain(|(id, _)| {
        let keep = want.contains(id);
        if !keep {
            let _ = std::fs::remove_file(path(&inner.root, *id));
        }
        keep
    });
    let mut changed = d.len() != before;
    for &id in want {
        if d.iter().any(|(have, _)| *have == id) {
            continue;
        }
        let p = path(&inner.root, id);
        let bound = p.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| {
            let _ = std::fs::remove_file(&p);
            let l = UnixListener::bind(&p)?;
            crate::accept::listen(&l)?;
            Ok(l)
        });
        if let Ok(l) = bound {
            d.push((id, l));
            changed = true;
        }
    }
    drop(d);
    if changed {
        inner.inbox_wake.wake();
    }
}

/// Every socket closed, on close.
pub(crate) fn close_all(inner: &Inner) {
    sync(inner, &[]);
}

/// The sockets to wait on, by session.
pub(crate) fn fds(inner: &Inner) -> Vec<(u64, RawFd)> {
    diverts(inner).iter().map(|(id, l)| (*id, l.as_raw_fd())).collect()
}

/// One wake's connections, from the host's own socket (`host`) and the
/// sockets of sessions `ids`, by [`crate::accept::take_round`]; each
/// with the session it was sent to, `None` for the host.
pub(crate) fn take_round(inner: &Inner, host: Option<&UnixListener>, ids: &[u64]) -> Vec<(Option<u64>, UnixStream)> {
    let d = diverts(inner);
    let mut to: Vec<Option<u64>> = host.iter().map(|_| None).collect();
    let mut ls: Vec<&UnixListener> = host.into_iter().collect();
    for (id, l) in d.iter().filter(|(id, _)| ids.contains(id)) {
        to.push(Some(*id));
        ls.push(l);
    }
    crate::accept::take_round(&ls).into_iter().map(|(i, c)| (to[i], c)).collect()
}

/// Whether the process at the other end is the host or runs under one
/// of its sessions or helpers.
fn from_inside(inner: &Inner, conn: &UnixStream) -> bool {
    match crate::accept::peer_pid(conn) {
        Some(pid) if pid == std::process::id() as i32 => true,
        Some(pid) => crate::control::session_of(inner, pid).is_some(),
        None => false,
    }
}

/// The addresses a frame from inside the host says it comes from: the
/// host's own inbox and those of its sessions' and helpers' agents.
fn inside_addresses(inner: &Inner) -> Vec<String> {
    let metas: Vec<crate::meta::Meta> = inner.table().sessions.values().map(|l| l.meta.clone()).collect();
    let mut out = vec![format!("uds:{}", inner.root.path().join("inbox.sock").display())];
    out.extend(metas.iter().filter_map(|m| crate::claude::record(m)?.socket).map(|s| format!("uds:{s}")));
    out
}

/// One connection to session `id`'s socket.
pub(crate) fn one(inner: &Inner, id: u64, conn: &UnixStream, round: crate::accept::Round) {
    let by_pid = from_inside(inner, conn);
    let mut r = round.reader(conn);
    let mut lines = Vec::new();
    for _ in 0..MAX_LINES {
        let Ok(LineRead::Line(line)) = marspot_peer::control::read_line(&mut r) else { break };
        lines.push(line);
    }
    let inside_at = if by_pid { Vec::new() } else { inside_addresses(inner) };
    let mut passing = Vec::new();
    for line in lines {
        let parsed = frame::parse_line(&line);
        let from = match &parsed {
            Ok(Frame::User(f)) => f.from.clone(),
            Ok(Frame::Control { frame, .. }) => frame.str_at("from").map(str::to_string),
            _ => None,
        };
        if by_pid || from.is_some_and(|f| inside_at.contains(&f)) {
            passing.push(line);
        } else if let Ok(Frame::User(f)) = parsed {
            crate::host_inbox::take_in(inner, crate::peer::arrived(f, Some(SessionId(id))));
        }
    }
    pass_on(inner, id, &passing);
}

/// Lines from inside the host, into the agent's own inbox as they came.
/// A message the agent's inbox cannot take now (its record is gone a
/// moment, as while it restarts) is kept in the host's inbox naming the
/// session rather than dropped.
fn pass_on(inner: &Inner, id: u64, lines: &[String]) {
    let meta = inner.table().sessions.get(&id).map(|l| l.meta.clone());
    let socket = meta.as_ref().and_then(|m| crate::claude::record(m)?.socket);
    for line in lines {
        let written = match (&meta, &socket) {
            (Some(m), Some(s)) => marspot_peer::inbox::write_in(&[crate::claude::registry_dir(m)], s, line).is_ok(),
            _ => false,
        };
        if let (false, Ok(Frame::User(f))) = (written, frame::parse_line(line)) {
            crate::host_inbox::take_in(inner, crate::peer::arrived(f, Some(SessionId(id))));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Duration;

    use crate::types::Event;

    /// The inbox thread takes a frame to the host and one to a diverted
    /// session from another process that closed at once, and turns each
    /// into an event naming its recipient.
    #[test]
    fn the_inbox_thread_serves_the_host_s_socket_and_a_diverted_one() {
        let dir = std::env::temp_dir().join(format!("embed-divert-{}-{}", std::process::id(), marspot_peer::rand::hex(4)));
        let inner = Arc::new(Inner::for_test(&dir));
        let host_sock = dir.join("inbox.sock");
        let l = UnixListener::bind(&host_sock).unwrap();
        crate::accept::listen(&l).unwrap();
        let i = Arc::clone(&inner);
        let t = std::thread::spawn(move || crate::peer::serve(i, l));
        sync(&inner, &[7]);
        for (sock, text) in [(host_sock.clone(), "to-host"), (path(&inner.root, 7), "to-seven")] {
            let line = frame::user_line(text, "uds:/tmp/x.sock", frame::Priority::Next, "m");
            let script = "import socket,sys\ns=socket.socket(socket.AF_UNIX)\ns.connect(sys.argv[1])\ns.sendall(sys.argv[2].encode())\n";
            let st = std::process::Command::new("/usr/bin/python3").args(["-c", script, sock.to_str().unwrap(), &line]).status().unwrap();
            assert!(st.success());
        }
        let mut woke = 0;
        while woke < 2 {
            match inner.events.next(Some(Duration::from_secs(10))) {
                Some(Event::Inbox { .. }) => woke += 1,
                Some(_) => {}
                None => panic!("no event"),
            }
        }
        let mut got: Vec<_> = inner.inbox().read(None, 10).into_iter().map(|m| (m.to, m.text)).collect();
        got.sort_by_key(|(to, _)| to.map(|s| s.0));
        assert_eq!(got, vec![(None, "to-host".to_string()), (Some(SessionId(7)), "to-seven".to_string())]);
        inner.stop.store(true, std::sync::atomic::Ordering::Release);
        let _ = UnixStream::connect(&host_sock);
        t.join().unwrap();
        close_all(&inner);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A message from inside the host to a session whose agent has no
    /// inbox at the moment is kept in the host's inbox, not dropped.
    #[test]
    fn a_message_from_inside_the_agent_cannot_take_now_is_kept_for_the_host() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("embed-divert-{}-{}", std::process::id(), marspot_peer::rand::hex(4)));
        let inner = Arc::new(Inner::for_test(&dir));
        sync(&inner, &[9]);
        let mut c = UnixStream::connect(path(&inner.root, 9)).unwrap();
        let line = frame::user_line("while-away", "uds:/tmp/x.sock", frame::Priority::Next, "m");
        c.write_all(format!("{line}\n").as_bytes()).unwrap();
        drop(c);
        assert_eq!(crate::peer::one_wake(&inner, None, &[9]), 1);
        match inner.events.next(Some(Duration::from_secs(5))) {
            Some(Event::Inbox { to, .. }) => assert_eq!(to, Some(SessionId(9))),
            other => panic!("{other:?}"),
        }
        let kept: Vec<_> = inner.inbox().read(None, 10).into_iter().map(|m| (m.to, m.text)).collect();
        assert_eq!(kept, vec![(Some(SessionId(9)), "while-away".to_string())]);
        close_all(&inner);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Silent senders on several diverted sockets: one wake takes at
    /// most `ROUND_CONNS` of them across all the sockets and ends with
    /// its round; a sender queued behind them is served on a later wake.
    #[test]
    fn one_wake_is_capped_across_sockets_and_a_sender_behind_waits_for_the_next() {
        use crate::accept::{ROUND_CONNS, ROUND_LIMIT};
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("embed-divert-{}-{}", std::process::id(), marspot_peer::rand::hex(4)));
        let inner = Arc::new(Inner::for_test(&dir));
        let ids = [1, 2, 3];
        sync(&inner, &ids);
        let root = &inner.root;
        let silent: Vec<UnixStream> = ids.iter().flat_map(|&id| (0..30).map(move |_| UnixStream::connect(path(root, id)).unwrap())).collect();
        let mut c = UnixStream::connect(path(root, 3)).unwrap();
        c.write_all(format!("{}\n", frame::user_line("behind", "uds:/tmp/x.sock", frame::Priority::Next, "m")).as_bytes()).unwrap();
        drop(c);
        let t = std::time::Instant::now();
        assert_eq!(crate::peer::one_wake(&inner, None, &ids), ROUND_CONNS);
        let took = t.elapsed();
        assert!(took < ROUND_LIMIT + Duration::from_millis(100), "one wake took {took:?}");
        assert!(inner.inbox().read(None, 10).is_empty(), "the sender behind the silent ones waits");
        assert_eq!(crate::peer::one_wake(&inner, None, &ids), 3 * 30 + 1 - ROUND_CONNS);
        let got: Vec<_> = inner.inbox().read(None, 10).into_iter().map(|m| (m.to, m.text)).collect();
        assert_eq!(got, vec![(Some(SessionId(3)), "behind".to_string())]);
        drop(silent);
        close_all(&inner);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
