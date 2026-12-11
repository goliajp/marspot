//! What the shell's main thread carries out of one scan's decisions:
//! the panes in order (ordinary ones first, then helpers, each by
//! number), a refused pane's move, a pane leaving an account that runs
//! short (`leave`, held only by the pane itself), and otherwise the
//! resting move today's rule decided, held by its target refusing the
//! pane, by the pane (`gate`), by the target running short at the
//! readings' speeds, by another pane already moved this pass and by the
//! day's caps having no switch left for it (`day`), unless it fills a
//! rationed stock (`quota::fill`).  The
//! shell walks the same order with its own bookkeeping; a caller that
//! has the scan's facts as values (the simulator) walks it here.

use marspot_term::id_hash::IdMap;

use super::burn::{Speeds, Usage};
use super::day::DayLeft;
use super::gate::{self, Pane as Facts, Veto};
use super::leave::{self, Taking};
use super::today::Scene;
use crate::quota::choose::{MUST_LAST_H, Mover};
use crate::quota::replay::Why;
use crate::quota::room::Room;
use crate::quota::waste;

/// One pane as the main thread reads it, by the scene's order.
#[derive(Clone, Debug)]
pub struct DeskPane {
    pub facts: Facts,
    /// The state machine has it waiting for the user.
    pub resting: bool,
    /// The model it is judged as.
    pub model: Option<String>,
}

/// What the main thread reads besides today's rule's scene.
#[derive(Clone, Debug, Default)]
pub struct Desk {
    pub panes: Vec<DeskPane>,
    pub speeds: Speeds,
    pub feed: Vec<Usage>,
    pub rooms: Vec<(u8, Room)>,
    /// Each profile's address in the feed.
    pub profiles: Vec<(u8, Option<String>)>,
    /// Each pane's share of its account's recent replies.
    pub tokens: IdMap<u64, f64>,
    pub now: i64,
    /// The load above which the machine is overloaded.
    pub busy: f64,
    /// Switching is a dry run: nothing resting is moved.
    pub dry: bool,
    /// Today's rule still moves panes for waste.
    pub waste: bool,
}

/// The cheapest of `allowed` for pane `i` leaving an account that runs
/// short, as the shell ranks it.
fn rank_among(s: &Scene, i: usize, from: u8, allowed: &[u8]) -> Option<u8> {
    let x = &s.panes[i];
    let mover = Mover { class: x.class, rate: x.rate(), tokens: x.tokens, fable: Some(x.f) };
    let params = crate::quota::replay::Rule::waste(0).params();
    waste::pick(&s.accounts, &s.loads(Some(i)), mover, Some(from), Some(s.kappa), MUST_LAST_H, &params, |q| allowed.contains(&q.id))
}

/// The moves carried out of `decided`, the scene's decision for each
/// pane, as the main thread would with `left` switches of the day:
/// pane, account, why.
pub fn carry_out(s: &Scene, decided: &[Option<(u8, Why)>], d: &Desk, mut left: DayLeft) -> Vec<(u64, u8, Why)> {
    let model = |i: usize| d.panes[i].model.as_deref();
    let taking: Vec<Taking> = (0..s.panes.len()).filter(|&i| !s.panes[i].out).map(|i| (s.panes[i].sid, s.panes[i].profile, model(i))).collect();
    let mut plan = leave::plan(&d.speeds, &d.rooms, &d.feed, &d.profiles, &taking, &d.tokens, &IdMap::default(), d.now);
    let mut order: Vec<(bool, u64, usize)> = s.panes.iter().enumerate().map(|(i, x)| (x.helper, x.sid, i)).collect();
    marspot_sort::all(&mut order);
    let (mut out, mut moved_one) = (Vec::new(), false);
    let mut interrupting = Vec::new();
    for (_, sid, i) in order {
        let (x, m) = (&s.panes[i], model(i));
        let from = x.profile;
        if x.out {
            if let Some((to, why)) = decided[i] {
                plan.place(to, m, plan.speed_of(sid));
                out.push((sid, to, why));
                left.spend();
            }
            continue;
        }
        let part = plan.part(sid);
        if part.short {
            if part.stays {
                continue;
            }
            let Some((to, _)) = plan.target(from, m, part.speed, |ids| rank_among(s, i, from, ids)) else { continue };
            if gate::not_now(&d.panes[i].facts, d.busy).is_none() {
                plan.place(to, m, part.speed);
                out.push((sid, to, Why::LeaveEarly));
                moved_one = true;
                left.spend();
            }
            continue;
        }
        let Some((to, why)) = decided[i].filter(|(_, w)| matches!(w, Why::Plan | Why::UOut | Why::Rescue) || (w.by_waste() && d.waste)) else { continue };
        if d.rooms.iter().find(|(n, _)| *n == to).is_none_or(|(_, r)| r.refused_for(m)) {
            continue;
        }
        let short_there = why != Why::UOut && plan.lasts(to, m, plan.speed_of(sid)) < leave::TARGET_H;
        let another = moved_one && !d.dry;
        let (why, held) = if why.lapse() {
            let pays = |working: bool| s.inputs(i).is_some_and(|x| crate::quota::lapse::pays(&x, to, working));
            let (tag, v) = gate::lapse_held(&d.panes[i].facts, d.busy, d.panes[i].resting, why, pays);
            (tag, v.or(short_there.then_some(Veto::ShortThere)).or(another.then_some(Veto::AnotherMoved)))
        } else {
            (why, gate::core_held(&d.panes[i].facts, d.busy, d.panes[i].resting, short_there, another))
        };
        // a rationed stock still being filled takes its panes past the day's caps
        let fills = why.by_waste() && s.inputs(i).is_some_and(|x| crate::quota::fill::fills(&x.accounts, &x.loads, to));
        if held.is_some() || d.dry || !(left.rest_ok() || fills) {
            continue;
        }
        if matches!(why, Why::LapseInflight | Why::LapseWorking) {
            interrupting.push((why == Why::LapseWorking, sid, to, why, m));
            continue;
        }
        plan.place(to, m, plan.speed_of(sid));
        out.push((sid, to, why));
        moved_one = true;
        left.spend();
    }
    // a move that ends work goes only when nothing at a turn boundary
    // moved this pass: background work before a turn
    if !moved_one && let Some(&(_, sid, to, why, m)) = interrupting.iter().min_by_key(|x| x.0) {
        plan.place(to, m, plan.speed_of(sid));
        out.push((sid, to, why));
        left.spend();
    }
    out
}

#[cfg(test)]
#[path = "sweep_tests.rs"]
mod tests;
