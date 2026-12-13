//! The badge menu's account switch: the same thread, by id, under
//! another profile, and only when peerbus says it may move.
//!
//! The old daemon keeps a turn running after its TUI exits. Peerbus
//! coordinates interruption for a requested move and keeps messages
//! away from the old home until the same thread can resume safely.

use marspot_term::id_hash::IdMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use marspot_proc::ProcId;
use marspot::ui::strings::{t, Msg};

use super::pane::{profile_switch_op, resume_op, Carry, PaneCodex, RELEASED};
use super::rollout::{SessionFacts, read_model_and_effort};
use super::switch_words::hint_of;
pub(super) use super::switch_words::{held_word, movable_argv};
use super::{last_model, CodexPlugin};
use super::switch_rules::Order;
use crate::plugins::peerbus::moving::{self, Ask, MoveKind, Verdict};
use crate::plugins::{pidtree, pty_op, LogLevel, PluginHost};

/// How long a reason not to switch stays beside the badge.
const HINT_FOR: Duration = Duration::from_secs(6);

/// A switch asked for and not over yet.
pub(super) struct Move {
    codex: ProcId,
    profile: u8,
    dir: PathBuf,
    /// Its op has been submitted.
    started: bool,
    back: Option<Back>,
    by: By,
    /// The table row that let it go, when nobody asked for it.
    row: Option<marspot_agent::switch::rules::Row>,
}

/// Who asked for a switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum By {
    Menu,
    /// The credits rule, timed: it goes whatever the session is doing.
    Credits,
    /// The shared allocation, live.
    Plan,
}

/// Where a switch came from, to go back to when the old home kept the
/// session: the pane, the home, the thread and its directory, and what
/// was unsent in the composer of the TUI the switch ended.
struct Back {
    pane: PaneCodex,
    home: PathBuf,
    thread: String,
    cwd: Option<String>,
    held: Arc<pty_op::Job>,
    settings: SessionFacts,
}

/// What the switch keeps between ticks.
#[derive(Default)]
pub(super) struct Switches {
    moves: IdMap<u64, Move>,
    hints: IdMap<u64, (Msg, Instant)>,
    /// Ended operations and the stage at which a failure occurred.
    ended: Arc<Mutex<Vec<(u64, SwitchResult)>>>,
    /// When each pane's last switch began, kept while the pane is.
    begun: IdMap<u64, Instant>,
}

enum SwitchResult {
    Done,
    OldHomeKeptThread,
    Failed,
    Cancelled,
}

impl Switches {
    /// A switch is under way in pane `sid`.
    pub(super) fn moving(&self, sid: u64) -> bool {
        self.moves.contains_key(&sid)
    }

    /// Pane `sid`'s last switch began less than `within` ago.
    pub(super) fn began_within(&self, sid: u64, within: Duration) -> bool {
        self.begun.get(&sid).is_some_and(|at| at.elapsed() < within)
    }
}

impl CodexPlugin {
    /// A pick of profile `profile` (at `dir`) on pane `sid`'s badge.
    pub(super) fn switch_profile(&mut self, host: &dyn PluginHost, sid: u64, profile: u8, dir: PathBuf) {
        let Some(pane) = self.panes.get(&sid).cloned() else {
            host.log(LogLevel::Warn, "cycle.menu_no_codex", &format!("menu pick on shelld_session={sid} with no codex"));
            return;
        };
        if pane.profile == Some(profile) {
            return; // already there; a stale menu is not a request
        }
        if self.switches.moves.contains_key(&sid) {
            return self.hint(host, sid, Msg::BadgeCodexSwitching);
        }
        if !pane.argv.as_deref().is_some_and(movable_argv) {
            return self.hint(host, sid, Msg::BadgeCodexCustomCommand);
        }
        if !crate::plugins::peerbus::threads().get(&sid).is_some_and(|v| v.codex == pane.codex) {
            // no thread id to resume by, and `--last` can pick another
            // thread of the directory; a new conversation in its place
            // is not the same session, so the pane stays where it is
            host.log(LogLevel::Warn, "switch.thread_unknown", &format!("pane {sid}: thread not known; not switching to P{profile}"));
            return self.hint(host, sid, Msg::BadgeCodexThreadUnknown);
        }
        if self.begin_switch(sid, pane.codex, profile, dir, Order::Menu) {
            self.guard.picked(host, sid, profile);
        } else {
            self.hint(host, sid, Msg::BadgeCodexStateUnknown);
        }
    }

    /// Ask peerbus whether pane `sid` may move to `profile`, for
    /// `order`; false when there is no worker to ask.
    pub(super) fn begin_switch(&mut self, sid: u64, codex: ProcId, profile: u8, dir: PathBuf, order: Order) -> bool {
        let (by, row) = (order.by(), order.row());
        let kind = match by {
            By::Menu => MoveKind::Manual { target: dir.clone() },
            By::Credits => MoveKind::Quota,
            By::Plan => MoveKind::Allocation,
        };
        if !moving::ask(Ask::Begin { sid, codex, kind }) {
            return false;
        }
        self.switches.moves.insert(sid, Move { codex, profile, dir, started: false, back: None, by, row });
        true
    }

    /// A switch that got its go did not happen, for `why`.
    fn switch_failed(&mut self, host: &dyn PluginHost, sid: u64, by: By, why: &'static str) {
        match by {
            By::Menu => {}
            By::Credits => self.paying.switch_failed(host, sid, why),
            By::Plan => self.auto_failed(host, sid, why),
        }
    }

    /// Act on what peerbus decided, and forget switches that are over.
    pub(super) fn follow_switches(&mut self, host: &dyn PluginHost) {
        for (sid, codex, v) in moving::verdicts() {
            let pending = self.switches.moves.get(&sid).filter(|m| m.codex == codex).map(|m| m.started);
            match (pending, v) {
                (Some(true), _) | (None, Verdict::Held(_)) => {}
                (None, Verdict::Go { .. }) => {
                    // marked moving for a switch that is gone: unmark it
                    host.log(LogLevel::Info, "switch.dropped", &format!("pane {sid}: a go for a switch no longer asked for"));
                    moving::ask(Ask::End { sid, codex });
                }
                (Some(false), Verdict::Held(h)) => {
                    // a move nobody asked for leaves the badge alone
                    match self.switches.moves.remove(&sid).map(|m| m.by) {
                        Some(By::Credits) => self.paying.refused(host, sid, held_word(h)),
                        Some(By::Plan) => self.auto_held(host, sid, held_word(h)),
                        _ => self.hint(host, sid, hint_of(h)),
                    }
                }
                (Some(false), Verdict::Go { thread, home, released }) => {
                    self.start_switch(host, sid, &thread, &home, released.0);
                    // recorded once its op is in, so one that failed to start is recorded as failed
                    if self.switches.moves.get(&sid).is_some_and(|m| m.by == By::Plan && m.started) {
                        self.auto_went(host, sid);
                    }
                }
            }
        }
        let ended = std::mem::take(&mut *self.switches.ended.lock().unwrap());
        for (sid, result) in ended {
            let Some(m) = self.switches.moves.remove(&sid) else { continue };
            match result {
                SwitchResult::OldHomeKeptThread => self.switch_back(host, sid, m),
                SwitchResult::Failed => {
                    self.hint(host, sid, Msg::BadgeCodexSwitchFailed);
                    self.switch_failed(host, sid, m.by, "switch_failed");
                }
                SwitchResult::Done | SwitchResult::Cancelled => {}
            }
        }
        // one still waiting for its verdict, whose codex has gone
        let gone: Vec<(u64, ProcId)> = self
            .switches
            .moves
            .iter()
            .filter(|(sid, m)| !m.started && !self.panes.get(sid).is_some_and(|p| p.codex == m.codex))
            .map(|(sid, m)| (*sid, m.codex))
            .collect();
        for (sid, codex) in gone {
            self.switches.moves.remove(&sid);
            moving::ask(Ask::End { sid, codex });
        }
        let now = Instant::now();
        self.switches.hints.retain(|_, (_, until)| *until > now);
        let panes = &self.panes;
        self.switches.begun.retain(|sid, _| panes.contains_key(sid));
    }

    fn start_switch(&mut self, host: &dyn PluginHost, sid: u64, thread: &str, home: &Path, released: Arc<pty_op::Job>) {
        let Some(m) = self.switches.moves.get(&sid) else { return };
        let (codex, by) = (m.codex, m.by);
        let Some(pane) = self.panes.get(&sid).filter(|p| p.codex == codex).cloned() else {
            host.log(LogLevel::Info, "switch.no_pane", &format!("pane {sid}: its codex went before the switch began"));
            self.switches.moves.remove(&sid);
            moving::ask(Ask::End { sid, codex });
            return self.switch_failed(host, sid, by, "switch_failed");
        };
        let cwd = pidtree::proc_cwd(codex.pid).map(|c| c.to_string_lossy().into_owned());
        let held = pty_op::Job::new();
        let gone: pty_op::CallFn = Arc::new(move || {
            moving::ask(Ask::Terminated { sid, codex });
            Ok(())
        });
        let settings = match by {
            By::Menu => manual_settings(&mut self.rollouts, &pane, home, thread),
            By::Credits | By::Plan => SessionFacts { model: last_model::thread_model(home, thread), effort: None },
        };
        log_model(host, sid, &settings.model);
        let card = switch_card(&pane, (by, m.profile), settings.model.as_deref(), cwd.as_deref(), thread);
        let carry = Carry {
            held: Arc::clone(&held), taken: false, release: Some((gone, released)),
            model: settings.model.clone(),
        };
        let Some(mut op) = profile_switch_op(&pane, m.profile, &m.dir, thread, cwd.clone(), carry).map(|op| op.card(card)) else {
            host.log(LogLevel::Warn, "switch.no_command", &format!("pane {sid}: cannot build the resume line"));
            self.switches.moves.remove(&sid);
            moving::ask(Ask::End { sid, codex });
            self.switch_failed(host, sid, by, "switch_failed");
            return;
        };
        if let Some(quit) = op.steps.iter().position(|step| step.label == "terminate") {
            let thread = thread.to_string();
            let home = home.to_path_buf();
            let check: pty_op::CallFn = Arc::new(move || {
                use crate::plugins::peerbus;
                if peerbus::identity_conflict(sid, codex) || !peerbus::threads().get(&sid).is_some_and(|v| {
                    v.codex == codex && v.thread == thread && v.home == home
                }) {
                    return Err("the pane no longer has the confirmed Codex conversation".into());
                }
                Ok(())
            });
            op.steps.insert(quit, pty_op::Step::call(check).named("confirm_thread"));
        }
        let to = m.dir.display().to_string();
        let ended = Arc::clone(&self.switches.ended);
        let effort = settings.effort.clone();
        let op = op.on_end(Arc::new(move |o| {
            if !o.is_done() {
                moving::ask(Ask::End { sid, codex });
            } else if by == By::Menu {
                moving::ask(Ask::Ready { sid, codex, effort: effort.clone() });
            }
            let result = match o {
                pty_op::OpOutcome::Failed { label, .. } | pty_op::OpOutcome::TimedOut { label, .. } if *label == RELEASED => SwitchResult::OldHomeKeptThread,
                pty_op::OpOutcome::Cancelled(_) => SwitchResult::Cancelled,
                _ if o.is_done() => SwitchResult::Done,
                _ => SwitchResult::Failed,
            };
            ended.lock().unwrap().push((sid, result));
        }));
        let row = m.row.map_or("-", |r| r.id());
        host.log(LogLevel::Info, "switch.start", &format!("pane {sid}: thread {thread} {} → {to} row={row}", home.display()));
        // before the op can end: its end comes after this
        moving::ask(Ask::Submitted { sid, codex });
        if let Err(e) = host.submit_pty_op(sid, op) {
            host.log(LogLevel::Warn, "cycle.submit_failed", &format!("shelld_session={sid}: {e}"));
            self.switches.moves.remove(&sid);
            moving::ask(Ask::End { sid, codex });
            self.switch_failed(host, sid, by, "switch_failed");
            return;
        }
        self.switches.begun.insert(sid, Instant::now());
        if let Some(m) = self.switches.moves.get_mut(&sid) {
            m.started = true;
            m.back = Some(Back { pane, home: home.to_path_buf(), thread: thread.to_string(), cwd, held, settings });
        }
    }

    /// The old home did not let go in time: the TUI is gone, so put it
    /// back where the session still is, with the composer the switch took.
    fn switch_back(&mut self, host: &dyn PluginHost, sid: u64, m: Move) {
        self.hint(host, sid, Msg::BadgeCodexStillLoaded);
        self.switch_failed(host, sid, m.by, "still_loaded");
        let Some(Back { pane, home, thread, cwd, held, settings }) = m.back else { return };
        log_model(host, sid, &settings.model);
        let carry = Carry { held, taken: true, release: None, model: settings.model };
        let Some(op) = resume_op("codex.switch_back", "↩".into(), &pane, &home, &thread, cwd, carry) else { return };
        host.log(LogLevel::Warn, "switch.back", &format!("pane {sid}: {} kept thread {thread}; resuming there", home.display()));
        if let Err(e) = host.submit_pty_op(sid, op) {
            host.log(LogLevel::Warn, "cycle.submit_failed", &format!("shelld_session={sid}: {e}"));
        }
    }

    fn hint(&mut self, host: &dyn PluginHost, sid: u64, why: Msg) {
        host.log(LogLevel::Info, "switch.held", &format!("pane {sid}: {why:?}"));
        // said while the TUI comes back, which takes longer than a hint
        // lasts; a refusal the person has to act on stays as long
        let long = matches!(why, Msg::BadgeCodexStillLoaded | Msg::BadgeCodexThreadUnknown | Msg::BadgeCodexSwitchFailed);
        let for_ = if long { 4 * HINT_FOR } else { HINT_FOR };
        self.switches.hints.insert(sid, (why, Instant::now() + for_));
    }

    /// The badge, with the reason a switch did not happen beside it.
    pub(super) fn hinted(&self, sid: u64, badge: String) -> String {
        let badge = self.paying.credits_noted(sid, self.guard.noted(sid, badge));
        if self.switches.moves.get(&sid).is_some_and(|m| m.by == By::Menu && !m.started) {
            return format!("{badge} {}", t(Msg::BadgeCodexSwitching));
        }
        if self.panes.get(&sid).is_some_and(|p| crate::plugins::peerbus::identity_conflict(sid, p.codex)) {
            return format!("{badge} {}", t(Msg::BadgeCodexIdentityConflict));
        }
        let now = Instant::now();
        if let Some((why, _)) = self.switches.hints.get(&sid).filter(|(_, until)| *until > now) {
            return format!("{badge} {}", t(*why));
        }
        let threads = crate::plugins::peerbus::threads();
        if threads.get(&sid).is_some_and(|v| v.resume_unconfirmed_until.is_some_and(|until| until > now)
            && self.panes.get(&sid).is_some_and(|p| p.codex == v.codex))
        {
            return format!("{badge} {}", t(Msg::BadgeCodexContinuationUnconfirmed));
        }
        badge
    }

    #[cfg(test)]
    pub(super) fn hint_for(&self, sid: u64) -> Option<Msg> {
        self.switches.hints.get(&sid).map(|(m, _)| *m)
    }
}

/// Which model a resume names, or that it names none.
fn log_model(host: &dyn PluginHost, sid: u64, model: &Option<String>) {
    match model {
        Some(m) => host.log(LogLevel::Info, "switch.model", &format!("pane {sid}: resuming on {m}, as its rollouts last recorded")),
        None => host.log(LogLevel::Info, "switch.model", &format!("pane {sid}: no model observed for this thread or account; resuming on config.toml's")),
    }
}

/// The card over a pane whose codex moves to account `to`.
pub(super) fn switch_card(pane: &PaneCodex, (by, to): (By, u8), model: Option<&str>, cwd: Option<&str>, thread: &str) -> pty_op::card::Card {
    use marspot::shell_proto::BusyWhy;
    let label = |p: Option<u8>| p.map_or_else(|| "default".to_string(), |n| format!("P{n}"));
    let (from, to) = (label(pane.profile), label(Some(to)));
    let why = if matches!(by, By::Menu) { BusyWhy::AccountAsked } else { BusyWhy::AccountMoved };
    let at = pty_op::card::SwitchSteps { quit: "terminate", start: "resume", resume: "first_frame" };
    // only the credits rule tells the session a minute ahead
    pty_op::card::Card::switch("codex", model, cwd, (why, &from, &to), thread, at, by == By::Credits)
}

fn manual_settings(index: &mut super::RolloutIndex, pane: &PaneCodex, home: &Path, thread: &str) -> SessionFacts {
    let observed = index.facts_for_pane(home, None, Some(thread));
    let (config_model, config_effort) = read_model_and_effort(home);
    let argv = pane.argv.as_deref().unwrap_or_default();
    let model = observed.as_ref().and_then(|f| f.model.clone())
        .or_else(|| argv.windows(2).find(|p| matches!(p[0].as_str(), "-m" | "--model")).map(|p| p[1].clone()))
        .or(config_model)
        .filter(|model| last_model::plain(model));
    let effort = observed.and_then(|f| f.effort)
        .or_else(|| argv.windows(2).find_map(|p| super::update::effort_override(&p[0], &p[1]).map(str::to_string)))
        .or(config_effort)
        .filter(|effort| super::update::known_effort(effort));
    SessionFacts { model, effort }
}
