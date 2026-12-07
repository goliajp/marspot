//! What a move carries that the session itself does not: the goal,
//! which each home's daemon keeps on its own (the new home reads none
//! for a thread it resumes), and the look a planned move takes before it
//! asks to go.

use std::path::Path;
use std::sync::Mutex;

use marspot_proc::ProcId;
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

pub(super) struct Goal {
    objective: String,
    status: String,
    remaining: Option<i64>,
}

fn goal_from(answer: &Value, manual: bool) -> Option<Goal> {
    let goal = answer.get("goal")?;
    let status = goal.str_at("status")?;
    if status != "active" && !(manual && matches!(status, "complete" | "usageLimited" | "paused" | "blocked" | "budgetLimited")) {
        return None;
    }
    let objective = goal.str_at("objective").filter(|s| !s.is_empty())?.to_owned();
    let remaining = match goal.get("tokenBudget").and_then(Value::i64) {
        Some(limit) => Some(limit.saturating_sub(goal.get("tokensUsed")?.i64()?).max(0)),
        None => None,
    };
    Some(Goal { objective, status: status.into(), remaining })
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
    pub(super) fn goal_of(&mut self, sid: u64, home: &Path, thread: &str, manual: bool) -> Option<Goal> {
        match self.call(home, "thread/goal/get", obj([("threadId", Value::from(thread))])) {
            Ok(r) => goal_from(&r, manual),
            Err(e) => {
                lx_warn!("peerbus.move.goal_unread", &e.to_string(), sid = sid);
                None
            }
        }
    }

    pub(super) fn set_goal(&mut self, sid: u64, home: &Path, thread: &str, goal: &Goal) {
        let mut p = obj([("threadId", Value::from(thread)), ("objective", Value::from(goal.objective.as_str())), ("status", Value::from(goal.status.as_str()))]);
        let budget = if let Some(remaining) = goal.remaining {
            let used = match self.call(home, "thread/goal/get", obj([("threadId", Value::from(thread))])) {
                Ok(r) if r.get("goal") == Some(&Value::Null) => Some(0),
                Ok(r) => r.at(&["goal", "tokensUsed"]).and_then(Value::i64),
                Err(_) => None,
            };
            let Some(used) = used else {
                lx_warn!("peerbus.move.goal_set_failed", "cannot read target goal token usage", sid = sid);
                return;
            };
            Value::from(used.saturating_add(remaining))
        } else {
            Value::Null
        };
        p.set("tokenBudget", budget);
        match self.call(home, "thread/goal/set", p) {
            Ok(_) => lx_info!("peerbus.move.goal_set", "the goal the old home had is set in the new one", sid = sid),
            Err(e) => lx_warn!("peerbus.move.goal_set_failed", &e.to_string(), sid = sid),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::goal_from;
    use marspot_peer::json::{parse, Value};

    fn objective(r: &Value) -> Option<String> {
        goal_from(r, false).map(|g| g.objective)
    }

    #[test]
    fn manual_move_preserves_the_status_and_remaining_budget_of_a_limited_or_finished_goal() {
        for status in ["usageLimited", "complete", "paused", "blocked", "budgetLimited"] {
            let answer = parse(&format!(r#"{{"goal":{{"objective":"ship","status":"{status}","tokenBudget":100,"tokensUsed":70}}}}"#)).unwrap();
            let goal = goal_from(&answer, true).unwrap();
            assert_eq!(goal.status, status);
            assert_eq!(goal.remaining, Some(30));
            assert!(goal_from(&answer, false).is_none());
        }
    }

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
