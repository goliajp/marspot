//! Calibration on traces made up here: readings that agree with the use
//! pass, a pane the trace lacks fails on its account, and the readings'
//! breaks and the move matching read what they should.

use super::readings::{Break, Reading, between};
use super::*;

const T: i64 = 1_800_000_000;
const CELL: i64 = 300;

/// Two accounts read every five minutes for `hours`; on P1 pane 7 uses
/// 0.05 Fable points and pane 8 0.1 other points every five minutes,
/// and the readings count both.  `missing`: pane 8's rows are left out.
fn trace(hours: i64, missing: bool) -> String {
    let mut l = vec![format!("{T}\tacct\tagent=w acct=P1 week_renews={} fable_renews={}", T + 900_000, T + 900_000), format!("{T}\tacct\tagent=w acct=P2 week_renews={} fable_renews={}", T + 950_000, T + 950_000)];
    l.push(format!("{T}\tpane\tagent=w sid=7 acct=P1 class=fable"));
    if !missing {
        l.push(format!("{T}\tpane\tagent=w sid=8 acct=P1 class=plain"));
    }
    let cells = hours * 3600 / CELL;
    for k in 0..=cells {
        let t = T + k * CELL;
        // the use of the cells before this reading
        let (f, o) = (k as f64 * 0.0005, k as f64 * 0.001);
        let (week, fable) = (0.1 + f + o, 0.2 + 2.0 * f);
        l.push(format!("{t}\tread\tagent=w sid=0 acct=P1 week={week} fable={fable} week_renews={} fable_renews={} open=1 measured_at={t}", T + 900_000, T + 900_000));
        l.push(format!("{t}\tread\tagent=w sid=0 acct=P2 week=0.3 fable=0.4 week_renews={} fable_renews={} open=1 measured_at={t}", T + 950_000, T + 950_000));
        if k < cells {
            l.push(format!("{t}\tuse\tagent=w sid=7 acct=P1 class=fable pts=0.05"));
            if !missing {
                l.push(format!("{t}\tuse\tagent=w sid=8 acct=P1 class=other pts=0.1"));
            }
        }
    }
    l.sort_by_key(|x| x.split('\t').next().and_then(|t| t.parse::<i64>().ok()));
    l.join("\n") + "\n"
}

#[test]
fn sched_sim_calibration_passes_where_use_and_readings_agree() {
    let c = calibrate(&trace(10, false), None).expect("a calibration");
    let p1 = c.c1.rows.iter().find(|r| r.acct == 1).expect("P1 is read");
    assert!((p1.rec[0] - 18.0).abs() < 1e-6 && (p1.rec[1] - 12.0).abs() < 1e-6, "{p1:?}");
    assert!((p1.sim[0] - p1.rec[0]).abs() < 1e-6 && (p1.sim[1] - p1.rec[1]).abs() < 1e-6, "{p1:?}");
    assert!(c.c1.pass, "{:?}", c.c1.rows);
    assert!(c.c2.is_none(), "no executor switch: no C2 span");
    assert!(!c.standing(), "no account renewed twice: provisional");
}

#[test]
fn sched_sim_calibration_fails_on_the_account_of_a_missing_pane() {
    let c = calibrate(&trace(10, true), None).expect("a calibration");
    let off: Vec<_> = c.c1.rows.iter().filter(|r| !r.pass[0]).collect();
    assert_eq!(off.len(), 1, "{:?}", c.c1.rows);
    assert_eq!(off[0].acct, 1);
    assert!(off[0].sim[0] < off[0].rec[0]);
    assert!(off[0].pass[1], "the missing pane used no Fable");
    assert!(!c.c1.pass);
}

#[test]
fn sched_sim_readings_tell_renewals_from_resets() {
    let r = |at: i64, week: f64, fable: f64, renews: i64| Reading { at, row: at, acct: 1, week, fable, renews: Some(renews), fable_renews: Some(renews), open: true };
    assert_eq!(between(&r(0, 0.9, 0.8, 1000), &r(10, 0.0, 0.0, 605_800)), Some(Break::Renewal));
    assert_eq!(between(&r(0, 0.9, 0.8, 1000), &r(10, 0.9, 0.8, 1001)), None, "a renewal moment a second off");
    assert_eq!(between(&r(0, 0.9, 0.8, 1000), &r(10, 0.0, 0.01, 1000)), Some(Break::ResetFull));
    assert_eq!(between(&r(0, 0.9, 0.8, 1000), &r(10, 0.45, 0.0, 1000)), Some(Break::ResetWindow));
    // the week alone falling: in part with the Fable share at nothing is a
    // window reset, to nothing a full one; a window reset leaves no Fable used
    assert_eq!(between(&r(0, 0.8, 0.03, 1000), &r(10, 0.4, 0.0, 1000)), Some(Break::ResetWindow));
    assert_eq!(between(&r(0, 0.8, 0.0, 1000), &r(10, 0.0, 0.0, 1000)), Some(Break::ResetFull));
    assert_eq!(between(&r(0, 0.8, 0.5, 1000), &r(10, 0.3, 0.5, 1000)), Some(Break::ResetFull));
    // readings a few points apart either way are noise
    assert_eq!(between(&r(0, 0.5, 0.5, 1000), &r(10, 0.46, 0.46, 1000)), None);
}

#[test]
fn sched_sim_readings_split_over_a_renewal_show_no_reset() {
    let r = |at: i64, week: f64, fable: f64, renews: Option<i64>, fable_renews: Option<i64>| Reading { at, row: at, acct: 1, week, fable, renews, fable_renews, open: true };
    let kinds = |rs: &[Reading]| readings::segments(rs).1.into_iter().map(|b| (b.0, b.2)).collect::<Vec<_>>();
    // the week renewed in one reading, the Fable share in the next
    let split = [r(0, 1.0, 0.2, Some(1000), Some(1000)), r(600, 0.0, 0.2, Some(605_800), Some(1000)), r(1200, 0.0, 0.0, Some(605_800), Some(605_800))];
    assert_eq!(kinds(&split), vec![(600, Break::Renewal), (1200, Break::FableRenewal)]);
    assert_eq!(readings::renewals(&readings::segments(&split).1, [1]), vec![(1, 1)]);
    // an unknown renewal is no later one: the shares falling are a reset
    let unknown = [r(0, 0.9, 0.8, Some(90_000), Some(90_000)), r(600, 0.0, 0.0, None, None), r(1200, 0.1, 0.0, Some(90_000), Some(90_000))];
    assert_eq!(kinds(&unknown), vec![(600, Break::ResetFull)]);
    // unless the known one has come
    let come = [r(0, 0.9, 0.8, Some(1000), Some(1000)), r(1200, 0.0, 0.0, None, None), r(1800, 0.01, 0.0, Some(606_000), Some(606_000))];
    assert_eq!(kinds(&come), vec![(1000, Break::Renewal)]);
}

#[test]
fn sched_sim_moves_match_by_pane_account_and_reading_interval() {
    let rec = [(100, 7, 2), (5000, 8, 3)];
    let sim = [(350, 7, 2), (5000, 8, 1), (9000, 9, 1)];
    let (m, extra) = compare::matched(&rec, &sim, 300);
    assert_eq!(m, vec![((100, 7, 2), Some((350, 7, 2))), ((5000, 8, 3), None)]);
    assert_eq!(extra, vec![(5000, 8, 1), (9000, 9, 1)]);
}

#[test]
fn sched_sim_use_no_pane_accounts_for_is_estimated_as_use_from_outside() {
    let c = calibrate(&trace(10, true), None).expect("a calibration");
    let (_, rate, given) = c.external.iter().find(|e| e.0 == 1).copied().expect("P1 is estimated");
    let r = rate.expect("P1 has spans");
    // the missing pane: 0.1 points every five minutes, none of it Fable
    assert!((r.per_h[1] - 0.012).abs() < 1e-6 && r.per_h[0].abs() < 1e-6, "{r:?}");
    // known only after the first span: one span short of the whole
    assert!((given - 0.012 * (10.0 - 300.0 / 3600.0)).abs() < 1e-6, "{given}");
    assert!(c.c1_ext.pass, "{:?}", c.c1_ext.rows);
    let p2 = c.external.iter().find(|e| e.0 == 2).and_then(|e| e.1).expect("P2 is estimated");
    assert_eq!(p2.per_h, [0.0, 0.0], "a still meter and no use: nothing from outside");
    let whole = calibrate(&trace(10, false), None).expect("a calibration");
    let same = whole.c1_ext.rows.iter().zip(&whole.c1.rows).all(|(a, b)| (0..2).all(|k| (a.sim[k] - b.sim[k]).abs() < 1e-6));
    assert!(same && whole.c1_ext.pass, "use the panes account for whole adds nothing: {:?}", whole.c1_ext.rows);
}

/// A look the simulation logs as `lapse` is the move the shell logged as
/// `waste` onto the same account, and the other way round; another
/// account or another reason is not.
#[test]
fn sched_sim_beside_waste_and_lapse_onto_one_account_are_one_move() {
    let look = |to: &str| format!("sid=7 to={to} from=P2");
    assert!(super::beside::same_move(&look("P11(lapse)"), 11, "waste"));
    assert!(super::beside::same_move(&look("P11(waste)"), 11, "lapse"));
    assert!(super::beside::same_move(&look("P11(out)"), 11, "out"));
    assert!(!super::beside::same_move(&look("P5(lapse)"), 11, "waste"));
    assert!(!super::beside::same_move(&look("P11(out)"), 11, "waste"));
    assert!(!super::beside::same_move(&look("-"), 11, "waste"));
}

/// The cascade's rebuilt decision counts a logged waste move as followed
/// when it comes out as lapse onto the same account, and the reverse.
#[test]
fn sched_sim_cascade_waste_and_lapse_onto_one_account_are_followed() {
    use crate::quota::replay::Why;
    use super::cascade::decides;
    assert!(decides(Some((11, Why::LapseBoundary)), (11, "waste")));
    assert!(decides(Some((11, Why::Waste)), (11, "lapse")));
    assert!(!decides(Some((5, Why::LapseBoundary)), (11, "waste")));
    assert!(!decides(Some((11, Why::Out)), (11, "waste")));
    assert!(!decides(None, (11, "waste")));
}
