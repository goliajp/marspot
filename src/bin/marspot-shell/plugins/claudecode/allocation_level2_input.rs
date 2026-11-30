//! What level 2 plans on, from one scan: each pane's row as this
//! scan read it (its speeds, its last change of account, what a switch
//! costs for the context its last reply read, whether someone is with
//! it), handed to `sched::drive::input`, which levels and bands them.
//! A switch costs what this machine measured a switch to cost
//! (`allocation_switch_cost`), the typical one where no context was read.

use marspot_agent::sched::drive::input::{self, Row, Scan};
use marspot_agent::sched::forecast::Forecast;
use marspot_agent::sched::level1::Level1;
use marspot_agent::sched::level2::Limits;
use marspot_agent::sched::level2::standing::Standing;

pub(super) use marspot_agent::sched::drive::input::Built;

use super::allocation_adapter::Allocation;
use super::allocation_adapter::switch_cost::switch_weeks;
use super::allocation_decide::STALE_FEED_S;
use super::allocation_inputs::Snapshot;
use super::allocation_level1::Inputs as ClassInputs;
use super::allocation_view::View;
use crate::plugins::allocation::Class;

/// `focus`: the pane in focus, if any.
pub(super) fn build(a: &Allocation, snap: &Snapshot, view: &View, forecast: Option<&Forecast>, class: &(ClassInputs, Level1), standing: &Standing, lim: &Limits, focus: Option<u64>) -> Built {
    let now = snap.now;
    let rows: Vec<Row> = view
        .panes
        .iter()
        .map(|&(sid, on, cls, rate, _helper)| {
            let last = a.last.get(&sid);
            Row {
                sid,
                on,
                class: cls,
                rate,
                restricted: view.fable.get(&sid).copied().unwrap_or(if cls == Class::Restricted { rate } else { 0.0 }).min(rate),
                bound_at: last.and_then(|l| l.bound_at),
                left: last.and_then(|l| l.left),
                moved: last.map_or([0, 0], |l| input::moved(l.rest_moves.iter(), now)),
                rewrite: switch_weeks(&a.switch.fit, cls, view.tokens.get(&sid).copied()),
                attended: attended(a, snap, sid, focus == Some(sid), now),
            }
        })
        .collect();
    let scan = Scan {
        now,
        forecast,
        accounts: &class.0.accounts,
        level1: &class.1,
        standing,
        limits: lim,
        moved_today: a.day_moves.len() + a.day_pending.len(),
        stale_feed: snap.feed_at.is_none_or(|f| now - f > STALE_FEED_S),
    };
    input::build(&scan, &rows)
}

/// Someone is with pane `sid`, as the executor reads it too.
fn attended(a: &Allocation, snap: &Snapshot, sid: u64, focus: bool, now: i64) -> bool {
    let t = snap.panes.iter().find(|p| p.sid == sid).and_then(|p| p.transcript.as_deref());
    super::allocation_more::attended(focus, t.and_then(|t| a.open_of(t, false, now).prompt_at), now)
}
