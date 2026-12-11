//! The plan and each pane's would-be move, worked out and written
//! down, never acted on.
//!
//! Each would-move is written with every input the pure decision read
//! (`allocation::replay`), so the log can be fed back to it.

use super::allocation_adapter::Allocation;
use super::allocation_inputs::{PaneIn, Snapshot};
use super::allocation_line::{kappa_check, plan_key, plan_line, say, say_keyed};
use super::allocation_view::View;
use super::fable_need::MARK_FOR;
use crate::plugins::allocation::notice::{Stranded, stranded};
use crate::plugins::allocation::replay::{Inputs, Kind, Why};
use crate::plugins::allocation::speed::default_rate;
use crate::plugins::allocation::{KAPPA_FABLE, shortage};
use marspot::agent::AgentKind;
use marspot_agent::sched::drive::today;

/// A feed older than this stops plan-following moves.
pub(super) const STALE_FEED_S: i64 = marspot_agent::sched::drive::clock::STALE_FEED_S;

/// A pane whose need of Fable ended this recently is still kept off
/// Fable-less accounts.
const KEEP_MARKED_S: i64 = 24 * 3600;

/// Everything one scan's decisions read: today's rule's scene, the
/// panes it was built from, and the view the main thread chooses by.
struct Scene<'a> {
    t: today::Scene,
    ins: Vec<&'a PaneIn>,
    view: View,
}

/// Works out the plan and each pane's move, writes down what changed,
/// and hands back the view the main thread chooses by, with the resting
/// moves decided this scan; `None` when there is no feed.
pub(super) fn decide(a: &mut Allocation, snap: &Snapshot, log: &mut Vec<(&'static str, String)>) -> Option<View> {
    let feed_at = snap.feed_at?;
    let now = snap.now;
    let stale_feed = now - feed_at > STALE_FEED_S;
    let word = if stale_feed { "the feed is over 15 min old: no plan-following moves" } else { "the feed is current" }.to_string();
    say(a, log, "alloc.stale_feed", word, stale_feed);
    kappa_check(a, snap, log);
    let mut s = scene(a, snap, stale_feed);
    let short = shortage(&s.t.accounts, s.t.b_f + s.t.b_n);
    a.band_moves.retain(|t| now - t < 3600);
    a.day_moves.retain(|t| now - t < 24 * 3600);
    a.sched.prices(AgentKind::Claude.as_str(), &s.t.accounts, &s.t.loads(None));
    let mut moves = vec![None; s.t.panes.len()];
    for i in s.t.order() {
        // a dry run counts its would-moves as it goes; live, a decision
        // holds no slot until its scan hands it over (`allocation_handover`)
        s.t.band_last_hour = a.band_moves.len();
        let d = s.t.decide(i, a.day_moves.len() + a.day_pending.len());
        s.view.rule = d.rule;
        let (to, inputs) = (d.to, d.inputs);
        let sid = s.t.panes[i].sid;
        // the selector shadows the resting decisions, not one in a turn
        if let Some(x) = inputs.as_ref().filter(|x| !matches!(x.kind, Kind::Busy { .. })) {
            a.sched.decide(AgentKind::Claude.as_str(), sid, x, s.view.rule, to, now);
        }
        moves[i] = to.map(|(t, why)| format!("{sid}→P{t}({})", why.word()));
        note_move(a, &s, i, to, inputs.as_ref(), log);
        if let (Some((t, why)), Some(inputs)) = (to, inputs)
            && why.resting()
        {
            s.view.rest.insert(sid, (t, why, inputs));
        }
    }
    let key = plan_key(&s.t.accounts, &s.t.table, short, &moves);
    let line = plan_line(&s.t.accounts, &s.t.plan, (s.t.b_f, s.t.b_n), &s.t.table, short, &moves);
    say_keyed(a, log, "alloc.plan", key, line);
    Some(s.view)
}

impl Allocation {
    /// The Fable use the accounts' readings show, weeks an hour.
    pub(super) fn slope_f(&self) -> f64 {
        self.slopes.values().filter_map(|s| s.1.rate()).map(|r| r.max(0.0) * KAPPA_FABLE).sum()
    }
}

fn scene<'a>(a: &Allocation, snap: &'a Snapshot, stale_feed: bool) -> Scene<'a> {
    let now = snap.now;
    let hours_ok = |at: Option<i64>| at.is_some_and(|at| now - at < MARK_FOR.as_secs() as i64 + KEEP_MARKED_S);
    let panes: Vec<today::Pane> = snap
        .panes
        .iter()
        .map(|p| {
            let (f, n, known) = a.used.get(&p.sid).map_or(default_rate(p.class), |u| u.rate_or_default(now, p.class));
            let last = a.last.get(&p.sid);
            today::Pane {
                sid: p.sid,
                profile: p.profile,
                class: today::class_of(p.class, f),
                f,
                n,
                known,
                tokens: a.context_of(p),
                out: p.out,
                helper: p.helper,
                resting: p.resting,
                // marked now, or the mark ended under a day ago
                marked: hours_ok(p.marked_at.or(last.and_then(|l| l.marked_at))),
                bound_at: last.and_then(|l| l.bound_at),
                left: last.and_then(|l| l.left),
                rest_moves: last.map_or_else(Vec::new, |l| l.rest_moves.iter().copied().collect()),
                busy_since: last.and_then(|l| l.busy_since).filter(|_| !p.resting),
                lapse_until: last.and_then(|l| l.lapse_until),
            }
        })
        .collect();
    let rates: Vec<(f64, f64)> = panes.iter().map(|x| (x.f, x.n)).collect();
    let mut view = View::from_rates(snap, &rates, a.slope_f());
    view.tokens = panes.iter().filter_map(|x| Some((x.sid, x.tokens?))).collect();
    view.left = panes.iter().filter_map(|x| Some((x.sid, x.left?))).collect();
    let t = today::Scene::new(now, view.accounts.clone(), (view.b_f, view.b_n), panes, stale_feed, 0).with_fixed(view.fixed.clone());
    Scene { t, ins: snap.panes.iter().collect(), view }
}

/// One line when a pane's would-be target changes to a new account,
/// with every input that chose it, counted against the limits once;
/// one notice per stretch with nowhere to go.
fn note_move(a: &mut Allocation, s: &Scene, i: usize, to: Option<(u8, Why)>, inputs: Option<&Inputs>, log: &mut Vec<(&'static str, String)>) {
    let x = s.ins[i];
    let sid = x.sid;
    // the target stands until the pane binds: a pane going busy, or U
    // jittering it out of a move, and back is the same would-move,
    // written and counted once
    let news = match (to, a.last.get_mut(&sid)) {
        (Some((t, _)), Some(l)) => l.would_news(t),
        (Some(_), None) => true,
        (None, _) => false,
    };
    if let (Some((t, why)), Some(inputs)) = (to, inputs)
        && news
    {
        let detail = format!("to=P{t} why={} {}{}", why.word(), inputs.encode(), s.view.rule.words());
        a.event(s.t.now, sid, "would_move", Some(x.profile), x.class, detail, log);
        // in a dry run what live would have done counts against the
        // limits; live, the move made does
        if !a.live {
            a.count_move(s.t.now, sid, why.word());
        }
    }
    let stuck = if x.out && to.is_none() { stranded(&s.t.accounts, x.class) } else { None };
    if let Some(st) = a.told.tell(sid, stuck) {
        let line = match st {
            Stranded::AllOut { back_in_h } => format!("sid={sid}: every account is out, the first back in {back_in_h:.1} h"),
            Stranded::RestrictedOut { back_in_h } => format!("sid={sid}: Fable is out on every account, back in {back_in_h:.1} h; the model stays"),
        };
        log.push(("alloc.notice", line));
    }
}
