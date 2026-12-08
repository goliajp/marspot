// CARVE-OUT: pre-existing file: the L1 process and session observer and its published view; shrink on every touch
//! One view of the processes and sessions L1 watches.
//!
//! Every consumer in L1 that asks "which panes exist, what runs in
//! them" used to answer it on its own: each walked the whole process
//! table, rebuilt a parent map per pane, re-read every `entry.toml`
//! and re-read the command line of every process it looked at.  The
//! observer does that once per interval on its own thread and
//! publishes the result as an `Arc<Observation>`; consumers read the
//! latest one, or ask for one no older than they can accept.  It keeps
//! to its interval while somebody reads or the supervisor is awake, and
//! knocks when what it sees in the panes changes (`walk`); otherwise it
//! waits for a reader, so an app at rest walks no process table.
//!
//! An observation is up to [`INTERVAL`] old.  Anything that acts on a
//! process (signals it, types at it) must re-check the `ProcId` at the
//! moment it acts; the observation is for deciding, not for acting.

use marspot_term::id_hash::IdMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use marspot_proc::{self as pidtree, ProcId, ProcRow, ProcTable};
use marspot_term::session_registry::{RegistryCache, SessionEntry, entry_is_live_with};

/// How often a new observation is built when nobody asks for one.
pub const INTERVAL: Duration = Duration::from_secs(2);

/// An observation this young counts as the present, for a consumer
/// that acts on what it sees (an op step, a CLI request).  Short enough
/// that a process started or stopped a moment ago is seen; long enough
/// that the steps of one supervisor poll share a walk.
pub const NOW: Duration = Duration::from_millis(100);

/// Builds between two log lines with the observer's totals: about every
/// ten minutes at the idle cadence.
const STATS_EVERY: u64 = 300;

/// One process under a pane's shell.
#[derive(Clone, Debug)]
pub struct Proc {
    pub row: ProcRow,
    /// argv, read once per process image.  None when it could not be
    /// read (exited, or the kernel refused).
    pub argv: Option<Arc<[String]>>,
}

impl Proc {
    /// The program argv[0] names (`pidtree::program_name`): its
    /// basename up to the first space, and `claude` for a Claude Code
    /// release that started itself again under its versioned path.
    /// This is what identifies an agent: released CLIs rename their
    /// process, so `comm` is not dependable, while argv[0] keeps the
    /// name they were started as.
    pub fn name(&self) -> &str {
        self.argv.as_ref().and_then(|a| a.first()).map_or("", |a| pidtree::program_name(a))
    }

    /// argv joined by spaces, the shape `pidtree::proc_cmdline` returns.
    pub fn cmdline(&self) -> Option<String> {
        self.argv.as_ref().map(|a| a.join(" "))
    }
}

/// One registry entry as of this observation.
#[derive(Clone, Debug)]
pub struct Session {
    pub entry: SessionEntry,
    /// The entry's L3 is running (`entry_is_live_with`).
    pub live: bool,
    /// The pane's shell.  None when the session is not live, when the
    /// entry names no shell (`shell_child_pid <= 1`: a legacy entry, or
    /// one written before the fork; walking pid 0 or 1 would be the
    /// whole host), or when the shell is not in the table.
    pub shell: Option<ProcId>,
    /// Everything under the shell, in discovery order.  Empty without
    /// a shell.
    pub descendants: Vec<Proc>,
    /// The foreground process group of the pane's terminal when a job
    /// holds it rather than the shell; 0 when the shell holds it or it
    /// cannot be told.
    pub front_pgid: i32,
}

impl Session {
    /// The first descendant whose [`Proc::name`] is `name`, wherever it
    /// runs in the pane.
    ///
    /// Only for asking whether a program is absent from the pane.  It
    /// never answers "which program is this pane's": that is
    /// [`Session::agent`].
    pub fn find(&self, name: &str) -> Option<&Proc> {
        self.descendants.iter().find(|p| p.name() == name)
    }

    /// The program in front of the pane: the leader of the terminal's
    /// foreground process group, when that is a job of the pane's shell
    /// and not the shell itself.
    ///
    /// The leader's own row has to name its group as its terminal's
    /// foreground as well, so a group id that now belongs to some other
    /// terminal's process is never taken for it.
    pub fn front(&self) -> Option<&Proc> {
        if self.front_pgid <= 0 {
            return None;
        }
        self.descendants.iter().find(|p| {
            p.row.pid == self.front_pgid && p.row.pgid == p.row.pid && p.row.tty_fg_pgid == p.row.pid
        })
    }

    /// The pane's agent, when the program in front of the pane is one
    /// that `is` recognises.
    ///
    /// The rule every agent plugin binds a pane by: an agent is the
    /// pane's when it is the program the person started at the pane's
    /// prompt and is talking to now, which is the leader of the
    /// terminal's foreground process group.  An agent anywhere else in
    /// the pane is not the pane's and gets no pane-level operation
    /// (badge, profile switch, resume, peer name):
    ///
    /// - one started by the program in front, as a tool or a helper,
    ///   whatever that program is.  On 2026-11-17 a claude ran `codex`
    ///   as a tool, the codex plugin took the pane for its own, and a
    ///   pick on claude's badge menu typed a codex resume line into
    ///   claude;
    /// - one in the background or suspended with `^Z`: the person is
    ///   not talking to it, and the terminal is not its to be typed at.
    ///
    /// An agent that runs as several processes (gemini relaunches
    /// itself as a child of the same name) is bound by its leader; the
    /// rest of it is the plugin's to find under that leader.
    pub fn agent(&self, is: impl Fn(&Proc) -> bool) -> Option<&Proc> {
        self.front().filter(|p| is(p))
    }
}

pub struct Observation {
    /// When the table was taken.
    pub at: Instant,
    pub table: ProcTable,
    /// Every registry entry that parses, in id order, live or not.
    pub sessions: Vec<Session>,
}

impl Observation {
    /// Assemble an observation from parts: what the observer does, and
    /// what a test does with a hand-built table.
    pub fn from_parts(
        at: Instant,
        table: ProcTable,
        entries: Vec<(SessionEntry, bool)>,
        mut argv: impl FnMut(&ProcRow) -> Option<Arc<[String]>>,
    ) -> Observation {
        let sessions = entries
            .into_iter()
            .map(|(entry, live)| {
                let shell = (live && entry.shell_child_pid > 1)
                    .then(|| table.get(entry.shell_child_pid).map(ProcRow::id))
                    .flatten();
                let front_pgid = shell
                    .and_then(|id| table.get(id.pid))
                    .filter(|r| r.tty_fg_pgid > 0 && r.tty_fg_pgid != r.pgid)
                    .map_or(0, |r| r.tty_fg_pgid);
                let descendants = match shell {
                    Some(id) => table
                        .descendants(id.pid)
                        .into_iter()
                        .map(|row| Proc { argv: argv(row), row: row.clone() })
                        .collect(),
                    None => Vec::new(),
                };
                Session { entry, live, shell, descendants, front_pgid }
            })
            .collect();
        Observation { at, table, sessions }
    }

    pub fn session(&self, sid: u64) -> Option<&Session> {
        self.sessions.iter().find(|s| s.entry.id == sid)
    }

    pub fn live(&self) -> impl Iterator<Item = &Session> {
        self.sessions.iter().filter(|s| s.live)
    }

    /// The shell pid the registry names for `sid`, 0 when there is no
    /// such entry.  Callers read 0 as "cannot tell".
    pub fn shell_pid(&self, sid: u64) -> i32 {
        self.session(sid).map_or(0, |s| s.entry.shell_child_pid)
    }

    /// Whether `id` is still the process it was when this table was
    /// taken.
    pub fn has(&self, id: ProcId) -> bool {
        self.table.get(id.pid).is_some_and(|r| r.id() == id)
    }
}

/// What the observer thread keeps between builds.
#[derive(Default)]
struct Builder {
    registry: RegistryCache,
    argv: ArgvCache,
    /// `sid → (L3 identity, entry written_us, live)`: the liveness rule
    /// looks up the executable path, which only needs asking again when
    /// the process or the entry changed.
    live: IdMap<u64, (ProcId, u64, bool)>,
}

impl Builder {
    fn build(&mut self, walks: &AtomicU64) -> Observation {
        let obs = self.walk(walks);
        let walks = walks.load(Ordering::Relaxed);
        if walks.is_multiple_of(STATS_EVERY) {
            marspot::lx_info!(
                "shell.observe.stats",
                "process observation totals",
                walks = walks,
                table_walks = pidtree::table_walks(),
                argv_cached = self.argv.len(),
                sessions = obs.sessions.len()
            );
        }
        obs
    }

    fn walk(&mut self, walks: &AtomicU64) -> Observation {
        let at = Instant::now();
        let table = ProcTable::take();
        walks.fetch_add(1, Ordering::Relaxed);
        let entries: Vec<SessionEntry> = self.registry.list().to_vec();
        let mut seen = Vec::with_capacity(entries.len());
        let entries: Vec<(SessionEntry, bool)> = entries
            .into_iter()
            .map(|e| {
                seen.push(e.id);
                let live = self.is_live(&e, &table);
                (e, live)
            })
            .collect();
        self.live.retain(|sid, _| seen.contains(sid));
        let argv = &mut self.argv;
        let obs = Observation::from_parts(at, table, entries, |row| argv.get(row));
        self.argv.prune(&obs.table);
        obs
    }

    fn is_live(&mut self, e: &SessionEntry, table: &ProcTable) -> bool {
        let (Some(row), Some(written)) = (table.get(e.pid), self.registry.written_us(e.id)) else {
            return false;
        };
        let id = row.id();
        if let Some(&(was, w, live)) = self.live.get(&e.id)
            && was == id
            && w == written
        {
            return live;
        }
        let live = entry_is_live_with(e, written, row.start_us);
        self.live.insert(e.id, (id, written, live));
        live
    }
}

struct State {
    latest: Arc<Observation>,
    /// Someone is waiting for an observation newer than `latest`.
    wanted: bool,
    /// `latest` has been read since it was built.
    read: bool,
    /// Keep to the interval whether or not anybody reads (`keep_walking`).
    awake: bool,
    stop: bool,
    /// The observer thread has ended: no newer observation will come.
    dead: bool,
    /// The last schedule the observer thread chose: the `at` of the
    /// latest, when the next build starts, and the lead it used.
    #[cfg(test)]
    scheduled: Option<(Instant, Instant, Duration)>,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    walks: AtomicU64,
}

impl Shared {
    /// The state, also after a panic poisoned the lock: every field is
    /// written whole, so what a panicking holder left is still sound.
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

pub struct Observer {
    shared: Arc<Shared>,
}

static OBSERVER: OnceLock<Observer> = OnceLock::new();

/// The process-wide observer, started on first use.
pub fn shared() -> &'static Observer {
    OBSERVER.get_or_init(|| Observer::spawn(INTERVAL))
}

/// End the process-wide observer, if it was ever started, and let go
/// of what it holds: the shell that stays after the app was put away
/// observes nothing, and the last table of every process on the host
/// would otherwise stay with it for days.
pub fn put_away() {
    if let Some(o) = OBSERVER.get() {
        o.retire();
    }
}

impl Observer {
    /// Build the first observation on the calling thread, so no
    /// consumer ever sees an empty one, then keep building on a thread
    /// of its own every `interval`.
    pub fn spawn(interval: Duration) -> Observer {
        let mut builder = Builder::default();
        Observer::spawn_with(interval, move |walks| builder.build(walks))
    }

    /// [`spawn`](Self::spawn) with the build step given, so a test can
    /// make it fail.
    fn spawn_with(
        interval: Duration,
        mut build: impl FnMut(&AtomicU64) -> Observation + Send + 'static,
    ) -> Observer {
        let walks = AtomicU64::new(0);
        let first = build(&walks);
        let state = State {
            latest: Arc::new(first),
            wanted: false,
            read: false,
            awake: false,
            stop: false,
            dead: false,
            #[cfg(test)]
            scheduled: None,
        };
        let shared = Arc::new(Shared { state: Mutex::new(state), changed: Condvar::new(), walks });
        let theirs = Arc::clone(&shared);
        marspot_term::threads::Builder::new()
            .name("l1-observe".into())
            .spawn(move || {
                let _obituary = Obituary(&theirs);
                run(&theirs, build, interval)
            })
            .expect("spawn the observer thread");
        Observer { shared }
    }

    /// The newest observation, without waiting.  The first read of an
    /// observation is what schedules the next; one already older than
    /// the interval (nobody read for a while) is replaced at once.
    pub fn latest(&self) -> Arc<Observation> {
        let mut g = self.shared.state();
        if !g.read {
            g.read = true;
            self.shared.changed.notify_all();
        }
        g.latest.clone()
    }

    /// An observation taken no more than `max_age` ago, waiting for a
    /// new one when the latest is older.  Callers asking within the same
    /// window share one build.
    ///
    /// When the observer has died this is the last observation it
    /// made, however old: the caller must not wait for one that cannot
    /// come.  Acting on a stale view is safe, because whoever acts
    /// re-checks the `ProcId` first.
    pub fn fresh(&self, max_age: Duration) -> Arc<Observation> {
        self.fresh_within(max_age, None)
    }

    /// [`fresh`](Self::fresh), waiting no longer than `wait` (`None`:
    /// as long as it takes); past it, the latest, however old.  A build
    /// stuck on the host must not hold a caller that has an answer.
    pub fn fresh_within(&self, max_age: Duration, wait: Option<Duration>) -> Arc<Observation> {
        let asked = Instant::now();
        let mut g = self.shared.state();
        loop {
            if asked.saturating_duration_since(g.latest.at) <= max_age {
                // a reader served from the latest still reads: keep to the interval
                if !g.read {
                    g.read = true;
                    self.shared.changed.notify_all();
                }
                return g.latest.clone();
            }
            if g.dead {
                static WARNED: std::sync::Once = std::sync::Once::new();
                WARNED.call_once(|| {
                    marspot::lx_warn!(
                        "shell.observe.stale",
                        "the observer is dead; serving its last observation"
                    )
                });
                return g.latest.clone();
            }
            g.wanted = true;
            self.shared.changed.notify_all();
            let Some(left) = wait.map(|w| w.saturating_sub(asked.elapsed())) else {
                g = self.shared.changed.wait(g).unwrap_or_else(std::sync::PoisonError::into_inner);
                continue;
            };
            if left.is_zero() {
                let age_ms = asked.saturating_duration_since(g.latest.at).as_millis() as u64;
                marspot::lx_warn!("shell.observe.late", "no new observation within the wait; serving the latest", age_ms = age_ms);
                return g.latest.clone();
            }
            g = self.shared.changed.wait_timeout(g, left).unwrap_or_else(std::sync::PoisonError::into_inner).0;
        }
    }

    /// Process-table walks this observer has made.
    #[cfg(test)]
    pub fn walks(&self) -> u64 {
        self.shared.walks.load(Ordering::Relaxed)
    }
}

impl Drop for Observer {
    fn drop(&mut self) {
        self.shared.state().stop = true;
        self.shared.changed.notify_all();
    }
}

mod argv_cache;
mod env_cache;
mod walk;
pub use argv_cache::ArgvCache;
pub use env_cache::EnvCache;
pub use walk::{changes, keep_walking};
#[cfg(test)]
pub(crate) use walk::changed;
use walk::{Obituary, run};

#[cfg(test)]
pub(crate) mod tests;
