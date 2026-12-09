//! Hosting agent sessions inside another process, without the marspot
//! app.
//!
//! Each hosted session is a `marspot-session` process this library
//! starts and attaches to, under the host's own state root: when the
//! host exits or is killed the session goes on, and the next `open`
//! attaches to it again; when the machine restarted, `open` starts the
//! process again under the same number and resumes the agent's
//! conversation.  The host learns what happened from a bounded event
//! queue it reads when it likes; the library never calls into it.
//!
//! Its whole link closure is in-tree: a host may itself refuse
//! third-party code, so this crate brings none.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread::JoinHandle;

mod accept;
mod accounts;
mod claude;
mod control;
mod divert;
mod error;
mod events;
mod helper_dirs;
mod helper_queue;
mod helper_runs;
mod helper_types;
mod helpers;
mod host_inbox;
mod inner;
mod jobs;
mod kq;
mod launch_args;
mod launch_hooks;
mod l3;
mod limits;
mod meta;
mod names;
mod open;
mod peer;
mod root;
mod said;
mod sessions;
mod slow;
mod swap;
mod types;
mod watch;

pub use error::{CapSource, Error, LimitKind, Refusal};
/// An account as the shared readings and leases have it.
pub use marspot_accounts::{AccountReading, WindowReading};
/// The agent an [`AccountReading`] is of.
pub use marspot_accounts::Agent as AccountAgent;
pub use events::Events;
pub use host_inbox::{InboxId, InboxMessage};
pub use helper_types::{EndWhy, HelperFilter, HelperId, HelperInfo, HelperSpec, HelperState, Parent};
pub use limits::Limits;
pub use types::{
    AccountChoice, Agent, Class, Control, Event, HostName, Inbound, Prompt, PromptId, PromptKind, Reason, Restore, SessionBinary,
    SessionId, SessionInfo, SessionName, SessionSpec, State, Target, Ticket, When,
};

use inner::Inner;

// named so the closure the dependency gate checks stays the one the
// library is built from
use marspot_json as _;
use marspot_linkify as _;
use marspot_sort as _;

pub struct Config {
    /// chosen by the host; its peerbus name
    pub host: HostName,
    /// this host's own root, never the app's
    pub state_root: PathBuf,
    /// `None`: the shared default
    pub accounts_root: Option<PathBuf>,
    pub session_binary: SessionBinary,
    pub limits: Limits,
}

/// An open state root.  `Send + Sync`: every method may be called from
/// any thread.  Dropping it is `close`.
pub struct Embed {
    inner: Arc<Inner>,
    threads: Vec<JoinHandle<()>>,
    peer: peer::Peer,
    _lock: std::fs::File,
}

impl Embed {
    /// Take the state root (`Error::Busy` when another process holds
    /// it), attach to every session whose process still runs, and start
    /// again, one after another, every resident one whose process is
    /// gone.  Does file I/O and may wait a few seconds per session that
    /// is attached.
    pub fn open(cfg: Config) -> Result<Embed, Error> {
        open::open(cfg)
    }

    pub fn events(&self) -> &Events {
        &self.inner.events
    }

    /// Each account of `agent` as the shared readings have it, with the
    /// holders of the leases on it.  Reads files; `Error::Version` when
    /// one is of a newer format than this library reads.
    pub fn accounts(&self, agent: Agent) -> Result<Vec<AccountReading>, Error> {
        self.inner.accounts.readings(agent)
    }

    /// Let go of the sessions without ending them: they keep running and
    /// the next `open` attaches to them.
    pub fn close(mut self) -> Result<(), Error> {
        self.shut();
        Ok(())
    }

    fn shut(&mut self) {
        self.inner.stop.store(true, Ordering::Release);
        self.inner.kq.wake();
        peer::unregister(&self.peer);
        names::withdraw(&self.inner);
        control::unbind(&self.inner);
        divert::close_all(&self.inner);
        self.inner.jobs.close();
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
        self.inner.table().sessions.clear();
    }

    pub(crate) fn assemble(inner: Inner, lock: std::fs::File) -> Result<Embed, Error> {
        let (peer, listener) = peer::register(&inner)?;
        let controls = control::bind(&inner)?;
        let inner = Arc::new(inner);
        let w = Arc::clone(&inner);
        let s = Arc::clone(&inner);
        let i = Arc::clone(&inner);
        let c = Arc::clone(&inner);
        let threads = vec![
            std::thread::Builder::new().name("embed-control".into()).spawn(move || control::serve(c, controls)).expect("start embed-control"),
            std::thread::Builder::new().name("embed-inbox".into()).spawn(move || peer::serve(i, listener)).expect("start embed-inbox"),
            std::thread::Builder::new().name("embed-watch".into()).spawn(move || watch::run(w)).expect("start embed-watch"),
            std::thread::Builder::new().name("embed-slow".into()).spawn(move || slow::run(s)).expect("start embed-slow"),
        ];
        // a first look, which also writes the names of the sessions
        // attached to
        inner.kq.wake();
        Ok(Embed { inner, threads, peer, _lock: lock })
    }
}

impl Drop for Embed {
    fn drop(&mut self) {
        if !self.threads.is_empty() {
            self.shut();
        }
    }
}
