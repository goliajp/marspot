//! What the host's threads share: the sessions as they run now, and the
//! queue, kqueue and accounts they report through.

use std::collections::BTreeMap;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::Child;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::mpsc::SyncSender;
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

use crate::accounts::Accounts;
use crate::events::Events;
use crate::kq::Kq;
use crate::meta::Meta;
use crate::root::Root;
use crate::helper_types::{EndWhy, HelperId};
use crate::types::{Event, HostName, Limits, SessionId, State};

/// Work for the slow thread.
pub(crate) enum Job {
    /// start session `id`'s process again and resume its agent
    Restore(u64),
    /// end helper `id`, reporting why
    EndHelper(u64, EndWhy),
}

/// One session the host runs now.
pub(crate) struct Live {
    pub meta: Meta,
    /// its L3; 0 while it is being started again
    pub pid: i32,
    /// set when this process started the L3, so its exit is collected
    pub child: Option<Child>,
    pub control: Option<UnixStream>,
    pub state: State,
    pub tag: Option<String>,
    /// the build the L3's entry names
    pub build: String,
    /// directory and transcript watches; closing one ends it
    pub watches: Vec<OwnedFd>,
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
}

impl Live {
    pub(crate) fn new(meta: Meta, pid: i32, child: Option<Child>, control: UnixStream, build: String) -> Live {
        Live {
            meta,
            pid,
            child,
            control: Some(control),
            state: State::Busy,
            tag: None,
            build,
            watches: Vec::new(),
            transcript_watched: false,
            entry_watch: None,
            backlog: 0,
            typed_at: Instant::now(),
            asked_image: None,
            exits: Vec::new(),
            result_len: 0,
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
}

pub(crate) struct Inner {
    pub host: HostName,
    pub root: Root,
    /// the binary a session process is started from
    pub bin: PathBuf,
    pub limits: Limits,
    pub accounts: Box<dyn Accounts>,
    pub events: Events,
    pub kq: Kq,
    pub table: Mutex<Table>,
    pub stop: AtomicBool,
    pub tickets: AtomicU64,
    pub slow: Mutex<Option<SyncSender<Job>>>,
}

impl Inner {
    pub(crate) fn table(&self) -> MutexGuard<'_, Table> {
        self.table.lock().unwrap_or_else(|e| e.into_inner())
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
                state: crate::helpers::helper_state(&live.state),
                tag: h.tag.clone(),
            }),
        }
    }

    pub(crate) fn queue(&self, job: Job) {
        if let Some(tx) = self.slow.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let _ = tx.try_send(job);
        }
    }

    /// The watch socket of the hosted session `id`'s control link,
    /// its exit and the directories its state is read from.
    pub(crate) fn arm(&self, live: &mut Live) {
        let _ = self.kq.watch_exit(live.pid);
        if let Some(c) = &live.control {
            let _ = self.kq.watch_read(c.as_raw_fd());
        }
        let dirs = crate::claude::watched_dirs(&live.meta);
        live.watches = dirs.iter().filter_map(|d| self.kq.watch_path(d).ok()).collect();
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
