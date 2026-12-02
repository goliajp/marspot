//! A pane a person handed to another agent from its menu: once the new
//! agent is up, that agent's plugin takes the pane as placed there by
//! hand (the switch rules' P2), so no automatic move takes it away
//! before the person's choice ends as any pick does.
//!
//! The switch runs on the pane queue's thread and the new agent belongs
//! to another plugin, so the hand-off is left here and taken by that
//! plugin before its next pass judges anything.

use std::sync::Mutex;

use super::transcript::Agent;

/// Hand-offs waiting at once; more are only ones no plugin takes.
const MAX: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Handed {
    pub(crate) sid: u64,
    pub(crate) to: Agent,
    pub(crate) profile: u8,
    /// Unix seconds the new agent was up.
    pub(crate) at: i64,
}

static WAITING: Mutex<Vec<Handed>> = Mutex::new(Vec::new());

/// Pane `sid` now runs `to` on `profile`, where a person handed it.
pub(crate) fn handed(h: Handed) {
    let mut w = WAITING.lock().unwrap_or_else(|e| e.into_inner());
    w.retain(|x| x.sid != h.sid);
    if w.len() == MAX {
        w.remove(0);
    }
    w.push(h);
}

/// The hand-offs to `to` not yet taken.
pub(crate) fn take(to: Agent) -> Vec<Handed> {
    let mut w = WAITING.lock().unwrap_or_else(|e| e.into_inner());
    let (mine, rest): (Vec<Handed>, Vec<Handed>) = w.drain(..).partition(|h| h.to == to);
    *w = rest;
    mine
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hand_off_is_taken_once_by_its_agent() {
        let sid = 7_700_000 + u64::from(std::process::id() % 1000);
        handed(Handed { sid, to: Agent::Gemini, profile: 2, at: 10 });
        handed(Handed { sid, to: Agent::Codex, profile: 3, at: 11 });
        assert!(take(Agent::Gemini).iter().all(|h| h.sid != sid), "the later hand-off of the pane stands");
        let codex: Vec<Handed> = take(Agent::Codex).into_iter().filter(|h| h.sid == sid).collect();
        assert_eq!(codex, vec![Handed { sid, to: Agent::Codex, profile: 3, at: 11 }]);
        assert!(take(Agent::Codex).iter().all(|h| h.sid != sid), "once");
    }
}
