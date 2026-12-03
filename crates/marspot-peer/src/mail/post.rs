//! Pane addresses: the message process listens on each pane's address
//! (`panes::address_for`) while the pane is open, and puts what arrives
//! into the record (`pane_box`), which hands it to the session the pane
//! runs when it can.  A session that restarts, or a shell that replaces
//! its image, leaves the address where it was.
//!
//! A message from a session in a pane is re-addressed to come from that
//! pane (`rewrite`), so its answer comes back to the pane too.  The
//! shell says which panes are open (`panes`); that, and the owner whose
//! table to read, is kept in `<dir>/panes.state`, so a message process
//! that takes over listens at once.
//!
//! What the record is told from here: a pane's session changed, a pane
//! closed, and that the table changed so a waiting hand-over may get
//! through now.  A pane counts as closed only once it has been missing
//! for [`CLOSE_GRACE`]: a shell that has just started tells an empty
//! list before it has seen its panes.

use std::collections::HashMap;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crate::json::{self, Value, obj};
use crate::panes::{self, Pane};

use super::daemon::{Clock, now_ms};
use super::event::Ms;
use super::pane_box::{PaneBox, Submitter};
use super::step::Input;

/// Panes listened for at once.
pub const MAX_PANES: usize = 256;
/// How long a pane is missing before its messages fail.
pub const CLOSE_GRACE: Ms = 2 * 60 * 1000;

/// Tells the record what was seen.
pub type Inform = Arc<dyn Fn(Input) + Send + Sync>;

pub struct Post {
    state_file: PathBuf,
    inner: Mutex<Inner>,
    submit: Submitter,
    inform: Inform,
    grace: Ms,
}

#[derive(Default)]
struct Inner {
    owner: Option<String>,
    open: Vec<u16>,
    boxes: HashMap<u16, Arc<PaneBox>>,
    /// The session socket each pane last ran.
    sockets: HashMap<u16, String>,
    /// Panes gone missing: their address and since when.
    missing: HashMap<u16, (String, Ms)>,
}

impl Post {
    /// Listening for the panes `dir/panes.state` names, if any.
    pub fn load(dir: &std::path::Path, submit: Submitter, inform: Inform) -> Arc<Post> {
        let grace = std::env::var("MARSPOT_TEST_MAIL_CLOSE_GRACE_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(CLOSE_GRACE);
        let post = Arc::new(Post { state_file: dir.join("panes.state"), inner: Mutex::new(Inner::default()), submit, inform, grace });
        let saved = std::fs::read_to_string(&post.state_file).ok().and_then(|t| json::parse(&t).ok());
        if let Some(v) = saved
            && let Some(owner) = v.str_at("owner")
        {
            let open = v.get("open").map_or(&[][..], Value::arr).iter().filter_map(|c| c.i64().and_then(|c| u16::try_from(c).ok())).collect();
            post.panes(owner, open, v.get("silent_hooks").and_then(Value::bool) == Some(true));
        }
        post
    }

    /// The shell `owner` has these panes open: listen for each that has
    /// an address in its table, stop for each that closed, and tell the
    /// record what changed.  `silent`: the hooks of the agents that have
    /// them report no turns; codex's are told by the shell.
    pub fn panes(self: &Arc<Self>, owner: &str, open: Vec<u16>, silent: bool) {
        let codes = Value::Arr(open.iter().map(|c| i64::from(*c).into()).collect());
        let state = obj([("owner", owner.into()), ("open", codes), ("silent_hooks", silent.into())]);
        let _ = std::fs::write(&self.state_file, state.to_json());
        let table = panes::table_of(owner).map(|t| t.panes).unwrap_or_default();
        let now = now_ms();
        let mut told = Vec::new();
        let mut inner = self.inner.lock().unwrap();
        let mut closed: Vec<(u16, Arc<PaneBox>)> = Vec::new();
        if inner.owner.as_deref() != Some(owner) {
            closed.extend(inner.boxes.drain());
            inner.sockets.clear();
        }
        inner.owner = Some(owner.to_string());
        let gone: Vec<u16> = inner.boxes.keys().filter(|c| !open.contains(c)).copied().collect();
        closed.extend(gone.iter().filter_map(|c| inner.boxes.remove(c).map(|b| (*c, b))));
        for (code, b) in &closed {
            inner.missing.entry(*code).or_insert((format!("uds:{}", b.path), now));
        }
        let names = table.iter().filter_map(|p| Some((format!("uds:{}", p.address.as_deref()?), p.target().full_name()))).collect();
        told.push(Input::Names(names));
        let hooked = table.iter().filter(|p| silent && matches!(p.agent.as_deref(), Some("claude" | "gemini" | "kimi")));
        told.push(Input::Silent(hooked.filter_map(|p| Some(format!("uds:{}", p.address.as_deref()?))).collect()));
        for p in &table {
            let (Some(code), Some(addr)) = (p.code, p.address.as_deref()) else { continue };
            if !open.contains(&code) || !panes::is_address(addr) {
                continue;
            }
            inner.missing.remove(&code);
            if p.has_inbox() {
                let before = inner.sockets.insert(code, p.socket.clone());
                if before.is_some_and(|s| s != p.socket) {
                    told.push(Input::SessionChanged { pane: format!("uds:{addr}"), session: p.socket.clone() });
                }
            }
            if inner.boxes.contains_key(&code) || inner.boxes.len() >= MAX_PANES {
                continue;
            }
            match self.listen(addr) {
                Ok(b) => drop(inner.boxes.insert(code, b)),
                Err(e) => eprintln!("marspot-mail: cannot listen on {addr}: {e}"),
            }
        }
        inner.open = open;
        drop(inner);
        closed.iter().for_each(|(_, b)| b.close());
        told.push(Input::Kick);
        told.into_iter().for_each(|i| (self.inform)(i));
    }

    fn listen(&self, addr: &str) -> io::Result<Arc<PaneBox>> {
        let _ = std::fs::remove_file(addr);
        let listener = marspot_term::uds_path::bind(addr)?;
        std::fs::set_permissions(addr, std::fs::Permissions::from_mode(0o600))?;
        let b = Arc::new(PaneBox::new(addr.to_string(), self.submit.clone()));
        let me = b.clone();
        std::thread::Builder::new().name("mail-pane".into()).spawn(move || me.accept(listener))?;
        Ok(b)
    }

    /// Stop listening on every address.
    pub fn close_all(&self) {
        let all: Vec<Arc<PaneBox>> = self.inner.lock().unwrap().boxes.drain().map(|(_, b)| b).collect();
        all.iter().for_each(|b| b.close());
    }

    pub fn status(&self) -> Value {
        let inner = self.inner.lock().unwrap();
        let mut codes: Vec<&u16> = inner.boxes.keys().collect();
        codes.sort();
        Value::Arr(codes.into_iter().map(|c| obj([("code", i64::from(*c).into())])).collect())
    }
}

impl Clock for Post {
    fn next_due(&self) -> Option<Ms> {
        self.inner.lock().unwrap().missing.values().map(|(_, at)| at + self.grace).min()
    }

    fn tick(&self, now: Ms) -> Vec<Input> {
        let mut inner = self.inner.lock().unwrap();
        let codes: Vec<u16> = inner.missing.iter().filter(|(_, (_, at))| at + self.grace <= now).map(|(c, _)| *c).collect();
        codes.iter().filter_map(|c| inner.missing.remove(c)).map(|(pane, _)| Input::PaneClosed { pane }).collect()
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
