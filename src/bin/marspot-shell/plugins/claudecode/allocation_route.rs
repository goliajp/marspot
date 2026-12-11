//! The pane plan's routing table: built on every plan pass and read
//! where new work is placed (a helper started on Claude, a pane that
//! appears, a refused pane, a badge click), each placement logged as
//! `sched.route.shadow` next to the account today's rule chose.  Each
//! placement the table picks an account for, short fleet or not, is
//! handed to the go-live ladder as a decision to judge once its outcome
//! window has passed (`evidence`), with today's pick and whether it put
//! an other-model newcomer on an account holding only Fable-usable
//! quota.  Once the ladder has the table live (step A), helpers, refused
//! panes and badge clicks go where it says; a pane that appears was
//! started already and is only shadowed.
//!
//! A placement takes its expected use out of the table at once, so a
//! batch of helpers spreads over the entries.  A helper or a young pane
//! counts in the plan only at fleet level, so each placement is kept
//! for its expected life (at most `KEEP_S`) and taken out of every table
//! a pass builds until then.
//!
//! Each full pass also places one probe newcomer of each class without
//! keeping it (`probe`); a plain probe the table placed is noted for the
//! ladder at once, once per order of the table's accounts, while it has
//! an account whose week is all Fable-usable to pick wrongly.
//!
//! Each placement line and probe also names the account where the
//! newcomer costs least at level 1's prices (`priced=`), with the probe's
//! cost per account in points (`cost=`): the pick that is to replace the
//! table's order, said beside it until then.
//!
//! While the fleet is short the table still places, on today's rule's
//! account when protection allows it, else where the newcomer costs
//! least, and the placement line says `short=1`.  A plain newcomer placed
//! among accounts whose week is all Fable-usable because protection left
//! nothing else says `fable_only=1`; it is never counted as wrong.  A
//! placement on an account at its last percent for its class while
//! another had room says `last=1`; the order never makes one, and a live
//! one the caller acts on rolls the ladder back (`take_placed_last`).
//! Each live pick the caller acts on is written to `alloc_events` as a
//! `routed` fact whose time is the placement line's `at=` and whose
//! `seq=` is the line's, so a live placement can be paired with its
//! `sched.route.shadow` line later.

use marspot_agent::sched::forecast::Forecast;
use marspot_agent::sched::level1::Scenarios;
use marspot_agent::sched::level2::evidence::{Decision, Source};
use marspot_agent::sched::level2::route::{Newcomer, OTHERS_CAP, Placed, RefusedTo, Routing};
use marspot_agent::sched::level2::{H2, Input, Plan};

use std::sync::atomic::{AtomicU64, Ordering};

use crate::host::published::Published;
use crate::plugins::allocation::{Class, RHO0};

/// A placement is taken out of the tables this long at most, seconds:
/// a pane is in the plan's input once it is half an hour old.
const KEEP_S: i64 = 1800;
/// Placements kept at most, and notes for the ladder and live
/// placements awaiting the worker.
const KEPT_CAP: usize = 64;
const NOTED_CAP: usize = 64;
/// A helper's life when nothing has been measured, hours: the forecast's floor.
const HELPER_LIFE_H: f64 = 10.0 / 60.0;
/// A newcomer's high band over its level, by class: the forecast's
/// default band.
fn high_of(class: Class) -> f64 {
    if class == Class::Restricted { 2.5 } else { 1.5 }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Route {
    table: Routing,
    kept: Vec<(i64, u8, Newcomer)>,
    helper_life_h: f64,
    /// The other agents' line as last read.
    others: Vec<(&'static str, f64)>,
    built: bool,
    /// The ladder has the table place live work.
    live: bool,
    /// Probes not yet counted by the ladder: whether each went wrong.
    noted: Vec<bool>,
    /// Routing decisions not yet handed to the ladder.
    decided: Vec<Decision>,
    /// Live placements of the last hour: when, the account, and whether
    /// it was placed short.
    live_placed: Vec<(i64, u8, bool)>,
    /// The table's account order when a probe was last noted.
    probed: [Vec<u8>; 2],
    /// Live placements the caller acted on at an account's last percent
    /// while another had room, not yet handed to the ladder: when each
    /// was made.
    lasts: Vec<i64>,
}

static ROUTE: Published<Route> = Published::new();

/// The last `seq=` given to a placement line that can become a `routed`
/// fact.  `at=` is whole seconds and a helper's line has no sid, so
/// picks in one second are told apart by it; the lines and the facts
/// are both written by this process, and it restarts with the shell.
static SEQ: AtomicU64 = AtomicU64::new(0);

fn next_seq() -> u64 {
    SEQ.fetch_add(1, Ordering::Relaxed) + 1
}

/// A pass's table from its plan, priced by level 1's demand scenarios
/// (`scen`), with the placements still kept and the other agents' line:
/// `others` when read on this pass (a full search reads their feeds),
/// else the last one read.
pub(super) fn rebuild(input: &Input, plan: &Plan, scen: Option<&Scenarios>, forecast: Option<&Forecast>, others: Option<Vec<(&'static str, f64)>>, now: i64) {
    let life = forecast.and_then(|f| f.helpers.iter().find(|h| h.agent == "claude")).map_or(HELPER_LIFE_H, |h| f64::from(h.p75_s) / 3600.0);
    let mut table = Routing::of(input, plan);
    if let Some(s) = scen {
        table = table.priced(&s.now_price, &s.price);
    }
    ROUTE.update(|r| {
        r.kept.retain(|(at, _, m)| now - at < KEEP_S.min((m.life_h * 3600.0) as i64));
        for (_, to, m) in &r.kept {
            table.take(*to, m);
        }
        if let Some(o) = others {
            r.others = o;
        }
        r.table = table.with_others(&r.others);
        r.helper_life_h = life;
        r.built = true;
    });
}

/// The table as one line, for the plan's log.
pub(super) fn line() -> Option<String> {
    ROUTE.get().filter(|r| r.built).map(|r| r.table.line())
}

/// Where the table places a newcomer of `class` at `rate` (weeks an
/// hour) for `life_h`, leaving `from` when it moves.  The table's account
/// and its room before and after, in points, or `-` without a table or an
/// entry.  A new placement is kept; a pane that moves is not: it is in
/// the plan's input already, on the account it leaves, and the next
/// input has it on the one it went to, so its use only comes out of this
/// table.  A refused pane (`refused`) is placed by the table's rule for
/// refusals.  When the fleet is short and no entry holds it, it goes to
/// `today`, today's rule's account, when it may go there, else where it
/// costs least; a short
/// placement on today's account is today's rule's pick, so the caller
/// gets no pick for it and the ladder's check of refusals after live
/// placements does not count it.
#[allow(clippy::too_many_arguments)] // one newcomer and both rules' say on it
fn place(kind: Source, sid: Option<u64>, class: Class, rate: f64, life_h: Option<f64>, from: Option<u8>, today: Option<u8>, now: i64) -> (String, Pick) {
    let refused = sid.filter(|_| kind == Source::Refused);
    ROUTE.update(|r| {
        if !r.built {
            return ("table=-".into(), Pick::None);
        }
        let m = Newcomer { class, rate, high: rate * high_of(class), life_h: life_h.unwrap_or(r.helper_life_h), share: None };
        let priced = format!(" priced={}", acct_word(r.table.priced_pick(&m, from)));
        let placed: Option<Placed> = match (refused, from) {
            (Some(sid), Some(f)) => match r.table.place_refused(&m, f, sid, today) {
                RefusedTo::To(p) => Some(p),
                RefusedTo::Nowhere => None,
            },
            _ => r.table.place_or(&m, from, today),
        };
        match placed {
            Some(p) => {
                if from.is_none() {
                    if r.kept.len() >= KEPT_CAP {
                        r.kept.remove(0);
                    }
                    r.kept.push((now, p.to, m));
                }
                if r.decided.len() < NOTED_CAP {
                    r.decided.push(Decision { kind, at: now, sid, class, table: p.to, today, wrong: wrong(class, &p) });
                }
                let pick = if p.short && Some(p.to) == today { Pick::None } else { Pick::To { to: p.to, last: p.last, short: p.short, seq: 0 } };
                (placed_words(&p) + &priced, pick)
            }
            None => (format!("table=-{priced}"), Pick::None),
        }
    })
}

fn placed_words(p: &Placed) -> String {
    let flag = |on: bool, word: &'static str| if on { word } else { "" };
    format!("table=P{} room={:.2}>{:.2}{}{}{}", p.to, 100.0 * p.before, 100.0 * p.after, flag(p.short, " short=1"), flag(p.fable_only, " fable_only=1"), flag(p.last, " last=1"))
}

/// A plain newcomer on an account whose week is all Fable-usable while
/// another had week beyond its Fable-usable quota.
fn wrong(class: Class, p: &Placed) -> bool {
    class == Class::Plain && !p.plain_only && !p.fable_only
}

/// The probes noted since the last call, oldest first: whether each
/// went wrong.
pub(super) fn take_noted() -> Vec<bool> {
    ROUTE.update(|r| std::mem::take(&mut r.noted))
}

/// The routing decisions made since the last call, oldest first.
pub(super) fn take_decided() -> Vec<Decision> {
    ROUTE.update(|r| std::mem::take(&mut r.decided))
}

fn class_word(class: Class) -> &'static str {
    if class == Class::Restricted { "fable" } else { "plain" }
}

/// An account as `P<id>`, `-` for none.
fn acct_word(to: Option<u8>) -> String {
    to.map_or("-".into(), |t| format!("P{t}"))
}

/// A Claude helper today's rule would start on `to`, with the other
/// agents' line; the table's account when the table is live.  `now` is
/// the line's `at=`, the time its `routed` fact must get, and the pick
/// carries the line's `seq=` for the fact.  Reads the
/// other agents' feeds: off the shell's main loop.
pub(in crate::plugins) fn shadow_helper(class: Class, rate: f64, to: Option<u8>, now: i64) -> Pick {
    let others = others_now(now);
    // which agent the table would send it to, were the agent left open
    let agent = ROUTE.update(|r| {
        r.others.clone_from(&others);
        r.table.others = others.iter().take(OTHERS_CAP).copied().collect();
        if !r.built {
            return "-";
        }
        let m = Newcomer { class, rate, high: rate * high_of(class), life_h: r.helper_life_h, share: None };
        r.table.agent_for(&m).unwrap_or("claude")
    });
    let (placed, picked) = place(Source::Helper, None, class, rate, None, None, to, now);
    let others: Vec<String> = others.iter().map(|(a, l)| format!("{a}={:.1}", 100.0 * l)).collect();
    let seq = next_seq();
    let line = format!("kind=helper class={} today={} {placed} agent={agent} others={} at={now} seq={seq}", class_word(class), acct_word(to), if others.is_empty() { "-".into() } else { others.join(",") });
    marspot::lx_info!("sched.route.shadow", &line);
    live_pick(picked).numbered(seq)
}

/// A pane that appeared on `on`, or a pane a badge click or a refusal
/// (`kind` "refused") moves off `from` to `to`: the line, and the table's
/// pick when the table is live and the pane moves.  `now` is the line's
/// `at=`, the time its `routed` fact must get; the line of a pane that
/// moves also has the `seq=` its pick carries for the fact.
pub(super) fn shadow_pane(kind: &str, sid: u64, class: Class, rate: f64, from: Option<u8>, to: Option<u8>, now: i64) -> (String, Pick) {
    let rate = if rate > 0.0 { rate } else { RHO0 };
    let source = Source::of(kind).unwrap_or(Source::Pane);
    let (placed, picked) = place(source, Some(sid), class, rate, Some(H2), from, to, now);
    let line = format!("kind={kind} sid={sid} class={} today={} {placed} at={now}", class_word(class), acct_word(to));
    if from.is_none() {
        return (line, Pick::None);
    }
    let seq = next_seq();
    (format!("{line} seq={seq}"), live_pick(picked).numbered(seq))
}

#[path = "allocation_route_live.rs"]
mod live;
#[path = "allocation_route_others.rs"]
mod others;
#[path = "allocation_route_probe.rs"]
mod probe;
pub(super) use probe::probe;
pub(in crate::plugins) use live::{Caller, Pick, ROUTED};
pub(super) use live::{live_placed, set_live, take_placed_last};
use live::live_pick;
pub(super) use others::others_now;
#[cfg(test)]
pub(super) use others::given as given_others;

#[cfg(test)]
#[path = "allocation_route_tests.rs"]
mod tests;
