//! The gemini panes, as each plugin tick sees them, handed to the
//! allocation, and its moves made when `gemini.allocation` is `live`.
//!
//! Off (the default) reads the refusals for the usage feed and allocates
//! nothing.  The screen is read for what the session file does not
//! record: gemini's quota dialog, a tool approval and typed text.  Once
//! per quiet stretch: when the session file has gone twenty seconds
//! without a write, and again only after it has been written, unless
//! gemini still looked busy then: a quota failure can come after retries
//! that write nothing, so a busy screen is read again after [`REREAD`]
//! and then left.  A live move reads it once more just before it is
//! made, and never answers the dialog: the gemini behind it is stopped,
//! so no paid choice is ever made.

use marspot_term::id_hash::IdMap;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use marspot::settings::AgentAllocation;

use super::alloc::{GeminiAlloc, Move, PaneIn, Snapshot, events_dir};
use super::pane::{config_dir, profile_switch_op};
use super::dialog_clock::{DialogClock, On};
use super::quota::{How, Refusal, from_screen};
use super::screen::{asks_approval, has_typed, is_busy};
pub(super) use super::see::tool_running;
use super::{GeminiPlugin, session_by_id};
use crate::observe::Observation;
use crate::plugins::claudecode::with_helpers::HelperRoles;
use crate::plugins::pidtree::ProcId;
use crate::plugins::switch_guard::Gate;
use marspot_agent::switch::rules::Permit;
use crate::plugins::{LogLevel, PluginHost, handoff};
use marspot::shell_proto::BusyWhy;

/// A session file this long without a write: no turn is running.
const QUIET: Duration = Duration::from_secs(20);

/// A gemini that still works (it fell back to another model) is moved
/// only once its session file has been quiet this long and the user is
/// in another pane, as a resting claude is.
const AWAY: Duration = Duration::from_secs(60);

/// The gaps between reads of a screen that still showed gemini busy,
/// within one quiet stretch; after the last, it is not read again.
const REREAD: [i64; 3] = [20, 60, 300];

/// A gemini this many seconds old has drawn its own screen over what
/// the one before it left, and no turn of its own has met a limit yet.
const DRAWN_S: i64 = 10;

/// A pane is moved at most this often.
const MOVE_GAP: Duration = Duration::from_secs(600);

/// One gemini pane's facts besides what the badge menu keeps.
pub(super) struct AllocSeen {
    pub sid: u64,
    pub started_at: i64,
    pub refused: Option<Refusal>,
    /// When its session file was last written.
    pub written: Option<SystemTime>,
    /// Its gemini has a tool's process running.
    pub tool_running: bool,
    pub helper: bool,
}

/// The tick's gathering of [`AllocSeen`]; off, no pane is a helper and
/// no tool's process is looked for.
pub(super) struct Gather {
    on: Option<(HelperRoles, Arc<Observation>)>,
    pub(super) seen: Vec<AllocSeen>,
}

impl Gather {
    pub(super) fn new(mode: AgentAllocation, obs: &Arc<Observation>) -> Gather {
        let on = (mode != AgentAllocation::Off).then(|| (HelperRoles::of_observation(obs), obs.clone()));
        Gather { on, seen: Vec::new() }
    }

    pub(super) fn push(&mut self, sid: u64, gemini: ProcId, worker: ProcId, refused: Option<&Refusal>, written: Option<SystemTime>) {
        let tool_running = self.on.as_ref().is_some_and(|(_, obs)| obs.session(sid).is_some_and(|s| tool_running(s, worker)));
        let (started_at, helper) = ((gemini.start_us / 1_000_000) as i64, self.on.as_ref().is_some_and(|(roles, _)| roles.is_helper(sid)));
        self.seen.push(AllocSeen { sid, started_at, refused: refused.cloned(), written, tool_running, helper });
    }
}

/// One read of a pane's screen, good while its gemini and its session
/// file stay as they were then.
#[derive(Clone)]
struct Look {
    /// When the gemini read started, unix seconds.
    started: i64,
    written: Option<SystemTime>,
    at: i64,
    dialog: Option<Refusal>,
    held: Option<&'static str>,
    /// gemini still worked at a turn: no dialog, nothing that holds it.
    busy: bool,
    /// How often the screen has been read in this quiet stretch.
    reads: u8,
}

pub(super) struct AllocPass {
    core: Option<GeminiAlloc>,
    pub(super) dir: Option<PathBuf>,
    looks: IdMap<u64, Look>,
    pub(super) dialogs: DialogClock,
    moved_at: IdMap<u64, Instant>,
    pub(super) focused: Option<u64>,
    pub(super) screen: fn(u64) -> Option<String>,
}

impl Default for AllocPass {
    fn default() -> AllocPass {
        let screen: fn(u64) -> Option<String> = |sid| marspot::pane_read::screen(sid, 0).ok();
        AllocPass { core: None, dir: None, looks: IdMap::default(), dialogs: DialogClock::default(), moved_at: IdMap::default(), focused: None, screen }
    }
}

impl AllocPass {
    fn read(&mut self, sid: u64, profile: u8, started: i64, written: Option<SystemTime>, now: i64) -> Look {
        // a screen that could not be read says nothing of the dialog, and
        // is not kept: gemini writes nothing while a dialog waits, so a
        // kept "nothing seen" would stand for the whole quiet stretch
        let Some(screen) = (self.screen)(sid) else {
            return Look { started, written, at: now, dialog: None, held: Some("its screen cannot be read"), busy: false, reads: 1 };
        };
        let screen = screen.as_str();
        // a gemini just started has not drawn yet, and a dialog then is
        // the one that ended the last
        let shown = (now - started >= DRAWN_S).then(|| from_screen(screen, now)).flatten();
        let dialog = shown.and_then(|d| from_screen(screen, self.dialogs.at(sid, &On { profile, started, written }, &d.scope, now)));
        if dialog.is_none() {
            self.dialogs.gone(sid);
        }
        let held = if asks_approval(screen) {
            Some("gemini asks to approve a tool")
        } else if has_typed(screen) {
            Some("text is typed in its input box")
        } else {
            None
        };
        let busy = dialog.is_none() && held.is_none() && is_busy(screen);
        let reads = self.looks.get(&sid).filter(|l| l.written == written && l.started == started).map_or(1, |l| l.reads.saturating_add(1));
        let look = Look { started, written, at: now, dialog, held, busy, reads };
        self.looks.insert(sid, look.clone());
        look
    }

    /// The pane's screen as last read in this quiet stretch, read now
    /// when the stretch is old enough and has not been read, or when the
    /// last read showed gemini busy and its gap has passed.  A gemini
    /// that has not drawn yet shows the last one's screen: none of it is
    /// kept, or it would stand for the whole stretch.
    fn look(&mut self, s: &AllocSeen, profile: u8, now: i64) -> Option<Look> {
        if self.looks.get(&s.sid).is_some_and(|l| l.written != s.written || l.started != s.started_at || l.at - l.started < DRAWN_S) {
            self.looks.remove(&s.sid);
        }
        if now - s.started_at < DRAWN_S {
            return None;
        }
        if let Some(l) = self.looks.get(&s.sid) {
            let gap = REREAD.get(usize::from(l.reads) - 1);
            if !(l.busy && gap.is_some_and(|g| now - l.at >= *g)) {
                return Some(l.clone());
            }
            return Some(self.read(s.sid, profile, s.started_at, s.written, now));
        }
        quiet_for(s).is_some_and(|q| q >= QUIET).then(|| self.read(s.sid, profile, s.started_at, s.written, now))
    }

    /// Why pane `s` is to stay though quiet, if it is.
    fn held(&self, s: &AllocSeen, look: Option<&Look>) -> Option<&'static str> {
        if s.tool_running {
            return Some("a tool of its gemini is running");
        }
        if let Some(h) = look.and_then(|l| l.held) {
            return Some(h);
        }
        // a gemini that met no dialog and no stopped turn goes on working
        let stopped = look.is_some_and(|l| l.dialog.is_some()) || s.refused.as_ref().is_some_and(|r| r.how == How::Error);
        // no focus event since the shell started: the user may be anywhere
        let away = self.focused.is_some_and(|f| f != s.sid) && quiet_for(s).is_some_and(|q| q >= AWAY);
        (!stopped && !away).then_some("its gemini still works and the user may be at it")
    }
}

fn quiet_for(s: &AllocSeen) -> Option<Duration> {
    s.written.and_then(|w| w.elapsed().ok())
}

/// Does home `dir` hold session `session` of the project at `cwd`?
fn holds(dir: &Path, cwd: &str, session: &str) -> bool {
    session_by_id(&config_dir(dir), cwd, session).is_some()
}

impl GeminiPlugin {
    /// One pass of the allocation over the gemini panes.
    pub(super) fn allocate(&mut self, host: &dyn PluginHost, mode: AgentAllocation, seen: Vec<AllocSeen>, now: i64) {
        let live: Vec<u64> = seen.iter().map(|s| s.sid).collect();
        self.alloc.looks.retain(|sid, _| live.contains(sid));
        self.alloc.dialogs.retain(&live);
        self.alloc.moved_at.retain(|sid, t| live.contains(sid) && t.elapsed() < MOVE_GAP);
        let mut panes = Vec::new();
        let mut written = HashMap::new();
        for s in seen {
            let Some(pane) = self.panes.get(&s.sid) else { continue };
            let (profile, model) = (pane.profile.unwrap_or(0), pane.model.clone());
            let look = self.alloc.look(&s, profile, now);
            let held = self.alloc.held(&s, look.as_ref());
            written.insert(s.sid, (s.started_at, s.written));
            let quiet = quiet_for(&s).is_some_and(|q| q >= QUIET);
            let on_screen = look.and_then(|l| l.dialog);
            // "Stop" in the dialog leaves no refusal in the session file that
            // would end a start by hand; during a switch from the menu the
            // dialog is still the old gemini's, and does not end the pick
            if let Some(d) = &on_screen {
                self.guard.refused_on_screen(host, s.sid, d.at, s.started_at);
            }
            panes.push(PaneIn { sid: s.sid, profile, started_at: s.started_at, model, refused: s.refused, on_screen, quiet, held, helper: s.helper });
        }
        super::account::hear(&panes);
        if mode == AgentAllocation::Off {
            return;
        }
        // a home nobody is logged in to would stop the pane at gemini's login screen
        let homes = crate::plugins::handoff::signed_in(crate::plugins::handoff::Agent::Gemini);
        let snap = Snapshot { now, homes: homes.iter().map(|(n, _)| *n).collect(), panes };
        let dir = self.alloc.dir.clone().unwrap_or_else(|| events_dir(&marspot::paths::state_root()));
        let core = self.alloc.core.get_or_insert_with(|| GeminiAlloc::new(dir));
        let panes = &self.panes;
        let (mut log, moves) = core.observe(&snap, |p, to| {
            let pane = panes.get(&p.sid);
            let at = homes.iter().find(|(n, _)| *n == to);
            match (pane.and_then(|x| x.cwd.as_deref()), pane.and_then(|x| x.session.as_deref()), at) {
                (Some(cwd), Some(session), Some((_, dir))) => holds(dir, cwd, session),
                _ => false,
            }
        });
        super::alloc_helper::publish(core.refusals(), snap.panes.iter().map(|p| p.profile).collect());
        let accounts = super::account::accounts(&snap.homes, &core.refused, now);
        if accounts != core.accounts {
            log.extend(accounts.iter().map(|a| ("gemini.accounts", a.to_string())));
            core.accounts = accounts;
        }
        if mode == AgentAllocation::Live {
            for m in moves {
                if self.alloc.moved_at.contains_key(&m.sid) || written.get(&m.sid).is_none_or(|(started, w)| !self.still_clear(m.sid, *started, *w, now)) {
                    continue;
                }
                let gate = match self.permit(host, m.sid, m.from) {
                    Some(permit) => self.guard.count(host, m.sid, permit, (m.from, m.to), true),
                    None => Gate::Off,
                };
                let Gate::Go(permit) = gate else { continue };
                if self.make_move(host, &m, &homes, permit) {
                    self.alloc.moved_at.insert(m.sid, Instant::now());
                    if let Some(core) = self.alloc.core.as_mut() {
                        core.moved(now, &m, &mut log);
                    }
                }
            }
        }
        for (tag, line) in log {
            host.log(LogLevel::Info, tag, &line);
        }
    }

    /// The screen read in an earlier pass may be out of date: read it
    /// again, once, right before a move; a screen that cannot be read
    /// holds the pane.  A read that holds the pane stands until its
    /// session file is written again.
    fn still_clear(&mut self, sid: u64, started: i64, written: Option<SystemTime>, now: i64) -> bool {
        match self.alloc.looks.get(&sid) {
            Some(l) if l.at == now => l.held.is_none(),
            _ => {
                let profile = self.panes.get(&sid).and_then(|p| p.profile).unwrap_or(0);
                self.alloc.read(sid, profile, started, written, now).held.is_none()
            }
        }
    }

    /// Resume the session in the target home, or hand it over there,
    /// with the switch rules' leave.
    fn make_move(&mut self, host: &dyn PluginHost, m: &Move, homes: &[(u8, PathBuf)], _leave: Permit) -> bool {
        let (Some(pane), Some((_, dir))) = (self.panes.get(&m.sid).cloned(), homes.iter().find(|(n, _)| *n == m.to)) else { return false };
        host.log(LogLevel::Info, "gemini.alloc.move", &format!("sid={} P{} → P{} ({})", m.sid, m.from, m.to, if m.resume { "resume" } else { "handoff" }));
        if !m.resume {
            return self.hand_off(host, m.sid, &pane, (handoff::Agent::Gemini, m.to), false);
        }
        let (Some(session), Some(home)) = (pane.session.as_deref(), std::env::var_os("HOME").map(PathBuf::from)) else { return false };
        let Some(op) = profile_switch_op(&pane, m.to, dir, session, &home).map(|op| op.card(super::switch_rules::switch_card(&pane, m.to, BusyWhy::AccountMoved, session))) else { return false };
        match host.submit_pty_op(m.sid, op) {
            Ok(()) => true,
            Err(e) => {
                host.log(LogLevel::Warn, "gemini.alloc.submit_failed", &format!("sid={}: {e}", m.sid));
                false
            }
        }
    }
}

#[cfg(test)]
#[path = "alloc_wire_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "alloc_wire_restart_tests.rs"]
mod restart_tests;
