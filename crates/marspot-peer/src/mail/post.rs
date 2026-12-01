//! Pane addresses: the message process listens on each pane's address
//! (`panes::address_for`) while the pane is open, and hands what
//! arrives to the session the pane runs at that moment, looked up in
//! the pane name table right then (`pane_box`).  A session that
//! restarts, or a shell that replaces its image, leaves the address
//! where it was.
//!
//! A message from a session in a pane is re-addressed to come from that
//! pane (`rewrite`), so its answer comes back to the pane too.  A
//! message for a pane that has no session right now waits, up to
//! `pane_box::MAX_HELD` messages and bytes per pane, the process's
//! `Budget`, and [`HOLD_FOR`]; then it is refused to its sender.  The
//! wait ends on the message process's clock (`daemon::Clock`), not on
//! the next arrival.  The shell says which panes are open (`panes`);
//! that, and the owner whose table to read, is kept in
//! `<dir>/panes.state`, so a message process that takes over listens at
//! once.

use std::collections::HashMap;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crate::json::{self, Value, obj};
use crate::panes::{self, Pane};

use super::budget::{Budget, test_ms};
use super::daemon::Clock;
use super::event::Ms;
use super::pane_box::{PaneBox, WAITED, Wake};

/// How long one waits.
pub const HOLD_FOR: Ms = 30 * 60 * 1000;
/// Panes listened for at once.
pub const MAX_PANES: usize = 256;

pub struct Post {
    state_file: PathBuf,
    inner: Mutex<Inner>,
    budget: Arc<Budget>,
    hold_for: Ms,
    wake: Wake,
}

#[derive(Default)]
struct Inner {
    owner: Option<String>,
    open: Vec<u16>,
    boxes: HashMap<u16, Arc<PaneBox>>,
}

impl Post {
    /// Listening for the panes `dir/panes.state` names, if any.  `wake`
    /// tells the clock that a message started waiting.
    pub fn load(dir: &std::path::Path, budget: Arc<Budget>, wake: Wake) -> Arc<Post> {
        let hold_for = test_ms("MARSPOT_TEST_MAIL_POST_HOLD_MS", std::time::Duration::from_millis(HOLD_FOR as u64)).as_millis() as Ms;
        let post = Arc::new(Post { state_file: dir.join("panes.state"), inner: Mutex::new(Inner::default()), budget, hold_for, wake });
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
        let mut closed: Vec<Arc<PaneBox>> = Vec::new();
        if inner.owner.as_deref() != Some(owner) {
            closed.extend(inner.boxes.drain().map(|(_, b)| b));
        }
        inner.owner = Some(owner.to_string());
        let gone: Vec<u16> = inner.boxes.keys().filter(|c| !open.contains(c)).copied().collect();
        closed.extend(gone.iter().filter_map(|c| inner.boxes.remove(c)));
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
        closed.iter().for_each(|b| b.close("the pane has closed"));
        boxes.iter().for_each(|b| b.flush());
    }

    fn listen(&self, addr: &str) -> io::Result<Arc<PaneBox>> {
        let _ = std::fs::remove_file(addr);
        let listener = marspot_term::uds_path::bind(addr)?;
        std::fs::set_permissions(addr, std::fs::Permissions::from_mode(0o600))?;
        let b = Arc::new(PaneBox::new(addr.to_string(), self.budget.clone(), self.hold_for, self.wake.clone()));
        let me = b.clone();
        std::thread::Builder::new().name("mail-pane".into()).spawn(move || me.accept(listener))?;
        Ok(b)
    }

    fn boxes(&self) -> Vec<Arc<PaneBox>> {
        self.inner.lock().unwrap().boxes.values().cloned().collect()
    }

    /// Stop listening on every address.
    pub fn close_all(&self) {
        let all: Vec<Arc<PaneBox>> = self.inner.lock().unwrap().boxes.drain().map(|(_, b)| b).collect();
        all.iter().for_each(|b| b.close("the recipient's marspot has stopped"));
    }

    pub fn status(&self) -> Value {
        let inner = self.inner.lock().unwrap();
        let mut codes: Vec<&u16> = inner.boxes.keys().collect();
        codes.sort();
        let rows = codes.into_iter().map(|c| obj([("code", i64::from(*c).into()), ("held", (inner.boxes[c].held() as i64).into())]));
        Value::Arr(rows.collect())
    }
}

impl Clock for Post {
    fn next_due(&self) -> Option<Ms> {
        self.boxes().iter().filter_map(|b| b.next_due()).min()
    }

    /// Take out what waited too long; the refusals go out on a thread
    /// of their own, so the record's writer never waits on a socket.
    fn tick(&self, now: Ms) {
        let due: Vec<(Arc<PaneBox>, Vec<String>)> = self.boxes().into_iter().map(|b| {
            let lines = b.expire_due(now);
            (b, lines)
        }).filter(|(_, l)| !l.is_empty()).collect();
        if due.is_empty() {
            return;
        }
        let refuse = move || due.iter().for_each(|(b, lines)| lines.iter().for_each(|l| b.refuse(l, WAITED)));
        if let Err(e) = std::thread::Builder::new().name("mail-refuse".into()).spawn(refuse) {
            eprintln!("marspot-peer mail: cannot refuse what waited: {e}");
        }
    }
}

/// Every live pane, as senders see them.
pub(super) fn live_panes() -> Vec<Pane> {
    panes::live(&crate::peers::live_entries())
}

/// `line` re-addressed to come from the pane its sender at `from` is in,
/// when that pane has an address.
pub(super) fn from_pane(line: &str, from: &str, live: &[Pane]) -> Option<String> {
    let path = from.strip_prefix("uds:")?;
    let p = live.iter().find(|p| p.has_inbox() && p.socket == path)?;
    let addr = p.address.as_deref().filter(|a| std::path::Path::new(a).exists())?;
    super::rewrite::from_pane(line, &format!("uds:{addr}"), &p.target().full_name())
}
