//! Pane addresses: the message process listens on each pane's address
//! (`panes::address_for`) while the pane is open, and hands what
//! arrives to the session the pane runs at that moment, looked up in
//! the pane name table right then.  A session that restarts, or a
//! shell that replaces its image, leaves the address where it was.
//!
//! A message from a session in a pane is re-addressed to come from that
//! pane (`rewrite`), so its answer comes back to the pane too.  A
//! message for a pane that has no session right now waits, up to
//! [`MAX_HELD`] per pane and [`HOLD_FOR`]; then it is refused to its
//! sender.  The shell says which panes are open (`panes`); that, and
//! the owner whose table to read, is kept in `<dir>/panes.state`, so a
//! message process that takes over listens at once.

use std::collections::{HashMap, VecDeque};
use std::io::{self, BufRead, BufReader, Read};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::frame::{self, Inbound};
use crate::json::{self, Value, obj};
use crate::panes::{self, Pane};

use super::daemon::now_ms;
use super::event::Ms;

/// Messages that wait for a pane's next session.
pub const MAX_HELD: usize = 64;
/// How long one waits.
pub const HOLD_FOR: Ms = 30 * 60 * 1000;
/// Panes listened for at once.
pub const MAX_PANES: usize = 256;
const MAX_CONNS: usize = 8;
const IO_TIMEOUT: Duration = Duration::from_secs(30);

pub struct Post {
    state_file: PathBuf,
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    owner: Option<String>,
    open: Vec<u16>,
    boxes: HashMap<u16, Arc<PaneBox>>,
}

struct PaneBox {
    path: String,
    closing: AtomicBool,
    held: Mutex<VecDeque<(Ms, String)>>,
}

impl Post {
    /// Listening for the panes `dir/panes.state` names, if any.
    pub fn load(dir: &std::path::Path) -> Arc<Post> {
        let post = Arc::new(Post { state_file: dir.join("panes.state"), inner: Mutex::new(Inner::default()) });
        let saved = std::fs::read_to_string(&post.state_file).ok().and_then(|t| json::parse(&t).ok());
        if let Some(v) = saved
            && let Some(owner) = v.str_at("owner")
        {
            let open = v.get("open").map_or(&[][..], Value::arr).iter().filter_map(|c| c.i64().and_then(|c| u16::try_from(c).ok())).collect();
            post.panes(owner, open);
        }
        post
    }

    /// The shell `owner` has these panes open: listen for each that has
    /// an address in its table, stop for each that closed, and try what
    /// waits again.
    pub fn panes(self: &Arc<Self>, owner: &str, open: Vec<u16>) {
        let state = obj([("owner", owner.into()), ("open", Value::Arr(open.iter().map(|c| i64::from(*c).into()).collect()))]);
        let _ = std::fs::write(&self.state_file, state.to_json());
        let table = panes::table_of(owner).map(|t| t.panes).unwrap_or_default();
        let mut inner = self.inner.lock().unwrap();
        if inner.owner.as_deref() != Some(owner) {
            close_boxes(inner.boxes.drain().map(|(_, b)| b).collect(), "the pane has closed");
        }
        inner.owner = Some(owner.to_string());
        let closed: Vec<u16> = inner.boxes.keys().filter(|c| !open.contains(c)).copied().collect();
        close_boxes(closed.iter().filter_map(|c| inner.boxes.remove(c)).collect(), "the pane has closed");
        for p in &table {
            let (Some(code), Some(addr)) = (p.code, p.address.as_deref()) else { continue };
            if !open.contains(&code) || inner.boxes.contains_key(&code) || inner.boxes.len() >= MAX_PANES || !panes::is_address(addr) {
                continue;
            }
            match self.listen(addr) {
                Ok(b) => drop(inner.boxes.insert(code, b)),
                Err(e) => eprintln!("marspot-peer mail: cannot listen on {addr}: {e}"),
            }
        }
        inner.open = open;
        let boxes: Vec<Arc<PaneBox>> = inner.boxes.values().cloned().collect();
        drop(inner);
        let live = live_panes();
        for b in boxes {
            b.retry(&live);
        }
    }

    fn listen(self: &Arc<Self>, addr: &str) -> io::Result<Arc<PaneBox>> {
        let _ = std::fs::remove_file(addr);
        let listener = marspot_term::uds_path::bind(addr)?;
        std::fs::set_permissions(addr, std::fs::Permissions::from_mode(0o600))?;
        let b = Arc::new(PaneBox { path: addr.to_string(), closing: AtomicBool::new(false), held: Mutex::new(VecDeque::new()) });
        let me = b.clone();
        std::thread::Builder::new().name("mail-pane".into()).spawn(move || me.accept(listener))?;
        Ok(b)
    }

    /// Stop listening on every address.
    pub fn close_all(&self) {
        close_boxes(self.inner.lock().unwrap().boxes.drain().map(|(_, b)| b).collect(), "the recipient's marspot has stopped");
    }

    pub fn status(&self) -> Value {
        let inner = self.inner.lock().unwrap();
        let mut codes: Vec<&u16> = inner.boxes.keys().collect();
        codes.sort();
        let rows = codes.into_iter().map(|c| obj([("code", i64::from(*c).into()), ("held", (inner.boxes[c].held.lock().unwrap().len() as i64).into())]));
        Value::Arr(rows.collect())
    }
}

fn close_boxes(boxes: Vec<Arc<PaneBox>>, why: &str) {
    for b in boxes {
        b.closing.store(true, Ordering::SeqCst);
        let _ = marspot_term::uds_path::connect(&b.path);
        let _ = std::fs::remove_file(&b.path);
        let held = std::mem::take(&mut *b.held.lock().unwrap());
        for (_, line) in held {
            b.refuse(&line, why);
        }
    }
}

/// Every live pane, as senders see them.
fn live_panes() -> Vec<Pane> {
    panes::live(&crate::peers::live_entries())
}

impl PaneBox {
    fn accept(self: Arc<Self>, listener: UnixListener) {
        let active = Arc::new(AtomicUsize::new(0));
        for conn in listener.incoming() {
            if self.closing.load(Ordering::SeqCst) {
                return;
            }
            let Ok(conn) = conn else { continue };
            if active.load(Ordering::SeqCst) >= MAX_CONNS {
                continue;
            }
            active.fetch_add(1, Ordering::SeqCst);
            let (me, active) = (self.clone(), active.clone());
            let spawned = std::thread::Builder::new().name("mail-pane-conn".into()).spawn(move || {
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
            if line.ends_with('\n') && !self.closing.load(Ordering::SeqCst) {
                self.arrive(line.trim_end());
            }
            line.clear();
        }
    }

    /// One frame for this pane.  A message waits when no session takes
    /// it; any other frame is for the session there now, or nobody.
    fn arrive(&self, line: &str) {
        let live = live_panes();
        match frame::parse_line(line) {
            Ok(Inbound::User(f)) => {
                let line = f.from.as_deref().and_then(|from| from_pane(line, from, &live)).unwrap_or_else(|| format!("{line}\n"));
                let mut held = self.held.lock().unwrap();
                held.push_back((now_ms(), line));
                self.flush(&mut held, &live);
            }
            Ok(Inbound::Control { .. }) => {
                if let Err(e) = self.hand(line, &live) {
                    eprintln!("marspot-peer mail: a control frame for {} went nowhere: {e}", self.path);
                }
            }
            Ok(_) => {}
            Err(e) => eprintln!("marspot-peer mail: a bad frame for {}: {e}", self.path),
        }
    }

    fn retry(&self, live: &[Pane]) {
        let mut held = self.held.lock().unwrap();
        self.flush(&mut held, live);
    }

    /// Hand over what waits, oldest first; refuse what waited too long
    /// and what has no room.
    fn flush(&self, held: &mut VecDeque<(Ms, String)>, live: &[Pane]) {
        while let Some((_, line)) = held.front() {
            if self.hand(line, live).is_err() {
                break;
            }
            held.pop_front();
        }
        let now = now_ms();
        while held.front().is_some_and(|(at, _)| now - at > HOLD_FOR) || held.len() > MAX_HELD {
            let (_, line) = held.pop_front().expect("checked above");
            self.refuse(&line, "the pane had no session to take it for too long; nothing was delivered");
        }
    }

    fn hand(&self, line: &str, live: &[Pane]) -> Result<(), String> {
        let p = live.iter().find(|p| p.address.as_deref() == Some(self.path.as_str()) && p.has_inbox()).ok_or("the pane runs no session now")?;
        crate::inbox::write(&p.socket, line)
    }

    fn refuse(&self, line: &str, why: &str) {
        if let Some((to, receipt)) = crate::relay::refusal(line.trim_end(), &format!("uds:{}", self.path), why) {
            let _ = crate::inbox::write(&to, &receipt);
        }
    }
}

/// `line` re-addressed to come from the pane its sender at `from` is in,
/// when that pane has an address.
fn from_pane(line: &str, from: &str, live: &[Pane]) -> Option<String> {
    let path = from.strip_prefix("uds:")?;
    let p = live.iter().find(|p| p.has_inbox() && p.socket == path)?;
    let addr = p.address.as_deref().filter(|a| std::path::Path::new(a).exists())?;
    super::rewrite::from_pane(line, &format!("uds:{addr}"), &p.target().full_name())
}
