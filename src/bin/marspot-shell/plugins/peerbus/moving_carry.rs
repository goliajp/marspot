//! What a move carries that the session itself does not: the goal,
//! which each home's daemon keeps on its own (the new home reads none
//! for a thread it resumes), and the look a planned move takes before it
//! asks to go.

use std::path::Path;
use std::sync::Mutex;

use marspot::pidtree::ProcId;
use marspot_peer::json::{Value, obj};
use marspot_term::{lx_info, lx_warn};

use super::super::worker::Worker;
use super::Held;

/// Answers not yet taken; one per ask, and asks are one per planned move.
const MAX_PROBES: usize = 64;

/// What a probe found: `None` when the session may move.
static PROBES: Mutex<Vec<(u64, ProcId, Option<Held>)>> = Mutex::new(Vec::new());

/// Every probe answered since the last call.
pub(crate) fn probes() -> Vec<(u64, ProcId, Option<Held>)> {
    std::mem::take(&mut *PROBES.lock().unwrap())
}

pub(crate) fn post(sid: u64, codex: ProcId, h: Option<Held>) {
    let mut q = PROBES.lock().unwrap();
    if q.len() == MAX_PROBES {
        q.remove(0);
    }
    q.push((sid, codex, h));
}

/// The objective of a goal answer, `None` for no goal or one that is not
/// active: a set goal is active in the new home, and a paused or done one
/// would start turns there that it never started in the old.
pub(in crate::plugins::peerbus) fn objective(r: &Value) -> Option<String> {
    let g = r.get("goal").filter(|g| g.str_at("status") == Some("active"))?;
    g.str_at("objective").filter(|o| !o.is_empty()).map(str::to_string)
}

impl Worker {
    /// The checks `Begin` makes, made without marking the pane.
    pub(in crate::plugins::peerbus) fn probe(&mut self, sid: u64, codex: ProcId) -> Option<Held> {
        let Some(b) = self.bindings.get(&sid).filter(|b| b.codex == codex) else {
            return Some(Held::NotBound);
        };
        if self.moving(sid) {
            return Some(Held::Moving);
        }
        if b.active_turn.is_some() {
            return Some(Held::Busy);
        }
        let (home, thread) = (b.home.clone(), b.thread.clone());
        self.why_held(&home, &thread)
    }

    /// The objective of `thread`'s goal in `home`; unread is none, and
    /// says so.
    pub(in crate::plugins::peerbus) fn goal_of(&mut self, sid: u64, home: &Path, thread: &str) -> Option<String> {
        match self.call(home, "thread/goal/get", obj([("threadId", Value::from(thread))])) {
            Ok(r) => objective(&r),
            Err(e) => {
                lx_warn!("peerbus.move.goal_unread", &e.to_string(), sid = sid);
                None
            }
        }
    }

    pub(in crate::plugins::peerbus) fn set_goal(&mut self, sid: u64, home: &Path, thread: &str, objective: &str) {
        let p = obj([("threadId", Value::from(thread)), ("objective", Value::from(objective))]);
        match self.call(home, "thread/goal/set", p) {
            Ok(_) => lx_info!("peerbus.move.goal_set", "the goal the old home had is set in the new one", sid = sid),
            Err(e) => lx_warn!("peerbus.move.goal_set_failed", &e.to_string(), sid = sid),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::objective;
    use marspot_peer::json::parse;

    #[test]
    fn a_goal_answer_gives_its_objective_and_no_goal_gives_none() {
        let r = parse(r#"{"goal":{"objective":"ship the parser","status":"active","tokensUsed":12}}"#).unwrap();
        assert_eq!(objective(&r).as_deref(), Some("ship the parser"));
        assert_eq!(objective(&parse(r#"{"goal":null}"#).unwrap()), None);
        assert_eq!(objective(&parse(r#"{"goal":{"objective":"","status":"active"}}"#).unwrap()), None);
        assert_eq!(objective(&parse(r#"{}"#).unwrap()), None);
        for s in ["paused", "complete", "budgetLimited", ""] {
            let r = parse(&format!(r#"{{"goal":{{"objective":"ship","status":"{s}"}}}}"#)).unwrap();
            assert_eq!(objective(&r), None, "{s}");
        }
        assert_eq!(objective(&parse(r#"{"goal":{"objective":"ship"}}"#).unwrap()), None, "no status");
    }
}
