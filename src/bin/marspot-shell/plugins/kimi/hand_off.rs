//! Handing a kimi pane's conversation to another agent, or to another
//! kimi account.

use std::sync::Arc;

use marspot_agent::switch::rules::Leave;

use super::{KimiPlugin, PaneKimi};
use crate::plugins::{handoff, pty_op, LogLevel, PluginHost};

impl KimiPlugin {
    /// Move this pane's conversation to profile `n` of `to`.
    ///
    /// Another kimi account goes the same way as another agent: a new
    /// session there, given the last exchanges to read.  A session
    /// lives in its account's home, and resuming it under another
    /// would need its files moved between two homes kimi may both
    /// have open.  What is kept is the model, the new kimi is started
    /// on the one this pane was using, and the permission mode
    /// (`mode.rs`): where kimi cannot be started in it, the pane stays
    /// and its card says why.
    ///
    /// Only with the session in hand.  A kimi that was never given a
    /// prompt has no conversation to carry, and stopping it to start
    /// another with an empty handoff would not be what the row said.
    /// `leave`: the person's ask, or the switch rules' leave for a move
    /// nobody asked for.  Whether the hand-off was put in the pane's queue.
    pub(super) fn hand_off(&mut self, host: &dyn PluginHost, sid: u64, pane: &PaneKimi, (to, n): (handoff::Agent, u8), leave: Leave) -> bool {
        let Some(session) = pane.session.clone() else {
            host.log(LogLevel::Warn, "handoff.no_session", &format!("pane {sid}: kimi has no session yet"));
            return false;
        };
        let Some((_, dir)) = handoff::profiles(to).into_iter().find(|(p, _)| *p == n) else {
            host.log(LogLevel::Warn, "handoff.profile_gone", &format!("{} profile {n} no longer exists", to.key()));
            return false;
        };
        let leaving = handoff::Leaving {
            agent: handoff::Agent::Kimi,
            proc: pane.proc,
            shell_pid: pane.shell_pid,
            home: pane.home.clone(),
            session_id: Some(session),
            cwd: pane.cwd.clone(),
            // told it was nearly out, it kept working and may have
            // stopped only for the switch, by hand or not
            go_on: self.balance.told(sid, pane.profile.unwrap_or(0)),
            asked: matches!(leave, Leave::Asked),
        };
        host.log(LogLevel::Info, "handoff.start", &format!("pane {sid} kimi → {} P{n}: {leaving:?}", to.key()));
        // a model named by environment variables exists in this process only
        let alias = pane.facts.as_ref().and_then(|f| f.alias.clone()).filter(|a| a != super::ENV_ALIAS);
        // another kimi starts in this session's mode or not at all
        let asked = matches!(leave, Leave::Asked);
        let mode = match to {
            handoff::Agent::Kimi => match pane.session.as_deref().and_then(|id| super::session::wire_of(&pane.home, id)).and_then(|w| super::mode::recorded(&w)) {
                Some(m) => Some(m),
                None => return refuse(host, sid, pane, (n, asked), "this session's record cannot be read, so its permission mode is not known".to_string()),
            },
            _ => None,
        };
        let carry = super::pane::Carry { alias, mode };
        let (op, refused) = super::pane::with_carry(carry, || handoff::switch_op(sid, leaving, to, n, dir));
        let Some(op) = op else {
            if let Some(why) = refused {
                return refuse(host, sid, pane, (n, asked), why);
            }
            host.log(LogLevel::Warn, "handoff.no_command", &format!("pane {sid}: cannot build the {} line", to.key()));
            return false;
        };
        if let Err(e) = host.submit_pty_op(sid, op) {
            host.log(LogLevel::Warn, "handoff.submit_failed", &format!("pane {sid}: {e}"));
            return false;
        }
        true
    }
}

/// Leave the pane's kimi as it is and say why over the pane: a run
/// that fails at once, before anything is stopped, shows its reason on
/// the card the core draws for a failed run.  Always false.
fn refuse(host: &dyn PluginHost, sid: u64, pane: &PaneKimi, (n, asked): (u8, bool), why: String) -> bool {
    use marspot::shell_proto::{BusyStepKind, BusyVerb, BusyWhy};
    use pty_op::card::{Card, CardStep};
    host.log(LogLevel::Warn, "handoff.mode_kept", &format!("pane {sid}: stays on kimi, not moved to profile {n}: {why}"));
    let target = format!("kimi P{n}");
    let from = pane.profile.map(|p| format!("kimi P{p}")).unwrap_or_else(|| "kimi".to_string());
    let card = if asked {
        Card::new(BusyVerb::SwitchingAccount).why(BusyWhy::AccountAsked, "", target.as_str())
    } else {
        Card::new(BusyVerb::SwitchingAccount).why(BusyWhy::AccountMoved, from, target.as_str())
    };
    let card = card.of("kimi", None, pane.cwd.as_deref()).step(CardStep::with(BusyStepKind::StartAgent, target, "keep_mode"));
    let fail: pty_op::CallFn = Arc::new(move || Err(why.clone()));
    let op = pty_op::PtyOp::new("handoff.mode_kept").card(card).step(pty_op::Step::call(fail).named("keep_mode"));
    if let Err(e) = host.submit_pty_op(sid, op) {
        host.log(LogLevel::Warn, "handoff.submit_failed", &format!("pane {sid}: {e}"));
    }
    false
}
