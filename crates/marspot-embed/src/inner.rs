//! What the host's threads share: the sessions as they run now, and the
//! queue, kqueue and accounts they report through.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use marspot_term::launch::Child;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

use crate::accounts::Shared;
use crate::events::Events;
use crate::kq::Kq;
use crate::meta::Meta;
use crate::root::Root;
use crate::helper_types::HelperId;
pub(crate) use crate::jobs::Job;
use crate::jobs::Jobs;
use crate::limits::Limits;
use crate::types::{Event, HostName, SessionId, SessionName, State};

/// One session the host runs now.
pub(crate) struct Live {
    pub meta: Meta,
    /// its L3; 0 while it is being started again
    pub pid: i32,
    /// set when this process started the L3, so its exit is collected
    pub child: Option<Child>,
    pub control: Option<UnixStream>,
    pub state: State,
    /// its agent has registered or written a transcript (a helper's:
    /// written a transcript, its task's turn begun): until then the
    /// terminal shows only the shell taking the launch line
    pub agent_up: bool,
    pub tag: Option<String>,
    /// the build the L3's entry names
    pub build: String,
    /// the transcript's watch; closing one ends it
    pub watches: Vec<OwnedFd>,
    /// the project directory and the account's session registry,
    /// watched only until the transcript and the agent's record are
    /// found: both are shared with every other session of the account
    pub dir_watches: Vec<OwnedFd>,
    pub transcript_watched: bool,
    /// the session's entry file, watched by inode: it is replaced by a
    /// rename, and the snapshot saved beside it must not wake the host
    pub entry_watch: Option<(OwnedFd, u64)>,
    /// `say()`s since the agent last waited for input
    pub backlog: u32,
    /// when a line was last typed into its terminal
    pub typed_at: Instant,
    /// the image it was last asked to move to
    pub asked_image: Option<(u64, u64)>,
    /// unplanned exits of its L3, for the restart brake
    pub exits: Vec<Instant>,
    /// a helper's `result.md` length as last seen
    pub result_len: u64,
    /// a helper whose end is queued for the slow thread: its budget
    /// deadline no longer sets the watch thread's timeout
    pub ending: bool,
    /// a helper's `say()`s handed to its agent and not yet taken: until
    /// they are, a turn that ends with the result written does not end
    /// the helper.  Kept in memory only: a helper restored after the
    /// host or its process came back has none pending, and one handed
    /// over just before may then end it before it is taken
    pub said: crate::said::Said,
}

impl Live {
    pub(crate) fn new(meta: Meta, pid: i32, child: Option<Child>, control: UnixStream, build: String) -> Live {
        Live {
            meta,
            pid,
            child,
            control: Some(control),
            state: State::Busy,
            agent_up: false,
            tag: None,
            build,
            watches: Vec::new(),
            dir_watches: Vec::new(),
            transcript_watched: false,
            entry_watch: None,
            backlog: 0,
            typed_at: Instant::now(),
            asked_image: None,
            exits: Vec::new(),
            result_len: 0,
            ending: false,
            said: Default::default(),
        }
    }
}

#[derive(Default)]
pub(crate) struct Table {
    pub sessions: BTreeMap<u64, Live>,
    pub prompts: u64,
    /// the session binary as last seen: (device, inode)
    pub image: Option<(u64, u64)>,
    pub image_watch: Option<OwnedFd>,
    pub exe_watch: Option<OwnedFd>,
    /// sessions whose restore is queued or under way; `end` takes a
    /// session out, and a restore that finds it gone undoes itself
    pub restoring: BTreeSet<u64>,
    /// names whose session is being started, `true` for a helper: they
    /// hold their place while the table is not locked
    pub starting: Vec<(SessionName, bool)>,
    /// helpers waiting for a place, oldest first
    pub queued: VecDeque<crate::helper_queue::Queued>,
    /// the peerbus names as last written
    pub names: Option<Vec<marspot_peer::panes::Pane>>,
    /// places held by helper starts writing their files: to run now,
    /// and to wait in the queue
    pub reserved_running: u32,
    pub reserved_queued: u32,
}

impl Table {
    /// The places taken towards `Limits::sessions`: sessions and helpers
    /// running, being started, being restored or queued.
    pub(crate) fn held(&self) -> u32 {
        let restoring = self.restoring.iter().filter(|id| !self.sessions.contains_key(id)).count();
        (self.sessions.len() + self.starting.len() + self.queued.len() + restoring) as u32
            + self.reserved_running
            + self.reserved_queued
    }

    /// Helpers running or being started.
    pub(crate) fn helpers_running(&self) -> u32 {
        let running = self.sessions.values().filter(|l| l.meta.helper.is_some()).count();
        (running + self.starting.iter().filter(|(_, h)| *h).count()) as u32 + self.reserved_running
    }

    /// Helpers queued or about to be.
    pub(crate) fn queued_held(&self) -> u32 {
        self.queued.len() as u32 + self.reserved_queued
    }

    pub(crate) fn reserve(&mut self, wait: bool) {
        if wait {
            self.reserved_queued += 1;
        } else {
            self.reserved_running += 1;
        }
    }

    pub(crate) fn unreserve(&mut self, wait: bool) {
        if wait {
            self.reserved_queued -= 1;
        } else {
            self.reserved_running -= 1;
        }
    }
}

pub(crate) struct Inner {
    pub host: HostName,
    pub root: Root,
    /// the binary a session process is started from
    pub bin: PathBuf,
    pub limits: Limits,
    pub accounts: Shared,
    pub events: Events,
    pub kq: Kq,
    pub table: Mutex<Table>,
    pub stop: AtomicBool,
    pub tickets: AtomicU64,
    pub jobs: Jobs,
    /// times the watch thread came out of its wait
    pub wakeups: AtomicU64,
    /// the sockets of sessions whose inbound goes through the host
    pub diverts: Mutex<Vec<(u64, std::os::unix::net::UnixListener)>>,
    /// tells `embed-inbox` the diverted sockets changed
    pub inbox_wake: crate::accept::Wake,
    pub inbox: Mutex<crate::host_inbox::Store>,
}

impl Inner {
    pub(crate) fn table(&self) -> MutexGuard<'_, Table> {
        self.table.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn inbox(&self) -> MutexGuard<'_, crate::host_inbox::Store> {
        self.inbox.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn emit(&self, ev: Event) {
        self.events.push(ev);
    }

    /// The session's state as it stands, as a helper's when it is one.
    pub(crate) fn state_event(&self, s: SessionId, live: &Live) {
        match &live.meta.helper {
            None => self.emit(Event::SessionState { s, state: live.state.clone(), tag: live.tag.clone() }),
            Some(h) => self.emit(Event::HelperState {
                h: HelperId(s.0),
                state: crate::helpers::helper_state(live),
                tag: h.tag.clone(),
            }),
        }
    }

    /// Give back session `s`'s account.  A lease that could not be
    /// removed stops counting once its holder process is gone, so the
    /// end goes on, the failure logged.  Only the leases held by this
    /// process or by `l3`, the session's process (0: none), are given
    /// back: another host of the same name numbers its sessions alike.
    pub(crate) fn release(&self, s: SessionId, l3: i32) {
        if let Err(e) = self.accounts.release(s, l3) {
            let _ = crate::root::log_fact(&self.root, &format!("lease-not-released\t{}\t{e}", s.0));
        }
    }

    pub(crate) fn queue(&self, job: Job) {
        self.jobs.push(job);
    }

    /// Watch a newly started session and the sources of its state.
    pub(crate) fn arm(&self, live: &mut Live) {
        let _ = self.kq.watch_exit(live.pid);
        self.watch_session_io(live);
    }

    /// Watch a session's control link and the files its state is read from.
    pub(crate) fn watch_session_io(&self, live: &mut Live) {
        if let Some(c) = &live.control {
            let _ = self.kq.watch_read(c.as_raw_fd());
        }
        let dirs = crate::claude::watched_dirs(&live.meta);
        live.dir_watches = dirs.iter().filter_map(|d| self.kq.watch_path(d).ok()).collect();
        live.watches.clear();
        self.watch_entry(live);
        // a transcript already there is written to without its directory
        // changing, so it is watched itself from the start
        live.transcript_watched = match self.kq.watch_path(&crate::claude::transcript(&live.meta)) {
            Ok(w) => {
                live.watches.push(w);
                true
            }
            Err(_) => false,
        };
    }
}

impl Inner {
    /// Watch the session's entry file again when the one watched was
    /// replaced (or not yet watched).
    pub(crate) fn watch_entry(&self, live: &mut Live) {
        let path = self.root.entry(live.meta.id.0);
        let Ok(ino) = std::fs::metadata(&path).map(|m| std::os::unix::fs::MetadataExt::ino(&m)) else { return };
        if live.entry_watch.as_ref().is_some_and(|(_, w)| *w == ino) {
            return;
        }
        live.entry_watch = self.kq.watch_path(&path).ok().map(|fd| (fd, ino));
    }
}

/// Whether two states are the same for the host: an approval still
/// waited on keeps the number it was first given.
pub(crate) fn same(a: &State, b: &State) -> bool {
    match (a, b) {
        (State::AwaitingApproval(_), State::AwaitingApproval(_)) => true,
        _ => a == b,
    }
}

#[cfg(test)]
impl Inner {
    /// A host's shared state over a root at `dir`, with no thread.
    pub(crate) fn for_test(dir: &std::path::Path) -> Inner {
        Inner {
            host: crate::types::HostName::new("w").unwrap(),
            root: Root::new(dir.to_path_buf()).unwrap(),
            bin: "/nonexistent".into(),
            limits: Default::default(),
            accounts: Shared::open(Some(dir.join("accounts")), &crate::types::HostName::new("w").unwrap()).unwrap(),
            events: Events::new().unwrap(),
            kq: Kq::new().unwrap(),
            table: Default::default(),
            stop: Default::default(),
            tickets: Default::default(),
            jobs: Default::default(),
            wakeups: Default::default(),
            diverts: Default::default(),
            inbox_wake: crate::accept::Wake::new().unwrap(),
            inbox: Mutex::new(crate::host_inbox::Store::open(&Root::new(dir.to_path_buf()).unwrap(), 1024, 4 << 20).unwrap()),
        }
    }
}
