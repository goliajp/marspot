use super::*;
use crate::sched::forecast::{self, Boundary, Facts, HOUR};
use crate::sched::level1::Money;
use crate::sched::level2::Limits;

const NOW: i64 = 1_795_478_400 + 30 * HOUR;

fn level1() -> Level1 {
    Level1 { cuts: vec![], reserve: vec![], spare: vec![], unserved: [vec![], vec![]], served: [0.0; 2], pi: 0.5, price: vec![], money: Money::default(), claims: vec![], combos: 0, tf_early: 0, scen: None }
}

/// Pane 7 worked a point an hour for a day, then sat idle for three
/// hours, its background tasks at every turn end alive for 17162
/// seconds (4.8 hours).
fn facts() -> Facts {
    let mut f = Facts::default();
    for k in 4..=28 {
        f.used(NOW - k * HOUR, 7, Class::Plain, 0.01);
        f.boundary(7, Boundary { at: NOW - k * HOUR + 60, clean: false, tasks: 2, oldest_s: Some(17_162) });
    }
    f.seen(NOW - 60, 7);
    f
}

/// Hours of background work cost a switch nothing: what it loses
/// beyond the rewrite is the turn in flight, a minute of the pane's
/// planned speed, and the rewrite stays what the caller measured.
#[test]
fn drive_input_lost_work_is_the_turn_in_flight_not_the_background_lifetime() {
    let fc = forecast::build(&facts(), NOW, &[7]);
    let fp = fc.panes[0];
    assert_eq!(fp.background_s, Some(17_162));
    assert_eq!(fp.short[1], 0.0, "the conversation is idle");
    let (l1, standing, lim) = (level1(), Standing::default(), Limits::BALANCED);
    let scan = Scan { now: NOW, forecast: Some(&fc), accounts: &[], level1: &l1, standing: &standing, limits: &lim, moved_today: 0, stale_feed: false };
    let row = Row { sid: 7, on: 5, class: Class::Plain, rate: 0.0, restricted: 0.0, bound_at: None, left: None, moved: [0, 0], rewrite: 0.0013, attended: false };
    let b = build(&scan, &[row]);
    let p = &b.panes[0];
    assert!(p.speed[1] > 0.0);
    assert_eq!(p.rewrite, 0.0013);
    assert_eq!(p.lost_work, in_flight(p.speed));
    assert!((p.lost_work - p.speed[1] / 60.0).abs() < 1e-15, "{}", p.lost_work);
    let old = p.speed[1] * 17_162.0 / 3600.0;
    assert!(p.lost_work * 200.0 < old, "{} against {old}", p.lost_work);
    // the pane still rarely rests: its switch stays a drain
    assert!(p.long_background);
}
