//! Fable lapsing in the replay counted as the closed loop counts it
//! (`fable_lapse`), and the Fable lost for want of the reserve other
//! models took, shown on one account; the window beyond the week at the
//! end of the records.

use super::cut_tests::reading;
use super::cycle::Cycle;
use super::fx::{Ev, Fx};
use super::{Mode, Out, WEEK, run};
use crate::quota::{Class, KAPPA_FABLE};

const H: i64 = 3600;

/// One account, its Fable window renewing two hours in, a plain pane
/// using `plain` a step the first hour and a Fable pane `fable` a step
/// from `fable_from`; the run and its cycle at the Fable renewal.
fn run_one(plain: f64, fable: f64, fable_from: i64) -> (Out, Cycle) {
    run_span(plain, fable, fable_from, 2 * H)
}

/// `run_one`, the Fable pane using until `fable_to`.
fn run_span(plain: f64, fable: f64, fable_from: i64, fable_to: i64) -> (Out, Cycle) {
    let mut fx = Fx { t0: 0, len: 3 * H, step: 300, start: vec![(1, 1.0, KAPPA_FABLE, WEEK, 2 * H)], bounds_from: i64::MAX, ..Fx::default() };
    fx.events = vec![(0, Ev::Bind(7, 1, Class::Plain)), (0, Ev::Bind(8, 1, Class::Restricted))];
    for k in 0..2 * H / fx.step {
        let mut v = Vec::new();
        if k * fx.step < H {
            v.push((7, Class::Plain, plain, 0));
        }
        if k * fx.step >= fable_from && k * fx.step < fable_to {
            v.push((8, Class::Restricted, fable, 0));
        }
        fx.usage.insert(k, v);
    }
    let o = run(&fx, Mode::Actual);
    let c = *o.cycles.iter().find(|c| c.at == 2 * H).expect("the Fable renewal");
    (o, c)
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

/// Fable lapsing at a renewal is the Fable the account could still have
/// served: the window left capped by the week left.  One account, its
/// Fable window renewing two hours in, a plain pane using the first hour
/// and a Fable pane the second.  With only the plain use, the lapse is
/// the week left, not the window left: flooding the second hour with
/// Fable use serves exactly that much, and the rest of the window is
/// stopped by the week cap however much Fable work waits.  Counting the
/// whole window would charge as lost Fable quota no use could have
/// spent, and make plain use of the week grow the lapse.  Fable alone
/// ends with the window used and half the week left: nothing lapses.
#[test]
fn sched_replay_fable_lapsing_is_the_window_the_week_left_usable() {
    let run_one = |plain, fable, fable_from| {
        let (o, c) = run_one(plain, fable, fable_from);
        (o, c.week, c.fable)
    };
    // plain took most of the week: the lapse is the week left
    let (o, r, f) = run_one(0.05, 0.0, H);
    assert!(r < f, "the week {r} caps the window {f}");
    assert!(near(o.fable_lapsed, r), "lapsed {} against the week left {r}", o.fable_lapsed);
    assert!(near(o.fable_stranded, f - r), "stranded {}", o.fable_stranded);
    // the most Fable use could take before the renewal is that same amount
    let (flooded, r2, f2) = run_one(0.05, 0.1, H);
    assert!(near(r2, 0.0), "the flood used the week up: {r2}");
    assert!(near(f - f2, o.fable_lapsed), "the flood served {} against the lapse {}", f - f2, o.fable_lapsed);
    assert!(near(flooded.fable_lapsed, 0.0), "nothing more could be used: {}", flooded.fable_lapsed);
    // light plain use leaves the week over the window: the whole window lapses
    let (o, r, f) = run_one(0.01, 0.0, H);
    assert!(r > f && near(o.fable_lapsed, f), "lapsed {} with week {r} window {f}", o.fable_lapsed);
    // Fable alone: window used, half the week left, nothing lapses
    let (o, r, f) = run_one(0.0, 0.1, 0);
    assert!(near(f, 0.0) && near(r, 1.0 - KAPPA_FABLE), "week {r} window {f}");
    assert!(near(o.fable_lapsed, 0.0) && near(o.fable_stranded, 0.0), "{} {}", o.fable_lapsed, o.fable_stranded);
}

/// The Fable lost for want of the reserve is the stranded window, up to
/// the reserve other models took, and not the lapse.  Plain use draws on
/// the week only: the window stays as it was, and what plain use takes
/// of `Phi` turns that much of the window from lapsing into stranded.
/// Taking the reserve leaves the week below the reserve and so below the
/// window, so within a cycle the week does not renew in, a reserve taken
/// always strands window.  One account and a Fable pane using it all
/// along: with no plain use, or light plain use that leaves the week over
/// the window, the window lapses alike and nothing is stranded or taken;
/// the lapse is Fable work could still have used and holding the reserve
/// back would only grow it.  Heavy plain use in the first hour takes the
/// reserve, spends the week and strands the window: the Fable pane goes
/// unserved in the second hour, by more than the reserve taken, and
/// nothing lapses.  Capping the lapse by the reserve taken would count
/// none of that loss.  The same heavy plain use with the Fable pane
/// stopping after forty minutes, while the week still serves it, takes
/// the reserve and strands window alike, but no Fable work waits for it:
/// holding the reserve back would have left that window to lapse, so
/// none of it is lost for want of the reserve.
#[test]
fn sched_replay_the_reserve_taken_costs_fable_only_where_it_strands_the_window() {
    const FABLE: f64 = 0.015;
    let (none, c0) = run_one(0.0, FABLE, 0);
    assert!(near(c0.lapsed, c0.fable) && near(c0.stranded, 0.0) && near(c0.taken_reserve, 0.0), "{c0:?}");
    assert!(near(none.unmet, 0.0), "the Fable pane alone is served: {}", none.unmet);
    let (light_o, light) = run_one(0.035, FABLE, 0);
    assert!(light.week > light.fable && near(light.lapsed, c0.lapsed), "{light:?}");
    assert!(near(light.stranded, 0.0) && near(light.for_want_of_reserve(), 0.0) && near(light_o.unmet, 0.0), "{light:?}");
    let (heavy_o, heavy) = run_one(0.06, FABLE, 0);
    assert!(near(heavy.lapsed, 0.0) && near(heavy.stranded, heavy.fable), "{heavy:?}");
    assert!(near(heavy.stranded, heavy.taken), "what plain use took of Phi is what it stranded: {heavy:?}");
    assert!(heavy.taken_reserve > 0.0 && heavy.taken_reserve < heavy.stranded, "{heavy:?}");
    assert!(near(heavy.for_want_of_reserve(), heavy.taken_reserve), "{heavy:?}");
    assert!(heavy_o.unmet >= heavy.for_want_of_reserve(), "Fable unserved {} against the reserve taken {}", heavy_o.unmet, heavy.taken_reserve);
    let (stopped_o, stopped) = run_span(0.06, FABLE, 0, 2 * H / 3);
    assert!(near(stopped_o.unmet, 0.0) && near(stopped.unmet_f, 0.0), "the Fable pane was served while it ran: {stopped:?}");
    assert!(stopped.stranded > 0.0 && stopped.taken_reserve > 0.0, "{stopped:?}");
    assert!(near(stopped.for_want_of_reserve(), 0.0), "{stopped:?}");
}

/// One account with week `r0` and a full window, renewing at `renew` and
/// `renew_f`, an idle plain pane on it, three hours of records.
fn run_end(r0: f64, renew: i64, renew_f: i64) -> (Fx, Out) {
    let mut fx = Fx { t0: 0, len: 3 * H, step: 300, start: vec![(1, r0, KAPPA_FABLE, renew, renew_f)], bounds_from: i64::MAX, ..Fx::default() };
    fx.events = vec![(0, Ev::Bind(7, 1, Class::Plain))];
    let o = run(&fx, Mode::Actual);
    (fx, o)
}

/// The window beyond the week at the end of the records is lost for
/// certain only where the week does not renew before the window: then
/// no Fable use can take it before the window's renewal drops it.  It
/// falls with the week left, without the cliff of counting it only on
/// a week nearly spent: weeks of 0.6 and 0.4 points left at the end
/// leave 0.2 points apart beyond the week, and neither is counted
/// stranded, the window not having renewed.  A week renewing first
/// frees that window for Fable use, so it is not certain.  A window
/// renewing inside the records counts its lapse and stranded window
/// there.
#[test]
fn sched_replay_the_window_beyond_the_week_at_the_end_is_lost_only_where_the_week_does_not_renew_first() {
    let end = |o: &Out| {
        assert_eq!(o.ends.len(), 1, "{:?}", o.ends);
        o.ends[0]
    };
    // (a) week and window renew together beyond the records
    let (fx, hi) = run_end(0.006, WEEK, WEEK);
    let (_, lo) = run_end(0.004, WEEK, WEEK);
    let (e_hi, e_lo) = (end(&hi), end(&lo));
    assert!(e_hi.certain && e_lo.certain, "{e_hi:?} {e_lo:?}");
    assert!(near(e_lo.beyond - e_hi.beyond, 0.002), "{e_hi:?} {e_lo:?}");
    assert!(near(hi.fable_stranded, 0.0), "{}", hi.fable_stranded);
    assert!(near(lo.fable_stranded, 0.0), "{}", lo.fable_stranded);
    assert!(near(reading(&fx, &lo).end, 100.0 * e_lo.beyond), "{:?}", reading(&fx, &lo));
    // (b) the week renews first: not certain
    let (fx, o) = run_end(0.004, 4 * H, WEEK);
    let r = reading(&fx, &o);
    assert!(!end(&o).certain && r.end == 0.0 && r.end_every > 0.0, "{r:?} {:?}", o.ends);
    // (c) the window renews inside the records, the week a week out
    let (_, o) = run_end(0.1, WEEK, 2 * H);
    let c = *o.cycles.iter().find(|c| c.at == 2 * H).expect("the Fable renewal");
    assert!(c.lapsed + c.stranded > 0.0, "{c:?}");
    assert!(near(o.lost_inside, c.lapsed + c.stranded), "{} against {c:?}", o.lost_inside);
    assert!(!end(&o).certain, "{:?}", o.ends);
}
