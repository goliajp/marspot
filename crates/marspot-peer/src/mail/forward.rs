//! What one relay's inbox hands the message process, passed on to the
//! shell's private socket for that inbox.
//!
//! The shell replaces its image now and then; while its new image has
//! not yet taken the inbox back, its socket is gone or refuses, and
//! what arrives waits here, in order, up to [`MAX_HELD`] frames or
//! [`MAX_HELD_BYTES`].  A message beyond that is refused back to its
//! sender, never dropped in silence.  `attach` names the socket of the
//! image that took the inbox and passes on what waited.

use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::frame;

/// Frames that wait for the shell, per inbox.
pub const MAX_HELD: usize = 256;
pub const MAX_HELD_BYTES: usize = 16 << 20;
/// Connections served at once, per inbox.
const MAX_CONNS: usize = 8;
const IO_TIMEOUT: Duration = Duration::from_secs(30);

pub struct Forward {
    /// Where the relay passes what arrives.
    pub inlet: PathBuf,
    /// The inbox's public address, which a refusal comes from.
    address: String,
    /// The relay's send socket, which a refusal goes through.
    send: PathBuf,
    state: Mutex<State>,
    closing: AtomicBool,
}

#[derive(Default)]
struct State {
    upstream: Option<PathBuf>,
    held: VecDeque<String>,
    bytes: usize,
}

impl Forward {
    /// Listen on `inlet`, passing what arrives to `upstream` once one is
    /// attached.
    pub fn start(inlet: PathBuf, public: &Path, send: PathBuf, upstream: Option<PathBuf>) -> io::Result<Arc<Forward>> {
        let _ = std::fs::remove_file(&inlet);
        let listener = marspot_term::uds_path::bind(&inlet)?;
        std::fs::set_permissions(&inlet, std::fs::Permissions::from_mode(0o600))?;
        let state = Mutex::new(State { upstream, ..State::default() });
        let f = Arc::new(Forward { inlet, address: format!("uds:{}", public.display()), send, state, closing: AtomicBool::new(false) });
        let me = f.clone();
        std::thread::Builder::new().name("mail-inlet".into()).spawn(move || me.accept(listener))?;
        Ok(f)
    }

    fn accept(self: Arc<Self>, listener: UnixListener) {
        let active = Arc::new(AtomicUsize::new(0));
        for conn in listener.incoming() {
            if self.closing.load(Ordering::SeqCst) {
                return;
            }
            let Ok(conn) = conn else { continue };
            if active.load(Ordering::SeqCst) >= MAX_CONNS {
                continue; // the relay sees the connection close
            }
            active.fetch_add(1, Ordering::SeqCst);
            let (me, active) = (self.clone(), active.clone());
            let spawned = std::thread::Builder::new().name("mail-inlet-conn".into()).spawn(move || {
                me.read(conn);
                active.fetch_sub(1, Ordering::SeqCst);
            });
            if spawned.is_err() {
                continue;
            }
        }
    }

    fn read(&self, conn: UnixStream) {
        let _ = conn.set_read_timeout(Some(IO_TIMEOUT));
        let mut reader = BufReader::new(conn.take(frame::MAX_LINE as u64 * 4));
        let mut line = String::new();
        while matches!(reader.read_line(&mut line), Ok(n) if n > 0) {
            if line.ends_with('\n') {
                self.take(std::mem::take(&mut line));
            } else {
                line.clear(); // cut off by the limit: not a frame
            }
        }
    }

    /// One frame, newline included, for the shell.
    pub fn take(&self, line: String) {
        let refused = {
            let mut st = self.state.lock().unwrap();
            let refused = (st.held.len() >= MAX_HELD || st.bytes + line.len() > MAX_HELD_BYTES).then_some(line.clone());
            if refused.is_none() {
                st.bytes += line.len();
                st.held.push_back(line);
            }
            flush(&mut st);
            refused
        };
        if let Some(line) = refused {
            self.refuse(&line, "the recipient's marspot is restarting and has no room for more messages; nothing was delivered");
        }
    }

    /// The shell's image that took this inbox listens at `upstream`.
    pub fn attach(&self, upstream: PathBuf) {
        let mut st = self.state.lock().unwrap();
        st.upstream = Some(upstream);
        flush(&mut st);
    }

    pub fn upstream(&self) -> Option<PathBuf> {
        self.state.lock().unwrap().upstream.clone()
    }

    pub fn held(&self) -> usize {
        self.state.lock().unwrap().held.len()
    }

    /// Stop taking frames; what still waits is refused to its senders.
    pub fn close(&self, why: &str) {
        self.closing.store(true, Ordering::SeqCst);
        let _ = marspot_term::uds_path::connect(&self.inlet);
        let _ = std::fs::remove_file(&self.inlet);
        let held = std::mem::take(&mut self.state.lock().unwrap().held);
        for line in held {
            self.refuse(&line, why);
        }
    }

    fn refuse(&self, line: &str, why: &str) {
        if let Some((to, receipt)) = crate::relay::refusal(line.trim_end(), &self.address, why) {
            let _ = crate::relay::send_via(&self.send.to_string_lossy(), &to, &receipt);
        }
    }
}

/// Pass on what waits, oldest first, until the shell does not take one.
fn flush(st: &mut State) {
    let Some(up) = st.upstream.clone() else { return };
    while let Some(line) = st.held.front() {
        let sent = marspot_term::uds_path::connect(&up).and_then(|mut s| {
            s.set_write_timeout(Some(IO_TIMEOUT))?;
            s.write_all(line.as_bytes())
        });
        if sent.is_err() {
            return;
        }
        st.bytes -= line.len();
        st.held.pop_front();
    }
}
