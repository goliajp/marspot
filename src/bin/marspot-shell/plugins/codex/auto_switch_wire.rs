//! The shared allocation's codex moves, put through the badge menu's
//! switch: under `codex.allocation = dryrun` (the default) each is only
//! recorded as `would_switch` with what decided it; under `live` the
//! switch is asked for and peerbus's answer recorded as `auto_switch`.
//!
//! A move is looked at when the allocation first wants it, and again a
//! minute after a refusal, or after a live switch that went and failed,
//! for as long as the allocation still wants it; one that was switched,
//! or would have been, is left alone after.  A
//! refusal said once stays unsaid until the answer changes.

use std::collections::HashMap;

use marspot::pidtree::ProcId;
use marspot::settings::AgentAllocation;

use super::CodexPlugin;
use super::auto_switch::{Checks, Peer, Want, decide, local, locks_shared, record};
use super::stop_paying::COOL_DOWN;
use super::switch::{By, held_word, movable_argv};
use crate::plugins::peerbus::moving::{self, Ask};
use crate::plugins::{LogLevel, PluginHost};

/// How long after a refusal a move still wanted is looked at again.
pub(super) const RECHECK_S: i64 = 60;

/// How long an ask may go unanswered before it is asked again.
const ANSWER_S: i64 = 300;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// To be looked at from this time.
    Due(i64),
    /// Peerbus asked whether it may go, at this time; only under dryrun,
    /// which its answer is recorded under whatever the setting is now.
    Probing(i64),
    /// The switch asked for, at this time; only under live.
    Begun(i64),
    Done,
}

#[derive(Debug)]
struct Pending {
    want: Want,
    codex: ProcId,
    stage: Stage,
    checks: Option<Checks>,
    said: Option<String>,
}

/// The moves being looked at, one per pane.
#[derive(Debug, Default)]
pub(super) struct AutoSwitch {
    pending: HashMap<u64, Pending>,
    /// The time of the latest pass, which an answer arriving between
    /// passes is dated by.
    last_now: i64,
}

impl AutoSwitch {
    /// The allocation's moves as it last decided them: a move it no
    /// longer wants is dropped, a new one is due now.
    fn wants(&mut self, list: &[Want], codex_of: impl Fn(u64) -> Option<ProcId>, now: i64) {
        self.pending.retain(|sid, p| list.iter().any(|w| w.sid == *sid && w.to == p.want.to));
        for w in list {
            if self.pending.contains_key(&w.sid) {
                continue;
            }
            if let Some(codex) = codex_of(w.sid) {
                self.pending.insert(w.sid, Pending { want: *w, codex, stage: Stage::Due(now), checks: None, said: None });
            }
        }
    }

    fn due(&self, now: i64) -> Vec<u64> {
        let mut out: Vec<u64> = self
            .pending
            .iter()
            .filter(|(_, p)| match p.stage {
                Stage::Due(at) => at <= now,
                Stage::Probing(at) | Stage::Begun(at) => now - at >= ANSWER_S,
                Stage::Done => false,
            })
            .map(|(sid, _)| *sid)
            .collect();
        out.sort_unstable();
        out
    }
}

/// Said and kept: the line once per change of what it says.
struct Said {
    sid: u64,
    from: u8,
    mode: AgentAllocation,
    line: String,
}

impl CodexPlugin {
    /// One pass over the moves the allocation wants, with `wants` the
    /// moves it decided this tick, if it decided.
    pub(super) fn auto_switch(&mut self, host: &dyn PluginHost, wants: Option<Vec<Want>>, now: i64) {
        let mode = marspot::settings::get().sched.codex;
        self.auto.last_now = now;
        if mode == AgentAllocation::Off {
            self.auto.pending.clear();
            return;
        }
        let panes = &self.panes;
        if let Some(list) = wants {
            self.auto.wants(&list, |sid| panes.get(&sid).map(|p| p.codex), now);
        }
        self.auto.pending.retain(|sid, p| panes.get(sid).is_some_and(|x| x.codex == p.codex));
        let mut said = Vec::new();
        for (sid, codex, h) in moving::probes() {
            let Some(p) = self.auto.pending.get_mut(&sid).filter(|p| p.codex == codex && matches!(p.stage, Stage::Probing(_))) else { continue };
            let Some(mut c) = p.checks else { continue };
            c.peer = h.map_or(Peer::Free, |h| Peer::Held(held_word(h)));
            said.extend(settle(p, AgentAllocation::DryRun, c, now));
        }
        for sid in self.auto.due(now) {
            said.extend(self.look(sid, mode, now));
        }
        self.say_auto(host, said, now);
    }

    /// What the local checks say of pane `sid`'s move, and peerbus asked
    /// or the switch begun when they pass.
    fn look(&mut self, sid: u64, mode: AgentAllocation, now: i64) -> Option<Said> {
        let p = self.auto.pending.get(&sid)?;
        let (w, codex) = (p.want, p.codex);
        let dirs = super::profile_dirs();
        let dir = |n: u8| dirs.iter().find(|(m, _)| *m == n).map(|(_, d)| d.clone());
        let to = dir(w.to);
        let c = Checks {
            thread: crate::plugins::peerbus::threads().get(&sid).is_some_and(|v| v.codex == codex),
            argv: self.panes.get(&sid).and_then(|p| p.argv.as_deref()).is_some_and(movable_argv),
            switching: self.switches.moving(sid),
            cool_down: self.switches.began_within(sid, COOL_DOWN),
            told: self.paying.waiting.iter().any(|t| t.order.sid == sid),
            locks: dir(w.from).zip(to.as_ref()).is_some_and(|(f, t)| locks_shared(&f, t)),
            peer: Peer::Unasked,
        };
        if local(&c).is_some() {
            return settle(self.auto.pending.get_mut(&sid)?, mode, c, now);
        }
        let asked = match (mode, to) {
            (AgentAllocation::Live, Some(to)) => self.begin_switch(sid, codex, w.to, to, By::Plan).then_some(Stage::Begun(now)),
            (AgentAllocation::DryRun, Some(_)) => moving::ask(Ask::Probe { sid, codex }).then_some(Stage::Probing(now)),
            _ => None,
        };
        let p = self.auto.pending.get_mut(&sid)?;
        p.checks = Some(c);
        p.stage = asked.unwrap_or(Stage::Due(now + RECHECK_S));
        None
    }

    /// Peerbus held the switch of pane `sid` for `why`.
    pub(super) fn auto_held(&mut self, host: &dyn PluginHost, sid: u64, why: &'static str) {
        self.auto_answer(host, sid, Peer::Held(why));
    }

    /// Peerbus let the switch of pane `sid` go.
    pub(super) fn auto_went(&mut self, host: &dyn PluginHost, sid: u64) {
        self.auto_answer(host, sid, Peer::Free);
    }

    fn auto_answer(&mut self, host: &dyn PluginHost, sid: u64, peer: Peer) {
        let now = self.auto.last_now;
        let Some(p) = self.auto.pending.get_mut(&sid).filter(|p| matches!(p.stage, Stage::Begun(_))) else { return };
        let Some(mut c) = p.checks else { return };
        c.peer = peer;
        let said = settle(p, AgentAllocation::Live, c, now);
        self.say_auto(host, said.into_iter().collect(), now);
    }

    /// A switch that went did not happen: the pane stays, and the move is
    /// looked at again a minute later while the allocation still wants
    /// it, its next answer said even when it is the same.
    pub(super) fn auto_failed(&mut self, host: &dyn PluginHost, sid: u64, why: &'static str) {
        host.log(LogLevel::Warn, "codex.auto_switch.failed", &format!("sid={sid} why={why}"));
        if let Some(p) = self.auto.pending.get_mut(&sid) {
            p.stage = Stage::Due(self.auto.last_now + RECHECK_S);
            p.said = None;
        }
    }

    fn say_auto(&mut self, host: &dyn PluginHost, said: Vec<Said>, now: i64) {
        for s in said {
            let kind = if s.mode == AgentAllocation::Live { "auto_switch" } else { "would_switch" };
            host.log(LogLevel::Info, "codex.auto_switch", &format!("sid={} from=P{} {}", s.sid, s.from, s.line));
            for (tag, line) in self.alloc.record(now, s.sid, s.from, kind, s.line) {
                host.log(LogLevel::Warn, tag, &line);
            }
        }
    }
}

/// Pane `p`'s move decided from `c`: done when it switches (or would),
/// due again in a minute when held; the line when it says something new.
fn settle(p: &mut Pending, mode: AgentAllocation, c: Checks, now: i64) -> Option<Said> {
    let d = decide(&c)?;
    p.checks = Some(c);
    p.stage = if d.is_ok() { Stage::Done } else { Stage::Due(now + RECHECK_S) };
    let line = record(&p.want, mode.as_str(), &c, d);
    // the same refusal a minute later is not news; the checks are in the line
    let key = line.split(" decision=").nth(1).map(str::to_string);
    if p.said == key {
        return None;
    }
    p.said = key;
    Some(Said { sid: p.want.sid, from: p.want.from, mode, line })
}

#[cfg(test)]
#[path = "auto_switch_wire_tests.rs"]
mod tests;
