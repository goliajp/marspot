//! The peerbus worker: one thread that owns every inbox, every
//! registry record marspot writes, and one app-server connection per
//! `CODEX_HOME`.
//!
//! Event-driven: it wakes when the set of Codex panes changes, when a
//! message arrives, or when a daemon reports something.  Timers
//! (`clock`): a retry after a daemon could not be reached, the short
//! wait of an idle subscription placed while the session was idle
//! (`idle`), and a move's mark and wait for the old home (`moving`).
//! The names check (`NAMES_EVERY`) is asked for by the plugin's tick,
//! since a pane is renamed by a `cd` or a move that nothing here is
//! told about.
//! Calls to a daemon block this thread for up to `CALL_TIMEOUT`; events
//! that arrive meanwhile are set aside and handled after.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use marspot_chan::{Receiver, RecvTimeoutError, SyncSender};
use std::time::{Duration, Instant};

use marspot_proc as pidtree;
use marspot_peer::envelope::Mode;
use marspot_peer::frame::{IdleState, Priority, Receipt, UserFrame};
use marspot_peer::{json::Value, registry::{self, Record, Status}};
use marspot_peer::rpc::RpcSender;
use marspot_term::{lx_info, lx_warn};

use super::bind::Unbound;
use crate::plugins::agents::changes;
use super::deliver::{self, Rate};
use super::inbox::Inbox;
pub(super) use super::records::{is_inbox_name, now_ms, write_record};

pub(super) const CHANNEL: usize = 256;
pub(super) const CALL_TIMEOUT: Duration = Duration::from_secs(10);
/// Events set aside during calls.  Bounded like everything else; past
/// this the oldest are dropped and logged.
pub(super) const MAX_STASH: usize = 4096;
pub(super) const RETRY_MIN: Duration = Duration::from_secs(2);
/// How often names are checked against the panes.  A file listing and
/// one small read per agent; a rename shows up this late at worst.  The
/// plugin's tick asks for each pass (`Event::Names`), so the passes
/// stop when the supervisor's clock rests and nothing can have moved.
pub(super) const NAMES_EVERY: Duration = Duration::from_secs(10);
/// The Claude Code hooks are checked every this many names passes.
const HOOKS_EVERY_PASSES: u64 = 6;

pub(super) const RETRY_MAX: Duration = Duration::from_secs(60);
/// Streaming notifications this client has no use for.  Without the
/// opt-out every token a subscribed thread prints would cross into L1.
pub(super) const OPT_OUT: &[&str] = &[
    "item/agentMessage/delta",
    "item/plan/delta",
    "command/exec/outputDelta",
    "process/outputDelta",
    "item/commandExecution/outputDelta",
    "item/fileChange/outputDelta",
    "item/reasoning/summaryTextDelta",
    "item/reasoning/textDelta",
    "thread/realtime/item/transcript/delta",
    "thread/realtime/transcript/delta",
    "thread/realtime/outputAudio/delta",
    "thread/tokenUsage/updated",
    "account/rateLimits/updated",
];

/// A pane with a Codex process, as the main thread saw it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Want {
    pub sid: u64,
    pub codex: pidtree::ProcId,
    pub argv: Vec<String>,
    /// From the pane's window title -- see `bind::thread_in_title`.
    pub title_thread: Option<String>,
}

pub(crate) enum Event {
    Want(Vec<Want>),
    /// Time for a names pass.
    Names,
    /// A change to the agents' configuration was noted
    /// (`agents::changes`): look at it now.
    Reconcile,
    /// The panes running Gemini, as the gemini plugin resolved them.
    Gemini(crate::plugins::gemini::Peers),
    /// The same for Kimi, with what each session is doing.
    Kimi(crate::plugins::kimi::Peers),
    Inbound { key: u64, frame: UserFrame, peer_pid: Option<i32> },
    /// `notify_when_idle`: tell `from` once, when the session next goes idle.
    Subscribe { key: u64, from: String, msg_id: String },
    /// `peer_idle_notice` for a subscription this session placed.
    Notice { key: u64, from: String, state: String, finished_at: Option<i64> },
    /// A codex pane moving to another account (`moving`).
    Move(super::moving::Ask),
    /// An end is waiting in `moving`'s list.
    MoveEnded,
    Rpc { home: PathBuf, msg: Value },
    RpcClosed { home: PathBuf },
    Stop,
}

pub(super) struct Conn {
    pub tx: RpcSender,
    /// Codex version, from the daemon's user agent.
    pub version: String,
}

pub(super) struct Binding {
    /// Unique per inbox, so a frame from a closed inbox finds nothing.
    pub(super) key: u64,
    pub(super) codex: pidtree::ProcId,
    pub(super) home: PathBuf,
    pub(super) thread: String,
    pub(super) class: Mode,
    /// The TUI's argv: its overrides decide the class until the thread
    /// has run a turn and can be asked directly.
    pub(super) argv: Vec<String>,
    /// `thread/resume` succeeded: turn events arrive for this thread.
    pub(super) subscribed: bool,
    pub(super) active_turn: Option<String>,
    pub(super) inbox: Inbox,
    pub(super) record: Record,
    pub(super) rate: Rate,
    /// Idle subscriptions: (reply address, subscription msg_id).
    pub(super) subs: Vec<(String, String)>,
    pub(super) last_delivered: Option<Instant>,
    /// What its turns said, until each ends.
    pub(super) turns: super::codex_turns::CodexTurns,
    /// What the thread did while nobody listened was read back.
    pub(super) reconciled: bool,
    /// Message ids handed over lately, so one passed twice goes once.
    pub(super) seen: super::seen::Seen,
}

pub(crate) struct Worker {
    pub(super) tx: SyncSender<Event>,
    pub(super) rx: Receiver<Event>,
    pub(super) stash: VecDeque<Event>,
    pub(super) owner: String,
    pub(super) sock_dir: Option<PathBuf>,
    pub(super) conns: HashMap<PathBuf, Conn>,
    pub(super) bindings: HashMap<u64, Binding>,
    /// The Gemini and Kimi panes' inboxes (`gemini_bind`), by pane like
    /// `bindings`.
    pub(super) gemini: HashMap<u64, super::gemini_bind::GeminiBinding>,
    pub(super) wants: Vec<Want>,
    pub(super) titles: super::title::Titles,
    /// `titles` as last written to its file.
    pub(super) titles_saved: super::title::Titles,
    /// When a pane that waits for its title is next looked at.
    pub(super) titles_at: Option<Instant>,
    /// The Codex processes there have been, in panes or not.
    pub(super) codexes: super::others::Codexes,
    /// Which processes are a gemini, for the gemini plugin's look.
    pub(super) geminis: crate::plugins::beside::Kinds,
    /// The gemini and the kimi panes whose session is not known: in
    /// the pane table without an inbox (`names`).
    pub(super) gemini_waiting: Vec<(u64, pidtree::ProcId)>,
    pub(super) kimi_waiting: Vec<(u64, pidtree::ProcId)>,
    /// `(home, thread) → cwd`, None for a thread that is not a user's
    /// (see `bind::user_thread_cwd`).  Neither ever changes.
    pub(super) cwds: HashMap<(PathBuf, String), Option<String>>,
    /// Last reason logged per unbound pane, so it is logged once.
    pub(super) unbound: HashMap<u64, Unbound>,
    pub(super) next_key: u64,
    pub(super) retry_at: Option<Instant>,
    pub(super) backoff: Duration,
    /// Idle subscriptions waiting to see whether a turn comes (`idle`).
    pub(super) idle_checks: Vec<(u64, Instant)>,
    /// Panes running two agents, logged once each.
    pub(super) crowded: HashSet<u64>,
    pub(super) names_passes: u64,
    /// The pane names last written (`names`).
    pub(super) pane_table: Vec<marspot_peer::panes::Pane>,
    /// What the last hook reconcile reported (`claude_hooks`).
    pub(super) hook_notes: Vec<String>,
    /// What the last skills reconcile reported.
    skill_notes: Vec<String>,
    /// Notes a change to the configuration that nobody here made.
    config_watch: Option<changes::Watch>,
    pub(super) moves: super::moving::Moves,
    pub(super) madcawl: crate::platform::madcawl_host::Host,
    pub(super) mail: super::mail_side::MailSide,
    /// The message process last read back against (`codex_mail`).
    pub(super) mail_gen: u64,
}

impl Worker {
    pub fn new(tx: SyncSender<Event>, rx: Receiver<Event>, owner: String) -> Worker {
        Worker {
            tx,
            rx,
            stash: VecDeque::new(),
            owner,
            sock_dir: None,
            conns: HashMap::new(),
            bindings: HashMap::new(),
            gemini: HashMap::new(),
            wants: Vec::new(),
            titles: HashMap::new(),
            titles_saved: HashMap::new(),
            titles_at: None,
            codexes: Default::default(),
            geminis: Default::default(),
            gemini_waiting: Vec::new(),
            kimi_waiting: Vec::new(),
            cwds: HashMap::new(),
            unbound: HashMap::new(),
            next_key: 1,
            retry_at: None,
            backoff: RETRY_MIN,
            idle_checks: Vec::new(),
            crowded: HashSet::new(),
            pane_table: Vec::new(),
            hook_notes: Vec::new(),
            skill_notes: Vec::new(),
            config_watch: None,
            names_passes: 0,
            moves: Default::default(),
            madcawl: Default::default(),
            mail: Default::default(),
            mail_gen: 0,
        }
    }

    /// The shipped agent skills ride on this thread, which already looks at the
    /// agents' directories now and then.  Logged when the outcome changes.
    fn reconcile_skills(&mut self) {
        let notes = crate::plugins::skills::reconcile();
        if notes == self.skill_notes {
            return;
        }
        for note in &notes {
            lx_info!("skills.install", note);
        }
        self.skill_notes = notes;
    }

    /// Look at what marspot keeps in the agents' configuration, and watch its files.
    fn reconcile_config(&mut self) {
        self.reconcile_hooks();
        self.reconcile_skills();
        self.madcawl.reconcile();
        if let Some(w) = &mut self.config_watch {
            w.follow(super::claude_hooks::config_files(), changes::note);
        }
    }

    pub fn run(mut self) {
        self.clear_leftovers();
        self.load_titles();
        // a sandbox shares the developer's HOME and writes none of this
        if std::env::var_os("MARSPOT_DEV_SANDBOX").is_none()
            && let Some(home) = std::env::var_os("HOME")
        {
            self.config_watch = Some(changes::Watch::of_home(home.into(), changes::note));
        }
        self.reconcile_config();
        self.serve();
        self.teardown();
        super::publish_threads(HashMap::new());
    }

    /// Handle events until told to stop or the channel closes.
    pub(super) fn serve(&mut self) {
        loop {
            let ev = match self.stash.pop_front().map_or_else(|| self.next_event(), Ok) {
                Ok(e) => e,
                Err(RecvTimeoutError::Timeout) => {
                    self.timers_due();
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            };
            match ev {
                Event::Want(w) => {
                    if w != self.wants {
                        self.wants = w;
                        self.refresh();
                        self.rename_pass();
                    }
                }
                Event::Names => {
                    // who runs beside the panes is known only from looking while they were there
                    self.look_at_processes(crate::observe::INTERVAL);
                    self.titles_due();
                    self.rename_pass();
                    self.names_passes += 1;
                    // a file the watch could not follow is still looked at now and then
                    if self.names_passes.is_multiple_of(HOOKS_EVERY_PASSES) {
                        self.reconcile_config();
                    }
                }
                Event::Reconcile => self.reconcile_config(),
                Event::Gemini(peers) => {
                    self.apply_gemini(&peers);
                    self.rename_pass();
                }
                Event::Kimi(peers) => {
                    self.apply_kimi(&peers);
                    self.rename_pass();
                }
                Event::Inbound { key, frame, peer_pid } => self.deliver(key, frame, peer_pid),
                Event::Subscribe { key, from, msg_id } => self.subscribe(key, from, msg_id),
                Event::Notice { key, from, state, finished_at } => self.notice(key, &from, &state, finished_at),
                Event::Move(a) => self.on_move(a),
                Event::MoveEnded => {}
                Event::Rpc { home, msg } => self.on_note(&home, &msg),
                Event::RpcClosed { home } => {
                    if self.conns.remove(&home).is_some() {
                        lx_warn!("peerbus.daemon.closed", "app-server connection closed", home = home.display().to_string());
                        self.bindings.values_mut().filter(|b| b.home == home).for_each(Binding::stop_hearing);
                        self.schedule_retry();
                    }
                }
                Event::Stop => break,
            }
            self.take_ends();
            self.reconcile_codex();
            // a steady stream of events never lets the wait time out
            self.timers_due();
            self.publish();
        }
    }

    // ── daemon notifications ──────────────────────────────────────

    pub(super) fn on_note(&mut self, home: &Path, msg: &Value) {
        let Some(method) = msg.str_at("method") else { return }; // stale answers
        if msg.get("id").is_some() {
            return; // a request meant for the TUI; the TUI answers it
        }
        let params = msg.get("params");
        let thread = params.and_then(|p| p.str_at("threadId")).map(str::to_string);
        match method {
            "thread/started" => self.refresh(),
            "thread/status/changed" => {
                let Some(thread) = thread else { return };
                let status = params.and_then(|p| p.get("status"));
                if status.and_then(|s| s.str_at("type")) == Some("notLoaded") {
                    self.refresh();
                    return;
                }
                let Some(new) = status.and_then(super::daemon::status_of) else { return };
                let Some(sid) = self.find(home, &thread) else { return };
                // a thread that has now run a turn can be subscribed,
                // unless it is leaving this home
                if new == Status::Idle && !self.bindings[&sid].subscribed && !self.moving(sid) {
                    let b = &self.bindings[&sid];
                    let (cwd, argv) = (b.record.cwd.clone(), b.argv.clone());
                    let (class, subscribed) = self.class_for(home, &thread, &cwd, &argv);
                    let b = self.bindings.get_mut(&sid).expect("found above");
                    b.subscribed = subscribed;
                    b.class = class;
                    b.record.class = class;
                }
                let b = self.bindings.get_mut(&sid).expect("found above");
                let went_idle = new == Status::Idle && b.record.status != Status::Idle;
                if b.record.status != new || b.record.class != b.class {
                    b.record.status = new;
                    write_record(&registry::default_dirs(), &b.record);
                }
                if went_idle {
                    self.fire(sid, IdleState::Idle);
                }
            }
            "turn/started" | "turn/completed" => {
                let Some(sid) = thread.and_then(|t| self.find(home, &t)) else { return };
                let turn = params.and_then(|p| p.at(&["turn", "id"])).and_then(Value::str).map(str::to_string);
                let b = self.bindings.get_mut(&sid).expect("found above");
                let mut text = None;
                if method == "turn/completed" {
                    b.turns.ends.completed(params.and_then(|p| p.get("turn")), crate::plugins::claudecode::rooms::unix_now());
                    text = turn.as_deref().and_then(|t| b.turns.completed(t));
                }
                b.active_turn = if method == "turn/started" { turn.clone() } else { None };
                match (method, turn) {
                    ("turn/started", Some(t)) => self.codex_turn_started(sid, &t, &[]),
                    ("turn/completed", Some(t)) => self.codex_turn_ended(sid, &t, text),
                    _ => {}
                }
            }
            "item/completed" => {
                let Some(sid) = thread.and_then(|t| self.find(home, &t)) else { return };
                let (Some(turn), Some(item)) = (params.and_then(|p| p.str_at("turnId")), params.and_then(|p| p.get("item"))) else {
                    return;
                };
                if let Some(id) = self.bindings.get_mut(&sid).expect("found above").turns.item(turn, item) {
                    self.codex_turn_started(sid, turn, &[id]);
                }
            }
            _ => {}
        }
    }

    pub(super) fn find(&self, home: &Path, thread: &str) -> Option<u64> {
        self.bindings.iter().find(|(_, b)| b.home == home && b.thread == thread).map(|(sid, _)| *sid)
    }

    // ── delivery ──────────────────────────────────────────────────

    pub(super) fn deliver(&mut self, key: u64, frame: UserFrame, peer_pid: Option<i32>) {
        let reply_to = deliver::reply_address(&frame);
        let pair = self.is_from_pair(key, &frame);
        let Some((sid, b)) = self.bindings.iter_mut().find(|(_, b)| b.key == key) else {
            // a gemini inbox, or one that closed after the frame was read
            return self.deliver_gemini(key, &frame, peer_pid);
        };
        let sid = *sid;
        if b.seen.again(frame.msg_id.as_deref()) {
            lx_info!("peerbus.deliver.again", "a message handed over already came again; not handing it over twice", sid = sid);
            return;
        }
        let address = format!("uds:{}", b.inbox.path.display());
        let relay = b.inbox.relay.clone();
        let notice = super::codex_mail::is_notice(&frame);
        let admitted = deliver::admit(&frame, b.class, pair || notice, &mut b.rate, Instant::now());
        let a = match admitted {
            Ok(a) => a,
            Err(why) => {
                b.seen.forget(frame.msg_id.as_deref());
                lx_info!("peerbus.refused", &why.reason(), sid = sid, peer_pid = peer_pid.unwrap_or(0));
                if let Some(to) = &reply_to {
                    deliver::send_receipt(&relay, to, &address, why.receipt(), frame.msg_id.as_deref(), &why.reason());
                }
                return;
            }
        };
        let (home, thread) = (b.home.clone(), b.thread.clone());
        let steer_turn = b.active_turn.clone().filter(|_| frame.priority == Priority::Now && b.subscribed);
        let id = frame.msg_id.clone().unwrap_or_else(marspot_peer::rand::uuid_v4);
        let text = deliver::question_text(a.text, super::codex_mail::answer_pane(&frame).as_deref());
        let (result, via) = self.hand_over(&home, &thread, text, steer_turn.clone(), id.clone());
        match &result {
            Ok(_) => {
                lx_info!("peerbus.deliver", "queued for the codex session", sid = sid, via = via, peer_pid = peer_pid.unwrap_or(0));
                crate::plugins::helpers::input_seen(sid);
                if let Some(b) = self.bindings.get_mut(&sid) {
                    b.last_delivered = Some(Instant::now());
                }
                self.report_handed(sid, &id, address.trim_start_matches("uds:"));
                if let Some(turn) = steer_turn.filter(|_| via == "turn/steer") {
                    self.codex_turn_started(sid, &turn, std::slice::from_ref(&id));
                }
            }
            Err(e) => {
                if let Some(b) = self.bindings.get_mut(&sid) {
                    b.seen.forget(frame.msg_id.as_deref());
                }
                let reason = format!("codex did not accept it: {e}");
                lx_warn!("peerbus.deliver_failed", &reason, sid = sid, via = via);
                self.codex_hand_failed(sid, &id, &reason);
                if let Some(to) = &reply_to {
                    deliver::send_receipt(&relay, to, &address, Receipt::Refused, frame.msg_id.as_deref(), &reason);
                }
            }
        }
    }
}
